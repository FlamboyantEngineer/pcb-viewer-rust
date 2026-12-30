//! Models that load while the board is shown (PV-V3D-5).
#![allow(missing_docs, reason = "a test file has no public items to document")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use ecad_egui::{ModelStream, Scene3dData, Scene3dView, SceneLayer};
use ecad_model::Board;
use ecad_model::board::Model3d;
use pcb_scene3d::Scene;
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelKey, ModelLoader};

#[path = "../../ecad-scene/tests/models/stream.rs"]
mod stream;
use stream::{PATIENCE, decode, parts};

fn design(models: &[&str]) -> (Arc<Board>, Arc<Scene>, Arc<Scene3dData>) {
    let (board, scene, bare) = stream::row(models);
    (Arc::new(board), scene, bare)
}

struct Loader;

impl ModelLoader for Loader {
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        decode(model)
    }
}

/// PV-V3D-5.1, PV-V3D-5.2, PV-V3D-5.4
#[test]
fn a_stream_ends_with_the_scene_that_is_built_at_once() {
    let models = ["a.step", "b.step", "absent.step", "a.step", "c.step"];
    let (design, scene, bare) = design(&models);
    let whole = Scene3dData::from_scene(&scene, &design, &mut Loader);
    for threads in [0, 1, 3] {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&calls);
        let (woken, wakes) = channel();
        let mut stream = ModelStream::start(
            Arc::clone(&bare),
            Arc::clone(&scene),
            Arc::clone(&design),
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
            assert!(
                view.load_from(&mut stream),
                "the first call starts by itself"
            );
        }
        while let Some((now, total)) = stream.progress() {
            assert!(now >= done && total == 5);
            done = now;
            // A host sleeps until it is woken; no wake may be missing.
            wakes.recv_timeout(PATIENCE).expect("a wake");
            view.load_from(&mut stream);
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
        &design,
        2,
        |model| {
            if ModelKey::new(model).is_some_and(|key| key.name() == "slow.step") {
                let wait = wait.lock().unwrap();
                let waited = wait.recv_timeout(PATIENCE);
                waited.map_err(|_| ModelError::Unknown)?;
            }
            decode(model)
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
