//! Pads by kind, shape and size, and their pitch (`specs/STATISTICS-PADS.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{
    Component, Drill, Graphic, Hole, Pad, PadKind, PadShape, PinRef, TestPoint, Via,
};
use ecad_model::fabrication::{
    Evidence, Flash, HoleFunction, HoleRecord, LandFunction, LandRecord,
};
use ecad_model::geometry::{Contour, Coord, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side};
use ecad_model::statistics::pads::{PadMounting, PadOutline, PadSide, PadStatistics};
use ecad_model::statistics::{DetailOptions, Interval, Measurements, StatisticsOptions};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

fn board() -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 40.0, 20.0)],
        ..Board::new(2)
    }
}

/// A surface mounted pad on top.
fn smd(x: f64, y: f64, shape: PadShape, width: f64, height: f64) -> Pad {
    Pad {
        position: at(x, y),
        shape,
        size: Size::new(mm(width), mm(height)),
        copper: Some(LayerSpan { from: TOP, to: TOP }),
        mask: [true, false],
        ..Pad::default()
    }
}

fn part(pad: Pad, component: usize) -> Pad {
    Pad {
        component: Some(component),
        ..pad
    }
}

fn area(contour: Contour) -> Graphic {
    let stroke = Stroke {
        width: 0,
        ..Stroke::default()
    };
    Graphic {
        filled: true,
        ..Graphic::new(TOP, Shape::Polygon(Polygon::simple(contour)), stroke)
    }
}

fn measure(board: &Board) -> PadStatistics {
    let measured = Measurements::new(board, &StatisticsOptions::default());
    measured.pads(&DetailOptions::default())
}

fn top(board: &Board) -> PadSide {
    measure(board).sides[Side::Top as usize].clone().unwrap()
}

#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 2e-3, "{value} is not {expected}");
}

fn code_count(statistics: &PadStatistics, code: &str) -> Option<u32> {
    let mut notes = statistics.notes.iter();
    let note = notes.find(|n| n.code == format!("model.statistics.{code}"));
    note.and_then(|n| n.count)
}

type Row = (PadMounting, PadOutline, Coord, Coord, usize);

fn sizes(side: &PadSide) -> Vec<Row> {
    let rows = side.sizes.iter();
    rows.map(|r| (r.mounting, r.outline, r.width, r.length, r.count))
        .collect()
}

fn filled(intervals: &[Interval]) -> Vec<(f64, usize)> {
    let used = intervals.iter().filter(|i| i.count > 0);
    used.map(|i| (i.from, i.count)).collect()
}

/// PV-STAT-23.1, 23.2, 23.4: pads count by side, type, shape and size however they are turned, and vias do not count.
#[test]
fn pads_count_by_side_type_shape_and_size() {
    let mut b = board();
    b.pads.push(smd(2.0, 2.0, PadShape::Rect, 1.0, 0.5));
    b.pads.push(Pad {
        rotation: 90.0,
        ..smd(5.0, 2.0, PadShape::Rect, 0.5, 1.0)
    });
    // A round rectangle whose corners meet is an oval.
    let corner_radius = mm(0.25);
    b.pads.push(smd(
        8.0,
        2.0,
        PadShape::RoundRect { corner_radius },
        1.0,
        0.5,
    ));
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        copper: Some(LayerSpan::THROUGH),
        drill: Some(Drill {
            diameter: mm(0.8),
            plated: true,
            ..Drill::default()
        }),
        ..smd(11.0, 2.0, PadShape::Oval, 1.6, 1.6)
    });
    b.vias.push(Via::new(at(15.0, 2.0), mm(0.6), mm(0.3)));
    let s = measure(&b);
    let [Some(above), Some(below)] = &s.sides else {
        panic!("both sides");
    };
    assert_eq!((above.pads, below.pads), (4, 1));
    assert_eq!(
        sizes(above),
        [
            (
                PadMounting::SurfaceMount,
                PadOutline::Oval,
                mm(0.5),
                mm(1.0),
                1
            ),
            (
                PadMounting::SurfaceMount,
                PadOutline::Rectangle,
                mm(0.5),
                mm(1.0),
                2
            ),
            (
                PadMounting::ThroughHole,
                PadOutline::Round,
                mm(1.6),
                mm(1.6),
                1
            ),
        ]
    );
    let types: Vec<_> = (above.mountings.iter())
        .map(|m| (m.mounting, m.count))
        .collect();
    let expected = [
        (PadMounting::SurfaceMount, 3),
        (PadMounting::ThroughHole, 1),
    ];
    assert_eq!(types, expected);
}

