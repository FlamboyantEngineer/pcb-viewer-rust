//! What is under a ray, and what the fields say there.

use std::borrow::Borrow;
use std::sync::Arc;

use ecad_field::geometry::{add, cross, dot, length, scaled, sub};
use ecad_field::{FieldInfo, Reading, Transform, V3, Validity};

use super::layer::{FieldLayer, Part, Place, Placed};
use super::places::mixed;
use super::plane::{FieldPlane, NOTHING};
use crate::scene3d::picking::{self, Picker};
use crate::scene3d::{Clip, CpuMesh, MeshId, Scene3dData};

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
pub struct Bound {
    /// The layer.
    pub layer: Arc<FieldLayer>,
    /// Its place among the parts of the layer.
    pub part: usize,
    /// The part as it is now, when its samples had to move with its instance.
    moved: Option<Arc<Part>>,
    /// Index in the scene. `None` for a surface that depends on no mesh.
    pub mesh: Option<usize>,
    /// The plane that the layer is of.
    pub plane: Option<Arc<FieldPlane>>,
}

impl Bound {
    /// The place and its samples.
    pub fn part(&self) -> &Part {
        let as_made = || &self.layer.parts()[self.part];
        self.moved.as_deref().unwrap_or_else(as_made)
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

    /// It alone as a surface that a ray may meet. `None` when the scene has not got its mesh.
    pub fn candidate<'a>(
        &'a self,
        scene: &'a Scene3dData,
        clip: Option<&'a Clip>,
    ) -> Option<Candidate<'a>> {
        Some(Candidate {
            mesh: self.surface(scene)?,
            clip: self.clip(scene, clip),
            cut_face: false,
            parts: vec![self],
        })
    }

    /// Whether the layer brought the surface.
    pub fn is_own(&self) -> bool {
        matches!(self.part().place, Place::Own { .. })
    }
}

/// Finds the meshes of the layers in a scene. Parts whose mesh is filtered out are left out, and
/// so are layers made for another scene. Grids and divided surfaces are where the instance of their mesh
/// took them, so that what is drawn and what is read are the same.
pub fn bind(scene: &Scene3dData, layers: &[Arc<FieldLayer>]) -> Vec<Bound> {
    let shown = layers
        .iter()
        .filter(|l| l.visible && l.revision() == scene.revision());
    let mut bound = Vec::new();
    for layer in shown {
        for (part, p) in layer.parts().iter().enumerate() {
            // Triangles that a host gave do not go along when the instance of their mesh moves.
            let waits = match p.place {
                Place::Own {
                    on: Some(_),
                    follows: false,
                    ..
                } => !p.placed.is_arranged_as(&Placed::of(scene, None)),
                Place::Own { .. } | Place::Mesh(_) => false,
            };
            let is_stale =
                || layer.outlines().is_some() && layer.arrangement() != scene.arrangement();
            if waits || is_stale() {
                continue;
            }
            let mesh = match p.place {
                Place::Mesh(id) | Place::Own { on: Some(id), .. } => match scene.mesh_index(id) {
                    Some(i) => Some(i),
                    None => continue,
                },
                Place::Own { on: None, .. } => None,
            };
            let Ok(moved) = p.moved(scene).transpose() else {
                continue;
            };
            bound.push(Bound {
                layer: Arc::clone(layer),
                part,
                moved: moved.map(Arc::new),
                mesh,
                plane: None,
            });
        }
    }
    bound
}

/// As [`bind`], for planes. One that was made while the instances were elsewhere is left out.
pub fn bind_planes(scene: &Scene3dData, planes: &[Arc<FieldPlane>]) -> Vec<Bound> {
    (planes.iter())
        .filter(|plane| plane.layer().arrangement() == scene.arrangement())
        .flat_map(|plane| {
            let bound = bind(scene, std::slice::from_ref(plane.layer()));
            bound.into_iter().map(|b| Bound {
                plane: Some(Arc::clone(plane)),
                ..b
            })
        })
        .collect()
}

/// A surface that a ray may meet, with the fields drawn on it.
pub type Candidate<'a> = picking::Candidate<'a, Bound>;

/// What the nearest of the surfaces on the ray says there, with the distance ([`Picker::place`]).
pub fn probe<'a, C: Borrow<Candidate<'a>>>(
    picker: &mut Picker,
    candidates: impl IntoIterator<Item = C>,
    origin: V3,
    dir: V3,
) -> Option<(f64, Probe)> {
    let (distance, spot, on) = picker.place(candidates, origin, dir)?;
    let on = on.borrow();
    let mut probe = read(on.mesh, &on.parts, spot.triangle, spot.weights)?;
    probe.cut_face = on.cut_face;
    Some((distance, probe))
}

