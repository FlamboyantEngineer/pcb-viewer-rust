//! Holes, slots and vias of boards small enough to work out by hand (`specs/STATISTICS-DRILLING.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{Drill, Hole, Pad, PadKind, StackRegion, Via, ViaProtection};
use ecad_model::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::stackup::{ViaKind, ViaSpan};
use ecad_model::statistics::drilling::DrillingStatistics;
use ecad_model::statistics::{DetailOptions, Measurements, StatisticsOptions};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn board(copper: u8) -> Board {
    Board {
        outlines: vec![Contour::rect(at(0.0, 0.0), at(20.0, 10.0))],
        ..Board::new(copper)
    }
}

fn drilling(board: &Board) -> DrillingStatistics {
    let measured = Measurements::new(board, &StatisticsOptions::default());
    measured.drilling(&DetailOptions::default())
}

fn span(from: Layer, to: Layer) -> LayerSpan {
    LayerSpan { from, to }
}

fn hole(x: f64, y: f64, diameter: f64, plated: bool) -> Hole {
    Hole {
        position: at(x, y),
        drill: Drill {
            diameter: mm(diameter),
            plated,
            ..Drill::default()
        },
        ..Hole::default()
    }
}

/// An unplated slot, turned by `rotation` degrees.
fn slot(x: f64, y: f64, width: f64, length: f64, rotation: f64) -> Hole {
    let mut slot = hole(x, y, width, false);
    slot.drill.slot_length = Some(mm(length));
    slot.drill.slot_rotation = rotation;
    slot
}

/// Copper of 0.05 mm with dielectrics of 0.1 mm, 1 mm and 0.1 mm: 1.4 mm over copper.
fn stack() -> Vec<StackEntry> {
    let copper = [TOP, Layer::Copper(1), Layer::Copper(2), BOTTOM];
    let between = [Some(0.1), Some(1.0), Some(0.1), None];
    let entry = |layer, material, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    let layers = copper.into_iter().zip(between).flat_map(|(layer, below)| {
        let foil = entry(Some(layer), StackMaterial::Copper, 0.05);
        let core = below.map(|t| entry(None, StackMaterial::Dielectric, t));
        [Some(foil), core]
    });
    layers.flatten().collect()
}

#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 1e-3, "{value} is not {expected}");
}

fn has_note(s: &DrillingStatistics, code: &str, times: u32) -> bool {
    let code = format!("model.statistics.{code}");
    s.notes
        .iter()
        .any(|n| n.code == code && n.count == Some(times))
}

