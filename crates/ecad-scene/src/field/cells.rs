//! Carry original cell IDs to the triangles that the existing renderer draws and probes.

use std::sync::Arc;

use ecad_field::cells::{CellTriangle, MAX_TRIANGLES};
use ecad_field::geometry::{around, sub};
use ecad_field::{
    CellField, CellMesh, ColorScale, FieldError, Plane, Transform, V3, Volume, plane_box,
};

use super::{FieldLayer, FieldPlane, ResultSurface, SurfaceMesh, SurfaceSamples};
use crate::scene3d::{MeshId, Scene3dData};

// The renderer stores both the translation and the vertices as f32. Choose an exactly
// representable translation before rounding offsets, so thin cells survive far from zero.
pub(super) fn cell_frame([low, high]: [V3; 2]) -> Result<Transform, FieldError> {
    let origin = std::array::from_fn(|i| {
        let nearest = 0.0_f64.clamp(low[i], high[i]);
        f64::from(nearest.trunc() as f32)
    });
    Transform::of_axes(Transform::IDENTITY.axes(), origin)
}

struct Triangles {
    corners: Vec<[f32; 3]>,
    indices: Vec<u32>,
    cells: Vec<u32>,
    transform: Transform,
}

impl Triangles {
    fn new(pieces: &[CellTriangle], transform: Transform) -> Self {
        let origin = transform.point([0.; 3]);
        let mut out = Self {
            corners: Vec::with_capacity(pieces.len() * 3),
            indices: Vec::with_capacity(pieces.len() * 3),
            cells: Vec::with_capacity(pieces.len()),
            transform,
        };
        for piece in pieces {
            out.cells.push(piece.cell as u32);
            for p in piece.corners {
                out.indices.push(out.corners.len() as u32);
                out.corners.push(sub(p, origin).map(|x| x as f32));
            }
        }
        out
    }

    fn surface<'a>(&'a self, name: &'a str, on: Option<MeshId>) -> ResultSurface<'a> {
        ResultSurface {
            name,
            positions: &self.corners,
            indices: &self.indices,
            transform: self.transform,
            on,
        }
    }
}

/// The portions of scene meshes within occupied cells. Build once for a placement and share
/// with every frame and quantity of the same [`CellMesh`]. No samples are interpolated.
#[derive(Debug, Clone)]
pub struct CellSurface {
    cells: CellMesh,
    arrangement: u64,
    parts: Vec<(SurfaceMesh, Arc<[u32]>)>,
}

fn check(scene: &Scene3dData, field: &CellField, scale: &ColorScale) -> Result<(), FieldError> {
    if scene.revision() != field.mesh().revision() {
        return Err(FieldError::Revision);
    }
    if !scale.unit().is_empty() && scale.unit() != field.info().unit {
        return Err(FieldError::Range);
    }
    Ok(())
}

impl CellSurface {
    /// Clip the selected scene meshes to the occupied cells in scene millimetres.
    /// Each piece follows the visibility of its mesh.
    ///
    /// # Errors
    /// [`FieldError::Revision`] for another scene revision, [`FieldError::Index`] for a missing
    /// mesh or vertex, and as [`CellMesh::clip`] for the surface as a whole.
    pub fn new(
        scene: &Scene3dData,
        cells: &CellMesh,
        meshes: impl IntoIterator<Item = MeshId>,
    ) -> Result<Self, FieldError> {
        if scene.revision() != cells.revision() {
            return Err(FieldError::Revision);
        }
        let mut parts = Vec::new();
        let mut remaining = MAX_TRIANGLES;
        for id in meshes {
            let mesh = scene.mesh(id).ok_or(FieldError::Index {
                index: id.index as usize,
                len: scene.meshes.len(),
            })?;
            let positions = mesh.positions().len();
            if let Some(&index) = mesh.indices.iter().find(|&&i| i as usize >= positions) {
                return Err(FieldError::Index {
                    index: index as usize,
                    len: positions,
                });
            }
            let (triangles, rest) = mesh.indices.as_chunks::<3>();
            if !rest.is_empty() {
                return Err(FieldError::Length {
                    expected: mesh.indices.len().next_multiple_of(3),
                    got: mesh.indices.len(),
                });
            }
            // Compose from the original transforms. The matrix for drawing has already
            // rounded the world placement to floats and can miss a coincident face.
            let place = scene
                .instance_transform(id.instance)
                .after(&scene.place_in_instance(mesh));
            let world = triangles
                .iter()
                .filter_map(|&ids| mesh.corners(ids))
                .map(|t| t.map(|p| place.point(p)));
            let pieces = cells.clip(world)?;
            if pieces.is_empty() {
                continue;
            }
            remaining = remaining
                .checked_sub(pieces.len())
                .ok_or(FieldError::Size)?;
            // The occupied strip can be much narrower than the original surface.
            // Base its frame on the clipped pieces, before rounding any corners.
            let bounds = around(pieces.iter().flat_map(|piece| piece.corners));
            let drawn = Triangles::new(&pieces, cell_frame(bounds)?);
            let surface = SurfaceMesh::new(scene, &drawn.surface(&mesh.name, Some(id)))?;
            parts.push((surface, drawn.cells.into()));
        }
        Ok(Self {
            cells: cells.clone(),
            arrangement: scene.arrangement(),
            parts,
        })
    }

