//! The list of contacts and what it shows of a pair in the scene.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::MeshId;
use ecad_egui::contact::{
    ContactEvents, ContactFilter, ContactPanel, PairLook, class_name, describe, geometry_of,
};
use ecad_egui::material::{Assignment, Material, MaterialMap};
use ecad_egui::scene3d::{Scene3dData, Scene3dView, ViewPreset};
use ecad_field::Transform;
use ecad_model::Board;
use ecad_model::geometry::{Contour, mm};
use egui::epaint::Shape;
use fixture::Harness;
use pcb_scene3d::contact::{Assembly, Class, GeometryError, Report, Settings, Validity};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::math::translate;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Scene, SceneOptions, build_scene};

/// A cube of 10 mm as a scene of its own.
fn cube() -> Scene3dData {
    let mut mesh = Mesh::new("cube", 0);
    let ring = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    mesh.prism(&[ring], 0.0, 10.0);
    let scene = Scene {
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels)
}

/// Bodies 1 to 5: 2 touches 1, 3 is 0.05 above 2, 4 is 1 deep in 1, and 5 touches 1 over less.
fn five() -> (Scene3dData, Report) {
    let part = cube();
    let geometry = Arc::new(geometry_of(&part, |_| true).unwrap());
    let mut scene = Scene3dData::default();
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    let places = [
        [0.0, 0.0, 0.0],
        [0.0, 0.0, 10.0],
        [0.0, 0.0, 20.05],
        [9.0, 0.0, 0.0],
        [-10.0, 5.0, 0.0],
    ];
    for (id, [x, y, z]) in (1..).zip(places) {
        let pose = translate(x, y, z);
        let placed = Transform::new(pose).unwrap();
        scene.append(&part, &placed, id, 0).unwrap();
        let own = Arc::clone(&geometry);
        assembly.insert(id.into(), 1, own, pose).unwrap();
    }
    let report = assembly.check(&|_| true);
    (scene, report)
}

fn name(body: u64) -> String {
    format!("Block {body}")
}

/// The pictures of a frame with their texts and where these are.
fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, egui::Pos2)> {
    fn read(shape: &Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            Shape::Text(t) => out.push((
                t.galley.text().to_owned(),
                t.visual_bounding_rect().center(),
            )),
            Shape::Vec(all) => all.iter().for_each(|s| read(s, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for shape in shapes {
        read(&shape.shape, &mut out);
    }
    out
}

struct Shown {
    texts: Vec<(String, egui::Pos2)>,
    events: ContactEvents,
}

fn show(h: &mut Harness, panel: &mut ContactPanel, report: &Report) -> Shown {
    let mut events = ContactEvents::default();
    let out = h.output(|ui| events = panel.show(ui, report, name));
    Shown {
        texts: texts(&out.shapes),
        events,
    }
}

fn click(h: &mut Harness, panel: &mut ContactPanel, report: &Report, text: &str) -> ContactEvents {
    // The first frame lays out, the second takes the click.
    let shown = show(h, panel, report);
    let found = shown.texts.iter().find(|(t, _)| t.contains(text));
    let (_, at) = found.unwrap_or_else(|| panic!("{text:?} is not in {:?}", shown.texts));
    h.click(at.x, at.y);
    show(h, panel, report).events
}

#[test]
fn the_list_begins_with_what_most_needs_a_look() {
    let (_, report) = five();
    let bodies = |filter: &ContactFilter| -> Vec<[u64; 2]> {
        filter.list(&report).iter().map(|p| p.bodies).collect()
    };
    let all = ContactFilter::default();
    // Bodies 2 and 4 share an edge 9 to 10 mm along X at the height 10: a strip of 10 mm².
    assert_eq!(
        bodies(&all),
        [[1, 4], [1, 2], [1, 5], [2, 4], [2, 5], [2, 3]]
    );
    let of_3 = ContactFilter {
        body: Some(3),
        ..all.clone()
    };
    assert_eq!(bodies(&of_3), [[2, 3]]);
    let near = ContactFilter {
        largest_gap: 0.04,
        ..all.clone()
    };
    assert!(!bodies(&near).contains(&[2, 3]));
    let thick = ContactFilter {
        least_overlap: 1.5,
        ..all.clone()
    };
    assert!(!bodies(&thick).contains(&[1, 4]));
    let touching = ContactFilter {
        classes: vec![Class::Touching],
        ..all
    };
    assert_eq!(bodies(&touching).len(), 4);
}

#[test]
fn results_are_described_with_their_numbers() {
    let (_, report) = five();
    let says = |a, b| {
        let pair = report.pair(a, b).unwrap();
        format!("{}: {}", class_name(pair.class), describe(pair))
    };
    assert_eq!(says(1, 2), "Touching: faces, 100.00 mm²");
    assert_eq!(says(2, 3), "Small gap: 0.0500 mm");
    assert_eq!(says(2, 5), "Touching: along 5.00 mm");
    let overlap = says(1, 4);
    assert!(
        overlap.starts_with("Overlap: ") && overlap.contains("mm thick, about"),
        "{overlap}"
    );
}

#[test]
fn a_row_picks_its_pair_and_buttons_focus_and_clear_it() {
    let (_, report) = five();
    let (mut h, mut panel) = (Harness::new(), ContactPanel::default());
    let events = click(&mut h, &mut panel, &report, "Block 2 / Block 3");
    assert!(events.changed);
    assert_eq!(panel.selected, Some([2, 3]));
    assert_eq!(panel.result(&report).unwrap().class, Class::WithinTolerance);

    let events = click(&mut h, &mut panel, &report, "Focus");
    assert_eq!(events.focus, Some([2, 3]));
    assert!(!events.changed);

    // A filter that hides the row keeps the pair.
    click(&mut h, &mut panel, &report, "Small gap 1");
    assert!(!panel.filter.classes.contains(&Class::WithinTolerance));
    assert_eq!(panel.selected, Some([2, 3]));

    let events = click(&mut h, &mut panel, &report, "Clear");
    assert!(events.changed);
    assert_eq!(panel.selected, None);
}

#[test]
fn the_panel_says_what_was_not_checked() {
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    let own = Arc::new(geometry_of(&cube(), |_| true).unwrap());
    for id in [1, 2] {
        let pose = translate(id as f64, 0.0, 0.0);
        assembly.insert(id, 1, Arc::clone(&own), pose).unwrap();
    }
    assembly.insert_unavailable(7, 1, "no model").unwrap();
    let stopped = assembly.check(&|_| false);
    let (mut h, mut panel) = (Harness::new(), ContactPanel::default());
    let shown = show(&mut h, &mut panel, &stopped);
    let has = |text: &str| shown.texts.iter().any(|(t, _)| t == text);
    assert!(has("1 pairs not checked yet"), "{:?}", shown.texts);
    assert!(
        has("Block 7 was not checked: no model"),
        "{:?}",
        shown.texts
    );
}

/// A board of 20 x 10 mm with its laminate from -1.6 to 0, and two blocks on each other below it:
/// instances 1 and 2.
fn below_a_board() -> Scene3dData {
    let board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            fixture::p(-10.0, -10.0),
            fixture::p(20.0, 20.0),
        )],
        ..Board::default()
    };
    let built = build_scene(&board, &SceneOptions::default());
    let mut scene = Scene3dData::from_scene(&built, &board, &mut NoModels);
    for (id, z) in [(1, -15.0), (2, -25.0)] {
        let placed = Transform::new(translate(0.0, 0.0, z)).unwrap();
        scene.append(&cube(), &placed, id, 0).unwrap();
    }
    scene
}

