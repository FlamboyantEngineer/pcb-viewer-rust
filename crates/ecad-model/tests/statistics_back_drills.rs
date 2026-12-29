//! Back drilled holes of boards small enough to work out by hand (`specs/STATISTICS-DRILLING.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{Drill, Hole, Pad, PadShape, StackRegion, Via, ViaProtection};
use ecad_model::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::statistics::drilling::DrillingStatistics;
use ecad_model::statistics::mass::{InterconnectKind, MassStatistics};
use ecad_model::statistics::{
    Completeness, DetailOptions, Measurements, MinimumState, Provenance, StatisticsOptions,
};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

/// The area of a circle for each square millimetre of its diameter.
const DISC: f64 = PI / 4.0;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn span(from: Layer, to: Layer) -> LayerSpan {
    LayerSpan { from, to }
}

/// Foils of 0.05 mm with these dielectrics between them, on a board of 20 mm by 10 mm that copper covers on every layer.
fn board(between: &[f64]) -> Board {
    let count = u8::try_from(between.len() + 1).unwrap();
    let mut b = Board {
        outlines: vec![Contour::rect(at(0.0, 0.0), at(20.0, 10.0))],
        ..Board::new(count)
    };
    let entry = |layer, material, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    for (i, layer) in b.copper_layers().into_iter().enumerate() {
        b.stackup
            .push(entry(Some(layer), StackMaterial::Copper, 0.05));
        if let Some(&thickness) = between.get(i) {
            b.stackup
                .push(entry(None, StackMaterial::Dielectric, thickness));
        }
        b.pads.push(land(10.0, 5.0, 20.0, 10.0, layer));
    }
    b.plating.hole_wall = Some(mm(0.025));
    b
}

fn land(x: f64, y: f64, w: f64, h: f64, layer: Layer) -> Pad {
    Pad {
        position: at(x, y),
        shape: PadShape::Rect,
        size: Size::new(mm(w), mm(h)),
        copper: Some(span(layer, layer)),
        ..Pad::default()
    }
}

fn via(x: f64) -> Via {
    Via::new(at(x, 5.0), mm(0.5), mm(0.3))
}

fn drill(x: f64, diameter: f64, layers: LayerSpan) -> Hole {
    Hole {
        position: at(x, 5.0),
        drill: Drill {
            diameter: mm(diameter),
            ..Drill::default()
        },
        span: Some(layers),
        ..Hole::default()
    }
}

/// 1.60 mm, with the lower face of the inner layer 1.00 mm from the bottom, and a via that is drilled from there.
fn from_below() -> Board {
    let mut b = board(&[0.5, 0.95]);
    b.vias.push(via(5.0));
    b.holes.push(drill(5.0, 0.6, span(BOTTOM, BOTTOM)));
    b
}

/// A record that calls a hole of the board a back drill of known size and layers.
fn named(hole: usize) -> HoleRecord {
    HoleRecord {
        function: Some(HoleFunction::BackDrill),
        plating: Evidence::Stated,
        span: Evidence::Stated,
        basis: DiameterBasis::Finished,
        ..HoleRecord::new(Owner::Hole(hole))
    }
}

fn drilling(b: &Board) -> DrillingStatistics {
    let measured = Measurements::new(b, &StatisticsOptions::default());
    measured.drilling(&DetailOptions::default())
}

fn mass(b: &Board) -> MassStatistics {
    let measured = Measurements::new(b, &StatisticsOptions::default());
    measured.mass(&DetailOptions::default())
}

#[track_caller]
fn close(value: impl Into<Option<f64>>, expected: f64) {
    let value = value.into().expect("a value");
    assert!((value - expected).abs() < 1e-6, "{value} is not {expected}");
}

fn has_note(s: &DrillingStatistics, code: &str) -> bool {
    let code = format!("model.statistics.{code}");
    s.notes.iter().any(|n| n.code == code)
}

