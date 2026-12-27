//! Places on the board in the 3D view: points, markers and framing (PV-V3D-6).
#![allow(missing_docs, reason = "a test file has no public items to document")]

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::Bounds;
use ecad_egui::{
    OrbitCamera, Overlay3d, OverlayKind, Projection, Scene3dData, Scene3dEvents, Scene3dView,
    ViewPreset,
};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat, ModelSource, Track};
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::layer::{Layer, Side};
use egui::{Color32, Pos2};
use fixture::Harness;
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::NoModels;

/// A 40 by 40 mm board away from the origin with part 0 on the top, 1 and 2 on the bottom, and
/// part 3 without a model.
fn view() -> Scene3dView {
    let data = Scene3dData::build(&board(), &SceneOptions::default(), &mut NoModels);
    Scene3dView::new(Arc::new(data))
}

fn board() -> Board {
    let mut board = Board {
        thickness: mm(1.6),
        outlines: vec![Contour::rect(
            Point::from_mm(100.0, 0.0),
            Point::from_mm(140.0, 40.0),
        )],
        ..Board::default()
    };
    for (x, side) in [
        (110.0, Side::Top),
        (120.0, Side::Bottom),
        (130.0, Side::Bottom),
    ] {
        let at = |d: f64| Point::from_mm(x + d, 20.0 + d);
        board.components.push(Component {
            position: at(0.0),
            side,
            models: vec![Model3d {
                source: ModelSource::Extruded {
                    outline: Contour::rect(at(-1.0), at(1.0)),
                    standoff: 0,
                    height: mm(6.0),
                    color: None,
                },
                format: ModelFormat::Extruded,
                ..Model3d::from_path("")
            }],
            ..Component::default()
        });
    }
    board.components.push(Component::default());
    board
}

fn frame(h: &mut Harness, v: &mut Scene3dView, overlays: &[Overlay3d]) -> Scene3dEvents {
    let mut events = Scene3dEvents::default();
    h.frame_only(|ui| events = v.show_with(ui, &BTreeSet::new(), overlays));
    events
}

/// Where a point of the viewed face is on the screen.
fn seen(v: &Scene3dView, [x, y]: [f32; 2]) -> Pos2 {
    let half = v.data().thickness / 2.0;
    let z = if v.viewed_side() == Side::Top {
        half
    } else {
        -half
    };
    v.project(v.data().from_board([x, y, z])).unwrap()
}

/// PV-V3D-6.1
#[test]
fn a_point_of_the_view_is_the_board_point_drawn_there() {
    let mut h = Harness::new();
    let mut v = view();
    frame(&mut h, &mut v, &[]);
    for projection in [Projection::Perspective, Projection::Parallel] {
        for (pitch, side) in [(50.0, Side::Top), (-35.0, Side::Bottom), (89.9, Side::Top)] {
            v.camera.projection = projection;
            v.camera.pitch = pitch;
            frame(&mut h, &mut v, &[]);
            assert_eq!(v.viewed_side(), side);
            // The first one lies under a tall part.
            for point in [[110.0, 20.0], [103.0, 38.5], [135.0, 2.0]] {
                let ([x, y], on) = v.board_point_at(seen(&v, point)).unwrap();
                assert_eq!(on, side);
                assert!(
                    (x - point[0]).abs() < 1e-3 && (y - point[1]).abs() < 1e-3,
                    "{projection:?} {pitch}: {point:?} came back as {x}, {y}"
                );
            }
        }
    }
    assert_eq!(v.board_point_at(egui::pos2(-5.0, 10.0)), None, "outside");
    v.camera.projection = Projection::Perspective;
    v.camera.pitch = 3.0;
    frame(&mut h, &mut v, &[]);
    assert_eq!(v.board_point_at(egui::pos2(400.0, 2.0)), None, "the sky");
    assert_eq!(view().board_point_at(Pos2::ZERO), None, "never shown");
}

