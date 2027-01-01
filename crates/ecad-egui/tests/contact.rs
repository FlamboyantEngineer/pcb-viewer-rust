//! The list of contacts and what it shows of a pair in the scene.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::MeshId;
use ecad_egui::assembly::LengthUnit;
use ecad_egui::contact::{
    ContactEvents, ContactFilter, ContactPanel, PairLook, bodies_of, describe, geometry_of,
};
use ecad_egui::material::{Assignment, Material, MaterialMap};
use ecad_egui::scene3d::{OrbitCamera, Scene3dData, Scene3dView, ViewPreset};
use ecad_field::Transform;
use ecad_model::Board;
use ecad_model::geometry::{Contour, mm};
use egui::epaint::Shape;
use fixture::Harness;
use pcb_scene3d::contact::{
    Assembly, Class, ContactShape, GeometryError, PairResult, Report, Settings, Validity,
};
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
        format!("{}: {}", pair.class, describe(pair, LengthUnit::Mm))
    };
    assert_eq!(says(1, 2), "Touching: faces, 100 mm²");
    assert_eq!(says(2, 3), "Small gap: 0.05 mm");
    assert_eq!(says(2, 5), "Touching: along 5.0021 mm");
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

/// What the default look paints of a pair over a frame of the view.
fn marks(h: &mut Harness, view: &mut Scene3dView, pair: &PairResult) -> Vec<Shape> {
    let mut only = Vec::new();
    h.output(|ui| {
        let events = view.show(ui, &BTreeSet::new());
        let rect = events.response.unwrap().rect;
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("marks"));
        let painter = ui.ctx().layer_painter(layer).with_clip_rect(rect);
        PairLook::default().paint(&painter, view, pair);
        only = ui.ctx().graphics(|g| {
            g.get(layer)
                .map(|l| l.all_entries().map(|s| s.shape.clone()).collect())
                .unwrap_or_default()
        });
    });
    only
}