/// What is solid and what is open fill the board, so nothing is missing and nothing counts twice.
#[track_caller]
fn fills_the_board(b: &Board, thickness: f64) {
    let (solid, open) = (mass(b).volume_mm3, drilling(b).void_mm3);
    let whole = solid.expect("a volume") + open.expect("a room");
    // Circles are polygons in the mass.
    assert!((whole - 200.0 * thickness).abs() < 5e-3, "{whole}");
}

/// PV-STAT-13.12, 13.20: 0.30 mm through 1.60 mm, opened to 0.60 mm over 1.00 mm from the bottom.
#[test]
fn a_back_drill_leaves_a_shorter_barrel() {
    let b = from_below();
    let s = drilling(&b);
    let all = &s.back_drilled;
    let h = &all.holes[0];
    assert_eq!(h.hole, Some(Owner::Via(0)));
    assert_eq!(h.drills, [vec![], vec![Owner::Hole(0)]]);
    assert_eq!(h.barrel, Some(span(TOP, Layer::Copper(1))));
    close(h.barrel_mm, 0.6);
    close(h.plated_wall_mm2, PI * 0.3 * 0.6);
    assert_eq!(h.enlarged_depth_mm[0], Some(0.0));
    close(h.enlarged_depth_mm[1], 1.0);
    close(h.least_depth_mm[1], 0.05);
    assert_eq!(h.depth_basis, Provenance::Inferred);
    close(h.enlarged_wall_mm2, PI * 0.6);
    assert_eq!(h.opening_width_mm, [Some(0.3), Some(0.6)]);
    let void = DISC * (0.09 * 0.6 + 0.36);
    close(h.void_mm3, void);
    // The totals have each part once.
    close(s.void_mm3, void);
    close(s.plated_wall_mm2, PI * 0.3 * 0.6);
    close(s.unplated_wall_mm2, PI * 0.6);
    close(all.void_mm3, void);
    close(all.barrel_mm, 0.6);
    assert_eq!((all.unknown, s.back_drills, s.rows.len()), (0, 1, 2));
    // The copper has the same barrel. Of its 0.60 mm the foils take 0.10 mm.
    let m = mass(&b);
    let wall = &m.interconnects[0];
    assert_eq!(wall.kind, InterconnectKind::ThroughVia);
    let ring = DISC * (0.35 * 0.35 - 0.09);
    assert!((wall.volume_mm3.unwrap() - ring * 0.5).abs() < 1e-5);
    fills_the_board(&b, 1.6);
}

/// PV-STAT-13.12: a back drill that a file rounds 3 µm apart is over its hole, and one 4 µm apart is not.
#[test]
fn a_back_drill_may_be_rounded_apart() {
    let mut b = from_below();
    let exact = drilling(&b);
    let walls = mass(&b).interconnects;
    b.holes[0].position.x += 3_000;
    let near = drilling(&b);
    assert_eq!(near.back_drilled.unmatched, []);
    let barrel = |s: &DrillingStatistics| s.back_drilled.holes[0].barrel;
    assert_eq!(barrel(&near), barrel(&exact));
    assert_eq!((near.back_drills, near.void_mm3), (1, exact.void_mm3));
    assert_eq!(near.plated_wall_mm2, exact.plated_wall_mm2);
    assert_eq!(mass(&b).interconnects, walls);
    b.holes[0].position.x += 1_000;
    assert_eq!(drilling(&b).back_drills, 0);
}