/// PV-V3D-6.2
#[test]
fn a_marker_is_found_under_the_pointer_and_only_from_its_side() {
    let mut h = Harness::new();
    let mut v = view();
    let zone = OverlayKind::Zone(Bounds {
        min: [102.0, 2.0],
        max: [118.0, 12.0],
    });
    let marks = [
        Overlay3d::new(zone, Color32::RED),
        Overlay3d {
            side: Some(Side::Top),
            label: Some("12".into()),
            active: true,
            ..Overlay3d::new(OverlayKind::Point([115.0, 8.0]), Color32::GREEN)
        },
        Overlay3d {
            side: Some(Side::Bottom),
            ..Overlay3d::new(OverlayKind::Point([130.0, 20.0]), Color32::BLUE)
        },
        Overlay3d::new(OverlayKind::Point([f32::NAN, 0.0]), Color32::BLUE),
        Overlay3d::new(OverlayKind::Zone(Bounds::EMPTY), Color32::BLUE),
    ];
    let mut at = |v: &mut Scene3dView, point: [f32; 2]| {
        frame(&mut h, v, &marks);
        let pos = seen(v, point);
        h.hover(pos.x, pos.y);
        frame(&mut h, v, &marks)
    };
    v.camera.yaw = -45.0;
    let events = at(&mut v, [103.0, 3.0]);
    assert_eq!(events.overlay, Some(0));
    let ([x, y], side) = events.pointer.unwrap();
    assert!((x - 103.0).abs() < 0.1 && (y - 3.0).abs() < 0.1 && side == Side::Top);
    assert_eq!(at(&mut v, [115.0, 8.0]).overlay, Some(1), "the upper one");
    assert_eq!(at(&mut v, [130.0, 20.0]).overlay, None, "on the other side");
    // In the box around the slanted zone, but not in it.
    assert_eq!(at(&mut v, [103.0, 16.0]).overlay, None);
    v.camera.pitch = -45.0;
    assert_eq!(at(&mut v, [130.0, 20.0]).overlay, Some(2));
    assert_eq!(at(&mut v, [103.0, 3.0]).overlay, Some(0), "of both sides");
    assert_eq!(at(&mut v, [115.0, 8.0]).overlay, Some(0));
}

/// PV-V3D-6.2
#[test]
fn a_tap_with_a_finger_finds_the_marker() {
    let mut h = Harness::new();
    let mut v = view();
    let mark = [Overlay3d::new(
        OverlayKind::Point([103.0, 38.0]),
        Color32::RED,
    )];
    frame(&mut h, &mut v, &mark);
    let at = seen(&v, [103.0, 38.0]);
    h.hover(at.x, at.y);
    h.primary(at.x, at.y, true);
    frame(&mut h, &mut v, &mark);
    h.primary(at.x, at.y, false);
    h.event(egui::Event::PointerGone);
    let events = frame(&mut h, &mut v, &mark);
    let clicked = events.clicked.expect("a click").expect("the board");
    assert_eq!(clicked.component, None);
    assert_eq!(events.overlay, Some(0));
    let ([x, y], _) = events.pointer.expect("the board point under the finger");
    assert!((x - 103.0).abs() < 1e-3 && (y - 38.0).abs() < 1e-3);
    assert_eq!(frame(&mut h, &mut v, &mark).overlay, None, "it is gone");
}

/// PV-V3D-6.3
#[test]
fn a_secondary_click_tells_what_a_menu_is_for() {
    let mut h = Harness::new();
    let mut v = view();
    v.camera.preset(ViewPreset::Top);
    let mark = [Overlay3d::new(
        OverlayKind::Point([110.0, 20.0]),
        Color32::RED,
    )];
    frame(&mut h, &mut v, &mark);
    let pos = v.project(v.data().from_board([110.2, 20.3, 6.8])).unwrap();
    h.hover(pos.x, pos.y);
    frame(&mut h, &mut v, &mark);
    let ctx = h.ctx.clone();
    let mut events = Scene3dEvents::default();
    let press = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let input = egui::RawInput {
        screen_rect: Some(ctx.content_rect()),
        events: vec![press(true), press(false)],
        ..Default::default()
    };
    let mut out = ctx.run_ui(input, |ui| {
        events = v.show_with(ui, &BTreeSet::new(), &mark);
    });
    out.textures_delta.clear();
    let context = events.context.expect("a menu");
    assert_eq!(context.hit.unwrap().component, Some(0));
    assert_eq!(context.overlay, Some(0));
    assert_eq!(context.point.unwrap().1, Side::Top);
    assert_eq!(events.clicked, None);
}

/// PV-V3D-3.3
#[test]
fn a_focused_part_is_looked_at_from_its_side() {
    let mut h = Harness::new();
    let mut v = view();
    frame(&mut h, &mut v, &[]);
    v.camera.pitch = 45.0;
    v.focus_component(1);
    assert!((v.camera.pitch + 45.0).abs() < 1e-4, "{}", v.camera.pitch);
    frame(&mut h, &mut v, &[]);
    let pos = v.project(v.camera.target).unwrap();
    h.hover(pos.x, pos.y);
    let hovered = frame(&mut h, &mut v, &[]).hovered;
    assert_eq!(hovered.unwrap().component, Some(1), "it is seen");
    v.focus_component(2);
    assert!(v.camera.pitch < 0.0, "already there");
    v.focus_component(0);
    assert!((v.camera.pitch - 45.0).abs() < 1e-4);
    // Parts of both sides: neither view shows all, so the camera stays.
    v.camera.pitch = -20.0;
    assert!(v.focus_components([0, 1]));
    assert!((v.camera.pitch + 20.0).abs() < 1e-4);
    let x = v.data().to_board(v.camera.target)[0];
    assert!((x - 115.0).abs() < 1e-3, "between them: {x}");
    let before = v.camera;
    assert!(!v.focus_components([3, 99]), "no model");
    assert_eq!(v.camera, before);
}

