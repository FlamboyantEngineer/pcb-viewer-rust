//! A repaired model in the 3D view, in one of several places.
#![cfg(feature = "step")]

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ecad_egui::assembly::{AssemblyError, Features, Pose};
use ecad_egui::{MemoryModels, MeshId, PreparedModel, Scene3dData, Scene3dEvents, Scene3dView};
use ecad_field::Transform;
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat};
use ecad_model::geometry::{Contour, Point, mm};
use ecad_model::layer::Side;
use pcb_scene3d::SceneOptions;
use pcb_scene3d::edit::{Edit, Editor, Operation, State};
use pcb_scene3d::mesh::Mesh;

#[allow(dead_code, reason = "each test file uses a part of it")]
#[path = "../../pcb-scene3d/tests/support/solid.rs"]
mod solid;
use solid::{Solid, block, housing, square};

const FILE: &str = "housing.step";

/// Two parts with one model: on top as it is, and on the bottom, turned.
fn board() -> Board {
    let part = |x: f64, side, rotation| Component {
        position: Point::from_mm(x, 0.0),
        side,
        rotation,
        models: vec![Model3d::from_path(FILE)],
        ..Component::default()
    };
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(-5.0, -30.0),
            Point::from_mm(90.0, 30.0),
        )],
        components: vec![part(0.0, Side::Top, 0.0), part(45.0, Side::Bottom, 30.0)],
        ..Board::default()
    }
}

fn scene(step: &[u8]) -> Scene3dData {
    let mut models = MemoryModels {
        files: HashMap::from([(FILE.to_owned(), Arc::new(step.to_vec()))]),
    };
    Scene3dData::build(&board(), &SceneOptions::default(), &mut models)
}

/// The buffers and the place of the meshes of a component.
fn meshes(
    data: &Scene3dData,
    instance: u32,
    component: usize,
) -> Vec<(MeshId, *const f32, [u32; 16])> {
    let own = |id: &MeshId| (id.instance, id.component) == (instance, Some(component));
    let own = data.meshes.iter().filter(|m| own(&m.id));
    own.map(|m| (m.id, m.vertices.as_ptr(), m.transform.map(f32::to_bits)))
        .collect()
}

fn frame(ctx: &egui::Context, view: &mut Scene3dView, click: Option<egui::Pos2>) -> Scene3dEvents {
    let mut events = Vec::new();
    if let Some(at) = click {
        events.push(egui::Event::PointerMoved(at));
        for pressed in [true, false] {
            events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            });
        }
    }
    let size = egui::vec2(800.0, 600.0);
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..egui::RawInput::default()
    };
    let mut seen = Scene3dEvents::default();
    let mut out = ctx.run_ui(input, |ui| seen = view.show(ui, &BTreeSet::from([1])));
    out.textures_delta.clear();
    seen
}

/// PV-REPAIR-6.1, PV-REPAIR-6.2
#[test]
fn one_of_two_parts_with_a_model_is_repaired_where_it_stands() {
    let broken = housing(false, &[]);
    let original = Arc::new(broken.step.clone().into_bytes());
    let mut editor = Editor::open(Arc::clone(&original), ModelFormat::Step).expect("reads");
    let old = PreparedModel::from(editor.model().meshes().expect("triangles"));
    let whole = scene(&original);
    let mut view = Scene3dView::new(Arc::new(whole.clone()));
    let ctx = egui::Context::default();
    frame(&ctx, &mut view, None);
    view.camera.pitch = -70.0;
    let camera = view.camera;

    let inventory = editor.model().inventory().expect("an inventory");
    let hole = inventory.findings.iter().find(|f| f.edges().len() == 4);
    let edit = Edit {
        revision: inventory.revision,
        occurrence: None,
        operation: Operation::Close {
            faces: Vec::new(),
            edges: hole.expect("the hole").edges(),
        },
    };
    let candidate = editor
        .stage(&edit, &AtomicBool::new(false))
        .expect("a candidate");
    // The preview shows what a client without a view reads from the same candidate.
    let headless = candidate.model().meshes().expect("triangles");
    let new = PreparedModel::from(headless.clone());
    let preview = whole.with_model(0, 1, &old, &new).expect("shows the model");
    let shown = preview.meshes.iter().filter(|m| m.component == Some(1));
    let shown: usize = shown.map(|m| m.indices.len() / 3).sum();
    let read: usize = headless.meshes.iter().map(Mesh::triangle_count).sum();
    assert_eq!(shown, read);
    assert_eq!(preview.triangle_count(), whole.triangle_count() + 2);
    let checks = &candidate.report().checks;
    assert!(
        checks.iter().all(|c| c.state == State::Passed),
        "{checks:#?}"
    );

    // The other part has the very same buffers, and both stand where they stood.
    assert_eq!(meshes(&preview, 0, 0), meshes(&whole, 0, 0));
    let (was, is) = (meshes(&whole, 0, 1), meshes(&preview, 0, 1));
    assert!(was.iter().zip(&is).all(|(a, b)| a.2 == b.2 && a.0 == b.0));
    assert_eq!(
        preview.components, whole.components,
        "the size did not change"
    );
    assert_ne!(preview.revision(), whole.revision());

    // A view keeps its camera and selection, and a click finds the new side: it is the part's.
    view.set_data(Arc::new(preview.clone()));
    frame(&ctx, &mut view, None);
    assert_eq!(format!("{:?}", view.camera), format!("{camera:?}"));
    assert_eq!(view.shown_selection(), BTreeSet::from([1]));
    let part = preview.meshes.iter().find(|m| m.component == Some(1));
    let part = part.expect("the part");
    let place = part.transform.map(f64::from);
    let below = pcb_scene3d::math::apply(&place, [6.0, 7.0, 6.0]).map(|v| v as f32);
    let at = view.project(below).expect("in view");
    let clicked = frame(&ctx, &mut view, Some(at)).clicked.flatten();
    assert_eq!(clicked.unwrap().component, Some(1));

    // Discarding shows the scene from before; accepting changes the model, not the first file.
    view.set_data(Arc::new(whole.clone()));
    assert_eq!(view.data().revision(), whole.revision());
    let accepted = editor.accept(candidate).expect("accepted");
    assert_eq!(*original, broken.step.into_bytes());
    // A board that is loaded with the accepted bytes shows the same part.
    let again = scene(&accepted.bytes);
    let vertices = |data: &Scene3dData| -> Vec<Arc<[f32]>> {
        let own = data.meshes.iter().filter(|m| m.component == Some(1));
        own.map(|m| Arc::clone(&m.vertices)).collect()
    };
    assert_eq!(vertices(&again), vertices(&preview));
    // The old model is not shown there any more.
    assert!(preview.with_model(0, 1, &old, &new).is_none());
}