/// PV-STAT-23.4: a free-form pad has the size of its box.
#[test]
fn a_free_form_pad_has_the_size_of_its_box() {
    let mut b = board();
    let polygons = [rect(-1.0, 0.0, 2.0, 1.0), rect(0.0, -2.0, 1.0, 2.0)];
    let polygons = polygons.map(Polygon::simple).to_vec();
    b.pads
        .push(smd(5.0, 5.0, PadShape::Custom { polygons }, 0.1, 0.1));
    let side = top(&b);
    let row = (
        PadMounting::SurfaceMount,
        PadOutline::Custom,
        mm(2.0),
        mm(3.0),
        1,
    );
    assert_eq!(sizes(&side), [row]);
    close(side.area_mm2.unwrap().mean, 4.0);
}

/// PV-STAT-23.5: a function counts where the source states it. Silence is unknown and not none, and the pins of a
/// netlist are not test pads.
#[test]
fn only_a_stated_function_identifies_a_pad() {
    let mut b = board();
    for i in 0..3 {
        b.pads
            .push(smd(2.0 + f64::from(i), 2.0, PadShape::Circle, 0.4, 0.4));
    }
    b.test_points.push(TestPoint {
        position: at(2.0, 2.0),
        ..TestPoint::default()
    });
    let side = top(&b);
    assert_eq!((side.bga, side.thermal, side.test), (None, None, None));
    assert_eq!(side.function_unknown, 3);
    assert_eq!(code_count(&measure(&b), "pad-function"), Some(3));
    let record = |i, function| LandRecord {
        function: Some(function),
        ..LandRecord::new(Owner::Pad(i))
    };
    b.fabrication.lands = vec![record(0, LandFunction::Bga), record(1, LandFunction::Bga)];
    let side = top(&b);
    assert_eq!(
        (side.bga, side.test, side.function_unknown),
        (Some(2), None, 1)
    );
    b.fabrication.lands.push(record(2, LandFunction::Test));
    let side = top(&b);
    assert_eq!(
        (side.bga, side.thermal, side.test),
        (Some(2), Some(0), Some(1))
    );
    // The format has no word for two of them, but one is there all the same.
    b.fabrication.unstated = vec![LandFunction::Bga, LandFunction::Thermal];
    let side = top(&b);
    assert_eq!(
        (side.bga, side.thermal, side.test),
        (Some(2), None, Some(1))
    );
}

/// PV-STAT-23.6, 23.7: the area of a pad has its hole, and the exposed area does not, nor what the mask covers.
#[test]
fn exposed_copper_is_open_and_drilled() {
    let mut b = board();
    b.pads.push(Pad {
        mask_margin: Some(-mm(0.1)),
        ..smd(5.0, 5.0, PadShape::Rect, 1.0, 1.0)
    });
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        copper: Some(LayerSpan::THROUGH),
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..smd(10.0, 5.0, PadShape::Circle, 2.0, 2.0)
    });
    // Open copper that is no pad.
    b.graphics.push(area(rect(20.0, 5.0, 2.0, 2.0)));
    b.graphics.push(Graphic {
        layer: Layer::SolderMask(Side::Top),
        ..area(rect(20.0, 5.0, 2.0, 2.0))
    });
    let s = measure(&b);
    let above = s.sides[0].as_ref().unwrap();
    let area = above.area_mm2.as_ref().unwrap();
    close(area.min, 1.0);
    close(area.max, PI);
    close(above.exposed_mm2.unwrap(), 0.64 + PI * 0.75);
    let below = s.sides[1].as_ref().unwrap();
    assert_eq!((below.pads, below.exposed_mm2), (1, None));
    assert_eq!(code_count(&s, "no-mask"), Some(1));
}