fn frame(h: &mut Harness, view: &mut Scene3dView) {
    h.output(|ui| {
        view.show(ui, &BTreeSet::new());
    });
}

/// PV-CONTACT-6.4: the board has its own surface and keeps it, however much of it is left.
#[test]
fn a_picked_pair_is_found_through_the_board_that_lies_over_it() {
    let scene = Arc::new(below_a_board());
    let mut view = Scene3dView::new(Arc::clone(&scene));
    view.camera.preset(ViewPreset::Top);
    let mut h = Harness::new();
    frame(&mut h, &mut view);
    let at = view.project([5.0, 5.0, 0.0]).unwrap();
    let found = |view: &mut Scene3dView| view.surface_at(at).map(|p| p.mesh.unwrap().instance);
    assert_eq!(found(&mut view), Some(0), "the board");

    let look = PairLook::default();
    let side = |mesh: MeshId| [1, 2].iter().position(|i| *i == mesh.instance);
    view.set_highlight(Some(Arc::new(look.highlight(&scene, side))));
    assert_eq!(found(&mut view), Some(1), "through the faded laminate");
    // Of the other pair the body below is found through the one that is faded now.
    let below = |mesh: MeshId| (mesh.instance == 2).then_some(0);
    view.set_highlight(Some(Arc::new(look.highlight(&scene, below))));
    assert_eq!(found(&mut view), Some(2));
    let nothing_fades = PairLook {
        others: 1.0,
        ..look
    };
    view.set_highlight(Some(Arc::new(nothing_fades.highlight(&scene, side))));
    assert_eq!(found(&mut view), Some(0));
    view.set_highlight(None);
    assert_eq!(found(&mut view), Some(0));
    assert!(Arc::ptr_eq(view.data(), &scene));
}

