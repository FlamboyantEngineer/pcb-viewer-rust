//! A board before and after the models of two of its parts were edited.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ecad_egui::scene3d::{MemoryModels, PreparedModel, Scene3dData};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat};
use ecad_model::geometry::{Contour, Point, mm};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::edit::{Edit, Editor, Operation};
use pcb_scene3d::step::source::FindingKind;

use super::Error;

#[allow(dead_code, reason = "the tests of pcb-scene3d use the rest")]
#[path = "../../../../crates/pcb-scene3d/tests/support/solid.rs"]
mod solid;

/// Two housings that lack a side, and a plate that is one solid with its seal. In the second scene
/// one housing is closed, and the seal is a body of its own in black.
pub fn scenes() -> Result<[Scene3dData; 2], Error> {
    let housing = solid::housing(false, &[]).step.into_bytes();
    let sealed = solid::sealed();
    let part = |x: f64, y: f64, file: &str| Component {
        position: Point::from_mm(x, y),
        models: vec![Model3d::from_path(file)],
        ..Component::default()
    };
    let board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(-4.0, -4.0),
            Point::from_mm(76.0, 38.0),
        )],
        components: vec![
            part(0.0, 0.0, "housing.step"),
            part(0.0, 20.0, "housing.step"),
            part(42.0, 8.0, "sealed.step"),
        ],
        ..Board::default()
    };
    let mut models = MemoryModels {
        files: HashMap::from([
            ("housing.step".to_owned(), Arc::new(housing.clone())),
            (
                "sealed.step".to_owned(),
                Arc::new(sealed.step.clone().into_bytes()),
            ),
        ]),
    };
    let before = Scene3dData::build(&board, &SceneOptions::default(), &mut models);

    let editor = Editor::open(housing, ModelFormat::Step)?;
    let findings = editor.model().inventory()?.findings;
    let hole = findings.iter().find(|f| f.kind == FindingKind::MissingFace);
    let close = Operation::Close {
        faces: Vec::new(),
        edges: hole.ok_or("a hole")?.edges(),
    };
    let closed = edited(editor, close)?;
    let after = replaced(&before, 0, &closed)?;

    let editor = Editor::open(sealed.step.into_bytes(), ModelFormat::Step)?;
    let source = editor.model().source().ok_or("exact geometry")?;
    let edges = source.edges().iter().filter(|(_, e)| {
        let meets = |p: &[f64; 3]| (p[2] - 4.0).abs() < 1e-6 && p[0] > 1.0 && p[0] < 29.0;
        e.ends.iter().all(meets)
    });
    let split = Operation::Split {
        body: sealed.body,
        edges: edges.map(|(id, _)| *id).collect(),
        names: vec![(sealed.seal, "seal".to_owned())],
    };
    let [old, new] = edited(editor, split)?;
    let text = std::str::from_utf8(new.model().bytes())?;
    let parts = pcb_scene3d::step::parts(text).ok_or("parts")?;
    let seal = parts.iter().find(|p| p.name == "seal").ok_or("a seal")?;
    let black = [0.04, 0.04, 0.04, 1.0];
    let colored = pcb_scene3d::step::recolor(text, &[(seal, black)]).ok_or("a colour")?;
    let new = Editor::open(colored.into_bytes(), ModelFormat::Step)?;
    let after = replaced(&after, 2, &[old, new])?;
    Ok([before, after])
}

/// The model before and after an operation that passes the checks.
fn edited(mut editor: Editor, operation: Operation) -> Result<[Editor; 2], Error> {
    let old = editor.clone();
    let edit = Edit {
        revision: editor.model().revision(),
        occurrence: None,
        operation,
    };
    let candidate = editor.stage(&edit, &AtomicBool::new(false))?;
    editor.accept(candidate)?;
    Ok([old, editor])
}

fn replaced(
    scene: &Scene3dData,
    component: usize,
    models: &[Editor; 2],
) -> Result<Scene3dData, Error> {
    let shown = |e: &Editor| e.model().meshes().map(PreparedModel::from);
    let (old, new) = (shown(&models[0])?, shown(&models[1])?);
    let scene = scene.with_model(0, component, &old, &new);
    scene.ok_or_else(|| "the part shows another model".into())
}
