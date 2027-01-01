//! Holes, slots and vias of boards small enough to work out by hand (`specs/STATISTICS-DRILLING.md`).
use std::f64::consts::PI;

use ecad_model::board::{Drill, Hole, Pad, PadKind, StackRegion, Via, ViaProtection};
use ecad_model::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::stackup::{ViaKind, ViaSpan};
use ecad_model::statistics::drilling::{DrillingStatistics, HoleClearances};
use ecad_model::statistics::{
    BoardStatistics, DetailOptions, Located, Measurements, Provenance, StatisticsOptions,
};
use ecad_model::{Board, Owner};

use crate::common::{BOTTOM, TOP, area, at, disc, near, rect, round_hole as hole, span};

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
    near(value, expected, 1e-3);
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
    // Nothing says how thick the wall is, so the size of the tool is unknown.
    assert_eq!((s.unknown_finished, s.notes.len()), (0, 1));
    assert!(has_note(&s, "drilled-size", 1));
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
    // One that goes through the whole board is the same opening as the via.
    b.fabrication.holes.clear();
    b.holes[0].span = None;
    let s = drilling(&b);
    assert_eq!((s.back_drills, s.round), (0, 1));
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
    // Distances are given to 0.1 µm.
    near(s.wall_clearance_um.unwrap().value, walls * 1e3, 0.051);
    near(s.center_spacing_um.unwrap().value, centers * 1e3, 0.051);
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

/// The board with its objects in the opposite order. The records follow them.
fn reversed(b: &Board) -> Board {
    let mut out = b.clone();
    out.pads.reverse();
    out.vias.reverse();
    out.holes.reverse();
    for record in &mut out.fabrication.holes {
        record.owner = match record.owner {
            Owner::Pad(i) => Owner::Pad(b.pads.len() - 1 - i),
            Owner::Via(i) => Owner::Via(b.vias.len() - 1 - i),
            Owner::Hole(i) => Owner::Hole(b.holes.len() - 1 - i),
            other => other,
        };
    }
    out.fabrication.holes.reverse();
    out
}

fn plated_pad(x: f64, y: f64, diameter: f64) -> Pad {
    Pad {
        kind: PadKind::ThroughHole,
        position: at(x, y),
        size: Size::new(mm(diameter + 0.4), mm(diameter + 0.4)),
        drill: Some(Drill {
            diameter: mm(diameter),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    }
}

fn stated(owner: Owner) -> HoleRecord {
    HoleRecord {
        plating: Evidence::Stated,
        span: Evidence::Stated,
        ..HoleRecord::new(owner)
    }
}

/// PV-STAT-3.4: slots of one box that cross are two, and a slot from its other end is the same one.
#[test]
fn mirrored_slots_are_two_and_a_turned_one_is_one() {
    let mut b = board(2);
    b.holes = vec![
        slot(5.0, 5.0, 0.5, 4.0, 45.0),
        slot(5.0, 5.0, 0.5, 4.0, -45.0),
    ];
    let measured = |b: &Board| {
        let s = drilling(b);
        let list = BoardStatistics::of(b).drills;
        let counts: Vec<usize> = list.iter().map(|d| d.count).collect();
        (s.slots, s.rows[0].count, counts, s.shared_holes.len())
    };
    assert_eq!(measured(&b), (2, 2, vec![2], 0));
    // The other end first, and the same slot upright and level.
    for rotation in [225.0, 135.0, -135.0] {
        b.holes.push(slot(5.0, 5.0, 0.5, 4.0, rotation));
    }
    for rotation in [0.0, 180.0, 360.0] {
        b.holes.push(slot(15.0, 5.0, 0.5, 4.0, rotation));
    }
    for b in [&b, &reversed(&b)] {
        assert_eq!(measured(b), (3, 3, vec![3], 3));
    }
    // A round hole in the middle of a slot is not that slot.
    b.holes.push(hole(15.0, 5.0, 0.5, false));
    assert_eq!(measured(&b).0, 3);
    assert_eq!(drilling(&b).round, 1);
}

/// PV-STAT-3.4, 13.13: a pad, a via and a hole of the board that describe one opening are one hole with all that they say.
#[test]
fn one_opening_of_three_objects_has_what_each_says() {
    let mut b = board(2);
    b.pads.push(plated_pad(5.0, 5.0, 0.3));
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.7), mm(0.3)));
    // A drill file rounds the place.
    let mut filled = hole(5.002, 4.999, 0.3, true);
    filled.protection.filled = true;
    b.holes.push(filled);
    b.fabrication.holes = vec![HoleRecord {
        basis: DiameterBasis::Drilled,
        finished: Some(mm(0.25)),
        ..HoleRecord::new(Owner::Hole(0))
    }];
    let owners = [Owner::Pad(0), Owner::Via(0), Owner::Hole(0)];
    let s = drilling(&b);
    assert_eq!((s.round, s.plated, s.unknown_plating), (1, 1, 0));
    assert_eq!((s.reach.through, s.via_reach.through), (1, 1));
    assert_eq!(s.rows[0].finished_diameter_mm, Some(0.25));
    assert_eq!(s.rows[0].drilled_diameter_mm, Some(0.3));
    assert_eq!(s.shared_holes[0].owners, owners);
    assert_eq!(s.shared_holes[0].center, at(5.0, 5.0));
    assert!(!s.shared_holes[0].conflicts.any());
    assert!(s.notes.iter().all(|n| !n.code.contains("conflicting")));

    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let summary = measured.summary();
    assert_eq!((summary.drills.len(), summary.drills[0].count), (1, 1));
    assert_eq!(summary.drills[0].holes, owners[..1]);
    assert_eq!(summary.drills[0].others, owners[1..]);
    let plugs = summary.to_plug.unwrap().holes;
    assert_eq!((plugs.len(), &plugs[0].owners[..]), (1, &owners[..]));
    assert!(plugs[0].protection.filled);
    let options = DetailOptions::default();
    let protection = measured.protection(&options).protection;
    assert_eq!((protection.vias, protection.filled), (1, 1));
    assert_eq!(measured.rings(&options).holes[0].owners, owners);
}

