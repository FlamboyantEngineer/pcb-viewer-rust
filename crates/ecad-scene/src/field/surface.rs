//! Surfaces that carry samples and are not drawn by the scene: triangles of the host, and the surface
//! of a body in triangles small enough for a field that bends.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use ecad_field::geometry::{length, sub};
use ecad_field::{FieldError, Transform, V3};

use super::layer::{Placed, after};
use crate::scene3d::data::place_key;
use crate::scene3d::instance::exact;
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
    /// Where its instance was.
    placed: Placed,
    /// Whether it is the surface of a mesh of the scene, and whether some triangle was larger than the step.
    pub(super) divides: bool,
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
            placed: Placed::of(scene, surface.on),
            divides: false,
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
        let all: Vec<[u32; 3]> = (from.indices.as_chunks::<3>().0.iter())
            .filter_map(|t| {
                let [a, b, c] = t.map(|i| corners.get(i as usize).copied());
                Some([a?, b?, c?])
            })
            .collect();
        let divided = all.iter().any(|t| points.longest(*t, step).is_some());
        let done = if divided {
            points.divided(&all, step)?
        } else {
            all
        };
        let done = done.as_flattened();
        let made = CpuMesh::plain(own_id(), &from.name, &points.own, done, from.transform);
        Ok(Self {
            mesh: Arc::new(made),
            on: Some(mesh),
            revision: scene.revision(),
            placed: Placed::of(scene, Some(mesh)),
            divides: true,
            divided,
        })
    }

    /// The same triangles where the instance of its mesh is now. They keep their lists.
    pub(super) fn in_scene(&self, scene: &Scene3dData) -> Self {
        let mut here = self.clone();
        if let Some(travel) = self.placed.travel(scene) {
            let mut mesh = CpuMesh::clone(&self.mesh);
            // A divided surface has the frame of its mesh, to the last bit in every frame of a field.
            let of_mesh = self.on.filter(|_| self.divides);
            mesh.transform = of_mesh
                .and_then(|id| scene.mesh(id))
                .map_or_else(|| after(&travel, &mesh.transform), |m| m.transform);
            mesh.bounds = exact(&mesh, &mesh.transform);
            here.mesh = Arc::new(mesh);
            here.placed = Placed::of(scene, self.on);
        }
        here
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

    /// The points to give values for, in the scene as it was when this was made and in the order of the
    /// samples.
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

    /// The point in the middle of an edge. It depends on the edge alone, so both triangles beside it
    /// get the same. `None` when single precision does not tell it from the ends.
    fn middle(&mut self, a: u32, b: u32) -> Option<u32> {
        let [from, to] = [a, b].map(|i| self.own[i as usize]);
        let middle = self.at([0, 1, 2].map(|k| f32::midpoint(from[k], to[k])));
        (middle != a && middle != b).then_some(middle)
    }

    /// The longest edge of a triangle that is longer than the step, and the corner across from it.
    fn longest(&self, [a, b, c]: [u32; 3], step: f64) -> Option<[u32; 3]> {
        let edges = [[a, b, c], [b, c, a], [c, a, b]].map(|edge| {
            let [p, q] = [edge[0], edge[1]].map(|i| self.scene[i as usize]);
            (length(sub(p, q)), edge)
        });
        let long = edges.into_iter().filter(|(length, _)| *length > step);
        long.max_by(|x, y| x.0.total_cmp(&y.0))
            .map(|(_, edge)| edge)
    }

    /// The triangles cut along a raster, and then halved where an edge is still longer than the step.
    ///
    /// A raster gives a long, thin triangle as many pieces as it is steps long. Halving it from the start
    /// gives up to the square of that. What lies flat along two axes of its frame needs no halving after
    /// it. Where an edge is cut follows from the edge alone in both, so there is no gap beside it.
    fn divided(&mut self, all: &[[u32; 3]], step: f64) -> Result<Vec<[u32; 3]>, FieldError> {
        // A square of this side has a diagonal just under the step.
        let sides = self.place.axes().map(|axis| 0.7 * step / length(axis));
        let mut done = Vec::with_capacity(all.len() * 3);
        let mut pieces = Vec::new();
        let mut open = Vec::new();
        for triangle in all {
            pieces.push((triangle.to_vec(), 0));
            while let Some((piece, axis)) = pieces.pop() {
                if let Some(side) = sides.get(axis) {
                    let most = MOST.saturating_sub(done.len() + pieces.len());
                    self.cut(piece, axis, *side, most, &mut pieces)?;
                    continue;
                }
                let fan = piece[1..].windows(2).map(|w| [piece[0], w[0], w[1]]);
                // Rounding can put a cut on a corner.
                open.extend(fan.filter(|[a, b, c]| a != b && b != c && c != a));
                while let Some(part) = open.pop() {
                    if done.len() + open.len() >= MOST {
                        return Err(FieldError::Size);
                    }
                    let halves = self.longest(part, step).and_then(|[from, to, across]| {
                        let middle = self.middle(from, to)?;
                        Some([[from, middle, across], [middle, to, across]])
                    });
                    match halves {
                        Some(halves) => open.extend(halves),
                        None => done.push(part),
                    }
                }
            }
        }
        Ok(done)
    }

    /// Cuts a convex piece at each multiple of `side` along an axis of the frame, into no more than `most`.
    /// The pieces are to be cut along the next axis.
    fn cut(
        &mut self,
        mut piece: Vec<u32>,
        axis: usize,
        side: f64,
        most: usize,
        pieces: &mut Vec<(Vec<u32>, usize)>,
    ) -> Result<(), FieldError> {
        let along = |points: &Self, i: u32| points.own[i as usize][axis];
        let ends = piece.iter().map(|i| along(self, *i));
        let (mut low, high) = ends.fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), v| {
            (low.min(v), high.max(v))
        });
        let [first, last] = [low, high].map(|v| (f64::from(v) / side).floor());
        if last - first >= most as f64 {
            return Err(FieldError::Size);
        }
        for i in 1..=(last - first) as usize {
            let at = ((first + i as f64) * side) as f32;
            if !(low < at && at < high) {
                continue;
            }
            let (mut below, mut above) = (Vec::new(), Vec::new());
            let mut from = piece[piece.len() - 1];
            for &to in &piece {
                let [a, b] = [from, to].map(|i| along(self, i));
                if a < at && at < b || b < at && at < a {
                    // From the lower end, whichever way round the piece goes.
                    let (p, q) = if a < b { (from, to) } else { (to, from) };
                    let [p, q] = [p, q].map(|i| self.own[i as usize].map(f64::from));
                    let share = (f64::from(at) - p[axis]) / (q[axis] - p[axis]);
                    let mut there = [0, 1, 2].map(|k| (p[k] + share * (q[k] - p[k])) as f32);
                    there[axis] = at;
                    let there = self.at(there);
                    below.push(there);
                    above.push(there);
                }
                if b <= at {
                    below.push(to);
                }
                if b >= at {
                    above.push(to);
                }
                from = to;
            }
            pieces.push((below, axis + 1));
            (piece, low) = (above, at);
        }
        pieces.push((piece, axis + 1));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{FieldLayer, SurfaceSamples};
    use ecad_field::{ColorScale, FieldInfo, Samples};

    /// PV-FIELD-3.6: between many holes the faces of a board are long, thin triangles.
    #[test]
    fn a_drilled_plate_is_divided_by_its_area_and_its_edges_and_has_no_gaps() {
        use ecad_field::geometry::cross;
        use pcb_scene3d::Material;
        use pcb_scene3d::mesh::{Mesh, circle};
        let square = [[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]];
        let mut rings = vec![square.to_vec()];
        for i in 0..400 {
            let at = [i % 20, i / 20].map(|k| f64::from(k) * 5.0 - 47.3);
            rings.push(circle(at, 1.2, 24));
        }
        let mut plate = Mesh::new("plate", 0);
        plate.prism(&rings, -0.8, 0.8);
        let material = Material::from_srgb_f32("m", [0.5; 4], 0.5, 0.5);
        let one = Scene3dData::from_meshes([(plate, material)]);
        let pose = crate::assembly::Pose {
            position: [5.0, 6.0, 7.0],
            rotation: [30.0, 40.0, 50.0],
        };
        let mut turned = Scene3dData::default();
        (turned.append(&one, &pose.transform().unwrap(), 1, 0)).unwrap();
        for (scene, step) in [(&one, 1.0), (&turned, 2.0)] {
            let surface = SurfaceMesh::divided(scene, scene.meshes[0].id, step).unwrap();
            let size = |mesh: &CpuMesh| {
                let (mut area, mut edges) = (0.0, Vec::new());
                let corners = (0..mesh.indices.len() / 3).filter_map(|i| mesh.triangle(i));
                for [a, b, c] in corners {
                    area += length(cross(sub(b, a), sub(c, a))) / 2.0;
                    edges.extend([[a, b], [b, c], [c, a]]);
                }
                (area, edges)
            };
            let (whole, before) = size(&scene.meshes[0]);
            let (area, edges) = size(&surface.mesh);
            assert!((area - whole).abs() < 1e-3 * whole, "{area} of {whole}");
            let long = |[a, b]: &[V3; 2]| length(sub(*a, *b));
            assert!(edges.iter().all(|e| long(e) < step * 1.000_01));
            let around: f64 = before.iter().map(long).sum();
            let most = 2.5 * (area / (step * step) + around / step + before.len() as f64 / 3.0);
            let count = edges.len() / 3;
            assert!((count as f64) < most, "{count} triangles, not {most:.0}");

            // Each edge has a triangle on the other side of it, which runs the other way.
            let mut open: HashMap<[[u32; 3]; 2], i32> = HashMap::new();
            for [a, b] in edges
                .iter()
                .map(|e| e.map(|p| place_key(p.map(|v| v as f32))))
            {
                assert_ne!(a, b);
                let (key, way) = if a < b { ([a, b], 1) } else { ([b, a], -1) };
                *open.entry(key).or_default() += way;
            }
            assert_eq!(open.values().filter(|n| **n != 0).count(), 0);
        }
    }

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
