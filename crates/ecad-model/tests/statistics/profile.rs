//! The outlines of boards small enough to work out by hand (`specs/STATISTICS-PROFILE.md`).
use std::f64::consts::{PI, SQRT_2};

use ecad_model::Board;
use ecad_model::board::{Drill, Hole, StackRegion, Via};
use ecad_model::geometry::{Contour, PathSegment, Point, Polygon, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::statistics::profile::ProfileStatistics;
use ecad_model::statistics::{DetailOptions, Measurements, StatisticsOptions};

use crate::common::{at, rect};

fn contour(corners: &[[f64; 2]]) -> Contour {
    let corners: Vec<Point> = corners.iter().map(|&[x, y]| at(x, y)).collect();
    Contour::from_points(&corners)
}

fn board(outlines: Vec<Contour>, cutouts: Vec<Contour>) -> Board {
    Board {
        outlines,
        cutouts,
        ..Board::new(2)
    }
}

fn profile(board: &Board) -> ProfileStatistics {
    let measured = Measurements::new(board, &StatisticsOptions::default());
    measured.profile(&DetailOptions::default())
}

fn codes(profile: &ProfileStatistics) -> Vec<&str> {
    profile.notes.iter().map(|n| n.code.as_ref()).collect()
}

#[track_caller]
fn close(value: impl Into<Option<f64>>, expected: f64) {
    let value = value.into().expect("a value");
    // Chords of 1 µm take a little from the area of an arc.
    let margin = 2e-3 + expected * 1e-4;
    assert!(
        (value - expected).abs() < margin,
        "{value} is not {expected}"
    );
}

/// PV-STAT-10.1, 10.2, 10.4, 10.5, 10.6, 10.7, 10.8: a rounded plate with a round and a square cut-out.
#[test]
fn a_rounded_plate_with_cutouts() {
    let outline = Contour::rounded_rect(at(100.0, 50.0), at(120.0, 60.0), mm(2.0));
    let round = Contour::circle(at(105.0, 55.0), mm(1.5));
    let b = board(vec![outline], vec![round, rect(112.0, 53.0, 4.0, 4.0)]);
    let p = profile(&b);
    assert_eq!((p.width_mm, p.height_mm), (Some(20.0), Some(10.0)));
    close(p.bounding_mm2, 200.0);
    let corners = (4.0 - PI) * 4.0;
    let cut = PI * 2.25 + 16.0;
    close(p.gross_mm2, 200.0 - corners);
    close(p.cutout_mm2, cut);
    close(p.bounding_fill_percent, (200.0 - corners) / 2.0);
    assert_eq!(
        (p.external_contours, p.internal_cutouts),
        (Some(1), Some(2))
    );
    assert_eq!((p.straight_edges, p.arcs), (Some(8), Some(5)));
    let around = 2.0 * (16.0 + 6.0) + 4.0 * PI;
    close(p.external_length_mm, around);
    close(p.internal_length_mm, 3.0 * PI + 16.0);
    close(p.contour_length_mm, around + 3.0 * PI + 16.0);
    close(p.minimum_external_radius_mm, 2.0);
    close(p.minimum_internal_radius_mm, 1.5);
    assert_eq!(p.sharp_internal_corners, Some(4));
    assert_eq!(p.sharp_external_corners, Some(0));
    let spacing = p.minimum_cutout_spacing_mm.as_ref().unwrap();
    close(spacing.value, 112.0 - 106.5);
    close(p.minimum_cutout_to_edge_mm.as_ref().unwrap().value, 3.0);
    // The web between the square cut-out and the long sides.
    close(p.minimum_neck_mm.as_ref().unwrap().value, 3.0);
    let whole = 200.0 - corners;
    let middle = p.centroid.unwrap();
    let x = (whole * 110.0 - PI * 2.25 * 105.0 - 16.0 * 114.0) / (whole - cut);
    assert!(middle.distance(at(x, 55.0)) < 2_000.0, "{middle:?} {x}");
    assert_eq!(p.through_opening_mm2, Some(0.0));
    close(p.substrate_mm2, whole - cut);
    assert!(p.notes.is_empty(), "{:?}", p.notes);
}

/// PV-STAT-10.3: the smallest rectangle lies along the board and names the direction of its longer side.
#[test]
fn the_minimum_rectangle_is_turned_with_the_board() {
    for (turned, expected) in [(30.0, 30.0), (100.0, 100.0), (-20.0, 160.0), (180.0, 0.0)] {
        let outline = rect(0.0, 0.0, 30.0, 10.0);
        let outline = outline.mapped(|p| p.rotated(at(3.0, 4.0), turned), false);
        let found = profile(&board(vec![outline], vec![]))
            .minimum_rectangle
            .unwrap();
        close(found.width_mm, 30.0);
        close(found.height_mm, 10.0);
        close(found.area_mm2, 300.0);
        close(found.orientation_deg, expected);
    }
    let diamond = contour(&[[1.0, 0.0], [2.0, 1.0], [1.0, 2.0], [0.0, 1.0]]);
    let p = profile(&board(vec![diamond], vec![]));
    close(p.bounding_mm2, 4.0);
    let square = p.minimum_rectangle.unwrap();
    close(square.width_mm, SQRT_2);
    close(square.area_mm2, 2.0);
    close(square.orientation_deg, 45.0);
    let disc = profile(&board(vec![Contour::circle(at(9.0, 9.0), mm(5.0))], vec![]));
    close(disc.minimum_rectangle.unwrap().width_mm, 10.0);
    // One side of a hull in general position decides, not the box: a triangle with a side of 5.
    let triangle = contour(&[[0.0, 0.0], [4.0, 3.0], [1.0, 4.5]]);
    let found = profile(&board(vec![triangle], vec![]))
        .minimum_rectangle
        .unwrap();
    // Twice the area of the triangle, for each of its sides.
    close(found.area_mm2, 15.0);
}

/// PV-STAT-10.3: a disc is as wide as its diameter and not turned, and arcs reach further than their chords.
#[test]
fn round_boards_have_their_true_size() {
    let exact = |value: f64, expected: f64| {
        assert!((value - expected).abs() < 1e-5, "{value} is not {expected}");
    };
    let disc = |x: f64| profile(&board(vec![Contour::circle(at(x, 7.0), mm(10.0))], vec![]));
    for x in [0.0, 123.456_789] {
        let found = disc(x).minimum_rectangle.unwrap();
        exact(found.width_mm, 20.0);
        exact(found.height_mm, 20.0);
        assert_eq!(found.orientation_deg, 0.0);
    }
    let plate = Contour::rounded_rect(at(0.0, 0.0), at(30.0, 10.0), mm(5.0));
    let plate = plate.mapped(|p| p.rotated(at(3.0, 4.0), 25.0), false);
    let found = profile(&board(vec![plate], vec![]))
        .minimum_rectangle
        .unwrap();
    exact(found.width_mm, 30.0);
    exact(found.height_mm, 10.0);
    close(found.orientation_deg, 25.0);
}

/// PV-STAT-10.7: a board that tapers has its neck at the narrow end, and one whose sides only meet in corners has none.
#[test]
fn a_taper_has_a_neck_and_a_triangle_a_note() {
    let taper = [[0.0, 20.0], [100.0, 0.0], [100.0, 60.0], [0.0, 40.0]];
    let p = profile(&board(vec![contour(&taper)], vec![]));
    let neck = p.minimum_neck_mm.unwrap().value;
    // The way between the two sides across the circle that touches them and the end.
    let side = 0.2_f64.atan();
    let circle = 20.0 * side.cos() / (1.0 - side.sin());
    let expected = circle * side.cos();
    assert!(
        (neck - expected).abs() < 0.01 * expected,
        "{neck} {expected}"
    );
    assert!(p.notes.is_empty(), "{:?}", p.notes);
    for top in [[20.0, 30.0], [40.0, 14.0]] {
        let triangle = contour(&[[0.0, 0.0], [40.0, 0.0], top]);
        let p = profile(&board(vec![triangle], vec![]));
        assert_eq!(p.minimum_neck_mm, None);
        assert_eq!(codes(&p), ["model.statistics.no-neck"]);
    }
}

/// PV-STAT-10.1, 10.2, 10.5: a cut-out over the edge shapes the outer contour, and board inside a cut-out is a piece of its own.
#[test]
fn contours_are_those_of_the_finished_board() {
    let p = profile(&board(
        vec![rect(0.0, 0.0, 20.0, 10.0)],
        vec![rect(8.0, 7.0, 4.0, 5.0)],
    ));
    assert_eq!(
        (p.external_contours, p.internal_cutouts),
        (Some(1), Some(0))
    );
    close(p.gross_mm2, 200.0 - 12.0);
    assert_eq!(p.cutout_mm2, Some(0.0));
    close(p.external_length_mm, 60.0 + 6.0);
    close(p.internal_length_mm, 0.0);
    close(p.minimum_neck_mm.as_ref().unwrap().value, 7.0);
    assert_eq!(p.minimum_cutout_to_edge_mm, None);
    assert_eq!(codes(&p), ["model.statistics.crossing-contours"]);

    // A frame around a board, with a cut-out of its own.
    let p = profile(&board(
        vec![rect(0.0, 0.0, 40.0, 40.0), rect(12.0, 12.0, 16.0, 16.0)],
        vec![rect(10.0, 10.0, 20.0, 20.0), rect(18.0, 18.0, 1.0, 1.0)],
    ));
    assert_eq!(
        (p.external_contours, p.internal_cutouts),
        (Some(2), Some(2))
    );
    close(p.gross_mm2, 1600.0);
    close(p.cutout_mm2, 400.0 - 256.0 + 1.0);
    close(p.external_length_mm, 160.0 + 64.0);
    close(p.minimum_neck_mm.as_ref().unwrap().value, 6.0);
    // The gap between the frame and the board is no way through the board.
    close(p.minimum_cutout_to_edge_mm.as_ref().unwrap().value, 6.0);
    assert_eq!(p.minimum_cutout_spacing_mm, None);
    assert!(p.notes.is_empty(), "{:?}", p.notes);
}

/// PV-STAT-10.4, 10.6: lines and arcs that go on are one edge, and a corner without a radius counts as that.
#[test]
fn edges_that_go_on_count_once() {
    let mut outline = contour(&[
        [0.0, 0.0],
        [3.0, 0.0],
        [6.0, 0.0],
        [6.0, 6.0],
        [4.0, 6.0],
        [4.0, 3.0],
        [0.0, 3.0],
        [0.0, 1.0],
    ]);
    let p = profile(&board(vec![outline.clone()], vec![]));
    assert_eq!((p.straight_edges, p.arcs), (Some(6), Some(0)));
    assert_eq!(p.sharp_internal_corners, Some(1));
    assert_eq!(p.sharp_external_corners, Some(5));
    assert_eq!(p.minimum_internal_radius_mm, None);
    assert_eq!(p.minimum_external_radius_mm, None);
    // The same corners when the contour runs the other way round.
    let mut corners: Vec<Point> = outline.segments.iter().map(PathSegment::end).collect();
    corners.reverse();
    outline = Contour::from_points(&corners);
    let p = profile(&board(vec![outline], vec![]));
    assert_eq!(p.sharp_internal_corners, Some(1));
    assert_eq!(p.sharp_external_corners, Some(5));
    assert_eq!(p.straight_edges, Some(6));
}

/// PV-STAT-10.4: a curve drawn as short lines is told, and not taken for an arc.
#[test]
fn a_curve_of_short_lines_is_noted() {
    let around: Vec<[f64; 2]> = (0..72)
        .map(|i| (f64::from(i) * 5.0).to_radians().sin_cos())
        .map(|(sin, cos)| [10.0 * cos, 10.0 * sin])
        .collect();
    let p = profile(&board(vec![contour(&around)], vec![]));
    assert_eq!((p.straight_edges, p.arcs), (Some(72), Some(0)));
    assert_eq!(p.minimum_external_radius_mm, None);
    assert_eq!(p.sharp_external_corners, Some(0));
    assert_eq!(codes(&p), ["model.statistics.chorded-curve"]);
}

/// PV-STAT-10.7: a neck between two notches is found with its place, also between two points.
#[test]
fn a_neck_is_found_with_its_place() {
    let slots = [
        [0.0, 0.0],
        [30.0, 0.0],
        [30.0, 20.0],
        [16.0, 20.0],
        [16.0, 11.0],
        [14.0, 11.0],
        [14.0, 20.0],
        [0.0, 20.0],
        [0.0, 10.4],
        [15.0, 10.4],
        [15.0, 9.6],
        [0.0, 9.6],
    ];
    let p = profile(&board(vec![contour(&slots)], vec![]));
    let neck = p.minimum_neck_mm.unwrap();
    close(neck.value, 0.6);
    assert!(neck.from.x >= mm(14.0) && neck.to.x <= mm(16.0), "{neck:?}");
    let points = [
        [0.0, 0.0],
        [10.0, 9.0],
        [20.0, 0.0],
        [20.0, 20.0],
        [10.0, 11.0],
        [0.0, 20.0],
    ];
    let p = profile(&board(vec![contour(&points)], vec![]));
    let neck = p.minimum_neck_mm.unwrap();
    close(neck.value, 2.0);
    assert_eq!((neck.from, neck.to), (at(10.0, 9.0), at(10.0, 11.0)));
    // A tip across a flat side.
    let tip = [
        [0.0, 0.0],
        [20.0, 0.0],
        [20.0, 9.0],
        [10.0, 3.0],
        [0.0, 9.0],
    ];
    let p = profile(&board(vec![contour(&tip)], vec![]));
    let neck = p.minimum_neck_mm.unwrap();
    close(neck.value, 3.0);
    assert_eq!((neck.from, neck.to), (at(10.0, 3.0), at(10.0, 0.0)));
}

/// PV-STAT-10.9: only holes through the whole board open it, each place once, at the size of the drill.
#[test]
fn through_holes_open_the_board() {
    let mut b = Board {
        outlines: vec![rect(0.0, 0.0, 20.0, 10.0)],
        cutouts: vec![rect(1.0, 1.0, 2.0, 2.0)],
        ..Board::new(4)
    };
    b.vias.push(Via::new(at(10.0, 5.0), mm(0.8), mm(0.4)));
    let mut blind = Via::new(at(12.0, 5.0), mm(0.8), mm(0.4));
    blind.span = LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::Copper(1),
    };
    b.vias.push(blind);
    let hole = |x: f64, y: f64, diameter: f64, slot: Option<f64>| Hole {
        position: at(x, y),
        drill: Drill {
            diameter: mm(diameter),
            slot_length: slot.map(mm),
            ..Drill::default()
        },
        ..Hole::default()
    };
    b.holes.push(hole(15.0, 5.0, 1.0, Some(3.0)));
    // Half of it lies on the board.
    b.holes.push(hole(20.0, 5.0, 2.0, None));
    let p = profile(&b);
    let open = PI * 0.04 + (PI / 4.0 + 2.0) + PI / 2.0;
    close(p.through_opening_mm2, open);
    close(p.substrate_mm2, 196.0 - open);
    close(p.cutout_mm2, 4.0);
}

