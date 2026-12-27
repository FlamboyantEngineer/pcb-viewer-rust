//! A synthetic board with repeated placements, skipped components and missing assets.

use ecad_egui::{OrbitCamera, Scene3dData, Scene3dView};
use ecad_model::{
    Board,
    board::{Component, Model3d},
    geometry::{Contour, Point, mm},
    layer::Side,
};
use pcb_scene3d::{
    Scene, SceneOptions, build_scene,
    loaders::{LoadedModel, ModelError, ModelKey, ModelLoader},
    mesh::Mesh,
};
use std::sync::Arc;

#[derive(Default)]
struct Loader(Vec<String>);

impl ModelLoader for Loader {
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        let name = ModelKey::new(model).ok_or(ModelError::Unsupported)?.name();
        self.0.push(name.to_owned());
        if name == "missing.step" {
            return Err(ModelError::NotFound);
        }
        let mut mesh = Mesh::new(name, 0);
        mesh.triangle([0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        Ok(LoadedModel {
            meshes: vec![mesh],
            ..Default::default()
        })
    }
}

fn fixture() -> (Arc<Board>, Arc<Scene>) {
    let mut board = Board {
        thickness: mm(2.0),
        outlines: vec![Contour::rect(
            Point::from_mm(20.0, -20.0),
            Point::from_mm(60.0, 0.0),
        )],
        ..Default::default()
    };
    for (i, path) in [
        "skip.step",
        "a.step",
        "a.step",
        "a.step",
        "missing.step",
        "missing.step",
        "b.step",
        "",
    ]
    .into_iter()
    .enumerate()
    {
        board.components.push(Component {
            position: Point::from_mm(23.0 + 4.0 * i as f64, -10.0),
            side: if i == 6 { Side::Bottom } else { Side::Top },
            do_not_populate: i == 0,
            models: if path.is_empty() {
                Vec::new()
            } else {
                vec![Model3d::from_path(path)]
            },
            ..Default::default()
        });
    }
    let scene = build_scene(
        &board,
        &SceneOptions {
            placeholders: false,
            show_dnp: false,
            ..Default::default()
        },
    );
    (Arc::new(board), Arc::new(scene))
}

#[test]
fn batches_preserve_component_indices_missing_files_and_shared_geometry() {
    let (board, scene) = fixture();
    let initial = Arc::new(Scene3dData::board_only(&scene));
    let n = initial.meshes.len();
    assert!(n > 0);
    assert!(initial.meshes.iter().all(|m| m.component.is_none()));
    assert_eq!(n, scene.meshes.iter().filter(|m| !m.is_empty()).count());
    let mut loader = Loader::default();
    let mut batches = initial
        .clone()
        .component_batches(scene.clone(), board.clone());
    let (first, completed, total) = batches.next_batch(&mut loader, 2).unwrap();
    assert_eq!((completed, total), (2, 7));
    assert_eq!(loader.0, ["a.step"]);
    assert_eq!(first.meshes.len(), n + 2);
    let (before_missing, completed, _) = batches.next_batch(&mut loader, 9).unwrap();
    assert_eq!(completed, 3);
    assert_eq!(loader.0, ["a.step"]);
    assert_eq!(before_missing.missing_models, Vec::<String>::new());
    let (missing, completed, _) = batches.next_batch(&mut loader, 9).unwrap();
    assert_eq!(completed, 5);
    assert_eq!(missing.missing_models, ["missing.step"]);
    let (last, completed, total) = batches.next_batch(&mut loader, 9).unwrap();
    assert_eq!((completed, total), (7, 7));
    assert!(batches.next_batch(&mut loader, 9).is_none());
    assert_eq!(loader.0, ["a.step", "missing.step", "b.step"]);
    assert_eq!(last.missing_models, ["missing.step"]);
    assert_eq!(
        last.meshes
            .iter()
            .filter_map(|m| m.component)
            .collect::<Vec<_>>(),
        [1, 2, 3, 6]
    );
    assert_eq!(first.meshes.len(), n + 2);
    assert_eq!(initial.meshes.len(), n);
    assert!(Arc::ptr_eq(
        &initial.meshes[0].vertices,
        &last.meshes[0].vertices
    ));
    assert!(Arc::ptr_eq(
        &first.meshes[n].indices,
        &last.meshes[n + 2].indices
    ));
    assert!(Arc::ptr_eq(
        &first.meshes[n].vertices,
        &last.meshes[n + 2].vertices
    ));
    assert_ne!(last.meshes[n].bounds, last.meshes[n + 2].bounds);
    let sync = Scene3dData::from_scene(&scene, &board, &mut Loader::default());
    assert_eq!(last.components, sync.components);
    assert_eq!(last.missing_models, sync.missing_models);
    assert_eq!(last.bounds, sync.bounds);
    assert_eq!(last.triangle_count(), sync.triangle_count());
    let visible = last.filtered(|m| m.component == Some(6));
    assert_eq!(visible.components.len(), 1);
    assert_eq!(visible.components[&6], last.components[&6]);
    assert!(Arc::ptr_eq(
        &visible.meshes[0].vertices,
        &last.meshes[n + 3].vertices
    ));
}

#[test]
fn cancelling_a_callback_prevents_the_next_uncached_load() {
    let (board, scene) = fixture();
    let mut loader = Loader::default();
    let mut updates = Vec::new();
    Arc::new(Scene3dData::board_only(&scene)).load_components(
        &scene,
        &board,
        &mut loader,
        32,
        |data, completed, total| {
            updates.push((data.components.len(), completed, total));
            false
        },
    );
    assert_eq!(updates, [(3, 3, 7)]);
    assert_eq!(loader.0, ["a.step"]);
}

#[test]
fn an_empty_scene_completes_once_and_zero_batch_size_makes_progress() {
    let b = Board::default();
    let scene = Scene::default();
    let mut updates = Vec::new();
    let mut loader = Loader::default();
    Arc::new(Scene3dData::board_only(&scene)).load_components(
        &scene,
        &b,
        &mut loader,
        0,
        |_, done, total| {
            updates.push((done, total));
            true
        },
    );
    assert_eq!(updates, [(0, 0)]);
    let (board, scene) = fixture();
    updates.clear();
    Arc::new(Scene3dData::board_only(&scene)).load_components(
        &scene,
        &board,
        &mut loader,
        0,
        |_, done, total| {
            updates.push((done, total));
            true
        },
    );
    assert_eq!(updates.len(), 7);
    assert_eq!(updates[0], (1, 7));
    assert_eq!(updates[6], (7, 7));
}

#[test]
fn board_coordinates_keep_the_midplane_and_restored_camera_survives_loading() {
    let (board, scene) = fixture();
    let initial = Arc::new(Scene3dData::board_only(&scene));
    let mut view = Scene3dView::new(initial.clone());
    let mut camera = OrbitCamera::default();
    camera.target = [1.0, -2.0, 0.0];
    camera.yaw = 13.0;
    camera.pitch = -45.0;
    camera.distance = 18.0;
    view.restore_camera(camera);
    view.show_components = false;
    view.show_board = false;
    let selected = std::collections::BTreeSet::from([1]);
    egui::__run_test_ui(|ui| {
        view.show(ui, &selected);
    });
    assert_eq!(view.camera, camera);
    initial.load_components(
        &scene,
        &board,
        &mut Loader::default(),
        4,
        |snapshot, _, _| {
            view.set_data(snapshot);
            egui::__run_test_ui(|ui| {
                view.show(ui, &selected);
            });
            assert_eq!(view.camera, camera);
            assert!(!view.show_components);
            assert!(!view.show_board);
            true
        },
    );
    let data = view.data();
    for z in [-1.0, 0.0, 1.0] {
        let local = data.from_board([40.0, -10.0, z]);
        assert_eq!(local.map(f32::to_bits), [0.0, 0.0, z].map(f32::to_bits));
        let board_point = data.to_board(local);
        assert_eq!(
            board_point.map(f32::to_bits),
            [40.0, -10.0, z].map(f32::to_bits)
        );
    }
    // Parts sit on the paste over the outer copper (S3-13): the 2 mm board's mask surfaces are
    // at ±1 mm, its default 0.025 mm mask over the copper surface at ±0.975 mm, and the paste
    // 0.04 mm over that.
    assert!((data.components[&1].0[2] - 1.015).abs() < 1e-6);
    assert!((data.components[&6].0[2] + 1.015).abs() < 1e-6);
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn blocked_first_decode_does_not_hold_up_other_placements() {
    use std::{
        sync::{Mutex, mpsc::channel},
        time::Duration,
    };
    let (board, scene) = fixture();
    let (release, wait) = channel();
    let wait = Mutex::new(wait);
    let loader = Mutex::new(Loader::default());
    let mut finished = 0;
    let mut passed_slow_model = false;
    Arc::new(Scene3dData::board_only(&scene)).load_components_parallel(
        &scene,
        &board,
        2,
        |model| {
            if ModelKey::new(model).is_some_and(|key| key.name() == "a.step") {
                wait.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .map_err(|_| ModelError::Unknown)?;
            }
            loader.lock().unwrap().try_load(model)
        },
        |data, done, total| {
            assert!(done > finished);
            finished = done;
            if done < total && data.meshes.iter().any(|m| m.component == Some(6)) {
                assert!(!data.meshes.iter().any(|m| m.component == Some(1)));
                passed_slow_model = true;
                release.send(()).unwrap();
            }
            if done == total {
                assert_eq!(
                    data.meshes.iter().filter(|m| m.component.is_some()).count(),
                    4
                );
                assert_eq!(data.missing_models, ["missing.step"]);
            }
            true
        },
    );
    assert!(passed_slow_model);
    assert_eq!(finished, scene.components.len());
    let mut calls = loader.into_inner().unwrap().0;
    calls.sort();
    assert_eq!(calls, ["a.step", "b.step", "missing.step"]);
}
