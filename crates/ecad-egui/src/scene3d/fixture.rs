//! What the tests of the modules share: meshes without triangles, for what is decided from their boxes and
//! colours, and one frame of a view.

use std::collections::BTreeSet;
use std::sync::Arc;

use pcb_scene3d::math::IDENTITY;

use super::{CpuMesh, MeshId, Scene3dData, Scene3dEvents, Scene3dView, SceneLayer, Surface, m32};
use crate::canvas::fixture::Harness;

/// A scene with these meshes and bounds.
pub(super) fn scene(meshes: Vec<CpuMesh>, bounds: ([f32; 3], [f32; 3])) -> Scene3dData {
    let mut scene = Scene3dData::default();
    (scene.meshes, scene.bounds) = (meshes, bounds);
    scene
}

pub(super) fn mesh(component: Option<usize>, x: f32) -> CpuMesh {
    CpuMesh {
        component,
        layer: component.map_or(SceneLayer::Board, |_| SceneLayer::Models),
        bounds: ([x, 0.0, 0.0], [x + 1.0, 1.0, 1.0]),
        color: [0.2, 0.8, 0.1, 1.0],
        // Empty lists are one allocation, so all of these have the same buffers.
        vertices: Arc::default(),
        indices: Arc::default(),
        ..CpuMesh::plain(MeshId::default(), "", &[], &[], m32(&IDENTITY))
    }
}

pub(super) fn cube(layer: SceneLayer, surface: Surface, x: f32) -> CpuMesh {
    CpuMesh {
        surface,
        layer,
        bounds: ([x, -1.0, -1.0], [x + 2.0, 1.0, 1.0]),
        color: [1.0; 4],
        transform: [0.0; 16],
        ..mesh(None, x)
    }
}

/// Shows a view for one frame.
pub(super) fn frame(h: &mut Harness, view: &mut Scene3dView) -> Scene3dEvents {
    let mut events = Scene3dEvents::default();
    h.frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
    events
}