/// PV-STAT-13.1, 13.2, 13.3, 13.4: holes by plating, span and use, and what the source leaves open.
#[test]
fn holes_are_counted_by_what_the_source_says() {
    let mut b = board(4);
    let ends = [
        (TOP, BOTTOM),
        (TOP, Layer::Copper(1)),
        // The other way round is the same span.
        (Layer::Copper(1), TOP),
        (Layer::Copper(1), Layer::Copper(2)),
    ];
    for (i, (from, to)) in ends.into_iter().enumerate() {
        b.vias.push(Via {
            span: span(from, to),
            ..Via::new(at(1.0 + i as f64, 1.0), mm(0.6), mm(0.3))
        });
    }
    // The same hole again is one hole.
    b.vias.push(b.vias[0].clone());
    b.via_spans.push(ViaSpan {
        name: "uVia".to_owned(),
        span: span(TOP, Layer::Copper(1)),
        kind: ViaKind::Micro,
    });
    let pad = |x, kind| Pad {
        kind,
        position: at(x, 5.0),
        size: Size::new(mm(2.0), mm(2.0)),
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    };
    b.pads.push(pad(1.0, PadKind::ThroughHole));
    b.pads.push(pad(4.0, PadKind::NonPlated));
    b.holes.push(hole(10.0, 5.0, 0.3, true));
    b.holes.push(hole(12.0, 5.0, 0.3, true));
    b.fabrication.holes = vec![
        HoleRecord {
            function: Some(HoleFunction::Microvia),
            plating: Evidence::Stated,
            span: Evidence::Inferred,
            ..HoleRecord::new(Owner::Hole(0))
        },
        HoleRecord::new(Owner::Hole(1)),
    ];
    let s = drilling(&b);
    assert_eq!((s.round, s.slots), (8, 0));
    assert_eq!((s.plated, s.unplated, s.unknown_plating), (6, 1, 1));
    let reach = |r: ecad_model::statistics::drilling::ReachCounts| {
        [r.through, r.blind, r.buried, r.unknown, r.microvias]
    };
    assert_eq!(reach(s.reach), [4, 2, 1, 1, 3]);
    assert_eq!(reach(s.via_reach), [2, 2, 1, 0, 3]);
    assert_eq!((s.distinct_diameters, s.distinct_spans), (2, 3));
    assert_eq!(s.unknown_function, 2);
    let classes: Vec<_> = s
        .classes
        .iter()
        .map(|c| (c.plated, c.span.map(ViaKind::of_span), c.function, c.round))
        .collect();
    let (via, through) = (Some(HoleFunction::Via), Some(ViaKind::Through));
    assert_eq!(
        classes,
        [
            (Some(true), through, Some(HoleFunction::Microvia), 1),
            (Some(true), through, via, 1),
            (Some(true), through, Some(HoleFunction::Component), 1),
            (Some(true), Some(ViaKind::Blind), via, 2),
            (Some(true), Some(ViaKind::Buried), via, 1),
            (Some(false), through, None, 1),
            (None, None, None, 1),
        ]
    );
    assert!(has_note(&s, "hole-span", 1) && has_note(&s, "hole-plating", 1));
    // On two copper layers a hole has no other span to take.
    b.copper_layer_count = 2;
    b.vias.clear();
    assert_eq!(drilling(&b).reach.unknown, 0);
}

/// PV-STAT-13.5: the diameter of a hole without a record is that of the finished hole, and only a record makes it unknown.
#[test]
fn the_model_gives_finished_diameters() {
    let mut b = board(4);
    b.stackup = stack();
    b.vias.push(Via::new(at(1.0, 1.0), mm(0.6), mm(0.3)));
    let s = drilling(&b);
    assert_eq!((s.unknown_finished, s.notes.len()), (0, 0));
    assert_eq!(s.finished_diameter_mm.unwrap().median, 0.3);
    close(s.plated_wall_mm2.unwrap(), PI * 0.3 * 1.4);
    b.fabrication.holes = vec![HoleRecord::new(Owner::Via(0))];
    let s = drilling(&b);
    assert_eq!((s.unknown_finished, s.finished_diameter_mm), (1, None));
}

/// PV-STAT-13.5: a finished size is stated, or the drilled one less the plating, and else unknown.
#[test]
fn finished_sizes_need_a_statement() {
    let mut b = board(2);
    let mut plated_slot = slot(4.0, 5.0, 1.0, 3.0, 0.0);
    plated_slot.drill.plated = true;
    b.holes = vec![
        hole(1.0, 1.0, 1.0, true),
        hole(3.0, 1.0, 1.0, true),
        hole(5.0, 1.0, 1.0, true),
        hole(7.0, 1.0, 1.0, true),
        hole(9.0, 1.0, 2.0, false),
        plated_slot,
    ];
    let known = |i, basis| HoleRecord {
        basis,
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(i))
    };
    b.fabrication.holes = vec![
        known(0, DiameterBasis::Finished),
        known(1, DiameterBasis::Drilled),
        HoleRecord {
            finished: Some(mm(0.8)),
            ..known(2, DiameterBasis::Drilled)
        },
        known(3, DiameterBasis::Unspecified),
        known(5, DiameterBasis::Drilled),
    ];
    // Nothing says how thick the wall is: what is drilled stays unknown.
    let s = drilling(&b);
    assert_eq!(s.unknown_finished, 3);
    assert_eq!(s.finished_slot_width_mm, None);
    assert!(has_note(&s, "finished-size", 3));

    b.plating.hole_wall = Some(mm(0.025));
    let s = drilling(&b);
    assert_eq!(s.unknown_finished, 1);
    let finished = s.finished_diameter_mm.unwrap();
    assert_eq!((finished.count, finished.min, finished.max), (4, 0.8, 2.0));
    close(finished.mean, (1.0 + 0.95 + 0.8 + 2.0) / 4.0);
    assert_eq!(
        (s.distinct_finished_diameters, s.distinct_diameters),
        (4, 2)
    );
    // The plating is on the round ends too.
    close(s.finished_slot_width_mm.unwrap().median, 0.95);
    close(s.finished_slot_length_mm.unwrap().median, 2.95);
    assert_eq!(s.nominal_slot_length_mm.unwrap().median, 3.0);
    assert_eq!(s.nominal_diameter_mm.unwrap().count, 5);
    assert_eq!(s.smallest_hole_mm.unwrap().value, 1.0);
    assert_eq!(s.narrowest_slot_mm.unwrap().owners, [Owner::Hole(5)]);
    assert_eq!(s.rows.len(), 6);
}