/// A place this near to another, in millimetres, is the same.
const SAME: f64 = 1e-3;

/// How much each corner counts at the point of a triangle nearest to `p`, which lies in or close to
/// the triangle. `None` for one without an area.
fn weights_at(p: V3, [a, b, c]: [V3; 3]) -> Option<[f64; 3]> {
    let (ab, ac, to) = (sub(b, a), sub(c, a), sub(p, a));
    let normal = cross(ab, ac);
    let area = dot(normal, normal);
    if area == 0.0 {
        return None;
    }
    let (u, v) = (
        dot(cross(to, ac), normal) / area,
        dot(cross(ab, to), normal) / area,
    );
    let inside = [1.0 - u - v, u, v].map(|w| w.max(0.0));
    let sum: f64 = inside.iter().sum();
    Some(inside.map(|w| w / sum))
}

/// The triangle of `mesh` at a point of the scene and how much each of its corners counts there.
/// `known` is where it was before, which holds as long as the triangles are the same. `None` when
/// the surface is not there.
pub fn locate(mesh: &CpuMesh, at: V3, known: (u32, [f64; 3])) -> Option<(u32, [f64; 3])> {
    let place = Transform::new(mesh.transform.map(f64::from)).ok()?;
    let off = |c: [V3; 3], weights| length(sub(place.point(mixed(c, weights)), at));
    let (primitive, weights) = known;
    if mesh
        .triangle(primitive as usize)
        .is_some_and(|c| off(c, weights) <= SAME)
    {
        return Some(known);
    }
    let back = place.inverse();
    let own = back.point(at);
    let reach = (back.axes().iter()).fold(0.0, |sum, axis| sum + SAME * length(*axis));
    let mut best: Option<(f64, usize, [f64; 3])> = None;
    for i in 0..mesh.indices.len() / 3 {
        let Some(corners) = mesh.triangle(i) else {
            continue;
        };
        let beside = (0..3).any(|k| {
            let side = corners.map(|c| c[k] - own[k]);
            side.iter().all(|d| *d > reach) || side.iter().all(|d| *d < -reach)
        });
        if beside {
            continue;
        }
        let Some(weights) = weights_at(own, corners) else {
            continue;
        };
        let off = off(corners, weights);
        if off <= SAME && best.is_none_or(|(least, _, _)| off < least) {
            best = Some((off, i, weights));
        }
    }
    best.map(|(_, i, weights)| (i as u32, weights))
}

impl Probe {
    /// Where its place is in `scene` now: with its mesh, when that was moved. `None` when the mesh is
    /// not there.
    #[doc(hidden)]
    pub fn place(&self, scene: &Scene3dData) -> Option<V3> {
        let Some(id) = self.mesh else {
            return Some(self.world);
        };
        let place = Transform::new(scene.mesh(id)?.transform.map(f64::from));
        Some(place.map_or(self.local, |t| t.point(self.local)))
    }

    /// The same with [`Self::local`] in the frame of the mesh it names, also when it was found on a cut
    /// face or a surface of a layer, which have frames of their own.
    #[doc(hidden)]
    #[must_use]
    pub fn within(mut self, scene: &Scene3dData) -> Self {
        let mesh = self.mesh.and_then(|id| scene.mesh(id));
        if let Some(place) = mesh.and_then(|m| Transform::new(m.transform.map(f64::from)).ok()) {
            self.local = place.inverse().point(self.world);
        }
        self
    }
}

/// What the topmost part with something to say says at a place of `mesh`. `None` for a triangle that
/// it does not have.
pub fn read(mesh: &CpuMesh, parts: &[&Bound], primitive: u32, weights: [f64; 3]) -> Option<Probe> {
    let local = mixed(mesh.triangle(primitive as usize)?, weights);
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
        let (mut reading, mut sample, mut interpolated) = part.samples.read(
            mesh,
            primitive as usize,
            weights,
            world,
            bound.layer.scale(),
        );
        if let Some(source) = &bound.layer.elements {
            let (hit, mixed) = source.hit(primitive, weights)?;
            reading = hit.reading;
            sample = Some(SampleId::Cell(hit.location.element as u32));
            interpolated = mixed;
        }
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
    Some(probe)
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
        let hit = self::probe(&mut Picker::default(), [candidate], start, scaled(n, -1.0));
        Some(hit.map_or(again, |(_, there)| there))
    }
}
