//! Local copper of boards small enough to work out by hand (`specs/STATISTICS-DENSITY.md`).
use std::f64::consts::PI;

use ecad_model::Board;
use ecad_model::board::{Graphic, StackRegion, Via};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Stroke, mm};
use ecad_model::layer::{Layer, StackMaterial};
use ecad_model::statistics::density::DensityStatistics;
use ecad_model::statistics::{DetailOptions, Located, Measurements, StatisticsOptions};

use crate::common::{BOTTOM, TOP, area, at, entry, near, rect};

/// Copper as a Gerber file draws it: an area without a net.
fn copper(layer: Layer, contour: Contour) -> Graphic {
    let shape = Shape::Polygon(Polygon::simple(contour));
    Graphic {
        filled: true,
        ..Graphic::new(layer, shape, Stroke::default())
    }
}

fn board(width: f64, layers: u8, graphics: Vec<Graphic>) -> Board {
    Board {
        outlines: vec![rect(100.0, 50.0, width, 10.0)],
        graphics,
        ..Board::new(layers)
    }
}

fn density(board: &Board, windows: &[f64]) -> DensityStatistics {
    let mut options = DetailOptions::default();
    options.windows_mm = windows.to_vec();
    Measurements::new(board, &StatisticsOptions::default()).density(&options)
}

fn codes(found: &DensityStatistics) -> Vec<&str> {
    found.notes.iter().map(|n| n.code.as_ref()).collect()
}

#[track_caller]
fn close(value: impl Into<Option<f64>>, expected: f64) {
    near(value, expected, 2e-3);
}

#[track_caller]
fn place(found: Option<&Located>, value: f64, from: Point, to: Point) {
    let found = found.expect("a place");
    close(found.value, value);
    assert_eq!((found.from, found.to), (from, to));
}

/// PV-STAT-12.1, 12.2, 12.3, 12.4, 12.5: windows with all, some and no copper, their spread, places, steps and boundary.
#[test]
fn windows_have_the_copper_that_lies_in_them() {
    let b = board(20.0, 2, vec![copper(TOP, rect(100.0, 50.0, 9.0, 10.0))]);
    let found = density(&b, &[5.0]);
    let top = &found.layers[0];
    assert_eq!((top.layer, top.windows.len()), (TOP, 1));
    close(top.coverage_percent, 45.0);
    let w = &top.windows[0];
    let map = &w.coverage_percent_map;
    assert_eq!((map.origin, map.columns, map.rows), (at(100.0, 50.0), 4, 2));
    assert_eq!((map.window_mm, w.window_mm), (5.0, 5.0));
    for row in 0..2 {
        for (column, expected) in [100.0, 80.0, 0.0, 0.0].into_iter().enumerate() {
            close(map.value(column, row), expected);
        }
    }
    assert_eq!((map.value(4, 0), map.value(0, 2)), (None, None));
    let spread = w.coverage_percent.as_ref().unwrap();
    assert_eq!(spread.count, 8);
    close(spread.min, 0.0);
    close(spread.max, 100.0);
    close(spread.mean, 45.0);
    close(spread.std_dev, 2075.0_f64.sqrt());
    let first = at(102.5, 52.5);
    place(w.maximum_percent.as_ref(), 100.0, first, first);
    let third = at(112.5, 52.5);
    place(w.minimum_percent.as_ref(), 0.0, third, third);
    // Six steps along X and four along Y, which are level.
    let gradient = w.gradient_points_per_mm.as_ref().unwrap();
    assert_eq!(gradient.count, 10);
    close(gradient.mean, 2.0 * (20.0 + 80.0) / 5.0 / 10.0);
    let steepest = w.maximum_gradient_points_per_mm.as_ref();
    place(steepest, 16.0, at(107.5, 52.5), third);
    let boundary = &w.boundary_mm_per_mm2_map;
    close(boundary.value(0, 0), 10.0 / 25.0);
    close(boundary.value(1, 0), 9.0 / 25.0);
    close(boundary.value(2, 0), 0.0);
    place(w.maximum_boundary_mm_per_mm2.as_ref(), 0.4, first, first);
    place(w.minimum_boundary_mm_per_mm2.as_ref(), 0.0, third, third);
    assert_eq!(codes(&found), ["model.statistics.moment-thickness"]);
}