/// PV-STAT-13.20: a drill enters from the top as well, and from both sides.
#[test]
fn back_drills_enter_from_either_side() {
    let mut b = board(&[0.95, 0.5]);
    b.vias.push(via(5.0));
    b.holes.push(drill(5.0, 0.6, span(TOP, TOP)));
    let s = drilling(&b);
    let h = &s.back_drilled.holes[0];
    assert_eq!(h.drills, [vec![Owner::Hole(0)], vec![]]);
    assert_eq!(h.opening_width_mm, [Some(0.6), Some(0.3)]);
    close(h.enlarged_depth_mm[0], 1.0);
    close(h.barrel_mm, 0.6);
    fills_the_board(&b, 1.6);

    // 0.35 mm from the top, 0.45 mm from the bottom, and 0.80 mm between.
    let mut b = board(&[0.3, 0.7, 0.4]);
    b.vias.push(via(5.0));
    b.holes.push(drill(5.0, 0.6, span(TOP, TOP)));
    b.holes.push(drill(5.0, 0.7, span(BOTTOM, BOTTOM)));
    let s = drilling(&b);
    let h = &s.back_drilled.holes[0];
    assert_eq!(h.drills, [vec![Owner::Hole(0)], vec![Owner::Hole(1)]]);
    assert_eq!(h.opening_width_mm, [Some(0.6), Some(0.7)]);
    close(h.enlarged_depth_mm[0], 0.35);
    close(h.enlarged_depth_mm[1], 0.45);
    close(h.barrel_mm, 0.8);
    close(h.enlarged_wall_mm2, PI * (0.6 * 0.35 + 0.7 * 0.45));
    let wide = 0.36 * 0.35 + 0.49 * 0.45;
    close(s.void_mm3, DISC * (0.09 * 0.8 + wide));
    fills_the_board(&b, 1.6);
    let mut turned = b.clone();
    turned.holes.reverse();
    let other = drilling(&turned);
    assert_eq!(other.void_mm3, s.void_mm3);
    assert_eq!(
        other.back_drilled.holes[0].opening_width_mm,
        h.opening_width_mm
    );
}

/// PV-STAT-13.20: two drills of one side make a step, and each depth has the wider of them.
#[test]
fn a_stepped_back_drill_counts_each_depth_once() {
    let mut b = board(&[0.3, 0.7, 0.4]);
    b.vias.push(via(5.0));
    b.holes.push(drill(5.0, 0.8, span(BOTTOM, BOTTOM)));
    b.holes
        .push(drill(5.0, 0.6, span(Layer::Copper(2), BOTTOM)));
    let s = drilling(&b);
    let h = &s.back_drilled.holes[0];
    close(h.barrel_mm, 0.4);
    close(h.enlarged_depth_mm[1], 1.2);
    assert_eq!(h.opening_width_mm[1], Some(0.8));
    close(h.void_mm3, DISC * (0.09 * 0.4 + 0.64 * 0.45 + 0.36 * 0.75));
    fills_the_board(&b, 1.6);
}

/// PV-STAT-13.20: a drill over two stacked holes makes one opening. The source names it, for it has the layers of one.
#[test]
fn a_drill_over_stacked_holes_counts_once() {
    let mut b = board(&[0.3, 0.7, 0.4]);
    b.vias = vec![
        Via {
            span: span(Layer::Copper(2), BOTTOM),
            ..via(5.0)
        },
        Via {
            span: span(TOP, Layer::Copper(2)),
            ..via(5.0)
        },
    ];
    b.holes
        .push(drill(5.0, 0.6, span(Layer::Copper(2), BOTTOM)));
    b.fabrication.holes = vec![named(0)];
    let s = drilling(&b);
    let [lower, upper] = [0, 1].map(|i| &s.back_drilled.holes[i]);
    assert_eq!((lower.barrel, lower.barrel_mm), (None, Some(0.0)));
    assert_eq!(lower.void_mm3, Some(0.0));
    close(upper.barrel_mm, 0.4);
    close(s.void_mm3, DISC * (0.09 * 0.4 + 0.36 * 1.2));
    fills_the_board(&b, 1.6);
}

