//! The surface of a body in triangles small enough for a field that bends.

use std::collections::HashMap;
use std::sync::Arc;

use ecad_field::geometry::{length, sub};
use ecad_field::{FieldError, Samples, Transform, V3};

use super::layer::{FieldLayer, OWN, Part, Place, SurfaceSamples};
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// Most triangles of one surface.
const MOST: usize = 1 << 22;

/// A mesh of the scene with its large triangles divided, to carry values on every side of a body.
///
/// The box of an IC has two triangles on each side and corners only, so values at its vertices tell
/// nothing of what is between them. This gives points no farther apart than a step to take values at,
/// on all sides. The body keeps its shape, and is hidden and cut as before.
///
/// Make it once for a body and use it for every frame: layers share it, and the graphics memory has it
/// once.
///
/// ```
/// use ecad_egui::field::{FieldLayer, FineSurface};
/// use ecad_egui::scene3d::Scene3dData;
/// use ecad_field::{ColorScale, FieldInfo, Samples};
///
/// # fn show(scene: &Scene3dData, temperature: impl Fn([f64; 3]) -> f32) -> Result<(), ecad_field::FieldError> {
/// let mut layer = FieldLayer::new(scene, FieldInfo::default(), ColorScale::linear(20.0, 90.0)?);
/// for body in scene.meshes.iter().filter(|m| m.component.is_some()) {
///     let surface = FineSurface::of(scene, body.id, 0.25)?;
///     let values: Vec<f32> = surface.points().map(&temperature).collect();
///     layer.on_fine(scene, &surface, Samples::new(values))?;
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct FineSurface {
    mesh: Arc<CpuMesh>,
    of: MeshId,
    revision: u64,
    divided: bool,
}

impl FineSurface {
    /// Divides the triangles of a mesh until no edge is longer than `step` millimetres in the scene.
    /// Triangles that share an edge are divided at the same points, so there are no gaps between them.
    /// Corners at one place are one point, also where two sides meet: values that jump from one side
    /// to the next go on a surface of your own ([`FieldLayer::on_surface`]).
    ///
    /// # Errors
    /// [`FieldError::Index`] for a mesh the scene lacks, [`FieldError::Range`] for a step that is not a
    /// number above 0, [`FieldError::Size`] when it takes more than 4 million triangles and
    /// [`FieldError::Transform`] when a place is not finite.
    pub fn of(scene: &Scene3dData, mesh: MeshId, step: f64) -> Result<Self, FieldError> {
        if !(step.is_finite() && step > 0.0) {
            return Err(FieldError::Range);
        }
        let from = scene.mesh(mesh).ok_or(FieldError::Index {
            index: mesh.index as usize,
            len: scene.meshes.len(),
        })?;
        let place = Transform::new(from.transform.map(f64::from))?;
        let mut points = Points::new(place);
        let corners: Vec<u32> = from.positions().map(|p| points.at(p)).collect();
        if !points.scene.as_flattened().iter().all(|v| v.is_finite()) {
            return Err(FieldError::Transform);
        }
        let mut open: Vec<[u32; 3]> = (from.indices.as_chunks::<3>().0.iter())
            .filter_map(|t| {
                let [a, b, c] = t.map(|i| corners.get(i as usize).copied());
                Some([a?, b?, c?])
            })
            .collect();
        let before = open.len();
        let mut done = Vec::with_capacity(before * 3);
        while let Some(triangle) = open.pop() {
            if done.len() / 3 + open.len() >= MOST {
                return Err(FieldError::Size);
            }
            points.divide(triangle, step, &mut open, &mut done);
        }
        let divided = done.len() / 3 != before;
        let id = MeshId {
            instance: OWN,
            component: None,
            index: 0,
        };
        let made = CpuMesh::plain(id, &from.name, &points.own, &done, from.transform);
        Ok(Self {
            mesh: Arc::new(made),
            of: mesh,
            revision: scene.revision(),
            divided,
        })
    }

    /// The mesh it was made of.
    pub fn mesh(&self) -> MeshId {
        self.of
    }