/// PV-STAT-10.9: where the board has fewer layers, a hole through those opens it, and only there.
#[test]
fn holes_through_a_part_with_fewer_layers_open_it() {
    let foil = |i: u8| StackEntry {
        layer: Some(Layer::Copper(i)),
        material: StackMaterial::Copper,
        ..StackEntry::default()
    };
    let mut b = Board {
        outlines: vec![rect(0.0, 0.0, 20.0, 10.0)],
        ..Board::new(4)
    };
    b.stack_regions.push(StackRegion {
        polygon: Polygon::simple(rect(10.0, 0.0, 10.0, 10.0)),
        layers: vec![foil(1), foil(2)],
        name: "thin".into(),
        stack_name: "thin".into(),
        is_flex: false,
        materials: Vec::new(),
        top: 0,
        bottom: 0,
    });
    // One in each part, and one over the line between them.
    for x in [5.0, 15.0, 10.0] {
        let mut via = Via::new(at(x, 5.0), mm(0.8), mm(0.4));
        via.span = LayerSpan {
            from: Layer::Copper(1),
            to: Layer::Copper(2),
        };
        b.vias.push(via);
    }
    let mut one = Via::new(at(17.0, 5.0), mm(0.8), mm(0.4));
    one.span = LayerSpan {
        from: Layer::Copper(1),
        to: Layer::Copper(1),
    };
    b.vias.push(one);
    let p = profile(&b);
    let open = PI * 0.04 * 1.5;
    let found = p.through_opening_mm2.unwrap();
    assert!((found - open).abs() < 1e-4, "{found} {open}");
    close(p.substrate_mm2, 200.0 - open);
}

