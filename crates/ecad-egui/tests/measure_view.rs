//! Measure mode and align mode in the view (`specs/MEASURE.md`): what the pointer finds close up, beside
//! cuts and behind other parts, and what is written over the scene.

mod fixture;
#[path = "fixture/shown.rs"]
mod shown;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{
    AssemblyError, AssemblyEvent, Axis, FeatureKind, FeaturePart, Features, Handle, Pose, Shape,
};
use ecad_egui::measure::{
    Anchor, MeasureError, MeasureEvent, PickFilter, Quantity, Query, Spot, Subject,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dEvents, Scene3dView};
use ecad_egui::{Clip, Projection};
use ecad_field::geometry::{V3, length, sub};
use ecad_field::{Plane, Transform};
use egui::{Key, Pos2, Rect};
use pcb_scene3d::Material;
use pcb_scene3d::mesh::{Mesh, circle};
use shown::Shown;

fn solid(mesh: Mesh, opacity: f32) -> Scene3dData {
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, opacity], 0.9, 0.3);
    Scene3dData::from_meshes([(mesh, metal)])
}

fn rectangle(x: f64, y: f64) -> Vec<[f64; 2]> {
    let (x, y) = (x / 2.0, y / 2.0);
    vec![[-x, -y], [x, -y], [x, y], [-x, y]]
}

/// A block around its origin.
fn block([x, y, z]: V3) -> Scene3dData {
    let mut mesh = Mesh::new("block", 0);
    mesh.prism(&[rectangle(x, y)], -z / 2.0, z / 2.0);
    solid(mesh, 1.0)
}

/// A plate of 30 x 20 x 1.6 mm with a hole of 1.6 mm radius in its middle.
fn plate() -> Scene3dData {
    let mut mesh = Mesh::new("plate", 0);
    let hole = circle([0.0, 0.0], 1.6, 64);
    mesh.prism(&[rectangle(30.0, 20.0), hole], 0.0, 1.6);
    solid(mesh, 1.0)
}

/// A block of 20 x 20 x 4 mm whose top has more triangles than are looked at in one frame.
fn large() -> Scene3dData {
    let mut mesh = Mesh::new("large", 0);
    let n = 60_u32;
    let p = |i: u32, k: u32| [i, k].map(|v| f64::from(v) * 20.0 / f64::from(n) - 10.0);
    let (up, down) = (
        |[x, y]: [f64; 2]| [x, y, 2.0],
        |[x, y]: [f64; 2]| [x, y, -2.0],
    );
    for i in 0..n {
        for k in 0..n {
            let [a, b, c, d] = [p(i, k), p(i + 1, k), p(i + 1, k + 1), p(i, k + 1)];
            for [a, b, c] in [[a, b, c], [a, c, d]] {
                mesh.triangle(up(a), up(b), up(c));
                mesh.triangle(down(a), down(c), down(b));
            }
        }
        // The four walls.
        for [a, b] in [
            [p(i, 0), p(i + 1, 0)],
            [p(n, i), p(n, i + 1)],
            [p(i + 1, n), p(i, n)],
            [p(0, i + 1), p(0, i)],
        ] {
            mesh.triangle(down(a), down(b), up(b));
            mesh.triangle(down(a), up(b), up(a));
        }
    }
    solid(mesh, 1.0)
}

fn at(position: V3) -> Transform {
    Pose::at(position).transform().unwrap()
}

/// Parts at their places, numbered from 1 on.
fn scene(parts: &[(&Scene3dData, V3)]) -> Scene3dData {
    let mut scene = Scene3dData::default();
    for (i, (part, place)) in (1..).zip(parts) {
        scene.append(part, &at(*place), i, 0).unwrap();
    }
    scene
}

impl Shown {
    fn new(scene: Scene3dData) -> Self {
        let mut shown = Self::showing(Scene3dView::new(Arc::new(scene)));
        shown.frame();
        shown
    }

    fn measuring(scene: Scene3dData, quantity: Quantity) -> Self {
        let mut shown = Self::new(scene);
        shown.view.set_measuring(true);
        shown.view.measure.quantity = quantity;
        shown.frame();
        shown
    }

    /// Frames until something is so that a thread works out.
    fn frames_until(&mut self, is_so: impl Fn(&mut Scene3dView) -> bool) {
        for _ in 0..200_000 {
            if is_so(&mut self.view) {
                return;
            }
            self.frame();
            std::thread::yield_now();
        }
        panic!("it never came");
    }

