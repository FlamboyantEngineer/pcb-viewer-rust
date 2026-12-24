//! What is under a ray, and what the fields say there.

use std::collections::HashMap;
use std::sync::Arc;

use ecad_field::geometry::{add, cross, dot, scaled, sub};
use ecad_field::{FieldInfo, Reading, Transform, V3, Validity};

use super::layer::{FieldLayer, Place};
use super::plane::{FieldPlane, NOTHING};
use crate::scene3d::occluder::Occluder;
use crate::scene3d::picking::face;
use crate::scene3d::{BufferKey, Clip, CpuMesh, EMPTY_BOX, MeshId, Scene3dData, grow, ray_box};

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
    /// A sample of the volume that a plane goes through.
    Volume(usize),
}

/// The visible surface at a point of a view and what the field on it says there. It holds all
/// that is needed to read the same place again in another frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    /// The mesh, also for the cut face of a body. For a surface that a layer brought, the one it
    /// belongs to. `None` on a [`FieldPlane`].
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
    /// Whether this is the face that a [`Clip`] leaves in a body.
    pub cut_face: bool,
}

/// A part of a layer with the mesh of the current scene it is on.
#[derive(Debug, Clone)]
pub(crate) struct Bound {
    pub layer: Arc<FieldLayer>,
    pub part: usize,
    /// Index in the scene. `None` for a surface that depends on no mesh.
    pub mesh: Option<usize>,
    /// The plane that the layer is of.
    pub plane: Option<Arc<FieldPlane>>,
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

    /// The planes of `clip` that cut it: those that cut its mesh. What belongs to no mesh is cut
    /// with everything else, and a plane when it asks for it.
    pub fn clip<'a>(&self, scene: &Scene3dData, clip: Option<&'a Clip>) -> Option<&'a Clip> {
        let clip = clip?;
        let cut = match (self.mesh, &self.plane) {
            (Some(i), _) => scene.meshes.get(i).is_some_and(|m| clip.cuts(m.id)),
            (None, Some(plane)) => plane.is_clipped() && clip.cuts_everything(),
            (None, None) => clip.cuts_everything(),
        };
        cut.then_some(clip)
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
            // A surface of its own does not go along when the instance of its mesh moves.
            if matches!(p.place, Place::Own { on: Some(_), .. })
                && layer.arrangement != scene.arrangement()
            {
                continue;
            }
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
                plane: None,
            });
        }
    }
    bound
}

/// As [`bind`], for planes.
pub(crate) fn bind_planes(scene: &Scene3dData, planes: &[Arc<FieldPlane>]) -> Vec<Bound> {
    (planes.iter())
        .flat_map(|plane| {
            let bound = bind(scene, std::slice::from_ref(plane.layer()));
            bound.into_iter().map(|b| Bound {
                plane: Some(Arc::clone(plane)),
                ..b
            })
        })
        .collect()
}

/// A surface that a ray may meet.
#[derive(Clone)]
pub(crate) struct Candidate<'a> {
    pub mesh: &'a CpuMesh,
    /// What takes parts of it away.
    pub clip: Option<&'a Clip>,
    pub cut_face: bool,
    /// The parts drawn on it, the last on top.
    pub parts: Vec<&'a Bound>,
}