/// PV-STAT-13.6: depths come from the stack-up, and the usual thickness alone proves nothing.
#[test]
fn depths_need_a_stack_or_a_thickness() {
    let mut b = board(4);
    b.vias.push(Via::new(at(1.0, 1.0), mm(0.6), mm(0.2)));
    b.vias.push(Via {
        span: span(TOP, Layer::Copper(1)),
        ..Via::new(at(3.0, 1.0), mm(0.4), mm(0.1))
    });
    b.fabrication.holes = vec![
        HoleRecord::new(Owner::Via(0)),
        HoleRecord {
            basis: DiameterBasis::Finished,
            ..HoleRecord::new(Owner::Via(1))
        },
    ];
    b.thickness = mm(1.6);
    let s = drilling(&b);
    assert_eq!((s.unknown_depth, s.depth_mm.clone()), (2, None));
    assert!(has_note(&s, "hole-depth", 2));
    b.thickness = mm(2.0);
    let s = drilling(&b);
    assert_eq!((s.unknown_depth, s.depth_mm.unwrap().max), (1, 2.0));

    b.stackup = stack();
    let s = drilling(&b);
    assert_eq!(s.unknown_depth, 0);
    let depth = s.depth_mm.unwrap();
    close(depth.max, 1.4);
    close(depth.min, 0.2);
    let deepest = s.deepest_ratio.unwrap();
    close(deepest.value, 7.0);
    assert_eq!(deepest.owners, [Owner::Via(0)]);
    // Only the blind via has a known finished size.
    let ratio = s.depth_to_finished_diameter.unwrap();
    assert_eq!(ratio.count, 1);
    close(ratio.max, 2.0);
    assert_eq!(s.rows[0].depth_to_finished_diameter, None);
    close(s.rows[1].depth_to_finished_diameter.unwrap(), 2.0);
}

/// A part of the board from 10 mm to the right edge with the two inner layers only, 0.15 mm thick.
fn flex() -> StackRegion {
    let entries = stack();
    let mut layers: Vec<StackEntry> = entries.into_iter().skip(2).take(3).collect();
    layers[1].thickness = mm(0.05);
    StackRegion {
        name: "flex".to_owned(),
        stack_name: "flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(Contour::rect(at(10.0, 0.0), at(20.0, 10.0))),
        layers,
        materials: Vec::new(),
        top: mm(0.075),
        bottom: -mm(0.075),
    }
}

/// PV-STAT-13.6, 4.2: a hole has the depth of the stack at its place.
#[test]
fn a_hole_in_an_area_has_the_depth_of_its_stack() {
    let mut b = board(4);
    b.stackup = stack();
    b.stack_regions.push(flex());
    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    let via = |x| Via {
        protection: filled,
        ..Via::new(at(x, 5.0), mm(0.6), mm(0.3))
    };
    b.vias = vec![via(5.0), via(15.0)];
    let s = drilling(&b);
    let depth = s.depth_mm.as_ref().unwrap();
    close(depth.max, 1.4);
    close(depth.min, 0.15);
    close(s.void_mm3.unwrap(), PI * 0.0225 * 1.55);
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let fill = measured.protection(&DetailOptions::default()).fill_mm3;
    close(fill.unwrap(), PI * 0.0225 * 1.55);
    let plugs = measured.summary().to_plug.unwrap();
    let depths: Vec<_> = plugs.holes.iter().map(|h| h.depth).collect();
    assert_eq!(depths, [Some(mm(1.4)), Some(mm(0.15))]);
    // The thickness of the whole board is not that of the area.
    b.thickness = mm(1.5);
    b.stack_regions[0].layers[1].thickness = 0;
    let s = drilling(&b);
    assert_eq!(
        (s.unknown_depth, s.depth_mm.as_ref().unwrap().count),
        (1, 1)
    );
    assert!(has_note(&s, "hole-depth", 1));
}