/// PV-STAT-13.21: what the source leaves open stays unknown, with a note, and is not that before back drilling.
#[test]
fn missing_evidence_leaves_the_barrel_unknown() {
    let unknown = |b: &Board| {
        let s = drilling(b);
        let h = &s.back_drilled.holes[0];
        assert_eq!(
            (h.barrel_mm, h.void_mm3, h.plated_wall_mm2),
            (None, None, None)
        );
        assert_eq!(h.depth_basis, Provenance::Unavailable);
        assert_eq!((s.void_mm3, s.plated_wall_mm2), (None, None));
        assert!(has_note(&s, "back-drill-depth"));
        s
    };
    // The thickness of the whole board does not say where the inner layer is.
    let mut b = from_below();
    b.stackup.clear();
    b.fabrication.thickness = Some(mm(1.6));
    let s = unknown(&b);
    // The sizes and the owners are known all the same.
    let h = &s.back_drilled.holes[0];
    assert_eq!(h.opening_width_mm, [Some(0.3), Some(0.6)]);
    assert_eq!(h.drills[1], [Owner::Hole(0)]);

    let mut b = from_below();
    b.fabrication.assumed_layers = vec![3];
    let s = drilling(&b);
    let h = &s.back_drilled.holes[0];
    close(h.barrel_mm, 0.6);
    assert_eq!((h.enlarged_depth_mm[1], h.void_mm3), (None, None));

    // The layers of the drill are a guess of the reader.
    let mut b = from_below();
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::BackDrill),
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let s = unknown(&b);
    assert_eq!(s.back_drilled.holes[0].drills, [vec![], vec![]]);
    assert_eq!(mass(&b).interconnects[0].volume_mm3, None);

    // The size of the via is that of an unknown tool. The wider opening is known.
    let mut b = from_below();
    b.fabrication.holes = vec![HoleRecord::new(Owner::Via(0))];
    let s = drilling(&b);
    let h = &s.back_drilled.holes[0];
    close(h.barrel_mm, 0.6);
    close(h.enlarged_wall_mm2, PI * 0.6);
    assert_eq!((h.plated_wall_mm2, h.void_mm3), (None, None));
    assert_eq!(h.opening_width_mm, [None, Some(0.6)]);
}

/// PV-STAT-13.21: a back drill over nothing is listed and in no total.
#[test]
fn a_back_drill_needs_a_hole_under_it() {
    let mut b = from_below();
    b.vias.clear();
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::BackDrill),
        plating: Evidence::Stated,
        span: Evidence::Stated,
        basis: DiameterBasis::Finished,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let s = drilling(&b);
    assert_eq!(s.back_drilled.unmatched, [Owner::Hole(0)]);
    assert_eq!((s.back_drilled.holes.len(), s.void_mm3), (0, Some(0.0)));
    assert!(has_note(&s, "back-drill-hole"));
}

/// PV-STAT-13.22: clearances of the wider opening, on its own layers and in its own depth.
#[test]
fn clearances_start_at_the_wider_opening() {
    let mut b = from_below();
    // The planes give way to one strip on each layer. That of the inner layer is out of the reach of the drill.
    b.pads = vec![
        land(5.4, 5.0, 0.2, 2.0, Layer::Copper(1)),
        land(6.0, 5.0, 0.4, 2.0, BOTTOM),
    ];
    b.vias.push(via(7.0));
    // It ends above the depth of the drill.
    b.vias.push(Via {
        span: span(TOP, Layer::Copper(1)),
        ..Via::new(at(5.0, 5.8), mm(0.5), mm(0.3))
    });
    let near = |b: &Board| {
        let h = drilling(b).back_drilled.holes.remove(0);
        [
            h.copper_clearance_um,
            h.hole_clearance_um,
            h.edge_clearance_um,
        ]
    };
    let [copper, hole, edge] = near(&b).map(|l| l.expect("a distance"));
    let is_near = |a: f64, b: f64| assert!((a - b).abs() < 2.0, "{a} is not {b}");
    is_near(copper.value, 500.0);
    assert_eq!(
        (copper.layer, copper.owners),
        (Some(BOTTOM), vec![Owner::Hole(0)])
    );
    is_near(hole.value, 2000.0 - 300.0 - 150.0);
    assert_eq!(hole.owners, [Owner::Hole(0), Owner::Via(1)]);
    is_near(edge.value, 5000.0 - 300.0);
    // The rest of a land that is wider than the drill touches it, whether or not holes are taken out of the areas.
    let b = from_below();
    for subtract_holes in [true, false] {
        let options = StatisticsOptions {
            subtract_holes,
            ..StatisticsOptions::default()
        };
        let measured = Measurements::new(&b, &options);
        let s = measured.drilling(&DetailOptions::default());
        let found = s.back_drilled.copper_clearance_um.expect("a distance");
        assert_eq!(found.value, 0.0);
        assert_eq!(s.back_drilled.hole_clearance_um, None);
    }
}

