//! Models that load while the board is shown (PV-V3D-5).
#![allow(missing_docs, reason = "a test file has no public items to document")]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ecad_egui::{ModelStream, Scene3dData, Scene3dView, SceneLayer};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use ecad_model::geometry::{Contour, Point};
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelKey, ModelLoader};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Scene, SceneOptions, build_scene};

/// Longest wait for a thread, for a machine under load.
const PATIENCE: Duration = Duration::from_secs(30);

/// A design that is more than its board, as a host keeps it.
struct Design {
    board: Board,
}

struct Shared(Arc<Design>);

impl AsRef<Board> for Shared {
    fn as_ref(&self) -> &Board {
        &self.0.board
    }
}

/// Parts with these models in a row; the second one is not fitted.
fn design(models: &[&str]) -> (Arc<Design>, Arc<Scene>, Arc<Scene3dData>) {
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
    (Arc::new(Design { board }), Arc::new(scene), bare)
}

fn decode(model: &Model3d) -> Result<LoadedModel, ModelError> {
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

struct Loader;

impl ModelLoader for Loader {
    fn load(&mut self, model: &Model3d) -> Option<LoadedModel> {
        decode(model).ok()
    }
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        decode(model)
    }
}

fn parts(data: &Scene3dData) -> Vec<usize> {
    data.meshes.iter().filter_map(|m| m.component).collect()
}

/// PV-V3D-5.1, PV-V3D-5.2, PV-V3D-5.4
#[test]
fn a_stream_ends_with_the_scene_that_is_built_at_once() {
    let models = ["a.step", "b.step", "absent.step", "a.step", "c.step"];
    let (design, scene, bare) = design(&models);
    let whole = Scene3dData::from_scene(&scene, &design.board, &mut Loader);
    for threads in [0, 1, 3] {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let (woken, wakes) = channel();
        let mut stream = ModelStream::start(
            Arc::clone(&bare),
            Arc::clone(&scene),
            Shared(Arc::clone(&design)),
            threads,
            move |model, _| {
                counted.fetch_add(1, Ordering::Relaxed);
                decode(model)
            },
            // The test may have ended when the last one is sent.
            move || woken.send(()).unwrap_or_default(),
        );
        assert_eq!(stream.progress(), Some((0, 5)));
        let mut view = Scene3dView::new(Arc::clone(&bare));
        view.layers.set(SceneLayer::NotFitted, false);
        let mut done = 0;
        if threads == 0 {
            assert!(stream.update(&mut view), "the first call starts by itself");
        }
        while let Some((now, total)) = stream.progress() {
            assert!(now >= done && total == 5);
            done = now;
            // A host sleeps until it is woken; no wake may be missing.
            wakes.recv_timeout(PATIENCE).expect("a wake");
            stream.update(&mut view);
        }
        assert!(stream.poll().is_none());
        let last = view.data();
        assert_eq!(parts(last), parts(&whole), "{threads} threads");
        assert_eq!(last.components, whole.components);
        assert_eq!(last.missing_models, ["absent.step"]);
        assert_eq!(
            last.missing_reason("absent.step"),
            Some(ModelError::NotFound)
        );
        assert_eq!(calls.load(Ordering::Relaxed), 4, "each model once");
        assert!(!view.layers.is_visible(SceneLayer::NotFitted));
    }
}

/// PV-V3D-5.3
#[test]
fn a_dropped_stream_stops_its_decoder_and_starts_no_other() {
    let (design, scene, bare) = design(&["a.step", "b.step", "c.step"]);
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let (started, start): (Sender<()>, Receiver<()>) = channel();
    let (ended, end) = channel();
    let ends = Mutex::new(Some(ended));
    let stream = ModelStream::start(
        bare,
        scene,
        Shared(design),
        1,
        move |_, stop: &AtomicBool| -> Result<LoadedModel, ModelError> {
            // Dropped with the closure, when the thread lets go of the work.
            let _held = &ends;
            counted.fetch_add(1, Ordering::Relaxed);
            started.send(()).expect("the test waits");
            while !stop.load(Ordering::Acquire) {
                std::thread::yield_now();
            }
            Err(ModelError::Unknown)
        },
        || {},
    );
    start
        .recv_timeout(PATIENCE)
        .expect("the first model starts");
    drop(stream);
    let gone: Result<(), _> = end.recv_timeout(PATIENCE);
    assert_eq!(
        gone,
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
        "the thread ends"
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

/// PV-V3D-5.3
#[test]
fn a_stream_between_frames_decodes_one_new_model_in_a_call_and_none_when_dropped() {
    let (design, scene, bare) = design(&["a.step", "b.step", "c.step"]);
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let decode = move |model: &Model3d, _: &AtomicBool| {
        counted.fetch_add(1, Ordering::Relaxed);
        decode(model)
    };
    let mut stream = ModelStream::start(bare, scene, Shared(design), 0, decode, || {});
    assert_eq!(
        calls.load(Ordering::Relaxed),
        0,
        "nothing before it is shown"
    );
    assert_eq!(parts(&stream.poll().unwrap()), [0]);
    assert_eq!(stream.progress(), Some((1, 3)));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    drop(stream);
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

/// PV-V3D-5.2: parts arrive in any order, and each keeps its layer: hiding the models that are
/// not fitted hides those and no others while the rest still loads.
#[test]
fn a_part_that_is_not_fitted_stays_hidden_whenever_its_model_arrives() {
    let (design, scene, bare) = design(&["same.step", "slow.step", "same.step"]);
    let (release, wait) = channel::<()>();
    let wait = Mutex::new(wait);
    let mut view = Scene3dView::new(Arc::clone(&bare));
    view.layers.set(SceneLayer::NotFitted, false);
    let mut seen = Vec::new();
    bare.load_components_parallel(
        &scene,
        &design.board,
        2,
        |model| {
            if ModelKey::new(model)?.name() == "slow.step" {
                let wait = wait.lock().unwrap();
                wait.recv_timeout(PATIENCE).ok()?;
            }
            decode(model).ok()
        },
        |data, done, total| {
            view.set_data(data);
            let shown: Vec<_> = view
                .data()
                .meshes
                .iter()
                .filter(|m| view.layers.is_visible(m.layer))
                .filter_map(|m| m.component)
                .collect();
            seen.push((shown, view.data().components.len()));
            if done < total {
                // One wake is enough; the receiver may be gone at the end.
                release.send(()).unwrap_or_default();
            }
            true
        },
    );
    assert_eq!(seen, [(vec![0, 2], 2), (vec![0, 2], 3)]);
    let rows = view.layer_rows();
    let row = |layer| rows.iter().find(|r| r.layer == layer).unwrap().visible;
    assert!(row(SceneLayer::Models) && !row(SceneLayer::NotFitted));
}

/// PV-V3D-5.1: a scene of another board ends the stream, and the host is told.
#[test]
fn a_stream_that_cannot_go_on_says_that_it_ended() {
    let (_, scene, bare) = design(&["a.step"]);
    let (woken, wakes) = channel();
    let mut stream = ModelStream::start(
        bare,
        scene,
        Arc::new(Board::default()),
        1,
        |model, _| decode(model),
        move || woken.send(()).unwrap_or_default(),
    );
    wakes.recv_timeout(PATIENCE).expect("a wake");
    assert!(stream.poll().is_none());
    assert_eq!(stream.progress(), None);
}
