//! Ways between two nets on the picture of both views (PV-SPACE-4).

mod fixture;

use std::collections::BTreeSet;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::spacing::{SceneOn, ScenePath};
use ecad_egui::{DrawingView, Highlight, Route, Scene3dData, Scene3dView, ViewPreset};
use ecad_model::Board;
use ecad_model::layer::Side;
use egui::epaint::ClippedShape;
use egui::{Color32, Pos2, Shape};
use fixture::{Harness, arc, board, written};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::NoModels;

const COLOR: Color32 = Color32::from_rgb(1, 200, 3);
const HALF: f64 = 0.8;

/// Along the top, down at x = 6 mm and back along the bottom.
fn route() -> Route {
    Route {
        instance: 0,
        points: vec![
            [2.0, 2.0, HALF],
            [6.0, 2.0, HALF],
            [6.0, 2.0, 0.2],
            [6.0, 2.0, -0.3],
            [6.0, 2.0, -HALF],
            [6.0, 5.0, -HALF],
        ],
        color: COLOR,
        label: None,
    }
}

/// The lines in the colour of the way, and how many rings and dots.
fn drawn(shapes: &[ClippedShape]) -> (Vec<[Pos2; 2]>, usize, usize) {
    let (mut lines, mut rings, mut dots) = (Vec::new(), 0, 0);
    for shape in shapes {
        match &shape.shape {
            Shape::LineSegment { points, stroke } if stroke.color == COLOR => lines.push(*points),
            Shape::Circle(c) if c.stroke.color == COLOR && c.stroke.width > 0.0 => rings += 1,
            Shape::Circle(c) if c.fill == COLOR => dots += 1,
            _ => {}
        }
    }
    (lines, rings, dots)
}

fn long(lines: &[[Pos2; 2]], is_level: bool) -> Vec<f32> {
    let level = |[a, b]: &&[Pos2; 2]| ((a.y - b.y).abs() < 0.01) == is_level;
    lines
        .iter()
        .filter(level)
        .map(|[a, b]| a.distance(*b))
        .collect()
}

fn flat(board: &Board, side: Side, route: Route) -> Vec<ClippedShape> {
    let options = BoardOptions {
        side,
        ..BoardOptions::default()
    };
    let mut view = DrawingView::new(arc(board_drawing(board, &options)));
    view.routes = vec![route];
    let mut harness = Harness::new();
    let mut shapes = Vec::new();
    for _ in 0..2 {
        shapes = harness.shapes(|ui| {
            view.show(ui, &Highlight::default(), &[]);
        });
    }
    shapes
}

#[test]
fn the_2d_view_dashes_what_runs_on_the_other_side_of_the_board() {
    let board = board(2, 1);
    for side in [Side::Top, Side::Bottom] {
        let (lines, rings, dots) = drawn(&flat(&board, side, route()));
        // The leg on the top is level and the one on the bottom upright.
        let (top, bottom) = (long(&lines, true), long(&lines, false));
        let (seen, behind) = if side == Side::Top {
            (top, bottom)
        } else {
            (bottom, top)
        };
        let solid = |lines: &[f32]| lines.iter().filter(|l| **l > 7.0).count();
        assert_eq!(solid(&seen), 1, "one line on the {side:?}: {seen:?}");
        assert!(behind.len() > 3, "dashes on the other side: {behind:?}");
        assert_eq!(solid(&behind), 0, "{behind:?}");
        assert_eq!(
            (rings, dots),
            (2, 2),
            "where it leaves a face, and at its ends"
        );
    }
}

#[test]
fn both_views_write_the_label_and_the_3d_view_projects_the_way() {
    let board = board(2, 1);
    let labelled = route().labelled("8.6 mm");
    let texts = written(&flat(&board, Side::Top, labelled.clone()));
    assert!(texts.iter().any(|t| t == "8.6 mm"), "{texts:?}");

    let data = Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels);
    let mut view = Scene3dView::new(std::sync::Arc::new(data));
    view.camera.preset(ViewPreset::Top);
    view.routes = vec![labelled];
    let mut harness = Harness::new();
    let mut frame = |view: &mut Scene3dView| {
        harness.shapes(|ui| {
            view.show(ui, &BTreeSet::new());
        })
    };
    frame(&mut view);
    let shapes = frame(&mut view);
    assert!(written(&shapes).iter().any(|t| t == "8.6 mm"));
    let (lines, ..) = drawn(&shapes);
    let at = |[x, y]: [f64; 2]| {
        let p = view.data().from_board_of(0, [x, y, HALF]).unwrap();
        view.project(p.map(|v| v as f32)).unwrap()
    };
    let expected = [at([2.0, 2.0]), at([6.0, 2.0])];
    let is_leg = |line: &&[Pos2; 2]| line.iter().zip(expected).all(|(p, q)| p.distance(q) < 0.1);
    assert!(
        lines.iter().any(|l| is_leg(&l)),
        "{expected:?} in {lines:?}"
    );

    view.routes[0].instance = 7;
    assert!(
        drawn(&frame(&mut view)).0.is_empty(),
        "there is no such board"
    );
    view.routes[0].instance = 0;
    view.routes[0].points[1][0] = f64::NAN;
    assert!(
        drawn(&frame(&mut view)).0.is_empty(),
        "a place that is not finite"
    );
}