    /// The texts over the scene, with where they are.
    fn texts(&mut self) -> Vec<(String, Rect)> {
        let view = &mut self.view;
        let output = self.harness.output(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        let texts = output.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        });
        texts.collect()
    }

    fn hover(&mut self, at: Pos2) -> Scene3dEvents {
        self.move_to(at)
    }

    /// A click right after what was before it.
    fn quick(&mut self, at: Pos2) -> Scene3dEvents {
        self.press(at);
        self.release(at)
    }

    /// A click long after the one before.
    fn click(&mut self, at: Pos2) -> Scene3dEvents {
        for _ in 0..40 {
            self.hover(at);
        }
        self.quick(at)
    }

    fn look(&mut self, target: V3, distance: f32, [yaw, pitch]: [f32; 2]) {
        let camera = &mut self.view.camera;
        camera.target = target.map(|v| v as f32);
        (camera.distance, camera.yaw, camera.pitch) = (distance, yaw, pitch);
        self.frame();
    }
}

fn is_edge(found: Result<Option<Subject>, MeasureError>) -> bool {
    matches!(found, Ok(Some(Subject::Feature(id))) if matches!(id.part, FeaturePart::Edge(_)))
}

/// PV-MEAS-7.10
#[test]
fn a_long_edge_is_found_also_with_an_end_behind_the_eye() {
    let mut shown = Shown::measuring(
        scene(&[(&block([200.0, 200.0, 2.0]), [0.0; 3])]),
        Quantity::Clearance,
    );
    let mut behind = 0;
    for (x, yaw) in [(0.0, -90.0), (80.0, -60.0), (80.0, -20.0), (80.0, 200.0)] {
        for distance in [400.0, 60.0, 20.0] {
            let on = [x, -100.0, 1.0];
            shown.look(on, distance, [yaw, 35.0]);
            let ends = [-100.0, 100.0].map(|x| shown.view.project([x, -100.0, 1.0]));
            behind += usize::from(ends.contains(&None));
            let place = shown.seen(on);
            let name = format!("x {x}, yaw {yaw}, {distance} mm away");
            for filter in [PickFilter::Auto, PickFilter::Edges] {
                shown.view.measure.filter = filter;
                assert!(is_edge(shown.view.subject_at(place)), "{name}, {filter:?}");
            }
            // The place on it is the one under the pointer, however the line was cut.
            shown.view.measure.filter = PickFilter::Points;
            let found = shown.view.subject_at(place).unwrap().unwrap();
            shown.view.measure.filter = PickFilter::Auto;
            let there = match found {
                Subject::Point(anchor) => anchor.at,
                Subject::Spot(_, Spot::Middle) => [0.0, -100.0, 1.0],
                other => panic!("{other:?}"),
            };
            assert!(length(sub(there, on)) < 0.1, "{name}: {there:?}");
        }
    }
    assert!(behind > 1, "an end is behind the eye in {behind} views");
}

/// PV-MEAS-7.10
#[test]
fn the_corner_before_the_eye_is_picked_while_the_other_one_is_behind_it() {
    let mut shown = Shown::measuring(
        scene(&[(&block([200.0, 200.0, 2.0]), [0.0; 3])]),
        Quantity::Clearance,
    );
    shown.look([95.0, -100.0, 1.0], 20.0, [200.0, 35.0]);
    let corner = shown.seen([100.0, -100.0, 1.0]);
    assert_eq!(shown.view.project([-100.0, -100.0, 1.0]), None);
    let found = shown.view.subject_at(corner);
    assert!(
        matches!(found, Ok(Some(Subject::Spot(_, Spot::Start | Spot::End)))),
        "{found:?}"
    );
}

