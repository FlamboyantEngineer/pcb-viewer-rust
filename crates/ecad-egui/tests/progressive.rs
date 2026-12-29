//! A synthetic board with repeated placements, skipped components and missing assets.

use ecad_egui::{ModelStream, OrbitCamera, Scene3dData, Scene3dView};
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
use std::sync::{Arc, Mutex};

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

/// Loads between frames, without a thread, and lists what was loaded.
fn stream(
    initial: &Arc<Scene3dData>,
    scene: &Arc<Scene>,
    board: &Arc<Board>,
) -> (ModelStream, Arc<Mutex<Loader>>) {
    let loaded = Arc::new(Mutex::new(Loader::default()));
    let loader = Arc::clone(&loaded);
    let stream = ModelStream::start(
        Arc::clone(initial),
        Arc::clone(scene),
        Arc::clone(board),
        0,
        move |model, _| loader.lock().unwrap().try_load(model),
        || {},
    );
    (stream, loaded)
}

#[test]
fn steps_preserve_component_indices_missing_files_and_shared_geometry() {
    let (board, scene) = fixture();
    let initial = Arc::new(Scene3dData::board_only(&scene));
    let n = initial.meshes.len();
    assert!(n > 0);
    assert!(initial.meshes.iter().all(|m| m.component.is_none()));
    assert_eq!(n, scene.meshes.iter().filter(|m| !m.is_empty()).count());
    let (mut stream, loaded) = stream(&initial, &scene, &board);
    let first = stream.poll().unwrap();
    assert_eq!(stream.progress(), Some((3, 7)));
    assert_eq!(loaded.lock().unwrap().0, ["a.step"]);
    assert_eq!(first.meshes.len(), n + 3);
    assert_eq!(first.missing_models, Vec::<String>::new());
    let missing = stream.poll().unwrap();
    assert_eq!(stream.progress(), Some((5, 7)));
    assert_eq!(missing.missing_models, ["missing.step"]);
    let last = stream.poll().unwrap();
    assert_eq!(stream.progress(), None);
    assert!(stream.poll().is_none());
    assert_eq!(
        loaded.lock().unwrap().0,
        ["a.step", "missing.step", "b.step"]
    );
    assert_eq!(last.missing_models, ["missing.step"]);
    assert_eq!(
        last.meshes
            .iter()
            .filter_map(|m| m.component)
            .collect::<Vec<_>>(),
        [1, 2, 3, 6]
    );
    assert_eq!(first.meshes.len(), n + 3);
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
fn a_dropped_stream_loads_no_further_model() {
    let (board, scene) = fixture();
    let initial = Arc::new(Scene3dData::board_only(&scene));
    let (mut stream, loaded) = stream(&initial, &scene, &board);
    let data = stream.poll().unwrap();
    assert_eq!(
        (data.components.len(), stream.progress()),
        (3, Some((3, 7)))
    );
    drop(stream);
    assert_eq!(loaded.lock().unwrap().0, ["a.step"]);
}

#[test]
fn an_empty_scene_completes_once() {
    let scene = Arc::new(Scene::default());
    let initial = Arc::new(Scene3dData::board_only(&scene));
    let (mut stream, _) = stream(&initial, &scene, &Arc::new(Board::default()));
    assert_eq!(stream.progress(), Some((0, 0)));
    assert!(stream.poll().is_some());
    assert_eq!(stream.progress(), None);
    assert!(stream.poll().is_none());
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
    let (mut stream, _) = stream(&initial, &scene, &board);
    while view.load_from(&mut stream) {
        egui::__run_test_ui(|ui| {
            view.show(ui, &selected);
        });
        assert_eq!(view.camera, camera);
        assert!(!view.show_components);
        assert!(!view.show_board);
    }
    assert_eq!(stream.progress(), None);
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
    use std::{sync::mpsc::channel, time::Duration};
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