/// PV-SPACE-4.5
#[test]
fn a_way_of_a_scene_lies_on_the_board_that_it_starts_at() {
    let board = board(2, 1);
    let data = Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels);
    let corners = [[2.0, 2.0, HALF], [6.0, 2.0, 5.0]];
    let there = corners.map(|p| data.from_board_of(0, p).unwrap());
    let path = ScenePath {
        length: 5.8,
        points: there.to_vec(),
        legs: vec![SceneOn::Air],
        ends: [SceneOn::Board { instance: 0 }, SceneOn::Air],
        layers: [None; 2],
        over: Vec::new(),
    };
    let route = Route::in_scene(&data, &path, 0, COLOR).unwrap();
    for (found, expected) in route.points.iter().zip(corners) {
        let off = found.iter().zip(expected).map(|(a, b)| (a - b).abs());
        assert!(
            off.fold(0.0, f64::max) < 1e-4,
            "{found:?} is not {expected:?}"
        );
    }
    assert!(Route::in_scene(&data, &path, 7, COLOR).is_none());
}

/// Half a circle of 1 mm around (6, 4), in legs of one length.
fn bow(legs: u32, height: f64) -> Route {
    let on = |i| {
        let (y, x) = (std::f64::consts::PI * f64::from(i) / f64::from(legs)).sin_cos();
        [6.0 + x, 4.0 + y, height]
    };
    Route {
        points: (0..=legs).map(on).collect(),
        ..route()
    }
}

/// PV-SPACE-4.2
#[test]
fn a_bend_on_the_other_side_has_gaps_however_short_its_legs_are() {
    let board = board(2, 1);
    let ink = |route| {
        let (lines, ..) = drawn(&flat(&board, Side::Top, route));
        lines.iter().map(|[a, b]| a.distance(*b)).sum::<f32>()
    };
    let whole = ink(bow(60, HALF));
    for legs in [4, 20, 60] {
        let part = ink(bow(legs, -HALF)) / whole;
        assert!((0.4..0.7).contains(&part), "{legs} legs: {part}");
    }
}

/// PV-SPACE-4.3
#[test]
fn a_way_that_is_out_of_the_picture_has_no_label() {
    let board = board(2, 1);
    let is_written = |points: Vec<[f64; 3]>| {
        let route = Route { points, ..route() }.labelled("8.6 mm");
        written(&flat(&board, Side::Top, route)).contains(&"8.6 mm".to_owned())
    };
    assert!(is_written(vec![[2.0, 2.0, HALF], [6.0, 2.0, HALF]]));
    assert!(!is_written(vec![[200.0, 2.0, HALF], [206.0, 2.0, HALF]]));
    // Its middle is out of the picture, and a part of it is not.
    assert!(is_written(vec![[2.0, 2.0, HALF], [206.0, 2.0, HALF]]));
    // Two places that are one.
    assert!(is_written(vec![[2.0, 2.0, HALF]]));
    assert!(!is_written(vec![[200.0, 2.0, HALF]]));
}

/// PV-SPACE-4.3: no way strikes through the label of another.
#[test]
fn labels_lie_over_the_lines_of_all_ways() {
    let board = board(2, 1);
    let level = |y: f64| Route {
        points: vec![[2.0, y, HALF], [10.0, y, HALF]],
        ..route()
    };
    let ways = || vec![level(4.0).labelled("8 mm"), level(4.3)];
    let is_over = |shapes: &[ClippedShape]| {
        let text =
            |s: &ClippedShape| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "8 mm");
        let label = shapes.iter().position(text).expect("the label");
        let (before, after) = shapes.split_at(label);
        assert_eq!((drawn(before).0.len(), drawn(after).0.len()), (2, 0));
    };
    let mut view = DrawingView::new(arc(board_drawing(&board, &BoardOptions::default())));
    view.routes = ways();
    let mut harness = Harness::new();
    let mut frame = |show: &mut dyn FnMut(&mut egui::Ui)| {
        harness.shapes(|ui| show(ui));
        harness.shapes(|ui| show(ui))
    };
    is_over(&frame(&mut |ui| {
        view.show(ui, &Highlight::default(), &[]);
    }));
    let data = Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels);
    let mut view = Scene3dView::new(std::sync::Arc::new(data));
    view.camera.preset(ViewPreset::Top);
    view.routes = ways();
    is_over(&frame(&mut |ui| {
        view.show(ui, &BTreeSet::new());
    }));
}
