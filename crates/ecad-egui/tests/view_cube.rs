//! The view cube and the turns of the camera, as a user and a host meet them (PV-V3D-3).
#![allow(missing_docs, reason = "a test file has no public items to document")]

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use ecad_draw::Bounds;
use ecad_egui::assembly::{Axis, Handle};
use ecad_egui::scene3d::{Scene3dData, Scene3dEvents, Scene3dView, ViewPreset};
use ecad_egui::{
    CubeArrow, CubePlace, Overlay3d, OverlayKind, PlaneEvent, PlaneGrip, PlaneHandle, Projection,
    ViewCube,
};
use ecad_field::{Plane, Transform};
use ecad_model::Board;
use ecad_model::board::{Component, Pad};
use ecad_model::geometry::{Contour, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use egui::{
    Align2, Color32, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, Rect, Shape, Vec2,
    pos2, vec2,
};
use fixture::{Harness, p};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene};

const VIEW: Rect = Rect::from_min_max(Pos2::ZERO, pos2(800.0, 600.0));

/// A board of 30 by 20 mm with a part on the top and one on the bottom.
fn scene() -> Scene3dData {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(100.0, -40.0), p(130.0, -20.0))],
        ..Board::default()
    };
    let parts = [
        (115.0, Side::Top, Layer::TOP_COPPER),
        (105.0, Side::Bottom, Layer::BOTTOM_COPPER),
    ];
    for (i, (x, side, layer)) in parts.into_iter().enumerate() {
        let position = p(x, -30.0);
        b.components.push(Component {
            position,
            side,
            ..Component::default()
        });
        b.pads.push(Pad {
            component: Some(i),
            position,
            size: Size::new(mm(6.0), mm(6.0)),
            copper: Some(LayerSpan {
                from: layer,
                to: layer,
            }),
            ..Pad::default()
        });
    }
    let built = build_scene(&b, &SceneOptions::default());
    Scene3dData::from_scene(&built, &b, &mut NoModels)
}

/// The same as an instance that can be moved.
fn instance() -> Scene3dData {
    let mut all = Scene3dData::default();
    let here = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let here = Transform::new(here).unwrap();
    all.append(&scene(), &here, 1, 0).unwrap();
    all
}

fn with_cube(scene: Scene3dData) -> Scene3dView {
    let mut view = Scene3dView::new(Arc::new(scene));
    view.view_cube = Some(ViewCube::default());
    view
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// How soon the next frame was asked for.
fn delay(out: &FullOutput) -> Duration {
    out.viewport_output.values().next().unwrap().repaint_delay
}

fn walk(shape: &Shape, each: &mut impl FnMut(&Shape)) {
    if let Shape::Vec(all) = shape {
        for shape in all {
            walk(shape, each);
        }
    } else {
        each(shape);
    }
}

fn shapes(out: &FullOutput) -> Vec<Shape> {
    let mut all = Vec::new();
    for clipped in &out.shapes {
        walk(&clipped.shape, &mut |shape| all.push(shape.clone()));
    }
    all
}

fn level() -> Plane {
    Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap()
}

struct Shown {
    h: Harness,
    view: Scene3dView,
    markers: Vec<Overlay3d>,
}

impl Shown {
    fn with(scene: Scene3dData) -> Self {
        let mut shown = Self {
            h: Harness::new(),
            view: with_cube(scene),
            markers: Vec::new(),
        };
        shown.frame();
        shown
    }

    fn new() -> Self {
        Self::with(scene())
    }

    /// Straight at the front, with the arrows.
    fn front() -> Self {
        let mut shown = Self::new();
        shown.view.camera.look_from(CubePlace::FRONT);
        shown.frame();
        shown
    }

    fn output(&mut self) -> (Scene3dEvents, FullOutput) {
        let mut events = Scene3dEvents::default();
        let (view, markers) = (&mut self.view, &self.markers);
        let out = (self.h).output(|ui| events = view.show_with(ui, &BTreeSet::new(), markers));
        (events, out)
    }

    fn frame(&mut self) -> Scene3dEvents {
        self.output().0
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.frame();
        }
    }

    fn to(&mut self, at: Pos2) -> Scene3dEvents {
        self.h.hover(at.x, at.y);
        self.frame()
    }

    fn press(&mut self, at: Pos2) -> Scene3dEvents {
        self.to(at);
        self.h.event(button(at, true));
        self.frame()
    }

    fn release(&mut self, at: Pos2) -> Scene3dEvents {
        self.h.event(button(at, false));
        self.frame()
    }

    fn click(&mut self, at: Pos2) -> Scene3dEvents {
        self.press(at);
        self.release(at)
    }

    fn place(&self, place: CubePlace) -> Pos2 {
        self.view.view_cube_position(place).unwrap()
    }

    fn arrow(&self, arrow: CubeArrow) -> Pos2 {
        self.view.view_cube_arrow_position(arrow).unwrap()
    }

    fn angles(&self) -> [f32; 3] {
        let camera = self.view.camera;
        [camera.yaw, camera.pitch, camera.roll]
    }

    /// Moves a parallel picture so that a point of the scene is seen at a point of the screen.
    fn bring(&mut self, point: impl Fn(&Self) -> Pos2, to: Pos2) {
        self.view.camera.projection = Projection::Parallel;
        self.frame();
        for _ in 0..3 {
            let by = to - point(self);
            self.view.camera.pan(by, VIEW.height());
            self.frame();
        }
        assert!(point(self).distance(to) < 0.5);
    }

    fn cube(&self) -> Pos2 {
        self.view.view_cube_room(VIEW).unwrap().center()
    }
}