/// PV-MEAS-7.10
#[test]
fn a_dimension_is_written_in_the_middle_of_the_part_that_is_in_the_picture() {
    let mut shown = Shown::new(scene(&[(&block([200.0, 200.0, 2.0]), [0.0; 3])]));
    let ends = [-90.0, 90.0].map(|x| {
        let anchor = Anchor::new(shown.view.data(), 1, [x, -100.0, 1.0]);
        Subject::Point(anchor.unwrap())
    });
    let query = Query::new(Quantity::Distance, ends);
    shown.view.annotate(&query).unwrap();
    for (target, distance, count) in [
        (80.0, 400.0, 1),
        (80.0, 20.0, 1),
        (0.0, 20.0, 1),
        (300.0, 20.0, 0),
    ] {
        shown.look([target, -100.0, 1.0], distance, [200.0, 35.0]);
        let texts = shown.texts();
        let own = texts.iter().filter(|(t, _)| t.starts_with("180 mm"));
        assert_eq!(
            own.count(),
            count,
            "at {target}, {distance} mm away: {texts:?}"
        );
    }
}

/// PV-MEAS-7.6
#[test]
fn a_corner_is_picked_only_where_it_can_be_seen() {
    let base = block([20.0, 20.0, 4.0]);
    let mut shown = Shown::measuring(scene(&[(&base, [0.0; 3])]), Quantity::Clearance);
    shown.view.camera.distance = 300.0;
    shown.frame();
    let corner = |found: &Result<Option<Subject>, MeasureError>| {
        matches!(found, Ok(Some(Subject::Spot(..))))
    };
    let (on, end) = (
        shown.seen([8.6, -10.0, 2.0]),
        shown.seen([10.0, -10.0, 2.0]),
    );
    assert!(on.distance(end) < 12.0);
    assert!(corner(&shown.view.subject_at(on)));
    for quantity in [Quantity::Clearance, Quantity::Distance] {
        shown.view.measure.quantity = quantity;
        let cut = Plane::across([9.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap();
        shown.view.clip = Some(Clip::new(cut));
        for _ in 0..3 {
            shown.frame();
        }
        let found = shown.view.subject_at(on);
        assert!(!corner(&found), "{quantity:?}: {found:?} was cut away");
        assert!(matches!(found, Ok(Some(_))));
        shown.view.clip = None;
        shown.frame();
        assert!(corner(&shown.view.subject_at(on)));
    }
    // Another part over the end of the edge, solid and see-through.
    for (opacity, is_seen) in [(1.0, false), (0.0, true)] {
        let mut lid = Mesh::new("lid", 0);
        lid.prism(&[rectangle(3.0, 6.0)], 0.0, 1.0);
        let parts = scene(&[
            (&base, [0.0; 3]),
            (&solid(lid, opacity), [10.7, -10.0, 3.0]),
        ]);
        let mut shown = Shown::measuring(parts, Quantity::Clearance);
        shown.look([8.6, -10.0, 2.0], 300.0, [-90.0, 89.0]);
        let on = shown.seen([8.6, -10.0, 2.0]);
        let found = shown.view.subject_at(on);
        assert_eq!(corner(&found), is_seen, "opacity {opacity}: {found:?}");
    }
}

/// PV-MEAS-7.4, PV-MEAS-7.7
#[test]
fn quick_clicks_at_one_place_are_one_pick_and_taking_a_face_out_has_its_own_event() {
    let mut shown = Shown::measuring(
        scene(&[(&block([20.0, 20.0, 4.0]), [0.0; 3])]),
        Quantity::Area,
    );
    let top = shown.seen([0.0, 0.0, 2.0]);
    let mut events = shown.click(top).measure;
    for _ in 0..2 {
        events.extend(shown.quick(top).measure);
    }
    let [MeasureEvent::Picked(face)] = events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(shown.view.measure_state().unwrap().picks, [face]);
    assert_eq!(shown.click(top).measure, [MeasureEvent::Dropped(face)]);
    assert_eq!(shown.view.measure_state().unwrap().picks.len(), 0);
}

/// PV-MEAS-7.7
#[test]
fn a_click_counts_where_it_was_made() {
    let part = block([20.0, 20.0, 4.0]);
    let parts = scene(&[(&part, [-15.0, 0.0, 0.0]), (&part, [15.0, 0.0, 0.0])]);
    let mut shown = Shown::new(parts);
    let [left, right] = [-15.0, 15.0].map(|x| shown.seen([x, 0.0, 2.0]));
    let hurry = |shown: &mut Shown| {
        shown.harness.click(left.x, left.y);
        // In a slow frame the hand is on its way to the next thing.
        shown.hover(right)
    };
    let hit = hurry(&mut shown).clicked.flatten().unwrap();
    assert_eq!(hit.mesh.instance, 1);
    shown.view.set_measuring(true);
    shown.view.measure.quantity = Quantity::Area;
    let told = hurry(&mut shown).measure;
    let picked = |e: &MeasureEvent| match e {
        MeasureEvent::Picked(Subject::Feature(id)) => Some(id.mesh.instance),
        _ => None,
    };
    assert_eq!(told.iter().map(picked).collect::<Vec<_>>(), [Some(1)]);
    shown.view.set_assembly_editing(true);
    shown.view.set_aligning(true).unwrap();
    hurry(&mut shown);
    let moving = shown.view.align_state().unwrap().moving();
    assert_eq!(moving.map(|m| m.instance), Some(1));
}

/// PV-ASM-7.8, PV-MEAS-7.7
#[test]
fn a_quick_click_after_one_that_came_too_early_picks() {
    let part = large();
    let pending = |shown: &mut Shown, at: Pos2| {
        shown.harness.hover(at.x, at.y);
        let events = shown.quick(at);
        (events.measure, events.assembly)
    };
    for aligns in [false, true] {
        let mut shown = Shown::measuring(scene(&[(&part, [0.0; 3])]), Quantity::Area);
        if aligns {
            shown.view.set_assembly_editing(true);
            shown.view.set_aligning(true).unwrap();
            shown.frame();
        }
        let at = shown.seen([1.0, 1.0, 2.0]);
        let refused = if aligns {
            (vec![], vec![AssemblyEvent::Refused(AssemblyError::Pending)])
        } else {
            (vec![MeasureEvent::Refused(MeasureError::Pending)], vec![])
        };
        assert_eq!(pending(&mut shown, at), refused);
        // That is over in a moment and no problem to read about.
        let problem = shown.view.align_state().and_then(|s| s.problem);
        assert_eq!(problem, None);
        let mut features = Features::default();
        features.all(shown.view.data(), 1).unwrap();
        shown.view.adopt_features(features);
        shown.view.subject_at(at).unwrap();
        let (measure, assembly) = pending(&mut shown, at);
        assert_ne!((measure.clone(), assembly.clone()), refused);
        assert!(!measure.is_empty() || !assembly.is_empty());
    }
}

/// PV-MEAS-7.7
#[test]
fn no_handle_takes_the_clicks_of_measure_mode() {
    let mut shown = Shown::new(scene(&[(&block([20.0, 20.0, 4.0]), [0.0; 3])]));
    shown.view.set_assembly_editing(true);
    shown.view.select_instance(Some(1)).unwrap();
    // With the arrow along X over the block.
    shown.view.set_pivot(1, [-9.0, 0.0, 2.0]).unwrap();
    shown.frame();
    let handle = shown.view.handle_position(Handle::Move(Axis::X)).unwrap();
    shown.view.set_measuring(true);
    shown.view.measure.quantity = Quantity::Clearance;
    shown.view.measure.filter = PickFilter::Bodies;
    shown.frame();
    assert_eq!(shown.view.handle_position(Handle::Move(Axis::X)), None);
    let events = shown.click(handle).measure;
    assert!(
        matches!(events[..], [MeasureEvent::Picked(Subject::Body(_))]),
        "{events:?}"
    );
}

/// PV-MEAS-7.8
#[test]
fn the_label_of_two_holes_has_the_gap_its_parts_and_the_distance_of_the_axes() {
    let holes = scene(&[(&plate(), [0.0; 3]), (&plate(), [40.0, 0.0, 0.0])]);
    let mut shown = Shown::measuring(holes, Quantity::Clearance);
    shown.view.measure.filter = PickFilter::Faces;
    shown.look([20.0, 0.0, 0.0], 120.0, [-90.0, 50.0]);
    let mut events = Vec::new();
    for x in [0.0, 40.0] {
        // The far side of the wall, which is seen through the hole.
        let wall = shown.seen([x, 1.6, 0.8]);
        events.extend(shown.click(wall).measure);
    }
    assert!(
        matches!(events.last(), Some(MeasureEvent::Measured { .. })),
        "{events:?}"
    );
    let texts = shown.texts();
    let lines = texts.iter().map(|(t, _)| t.lines().collect::<Vec<_>>());
    let label = lines.into_iter().find(|l| l.len() == 3);
    let label = label.unwrap_or_else(|| panic!("{texts:?}"));
    assert!(label[0].starts_with("≈ 36.8"), "{label:?}");
    assert!(
        label[1].starts_with("X 36.8") && label[1].contains("Z "),
        "{label:?}"
    );
    assert_eq!(label[2], "Between axes ≈ 40 mm");
}

/// PV-MEAS-4.4
#[test]
fn one_pick_of_something_round_says_how_wide_it_is() {
    let (wall, rim) = ([0.0, 1.6, 0.8], [0.0, 1.6, 1.6]);
    let picks = [
        (Quantity::Clearance, PickFilter::Faces, wall),
        (Quantity::Clearance, PickFilter::Edges, rim),
        (Quantity::Clearance, PickFilter::Axes, wall),
        (Quantity::Angle, PickFilter::Axes, rim),
        // The middle of the rim, and a point of the wall.
        (Quantity::Distance, PickFilter::Auto, rim),
        (Quantity::Distance, PickFilter::Auto, wall),
        (Quantity::Area, PickFilter::Auto, wall),
    ];
    for (quantity, filter, place) in picks {
        let mut shown = Shown::measuring(scene(&[(&plate(), [0.0; 3])]), quantity);
        shown.view.measure.filter = filter;
        shown.look([0.0; 3], 20.0, [-90.0, 50.0]);
        let at = shown.seen(place);
        shown.click(at);
        let state = shown.view.measure_state().unwrap();
        assert_eq!(state.picks.len(), 1, "{quantity:?} {filter:?}");
        let radius = state.radius.and_then(|m| m.diameter());
        assert!(
            radius.is_some_and(|d| (d - 3.2).abs() < 1e-3),
            "{quantity:?} {filter:?}: {radius:?}"
        );
        let texts = shown.texts();
        let is_both = |t: &str| t.starts_with("≈ Ø 3.2") && t.contains("\n≈ R 1.6");
        assert!(texts.iter().any(|(t, _)| is_both(t)), "{texts:?}");
        assert_eq!(shown.view.annotations(), []);

        shown.key(Key::Escape);
        assert_eq!(shown.view.measure_state().unwrap().radius, None);
        let texts = shown.texts();
        assert!(!texts.iter().any(|(t, _)| t.contains('R')), "{texts:?}");
    }
}

/// PV-MEAS-4.4
#[test]
fn the_radius_follows_the_pick_when_a_part_moves_or_is_hidden() {
    let mut shown = Shown::measuring(scene(&[(&plate(), [0.0; 3])]), Quantity::Clearance);
    let wall = shown.feature_id(1, |f| matches!(f.shape, Shape::Cylinder { .. }));
    shown.view.measure_pick(Subject::Feature(wall)).unwrap();
    let radius = |s: &Shown| s.view.measure_state().unwrap().radius;
    let label = |s: &mut Shown| s.texts().iter().any(|(t, _)| t.contains('Ø'));
    let before = radius(&shown).unwrap();
    shown
        .view
        .set_instance_pose(1, Pose::at([2.0, 0.0, 0.0]))
        .unwrap();
    shown.frame();
    let moved = shown.view.measure_now(&before.query).unwrap();
    assert_ne!(moved.witnesses(), before.witnesses());
    assert_eq!(radius(&shown).as_ref(), Some(&moved));
    shown.view.set_instance_visible(1, false);
    assert!(!label(&mut shown));
    assert_eq!(radius(&shown), Some(moved));
    shown.view.set_instance_visible(1, true);
    assert!(label(&mut shown));

    // A wall cannot be a point in a point-to-point distance.
    shown.view.measure.quantity = Quantity::Distance;
    assert!(!label(&mut shown));
    let state = shown.view.measure_state().unwrap();
    assert_eq!(state.picks, []);
    assert_eq!(state.radius, None);
}

/// PV-MEAS-4.4
#[test]
fn a_pick_of_something_flat_has_no_width_and_a_second_pick_measures_as_before() {
    let mut shown = Shown::measuring(scene(&[(&plate(), [0.0; 3])]), Quantity::Clearance);
    shown.view.measure.filter = PickFilter::Faces;
    shown.look([0.0; 3], 20.0, [-90.0, 50.0]);
    let (top, wall) = (shown.seen([4.0, 0.0, 1.6]), shown.seen([0.0, 1.6, 0.8]));
    shown.click(top);
    let state = shown.view.measure_state().unwrap();
    assert_eq!((state.picks.len(), state.radius), (1, None));
    shown.key(Key::Escape);
    shown.click(wall);
    shown.click(top);
    let state = shown.view.measure_state().unwrap();
    assert_eq!((state.picks.len(), state.radius), (0, None));
    let quantities = shown.view.annotations().iter().map(|a| a.query.quantity);
    assert_eq!(quantities.collect::<Vec<_>>(), [Quantity::Clearance]);
}

/// PV-MEAS-7.8
#[test]
fn an_edge_that_is_short_on_the_screen_can_still_be_picked_in_its_middle() {
    let mut shown = Shown::measuring(
        scene(&[(&block([20.0, 20.0, 4.0]), [0.0; 3])]),
        Quantity::Clearance,
    );
    let ends = |s: &Shown| [-10.0, 10.0].map(|x| s.seen([x, -10.0, 2.0]));
    for _ in 0..40 {
        let [a, b] = ends(&shown);
        if a.distance(b) < 22.0 {
            break;
        }
        shown.view.camera.distance *= 1.15;
        shown.frame();
    }
    let [a, b] = ends(&shown);
    assert!((15.0..22.0).contains(&a.distance(b)));
    let middle = a + (b - a) / 2.0;
    shown.hover(middle);
    let hovered = shown.view.measure_state().unwrap().hovered;
    assert!(is_edge(Ok(hovered)), "{hovered:?}");
    shown.hover(a);
    let hovered = shown.view.measure_state().unwrap().hovered;
    assert!(matches!(hovered, Some(Subject::Spot(..))), "{hovered:?}");
}

/// PV-MEAS-7.2
#[test]
fn another_quantity_finds_something_else_under_a_pointer_that_rests() {
    let mut shown = Shown::measuring(scene(&[(&plate(), [0.0; 3])]), Quantity::Clearance);
    let corner = shown.seen([15.0, -10.0, 1.6]);
    shown.hover(corner);
    let hovered = |s: &Shown| s.view.measure_state().unwrap().hovered;
    assert!(matches!(hovered(&shown), Some(Subject::Spot(..))));
    shown.view.measure.quantity = Quantity::Angle;
    shown.frame();
    assert!(is_edge(Ok(hovered(&shown))));
    shown.view.measure.filter = PickFilter::Bodies;
    shown.view.measure.quantity = Quantity::Clearance;
    shown.frame();
    assert!(matches!(hovered(&shown), Some(Subject::Body(_))));
}

/// PV-MEAS-7.11
#[test]
fn labels_make_room_for_each_other_also_at_the_lower_border() {
    let plate = plate();
    let parts: Vec<(&Scene3dData, V3)> = (0..6)
        .map(|i| (&plate, [0.0, 0.0, 3.0 * f64::from(i)]))
        .collect();
    let mut shown = Shown::new(scene(&parts));
    let walls = [1, 2, 3, 4, 5, 6]
        .map(|i| shown.feature_id(i, |f| matches!(f.shape, Shape::Cylinder { .. })))
        .map(Subject::Feature);
    for wall in &walls[1..] {
        let query = Query::new(Quantity::Clearance, [walls[0], *wall]);
        shown.view.annotate(&query).unwrap();
    }
    shown.look([0.0, 14.0, 0.0], 60.0, [-60.0, 60.0]);
    let texts = shown.texts();
    let labels: Vec<Rect> = (texts.iter().filter(|(t, _)| t.contains("mm")))
        .map(|(_, r)| *r)
        .collect();
    assert_eq!(labels.len(), 5);
    let view = shown.frame().response.unwrap().rect;
    for (i, label) in labels.iter().enumerate() {
        assert!(view.contains_rect(*label), "{label:?}");
        assert!(labels[..i].iter().all(|other| !other.intersects(*label)));
    }
}

/// PV-MEAS-7.11
#[test]
fn the_lines_of_all_dimensions_lie_below_all_their_texts() {
    let plate = plate();
    let parts = [0.0, 3.0, 6.0].map(|z| (&plate, [0.0, 0.0, z]));
    let mut shown = Shown::new(scene(&parts));
    let walls = [1, 2, 3]
        .map(|i| shown.feature_id(i, |f| matches!(f.shape, Shape::Cylinder { .. })))
        .map(Subject::Feature);
    for wall in &walls[1..] {
        let query = Query::new(Quantity::Clearance, [walls[0], *wall]);
        shown.view.annotate(&query).unwrap();
    }
    shown.look([0.0, 14.0, 0.0], 60.0, [-60.0, 60.0]);
    let view = &mut shown.view;
    let output = shown.harness.output(|ui| {
        view.show(ui, &BTreeSet::new());
    });
    let order = output.shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Text(t) => t.galley.text().contains("mm").then_some(true),
        egui::Shape::LineSegment { .. } => Some(false),
        _ => None,
    });
    let order: Vec<bool> = order.collect();
    assert_eq!(order.iter().filter(|is_text| **is_text).count(), 2);
    assert!(order.contains(&false) && order.is_sorted(), "{order:?}");
}