/// PV-V3D-6.4
#[test]
fn an_area_of_the_board_is_framed_from_a_side() {
    let mut h = Harness::new();
    let mut v = view();
    frame(&mut h, &mut v, &[]);
    let area = Bounds {
        min: [104.0, 30.0],
        max: [110.0, 34.0],
    };
    for (side, face) in [(Side::Bottom, -0.8), (Side::Top, 0.8)] {
        v.focus_board(&area, Some(side));
        frame(&mut h, &mut v, &[]);
        assert_eq!(v.viewed_side(), side);
        let [x, y, z] = v.data().to_board(v.camera.target);
        assert!((x - 107.0).abs() < 1e-3 && (y - 32.0).abs() < 1e-3);
        assert!((z - face).abs() < 0.05, "{z}");
        // The area is inside the view and takes a good part of it.
        let (a, b) = (seen(&v, area.min), seen(&v, area.max));
        let across = (a.x - b.x).abs();
        assert!((150.0..800.0).contains(&across), "{across}");
    }
    let direction = |c: &OrbitCamera| (c.yaw.to_bits(), c.pitch.to_bits());
    v.camera.pitch = 33.0;
    let before = v.camera;
    v.focus_board(&area, None);
    assert_eq!(direction(&v.camera), direction(&before));
    let framed = v.camera;
    v.focus_board(&Bounds::EMPTY, Some(Side::Bottom));
    assert_eq!(v.camera, framed, "nothing to frame");
}

/// PV-V3D-6.4: a net without pads is found, and a part selected with it is in the picture too.
#[test]
fn a_part_and_a_net_are_framed_together() {
    let mut h = Harness::new();
    let mut b = board();
    let net = b.intern_net("N");
    b.tracks.push(Track {
        layer: Layer::BOTTOM_COPPER,
        width: mm(1.0),
        net: Some(net),
        component: None,
        shape: Shape::Line {
            start: Point::from_mm(104.0, 6.0),
            end: Point::from_mm(108.0, 6.0),
        },
        id: None,
    });
    let mut v = view();
    frame(&mut h, &mut v, &[]);
    let nets = BTreeSet::from([net]);
    let target = |v: &Scene3dView| v.data().to_board(v.camera.target);
    assert!(v.focus_items(&b, &BTreeSet::new(), &nets, Some(Side::Bottom)));
    let [x, y, _] = target(&v);
    assert!((x - 106.0).abs() < 1e-3 && (y - 6.0).abs() < 1e-3);
    assert_eq!(v.viewed_side(), Side::Bottom);
    assert!(v.focus_items(&b, &BTreeSet::from([0]), &nets, Some(Side::Top)));
    frame(&mut h, &mut v, &[]);
    let window = h.ctx.content_rect();
    for point in [[103.5, 6.0], [110.0, 20.0]] {
        assert!(window.contains(seen(&v, point)), "{point:?}");
    }
    let before = v.camera;
    assert!(!v.focus_items(&b, &BTreeSet::from([99]), &BTreeSet::from([99]), None));
    assert_eq!(v.camera, before);
}

/// PV-V3D-6.4: a pane beside other content shows all of an area and of a part, too.
#[test]
fn an_area_and_a_part_are_framed_in_a_narrow_view() {
    let long = Board {
        thickness: mm(1.6),
        outlines: vec![Contour::rect(
            Point::from_mm(0.0, 0.0),
            Point::from_mm(120.0, 120.0),
        )],
        ..board()
    };
    let data = Scene3dData::build(&long, &SceneOptions::default(), &mut NoModels);
    let mut v = Scene3dView::new(Arc::new(data));
    let mut h = Harness::new();
    let pane = egui::Rect::from_min_size(egui::pos2(40.0, 0.0), egui::vec2(255.0, 595.0));
    let mut show = |v: &mut Scene3dView| {
        h.frame_only(|ui| {
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(pane));
            v.show(&mut ui, &BTreeSet::new());
        });
    };
    show(&mut v);
    let area = Bounds {
        min: [30.0, 50.0],
        max: [90.0, 60.0],
    };
    for projection in [Projection::Perspective, Projection::Parallel] {
        v.camera.projection = projection;
        v.focus_board(&area, Some(Side::Top));
        show(&mut v);
        for corner in [area.min, area.max] {
            assert!(pane.contains(seen(&v, corner)), "{projection:?} {corner:?}");
        }
        // From near, the camera goes back as far as the part needs.
        v.camera.distance = 1.0;
        assert!(v.focus_components([1]));
        show(&mut v);
        let (low, high) = v.data().components[&1];
        for corner in 0..8 {
            let at = [0, 1, 2].map(|k| {
                if corner >> k & 1 == 0 {
                    low[k]
                } else {
                    high[k]
                }
            });
            assert!(
                pane.contains(v.project(at).unwrap()),
                "{projection:?} {at:?}"
            );
        }
    }
}