/// PV-STAT-16.10, 21.13: the fill of a back drilled via ends where its barrel does.
#[test]
fn a_filled_barrel_ends_at_the_back_drill() {
    let mut b = from_below();
    b.plating.cap = Some(mm(0.05));
    b.vias[0].protection = ViaProtection {
        filled: true,
        capped: true,
        ..ViaProtection::default()
    };
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let s = measured.protection(&DetailOptions::default());
    let area = DISC * 0.09;
    close(s.capacity_mm3, area * 0.6);
    close(s.cap_mm3, area * 0.05);
    close(s.fill_mm3, area * 0.55);
    // Only the wider opening is left open.
    let whole = mass(&b).volume_mm3.expect("a volume") + DISC * 0.36;
    assert!((whole - 320.0).abs() < 5e-3, "{whole}");
}

/// PV-STAT-6.1, 13.20: the figures are saved and read back, and older ones are read without them.
#[cfg(feature = "serde")]
#[test]
fn back_drills_are_saved_as_json() {
    let s = drilling(&from_below());
    let mut json = serde_json::to_value(&s).unwrap();
    let read: DrillingStatistics = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(read, s);
    json.as_object_mut().unwrap().remove("back_drilled");
    let read: DrillingStatistics = serde_json::from_value(json).unwrap();
    assert_eq!(read.back_drilled.holes, []);
}

fn tally(c: Completeness) -> (MinimumState, usize, usize, usize) {
    (c.state, c.measured, c.beyond_reach, c.unknown)
}

/// PV-STAT-7.10, 13.22: a clearance beyond the reach is told apart from one of nothing.
#[test]
fn clearances_of_back_drills_say_what_they_are_worth() {
    let mut b = from_below();
    b.pads = vec![land(18.0, 5.0, 1.0, 2.0, BOTTOM)];
    b.vias.push(via(15.0));
    let of = |b: &Board, reach: f64| {
        let mut options = DetailOptions::default();
        options.reach_mm = reach;
        let measured = Measurements::new(b, &StatisticsOptions::default());
        let mut all = measured.drilling(&options).back_drilled;
        let hole = all.holes.remove(0);
        let worth = [
            hole.copper_completeness,
            hole.hole_completeness,
            hole.edge_completeness,
        ];
        let whole = [
            all.copper_completeness,
            all.hole_completeness,
            all.edge_completeness,
        ];
        assert_eq!(worth, whole);
        assert!(worth.iter().all(|w| w.reach_mm == Some(reach)));
        worth.map(tally)
    };
    let beyond = (MinimumState::LowerBound, 0, 1, 0);
    let exact = (MinimumState::Exact, 1, 0, 0);
    assert_eq!(of(&b, 2.0), [beyond; 3]);
    assert_eq!(of(&b, 5.0), [beyond, beyond, exact]);
    assert_eq!(of(&b, 15.0), [exact; 3]);
    b.vias.pop();
    b.pads.clear();
    b.outlines.clear();
    let nothing = (MinimumState::NoPair, 0, 0, 0);
    let missing = (MinimumState::MissingGeometry, 0, 0, 1);
    assert_eq!(of(&b, 5.0), [nothing, nothing, missing]);
    // Layers that nobody knows give no distance at all.
    let mut b = from_below();
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::BackDrill),
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    }];
    assert_eq!(of(&b, 5.0), [missing; 3]);
}