/// PV-MEAS-7.9, PV-ASM-7.2
#[test]
fn a_large_part_is_looked_at_beside_the_frames_and_says_so() {
    let parts = scene(&[(&large(), [0.0; 3]), (&block([10.0; 3]), [40.0, 0.0, 0.0])]);
    let mut shown = Shown::measuring(parts, Quantity::Clearance);
    let (edge, small) = (shown.seen([3.0, -10.0, 2.0]), shown.seen([40.0, 0.0, 5.0]));
    let events = shown.quick(edge).measure;
    // The part may be ready by the time of the click, and then it is picked.
    let first = shown.view.measure_state().unwrap();
    assert!(
        first.problem == Some(MeasureError::Pending) || first.hovered.is_some(),
        "{first:?}"
    );
    assert!(matches!(
        events[..],
        [MeasureEvent::Refused(MeasureError::Pending) | MeasureEvent::Picked(_)]
    ));
    // Another part is found meanwhile.
    shown.hover(small);
    assert!(shown.view.measure_state().unwrap().hovered.is_some());
    shown.hover(edge);
    shown.frames_until(|view| view.measure_state().unwrap().hovered.is_some());
    let state = shown.view.measure_state().unwrap();
    assert_eq!(state.problem, None);
    assert!(is_edge(Ok(state.hovered)), "{state:?}");
}