/// PV-CONTACT-6.4: a scene can have materials and a picked pair.
#[test]
fn a_picked_pair_leaves_the_materials_of_the_scene_as_they_are() {
    let scene = Arc::new(below_a_board());
    let mut map = MaterialMap::default();
    let steel = Material::new("steel", "Steel");
    let all = scene.regions();
    map.assignments = all.iter().map(|r| Assignment::new(r, &steel)).collect();
    map.materials = vec![steel];
    let mut view = Scene3dView::new(Arc::clone(&scene));
    view.set_materials(Some(Arc::new(map)));
    view.material_view.active = true;
    view.camera.preset(ViewPreset::Top);
    let mut h = Harness::new();
    frame(&mut h, &mut view);
    let at = view.project([5.0, 5.0, 0.0]).unwrap();
    let checked = view.checked_materials().unwrap();
    let side = |mesh: MeshId| [1, 2].iter().position(|i| *i == mesh.instance);
    let pair = PairLook::default().highlight(&scene, side);
    assert_eq!(view.region_at(at).unwrap().instance, 0);
    view.set_highlight(Some(Arc::new(pair)));
    assert_eq!(view.region_at(at).unwrap().instance, 1);
    let after = view.checked_materials().unwrap();
    assert!(Arc::ptr_eq(&checked, &after), "nothing is checked again");
    assert_eq!(after.problems(), []);
}

/// PV-CONTACT-6.4
#[test]
fn a_picked_pair_has_its_colours_and_the_others_are_faded() {
    let (scene, _) = five();
    let look = PairLook::default();
    let shown = look.highlight(&scene, |mesh| {
        [2, 3].iter().position(|i| *i == mesh.instance)
    });
    assert_eq!(shown.meshes.len(), 2);
    for (mesh, own) in &shown.meshes {
        let color = if mesh.instance == 2 { look.a } else { look.b };
        assert_eq!(own.color, color);
        assert!((own.presence - look.bodies).abs() < 1e-6);
    }
    assert!((shown.rest - look.others).abs() < 1e-6);
}

#[test]
fn marks_lie_where_the_bodies_meet_and_focus_brings_them_into_view() {
    let (scene, report) = five();
    let mut view = Scene3dView::new(Arc::new(scene));
    let mut h = Harness::new();
    let look = PairLook::default();
    let mut draw = |view: &mut Scene3dView, pair: [u64; 2]| {
        let result = report.pair(pair[0], pair[1]).unwrap();
        let mut only = Vec::new();
        h.output(|ui| {
            let events = view.show(ui, &BTreeSet::new());
            let rect = events.response.unwrap().rect;
            let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("marks"));
            look.paint(
                &ui.ctx().layer_painter(layer).with_clip_rect(rect),
                view,
                result,
            );
            only = ui.ctx().graphics(|g| {
                g.get(layer)
                    .map(|l| l.all_entries().map(|s| s.shape.clone()).collect())
                    .unwrap_or_default()
            });
        });
        only
    };
    // The area between 1 and 2 is 10 by 10 at the height 10.
    let shapes = draw(&mut view, [1, 2]);
    let [Shape::Mesh(mesh)] = shapes.as_slice() else {
        panic!("one area, not {} shapes", shapes.len());
    };
    for corner in [[0.0, 0.0, 10.0], [10.0, 10.0, 10.0]] {
        let at = view.project(corner).unwrap();
        let near = |v: &egui::epaint::Vertex| v.pos.distance(at) < 0.5;
        assert!(mesh.vertices.iter().any(near), "{corner:?}");
    }
    // The gap has a line between its ends and its length beside it.
    let shapes = draw(&mut view, [2, 3]);
    let says = |s: &Shape| matches!(s, Shape::Text(t) if t.galley.text() == "0.0500 mm");
    assert!(shapes.iter().any(says));

    let before = view.camera;
    let gap = report.pair(2, 3).unwrap();
    look.focus(&mut view, gap);
    draw(&mut view, [2, 3]);
    assert!(view.camera.distance < before.distance);
    assert!((view.camera.yaw - before.yaw).abs() < 1e-6);
    let at = view.project(gap.witness[0].map(|v| v as f32)).unwrap();
    assert!(at.distance(egui::pos2(400.0, 300.0)) < 10.0, "{at:?}");
}

#[test]
fn the_laminate_of_a_board_is_a_closed_body() {
    let board = fixture::board(4, 3);
    let built = build_scene(&board, &SceneOptions::default());
    let scene = Scene3dData::from_scene(&built, &board, &mut NoModels);
    let laminate: Vec<_> = (scene.meshes.iter())
        .filter(|m| m.layer_id() == Some("board"))
        .map(|m| m.id)
        .collect();
    let geometry = geometry_of(&scene, |id| laminate.contains(&id)).unwrap();
    assert_eq!(geometry.validity(), Validity::Closed);
    assert!(geometry.contains([0.5, 0.2, 0.0]) || geometry.contains([1.1, 1.3, 0.0]));
    assert_eq!(
        geometry_of(&scene, |_| false).unwrap_err(),
        GeometryError::Empty
    );
}
