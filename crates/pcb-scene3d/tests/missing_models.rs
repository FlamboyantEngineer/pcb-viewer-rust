//! Which model files a board lacks (`specs/MODELS.md` PV-MOD-2.5).
#![allow(missing_docs, reason = "a test file has no public items to document")]

use std::path::Path;
use std::sync::Arc;

use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelSet, ModelSource};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::{FileLoader, MemoryModels, missing_models};

fn part(path: &str) -> Component {
    Component {
        models: vec![Model3d::from_path(path)],
        ..Component::default()
    }
}

/// The components and paths that are missing.
fn missing(
    board: &Board,
    options: &SceneOptions,
    has: impl FnMut(&Model3d) -> bool,
) -> Vec<(usize, String)> {
    let found = missing_models(board, options, has).into_iter();
    found.map(|m| (m.component, m.path)).collect()
}

/// PV-MOD-2.5
#[test]
fn the_files_that_a_scene_needs_and_lacks_are_listed_with_their_parts() {
    let mut embedded = part("");
    embedded.models[0].source = ModelSource::Embedded {
        name: "own.stl".into(),
        data: Vec::new().into(),
    };
    let mut hidden = part("hidden.step");
    hidden.models[0].visible = false;
    let mut unfitted = part("unfitted.step");
    unfitted.do_not_populate = true;
    let mut analysis = part("parts/found.step");
    analysis.analysis_models = vec![Model3d::from_path("analysis.step")];
    let board = Board {
        components: vec![
            part("parts/found.step"),
            part("parts/sibling.wrl"),
            embedded,
            hidden,
            unfitted,
            part("lost.step"),
            part("lost.step"),
            analysis,
        ],
        ..Board::default()
    };
    let files = ["parts/found.step", "parts/sibling.stl"];
    let files = MemoryModels {
        files: files
            .map(|name| (name.to_owned(), Arc::new(b"not a model".to_vec())))
            .into(),
    };
    let lost = |i| (i, "lost.step".to_owned());
    let options = SceneOptions::default();
    let mut asked = Vec::new();
    let found = missing(&board, &options, |model| {
        asked.push(model.source.clone());
        files.has(model)
    });
    assert_eq!(found, [lost(5), lost(6)]);
    assert_eq!(asked.len(), 3, "each path once");

    let all = SceneOptions {
        show_dnp: true,
        ..SceneOptions::default()
    };
    let unfitted = (4, "unfitted.step".to_owned());
    let found = missing(&board, &all, |model| files.has(model));
    assert_eq!(found, [unfitted, lost(5), lost(6)]);

    let analysis = SceneOptions {
        models: ModelSet::Analysis,
        ..SceneOptions::default()
    };
    let found = missing(&board, &analysis, |model| files.has(model));
    assert!(
        found.contains(&(7, "analysis.step".to_owned())),
        "{found:?}"
    );
}

/// PV-MOD-2.5, PV-MOD-2.4
#[test]
fn a_file_on_the_disk_in_another_format_is_not_missing() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sibling-formats");
    let files = FileLoader::new(folder);
    let board = Board {
        components: vec![part("a.step"), part("none.step")],
        ..Board::default()
    };
    let found = missing(&board, &SceneOptions::default(), |model| files.has(model));
    assert_eq!(found, [(1, "none.step".to_owned())]);
}
