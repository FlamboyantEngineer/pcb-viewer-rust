//! What is under a ray, and what the fields say there.

use std::collections::HashMap;
use std::sync::Arc;

use ecad_field::geometry::{add, cross, dot, scaled, sub};
use ecad_field::{FieldInfo, Reading, Transform, V3, Validity};

use super::layer::{FieldLayer, Place};
use crate::scene3d::occluder::Occluder;
use crate::scene3d::picking::face;
use crate::scene3d::{BufferKey, CpuMesh, EMPTY_BOX, MeshId, Scene3dData, grow, ray_box};

/// Which of the samples given a value comes from, or the nearest one when it is mixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SampleId {
    /// A vertex of the mesh.
    Vertex(u32),
    /// A triangle of the mesh.
    Triangle(u32),
    /// A cell.
    Cell(u32),
    /// A sample of the grid.
    Grid(usize),
}

/// The visible surface at a point of a view and what the field on it says there. It holds all
/// that is needed to read the same place again in another frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    /// The mesh. For a surface that a layer brought, the one it belongs to.
    pub mesh: Option<MeshId>,
    /// The name of the mesh.
    pub name: Arc<str>,
    /// The layer of a board mesh, such as `top_copper`.
    pub layer: Option<String>,
    /// The triangle.
    pub primitive: u32,
    /// How much each corner of the triangle counts at the point.
    pub weights: [f64; 3],
    /// The point in the scene, millimetres.
    pub world: V3,
    /// The point in the frame of the mesh.
    pub local: V3,
    /// The field there; `None` when no layer covers the surface.
    pub field: Option<FieldInfo>,
    /// The value as the host gave it, or why there is none.
    pub reading: Reading,
    /// The sample it comes from.
    pub sample: Option<SampleId>,
    /// Whether the value is mixed from several samples.
    pub interpolated: bool,
}

/// A part of a layer with the mesh of the current scene it is on.
#[derive(Debug, Clone)]
pub(crate) struct Bound {
    pub layer: Arc<FieldLayer>,
    pub part: usize,
    /// Index in the scene. `None` for a surface that depends on no mesh.
    pub mesh: Option<usize>,
}

impl Bound {
    pub fn part(&self) -> &super::layer::Part {
        &self.layer.parts[self.part]
    }

    /// The triangles that carry the samples.
    pub fn surface<'a>(&'a self, scene: &'a Scene3dData) -> Option<&'a CpuMesh> {
        match &self.part().place {
            Place::Mesh(id) => scene.meshes.get(self.mesh?).filter(|m| m.id == *id),
            Place::Own { mesh, .. } => Some(mesh),
        }
    }

    pub fn is_own(&self) -> bool {
        matches!(self.part().place, Place::Own { .. })
    }
}

/// Finds the meshes of the layers in a scene. Parts whose mesh is filtered out are left out, and
/// so are layers made for another scene.
pub(crate) fn bind(scene: &Scene3dData, layers: &[Arc<FieldLayer>]) -> Vec<Bound> {
    let shown = layers
        .iter()
        .filter(|l| l.visible && l.revision() == scene.revision());
    let mut bound = Vec::new();
    let mut index: Option<HashMap<MeshId, usize>> = None;
    for layer in shown {
        let index = index.get_or_insert_with(|| {
            let ids = scene.meshes.iter().enumerate();
            ids.map(|(i, m)| (m.id, i)).collect()
        });
        for (part, p) in layer.parts.iter().enumerate() {
            let mesh = match p.place {
                Place::Mesh(id) | Place::Own { on: Some(id), .. } => match index.get(&id) {
                    Some(&i) => Some(i),
                    None => continue,
                },
                Place::Own { on: None, .. } => None,
            };
            bound.push(Bound {
                layer: Arc::clone(layer),
                part,
                mesh,
            });
        }
    }
    bound
}

/// A surface that a ray may meet.
pub(crate) struct Candidate<'a> {
    pub mesh: &'a CpuMesh,
    /// The parts drawn on it, the last on top.
    pub parts: Vec<&'a Bound>,
}

struct Hit {
    distance: f64,
    primitive: u32,
    weights: [f64; 3],
}

/// The surfaces already met, indexed in their own frame so that placements share them.
#[derive(Default)]
pub(crate) struct Picker {
    grids: HashMap<BufferKey, (CpuMesh, Occluder)>,
}

/// Two-sided, in double precision so that the place it gives is as good as the vertices are.
fn intersect(origin: V3, dir: V3, [a, b, c]: [V3; 3]) -> Option<(f64, [f64; 3])> {
    let (ab, ac) = (sub(b, a), sub(c, a));
    let p = cross(dir, ac);
    let det = dot(ab, p);
    if det == 0.0 {
        return None;
    }
    let t = sub(origin, a);
    let u = dot(t, p) / det;
    let q = cross(t, ab);
    let v = dot(dir, q) / det;
    let distance = dot(ac, q) / det;
    // A ray along a shared edge must not slip between the two triangles.
    let edge = -1e-9;
    let inside = u >= edge && v >= edge && u + v <= 1.0 - edge && distance >= 0.0;
    inside.then(|| (distance, [1.0 - u - v, u, v].map(|w| w.clamp(0.0, 1.0))))
}

