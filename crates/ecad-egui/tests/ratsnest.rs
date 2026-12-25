//! The lines of missing connections in the 2D view (PV-RAT-3).

mod fixture;

use std::collections::BTreeSet;

use ecad_draw::board::{BoardOptions, JUMPERS_KEY, RATSNEST_KEY, RatsnestLines, board_drawing};
use ecad_egui::{DrawingView, Highlight};
use ecad_model::Board;
use ecad_model::board::Jumper;
use egui::epaint::PathShape;
use egui::{Color32, Pos2, Shape, Stroke};
use fixture::{Harness, arc, board};

/// A board of two rows whose tracks are gone, with a jumper in the first row.
fn open_board() -> Board {
    let mut b = board(3, 2);
    b.tracks.clear();
    b.vias.clear();
    b.texts.clear();
    b
}

fn view(b: &Board, lines: RatsnestLines) -> DrawingView {
    let options = BoardOptions {
        ratsnest: Some(lines),
        ..BoardOptions::default()
    };
    DrawingView::new(arc(board_drawing(b, &options)))
}

/// The lines on the screen that are there because of the layers of kind ratsnest.
fn drawn(h: &mut Harness, v: &mut DrawingView, highlight: &Highlight) -> Vec<(Vec<Pos2>, Stroke)> {
    let mut lines = |v: &mut DrawingView| {
        let mut out = Vec::new();
        for clipped in h.output(|ui| drop(v.show(ui, highlight, &[]))).shapes {
            collect(clipped.shape, &mut out);
        }
        out
    };
    let with = lines(v);
    let shown = v.visible.clone();
    for key in [RATSNEST_KEY, JUMPERS_KEY] {
        v.visible.insert(key.into(), false);
    }
    let without = lines(v);
    v.visible = shown;
    with.into_iter()
        .filter(|line| !without.contains(line))
        .collect()
}

fn collect(shape: Shape, out: &mut Vec<(Vec<Pos2>, Stroke)>) {
    match shape {
        Shape::Vec(shapes) => shapes.into_iter().for_each(|s| collect(s, out)),
        Shape::LineSegment { points, stroke } => out.push((points.to_vec(), stroke)),
        Shape::Path(PathShape { points, stroke, .. }) => {
            if let egui::epaint::ColorMode::Solid(color) = stroke.color {
                out.push((points, Stroke::new(stroke.width, color)));
            }
        }
        _ => {}
    }
}

/// PV-RAT-3.1: the lines join the pads on the screen and keep their width at any zoom.
#[test]
fn lines_have_one_width_at_any_zoom() {
    let b = open_board();
    let mut h = Harness::new();
    let mut v = view(&b, RatsnestLines::Straight);
    let none = Highlight::default();
    let far = drawn(&mut h, &mut v, &none);
    assert_eq!(far.len(), 10, "five lines join the six pads of each row");
    let middle = v.drawing().frame;
    v.camera.center = [
        f32::midpoint(middle.min[0], middle.max[0]),
        f32::midpoint(middle.min[1], middle.max[1]),
    ];
    v.camera.scale *= 1.2;
    let near = drawn(&mut h, &mut v, &none);
    assert_eq!(near.len(), 10);
    for (a, b) in far.iter().zip(&near) {
        assert_eq!(a.1, b.1);
        let length = |l: &[Pos2]| l[0].distance(l[1]);
        assert!((length(&b.0) / length(&a.0) - 1.2).abs() < 0.01);
    }
    v.camera.center = [1000.0, 1000.0];
    assert_eq!(drawn(&mut h, &mut v, &none), [], "out of view");
}

/// PV-RAT-3.2: the lines of a highlighted net stand out and the others step back.
#[test]
fn a_highlighted_net_has_brighter_lines() {
    let b = open_board();
    let mut h = Harness::new();
    let mut v = view(&b, RatsnestLines::Straight);
    let plain = drawn(&mut h, &mut v, &Highlight::default());
    let highlight = Highlight {
        nets: BTreeSet::from([0]),
        ..Highlight::default()
    };
    let lit = drawn(&mut h, &mut v, &highlight);
    let alpha = |lines: &[(Vec<Pos2>, Stroke)], i: usize| lines[i].1.color.a();
    // The first net is the first five lines.
    assert!(alpha(&lit, 0) > alpha(&plain, 0));
    assert!(lit[0].1.width > plain[0].1.width);
    assert!(alpha(&lit, 5) < alpha(&plain, 5));
    assert_ne!(lit[5].1.color, Color32::TRANSPARENT);
}

/// PV-RAT-3.3: the view bends the lines of its drawing and leaves jumper wires alone.
#[test]
fn the_view_changes_between_straight_and_curved() {
    let mut b = open_board();
    b.jumpers.push(Jumper {
        pads: vec![0, 1],
        drawn: true,
    });
    let mut h = Harness::new();
    let none = Highlight::default();
    let mut v = view(&b, RatsnestLines::Straight);
    assert_eq!(v.shown_ratsnest_lines(), RatsnestLines::Straight);
    let straight = drawn(&mut h, &mut v, &none);
    let count = |lines: &[(Vec<Pos2>, Stroke)]| lines.iter().filter(|(p, _)| p.len() > 2).count();
    assert_eq!(
        (straight.len(), count(&straight)),
        (10, 1),
        "only the jumper is curved"
    );

    v.ratsnest_lines = Some(RatsnestLines::Curved);
    assert_eq!(v.shown_ratsnest_lines(), RatsnestLines::Curved);
    let bent = drawn(&mut h, &mut v, &none);
    assert_eq!((bent.len(), count(&bent)), (10, 10));

    let mut again = view(&b, RatsnestLines::Straight);
    again.restore(&v.state());
    assert_eq!(again.ratsnest_lines, Some(RatsnestLines::Curved));
    again.restore(&ecad_egui::ViewState::default());
    assert_eq!(
        again.ratsnest_lines,
        Some(RatsnestLines::Curved),
        "a state that does not say"
    );

    let mut made = view(&b, RatsnestLines::Curved);
    assert_eq!(made.shown_ratsnest_lines(), RatsnestLines::Curved);
    assert_eq!(drawn(&mut h, &mut made, &none), bent);
    made.ratsnest_lines = Some(RatsnestLines::Straight);
    assert_eq!(drawn(&mut h, &mut made, &none), straight);
}