/// PV-STAT-13.13: what the objects of one hole contradict each other in is unknown, with a note, in either order.
#[test]
fn contradictions_of_one_hole_are_shown() {
    let found = |b: &Board| {
        let of = |b: &Board| {
            let s = drilling(b);
            assert_eq!((s.round, s.shared_holes.len()), (1, 1));
            let notes = s.notes.iter().filter(|n| n.code.contains("conflicting"));
            let notes: Vec<String> = notes.map(|n| n.code.clone()).collect();
            let summary = BoardStatistics::of(b).notes;
            assert!(notes.iter().all(|n| summary.iter().any(|s| s.code == *n)));
            let known = [s.unknown_finished, s.unknown_plating, s.unknown_function];
            (s.shared_holes[0].conflicts, known, notes.join(" "))
        };
        let once = of(b);
        assert_eq!(of(&reversed(b)), once);
        once
    };
    // Two finished diameters.
    let mut b = board(2);
    b.holes = vec![hole(5.0, 5.0, 0.3, true), hole(5.0, 5.0, 0.3, true)];
    b.fabrication.holes = [0.25, 0.2]
        .into_iter()
        .enumerate()
        .map(|(i, finished)| HoleRecord {
            finished: Some(mm(finished)),
            function: Some(HoleFunction::Via),
            ..stated(Owner::Hole(i))
        })
        .collect();
    let (conflicts, unknown, notes) = found(&b);
    assert!(conflicts.diameter && !conflicts.plating && !conflicts.function);
    assert_eq!(unknown, [1, 0, 0]);
    assert_eq!(notes, "model.statistics.conflicting-diameter");

    // A diameter 4 µm apart is one, and a finished one beside that of the tool contradicts nothing.
    for (diameter, basis, finished) in [
        (0.304, DiameterBasis::Finished, 0.304),
        (0.35, DiameterBasis::Drilled, 0.3),
    ] {
        b.holes[1].drill.diameter = mm(diameter);
        b.fabrication.holes = vec![HoleRecord {
            basis,
            function: None,
            ..stated(Owner::Hole(1))
        }];
        assert!(!found(&b).0.any());
        let row = &drilling(&b).rows[0];
        assert_eq!(row.finished_diameter_mm, Some(finished));
    }
    // Without a word on what they are, two diameters are a contradiction.
    b.fabrication.holes.clear();
    assert!(found(&b).0.diameter);
    assert_eq!(drilling(&b).rows[0].finished_diameter_mm, None);

    // Plated and unplated.
    b.holes[1] = hole(5.0, 5.0, 0.3, false);
    let (conflicts, unknown, notes) = found(&b);
    assert!(conflicts.plating && !conflicts.diameter);
    assert_eq!((unknown[1], drilling(&b).rows[0].plated), (1, None));
    assert_eq!(notes, "model.statistics.conflicting-plating");
    // A guess of the reader contradicts nothing.
    b.fabrication.holes = vec![HoleRecord::new(Owner::Hole(0))];
    assert!(!found(&b).0.any());
    assert_eq!(drilling(&b).unplated, 1);

    // Closed in two ways, and two uses.
    b.fabrication.holes = [HoleFunction::Component, HoleFunction::Mechanical]
        .into_iter()
        .enumerate()
        .map(|(i, function)| HoleRecord {
            function: Some(function),
            ..stated(Owner::Hole(i))
        })
        .collect();
    b.holes[1] = b.holes[0].clone();
    b.holes[0].protection.filled = true;
    b.holes[1].protection.capped = true;
    let (conflicts, unknown, notes) = found(&b);
    assert!(conflicts.protection && conflicts.function);
    assert_eq!(unknown[2], 1);
    assert_eq!(
        notes,
        "model.statistics.conflicting-protection model.statistics.conflicting-function"
    );
    let plugs = BoardStatistics::of(&b).to_plug.unwrap().holes;
    assert!(plugs[0].protection.filled && plugs[0].protection.capped);
}