/// PV-STAT-23.8, 23.9, 23.10: pitch and spacing among all pads and among those of one part, with their places.
#[test]
fn pitch_is_between_centres_and_spacing_between_edges() {
    let mut b = board();
    b.components = vec![Component::default(), Component::default()];
    for i in 0..4 {
        let x = 5.0 + 0.5 * f64::from(i);
        b.pads.push(part(smd(x, 5.0, PadShape::Rect, 0.3, 1.0), 0));
    }
    // Another part, 0.45 mm above the last pad from edge to edge.
    b.pads
        .push(part(smd(6.5, 6.0, PadShape::Rect, 0.1, 0.1), 1));
    b.pads
        .push(part(smd(9.5, 6.0, PadShape::Rect, 0.1, 0.1), 1));
    // It belongs to no part.
    b.pads.push(smd(20.0, 5.0, PadShape::Circle, 1.0, 1.0));
    let side = top(&b);
    let any = &side.any;
    assert_eq!(any.measured, 7);
    let filed = [(0.5, 4), (1.0, 1), (2.54, 1), (5.0, 1)];
    assert_eq!(filled(&any.pitch_intervals_mm), filed);
    let least = any.least_pitch_um.as_ref().unwrap();
    close(least.value, 500.0);
    assert_eq!((least.from, least.to), (at(5.0, 5.0), at(5.5, 5.0)));
    assert_eq!(least.owners, [Owner::Pad(0), Owner::Pad(1)]);
    let least = any.least_spacing_um.as_ref().unwrap();
    close(least.value, 200.0);
    assert_eq!((least.from.x, least.to.x), (mm(5.15), mm(5.35)));
    // From a corner of the last pad of the second part to the disc.
    let far = 10_450.0_f64.hypot(950.0) - 500.0;
    assert!((any.spacing_um.as_ref().unwrap().max - far).abs() < 0.1);
    let same = side.same_component.unwrap();
    assert_eq!(same.measured, 6);
    assert_eq!(filled(&same.pitch_intervals_mm), [(0.5, 4), (2.54, 2)]);
    close(same.spacing_um.unwrap().max, 2900.0);
    assert_eq!(side.component_unknown, 1);
    assert_eq!(code_count(&measure(&b), "pad-component"), Some(1));
}

/// PV-STAT-23.9: the nearest edge can be on another pad than the nearest centre.
#[test]
fn spacing_finds_the_nearest_edge() {
    let mut b = board();
    b.pads.push(smd(5.0, 5.0, PadShape::Rect, 0.2, 0.2));
    b.pads.push(smd(5.0, 6.0, PadShape::Rect, 0.2, 0.2));
    b.pads.push(smd(10.2, 5.0, PadShape::Rect, 10.0, 0.4));
    let side = top(&b);
    let least = side.any.least_spacing_um.unwrap();
    close(least.value, 100.0);
    assert_eq!(least.owners, [Owner::Pad(0), Owner::Pad(2)]);
    close(side.any.pitch_um.unwrap().min, 1000.0);
}

/// PV-STAT-23.8: pads whose copper touches are one for pitch and spacing, also across others.
#[test]
fn touching_pads_have_no_pitch_among_them() {
    let mut b = board();
    b.pads.push(smd(5.0, 5.0, PadShape::Rect, 3.0, 3.0));
    b.pads.push(smd(5.5, 5.0, PadShape::Circle, 0.5, 0.5));
    // It shares an edge with the first.
    b.pads.push(smd(7.0, 5.0, PadShape::Rect, 1.0, 1.0));
    b.pads.push(smd(9.0, 5.0, PadShape::Rect, 1.0, 1.0));
    let side = top(&b);
    assert_eq!(side.touching, 3);
    let pitch = side.any.pitch_um.unwrap();
    close(pitch.min, 2000.0);
    close(side.any.spacing_um.unwrap().min, 1000.0);
}

fn flash(owner: usize, x: f64, function: Option<LandFunction>) -> LandRecord {
    LandRecord {
        function,
        flash: Some(Flash {
            position: at(x, 5.0),
            shape: Some(PadShape::Rect),
            size: Size::new(mm(1.0), mm(0.6)),
            rotation: 0.0,
        }),
        ..LandRecord::new(Owner::Graphic(owner))
    }
}