/// PV-STAT-12.1: coverage is of the board in the window, and a window with too little board has no value.
#[test]
fn windows_over_the_edge_count_by_the_board_in_them() {
    let b = board(22.0, 1, vec![copper(TOP, rect(100.0, 50.0, 21.0, 10.0))]);
    let found = density(&b, &[5.0]);
    let map = &found.layers[0].windows[0].coverage_percent_map;
    assert_eq!(map.columns, 5);
    // 2 mm of 5 mm are board, half of it with copper.
    close(map.value(4, 1), 50.0);
    let b = board(21.0, 1, vec![copper(TOP, rect(100.0, 50.0, 21.0, 10.0))]);
    let found = density(&b, &[5.0, 50.0]);
    let map = &found.layers[0].windows[0].coverage_percent_map;
    assert_eq!((map.value(4, 1), map.values.len()), (None, 10));
    // One window of 50 mm would be 8 % board.
    let large = &found.layers[0].windows[1];
    assert_eq!(large.coverage_percent, None);
    assert_eq!(large.coverage_percent_map.values, [None]);
    assert!(codes(&found).contains(&"model.statistics.window-board"));
}

/// PV-STAT-12.1, 12.6: holes are neither copper nor board, and part copper-free areas.
#[test]
fn holes_are_not_board() {
    let mut b = board(20.0, 2, vec![copper(TOP, rect(104.0, 50.0, 2.0, 10.0))]);
    b.graphics.push(copper(TOP, rect(109.0, 54.0, 2.0, 2.0)));
    b.vias.push(Via::new(at(110.0, 55.0), mm(1.5), mm(1.0)));
    let found = density(&b, &[20.0]);
    let hole = PI / 4.0;
    let metal = 24.0 - hole;
    close(
        found.layers[0].coverage_percent,
        metal / (200.0 - hole) * 100.0,
    );
    let local = &found.layers[0].windows[0].coverage_percent;
    close(
        local.as_ref().map(|l| l.mean),
        metal / (200.0 - hole) * 100.0,
    );
    // The strip cuts the board in two, and the larger part goes around the land.
    let free = found.layers[0].largest_copper_free.as_ref().unwrap();
    close(free.area_mm2, 140.0 - 4.0);
    assert_eq!(
        (free.bounds.min, free.bounds.max),
        (at(106.0, 50.0), at(120.0, 60.0))
    );
    let place = free.position;
    let is_beside = place.x > mm(106.0) && !(mm(109.0)..=mm(111.0)).contains(&place.x);
    assert!(is_beside && place.y > mm(50.0), "{place:?}");
    // The bottom has the land of the via only.
    let free = found.layers[1].largest_copper_free.as_ref().unwrap();
    close(free.area_mm2, 200.0 - PI * 0.75 * 0.75);
}

/// PV-STAT-12.6: a layer that is all copper has no copper-free area.
#[test]
fn full_copper_leaves_no_free_area() {
    let b = board(20.0, 1, vec![copper(TOP, rect(90.0, 40.0, 50.0, 50.0))]);
    let found = density(&b, &[5.0]);
    assert_eq!(found.layers[0].largest_copper_free, None);
    close(found.layers[0].coverage_percent, 100.0);
    assert_eq!(found.opposing, []);
}

/// PV-STAT-12.7, 12.8: opposing layers are compared as a whole and window by window.
#[test]
fn opposing_layers_are_compared() {
    let b = board(
        20.0,
        5,
        vec![
            copper(TOP, rect(100.0, 50.0, 10.0, 10.0)),
            copper(BOTTOM, rect(105.0, 50.0, 15.0, 10.0)),
            copper(Layer::Copper(3), rect(100.0, 50.0, 20.0, 10.0)),
        ],
    );
    let found = density(&b, &[5.0]);
    let pairs: Vec<_> = found.opposing.iter().map(|p| (p.upper, p.lower)).collect();
    assert_eq!(pairs, [(TOP, BOTTOM), (Layer::Copper(1), Layer::Copper(3))]);
    close(found.opposing[0].difference_points, 50.0 - 75.0);
    close(found.opposing[1].difference_points, -100.0);
    let local = &found.opposing[0].windows[0];
    for (column, expected) in [100.0, 0.0, -100.0, -100.0].into_iter().enumerate() {
        close(local.difference_points_map.value(column, 1), expected);
    }
    let first = at(102.5, 52.5);
    place(local.peak_points.as_ref(), 100.0, first, first);
    close(local.rms_points, 7500.0_f64.sqrt());
}