    /// Put one frame on the shared triangles.
    ///
    /// # Errors
    /// [`FieldError::Revision`] for changed geometry, placement or a different cell index.
    /// [`FieldError::Range`] for a scale in another unit.
    pub fn layer(
        &self,
        scene: &Scene3dData,
        field: &CellField,
        scale: ColorScale,
    ) -> Result<FieldLayer, FieldError> {
        check(scene, field, &scale)?;
        if self.arrangement != scene.arrangement()
            || !std::ptr::eq(self.cells.cells(), field.mesh().cells())
        {
            return Err(FieldError::Revision);
        }
        let mut layer = FieldLayer::new(scene, field.info().clone(), scale);
        for (surface, ids) in &self.parts {
            let samples = SurfaceSamples::Cells {
                values: field.samples().clone(),
                of_triangle: Arc::clone(ids),
            };
            layer.on(scene, surface, samples)?;
        }
        Ok(layer)
    }
}

impl FieldPlane {
    /// The exact cell polygons cut by a plane, without a display grid. Returns `None`
    /// when no occupied volume meets the plane. As on a [`CellSurface`], the triangles
    /// carry the original sample IDs. Change frames with [`Self::with_samples`].
    ///
    /// # Errors
    /// [`FieldError::Revision`] for changed geometry, [`FieldError::Range`] for another scale unit,
    /// and as [`CellMesh::clip`] and [`Self::mesh`].
    pub fn cells(
        scene: &Scene3dData,
        field: &CellField,
        scale: ColorScale,
        plane: &Plane,
    ) -> Result<Option<Self>, FieldError> {
        check(scene, field, &scale)?;
        let Some(([x, y], [u, v])) = plane_box(field.bounds(), plane) else {
            return Ok(None);
        };
        let [a, b, c, d] = [[x, y], [u, y], [u, v], [x, v]].map(|p| plane.point(p));
        let pieces = field.mesh().clip([[a, b, c], [a, c, d]])?;
        if pieces.is_empty() {
            return Ok(None);
        }
        let mut drawn = Triangles::new(&pieces, cell_frame(field.bounds())?);
        let samples = SurfaceSamples::Cells {
            values: field.samples().clone(),
            of_triangle: std::mem::take(&mut drawn.cells).into(),
        };
        let surface = drawn.surface(&field.info().name, None);
        Self::mesh(scene, field.info().clone(), scale, plane, &surface, samples).map(Some)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{SampleId, pick};
    use ecad_field::{Cuboid, FieldInfo, Samples};
    use pcb_scene3d::{Scene, SceneLayer, mesh::Mesh};

    fn sample_scene() -> (Scene3dData, CellField, ColorScale) {
        let mut sheet = Mesh::new("section", 0).on(SceneLayer::TopCopper);
        sheet.triangle([-2., -1., 0.], [2., -1., 0.], [2., 1., 0.]);
        sheet.triangle([-2., -1., 0.], [2., 1., 0.], [-2., 1., 0.]);
        let scene = Scene3dData::board_only(&Scene {
            meshes: vec![sheet],
            ..Scene::default()
        });
        let cells = [-1.5, -0.5, 1.5].map(|x| Cuboid {
            center_mm: [x, 0., 0.],
            axes: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            size_mm: [1., 2., 1.],
        });
        let mesh = CellMesh::new(scene.revision(), cells.to_vec()).unwrap();
        let info = FieldInfo {
            id: "t".into(),
            name: "Temperature".into(),
            unit: "K".into(),
            ..FieldInfo::default()
        };
        let field = mesh
            .field(scene.revision(), info, Samples::new(vec![310., 350., 280.]))
            .unwrap();
        let scale = ColorScale::linear(270., 360.).unwrap().with_unit("K");
        (scene, field, scale)
    }

    fn check_probes(scene: &Scene3dData, field: &CellField, bound: &[pick::Bound]) {
        let mut seen = [false; 3];
        for part in bound {
            let mesh = part.surface(scene).unwrap();
            for i in 0..mesh.indices.len() / 3 {
                let p = pick::read(mesh, &[part], i as u32, [1. / 3.; 3]).unwrap();
                let expected = field.sample(p.world);
                let id = expected.sample.unwrap();
                seen[id] = true;
                assert_eq!(p.sample, Some(SampleId::Cell(id as u32)));
                assert_eq!(p.reading, expected.reading);
                assert_eq!(p.field.as_ref(), Some(field.info()));
                assert!(!p.interpolated);
            }
        }
        assert_eq!(seen, [true; 3]);
    }

    #[test]
    fn display_and_probe_keep_the_original_ids_across_materials_and_a_void() {
        let (scene, field, scale) = sample_scene();
        let surface = CellSurface::new(&scene, field.mesh(), [scene.meshes[0].id]).unwrap();
        let layer = surface.layer(&scene, &field, scale.clone()).unwrap();
        check_probes(&scene, &field, &pick::bind(&scene, &[Arc::new(layer)]));
        let plane = Plane::across([0.; 3], [0., 0., 1.]).unwrap();
        let section = FieldPlane::cells(&scene, &field, scale.clone(), &plane)
            .unwrap()
            .unwrap();
        assert!(!section.is_resampled());
        check_probes(
            &scene,
            &field,
            &pick::bind_planes(&scene, &[Arc::new(section)]),
        );
        let gap = Plane::across([0.5, 0., 0.], [1., 0., 0.]).unwrap();
        assert!(
            FieldPlane::cells(&scene, &field, scale, &gap)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn a_thin_strip_clipped_from_a_distant_surface_can_still_be_picked() {
        // PV-FIELD-1.12. Both edges of the strip round to 32768 in world-space f32.
        let mut sheet = Mesh::new("foil", 0).on(SceneLayer::TopCopper);
        sheet.triangle([32767., -1., 0.], [32769., -1., 0.], [32768., 1., 0.]);
        let scene = Scene3dData::board_only(&Scene {
            meshes: vec![sheet],
            ..Scene::default()
        });
        let foil = Cuboid {
            center_mm: [32_768.001, 0., 0.],
            axes: Transform::IDENTITY.axes(),
            size_mm: [0.001, 1., 1.],
        };
        let mesh = CellMesh::new(scene.revision(), vec![foil]).unwrap();
        let info = FieldInfo {
            id: "t".into(),
            name: "Temperature".into(),
            ..FieldInfo::default()
        };
        let field = mesh
            .field(scene.revision(), info, Samples::new(vec![310.]))
            .unwrap();
        let surface = CellSurface::new(&scene, &mesh, [scene.meshes[0].id]).unwrap();
        let layer = surface
            .layer(&scene, &field, ColorScale::linear(270., 360.).unwrap())
            .unwrap();
        let bound = pick::bind(&scene, &[Arc::new(layer)]);
        let candidates = bound.iter().filter_map(|b| b.candidate(&scene, None));
        let eye = [foil.center_mm[0], 0.1, 1.];
        let (_, hit) = pick::probe(
            &mut crate::scene3d::picking::Picker::default(),
            candidates,
            eye,
            [0., 0., -1.],
        )
        .unwrap();
        assert_eq!(hit.sample, Some(SampleId::Cell(0)));
        assert_eq!(hit.reading, field.sample(hit.world).reading);
        assert!((hit.world[0] - eye[0]).abs() < 1e-8);
    }

    #[test]
    fn a_stale_projection_disappears_and_cannot_be_rebound() {
        let (scene, field, scale) = sample_scene();
        let surface = CellSurface::new(&scene, field.mesh(), [scene.meshes[0].id]).unwrap();
        let layer = surface.layer(&scene, &field, scale.clone()).unwrap();
        let revision = scene.revision() + 1;
        let changed = scene.with_revision(revision);
        assert!(pick::bind(&changed, &[Arc::new(layer)]).is_empty());
        assert_eq!(
            surface.layer(&changed, &field, scale.clone()).unwrap_err(),
            FieldError::Revision
        );
        let plane = Plane::across([0.; 3], [0., 0., 1.]).unwrap();
        assert_eq!(
            FieldPlane::cells(&changed, &field, scale, &plane).unwrap_err(),
            FieldError::Revision
        );
    }
}