fn is_near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}

/// PV-V3D-3.13
#[test]
fn each_of_two_views_beside_each_other_has_its_own_cube_and_handles() {
    let mut h = Harness::new();
    let mut views = [0, 1].map(|_| with_cube(scene()));
    for view in &mut views {
        view.plane_handle = Some(PlaneHandle::new(level()));
    }
    let show = |h: &mut Harness, views: &mut [Scene3dView; 2]| {
        let mut dragged = [false; 2];
        let out = h.output(|ui| {
            ui.columns(2, |uis| {
                for (k, ui) in uis.iter_mut().enumerate() {
                    let events = views[k].show(ui, &BTreeSet::new());
                    dragged[k] = !events.plane.is_empty();
                }
            });
        });
        for shape in shapes(&out) {
            if let Shape::Text(text) = shape {
                // What egui writes on two widgets with one id.
                let text = text.galley.text();
                assert!(!text.to_lowercase().contains("use of"), "{text:?}");
            }
        }
        dragged
    };
    let at_rest = |h: &mut Harness, views: &mut [Scene3dView; 2], place: CubePlace| {
        for view in views.iter_mut() {
            view.camera.look_from(place);
        }
        h.hover(1.0, 1.0);
        show(h, views);
        show(h, views);
    };
    let slanted = CubePlace::new(1, -1, 1).unwrap();
    for own in 0..2 {
        let expected = [own == 0, own == 1];
        for (from, is_arrow) in [(slanted, false), (CubePlace::FRONT, true)] {
            at_rest(&mut h, &mut views, from);
            let before = [0, 1].map(|k| views[k].camera);
            let at = if is_arrow {
                views[own].view_cube_arrow_position(CubeArrow::Right)
            } else {
                views[own].view_cube_position(CubePlace::RIGHT)
            };
            let at = at.unwrap();
            h.hover(at.x, at.y);
            show(&mut h, &mut views);
            for pressed in [true, false] {
                h.event(button(at, pressed));
                show(&mut h, &mut views);
            }
            for _ in 0..40 {
                show(&mut h, &mut views);
            }
            let turned = [0, 1].map(|k| views[k].camera != before[k]);
            assert_eq!(turned, expected, "arrow: {is_arrow}");
        }
        at_rest(&mut h, &mut views, slanted);
        // A handle is where the pointer drags the plane.
        let area = Rect::from_min_size(pos2(400.0 * own as f32, 0.0), vec2(400.0, 600.0));
        let mut found = [false; 2];
        for k in 0..600u16 {
            let at = area.min + vec2(f32::from(k % 20), f32::from(k / 20)) * 20.0;
            h.hover(at.x, at.y);
            show(&mut h, &mut views);
            h.event(button(at, true));
            show(&mut h, &mut views);
            h.hover(at.x, at.y - 15.0);
            let dragged = show(&mut h, &mut views);
            h.event(button(at, false));
            show(&mut h, &mut views);
            found = [0, 1].map(|k| found[k] || dragged[k]);
        }
        assert_eq!(found, expected, "handles");
    }
}

/// PV-V3D-3.13
#[test]
fn what_lies_under_the_cube_is_not_found_by_the_pointer() {
    let mut s = Shown::new();
    let (low, high) = s.view.data().components[&0];
    let top = [0, 1, 2].map(|i| f32::midpoint(low[i], high[i]));
    let cube = s.cube();
    s.bring(|s| s.view.project(top).unwrap(), cube);
    let (point, _) = s.view.board_point_at(cube).unwrap();
    let marker = Overlay3d::new(OverlayKind::Point(point), Color32::RED);
    s.markers = vec![marker];
    s.view.view_cube = None;
    s.to(cube);
    let free = s.frame();
    let part = |e: &Scene3dEvents| e.hovered.and_then(|h| h.component);
    assert_eq!((part(&free), free.overlay), (Some(0), Some(0)));

    s.view.view_cube = Some(ViewCube::default());
    s.frame();
    let (events, out) = s.output();
    let found = (events.hovered, events.overlay, events.pointer);
    assert_eq!(found, (None, None, None));
    assert!(!events.response.unwrap().hovered());
    // The cube also lies over the marker for the eye.
    let all = shapes(&out);
    let marker = all.iter().rposition(|s| matches!(s, Shape::Circle(_)));
    let cube = all.iter().position(|s| matches!(s, Shape::Text(_)));
    assert!(marker.unwrap() < cube.unwrap());

    let at = s.place(CubePlace::TOP);
    s.press(at);
    let events = s.release(at);
    assert_eq!((events.clicked, events.overlay), (None, None));
    assert!(!events.response.unwrap().clicked());
    assert!(s.view.is_turning());
}