/// PV-ASM-7.8
#[test]
fn an_edge_of_a_large_part_is_found_by_a_pointer_that_rests_just_beside_it() {
    let parts = scene(&[(&large(), [0.0; 3])]);
    let mut shown = Shown::measuring(parts, Quantity::Clearance);
    let edge = shown.seen([3.0, -10.0, -2.0]);
    // Below it there is nothing to say that a part is still being looked at.
    let beside = edge + egui::vec2(0.0, 4.0);
    shown.hover(beside);
    shown.frames_until(|view| view.measure_state().unwrap().hovered.is_some());
    assert!(is_edge(Ok(shown.view.measure_state().unwrap().hovered)));
}

/// PV-ASM-4.6
#[test]
fn faces_and_edges_that_another_thread_found_are_there_at_once() {
    let parts = Arc::new(scene(&[(&large(), [0.0; 3])]));
    let worker = std::thread::spawn({
        let parts = Arc::clone(&parts);
        move || {
            let mut features = Features::default();
            features.all(&parts, 1).unwrap();
            features
        }
    });
    let found = worker.join().unwrap();
    let mut shown = Shown::new(Scene3dData::clone(&parts));
    let edge = shown.seen([3.0, -10.0, 2.0]);
    assert_eq!(shown.view.feature_at(edge), Err(AssemblyError::Pending));
    shown.view.adopt_features(found);
    let feature = shown.view.feature_at(edge).unwrap().unwrap();
    assert_eq!(feature.kind, FeatureKind::Edge);
}

/// PV-ASM-7.2
#[test]
fn an_edge_close_up_is_a_source_of_an_alignment() {
    let mut shown = Shown::new(scene(&[(&block([200.0, 200.0, 2.0]), [0.0; 3])]));
    shown.view.set_assembly_editing(true);
    shown.view.set_aligning(true).unwrap();
    shown.view.camera.projection = Projection::Perspective;
    let on = [80.0, -100.0, 1.0];
    shown.look(on, 20.0, [200.0, 35.0]);
    let place = shown.seen(on);
    let events = shown.click(place).assembly;
    assert!(
        events.contains(&AssemblyEvent::Selected(Some(1))),
        "{events:?}"
    );
    let source = shown.view.align_state().unwrap().moving().unwrap().source;
    assert_eq!(source.kind, FeatureKind::Edge);
}