impl Picker {
    /// Forgets the surfaces that `scene` no longer has.
    pub fn retain(&mut self, scene: &Scene3dData) {
        let used: std::collections::HashSet<_> = scene.meshes.iter().map(BufferKey::of).collect();
        self.grids.retain(|key, _| used.contains(key));
    }

    fn hit(&mut self, mesh: &CpuMesh, origin: V3, dir: V3, limit: f64) -> Option<Hit> {
        let single = |v: V3| v.map(|x| x as f32);
        ray_box(single(origin), single(dir), &padded(&mesh.bounds))?;
        let back = Transform::new(mesh.transform.map(f64::from))
            .ok()?
            .inverse();
        let (origin, dir) = (back.point(origin), back.direction(dir));
        let (own, grid) = self.grids.entry(BufferKey::of(mesh)).or_insert_with(|| {
            let mut own = mesh.clone();
            own.component = None;
            own.id = MeshId::default();
            own.bounds = EMPTY_BOX;
            for p in mesh.positions() {
                grow(&mut own.bounds, p);
            }
            (own, Occluder::new(0))
        });
        let (near, far) = ray_box(single(origin), single(dir), &padded(&own.bounds))?;
        let far = far.min((limit + slack(limit)) as f32);
        let mut best: Option<Hit> = None;
        for i in grid.triangles_along(own, single(origin), single(dir), near, far) {
            let Some(corners) = (own.indices.as_chunks::<3>().0.get(i as usize))
                .and_then(|f| face(own, *f))
                .map(|f| f.map(|p| p.map(f64::from)))
            else {
                continue;
            };
            if let Some((distance, weights)) = intersect(origin, dir, corners)
                && best.as_ref().is_none_or(|b| distance < b.distance)
            {
                best = Some(Hit {
                    distance,
                    primitive: i,
                    weights,
                });
            }
        }
        best
    }

    /// The nearest of the surfaces on the ray. Of surfaces at the same place it is one with a field
    /// before one without, then the last.
    pub fn probe<'a>(
        &mut self,
        candidates: impl IntoIterator<Item = Candidate<'a>>,
        origin: V3,
        dir: V3,
    ) -> Option<(f64, Probe)> {
        let mut best: Option<(Hit, Candidate<'a>)> = None;
        for candidate in candidates {
            let limit = best.as_ref().map_or(f64::INFINITY, |(h, _)| h.distance);
            let Some(hit) = self.hit(candidate.mesh, origin, dir, limit) else {
                continue;
            };
            let wins = best.as_ref().is_none_or(|(old, on)| {
                let gap = hit.distance - old.distance;
                if gap.abs() <= slack(old.distance) {
                    !candidate.parts.is_empty() || on.parts.is_empty()
                } else {
                    gap < 0.0
                }
            });
            if wins {
                best = Some((hit, candidate));
            }
        }
        let (hit, on) = best?;
        Some((
            hit.distance,
            read(on.mesh, &on.parts, hit.primitive, hit.weights),
        ))
    }
}

/// What rounding can move a hit by: far less than the thickness of a coating.
fn slack(distance: f64) -> f64 {
    if distance.is_finite() {
        distance.abs() * 1e-7 + 1e-6
    } else {
        0.0
    }
}

/// A box with room for rounding, also when it is flat.
fn padded(b: &([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
    let pad = |v: f32| v.abs() * 1e-6 + 1e-4;
    (b.0.map(|v| v - pad(v)), b.1.map(|v| v + pad(v)))
}

/// What the topmost part with something to say says at a place of `mesh`.
pub(crate) fn read(mesh: &CpuMesh, parts: &[&Bound], primitive: u32, weights: [f64; 3]) -> Probe {
    let corners = (mesh.indices.as_chunks::<3>().0.get(primitive as usize))
        .and_then(|f| face(mesh, *f))
        .unwrap_or_default();
    let local = (0..3).fold([0.0; 3], |sum, k| {
        add(sum, scaled(corners[k].map(f64::from), weights[k]))
    });
    let world = Transform::new(mesh.transform.map(f64::from)).map_or(local, |t| t.point(local));
    let mut probe = Probe {
        mesh: Some(mesh.id),
        name: Arc::clone(&mesh.name),
        layer: mesh.layer_id().map(ToOwned::to_owned),
        primitive,
        weights,
        world,
        local,
        field: None,
        reading: Reading::None(Validity::Missing),
        sample: None,
        interpolated: false,
    };
    for bound in parts.iter().rev() {
        let part = bound.part();
        let (reading, sample, interpolated) =
            part.samples.read(mesh, primitive as usize, weights, world);
        let silent = reading == Reading::None(Validity::Missing);
        if silent && probe.field.is_some() {
            continue;
        }
        if let Place::Own { on, .. } = part.place {
            probe.mesh = on;
            probe.layer = None;
        }
        probe.field = Some(bound.layer.info().clone());
        probe.reading = reading;
        probe.sample = Some(sample);
        probe.interpolated = interpolated;
        if !silent {
            break;
        }
    }
    probe
}