/// PV-V3D-3.11
#[test]
fn nothing_is_found_under_the_pointer_while_the_view_turns() {
    let mut s = Shown::new();
    s.view.camera.preset(ViewPreset::Top);
    let at = s.view.project([0.0, 0.0, 1.0]).unwrap();
    assert!(s.to(at).hovered.is_some());
    let mut goal = s.view.camera;
    goal.yaw += 40.0;
    s.view.glide_to(goal);
    loop {
        let events = s.frame();
        assert_eq!(events.hovered.is_none(), s.view.is_turning());
        if !s.view.is_turning() {
            break;
        }
    }
}

/// PV-V3D-3.13
#[test]
fn beside_a_slanted_cube_a_click_reaches_the_view() {
    let mut s = Shown::new();
    let start = s.view.camera;
    let mut counts = [0; 2];
    for k in 0..484u16 {
        let at = s.cube() + vec2(f32::from(k % 22), f32::from(k / 22)) * 4.0 - Vec2::splat(44.0);
        s.view.restore_camera(start);
        let events = s.click(at);
        let turned = s.view.settled_camera() != start;
        assert_ne!(events.clicked.is_some(), turned, "{at}");
        counts[usize::from(turned)] += 1;
        // Out of the time of a double click.
        s.view.restore_camera(start);
        s.frames(25);
    }
    assert!(counts.iter().all(|n| *n > 100), "{counts:?}");
}

/// PV-V3D-3.13
#[test]
fn a_press_on_the_cube_takes_no_handle_of_a_part_or_a_plane() {
    let mut s = Shown::with(instance());
    s.view.set_assembly_editing(true);
    s.view.select_instance(Some(1)).unwrap();
    let (cube, handle) = (s.cube(), Handle::Move(Axis::Z));
    s.bring(|s| s.view.handle_position(handle).unwrap(), cube);
    let before = s.view.settled_camera();
    let mut events = s.press(cube).assembly;
    events.extend(s.to(cube - vec2(0.0, 4.0)).assembly);
    events.extend(s.release(cube - vec2(0.0, 4.0)).assembly);
    assert_eq!(events, []);
    assert_ne!(s.view.settled_camera(), before);

    let mut s = Shown::new();
    s.view.plane_handle = Some(PlaneHandle::turning(level()));
    s.view.camera.projection = Projection::Parallel;
    s.view.camera.distance = 20.0;
    s.bring(|s| s.view.project([0.0; 3]).unwrap(), cube);
    let before = s.view.settled_camera();
    assert_eq!(s.click(cube).plane, []);
    assert_ne!(s.view.settled_camera(), before);
}

/// PV-V3D-3.13: a finger comes without a warning, and can have moved on within a frame.
#[test]
fn a_finger_on_the_cube_takes_no_handle_and_one_beside_it_does() {
    let mut s = Shown::new();
    s.view.plane_handle = Some(PlaneHandle::new(level()));
    s.frame();
    let knob = |s: &Shown| s.view.plane_handle_position(PlaneGrip::Move);
    // Beside the left corner of the cube, within the square that it turns in.
    let room = s.view.view_cube_room(VIEW).unwrap();
    let start = s.view.camera;
    let is_on_cube = |s: &mut Shown, at: Pos2| {
        s.click(at);
        let is_turning = s.view.is_turning();
        s.view.restore_camera(start);
        s.frames(25);
        is_turning
    };
    s.view.plane_handle = None;
    let row = (0..70u8).map(|x| pos2(room.left() + f32::from(x), room.center().y));
    let edge = row.into_iter().find(|at| is_on_cube(&mut s, *at)).unwrap();
    let (beside, on) = (edge - vec2(6.0, 0.0), edge + vec2(3.0, 0.0));
    assert!(room.contains(beside));
    s.view.plane_handle = Some(PlaneHandle::new(level()));
    s.bring(|s| knob(s).unwrap(), beside);
    assert!(knob(&s).unwrap().distance(on) < 12.0, "both could have it");

    s.h.event(Event::PointerGone);
    s.frame();
    // Down on the cube and away from it, and the other way round, each in one frame.
    for (from, to, is_plane) in [(on, beside, false), (beside, on, true), (on, on, false)] {
        let camera = s.view.camera;
        s.h.event(Event::PointerMoved(from));
        s.h.event(button(from, true));
        s.h.event(Event::PointerMoved(to));
        let mut events = s.frame().plane;
        assert_eq!(!events.is_empty(), is_plane, "{from} to {to}");
        events.extend(s.release(to).plane);
        let ends = events.iter().filter(|e| {
            matches!(
                e,
                PlaneEvent::Committed { .. } | PlaneEvent::Cancelled { .. }
            )
        });
        assert_eq!(ends.count(), usize::from(is_plane));
        s.h.event(Event::PointerGone);
        s.view.restore_camera(camera);
        s.frames(25);
    }
}

/// PV-V3D-3.8
#[test]
fn a_double_click_on_the_cube_goes_where_the_first_click_asked() {
    let mut seen = 0;
    // Frames of 1/60 s between the two, within the time of a double click and after it.
    for gap in [6, 12, 20] {
        for k in 0..27i8 {
            let Some(place) = CubePlace::new(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1) else {
                continue;
            };
            let mut s = Shown::new();
            let Some(at) = s.view.view_cube_position(place) else {
                continue;
            };
            seen += 1;
            let mut wanted = s.view.camera;
            wanted.look_from(place);
            s.click(at);
            s.frames(gap);
            s.click(at);
            s.frames(40);
            assert_eq!(s.view.camera, wanted, "{place:?} after {gap}");
        }
    }
    assert_eq!(seen, 57);
}