/// PV-STAT-13.22: the other hole counts with its finished opening, and the basis of that is told.
#[test]
fn the_other_hole_counts_with_its_finished_opening() {
    let mut b = from_below();
    b.vias.push(via(7.0));
    let with = |basis| {
        let mut b = b.clone();
        b.fabrication.holes = vec![HoleRecord {
            plating: Evidence::Stated,
            span: Evidence::Stated,
            basis,
            ..HoleRecord::new(Owner::Via(1))
        }];
        let s = drilling(&b).back_drilled;
        let value = s.hole_clearance_um.map(|l| l.value.round());
        assert_eq!(s.hole_clearance_basis, s.holes[0].hole_clearance_basis);
        (value, s.hole_clearance_basis, tally(s.hole_completeness))
    };
    let exact = (MinimumState::Exact, 1, 0, 0);
    for (basis, value) in [
        (DiameterBasis::Finished, 1550.0),
        // The copper of 25 µm lies inside the tool.
        (DiameterBasis::Drilled, 1575.0),
    ] {
        assert_eq!(with(basis), (Some(value), Some(basis), exact));
    }
    let unknown = (MinimumState::MissingGeometry, 0, 0, 1);
    assert_eq!(with(DiameterBasis::Unspecified), (None, None, unknown));
}

/// PV-STAT-13.23: a wider unplated hole through the whole board leaves nothing of a shorter plated one, and is no back
/// drill.
#[test]
fn a_wider_hole_through_the_board_leaves_no_barrel() {
    let mut b = from_below();
    b.vias[0].span = span(TOP, Layer::Copper(1));
    b.holes[0].span = None;
    let s = drilling(&b);
    assert_eq!((s.back_drills, s.round), (0, 2));
    let hole = &s.back_drilled.holes[0];
    assert_eq!((hole.barrel_mm, hole.void_mm3), (Some(0.0), Some(0.0)));
    assert_eq!(s.plated_wall_mm2, Some(0.0));
    close(mass(&b).interconnects[0].volume_mm3, 0.0);
    fills_the_board(&b, 1.6);
}

/// PV-STAT-13.23: the usual plating that a reader puts in the model changes nothing of a named back drill, nor of a wider
/// hole of unknown plating.
#[test]
fn the_usual_plating_is_no_evidence() {
    for function in [Some(HoleFunction::BackDrill), None] {
        let of = |usual| {
            let mut b = from_below();
            b.holes[0].drill.plated = usual;
            b.fabrication.holes = vec![HoleRecord {
                function,
                plating: Evidence::Unknown,
                ..named(0)
            }];
            (drilling(&b), mass(&b).interconnects)
        };
        let (s, copper) = of(true);
        assert_eq!((&s, &copper), (&of(false).0, &of(false).1));
        assert_eq!((s.back_drills, s.back_drilled.unmatched.len()), (1, 0));
        close(s.plated_wall_mm2, PI * 0.3 * 0.6);
        close(s.void_mm3, DISC * (0.09 * 0.6 + 0.36));
        let is_named = function.is_some();
        let hole = &s.back_drilled.holes[0];
        assert_eq!(hole.enlarged_wall_mm2.is_some(), is_named);
        let basis = [Provenance::Assumed, Provenance::Inferred][usize::from(is_named)];
        assert_eq!(hole.depth_basis, basis);
    }
}

/// PV-STAT-13.21, 13.22: two sizes of one back drill leave its opening, its room and its distances unknown.
#[test]
fn a_back_drill_of_two_sizes_has_no_known_opening() {
    let mut b = from_below();
    b.holes.push(drill(5.0, 0.8, span(BOTTOM, BOTTOM)));
    b.fabrication.holes = vec![named(0), named(1)];
    let s = drilling(&b).back_drilled;
    let h = &s.holes[0];
    assert_eq!(h.opening_width_mm, [Some(0.3), None]);
    assert_eq!(
        (h.void_mm3, h.enlarged_wall_mm2, s.unknown),
        (None, None, 1)
    );
    assert_eq!(
        (h.edge_clearance_um.clone(), h.edge_completeness.unknown),
        (None, 1)
    );
    // The barrel does not depend on it.
    close(h.barrel_mm, 0.6);
}