/// PV-STAT-10.10: without an outline nothing is known, and odd input does not panic.
#[test]
fn a_board_without_an_outline_has_no_profile() {
    let p = profile(&Board::default());
    assert_eq!(codes(&p), ["model.statistics.no-outline"]);
    assert_eq!(
        (p.width_mm, p.external_contours, p.centroid),
        (None, None, None)
    );
    let flat = profile(&board(vec![contour(&[[0.0, 0.0], [5.0, 0.0]])], vec![]));
    assert_eq!(flat.gross_mm2, None);
    let mut odd = rect(0.0, 0.0, 20.0, 10.0);
    odd.segments[1] = PathSegment::Arc {
        center: at(20.0, 5.0),
        to: at(20.0, 10.0),
        sweep: f64::NAN,
    };
    let b = board(vec![odd, Contour::default()], vec![]);
    let mut options = DetailOptions::default();
    (options.sample_mm, options.reach_mm) = (0.0, f64::NAN);
    let p = Measurements::new(&b, &StatisticsOptions::default()).profile(&options);
    close(p.gross_mm2, 200.0);
}

/// PV-STAT-10.7: the web beside a notch counts at any angle of the board, and when the notch is a cut-out over the edge.
#[test]
fn the_web_beside_a_notch_is_found_at_any_angle() {
    let notch = [
        [0.0, 0.0],
        [5.0, 0.0],
        [5.0, 1.0],
        [7.0, 1.0],
        [7.0, 0.0],
        [50.0, 0.0],
        [50.0, 25.0],
        [0.0, 25.0],
    ];
    for degrees in [0.0_f64, 7.0, 17.0, 30.0, 45.0, 61.0, 90.0, 133.0] {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let turned = notch.map(|[x, y]| [x * cos - y * sin, x * sin + y * cos]);
        let p = profile(&board(vec![contour(&turned)], vec![]));
        close(p.minimum_neck_mm.map(|n| n.value), 5.0);
    }
    for x in [4.19, 5.03, 6.17, 9.71] {
        for width in [0.5, 1.37, 3.5] {
            let over = rect(x, -1.0, width, 2.01);
            let p = profile(&board(vec![rect(0.0, 0.0, 50.0, 25.0)], vec![over]));
            close(p.minimum_neck_mm.map(|n| n.value), x);
        }
    }
}