/// PV-V3D-3.17
#[test]
fn the_cube_is_in_perspective_when_the_view_is() {
    let mut s = Shown::front();
    let place = |x, y, z| CubePlace::new(x, y, z).unwrap();
    let width = |s: &Shown, y, z| s.place(place(1, y, z)).x - s.place(place(-1, y, z)).x;
    let mut straight = Vec::new();
    for projection in [Projection::Perspective, Projection::Parallel] {
        let is_perspective = projection == Projection::Perspective;
        s.view.camera.projection = projection;
        // Straight at a side it is as large in both, beside its arrows.
        (s.view.camera.pitch, s.view.camera.yaw) = (0.0, -90.0);
        s.frame();
        straight.push(width(&s, -1, 1));
        // The far edge of the top is the shorter one, as that of a board in the view is.
        s.view.camera.pitch = 45.0;
        s.frame();
        let far = width(&s, 1, 1) / width(&s, -1, 1);
        let at = |x, y| s.view.project([x, y, 0.8]).unwrap();
        let board =
            (at(15.0, 10.0).x - at(-15.0, 10.0).x) / (at(15.0, -10.0).x - at(-15.0, -10.0).x);
        assert_eq!(far < 0.9, is_perspective, "{far}");
        assert_eq!(board < 0.9, is_perspective, "{board}");
        assert!(far > 0.6 && far < 1.001, "{far}");
        // A side that turns away is hidden behind the near one for longer.
        (s.view.camera.pitch, s.view.camera.yaw) = (0.0, -85.0);
        s.frame();
        let right = s.view.view_cube_position(CubePlace::RIGHT);
        assert_eq!(right.is_none(), is_perspective);
    }
    assert!((straight[0] - straight[1]).abs() < 0.01, "{straight:?}");
}

/// PV-V3D-3.17
#[test]
fn a_click_takes_the_place_that_is_drawn_there_in_both_projections() {
    for projection in [Projection::Perspective, Projection::Parallel] {
        let mut seen = 0;
        for k in 0..27i8 {
            let Some(place) = CubePlace::new(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1) else {
                continue;
            };
            let mut s = Shown::new();
            s.view.camera.projection = projection;
            s.frame();
            let Some(at) = s.view.view_cube_position(place) else {
                continue;
            };
            seen += 1;
            let mut wanted = s.view.camera;
            wanted.look_from(place);
            s.click(at);
            assert_eq!(s.view.settled_camera(), wanted, "{place:?} {projection:?}");
        }
        assert_eq!(seen, 19, "{projection:?}");
    }
}

