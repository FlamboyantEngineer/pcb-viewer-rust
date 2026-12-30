//! Surfaces that carry samples and are not drawn by the scene: triangles of the host, and the surface
//! of a body in triangles small enough for a field that bends.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ecad_field::geometry::{length, sub};
use ecad_field::{FieldError, Transform, V3};

use crate::scene3d::data::place_key;
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// Most triangles of one surface.
const MOST: usize = 1 << 22;

// Both the translation and the vertices go to the renderer as f32. Round
// the translation first so the offsets include the fractional remainder.
pub(super) fn local_origin(origin: V3) -> V3 {
    origin.map(|x| f64::from(x as f32))
}

/// A name for a surface that no scene has.
fn own_id() -> MeshId {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    MeshId {
        instance: u32::MAX,
        component: None,
        index: NEXT.fetch_add(1, Ordering::Relaxed),
    }
}

/// Triangles that carry results and are not a mesh of the scene.
#[derive(Debug, Clone, Copy)]
pub struct ResultSurface<'a> {
    /// A name for probes.
    pub name: &'a str,
    /// Corners, in a frame of their own.
    pub positions: &'a [[f32; 3]],
    /// Triangles.
    pub indices: &'a [u32],
    /// From that frame to the scene.
    pub transform: Transform,
    /// The mesh of the scene the results belong to.
    pub on: Option<MeshId>,
}

impl ResultSurface<'_> {
    fn mesh(&self) -> Result<CpuMesh, FieldError> {
        let len = self.positions.len();
        if let Some(&i) = self.indices.iter().find(|i| **i as usize >= len) {
            return Err(FieldError::Index {
                index: i as usize,
                len,
            });
        }
        if !self.indices.len().is_multiple_of(3) {
            return Err(FieldError::Length {
                expected: self.indices.len().next_multiple_of(3),
                got: self.indices.len(),
            });
        }
        if !self.positions.as_flattened().iter().all(|v| v.is_finite()) {
            return Err(FieldError::Transform);
        }
        let transform = self.transform.matrix().map(|v| v as f32);
        Ok(CpuMesh::plain(
            own_id(),
            self.name,
            self.positions,
            self.indices,
            transform,
        ))
    }
}

/// Triangles to put samples on, made once for all frames: layers share them, and the graphics memory
/// has them once.
///
/// A host's own triangles come from [`Self::new`]. The box of an IC has two triangles on each side and
/// corners only, so values at its vertices tell nothing of what is between them. [`Self::divided`]
/// gives points no farther apart than a step to take values at, on all sides. The body keeps its
/// shape, and is hidden and cut as before.
///
/// ```
/// use ecad_scene::field::{FieldLayer, SurfaceMesh, SurfaceSamples};
/// use ecad_scene::Scene3dData;
/// use ecad_field::{ColorScale, FieldInfo, Samples};
///
/// # fn show(scene: &Scene3dData, temperature: impl Fn([f64; 3]) -> f32) -> Result<(), ecad_field::FieldError> {
/// let mut layer = FieldLayer::new(scene, FieldInfo::default(), ColorScale::linear(20.0, 90.0)?);
/// for body in scene.meshes.iter().filter(|m| m.component.is_some()) {
///     let surface = SurfaceMesh::divided(scene, body.id, 0.25)?;
///     let values: Vec<f32> = surface.points().map(&temperature).collect();
///     layer.on(scene, &surface, SurfaceSamples::Vertices(Samples::new(values)))?;
/// }
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct SurfaceMesh {
    pub(super) mesh: Arc<CpuMesh>,
    /// The mesh of the scene it belongs to.
    pub(super) on: Option<MeshId>,
    pub(super) revision: u64,
    divided: bool,
}