#[test]
fn marks_lie_where_the_bodies_meet_and_focus_brings_them_into_view() {
    let (scene, report) = five();
    let mut view = Scene3dView::new(Arc::new(scene));
    let mut h = Harness::new();
    let mut draw =
        |view: &mut Scene3dView, [a, b]: [u64; 2]| marks(&mut h, view, report.pair(a, b).unwrap());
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
    let says = |s: &Shape| matches!(s, Shape::Text(t) if t.galley.text() == "0.05 mm");
    assert!(shapes.iter().any(says));

    let before = view.camera;
    let gap = report.pair(2, 3).unwrap();
    PairLook::default().focus(&mut view, gap);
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

/// PV-CONTACT-1.7 and 5.8: two copies of a board with a part on it, the upper one standing on the part
/// of the lower one.
#[test]
fn bodies_of_a_scene_are_checked_between_its_boards() {
    let board = fixture::board(4, 3);
    let built = build_scene(&board, &SceneOptions::default());
    let whole = Scene3dData::from_scene(&built, &board, &mut NoModels);
    let bare = whole.filtered(|m| m.id.component.is_none());
    assert!(bare.meshes.iter().any(|m| m.layer_id() != Some("board")));
    let [laminate] = &bodies_of(&bare)[..] else {
        panic!("a bare board is one body");
    };
    assert_eq!((laminate.instance, laminate.component), (0, None));
    let (low, high) = laminate.geometry.as_ref().unwrap().bounds();
    let sheets = bare.filtered(|m| m.layer_id() != Some("board"));
    let [nothing] = &bodies_of(&sheets)[..] else {
        panic!("sheets alone are named");
    };
    assert_eq!(
        nothing.geometry.as_ref().unwrap_err(),
        &GeometryError::Empty
    );

    // A cube of 10 mm in the middle of the board, named as its component 5.
    let mut part = bare;
    let middle = [0, 1].map(|k| f64::midpoint(low[k], high[k]) - 5.0);
    let place = Transform::new(translate(middle[0], middle[1], high[2])).unwrap();
    part.append(&cube(), &place, 1, 0).unwrap();
    for mesh in part.meshes.iter_mut().filter(|m| m.id.instance == 1) {
        mesh.id.instance = 0;
        mesh.id.component = Some(5);
    }
    let bodies = bodies_of(&part);
    let names: Vec<_> = bodies.iter().map(|b| b.component).collect();
    assert_eq!(names, [None, Some(5)]);

    let mut assembly = Assembly::new(Settings::default()).unwrap();
    let up = high[2] - low[2] + 10.0;
    for (id, body) in (0..).zip(bodies) {
        let geometry = Arc::new(body.geometry.unwrap());
        for (copy, pose) in [(0, translate(0.0, 0.0, 0.0)), (1, translate(0.0, 0.0, up))] {
            let own = Arc::clone(&geometry);
            assembly.insert(10 * copy + id, 1, own, pose).unwrap();
            assembly.set_group(10 * copy + id, Some(copy)).unwrap();
        }
    }
    let report = assembly.check(&|_| true);
    let pairs: Vec<_> = report.pairs.iter().map(|p| (p.bodies, p.class)).collect();
    assert_eq!(pairs, [([1, 10], Class::Touching)]);
    assert_eq!(report.left_out, 2);
}

/// PV-CONTACT-1.7
#[test]
fn a_body_that_is_no_board_can_touch_others_whatever_its_name_is() {
    let ring = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    let named = |name: &str, low: f64| {
        let mut mesh = Mesh::new(name, 0);
        mesh.prism(std::slice::from_ref(&ring), low, low + 1.0);
        let metal = pcb_scene3d::Material::from_srgb_f32("metal", [0.7, 0.7, 0.7, 1.0], 0.5, 0.5);
        (mesh, metal)
    };
    let part = Scene3dData::from_meshes([named("lid", 0.0), named("copper_top", 4.0)]);
    let [body] = &bodies_of(&part)[..] else {
        panic!("one body");
    };
    let bounds = body.geometry.as_ref().unwrap().bounds();
    assert_eq!(bounds, ([0.0, 0.0, 0.0], [10.0, 10.0, 5.0]));
}

/// PV-CONTACT-6.5: the crossing of two threads has thousands of pieces.
#[test]
fn a_line_in_many_pieces_is_painted_as_few_shapes() {
    let (scene, report) = five();
    let mut view = Scene3dView::new(Arc::new(scene));
    let mut pair = report.pair(1, 4).unwrap().clone();
    let at = |i: i32| [9.5, 5.0, f64::from(i) * 0.002];
    let overlap = pair.overlap.as_mut().unwrap();
    overlap.crossing = (0..5000).map(|i| [at(i), at(i + 1)]).collect();
    let mut h = Harness::new();
    let shapes = marks(&mut h, &mut view, &pair);
    assert!(shapes.len() < 10, "{}", shapes.len());
    let ends = [0, 5000].map(|i| view.project(at(i).map(|v| v as f32)).unwrap());
    let mut lines = shapes.iter().rev().filter_map(|s| match s {
        Shape::Mesh(mesh) => Some(mesh),
        _ => None,
    });
    let line = lines.next().expect("the line in its colour");
    assert_eq!(line.vertices[0].color, PairLook::default().mark);
    for end in ends {
        let near = |v: &egui::epaint::Vertex| v.pos.distance(end) < 2.5;
        assert!(line.vertices.iter().any(near), "it reaches {end:?}");
    }
}

/// PV-CONTACT-6.5: seen from near, corners of a contact lie behind the eye.
#[test]
fn a_contact_that_fills_the_picture_is_painted() {
    let (scene, report) = five();
    let mut view = Scene3dView::new(Arc::new(scene));
    let mut camera = OrbitCamera::default();
    camera.target = [5.0, 5.0, 10.0];
    camera.distance = 3.0;
    camera.pitch = 20.0;
    view.restore_camera(camera);
    let mut h = Harness::new();
    let shapes = marks(&mut h, &mut view, report.pair(1, 2).unwrap());
    let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    let seen = corners.map(|[x, y]| view.project([x, y, 10.0]).is_some());
    assert!(seen.contains(&false), "one is behind the eye");
    let [Shape::Mesh(area)] = shapes.as_slice() else {
        panic!("one area, not {} shapes", shapes.len());
    };
    let middle = view.project([5.0, 5.0, 10.0]).unwrap();
    let covers = area.indices.as_chunks::<3>().0.iter().any(|t| {
        let [a, b, c] = t.map(|i| area.vertices[i as usize].pos);
        let side = |p: egui::Pos2, q: egui::Pos2| (q - p).rot90().dot(middle - p);
        let sides = [side(a, b), side(b, c), side(c, a)];
        sides.iter().all(|s| *s >= -1.0) || sides.iter().all(|s| *s <= 1.0)
    });
    assert!(covers, "the area is where the camera looks");
}

/// PV-CONTACT-6.5
#[test]
fn the_length_of_a_gap_stays_in_the_picture() {
    let (scene, report) = five();
    let mut view = Scene3dView::new(Arc::new(scene));
    let gap = report.pair(2, 3).unwrap();
    let mut h = Harness::new();
    PairLook::default().focus(&mut view, gap);
    let place = |view: &Scene3dView| view.project(gap.witness[0].map(|v| v as f32)).unwrap();
    marks(&mut h, &mut view, gap);
    // Along the axis across the picture until the gap is at its right edge.
    let yaw = view.camera.yaw.to_radians();
    while place(&view).x < 780.0 {
        view.camera.target[0] += 0.2 * yaw.sin();
        view.camera.target[1] -= 0.2 * yaw.cos();
        marks(&mut h, &mut view, gap);
    }
    let shapes = marks(&mut h, &mut view, gap);
    let text = shapes.iter().find_map(|s| match s {
        Shape::Text(t) => Some(t.visual_bounding_rect()),
        _ => None,
    });
    let text = text.expect("the length");
    assert!(text.right() <= 800.0 && text.width() > 20.0, "{text:?}");
}

/// PV-CONTACT-6.2
#[test]
fn the_largest_gap_hides_gaps_and_no_contacts() {
    let (_, report) = five();
    let none = ContactFilter {
        largest_gap: 0.0,
        ..ContactFilter::default()
    };
    let mut pair = report.pair(1, 2).unwrap().clone();
    pair.separation = 4e-4;
    assert!(none.has(&pair), "it touches within the distance for that");
    pair.class = Class::Unresolved;
    assert!(none.has(&pair));
    pair.class = Class::WithinTolerance;
    assert!(!none.has(&pair));
}

/// PV-CONTACT-6.3
#[test]
fn a_pair_that_was_not_checked_is_not_called_clear() {
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    let own = Arc::new(geometry_of(&cube(), |_| true).unwrap());
    for id in [1, 2] {
        let pose = translate(0.0, 0.0, 10.0 * id as f64);
        assembly.insert(id, 1, Arc::clone(&own), pose).unwrap();
    }
    assembly.insert_unavailable(7, 1, "no model").unwrap();
    let mut h = Harness::new();
    let mut says = |report: &Report, pair: [u64; 2], text: &str| {
        let mut panel = ContactPanel::default();
        panel.selected = Some(pair);
        let shown = show(&mut h, &mut panel, report);
        assert!(
            shown.texts.iter().any(|(t, _)| t == text),
            "{:?}",
            shown.texts
        );
    };
    let stopped = assembly.check(&|_| false);
    says(&stopped, [1, 2], "This pair is not checked yet.");
    says(&stopped, [2, 1], "Nothing is checked yet.");
    says(&stopped, [1, 7], "Block 7 was not checked: no model");
    says(&stopped, [1, 9], "Block 9 is not in the assembly.");
    assembly.set_pose(2, translate(0.0, 0.0, 50.0)).unwrap();
    for id in [1, 2] {
        assembly.set_group(id, Some(3)).unwrap();
    }
    let left_out = assembly.check(&|_| true);
    says(&left_out, [1, 2], "This pair is left out of the check.");
    assembly.set_group(2, None).unwrap();
    let apart = assembly.check(&|_| true);
    says(&apart, [1, 2], "The picked bodies are not near each other.");
    says(&apart, [1, 2], "No bodies come near each other.");
}

/// PV-CONTACT-6.1: a report of 2,000 pairs lays out the rows in view.
#[test]
fn a_long_list_shows_the_rows_in_view_and_the_picked_one() {
    let (_, mut report) = five();
    let one = report.pair(1, 2).unwrap().clone();
    report.pairs = (0..2000)
        .map(|i| {
            let bodies = [i, i + 10_000];
            Arc::new(PairResult {
                bodies,
                ..one.clone()
            })
        })
        .collect();
    let (mut h, mut panel) = (Harness::new(), ContactPanel::default());
    let calls = std::cell::Cell::new(0);
    let mut shown = |panel: &mut ContactPanel| {
        calls.set(0);
        let out = h.output(|ui| {
            panel.show(ui, &report, |body| {
                calls.set(calls.get() + 1);
                name(body)
            });
        });
        assert!(calls.get() < 100, "{} names", calls.get());
        texts(&out.shapes)
    };
    let first = shown(&mut panel);
    assert!(
        first
            .iter()
            .any(|(t, _)| t.starts_with("Block 0 / Block 10000"))
    );
    panel.selected = Some([1500, 11_500]);
    let mut last = Vec::new();
    for _ in 0..30 {
        last = shown(&mut panel);
    }
    let row = last
        .iter()
        .find(|(t, _)| t.contains("Block 1500 / Block 11500\n"));
    let (_, at) = row.expect("the picked row is scrolled to");
    assert!((0.0..600.0).contains(&at.y), "{at:?}");
}

/// PV-CONTACT-6.3
#[test]
fn many_bodies_without_geometry_are_counted_in_the_panel() {
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    for id in 0..60 {
        assembly.insert_unavailable(id, 1, "no model").unwrap();
    }
    let report = assembly.check(&|_| true);
    let (mut h, mut panel) = (Harness::new(), ContactPanel::default());
    let shown = show(&mut h, &mut panel, &report);
    let header = "Bodies: 60 without geometry";
    let found = shown.texts.iter().find(|(t, _)| t == header);
    let (_, at) = found.unwrap_or_else(|| panic!("{:?}", shown.texts));
    assert!((0.0..600.0).contains(&at.y), "{at:?}");
    assert!(shown.texts.len() < 30, "{}", shown.texts.len());
    click(&mut h, &mut panel, &report, header);
    let mut open = show(&mut h, &mut panel, &report);
    for _ in 0..30 {
        open = show(&mut h, &mut panel, &report);
    }
    let names = open.texts.iter().filter(|(t, _)| t.ends_with("no model"));
    assert!((3..60).contains(&names.count()), "{:?}", open.texts);
}

/// PV-CONTACT-6.7
#[test]
fn numbers_have_the_digits_that_count_and_the_unit_of_the_host() {
    let (_, report) = five();
    let mut pair = report.pair(1, 2).unwrap().clone();
    let Some(ContactShape::Face { area, .. }) = pair.contacts.first_mut().map(|c| &mut c.shape)
    else {
        panic!("a face");
    };
    *area = 0.004;
    assert_eq!(describe(&pair, LengthUnit::Mm), "faces, 0.004 mm²");
    assert_eq!(describe(&pair, LengthUnit::Mil), "faces, 6.2 mil²");
    let gap = report.pair(2, 3).unwrap();
    assert_eq!(describe(gap, LengthUnit::Mil), "1.969 mil");

    let (mut h, mut panel) = (Harness::new(), ContactPanel::default());
    panel.unit = LengthUnit::Mil;
    let shown = show(&mut h, &mut panel, &report);
    let has = |text: &str| shown.texts.iter().any(|(t, _)| t.contains(text));
    assert!(has("Small gap: 1.969 mil"), "{:?}", shown.texts);
    assert!(!has(" mm"), "{:?}", shown.texts);
}

/// PV-CONTACT-6.11
#[test]
fn the_panel_speaks_the_language_of_the_host() {
    let mut h = Harness::new();
    ecad_egui::translate(&h.ctx, |word| fixture::bracketed(word));
    let mut read = |report: &Report, panel: &mut ContactPanel| {
        let mut texts = Vec::new();
        for _ in 0..2 {
            let out = h.output(|ui| {
                panel.show(ui, report, |body| format!("Nr {body}"));
            });
            texts = fixture::written(&out.shapes);
        }
        let left = fixture::untranslated(&texts, &["Nr", "mm"]);
        assert_eq!(left, [""; 0]);
        texts
    };
    let (_, report) = five();
    for pair in [[1, 4], [1, 2], [2, 3], [1, 9]] {
        let mut panel = ContactPanel::default();
        panel.selected = Some(pair);
        read(&report, &mut panel);
    }
    let mut assembly = Assembly::new(Settings::default()).unwrap();
    // A pyramid without its floor.
    let corners = [[0.0; 3], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]];
    let sides = [0, 1, 3, 1, 2, 3, 2, 0, 3];
    let open = pcb_scene3d::contact::Geometry::new(&corners, &sides).unwrap();
    assembly
        .insert(1, 1, Arc::new(open), translate(0.0, 0.0, 0.0))
        .unwrap();
    assembly.insert_unavailable(7, 1, "#?").unwrap();
    let texts = read(&assembly.check(&|_| false), &mut ContactPanel::default());
    assert!(texts.iter().any(|t| t.contains("open edges")), "{texts:?}");
}

/// PV-CONTACT-6.1: the bar of a list that has just become empty can be pressed.
#[test]
fn a_press_on_the_bar_of_a_list_that_is_gone_does_not_panic() {
    let (_, full) = five();
    let mut empty = full.clone();
    empty.pairs.clear();
    let bar = |y: f32, frames: usize| {
        let (mut h, mut panel) = (Harness::new(), ContactPanel::default());
        let mut long = full.clone();
        long.pairs = (0..40).flat_map(|_| full.pairs.iter().cloned()).collect();
        for _ in 0..3 {
            show(&mut h, &mut panel, &long);
        }
        h.hover(796.0, y);
        for _ in 0..20 {
            show(&mut h, &mut panel, &long);
        }
        for _ in 0..frames {
            show(&mut h, &mut panel, &empty);
        }
        h.primary(796.0, y, true);
        let shown = show(&mut h, &mut panel, &empty);
        assert!(!shown.events.changed);
        assert!(!shown.texts.iter().any(|(t, _)| t.contains("Block 1 / ")));
    };
    for y in (60..400).step_by(10) {
        for frames in [0, 1, 3] {
            bar(y as f32, frames);
        }
    }
}