/// PV-STAT-13.6: the usual thickness that a reader put is no known one, and neither is a sum with it.
#[test]
fn assumed_layers_give_no_depth() {
    let mut b = board(4);
    b.stackup = stack();
    b.thickness = mm(1.4);
    b.vias.push(Via::new(at(1.0, 1.0), mm(0.6), mm(0.3)));
    b.vias.push(Via {
        span: span(TOP, Layer::Copper(1)),
        ..Via::new(at(3.0, 1.0), mm(0.6), mm(0.3))
    });
    b.fabrication.assumed_layers = vec![3];
    let s = drilling(&b);
    assert_eq!(s.unknown_depth, 1);
    close(s.depth_mm.unwrap().max, 0.2);
    b.fabrication.assumed_layers = vec![0, 2, 4, 6];
    let s = drilling(&b);
    assert_eq!((s.unknown_depth, s.void_mm3), (2, None));
    assert!(has_note(&s, "hole-depth", 2));
    b.fabrication.thickness = Some(mm(1.4));
    assert_eq!(drilling(&b).unknown_depth, 1);
}

/// PV-STAT-13.12: a back drill is counted by itself, whether the source names it or its size and place show it.
#[test]
fn a_back_drill_is_not_another_hole() {
    let mut b = board(4);
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.6), mm(0.3)));
    b.holes.push(Hole {
        span: Some(span(Layer::Copper(2), BOTTOM)),
        ..hole(5.0, 5.0, 0.7, false)
    });
    for is_named in [false, true] {
        if is_named {
            b.fabrication.holes = vec![HoleRecord {
                function: Some(HoleFunction::BackDrill),
                plating: Evidence::Stated,
                span: Evidence::Stated,
                ..HoleRecord::new(Owner::Hole(0))
            }];
        }
        let s = drilling(&b);
        assert_eq!((s.back_drills, s.round, s.unplated), (1, 1, 0));
        assert_eq!((s.reach.blind, s.distinct_diameters), (0, 1));
        close(s.density_per_cm2.unwrap(), 0.5);
        assert_eq!(s.classes[1].function, Some(HoleFunction::BackDrill));
        assert_eq!(s.rows.len(), 2);
    }
    // One that goes through the whole board leaves nothing of the via and is a hole.
    b.fabrication.holes.clear();
    b.holes[0].span = None;
    let s = drilling(&b);
    assert_eq!((s.back_drills, s.round), (0, 2));
}

