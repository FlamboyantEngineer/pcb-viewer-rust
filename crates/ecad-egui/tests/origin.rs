//! The cross that marks the origin of a library symbol or footprint (PV-V2D-3.5).

use std::sync::Arc;

use ecad_draw::Pt;
use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::{DrawingView, Highlight};
use ecad_model::Board;
use ecad_model::geometry::{Contour, Point, mm};
use egui::{Rect, Shape, pos2, vec2};

fn view() -> DrawingView {
    let mut board = Board::default();
    let corner = |x, y| Point::new(mm(x), mm(y));
    board
        .outlines
        .push(Contour::rect(corner(-4.0, -2.0), corner(6.0, 8.0)));
    DrawingView::new(Arc::new(board_drawing(&board, &BoardOptions::default())))
}

/// The line segments that differ from the same frame without a cross.
fn cross(view: &mut DrawingView, origin: Pt) -> Vec<[egui::Pos2; 2]> {
    let ctx = egui::Context::default();
    let mut segments = |origin| {
        view.origin = origin;
        let input = egui::RawInput {
            screen_rect: Some(window()),
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            view.show(ui, &Highlight::default(), &[]);
        });
        out.textures_delta.clear();
        let lines = out.shapes.into_iter().filter_map(|s| match s.shape {
            Shape::LineSegment { points, .. } => Some(points),
            _ => None,
        });
        lines.collect::<Vec<_>>()
    };
    let without = segments(None);
    let mut with = segments(Some(origin));
    with.retain(|s| !without.contains(s));
    with
}

fn window() -> Rect {
    Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))
}

fn bounds(segments: &[[egui::Pos2; 2]]) -> Rect {
    Rect::from_points(&segments.concat())
}

#[test]
fn the_cross_stays_on_the_origin_at_one_size() {
    let mut view = view();
    let mut sizes = Vec::new();
    for (zoom, mirrored) in [(1.0, false), (6.0, false), (1.0, true)] {
        view.set_zoom_factor(zoom);
        view.camera.mirrored = mirrored;
        let drawn = bounds(&cross(&mut view, [0.0, 0.0]));
        let rect = window();
        // The view fills the `ui`, which has the window's centre.
        let want = view.camera.to_screen(rect, [0.0, 0.0]);
        assert!(drawn.center().distance(want) < 0.1, "{drawn:?} {want:?}");
        sizes.push(drawn.size());
    }
    assert!(sizes.iter().all(|s| (*s - sizes[0]).length() < 0.1));
}

#[test]
fn the_cross_does_not_move_the_fit() {
    let mut plain = view();
    cross(&mut plain, [0.0, 0.0]);
    let mut far = view();
    cross(&mut far, [5000.0, 0.0]);
    assert_eq!(plain.camera, far.camera);
}

#[test]
fn a_place_that_is_no_number_has_no_cross() {
    for origin in [[f32::NAN, 0.0], [0.0, f32::INFINITY]] {
        assert!(cross(&mut view(), origin).is_empty(), "{origin:?}");
    }
}
