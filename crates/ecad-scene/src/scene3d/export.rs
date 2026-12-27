//! A finished scene as a file for other programs, and as a picture without a window.

use std::collections::HashMap;

use pcb_scene3d::Material;
use pcb_scene3d::math::Mat4;

use super::layers::Filter;
use super::{BufferKey, CpuMesh, Scene3dData, SceneState};

/// A mesh that is shown, with the look it has there.
struct Seen<'a> {
    mesh: &'a CpuMesh,
    material: Material,
    place: Mat4,
}

fn seen<'a>(scene: &'a Scene3dData, state: &SceneState) -> Vec<Seen<'a>> {
    let filter = Filter::of(state);
    let shown = scene.meshes.iter().filter_map(|mesh| {
        let [r, g, b, alpha] = mesh.color;
        let alpha = alpha * filter.seen(mesh);
        (alpha > 0.0).then(|| Seen {
            mesh,
            material: Material::from_srgb_f32(
                &*mesh.name,
                [r, g, b, alpha],
                mesh.metallic,
                mesh.roughness,
            ),
            place: mesh.transform.map(f64::from),
        })
    });
    shown.collect()
}

impl Scene3dData {
    /// The scene as glTF 2.0 binary (GLB), as a view with this state shows it: without what is hidden, and with
    /// the opacity that an instance has. [`SceneState::default`] shows all. The camera and the wireframe of the
    /// state do not count, nor do materials, fields and cuts, which a view has beside its scene.
    ///
    /// Each mesh is a node with its [`CpuMesh::name`], in the order of [`Scene3dData::meshes`], and has the
    /// place of its instance. The vertices that several meshes have are in the file once.
    #[cfg(feature = "glb")]
    pub fn to_glb(&self, state: &SceneState) -> Vec<u8> {
        let mut out = pcb_scene3d::glb::GlbWriter::new();
        let mut geometries = HashMap::new();
        for Seen {
            mesh,
            material,
            place,
        } in seen(self, state)
        {
            let geometry = *geometries.entry(BufferKey::of(mesh)).or_insert_with(|| {
                let normals = mesh.vertices.as_chunks::<6>().0.iter();
                let normals: Vec<_> = normals.map(|&[.., x, y, z]| [x, y, z]).collect();
                let positions: Vec<_> = mesh.positions().collect();
                out.geometry(&positions, &normals, &mesh.indices)
            });
            if let Some(geometry) = geometry {
                out.node(&mesh.name, &[(geometry, &material)], &place);
            }
        }
        out.finish()
    }

    /// Draws the scene on the processor, as [`pcb_scene3d::picture::render`] does a board: the models that the
    /// state shows fill each view, and a [`View::board`](pcb_scene3d::picture::View::board) has what they stand
    /// on. What counts of the state is as in a file of the scene: what is hidden and how opaque instances are.
    ///
    /// # Errors
    ///
    /// When nothing is shown, or the picture or the scene would be too large.
    #[cfg(feature = "picture")]
    pub fn picture(
        &self,
        state: &SceneState,
        views: &[pcb_scene3d::picture::View],
        size: u32,
        background: [u8; 4],
    ) -> Result<pcb_scene3d::picture::Picture, pcb_scene3d::picture::PictureError> {
        use pcb_scene3d::picture::{Body, render_bodies};

        let seen = seen(self, state);
        let mut positions: HashMap<BufferKey, Vec<[f32; 3]>> = HashMap::new();
        for Seen { mesh, .. } in &seen {
            let known = positions.entry(BufferKey::of(mesh));
            known.or_insert_with(|| mesh.positions().collect());
        }
        let bodies = seen.iter().filter_map(|shown| {
            Some(Body {
                positions: positions.get(&BufferKey::of(shown.mesh))?,
                indices: &shown.mesh.indices,
                place: &shown.place,
                color: shown.material.color,
                metallic: shown.material.metallic,
                is_around: !shown.mesh.is_model(),
            })
        });
        render_bodies(bodies, views, size, background)
    }
}