/// PV-STAT-13.20: what a back drill and a wider hole through the board have in common counts once.
#[test]
fn a_drill_in_a_wider_hole_adds_nothing() {
    let mut b = from_below();
    b.vias[0].span = span(Layer::Copper(1), BOTTOM);
    b.holes.push(drill(5.0, 0.8, LayerSpan::THROUGH));
    let s = drilling(&b);
    assert_eq!((s.back_drills, s.round), (1, 2));
    close(s.void_mm3, DISC * 0.64 * 1.6);
    close(s.unplated_wall_mm2, PI * 0.8 * 1.6);
    assert_eq!(s.back_drilled.enlarged_wall_mm2, Some(0.0));
    fills_the_board(&b, 1.6);
    // A narrower one takes a part of it.
    b.holes[1].drill.diameter = mm(0.5);
    close(drilling(&b).void_mm3, DISC * (0.25 * 0.6 + 0.36));
}

/// PV-STAT-13.12, 8.9: a slot is over the round holes at its centre, also where files round these apart.
#[test]
fn a_slot_is_over_every_hole_at_its_centre() {
    let mut b = board(&[0.5, 0.95]);
    let blind = |x, from, to| Via {
        span: span(from, to),
        ..via(x)
    };
    b.vias = vec![
        blind(5.002, TOP, Layer::Copper(1)),
        blind(5.0, Layer::Copper(1), BOTTOM),
    ];
    let mut slot = drill(5.0, 0.6, span(BOTTOM, BOTTOM));
    slot.drill.slot_length = Some(mm(2.0));
    b.holes.push(slot);
    let of = |b: &Board| {
        let s = drilling(b);
        (s.back_drills, s.slots, s.plated_wall_mm2, s.void_mm3)
    };
    let found = of(&b);
    b.vias.reverse();
    assert_eq!(of(&b), found);
    assert_eq!((found.0, found.1), (1, 0));
    // 0.60 mm of the upper via and the foil that is left of the lower one.
    close(found.2, PI * 0.3 * 0.65);
}

/// PV-STAT-13.6: a hole in one copper layer has the thickness of it, also in an area with a stack of its own.
#[test]
fn an_area_with_the_stack_of_the_board_changes_nothing() {
    let mut b = from_below();
    b.holes[0].span = Some(span(Layer::Copper(1), BOTTOM));
    let all = drilling(&b).back_drilled.holes;
    close(all[0].barrel_mm, 0.05);
    b.stack_regions.push(StackRegion {
        name: "all".to_owned(),
        stack_name: "all".to_owned(),
        is_flex: false,
        polygon: Polygon::simple(b.outlines[0].clone()),
        layers: b.stackup.clone(),
        materials: Vec::new(),
        top: mm(0.8),
        bottom: -mm(0.8),
    });
    assert_eq!(drilling(&b).back_drilled.holes, all);
}

/// PV-STAT-13.9: 0 of a via that is drilled away says nothing of the room and the walls of a hole of unknown depth.
#[test]
fn nothing_beside_the_unknown_is_unknown() {
    let mut b = from_below();
    b.stackup.clear();
    b.vias[0].span = span(TOP, Layer::Copper(1));
    b.holes[0].span = None;
    let s = drilling(&b);
    assert_eq!(s.back_drilled.void_mm3, Some(0.0));
    assert_eq!((s.void_mm3, s.unplated_wall_mm2), (None, None));
    assert_eq!(s.plated_wall_mm2, Some(0.0));
}

/// A board of four layers, 1.1 mm thick, whose layers join only by its holes at 5 mm.
fn four_layers() -> Board {
    board(&[0.3, 0.3, 0.3])
}

