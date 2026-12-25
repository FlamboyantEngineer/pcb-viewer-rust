//! Taking values to every surface of a scene.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use ecad_field::{FieldError, Grid2, Plane, Reading, Samples, V3};

use super::{FieldLayer, SurfaceMesh, SurfaceSamples};
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// How far a surface may lie from the grid it shares: copper and its coating are within it.
const REACH: f64 = 0.12;

/// Asks a function for its values at the points where a surface needs them, so that a field that bends
/// within a large triangle is shown as it is.
///
/// What lies flat in a board gets a grid, which all layers at one height share. Other surfaces have
/// their large triangles divided ([`SurfaceMesh::divided`]), and where the triangles are small enough
/// the vertices are used. Keep it from frame to frame: the divided surfaces stay until there is a scene
/// of another revision. Clones share them.
///
/// ```
/// use ecad_egui::field::{FieldLayer, Sampler};
/// use ecad_egui::scene3d::Scene3dData;
/// use ecad_field::{ColorScale, FieldInfo, Samples};
///
/// # fn show(scene: &Scene3dData, sampler: &Sampler, temperature: impl Fn([f64; 3]) -> f32) -> Result<(), ecad_field::FieldError> {
/// let mut layer = FieldLayer::new(scene, FieldInfo::default(), ColorScale::linear(20.0, 90.0)?);
/// sampler.put(&mut layer, scene, scene.meshes.iter().map(|m| m.id), |points| {
///     Samples::new(points.map(&temperature).collect::<Vec<f32>>())
/// })?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct Sampler {
    along: usize,
    step: f64,
    divided: Arc<Mutex<Divided>>,
}

/// The surfaces for one revision. `None` for a mesh whose triangles are small enough.
#[derive(Debug, Default)]
struct Divided {
    revision: u64,
    surfaces: HashMap<MeshId, Option<SurfaceMesh>>,
}

impl Sampler {
    /// Grids with `along` samples on the longer side of the board, and points no farther apart than
    /// `step` millimetres on everything that is not flat in it.
    #[must_use]
    pub fn new(along: usize, step: f64) -> Self {
        Self {
            along,
            step,
            divided: Arc::default(),
        }
    }

    /// Puts values on meshes of the scene. `values` gives a sample for each point, in their order. It
    /// is asked once for each grid and each other surface.
    ///
    /// # Errors
    /// As [`SurfaceMesh::divided`], [`FieldLayer::on_grid`] and [`FieldLayer::on_vertices`], and
    /// [`FieldError::Range`] when there are not at least two samples along the board.
    pub fn put(
        &self,
        layer: &mut FieldLayer,
        scene: &Scene3dData,
        meshes: impl IntoIterator<Item = MeshId>,
        mut values: impl FnMut(&mut dyn ExactSizeIterator<Item = V3>) -> Samples,
    ) -> Result<(), FieldError> {
        let mut grids: Vec<(f64, Arc<Grid2>)> = Vec::new();
        for id in meshes {
            let mesh = scene.mesh(id).ok_or(FieldError::Index {
                index: id.index as usize,
                len: scene.meshes.len(),
            })?;
            if let Some((_, grid)) = grids.iter().find(|(z, _)| lies_at(mesh, *z)) {
                layer.on_grid(scene, id, grid, REACH)?;
            } else if let Some(z) = height(scene, mesh) {
                let points = self.grid(scene, z)?;
                let [across, along] = points.size();
                let mut at = (0..across * along).map(|i| points.position(i % across, i / across));
                let grid = Arc::new(points.with_samples(values(&mut at))?);
                layer.on_grid(scene, id, &grid, REACH)?;
                grids.push((z, grid));
            } else if let Some(surface) = self.surface(scene, id)? {
                let samples = values(&mut surface.points());
                layer.on(scene, &surface, SurfaceSamples::Vertices(samples))?;
            } else {
                layer.on_vertices(scene, id, values(&mut mesh.scene_points()))?;
            }
        }
        Ok(())
    }

    fn surface(&self, scene: &Scene3dData, id: MeshId) -> Result<Option<SurfaceMesh>, FieldError> {
        // A thread that failed leaves whole entries.
        let mut made = self.divided.lock().unwrap_or_else(PoisonError::into_inner);
        if made.revision != scene.revision() {
            *made = Divided {
                revision: scene.revision(),
                surfaces: HashMap::new(),
            };
        }
        if let Some(known) = made.surfaces.get(&id) {
            return Ok(known.clone());
        }
        let surface = SurfaceMesh::divided(scene, id, self.step)?;
        let surface = Some(surface).filter(SurfaceMesh::is_divided);
        made.surfaces.insert(id, surface.clone());
        Ok(surface)
    }

    /// The points of a level grid over the whole board, with no values yet.
    fn grid(&self, scene: &Scene3dData, z: f64) -> Result<Grid2, FieldError> {
        if self.along < 2 {
            return Err(FieldError::Range);
        }
        let board = scene.meshes.iter().filter(|m| m.id.component.is_none());
        let mut bounds = crate::scene3d::EMPTY_BOX;
        for mesh in board {
            crate::scene3d::grow(&mut bounds, mesh.bounds.0);
            crate::scene3d::grow(&mut bounds, mesh.bounds.1);
        }
        let from = [0, 1].map(|k| f64::from(bounds.0[k]));
        let size = [0, 1].map(|k| f64::from(bounds.1[k] - bounds.0[k]));
        let step = size[0].max(size[1]) / (self.along - 1) as f64;
        let count = size.map(|s| (s / step).ceil() as usize + 1);
        let plane = Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0])?;
        let to = [from[0] + size[0], from[1] + size[1]];
        Grid2::over(&plane, from, to, count, |_| Reading::Value(0.0_f32))
    }
}

/// Whether all of a mesh of a board is in reach of a grid at height `z`.
fn lies_at(mesh: &CpuMesh, z: f64) -> bool {
    let ends = [mesh.bounds.0[2], mesh.bounds.1[2]];
    mesh.id.component.is_none() && ends.iter().all(|v| (f64::from(*v) - z).abs() < REACH)
}

/// The height of the grid for a mesh that lies flat in a board: a face of the board, or its own.
fn height(scene: &Scene3dData, mesh: &CpuMesh) -> Option<f64> {
    let half = f64::from(scene.thickness) / 2.0;
    let own = f64::from(f32::midpoint(mesh.bounds.0[2], mesh.bounds.1[2]));
    [half, -half, own].into_iter().find(|z| lies_at(mesh, *z))
}
