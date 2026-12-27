//! Meshes without triangles, for tests of what is decided from their boxes and colours.

use std::sync::Arc;

use super::{CpuMesh, MeshId, Scene3dData, SceneLayer, Surface, m32};

/// A scene with these meshes and bounds.
pub(super) fn scene(meshes: Vec<CpuMesh>, bounds: ([f32; 3], [f32; 3])) -> Scene3dData {
    let mut scene = Scene3dData::default();
    (scene.meshes, scene.bounds) = (meshes, bounds);
    scene
}

pub(super) fn mesh(component: Option<usize>, x: f32) -> CpuMesh {
    CpuMesh {
        id: MeshId::default(),
        name: "".into(),
        pin: None,
        component,
        layer: component.map_or(SceneLayer::Board, |_| SceneLayer::Models),
        requires: None,
        bounds: ([x, 0.0, 0.0], [x + 1.0, 1.0, 1.0]),
        color: [0.2, 0.8, 0.1, 1.0],
        surface: Surface::Model,
        metallic: 0.0,
        roughness: 0.5,
        vertices: Arc::default(),
        indices: Arc::default(),
        transform: m32(&pcb_scene3d::math::IDENTITY),
    }
}

pub(super) fn cube(layer: SceneLayer, surface: Surface, x: f32) -> CpuMesh {
    CpuMesh {
        id: MeshId::default(),
        name: "".into(),
        pin: None,
        vertices: Arc::default(),
        indices: Arc::default(),
        color: [1.0; 4],
        surface,
        metallic: 0.0,
        roughness: 0.5,
        transform: [0.0; 16],
        component: None,
        layer,
        requires: None,
        bounds: ([x, -1.0, -1.0], [x + 2.0, 1.0, 1.0]),
    }
}