struct Hit {
    distance: f64,
    /// How much of the way along the ray goes across the surface, from 0 to 1.
    steep: f64,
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
    /// Forgets all surfaces but these.
    pub fn retain<'a>(&mut self, meshes: impl IntoIterator<Item = &'a CpuMesh>) {
        let used: std::collections::HashSet<_> = meshes.into_iter().map(BufferKey::of).collect();
        self.keep(|key| used.contains(key));
    }

    /// Forgets all surfaces but those whose buffers `is_used` knows.
    pub fn keep(&mut self, is_used: impl Fn(&BufferKey) -> bool) {
        self.grids.retain(|key, _| is_used(key));
    }

    /// The first place at which the ray meets the mesh where `clip` leaves it.
    fn hit(
        &mut self,
        mesh: &CpuMesh,
        clip: Option<&Clip>,
        origin: V3,
        dir: V3,
        limit: f64,
    ) -> Option<Hit> {
        let there = |distance: f64| clip.is_none_or(|c| !c.removes_along(origin, dir, distance));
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
        let far = far.min(limit as f32);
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
                && there(distance)
            {
                let across = cross(sub(corners[1], corners[0]), sub(corners[2], corners[0]));
                let long = (dot(across, across) * dot(dir, dir)).sqrt();
                best = Some(Hit {
                    distance,
                    steep: (dot(across, dir) / long).abs().max(1e-3),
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
        let (_, hit, on) = self.first(candidates, origin, dir)?;
        let mut probe = read(on.mesh, &on.parts, hit.primitive, hit.weights);
        probe.cut_face = on.cut_face;
        Some((hit.distance, probe))
    }

    /// The place in the list and the distance of the surface that [`Self::probe`] would read.
    pub fn nearest<'a>(
        &mut self,
        candidates: impl IntoIterator<Item = Candidate<'a>>,
        origin: V3,
        dir: V3,
    ) -> Option<(usize, f64)> {
        let (place, hit, _) = self.first(candidates, origin, dir)?;
        Some((place, hit.distance))
    }

    fn first<'a>(
        &mut self,
        candidates: impl IntoIterator<Item = Candidate<'a>>,
        origin: V3,
        dir: V3,
    ) -> Option<(usize, Hit, Candidate<'a>)> {
        let mut best: Option<(usize, Hit, Candidate<'a>)> = None;
        for (place, candidate) in candidates.into_iter().enumerate() {
            // Surfaces in one plane are found apart by the more the lower the ray meets them.
            let limit = best.as_ref().map_or(f64::INFINITY, |(_, h, _)| {
                h.distance + slack(h.distance) / h.steep
            });
            let Some(hit) = self.hit(candidate.mesh, candidate.clip, origin, dir, limit) else {
                continue;
            };
            let wins = best.as_ref().is_none_or(|(_, old, on)| {
                let gap = hit.distance - old.distance;
                if gap.abs() * hit.steep.max(old.steep) <= slack(old.distance) {
                    !candidate.parts.is_empty() || on.parts.is_empty()
                } else {
                    gap < 0.0
                }
            });
            if wins {
                best = Some((place, hit, candidate));
            }
        }
        best
    }
}

/// What rounding can move a hit by, across the surface: far less than the thickness of a coating.
fn slack(distance: f64) -> f64 {
    distance.abs() * 1e-7 + 1e-5
}

/// A box with room for rounding, also when it is flat.
pub(crate) fn padded(b: &([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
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
        cut_face: false,
    };
    for bound in parts.iter().rev() {
        let part = bound.part();
        let (mut reading, sample, mut interpolated) = part.samples.read(
            mesh,
            primitive as usize,
            weights,
            world,
            bound.layer.scale(),
        );
        let mut sample = Some(sample);
        // The numbers of the volume itself, not of the slice drawn. Where the picture has no value,
        // at most one step of the slice from the edge of a gap, the probe has none either.
        let shown = reading.value().is_some();
        if let Some((there, nearest, mixed)) = (bound.plane.as_ref())
            .filter(|_| shown)
            .and_then(|p| p.ask(world))
        {
            (reading, interpolated) = (there, mixed);
            sample = nearest.map(SampleId::Volume);
        }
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
        probe.sample = sample;
        probe.interpolated = interpolated;
        if !silent {
            break;
        }
    }
    probe
}

impl Bound {
    /// What a plane says at a point of the scene, also where its mesh has moved away from: a volume
    /// has a value wherever the plane is.
    pub fn read_at(&self, probe: &Probe) -> Option<Probe> {
        let plane = self.plane.as_ref()?;
        let mut again = Probe {
            name: self.layer.info().name.as_str().into(),
            field: Some(self.layer.info().clone()),
            reading: NOTHING,
            sample: None,
            interpolated: false,
            ..probe.clone()
        };
        if let Some((reading, sample, mixed)) = plane.ask(probe.world) {
            again.reading = reading;
            again.sample = sample.map(SampleId::Volume);
            again.interpolated = mixed;
            return Some(again);
        }
        let mesh = self.part().place.own()?;
        // From a millimetre in front of the plane straight down to it.
        let n = plane.plane().normal();
        let far = plane.plane().distance(probe.world);
        if far.abs() > 1e-2 {
            return Some(again);
        }
        let candidate = Candidate {
            mesh,
            clip: None,
            cut_face: false,
            parts: vec![self],
        };
        let start = add(probe.world, scaled(n, 1.0));
        let hit = Picker::default().probe([candidate], start, scaled(n, -1.0));
        Some(hit.map_or(again, |(_, there)| there))
    }
}