/// PV-STAT-3.4: holes of different layers at one place are different, and one of unknown layers is the only other one.
#[test]
fn holes_of_other_layers_stay_apart() {
    let mut b = board(4);
    let via = |from, to| Via {
        span: span(from, to),
        ..Via::new(at(5.0, 5.0), mm(0.6), mm(0.3))
    };
    b.vias.push(via(TOP, Layer::Copper(1)));
    b.holes.push(hole(5.0, 5.0, 0.3, true));
    b.fabrication.holes = vec![HoleRecord::new(Owner::Hole(0))];
    let s = drilling(&b);
    assert_eq!((s.round, s.reach.blind, s.reach.unknown), (1, 1, 0));
    b.vias.push(via(Layer::Copper(1), Layer::Copper(2)));
    for b in [&b, &reversed(&b)] {
        let s = drilling(b);
        let reach = [s.reach.blind, s.reach.buried, s.reach.unknown];
        assert_eq!((s.round, reach), (3, [1, 1, 1]));
    }
    // A named back drill is no part of the hole that it widens, and is one however many objects describe it.
    b.vias.truncate(1);
    b.vias[0].span = LayerSpan::THROUGH;
    let drill = Hole {
        span: Some(span(Layer::Copper(2), BOTTOM)),
        ..hole(5.0, 5.0, 0.7, false)
    };
    b.holes = vec![drill.clone(), drill];
    b.fabrication.holes = vec![HoleRecord {
        function: Some(HoleFunction::BackDrill),
        ..stated(Owner::Hole(1))
    }];
    let s = drilling(&b);
    assert_eq!((s.round, s.back_drills, s.shared_holes.len()), (1, 1, 1));
}

/// PV-STAT-13.14: holes of one size and different depth are rows of their own, and an unknown depth is one too.
#[test]
fn rows_are_split_by_depth() {
    let mut b = board(4);
    b.stackup = stack();
    b.stack_regions.push(flex());
    let via = |x| Via::new(at(x, 5.0), mm(0.6), mm(0.3));
    b.vias = vec![via(5.0), via(15.0), via(6.0), via(17.0)];
    let s = drilling(&b);
    let found: Vec<_> = s.rows.iter().map(|r| (r.count, r.depth_mm)).collect();
    assert_eq!(found, [(2, Some(0.15)), (2, Some(1.4))]);
    for (row, ratio) in s.rows.iter().zip([0.5, 4.667]) {
        close(row.depth_to_nominal_diameter.unwrap(), ratio);
        close(row.depth_to_finished_diameter.unwrap(), ratio);
    }
    close(s.rows[0].void_mm3.unwrap(), 2.0 * PI * 0.0225 * 0.15);
    assert_eq!(s.classes.len(), 1);
    let same = |b: &Board| {
        let (s, r) = (drilling(b), drilling(&reversed(b)));
        assert_eq!((&s.rows, &s.classes), (&r.rows, &r.classes));
        assert_eq!((&s.depth_mm, s.void_mm3), (&r.depth_mm, r.void_mm3));
        assert_eq!(s.depth_to_nominal_diameter, r.depth_to_nominal_diameter);
        assert_eq!(s.plated_wall_mm2, r.plated_wall_mm2);
    };
    same(&b);
    b.stack_regions[0].layers[1].thickness = 0;
    let s = drilling(&b);
    let found: Vec<_> = s.rows.iter().map(|r| (r.count, r.depth_mm)).collect();
    assert_eq!(found, [(2, Some(1.4)), (2, None)]);
    let unknown = &s.rows[1];
    assert_eq!(
        (unknown.depth_to_nominal_diameter, unknown.void_mm3),
        (None, None)
    );
    assert_eq!(s.unknown_depth, 2);
    same(&b);
}