fn known(index: usize, plating: Evidence, span: Evidence) -> HoleRecord {
    HoleRecord {
        plating,
        span,
        basis: DiameterBasis::Finished,
        ..HoleRecord::new(Owner::Hole(index))
    }
}

/// PV-STAT-3.4: an unplated drill on some layers is not the plated hole of unknown layers at its place.
#[test]
fn a_part_drill_is_no_hole_of_unknown_layers() {
    let mut b = four_layers();
    let mut plated = drill(5.0, 0.3, LayerSpan::THROUGH);
    plated.drill.plated = true;
    plated.span = None;
    b.holes = vec![plated, drill(5.0, 0.6, span(BOTTOM, BOTTOM))];
    b.fabrication.holes = vec![
        known(0, Evidence::Stated, Evidence::Unknown),
        known(1, Evidence::Stated, Evidence::Stated),
    ];
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let d = measured.drilling(&DetailOptions::default());
    assert_eq!((d.round, d.back_drills, d.unknown_plating), (1, 1, 0));
    let n = measured.networks(&DetailOptions::default());
    assert_eq!(
        (n.anonymous.networks, n.possible_anonymous.networks),
        (4, 2)
    );
}

/// PV-STAT-22.9: a drill that takes the layers in the middle leaves two parts that join nothing.
#[test]
fn a_barrel_cut_in_two_joins_nothing() {
    let mut b = four_layers();
    b.vias.push(via(5.0));
    b.holes
        .push(drill(5.0, 0.6, span(Layer::Copper(1), Layer::Copper(2))));
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let n = measured.networks(&DetailOptions::default());
    assert_eq!(n.anonymous.networks, 4);
}

/// PV-STAT-13.20: a drill through a whole hole and a wider one from one side share their room.
#[test]
fn two_drills_share_their_room() {
    let mut b = four_layers();
    b.vias.push(Via {
        span: span(Layer::Copper(2), BOTTOM),
        ..via(5.0)
    });
    b.holes = vec![
        drill(5.0, 0.6, LayerSpan::THROUGH),
        drill(5.0, 0.8, span(BOTTOM, BOTTOM)),
    ];
    for i in 0..2 {
        b.fabrication.holes.push(HoleRecord {
            function: Some(HoleFunction::BackDrill),
            ..known(i, Evidence::Stated, Evidence::Stated)
        });
    }
    // The wider one takes the foil and the laminate below the third layer.
    let room = DISC * (0.36 * 1.1 + (0.64 - 0.36) * 0.35);
    close(drilling(&b).void_mm3.unwrap(), room);
}

/// PV-STAT-13.24, 16.11: a barrel that is known says how, also where the depth of the drill is not, and alike in all groups.
#[test]
fn a_known_barrel_says_how_it_is_known() {
    let measure = |b: &Board| {
        let measured = Measurements::new(b, &StatisticsOptions::default());
        let options = DetailOptions::default();
        let (d, p) = (measured.drilling(&options), measured.protection(&options));
        assert_eq!(d.back_drilled.holes[0].depth_basis, p.depth_provenance);
        p.depth_provenance
    };
    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    let mut b = board(&[0.3, 0.3, 0.0]);
    b.vias.push(Via {
        protection: filled,
        ..via(5.0)
    });
    b.holes
        .push(drill(5.0, 0.6, span(Layer::Copper(2), BOTTOM)));
    assert_eq!(measure(&b), Provenance::Inferred);
    let mut b = four_layers();
    let mut plated = drill(5.0, 0.3, LayerSpan::THROUGH);
    plated.drill.plated = true;
    plated.protection = filled;
    b.holes = vec![plated, drill(5.0, 0.6, span(BOTTOM, BOTTOM))];
    b.fabrication.holes = vec![
        known(0, Evidence::Unknown, Evidence::Stated),
        known(1, Evidence::Stated, Evidence::Stated),
    ];
    assert_eq!(measure(&b), Provenance::Assumed);
}