impl SurfaceMesh {
    /// The triangles of the host, for results on another mesh than the one drawn.
    ///
    /// # Errors
    /// [`FieldError::Index`] for an index without a position or an `on` the scene lacks,
    /// [`FieldError::Length`] for indices that are not whole triangles and
    /// [`FieldError::Transform`] for a position that is not finite.
    pub fn new(scene: &Scene3dData, surface: &ResultSurface<'_>) -> Result<Self, FieldError> {
        if let Some(id) = surface.on.filter(|id| scene.mesh(*id).is_none()) {
            return Err(FieldError::Index {
                index: id.index as usize,
                len: scene.meshes.len(),
            });
        }
        Ok(Self {
            mesh: Arc::new(surface.mesh()?),
            on: surface.on,
            revision: scene.revision(),
            divided: false,
        })
    }

    /// Divides the triangles of a mesh of the scene until no edge is longer than `step` millimetres in
    /// the scene. Triangles that share an edge are divided at the same points, so there are no gaps
    /// between them. Corners at one place are one point, also where two sides meet: values that jump
    /// from one side to the next go on a surface of your own.
    ///
    /// # Errors
    /// [`FieldError::Index`] for a mesh the scene lacks, [`FieldError::Range`] for a step that is not a
    /// number above 0, [`FieldError::Size`] when it takes more than 4 million triangles and
    /// [`FieldError::Transform`] when a place is not finite.
    pub fn divided(scene: &Scene3dData, mesh: MeshId, step: f64) -> Result<Self, FieldError> {
        FieldError::check_above_zero(step)?;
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
        let made = CpuMesh::plain(own_id(), &from.name, &points.own, &done, from.transform);
        Ok(Self {
            mesh: Arc::new(made),
            on: Some(mesh),
            revision: scene.revision(),
            divided,
        })
    }

    /// The mesh of the scene it belongs to.
    pub fn mesh(&self) -> Option<MeshId> {
        self.on
    }

    /// Whether [`Self::divided`] found a triangle larger than the step. Otherwise the vertices of the mesh do as well
    /// ([`FieldLayer::on_vertices`](super::FieldLayer::on_vertices)).
    pub fn is_divided(&self) -> bool {
        self.divided
    }

    /// The points to give values for, in the scene and in the order of the samples.
    pub fn points(&self) -> impl ExactSizeIterator<Item = V3> {
        self.mesh.scene_points()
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
        *self.known.entry(place_key(p)).or_insert_with(|| {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{FieldLayer, SurfaceSamples};
    use ecad_field::{ColorScale, FieldInfo, Samples};

    /// PV-FIELD-3.4
    #[test]
    fn layers_share_the_triangles_of_a_prepared_surface() {
        let scene = Scene3dData::default();
        let of = |name| ResultSurface {
            name,
            positions: &[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            indices: &[0, 1, 2],
            transform: Transform::default(),
            on: None,
        };
        let surface = SurfaceMesh::new(&scene, &of("a")).unwrap();
        let frame = |value: f32| {
            let scale = ColorScale::linear(0.0, 1.0).unwrap();
            let mut layer = FieldLayer::new(&scene, FieldInfo::default(), scale);
            let samples = SurfaceSamples::Triangles(Samples::new(vec![value]));
            layer.on(&scene, &surface, samples).unwrap();
            let short = SurfaceSamples::Vertices(Samples::new(vec![value]));
            assert!(layer.on(&scene, &surface, short).is_err());
            layer
        };
        let (a, b) = (frame(0.0), frame(1.0));
        let mesh = |l: &FieldLayer| std::ptr::from_ref(l.own_surfaces().next().unwrap());
        assert_eq!(mesh(&a), mesh(&b));
        assert_eq!(b.own_surfaces().count(), 1);
        let other = SurfaceMesh::new(&scene, &of("b")).unwrap();
        assert_ne!(other.mesh.id, surface.mesh.id);
        let scene = Scene3dData::default().with_revision(7);
        let samples = SurfaceSamples::Triangles(Samples::new(vec![1.0]));
        let mut layer = a;
        assert_eq!(
            layer.on(&scene, &surface, samples),
            Err(FieldError::Revision)
        );
    }
}