/// PV-STAT-13.15: distances say which size they are for, and are given for the finished opening and for the barrel.
#[test]
fn clearances_name_the_boundary() {
    let value = |l: &Option<Located>| l.as_ref().map(|l| l.value.round());
    let of = |c: &HoleClearances| {
        let found = [
            &c.wall_clearance_um,
            &c.profile_clearance_um,
            &c.cutout_clearance_um,
        ];
        (c.holes, c.unknown, found.map(value))
    };
    let mut b = board(2);
    b.cutouts = vec![Contour::rect(at(2.0, 6.0), at(4.0, 8.0))];
    b.holes = vec![hole(1.0, 5.0, 0.3, true), hole(1.5, 5.0, 0.3, true)];
    let record = |i| HoleRecord {
        basis: DiameterBasis::Drilled,
        finished: Some(mm(0.25)),
        ..stated(Owner::Hole(i))
    };
    b.fabrication.holes = vec![record(0), record(1)];
    let s = drilling(&b);
    let corner = (0.5_f64.hypot(1.0) * 1e3 - 150.0).round();
    assert_eq!(value(&s.wall_clearance_um), Some(200.0));
    assert_eq!(s.wall_clearance_basis, [DiameterBasis::Drilled; 2]);
    assert_eq!(s.profile_clearance_basis, Some(DiameterBasis::Drilled));
    assert_eq!(s.bases.drilled, 2);
    let drilled = [Some(200.0), Some(850.0), Some(corner)];
    assert_eq!(of(&s.drilled_clearances), (2, 0, drilled));
    let finished = [Some(250.0), Some(875.0), Some(corner + 25.0)];
    assert_eq!(of(&s.finished_clearances), (2, 0, finished));

    // From the finished size and the copper on the wall to the barrel.
    b.fabrication.holes.clear();
    b.plating.hole_wall = Some(mm(0.025));
    let s = drilling(&b);
    assert_eq!(s.wall_clearance_basis, [DiameterBasis::Finished; 2]);
    assert_eq!(value(&s.finished_clearances.wall_clearance_um), Some(200.0));
    assert_eq!(value(&s.drilled_clearances.wall_clearance_um), Some(150.0));

    // What the source does not say is unknown, and the nominal figure tells that.
    b.fabrication.holes = vec![record(0), stated(Owner::Hole(1))];
    let s = drilling(&b);
    let bases = [DiameterBasis::Drilled, DiameterBasis::Unspecified];
    assert_eq!(s.wall_clearance_basis, bases);
    assert_eq!((s.bases.drilled, s.bases.unspecified), (1, 1));
    assert_eq!(value(&s.wall_clearance_um), Some(200.0));
    for c in [&s.finished_clearances, &s.drilled_clearances] {
        assert_eq!((c.holes, c.unknown), (1, 1));
        assert_eq!(c.wall_clearance_um, None);
    }
    assert_eq!((s.unknown_drilled, s.unknown_finished), (1, 1));
    assert!(has_note(&s, "drilled-size", 1) && has_note(&s, "finished-size", 1));

    // A slot is narrower and shorter once it is plated.
    b.cutouts.clear();
    b.plating.hole_wall = None;
    let mut long = slot(1.5, 5.0, 0.5, 2.0, 0.0);
    long.drill.plated = true;
    b.holes = vec![long, hole(3.0, 5.0, 0.4, false)];
    b.fabrication.holes = vec![HoleRecord {
        finished: Some(mm(0.4)),
        ..record(0)
    }];
    let s = drilling(&b);
    assert_eq!(value(&s.wall_clearance_um), Some(300.0));
    let drilled = [Some(300.0), Some(500.0), None];
    assert_eq!(of(&s.drilled_clearances), (2, 0, drilled));
    let finished = [Some(350.0), Some(550.0), None];
    assert_eq!(of(&s.finished_clearances), (2, 0, finished));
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
    // A size that is asked for twice is there once.
    let mut options = DetailOptions::default();
    options.windows_mm = vec![5.0, 5.0];
    let twice = Measurements::new(&b, &StatisticsOptions::default()).drilling(&options);
    assert_eq!(twice.local_density.len(), 1);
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
        span: Some(LayerSpan::on(TOP)),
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

/// PV-STAT-13.6: a hole past a dielectric that the stack-up leaves out has no known depth, and one beside it has.
#[test]
fn a_missing_dielectric_gives_no_depth() {
    let mut b = board(4);
    b.stackup = stack();
    let copper = |e: &StackEntry| e.material == StackMaterial::Copper;
    let places = b.stackup.iter().enumerate();
    let places: Vec<usize> = places.filter(|(_, e)| copper(e)).map(|(i, _)| i).collect();
    b.stackup.drain(places[1] + 1..places[2]);
    b.vias.push(Via::new(at(1.0, 1.0), mm(0.6), mm(0.2)));
    b.vias.push(Via {
        span: span(TOP, Layer::Copper(1)),
        ..Via::new(at(3.0, 1.0), mm(0.4), mm(0.1))
    });
    let s = drilling(&b);
    assert_eq!(s.unknown_depth, 1);
    close(s.depth_mm.unwrap().max, 0.2);
}

/// PV-STAT-13.13: the objects of one hole can have different nets.
#[test]
fn different_nets_of_one_hole_are_a_contradiction() {
    let mut b = board(2);
    let via = |net| Via {
        net,
        ..Via::new(at(1.0, 1.0), mm(0.6), mm(0.2))
    };
    b.vias = vec![via(Some(0)), via(None)];
    assert!(!drilling(&b).shared_holes[0].conflicts.any());
    b.vias.push(via(Some(1)));
    let s = drilling(&b);
    assert!(s.shared_holes[0].conflicts.net);
    assert!(has_note(&s, "conflicting-net", 1));
}

/// PV-STAT-3.4, 13.13: a plated and a wider unplated record of the same layers are one opening, unless the wider one is a
/// back drill by name or its layers are unknown.
#[test]
fn a_wider_unplated_record_of_the_same_layers_is_the_same_hole() {
    let mut b = board(2);
    b.pads.push(plated_pad(5.0, 5.0, 0.95));
    b.holes.push(hole(5.0, 5.0, 1.0, false));
    let of = |b: &Board| {
        let s = drilling(b);
        assert_eq!(s.round, drilling(&reversed(b)).round);
        assert_eq!(
            (s.back_drills, s.meeting_pairs),
            (2 - s.round - s.shared_holes.len(), 0)
        );
        let conflicts = s.shared_holes.first().map(|h| h.conflicts);
        let conflicts = conflicts.map(|c| (c.plating, c.diameter));
        (s.round, s.unknown_plating, s.unknown_finished, conflicts)
    };
    assert_eq!(of(&b), (1, 1, 1, Some((true, true))));
    // A tool of 1.00 mm for a finished hole of 0.95 mm is no contradiction.
    b.fabrication.holes = vec![HoleRecord {
        basis: DiameterBasis::Drilled,
        ..stated(Owner::Hole(0))
    }];
    assert_eq!(of(&b), (1, 1, 0, Some((true, false))));
    b.fabrication.holes[0].function = Some(HoleFunction::BackDrill);
    assert_eq!(of(&b), (1, 0, 0, None));
    // On more layers one of unknown layers can be a back drill.
    b.copper_layer_count = 4;
    b.fabrication.holes[0] = HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    };
    assert_eq!(drilling(&b).shared_holes, []);
}