/// PV-STAT-12.9: the moment weighs copper by its thickness and its height above the middle of the stack-up.
#[test]
fn the_moment_of_copper_is_about_the_middle() {
    let mut b = board(20.0, 2, vec![copper(TOP, rect(100.0, 50.0, 10.0, 10.0))]);
    b.stackup = vec![
        entry(StackMaterial::SolderMask, None, 0.5),
        entry(StackMaterial::Copper, Some(TOP), 0.07),
        entry(StackMaterial::Dielectric, None, 1.5),
        entry(StackMaterial::Copper, Some(BOTTOM), 0.03),
    ];
    let found = density(&b, &[5.0]);
    let moment = found.moment.as_ref().unwrap();
    let full = 0.07 * (0.8 - 0.035);
    assert!((moment.overall_mm2 - full / 2.0).abs() < 1e-6, "{moment:?}");
    let local = &moment.windows[0];
    let spread = local.moment_mm2.as_ref().unwrap();
    assert!((spread.max - full).abs() < 1e-6 && spread.min.abs() < 1e-9);
    assert_eq!(local.peak_mm2.as_ref().unwrap().from, at(102.5, 52.5));
    b.graphics
        .push(copper(BOTTOM, rect(100.0, 50.0, 20.0, 10.0)));
    let overall = density(&b, &[]).moment.unwrap().overall_mm2;
    assert!((overall - (full / 2.0 - 0.03 * (0.8 - 0.015))).abs() < 1e-6);
    // A foil without a thickness, and a part with a stack-up of its own, leave it unknown.
    b.stackup[3].thickness = 0;
    let found = density(&b, &[5.0]);
    assert_eq!(found.moment, None);
    assert_eq!(codes(&found), ["model.statistics.moment-thickness"]);
    b.stackup[3].thickness = mm(0.03);
    // So does one that the reader filled in.
    b.fabrication.assumed_layers = vec![2];
    assert_eq!(density(&b, &[]).moment, None);
    b.fabrication.assumed_layers.clear();
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(115.0, 50.0, 5.0, 10.0)),
        layers: vec![entry(StackMaterial::Copper, Some(TOP), 0.07)],
        materials: Vec::new(),
        top: 0,
        bottom: 0,
    });
    let found = density(&b, &[5.0]);
    assert_eq!(codes(&found), ["model.statistics.moment-regions"]);
    // The bottom layer is missing in the tail, so its windows have no value.
    let map = &found.layers[1].windows[0].coverage_percent_map;
    assert_eq!((map.value(2, 0), map.value(3, 0)), (Some(100.0), None));
}

/// PV-STAT-12.9: a foil and its plating weigh as one foil, and a stack-up that lacks a dielectric has no moment.
#[test]
fn the_moment_needs_all_dielectrics_and_counts_all_copper() {
    let mut b = board(20.0, 2, vec![copper(TOP, rect(100.0, 50.0, 10.0, 10.0))]);
    let foil = |layer, t| entry(StackMaterial::Copper, Some(layer), t);
    let core = entry(StackMaterial::Dielectric, None, 1.5);
    b.stackup = vec![foil(TOP, 0.043), core.clone(), foil(BOTTOM, 0.018)];
    let whole = density(&b, &[]).moment.unwrap().overall_mm2;
    b.stackup = vec![
        foil(TOP, 0.025),
        foil(TOP, 0.018),
        core,
        foil(BOTTOM, 0.018),
    ];
    near(density(&b, &[]).moment.unwrap().overall_mm2, whole, 1e-12);

    b.stackup = vec![foil(TOP, 0.035), foil(BOTTOM, 0.035)];
    let found = density(&b, &[]);
    assert_eq!(found.moment, None);
    assert_eq!(codes(&found), ["model.statistics.moment-thickness"]);
}