/// PV-STAT-3.2, 13.1: a span given from the bottom up is the same one, and the hole of a pad that is a via object too is
/// one hole and one via.
#[test]
fn one_hole_of_two_objects_counts_once() {
    let mut b = board(4);
    for (from, to) in [(TOP, Layer::Copper(1)), (Layer::Copper(1), TOP)] {
        b.vias.push(Via {
            span: span(from, to),
            ..Via::new(at(1.0, 1.0), mm(0.6), mm(0.3))
        });
    }
    let s = drilling(&b);
    assert_eq!((s.round, s.via_reach.blind, s.meeting_pairs), (1, 1, 0));
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        position: at(5.0, 5.0),
        size: Size::new(mm(1.0), mm(1.0)),
        drill: Some(Drill {
            diameter: mm(0.3),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    b.vias.push(Via {
        protection: ViaProtection {
            filled: true,
            ..ViaProtection::default()
        },
        ..Via::new(at(5.0, 5.0), mm(0.6), mm(0.3))
    });
    let s = drilling(&b);
    assert_eq!((s.round, s.via_reach.through), (2, 1));
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let options = DetailOptions::default();
    assert_eq!(measured.spans(&options).vias, 2);
    let protection = measured.protection(&options);
    assert_eq!(protection.protection.vias, 2);
    assert_eq!(protection.protection.filled, 1);
    let rings = measured.rings(&options);
    assert_eq!(rings.holes[0].land, Some(Owner::Pad(0)));
}

/// PV-STAT-13.7: distances between holes are exact for circles and slots.
#[test]
fn spacing_is_between_walls_and_centres() {
    let mut b = board(2);
    b.holes = vec![
        hole(2.0, 2.0, 1.0, false),
        // It stands upright and reaches from 1 mm to 5 mm.
        slot(4.0, 3.0, 1.0, 4.0, 90.0),
        hole(10.0, 2.0, 0.2, false),
        hole(10.0, 3.2, 0.2, false),
    ];
    let s = drilling(&b);
    let walls = s.wall_clearance_um.unwrap();
    close(walls.value, 1_000.0);
    assert_eq!(walls.owners, [Owner::Hole(0), Owner::Hole(1)]);
    assert!(walls.from.distance(at(2.5, 2.0)) < 10.0);
    assert!(walls.to.distance(at(3.5, 2.0)) < 10.0);
    let centers = s.center_spacing_um.unwrap();
    close(centers.value, 1_200.0);
    assert_eq!(centers.owners, [Owner::Hole(2), Owner::Hole(3)]);
    assert_eq!(s.meeting_pairs, 0);
    // One that touches another is counted, and hides no distance.
    b.holes.push(hole(10.0, 3.4, 0.2, false));
    let s = drilling(&b);
    assert_eq!(s.meeting_pairs, 1);
    close(s.wall_clearance_um.unwrap().value, 1_000.0);
}

/// PV-STAT-13.7: holes one above the other share no depth.
#[test]
fn stacked_holes_do_not_meet() {
    let mut b = board(4);
    for (x, from, to) in [
        (5.0, TOP, Layer::Copper(1)),
        (5.0, Layer::Copper(1), Layer::Copper(2)),
        (7.0, Layer::Copper(1), Layer::Copper(2)),
    ] {
        b.vias.push(Via {
            span: span(from, to),
            ..Via::new(at(x, 5.0), mm(0.6), mm(0.3))
        });
    }
    let s = drilling(&b);
    assert_eq!(s.meeting_pairs, 0);
    let walls = s.wall_clearance_um.unwrap();
    close(walls.value, 1_700.0);
    assert_eq!(walls.owners, [Owner::Via(1), Owner::Via(2)]);
}

/// PV-STAT-13.7: the least distances among many holes are those that a look at every pair finds.
#[test]
fn no_near_pair_is_missed() {
    // Upright slots and round holes with a centre line from `y - half` to `y + half`.
    let holes: Vec<[f64; 4]> = (0..160_u32)
        .map(|i| {
            let x = f64::from(i * 7919 % 1009) * 0.31;
            let y = f64::from(i * 6151 % 997) * 0.29;
            let half = if i % 9 == 0 { 12.0 } else { 0.0 };
            [x, y, half, 0.1 + f64::from(i % 5) * 0.05]
        })
        .collect();
    let mut b = Board::new(2);
    b.holes = holes
        .iter()
        .map(|&[x, y, half, radius]| slot(x, y, radius * 2.0, half * 2.0 + radius * 2.0, 90.0))
        .collect();
    let (mut walls, mut centers, mut meeting) = (f64::INFINITY, f64::INFINITY, 0);
    for (i, a) in holes.iter().enumerate() {
        for b in &holes[i + 1..] {
            let [dx, dy] = [a[0] - b[0], a[1] - b[1]];
            let gap = dx.hypot((dy.abs() - a[2] - b[2]).max(0.0)) - a[3] - b[3];
            if gap <= 1e-6 {
                meeting += 1;
            } else {
                walls = walls.min(gap);
                centers = centers.min(dx.hypot(dy));
            }
        }
    }
    let s = drilling(&b);
    assert_eq!((s.meeting_pairs, s.slots), (meeting, 18));
    close(s.wall_clearance_um.unwrap().value, walls * 1e3);
    close(s.center_spacing_um.unwrap().value, centers * 1e3);
}

/// PV-STAT-13.8: distances to the outer edge and to cut-outs, with curves, and holes on or beyond the edge.
#[test]
fn distances_to_the_edges_of_the_board() {
    let mut b = board(2);
    b.cutouts.push(Contour::circle(at(10.0, 5.0), mm(1.0)));
    b.holes = vec![
        hole(3.0, 5.0, 1.0, false),
        slot(10.0, 8.0, 1.0, 3.0, 0.0),
        // A castellated hole, and one beside the board.
        hole(20.0, 5.0, 0.6, true),
        hole(20.4, 1.0, 0.2, false),
    ];
    let s = drilling(&b);
    let edge = s.profile_clearance_um.unwrap();
    close(edge.value, 1_500.0);
    assert_eq!(edge.owners, [Owner::Hole(1)]);
    assert_eq!((edge.from.y, edge.to.y), (mm(8.5), mm(10.0)));
    assert_eq!(s.holes_on_profile, Some(1));
    let cut = s.cutout_clearance_um.unwrap();
    assert!((cut.value - 1_500.0).abs() < 2.0, "{}", cut.value);
    assert_eq!(
        (cut.owners, s.holes_on_cutouts),
        (vec![Owner::Hole(1)], Some(0))
    );
    b.cutouts.clear();
    let s = drilling(&b);
    assert_eq!((s.cutout_clearance_um, s.holes_on_cutouts), (None, Some(0)));
    b.outlines.clear();
    let s = drilling(&b);
    assert!(has_note(&s, "no-outline", 1));
    assert_eq!((s.profile_clearance_um, s.holes_on_profile), (None, None));
    assert_eq!(s.density_per_cm2, None);
}

/// PV-STAT-13.9: openings, room and walls of round holes and slots.
#[test]
fn amounts_follow_from_the_finished_size() {
    let mut b = board(4);
    b.stackup = stack();
    b.holes = vec![
        hole(2.0, 2.0, 1.0, true),
        slot(8.0, 5.0, 1.0, 3.0, 30.0),
        hole(15.0, 2.0, 0.5, true),
    ];
    b.fabrication.holes = vec![
        HoleRecord {
            basis: DiameterBasis::Finished,
            plating: Evidence::Stated,
            span: Evidence::Stated,
            ..HoleRecord::new(Owner::Hole(0))
        },
        HoleRecord {
            plating: Evidence::Stated,
            span: Evidence::Stated,
            ..HoleRecord::new(Owner::Hole(2))
        },
    ];
    let s = drilling(&b);
    let disc = PI / 4.0;
    close(s.slot_centerline_mm, 2.0);
    // The third hole has no known size and is in no sum.
    close(s.opening_mm2.unwrap(), disc + disc + 2.0);
    close(s.void_mm3.unwrap(), (disc + disc + 2.0) * 1.4);
    close(s.plated_wall_mm2.unwrap(), PI * 1.4);
    close(s.unplated_wall_mm2.unwrap(), (PI + 4.0) * 1.4);
    assert_eq!(s.unknown_finished, 1);
    close(s.rows.last().unwrap().wall_mm2.unwrap(), (PI + 4.0) * 1.4);
    // Nothing known is not nothing.
    b.holes.drain(..2);
    b.fabrication.holes = vec![HoleRecord::new(Owner::Hole(0))];
    let s = drilling(&b);
    assert_eq!((s.opening_mm2, s.void_mm3), (None, None));
    assert_eq!((s.plated_wall_mm2, s.unplated_wall_mm2), (None, None));
}

/// PV-STAT-13.10: the mean and the densest window.
#[test]
fn density_has_a_mean_and_a_peak() {
    let mut b = board(2);
    for (x, y) in [
        (11.0, 1.0),
        (12.0, 1.0),
        (13.0, 1.0),
        (13.0, 2.0),
        (1.0, 9.0),
    ] {
        b.holes.push(hole(x, y, 0.4, true));
    }
    let s = drilling(&b);
    close(s.density_per_cm2.unwrap(), 2.5);
    let [small, large] = &s.local_density[..] else {
        panic!("{:?}", s.local_density);
    };
    // Four holes in 5 mm by 5 mm.
    close(small.peak_per_cm2, 16.0);
    assert_eq!((small.from, small.to), (at(10.0, 0.0), at(15.0, 5.0)));
    // The window is larger than the board.
    close(large.peak_per_cm2, 2.5);
}

/// PV-STAT-13.10: holes beside the board are in no density, and one at its edge is.
#[test]
fn holes_beside_the_board_have_no_density() {
    let mut b = board(2);
    b.holes.push(hole(2.0, 2.0, 0.4, true));
    b.holes.push(hole(20.0, 5.0, 0.4, true));
    for i in 0..50 {
        b.holes.push(hole(25.0 + f64::from(i), 2.0, 0.4, true));
    }
    let s = drilling(&b);
    assert_eq!((s.round, s.off_board), (52, 50));
    assert!(has_note(&s, "hole-off-board", 50));
    close(s.density_per_cm2.unwrap(), 1.0);
    close(s.local_density[0].peak_per_cm2, 4.0);
}

/// PV-STAT-13.10: the peak of a narrow board counts its own area, and a window with little board does not count.
#[test]
fn a_window_counts_the_board_in_it() {
    let mut b = Board {
        outlines: vec![Contour::rect(at(0.0, 0.0), at(100.0, 3.0))],
        ..Board::new(2)
    };
    for i in 0..100 {
        b.holes.push(hole(0.5 + f64::from(i), 1.5, 0.3, true));
    }
    let s = drilling(&b);
    close(s.density_per_cm2.unwrap(), 100.0 / 3.0);
    // The board fills 12 % of a window of 25 mm.
    let [small] = &s.local_density[..] else {
        panic!("{:?}", s.local_density);
    };
    assert_eq!(small.window_mm, 5.0);
    close(small.peak_per_cm2, 100.0 / 3.0);
    assert!(has_note(&s, "window-board", 1));
}

/// PV-STAT-13.11: a board without holes has none, and odd values do no harm and do not panic.
#[test]
fn empty_and_odd_boards_do_not_panic() {
    let s = drilling(&Board::default());
    assert_eq!(
        (s.round, s.opening_mm2, s.wall_clearance_um),
        (0, Some(0.0), None)
    );
    let mut b = board(2);
    b.vias.push(Via::new(at(1.0, 1.0), mm(0.6), 0));
    b.vias.push(Via::new(Point::new(i64::MAX, i64::MIN), 1, 1));
    b.holes
        .push(slot(2.0, 2.0, 1.0, f64::from(u32::MAX), f64::NAN));
    b.holes.push(Hole {
        span: Some(span(TOP, TOP)),
        ..hole(3.0, 3.0, 1.0, true)
    });
    b.fabrication.holes = vec![HoleRecord {
        finished: Some(-5),
        ..HoleRecord::new(Owner::Hole(900))
    }];
    let mut options = DetailOptions::default();
    options.windows_mm = vec![0.0, f64::NAN, f64::INFINITY, 1e-9, 5.0];
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let s = measured.drilling(&options);
    assert_eq!((s.round, s.slots), (2, 1));
    assert!(has_note(&s, "no-drill", 1));
}

/// PV-STAT-13.11
#[cfg(feature = "serde")]
#[test]
fn the_statistics_are_saved_as_json() {
    let mut b = board(4);
    b.stackup = stack();
    b.vias.push(Via::new(at(1.0, 1.0), mm(0.6), mm(0.25)));
    b.holes.push(slot(8.0, 5.0, 1.0, 3.0, 30.0));
    let s = drilling(&b);
    let json = serde_json::to_string(&s).unwrap();
    assert_eq!(
        serde_json::from_str::<DrillingStatistics>(&json).unwrap(),
        s
    );
}