/// PV-STAT-13.1, 13.2, 13.13: a contradiction in one thing leaves the others as they are.
#[test]
fn a_contradiction_hides_nothing_else() {
    let mut b = board(2);
    b.holes = vec![hole(5.0, 5.0, 0.3, true), hole(5.0, 5.0, 0.3, true)];
    let mut of = |records: [HoleRecord; 2]| {
        b.fabrication.holes = records.to_vec();
        let s = drilling(&b);
        assert_eq!(s.shared_holes.len(), 1);
        assert!(s.shared_holes[0].conflicts.any());
        (s.plated, s.unknown_plating, s.via_reach.through)
    };
    let usual = |i| HoleRecord::new(Owner::Hole(i));
    // Two tents, two uses that need plating, and two finished sizes below that of the tool.
    let tented = |i, sides| HoleRecord {
        tented: Some(sides),
        ..stated(Owner::Hole(i))
    };
    assert_eq!(
        of([tented(0, [true; 2]), tented(1, [true, false])]),
        (1, 0, 1)
    );
    let used = |i, function| HoleRecord {
        function: Some(function),
        ..usual(i)
    };
    let uses = [HoleFunction::Via, HoleFunction::Castellated];
    assert_eq!(of([used(0, uses[0]), used(1, uses[1])]), (1, 0, 0));
    let sized = |i, finished| HoleRecord {
        finished: Some(mm(finished)),
        ..usual(i)
    };
    assert_eq!(of([sized(0, 0.25), sized(1, 0.2)]), (1, 0, 0));
}

