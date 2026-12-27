//! Models that load beside the thread of the host (`specs/VIEW-3D.md` PV-V3D-5).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use ecad_model::geometry::{Contour, Point};
use ecad_scene::{ModelStream, Scene3dData};
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelKey};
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

fn parts(data: &Scene3dData) -> Vec<usize> {
    data.meshes.iter().filter_map(|m| m.component).collect()
}

/// PV-V3D-5.4
#[test]
fn the_reason_of_a_decoder_is_the_reason_of_the_missing_model() {
    let (design, scene, bare) = design(&["a.step", "absent.step", "b.step"]);
    let mut last = Arc::clone(&bare);
    let publish = |data, _, _| {
        last = data;
        true
    };
    Arc::clone(&bare).load_components_parallel(&scene, &design.board, 2, decode, publish);

    let (woken, wakes) = channel();
    let decode = |model: &Model3d, _: &AtomicBool| decode(model);
    let wake = move || woken.send(()).unwrap_or_default();
    let mut stream = ModelStream::start(bare, scene, Shared(design), 2, decode, wake);
    let mut streamed = None;
    while stream.progress().is_some() {
        wakes.recv_timeout(PATIENCE).expect("a wake");
        streamed = stream.poll().or(streamed);
    }
    for data in [last, streamed.expect("a scene")] {
        assert_eq!(parts(&data), [0, 2]);
        assert_eq!(data.missing_models, ["absent.step"]);
        let reason = data.missing_reason("absent.step");
        assert_eq!(reason, Some(ModelError::NotFound));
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