/// PV-V3D-6.2
#[test]
fn the_label_of_a_marker_is_read_on_its_colour() {
    let mut h = Harness::new();
    let mut v = view();
    frame(&mut h, &mut v, &[]);
    let mut ink = |fill, given| {
        let marker = Overlay3d {
            fill: Some(fill),
            label: Some("7".into()),
            ink: given,
            ..Overlay3d::new(OverlayKind::Point([120.0, 20.0]), Color32::GRAY)
        };
        let shapes = h.shapes(|ui| {
            v.show_with(ui, &BTreeSet::new(), std::slice::from_ref(&marker));
        });
        let color = shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(text) if text.galley.text() == "7" => {
                Some(text.galley.job.sections[0].format.color)
            }
            _ => None,
        });
        color.unwrap()
    };
    assert_eq!(
        ink(Color32::from_rgb(0xff, 0xd6, 0x0a), None),
        Color32::BLACK
    );
    assert_eq!(
        ink(Color32::from_rgb(0xd1, 0x34, 0x38), None),
        Color32::WHITE
    );
    let own = Color32::from_rgb(1, 2, 3);
    assert_eq!(ink(Color32::WHITE, Some(own)), own);
}

/// PV-V3D-6.5
#[test]
fn markers_and_points_belong_to_the_board_of_their_instance() {
    use ecad_egui::assembly::Pose;

    let track = |x| Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.5),
        shape: Shape::Line {
            start: Point::from_mm(x, 35.0),
            end: Point::from_mm(x + 0.1, 35.0),
        },
        net: None,
        component: None,
        id: None,
    };
    let mut b = board();
    b.tracks.push(track(104.0));
    let board = Scene3dData::build(&b, &SceneOptions::default(), &mut NoModels);
    let mut data = Scene3dData::default();
    let place = |position, rotation| Pose { position, rotation }.transform().unwrap();
    let flat = place([0.0; 3], [0.0; 3]);
    let turned = place([50.0, 5.0, 8.0], [0.0, 0.0, 90.0]);
    let over = place([-50.0, 0.0, 0.0], [180.0, 0.0, 0.0]);
    for (instance, place) in [(1, flat), (2, turned), (3, over)] {
        data.append(&board, &place, instance, instance as usize * 10)
            .unwrap();
    }
    let mut v = Scene3dView::new(Arc::new(data));
    let mut h = Harness::new();
    let spot = [104.05, 35.0];
    let marks: Vec<_> = [1, 2, 3, 0, 7]
        .map(|instance| Overlay3d {
            instance,
            ..Overlay3d::new(OverlayKind::Point(spot), Color32::RED)
        })
        .into();
    frame(&mut h, &mut v, &marks);
    for (i, instance) in [(0, 1), (1, 2)] {
        // The marker is over the copper, and that place is the one of the board.
        let copper = v.data().meshes.iter().find(|m| {
            m.id.instance == instance && m.layer_id() == Some("top_copper") && m.vertices[5] > 0.5
        });
        let (low, high) = copper.unwrap().bounds;
        let middle = [0, 1, 2].map(|k| f32::midpoint(low[k], high[k]));
        let at = v.project(middle).unwrap();
        let ([x, y], side) = v.board_point_of(instance, at).unwrap();
        assert!((x - spot[0]).abs() + (y - spot[1]).abs() < 0.06, "{x} {y}");
        assert_eq!(side, Side::Top);
        h.hover(at.x + 2.0, at.y);
        assert_eq!(frame(&mut h, &mut v, &marks).overlay, Some(i));
    }
    // The bottom of the third board is seen.
    let side = |v: &Scene3dView| v.board_point_of(3, Pos2::new(150.0, 300.0)).unwrap().1;
    assert_eq!(side(&v), Side::Bottom);
    let below = v.project([-50.0 - 15.95, -15.0, 0.8]).unwrap();
    h.hover(below.x, below.y);
    assert_eq!(frame(&mut h, &mut v, &marks).overlay, Some(2));
    // No board is the scene's own, so no point is one of it.
    let events = frame(&mut h, &mut v, &marks);
    assert_eq!(events.pointer, None);
    assert_eq!(v.board_point_at(below), None);
}