/// PV-STAT-23.1, 23.2, 23.3: the lands of a fabrication file have the type that its records and holes tell.
#[test]
fn recorded_lands_are_pads_as_far_as_the_source_tells() {
    let mut b = board();
    let functions = [
        Some(LandFunction::SurfaceMount),
        Some(LandFunction::Via),
        // Neither has a function: one has no hole, the others a plated, an unplated and a component hole.
        None,
        None,
        None,
        None,
        Some(LandFunction::Thermal),
    ];
    for (i, (function, x)) in functions
        .into_iter()
        .zip([2.0, 6.0, 10.0, 14.0, 18.0, 22.0, 26.0])
        .enumerate()
    {
        b.graphics.push(area(rect(x - 0.5, 4.7, 1.0, 0.6)));
        b.fabrication.lands.push(flash(i, x, function));
    }
    for (i, (x, plated)) in [(6.0, true), (14.0, true), (18.0, false), (22.0, true)]
        .into_iter()
        .enumerate()
    {
        b.holes.push(Hole {
            position: at(x, 5.0),
            drill: Drill {
                diameter: mm(0.3),
                plated,
                ..Drill::default()
            },
            ..Hole::default()
        });
        b.fabrication.holes.push(HoleRecord {
            plating: Evidence::Stated,
            function: (i == 3).then_some(HoleFunction::Component),
            ..HoleRecord::new(Owner::Hole(i))
        });
    }
    b.fabrication.lands[0].pin = Some(PinRef {
        designator: "U1".to_owned(),
        pad: "1".to_owned(),
    });
    let s = measure(&b);
    let side = s.sides[0].as_ref().unwrap();
    assert_eq!((side.pads, side.unidentified_lands), (5, 1));
    let row = |mounting, count| (mounting, PadOutline::Rectangle, mm(0.6), mm(1.0), count);
    assert_eq!(
        sizes(side),
        [
            row(PadMounting::SurfaceMount, 2),
            row(PadMounting::ThroughHole, 1),
            row(PadMounting::NonPlated, 1),
            row(PadMounting::Unknown, 1),
        ]
    );
    assert_eq!(
        (side.thermal, side.bga, side.function_unknown),
        (Some(1), None, 3)
    );
    assert_eq!(side.component_unknown, 4);
    let same = side.same_component.as_ref().unwrap();
    assert_eq!((same.measured, &same.pitch_um), (0, &None));
    assert_eq!(code_count(&s, "pad-or-via"), Some(1));
}

/// PV-STAT-23.4: a land that was drawn and not flashed has a size and no shape, and one described piece by piece is
/// free-form.
#[test]
fn a_drawn_land_has_no_known_shape() {
    let mut b = board();
    b.graphics.push(area(rect(2.0, 2.0, 1.0, 2.0)));
    b.graphics.push(area(rect(6.0, 2.0, 1.0, 0.6)));
    let mut pieces = flash(1, 6.0, None);
    pieces.flash.as_mut().unwrap().shape = None;
    b.fabrication.lands = vec![LandRecord::new(Owner::Graphic(0)), pieces];
    let rows = sizes(&top(&b));
    let row = |outline, width, length| (PadMounting::Unknown, outline, width, length, 1);
    assert_eq!(
        rows,
        [
            row(PadOutline::Custom, mm(0.6), mm(1.0)),
            row(PadOutline::Unknown, mm(1.0), mm(2.0)),
        ]
    );
}

/// PV-STAT-23.1, 23.11: artwork without records has unknown pads and not none, and an empty board has none.
#[test]
fn artwork_without_records_has_unknown_pads() {
    let mut b = board();
    b.layers = vec![LayerInfo::new(TOP, "F.Cu")];
    let none = top(&b);
    assert_eq!((none.pads, none.bga, none.area_mm2), (0, Some(0), None));
    assert_eq!((none.any.measured, none.same_component), (0, None));
    b.graphics.push(area(rect(2.0, 2.0, 1.0, 1.0)));
    let s = measure(&b);
    assert_eq!(s.sides[0], None);
    assert_eq!(s.sides[1].as_ref().unwrap().pads, 0);
    assert_eq!(code_count(&s, "no-pads-identified"), Some(1));
}

