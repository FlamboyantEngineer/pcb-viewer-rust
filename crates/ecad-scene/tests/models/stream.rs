//! Model loading fixtures for the scene stream and its egui host.

use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use ecad_model::geometry::{Contour, Point};
use ecad_scene::Scene3dData;
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelKey};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Scene, SceneOptions, build_scene};
use std::sync::Arc;
use std::time::Duration;

/// Longest wait for a thread, for a machine under load.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// Parts with these models in a row. The second one is not fitted.
pub fn row(models: &[&str]) -> (Board, Arc<Scene>, Arc<Scene3dData>) {
    let mut board = Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(40.0, 10.0))],
        ..Board::default()
    };
    for (i, path) in models.iter().enumerate() {
        board.components.push(Component {
            position: Point::from_mm(4.0 * i as f64 + 4.0, 5.0),
            do_not_populate: i == 1,
            models: vec![Model3d::from_path(path)],
            ..Component::default()
        });
    }
    let options = SceneOptions {
        show_dnp: true,
        placeholders: false,
        ..SceneOptions::default()
    };
    let scene = build_scene(&board, &options);
    let bare = Arc::new(Scene3dData::board_only(&scene));
    (board, Arc::new(scene), bare)
}

pub fn decode(model: &Model3d) -> Result<LoadedModel, ModelError> {
    if ModelKey::new(model).is_none_or(|key| key.name() == "absent.step") {
        return Err(ModelError::NotFound);
    }
    let mut mesh = Mesh::new("t", 0);
    mesh.triangle([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    Ok(LoadedModel {
        meshes: vec![mesh],
        ..LoadedModel::default()
    })
}

pub fn parts(data: &Scene3dData) -> Vec<usize> {
    data.meshes.iter().filter_map(|m| m.component).collect()
}