/// PV-STAT-13.24: a depth says how it is known, by the stack-up or the thickness of the board and by the span.
#[test]
fn a_depth_says_how_it_is_known() {
    use Provenance::{Inferred, Stated, Unavailable};
    let mut b = board(4);
    b.thickness = mm(1.4);
    b.holes = vec![hole(5.0, 5.0, 0.3, true), hole(8.0, 5.0, 0.3, true)];
    let known = |b: &Board| {
        let s = drilling(b);
        // Holes of one depth stay one row, with the weakest of both.
        assert_eq!(s.rows.len(), 1);
        assert_eq!(s.rows[0].depth_provenance, s.depth_provenance);
        s.depth_provenance
    };
    assert_eq!(known(&b), Inferred);
    b.fabrication.thickness = Some(mm(1.4));
    assert_eq!(known(&b), Stated);
    b.fabrication.thickness = None;
    b.stackup = stack();
    assert_eq!(known(&b), Stated);
    let record = |span| HoleRecord {
        plating: Evidence::Stated,
        span,
        basis: DiameterBasis::Finished,
        ..HoleRecord::new(Owner::Hole(1))
    };
    b.fabrication.holes = vec![record(Evidence::Inferred)];
    assert_eq!(known(&b), Inferred);
    // A hole of unknown layers has no depth, and takes nothing from what is known of the others.
    b.fabrication.holes = vec![record(Evidence::Unknown)];
    let s = drilling(&b);
    let rows: Vec<_> = s.rows.iter().map(|r| r.depth_provenance).collect();
    assert_eq!(rows, [Stated, Unavailable]);
    assert_eq!((s.depth_provenance, s.unknown_depth), (Stated, 1));
}

/// PV-STAT-13.9, 21.13: what two holes have in common is no room twice, so the room and the solid parts are the board.
#[test]
fn room_that_holes_share_counts_once() {
    let plates = |b: &mut Board| {
        for layer in b.copper_layers() {
            b.graphics.push(area(layer, rect(0.0, 0.0, 40.0, 30.0)));
        }
    };
    let whole = |b: &Board| {
        let options = StatisticsOptions::default();
        let measured = Measurements::new(b, &options);
        let details = DetailOptions::default();
        let solid = measured.mass(&details).volume_mm3.expect("a volume");
        solid + measured.drilling(&details).void_mm3.expect("a room")
    };
    let mut b = board(4);
    b.outlines = vec![rect(0.0, 0.0, 40.0, 30.0)];
    b.stackup = stack();
    plates(&mut b);
    let solid = whole(&with_one_hole(&b));
    let inner = Layer::Copper(1);
    // A counterbore, a third hole beside it over both, and two holes that only meet in the middle of the board.
    b.holes = vec![
        hole(10.0, 10.0, 3.0, false),
        Hole {
            span: Some(span(TOP, inner)),
            ..hole(10.0, 10.0, 6.0, false)
        },
        Hole {
            span: Some(span(TOP, TOP)),
            ..hole(13.0, 10.0, 4.0, false)
        },
        Hole {
            span: Some(span(TOP, inner)),
            ..hole(25.0, 10.0, 2.0, false)
        },
        Hole {
            span: Some(span(inner, BOTTOM)),
            ..hole(26.0, 10.0, 2.0, false)
        },
    ];
    near(whole(&b), solid, 1e-2);

    // Without a stack-up two slots that cross share their middle over the declared thickness.
    b.stackup.clear();
    b.fabrication.thickness = Some(mm(2.0));
    b.holes = vec![
        slot(20.0, 20.0, 1.0, 5.0, 0.0),
        slot(20.0, 20.0, 1.0, 5.0, 90.0),
    ];
    let one = disc(1.0) + 4.0;
    near(drilling(&b).void_mm3, 2.0 * (2.0 * one - 1.0), 1e-2);
}

fn with_one_hole(b: &Board) -> Board {
    let mut b = b.clone();
    b.holes = vec![hole(35.0, 25.0, 1.0, false)];
    b
}