/// PV-V3D-3.13
#[test]
fn the_view_with_its_cube_is_one_stop_of_the_keyboard() {
    let mut s = Shown::front();
    let mut stops = BTreeSet::new();
    for _ in 0..5 {
        for pressed in [true, false] {
            s.h.event(Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
        s.frames(2);
        let focused = s.h.ctx.memory(egui::Memory::focused);
        stops.extend(focused.map(|id| format!("{id:?}")));
    }
    assert_eq!(stops.len(), 1, "{stops:?}");
}

/// PV-V3D-3.3
#[test]
fn turning_to_the_other_side_shows_it_also_from_the_edge_of_the_board() {
    let mut s = Shown::front();
    s.view.camera.roll = 90.0;
    s.view.turn_to(Side::Bottom);
    assert_eq!(s.view.viewed_side(), Side::Bottom);
    assert_eq!(s.angles(), [-90.0, -45.0, 0.0]);
    s.view.camera.pitch = -3.0;
    assert!(s.view.focus_components([0]));
    assert_eq!(s.angles(), [-90.0, 45.0, 0.0]);
    // Otherwise the angle to the board stays.
    s.view.camera.pitch = 30.0;
    s.view.turn_to(Side::Bottom);
    assert_eq!(s.angles(), [-90.0, -30.0, 0.0]);
    // A turn that leads there goes on.
    let mut goal = s.view.camera;
    goal.preset(ViewPreset::Top);
    s.view.glide_to(goal);
    s.frames(3);
    s.view.turn_to(Side::Top);
    assert!(s.view.is_turning());
    s.view.turn_to(Side::Bottom);
    assert!(!s.view.is_turning());
    assert_eq!(s.angles(), [-90.0, -89.9, 0.0]);
}

/// PV-V3D-3.11
#[test]
fn a_turn_waits_while_a_plane_is_in_the_hand() {
    let mut s = Shown::new();
    s.view.plane_handle = Some(PlaneHandle::turning(level()));
    s.frame();
    let at = s.place(CubePlace::new(1, 0, 1).unwrap());
    s.click(at);
    s.frames(3);
    // The handle that moves the plane is in the middle of the frame.
    let knob = s.view.project([0.0; 3]).unwrap();
    s.to(knob);
    s.press(knob);
    s.to(knob - vec2(0.0, 12.0));
    let camera = s.view.camera;
    for _ in 0..30 {
        assert_eq!(s.frame().plane, [], "the hand is still");
    }
    assert_eq!(s.view.camera, camera);
    s.release(knob);
    s.frames(40);
    assert!(is_near(s.angles(), [0.0, 45.0, 0.0]), "{:?}", s.angles());
}

/// PV-V3D-3.11
#[test]
fn a_state_saved_during_a_turn_has_the_camera_it_ends_with() {
    let mut s = Shown::front();
    let at = s.arrow(CubeArrow::Clockwise);
    s.click(at);
    s.frames(12);
    assert!(s.view.camera.roll > 1.0 && s.view.camera.roll < 89.0);
    let mut other = Shown::new();
    other.view.restore(s.view.state());
    other.frames(3);
    s.frames(40);
    assert_eq!(s.angles(), [-90.0, 0.0, 90.0]);
    assert_eq!(other.view.camera, s.view.camera);
}

/// PV-V3D-3.11
#[test]
fn a_drag_during_a_turn_of_the_picture_leaves_no_tilt() {
    // From the front, where only the picture turns, and from there to another side.
    for arrow in [CubeArrow::Clockwise, CubeArrow::Right] {
        let mut s = Shown::front();
        s.view.camera.roll = if arrow == CubeArrow::Right { 90.0 } else { 0.0 };
        s.frame();
        let at = s.arrow(arrow);
        s.click(at);
        s.frames(10);
        s.press(pos2(300.0, 300.0));
        for k in 0..10u8 {
            s.to(pos2(300.0 + 10.0 * f32::from(k), 300.0));
        }
        let (yaw, pitch) = (s.view.camera.yaw, s.view.camera.pitch);
        let goal = s.view.settled_camera().roll;
        assert!(goal % 90.0 == 0.0, "{goal}");
        s.release(pos2(390.0, 300.0));
        s.frames(40);
        assert_eq!(s.angles(), [yaw, pitch, goal]);
    }
}

/// PV-V3D-3.11
#[test]
fn a_drag_ends_a_turn_and_a_zoom_goes_beside_it() {
    let mut s = Shown::new();
    let start = s.view.camera;
    let at = s.place(CubePlace::FRONT);
    s.click(at);
    s.frames(2);
    s.press(pos2(300.0, 400.0));
    s.to(pos2(330.0, 400.0));
    s.to(pos2(340.0, 400.0));
    let after = s.view.camera;
    s.release(pos2(340.0, 400.0));
    s.frames(40);
    assert_eq!(s.view.camera, after);

    s.view.restore_camera(start);
    s.frame();
    s.click(at);
    s.to(pos2(300.0, 400.0));
    s.h.zoom(1.5);
    s.frames(40);
    assert_eq!(s.angles(), [-90.0, 0.0, 0.0]);
    assert!((s.view.camera.distance - start.distance / 1.5).abs() < 0.1);
}

/// PV-V3D-3.11
#[test]
fn quick_clicks_on_an_arrow_add_up() {
    let mut s = Shown::front();
    let at = s.arrow(CubeArrow::Right);
    s.click(at);
    // In the middle of the turn the arrows are still there.
    s.frames(10);
    assert!(s.angles()[0] > -80.0, "{:?}", s.angles());
    assert_eq!(s.view.view_cube_arrow_position(CubeArrow::Right), Some(at));
    s.click(at);
    s.frames(40);
    assert!(is_near(s.angles(), [90.0, 0.0, 0.0]), "{:?}", s.angles());
}

/// PV-V3D-3.11
#[test]
fn a_turn_asks_for_its_frames_and_for_none_after_it() {
    for own in [None, Some(0.2)] {
        let mut s = Shown::new();
        s.view.turn_seconds = own.unwrap_or(s.view.turn_seconds);
        let seconds = own.unwrap_or(0.45);
        s.frames(3);
        assert_eq!(delay(&s.output().1), Duration::MAX);
        let at = s.place(CubePlace::FRONT);
        s.press(at);
        s.h.event(button(at, false));
        let (_, mut out) = s.output();
        let mut count = 0_u8;
        while s.view.is_turning() {
            assert_eq!(delay(&out), Duration::ZERO, "frame {count}");
            (_, out) = s.output();
            count += 1;
        }
        assert_eq!(s.angles(), [-90.0, 0.0, 0.0]);
        let took = f32::from(count) / 60.0;
        assert!((took - seconds).abs() < 0.03, "{took} {seconds}");
        s.frames(3);
        assert_eq!(delay(&s.output().1), Duration::MAX);
    }
}

/// PV-V3D-3.11
#[test]
fn without_animations_the_camera_is_there_at_once() {
    for is_style in [true, false] {
        let mut s = Shown::new();
        if is_style {
            s.h.ctx.all_styles_mut(|style| style.animation_time = 0.0);
        } else {
            s.view.turn_seconds = 0.0;
        }
        let at = s.place(CubePlace::FRONT);
        s.click(at);
        assert_eq!(s.angles(), [-90.0, 0.0, 0.0]);
        assert!(!s.view.is_turning());
    }
}

/// PV-V3D-3.14
#[test]
fn a_host_turns_and_moves_the_camera_gently() {
    let mut s = Shown::new();
    let start = s.view.camera;
    let mut goal = start;
    goal.target = [10.0, -4.0, 1.0];
    goal.distance = start.distance / 4.0;
    goal.projection = Projection::Parallel;
    goal.preset(ViewPreset::Top);
    s.view.glide_to(goal);
    assert_eq!(s.view.settled_camera(), goal);
    s.frames(14);
    let half_way = s.view.camera;
    assert!(half_way.target[0] > 1.0 && half_way.target[0] < 9.0);
    assert!(half_way.distance < start.distance * 0.9 && half_way.distance > goal.distance * 1.1);
    assert_eq!(s.view.settled_camera(), goal);
    s.frames(40);
    assert_eq!(s.view.camera, goal);

    // Who moves the camera meanwhile keeps that, and the direction goes on.
    s.view.glide_to(start);
    s.frames(5);
    s.view.camera.target = [0.0, 0.0, 5.0];
    s.frames(40);
    assert_eq!(s.view.camera.target, [0.0, 0.0, 5.0]);
    assert!(is_near(s.angles(), [start.yaw, start.pitch, 0.0]));

    // A camera that is set ends it, also where the camera just is.
    s.view.glide_to(goal);
    s.frames(5);
    let here = s.view.camera;
    s.view.restore_camera(here);
    s.frames(40);
    assert_eq!(s.view.camera, here);

    // Before the first frame there is nothing to come from.
    let mut view = Scene3dView::new(Arc::new(scene()));
    view.glide_to(goal);
    assert_eq!((view.camera, view.is_turning()), (goal, false));
}

/// PV-V3D-3.8
#[test]
fn without_the_cube_its_place_belongs_to_the_view() {
    let mut s = Shown::new();
    let (at, before) = (s.place(CubePlace::TOP), s.view.camera);
    s.view.view_cube = Scene3dView::new(Arc::default()).view_cube;
    s.frame();
    assert!(s.click(at).clicked.is_some());
    s.frames(40);
    assert_eq!(s.view.camera, before);
    assert_eq!(s.view.view_cube_position(CubePlace::TOP), None);
}

/// PV-V3D-3.8, PV-V3D-3.9
#[test]
fn a_drag_from_the_cube_turns_the_view_and_arrows_are_there_only_straight_at_a_side() {
    let mut s = Shown::front();
    s.view.camera.yaw += 2.0;
    s.frame();
    assert_eq!(s.view.view_cube_arrow_position(CubeArrow::Up), None);
    let (at, before) = (s.cube(), s.view.camera);
    s.press(at);
    s.to(at + vec2(30.0, 0.0));
    s.to(at + vec2(60.0, 0.0));
    let events = s.release(at + vec2(60.0, 0.0));
    assert_eq!(events.clicked, None);
    assert!((before.yaw - s.view.camera.yaw - 24.0).abs() < 0.5);
}

/// The names of the axes on the screen: where they are and their colours.
fn axis_names(all: &[Shape]) -> Vec<(String, Pos2, Color32)> {
    let texts = all.iter().filter_map(|shape| match shape {
        Shape::Text(text) => {
            let color = text.galley.job.sections[0].format.color;
            let name = text.galley.text().to_owned();
            Some((name, text.visual_bounding_rect().center(), color))
        }
        _ => None,
    });
    texts.collect()
}

/// The shapes that the cube adds to the picture.
fn cube_shapes(s: &mut Shown) -> Vec<Shape> {
    let (_, out) = s.output();
    let cube = s.view.view_cube.take();
    let (_, without) = s.output();
    s.view.view_cube = cube;
    let (all, rest) = (shapes(&out), shapes(&without));
    let is_new = |shape: &Shape| !matches!(shape, Shape::Callback(_)) && !rest.contains(shape);
    all.into_iter().filter(is_new).collect()
}

/// PV-V3D-3.8, PV-V3D-3.9
#[test]
fn the_cube_is_in_its_corner_and_its_axes_point_as_those_of_the_scene() {
    let mut s = Shown::new();
    let all = cube_shapes(&mut s);
    let corner = Rect::from_min_max(pos2(654.0, 6.0), pos2(794.0, 146.0));
    assert_eq!(s.view.view_cube_room(VIEW), Some(corner));
    let bounds = (all.iter()).fold(Rect::NOTHING, |b, shape| {
        b.union(shape.visual_bounding_rect())
    });
    assert!(
        corner.contains_rect(bounds) && bounds.width() > 70.0,
        "{bounds}"
    );

    let names = axis_names(&all);
    let found: Vec<_> = names.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(found.iter().collect::<BTreeSet<_>>().len(), 3, "{found:?}");
    assert_eq!(found.len(), 3, "each once: {found:?}");
    // A cube of 2 mm that the camera frames looks as the view cube does.
    let mut near = Shown::new();
    near.view.camera.target = [0.0; 3];
    near.view.camera.distance = 3.0_f32.sqrt() / 17.5_f32.to_radians().sin();
    near.frame();
    for (name, at, color) in names {
        let axis = ["X", "Y", "Z"].iter().position(|n| *n == name).unwrap();
        let rgb = [color.r(), color.g(), color.b()];
        assert_eq!(rgb.iter().max(), Some(&rgb[axis]), "{name} {rgb:?}");
        // The line of its colour goes the way of the axis in the scene, and its name is at the far end.
        let line = all.iter().find_map(|shape| match shape {
            Shape::LineSegment { points, stroke } if stroke.color == color => Some(*points),
            _ => None,
        });
        let [from, to] = line.unwrap();
        // All leave from the corner in front on the left, below.
        let middle = near.view.project([0.0; 3]).unwrap();
        let mut ahead = [-1.12; 3];
        let from_corner = near.view.project(ahead).unwrap();
        let corner = from_corner - middle;
        let start = (from - s.cube()).normalized();
        assert!(start.dot(corner.normalized()) > 0.999, "{name}");
        ahead[axis] = 1.0;
        let way = near.view.project(ahead).unwrap() - from_corner;
        assert!(
            (to - from).normalized().dot(way.normalized()) > 0.99,
            "{name}"
        );
        assert!((at - from).length() > (to - from).length(), "{name}");
    }

    // The three sides, and one more shape for what is under the pointer.
    let filled = |all: &[Shape]| {
        let fills = all
            .iter()
            // One that is seen nearly from its edge is a mesh.
            .filter(|s| matches!(s, Shape::Path(p) if p.closed) || matches!(s, Shape::Mesh(_)));
        fills.count()
    };
    assert_eq!(filled(&all), 3);
    let at = s.place(CubePlace::FRONT);
    s.to(at);
    let hot = cube_shapes(&mut s);
    assert_eq!(filled(&hot), 4);
    let lit = |shape: &&Shape| matches!(shape, Shape::Path(p) if p.closed) && !all.contains(shape);
    let lit = hot.iter().find(lit).unwrap().visual_bounding_rect();
    assert!(lit.contains(at) && lit.width() < 30.0, "{lit}");
}

/// PV-V3D-3.9
#[test]
fn the_arrow_on_the_left_brings_the_left_side() {
    for (is_there, yaw) in [
        ((|way: Vec2| way.x < -30.0) as fn(Vec2) -> bool, 180.0),
        (|way| way.x > 30.0 && way.y.abs() < 5.0, 0.0),
    ] {
        let mut s = Shown::front();
        let cube = s.cube();
        // The head of an arrow is the only filled shape with three corners.
        let all = cube_shapes(&mut s);
        let heads = all.iter().filter_map(|shape| match shape {
            Shape::Path(path) if path.closed && path.points.len() == 3 => {
                Some(path.visual_bounding_rect().center())
            }
            _ => None,
        });
        let head = heads.into_iter().find(|at| is_there(*at - cube)).unwrap();
        s.click(head);
        s.frames(40);
        assert!(is_near(s.angles(), [yaw, 0.0, 0.0]), "{:?}", s.angles());
        assert_eq!(axis_names(&all).len(), 0);
    }
}

/// PV-V3D-3.9
#[test]
fn the_arrows_are_read_on_every_background_with_every_style() {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        for background in [Color32::from_rgb(0x1b, 0x1e, 0x24), Color32::WHITE] {
            let mut s = Shown::front();
            s.h.ctx.set_theme(theme);
            s.view.background = background;
            let mut heads = 0;
            for shape in cube_shapes(&mut s) {
                if let Shape::Path(path) = shape
                    && path.closed
                    && path.points.len() == 3
                {
                    heads += 1;
                    let apart = (path.fill.intensity() - background.intensity()).abs();
                    assert!(apart > 0.6 && path.fill.is_opaque(), "{theme:?} {apart}");
                }
            }
            assert_eq!(heads, 6);
        }
    }
}

/// PV-V3D-3.12
#[test]
fn a_host_puts_the_cube_elsewhere_in_another_size_and_without_some_parts() {
    let mut s = Shown::new();
    let mut cube = ViewCube::default();
    cube.corner = Align2::LEFT_BOTTOM;
    cube.margin = vec2(20.0, 10.0);
    cube.size = 280.0;
    cube.axes = false;
    cube.arrows = false;
    s.view.view_cube = Some(cube.clone());
    s.frame();
    let room = Rect::from_min_max(pos2(20.0, 310.0), pos2(300.0, 590.0));
    assert_eq!(s.view.view_cube_room(VIEW), Some(room));
    let all = cube_shapes(&mut s);
    assert_eq!(axis_names(&all).len(), 0);
    let bounds = (all.iter()).fold(Rect::NOTHING, |b, shape| {
        b.union(shape.visual_bounding_rect())
    });
    assert!(
        room.contains_rect(bounds) && bounds.width() > 140.0,
        "{bounds}"
    );
    let at = s.place(CubePlace::FRONT);
    s.click(at);
    s.frames(40);
    assert_eq!(s.angles(), [-90.0, 0.0, 0.0]);
    assert_eq!(s.view.view_cube_arrow_position(CubeArrow::Up), None);
    // The axes stay when there are no arrows to take their place.
    cube.axes = true;
    s.view.view_cube = Some(cube.clone());
    assert_ne!(axis_names(&cube_shapes(&mut s)).len(), 0);

    cube.least_view = 601.0;
    s.view.view_cube = Some(cube);
    s.frame();
    assert_eq!(s.view.view_cube_room(VIEW), None);
    assert_eq!(cube_shapes(&mut s).len(), 0);
    assert!(s.click(at).clicked.is_some());
}

/// PV-V3D-3.10
#[test]
fn a_zone_seen_from_its_edge_stays_in_its_place() {
    let mut s = Shown::new();
    s.view.view_cube = None;
    s.view.camera.look_from(CubePlace::FRONT);
    s.view.camera.pitch = 0.05;
    s.view.camera.yaw = -70.0;
    let zone = Bounds {
        min: [105.0, -35.0],
        max: [125.0, -25.0],
    };
    let frame = |s: &mut Shown| {
        let (_, out) = s.output();
        s.h.ctx.tessellate(out.shapes, 1.0)
    };
    let meshes = |all: Vec<egui::ClippedPrimitive>| {
        let areas = all.into_iter().filter_map(|drawn| match drawn.primitive {
            egui::epaint::Primitive::Mesh(mesh) => Some(mesh),
            _ => None,
        });
        areas.collect::<Vec<_>>()
    };
    let red = Color32::from_rgb(250, 3, 7);
    s.markers = vec![Overlay3d::new(OverlayKind::Zone(zone), red)];
    let drawn = meshes(frame(&mut s));
    let half = s.view.data().thickness / 2.0;
    let corners = [zone.min, zone.max, [105.0, -25.0], [125.0, -35.0]];
    let corners = corners.map(|[x, y]| {
        let p = s.view.data().from_board([x, y, half]);
        s.view.project(p).unwrap()
    });
    let place = Rect::from_points(&corners).expand(6.0);
    // What has the ink of the outline, beside the round head in the middle.
    let ink = drawn.iter().flat_map(|m| &m.vertices);
    let ink: Vec<_> = ink.filter(|v| v.color == red).map(|v| v.pos).collect();
    let is_there = |p: &Pos2| place.contains(*p) || p.distance(place.center()) < 16.0;
    assert!(ink.len() > 8);
    assert!(ink.iter().all(is_there), "{place}");
}

/// PV-V3D-3.10
#[test]
fn a_side_of_the_cube_seen_from_its_edge_stays_in_its_place() {
    let mut s = Shown::new();
    if let Some(cube) = &mut s.view.view_cube {
        cube.axes = false;
    }
    s.view.camera.look_from(CubePlace::FRONT);
    s.view.camera.yaw -= 32.0;
    let corner = |k: i8| CubePlace::new(k / 4 * 2 - 1, k / 2 % 2 * 2 - 1, k % 2 * 2 - 1);
    for pitch in [0.05, 1.2, 1.5, 2.5] {
        s.view.camera.pitch = pitch;
        s.frame();
        let corners = (0..8).filter_map(|k| s.view.view_cube_position(corner(k)?));
        let corners: Vec<_> = corners.collect();
        // What takes a click is the middle of a corner's field, and the nearest field is the largest.
        let place = Rect::from_points(&corners).expand(9.0);
        let (_, mut out) = s.output();
        let is_here = |shape: &Shape| place.contains(shape.visual_bounding_rect().center());
        out.shapes.retain(|drawn| is_here(&drawn.shape));
        assert!(out.shapes.len() >= 2, "{pitch}");
        for drawn in s.h.ctx.tessellate(out.shapes, 1.0) {
            let egui::epaint::Primitive::Mesh(mesh) = drawn.primitive else {
                continue;
            };
            let area = mesh.calc_bounds();
            assert!(place.contains_rect(area), "{pitch}: {area} {place}");
        }
    }
}

/// PV-V3D-3.2
#[test]
fn a_pan_takes_a_turned_picture_along() {
    let mut s = Shown::front();
    s.view.camera.preset(ViewPreset::Top);
    s.view.camera.roll = 90.0;
    s.view.camera.projection = Projection::Parallel;
    s.frame();
    let point = [2.0, 3.0, 0.8];
    let (from, by) = (s.view.project(point).unwrap(), vec2(60.0, -35.0));
    s.to(from);
    s.h.event(Event::PointerButton {
        pos: from,
        button: PointerButton::Middle,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    s.frame();
    s.to(from + by * 0.5);
    s.to(from + by);
    let now = s.view.project(point).unwrap();
    assert!(now.distance(from + by) < 1.0, "{from} {now}");
}

/// PV-V3D-3.15: a host finds what is under a point of the screen with the ray of the view.
#[test]
fn the_ray_of_a_point_goes_through_what_is_drawn_there() {
    for projection in [Projection::Perspective, Projection::Parallel] {
        let mut view = Scene3dView::new(Arc::new(instance()));
        view.camera.projection = projection;
        assert_eq!(view.ray(VIEW.center()), None, "the view was not shown yet");
        let mut h = Harness::new();
        h.frame_only(|ui| {
            view.show(ui, &BTreeSet::new());
        });
        let bounds = view.data().instance_bounds(1).unwrap();
        let place = [9.0, 6.0, 0.8];
        let at = view.project(place).unwrap();
        let (from, way) = view.ray(at).unwrap();
        let along: f32 = (0..3).map(|i| (place[i] - from[i]) * way[i]).sum();
        for i in 0..3 {
            assert!((from[i] + along * way[i] - place[i]).abs() < 0.01);
        }
        let (near, far) = ecad_scene::ray_box(from, way, &bounds).unwrap();
        assert!((near - 0.1..far + 0.1).contains(&along));
        assert_eq!(view.ray(pos2(-5.0, 10.0)), None);
    }
}