/// PV-REPAIR-6.1: a board that was added again, and a model of another size with more meshes.
#[test]
fn a_part_of_an_added_board_is_replaced_alone_and_the_bounds_follow() {
    let broken = housing(false, &[]);
    let mut all = scene(broken.step.as_bytes());
    let place = {
        let mut m = pcb_scene3d::math::IDENTITY;
        m[14] = 50.0;
        Transform::new(m).expect("a place")
    };
    all.append(&all.clone(), &place, 3, 10).expect("added");
    let old = Editor::open(broken.step.into_bytes(), ModelFormat::Step).expect("reads");
    let old = PreparedModel::from(old.model().meshes().expect("triangles"));
    let mut s = Solid::new();
    for (z, color) in [(0.0, [1.0, 0.0, 0.0]), (30.0, [0.0, 0.0, 1.0])] {
        block(&mut s, [0.0, 0.0, z], [4.0, 4.0, z + 10.0]);
        s.face([0.0, 0.0, 1.0], &[square([0.0; 2], [4.0; 2], z + 10.0)]);
        s.solid("tower", Some(color));
    }
    let tower = pcb_scene3d::loaders::read_bytes(s.file(&[]).as_bytes(), ModelFormat::Step);
    let tower = PreparedModel::from(tower.expect("reads"));
    let new = all.with_model(3, 0, &old, &tower).expect("shows it");
    for (instance, component) in [(0, 0), (0, 1), (3, 1)] {
        let of = |data| meshes(data, instance, component);
        assert_eq!(of(&new), of(&all), "{instance} {component}");
    }
    let ids: Vec<u32> = meshes(&new, 3, 0)
        .iter()
        .map(|(id, _, _)| id.index)
        .collect();
    assert_eq!(ids, [0, 1]);
    let (low, high) = new.components[&10];
    assert!((high[2] - low[2] - 40.0).abs() < 1e-4, "{low:?} {high:?}");
    assert!((new.bounds.1[2] - high[2]).abs() < 1e-4);
    assert!(all.with_model(3, 5, &old, &tower).is_none());
    assert!(all.with_model(1, 0, &old, &tower).is_none());
    // And back: the scene is as large as before.
    let back = new.with_model(3, 0, &tower, &old).expect("shows the tower");
    assert_eq!(back.bounds, all.bounds);
    assert_eq!(back.components, all.components);
}

/// PV-REPAIR-6.1, PV-ASM-1.4, PV-ASM-4.5
#[test]
fn a_replaced_model_goes_along_when_its_board_is_moved() {
    let broken = housing(false, &[]);
    let one = scene(broken.step.as_bytes());
    let old = Editor::open(broken.step.into_bytes(), ModelFormat::Step).expect("reads");
    let old = PreparedModel::from(old.model().meshes().expect("triangles"));
    let mut s = Solid::new();
    block(&mut s, [0.0; 3], [4.0, 4.0, 60.0]);
    s.face([0.0, 0.0, 1.0], &[square([0.0; 2], [4.0; 2], 60.0)]);
    s.solid("tower", None);
    let tower = pcb_scene3d::loaders::read_bytes(s.file(&[]).as_bytes(), ModelFormat::Step);
    let tower = PreparedModel::from(tower.expect("reads"));

    let mut all = Scene3dData::default();
    for (instance, first) in [(1, 0), (2, 10)] {
        all.append(&one, &Transform::IDENTITY, instance, first)
            .expect("added");
    }
    let mut features = Features::default();
    let known = features.all(&all, 2).expect("features")[0];
    let other = features.all(&all, 1).expect("features")[0];
    let mut new = all.with_model(2, 0, &old, &tower).expect("shows it");
    assert_eq!(features.get(&new, known.id), Err(AssemblyError::Stale));
    assert_eq!(features.get(&new, other.id), Ok(other));

    let top = |data: &Scene3dData| data.components[&10].1;
    let before = top(&new);
    let pose = Pose::at([7.0, 0.0, 100.0]);
    new.set_instance_pose(2, pose).expect("moves");
    let after = top(&new);
    for (k, by) in [7.0, 0.0, 100.0].into_iter().enumerate() {
        assert!(
            (after[k] - before[k] - by).abs() < 1e-4,
            "{before:?} {after:?}"
        );
    }
    let placed = new.with_model(2, 0, &tower, &old).expect("shows the tower");
    let mut wanted = all;
    wanted.set_instance_pose(2, pose).expect("moves");
    assert_eq!(placed.bounds, wanted.bounds);
}