    /// Whether any triangle was larger than the step. Otherwise the vertices of the mesh do as well
    /// ([`FieldLayer::on_vertices`]).
    pub fn is_divided(&self) -> bool {
        self.divided
    }

    /// The points to give values for, in the scene and in the order of the samples.
    pub fn points(&self) -> impl ExactSizeIterator<Item = V3> {
        let m = self.mesh.transform.map(f64::from);
        self.mesh.positions().map(move |p| {
            let [x, y, z] = p.map(f64::from);
            [0, 1, 2].map(|k| m[k] * x + m[4 + k] * y + m[8 + k] * z + m[12 + k])
        })
    }
}

/// Points of a surface, each once.
struct Points {
    place: Transform,
    own: Vec<[f32; 3]>,
    scene: Vec<V3>,
    known: HashMap<[u32; 3], u32>,
}

impl Points {
    fn new(place: Transform) -> Self {
        Self {
            place,
            own: Vec::new(),
            scene: Vec::new(),
            known: HashMap::new(),
        }
    }

    fn at(&mut self, p: [f32; 3]) -> u32 {
        // So that -0 is at the place of 0.
        let p = p.map(|v| v + 0.0);
        *self.known.entry(p.map(f32::to_bits)).or_insert_with(|| {
            self.own.push(p);
            self.scene.push(self.place.point(p.map(f64::from)));
            (self.own.len() - 1) as u32
        })
    }

    /// The point in the middle of an edge that is longer than the step. It depends on the edge alone,
    /// so both triangles beside it get the same.
    fn middle(&mut self, a: u32, b: u32, step: f64) -> Option<u32> {
        let [from, to] = [a, b].map(|i| self.scene[i as usize]);
        if length(sub(from, to)) <= step {
            return None;
        }
        let [from, to] = [a, b].map(|i| self.own[i as usize]);
        let middle = self.at([0, 1, 2].map(|k| f32::midpoint(from[k], to[k])));
        // Closer than single precision tells apart.
        (middle != a && middle != b).then_some(middle)
    }

    fn divide(
        &mut self,
        [a, b, c]: [u32; 3],
        step: f64,
        open: &mut Vec<[u32; 3]>,
        done: &mut Vec<u32>,
    ) {
        let halves = [(a, b), (b, c), (c, a)].map(|(p, q)| self.middle(p, q, step));
        match halves {
            [None, None, None] => done.extend([a, b, c]),
            [Some(ab), Some(bc), Some(ca)] => {
                open.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
            }
            [Some(ab), None, None] => open.extend([[a, ab, c], [ab, b, c]]),
            [None, Some(bc), None] => open.extend([[b, bc, a], [bc, c, a]]),
            [None, None, Some(ca)] => open.extend([[c, ca, b], [ca, a, b]]),
            [Some(ab), Some(bc), None] => open.extend([[ab, b, bc], [a, ab, bc], [a, bc, c]]),
            [None, Some(bc), Some(ca)] => open.extend([[bc, c, ca], [b, bc, ca], [b, ca, a]]),
            [Some(ab), None, Some(ca)] => open.extend([[ca, a, ab], [c, ca, ab], [c, ab, b]]),
        }
    }
}

impl FieldLayer {
    /// Puts a value on every point of a [`FineSurface`], mixed over its triangles. It is shown, hidden
    /// and cut with the mesh it was made of, and probes name that mesh.
    ///
    /// # Errors
    /// As [`Self::on_vertices`].
    pub fn on_fine(
        &mut self,
        scene: &Scene3dData,
        surface: &FineSurface,
        values: Samples,
    ) -> Result<(), FieldError> {
        if [surface.revision, scene.revision()] != [self.revision(); 2] {
            return Err(FieldError::Revision);
        }
        let samples = SurfaceSamples::Vertices(values);
        samples.check(&surface.mesh)?;
        self.parts.push(Part {
            place: Place::Own {
                mesh: Arc::clone(&surface.mesh),
                on: Some(surface.of),
            },
            samples,
        });
        Ok(())
    }
}