/// PV-STAT-12.10: without an outline nothing is known, and odd windows are left out without a panic.
#[test]
fn a_board_without_an_outline_has_no_density() {
    let mut b = board(20.0, 2, vec![copper(TOP, rect(100.0, 50.0, 9.0, 10.0))]);
    let found = density(&b, &[f64::NAN, 0.0, -3.0, 5.0, 5.0, 1e-9]);
    assert_eq!(found.layers[0].windows.len(), 2);
    assert!(found.layers[0].windows[1].coverage_percent_map.values.len() <= 250_000);
    let odd = found
        .notes
        .iter()
        .find(|n| n.code == "model.statistics.window-size");
    assert_eq!(odd.and_then(|n| n.count), Some(3));
    assert!(codes(&found).contains(&"model.statistics.window-enlarged"));
    b.outlines.clear();
    let found = density(&b, &[5.0]);
    assert_eq!(codes(&found), ["model.statistics.no-outline"]);
    assert_eq!(found.layers.len(), 2);
    assert_eq!(found.layers[0].coverage_percent, None);
    assert_eq!(found.opposing[0].difference_points, None);
    assert_eq!(found.moment, None);
    let empty = density(&Board::default(), &[5.0]);
    assert_eq!(codes(&empty), ["model.statistics.no-outline"]);
}

/// PV-STAT-12.2: maps are saved and read back, windows without a value among them.
#[cfg(feature = "serde")]
#[test]
fn density_is_saved_as_json() {
    let b = board(21.0, 2, vec![copper(TOP, rect(100.0, 50.0, 9.0, 10.0))]);
    let mut found = density(&b, &[5.0]);
    // Floats need not come back to the last bit.
    found.layers.truncate(1);
    let text = serde_json::to_string(&found).unwrap();
    let back: DensityStatistics = serde_json::from_str(&text).unwrap();
    let maps = [&found, &back].map(|d| d.layers[0].windows[0].coverage_percent_map.clone());
    assert_eq!(maps[0], maps[1]);
    assert_eq!(maps[1].value(4, 0), None);
}

/// PV-STAT-12.6: copper from edge to edge parts the free area, whatever rounding does where it meets the edge.
#[test]
fn copper_up_to_the_edge_parts_the_free_area() {
    let largest = |b: &Board| {
        let found = density(b, &[5.0]);
        found.layers[0]
            .largest_copper_free
            .as_ref()
            .map(|f| f.area_mm2)
    };
    // A band that ends on the sides of a board that is turned.
    let (sin, cos) = 30.0_f64.to_radians().sin_cos();
    let turned = |low: f64, high: f64| {
        let corners = [[0.0, low], [50.0, low], [50.0, high], [0.0, high]];
        let corners = corners.map(|[x, y]| at(x * cos - y * sin, x * sin + y * cos));
        Contour::from_points(&corners)
    };
    for i in 0..30 {
        let (low, high) = (5.03 + 0.17 * f64::from(i), 5.91 + 0.19 * f64::from(i));
        let mut b = board(20.0, 1, vec![area(TOP, turned(low, high))]);
        b.outlines = vec![turned(0.0, 25.0)];
        near(largest(&b), 50.0 * (25.0 - high), 0.05);
    }
    // One over the edge of a round board, with the larger part above it.
    for i in 0..30 {
        let (low, high) = (3.03 + 0.17 * f64::from(i), 3.91 + 0.19 * f64::from(i));
        let band = area(TOP, rect(0.0, low, 50.0, high - low));
        let mut b = board(20.0, 1, vec![band]);
        b.outlines = vec![Contour::circle(at(25.0, 12.5), mm(20.0))];
        let above = high - 12.5;
        let segment = 400.0 * (above / 20.0).acos() - above * (400.0 - above * above).sqrt();
        near(largest(&b), segment, 0.05);
    }
}