/// PV-STAT-23.5, 23.11: lands on one side say nothing of artwork on the other, and a land that can be a pad can have any
/// function.
#[test]
fn a_side_that_is_only_drawn_has_unknown_pads() {
    let mut b = board();
    b.graphics.push(area(rect(1.5, 4.7, 1.0, 0.6)));
    b.fabrication.lands = vec![flash(0, 2.0, Some(LandFunction::SurfaceMount))];
    b.graphics.push(Graphic {
        layer: Layer::BOTTOM_COPPER,
        ..area(rect(2.0, 2.0, 1.0, 1.0))
    });
    let s = measure(&b);
    assert_eq!(s.sides[0].as_ref().map(|p| p.pads), Some(1));
    assert_eq!(s.sides[1], None);
    assert_eq!(code_count(&s, "no-pads-identified"), Some(1));

    b.graphics.push(area(rect(5.5, 4.7, 1.0, 0.6)));
    b.fabrication.lands.push(flash(2, 6.0, None));
    assert_eq!(top(&b).function_unknown, 1);
    b.holes.push(Hole {
        position: at(6.0, 5.0),
        drill: Drill {
            diameter: mm(0.3),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    let side = top(&b);
    assert_eq!((side.unidentified_lands, side.function_unknown), (1, 0));
    assert_eq!((side.bga, side.thermal, side.test), (None, None, None));
    // A pad object makes it a design, which has no other pads than these.
    b.pads.push(smd(9.0, 5.0, PadShape::Rect, 1.0, 1.0));
    assert_eq!(measure(&b).sides[1].as_ref().map(|p| p.pads), Some(0));
}

/// PV-STAT-23.8, 23.9: pads in one column with one very long pad beside them have the pitch and spacing that a look at
/// every pair gives.
#[test]
fn a_column_of_pads_has_its_pitch() {
    let mut b = board();
    let place = |i: u32| 0.5 * f64::from(i) + if i.is_multiple_of(3) { 0.05 } else { 0.0 };
    for i in 0..2_000 {
        b.pads.push(smd(5.0, place(i), PadShape::Rect, 0.3, 0.3));
    }
    b.pads.push(smd(5.0, -1.0, PadShape::Rect, 900.0, 0.4));
    let side = top(&b);
    let pitch = side.any.pitch_um.unwrap();
    let spacing = side.any.spacing_um.unwrap();
    assert_eq!((side.any.measured, pitch.count), (2_001, 2_001));
    close(pitch.min, 450.0);
    close(pitch.max, 1_050.0);
    close(spacing.min, 150.0);
    close(spacing.max, 700.0);
    let least = side.any.least_pitch_um.unwrap();
    assert_eq!(least.owners, [Owner::Pad(0), Owner::Pad(1)]);
}

/// PV-STAT-23.1: pads without a size, a place in the list or a proper angle are left out or measured as they are.
#[test]
fn odd_pads_do_no_harm() {
    let mut b = Board::default();
    b.pads.push(Pad::default());
    b.pads.push(Pad {
        rotation: f64::NAN,
        component: Some(99),
        ..smd(1.0, 1.0, PadShape::Rect, 1.0, 1.0)
    });
    b.fabrication.lands.push(LandRecord::new(Owner::Graphic(5)));
    b.fabrication.lands.push(LandRecord::new(Owner::Pad(9)));
    let side = top(&b);
    assert_eq!((side.pads, side.any.measured), (1, 0));
    close(side.area_mm2.unwrap().mean, 1.0);
}

/// PV-STAT-23.12: the statistics are saved and read back as JSON.
#[cfg(feature = "serde")]
#[test]
fn pads_are_saved_as_json() {
    let mut b = board();
    b.pads.push(smd(5.0, 5.0, PadShape::Rect, 0.2, 0.2));
    b.pads.push(smd(5.0, 6.0, PadShape::Rect, 0.2, 0.2));
    let s = measure(&b);
    let text = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<PadStatistics>(&text).unwrap(), s);
}
