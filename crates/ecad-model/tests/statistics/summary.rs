//! Areas, holes and layers of boards small enough to work out by hand (`specs/STATISTICS.md`).

use ecad_model::board::{
    Drill, Graphic, Hole, Pad, PadKind, PadShape, StackRegion, Track, Via, ViaMask, ViaProtection,
    Zone,
};
use ecad_model::geometry::{Coord, Dash, Polygon, Shape, Size, Stroke, Text, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::stackup::{DielectricKind, Stackup};
use ecad_model::statistics::{
    BoardStatistics, BuildPart, DetailOptions, DetailedStatistics, FinishedThickness, HolesToPlug,
    Measurements, Provenance, StatisticsOptions, Surface, ThicknessSource, both_sides,
};
use ecad_model::{Board, Owner};

use crate::common::{BOTTOM, MASK, SILK, TOP, area, at, disc, near, rect};

/// A board of 20 mm by 10 mm with mask and silkscreen layers.
fn board(copper: u8) -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 20.0, 10.0)],
        layers: [MASK, SILK, Layer::SolderMask(Side::Bottom)]
            .map(|l| LayerInfo::new(l, l.key()))
            .to_vec(),
        ..Board::new(copper)
    }
}

#[track_caller]
fn close(value: f64, expected: f64) {
    near(value, expected, 1e-3);
}

#[track_caller]
fn split(surface: Option<Surface>, covered: f64, uncovered: f64) {
    let surface = surface.expect("a surface");
    close(surface.covered_mm2, covered);
    close(surface.uncovered_mm2.expect("an outline"), uncovered);
}

fn copper(statistics: &BoardStatistics, layer: Layer) -> Option<Surface> {
    let mut found = statistics.copper.iter().filter(|c| c.layer == layer);
    found.next().and_then(|c| c.surface)
}

/// PV-STAT-1.1, 1.2: copper that overlaps counts once, and what is off the board does not count.
#[test]
fn overlapping_copper_counts_once_and_only_on_the_board() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(1.0, 1.0, 4.0, 4.0)));
    b.graphics.push(area(TOP, rect(3.0, 1.0, 4.0, 4.0)));
    b.graphics.push(area(TOP, rect(18.0, 0.0, 5.0, 10.0)));
    let s = BoardStatistics::of(&b);
    close(s.board_mm2.unwrap(), 200.0);
    split(copper(&s, TOP), 24.0 + 20.0, 156.0);
    split(copper(&s, BOTTOM), 0.0, 200.0);
    assert_eq!(s.copper.len(), 2);
    assert!(s.notes.is_empty(), "{:?}", s.notes);
}

/// PV-STAT-1.1: the board is what lies inside the outlines and outside the cut-outs.
#[test]
fn cutouts_are_not_board() {
    let mut b = board(2);
    b.cutouts.push(rect(5.0, 2.0, 3.0, 2.0));
    b.graphics.push(area(TOP, rect(0.0, 0.0, 20.0, 10.0)));
    let s = BoardStatistics::of(&b);
    close(s.board_mm2.unwrap(), 194.0);
    split(copper(&s, TOP), 194.0, 0.0);
}

/// PV-STAT-1.3: clear artwork takes away what came before it and nothing later.
#[test]
fn clear_artwork_erases_only_what_came_before() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(0.0, 0.0, 10.0, 10.0)));
    b.graphics.push(Graphic {
        clear: true,
        ..area(TOP, rect(2.0, 2.0, 4.0, 4.0))
    });
    b.graphics.push(area(TOP, rect(3.0, 3.0, 1.0, 1.0)));
    // It lies apart from the clear one and stays whole.
    b.graphics.push(area(TOP, rect(12.0, 0.0, 1.0, 1.0)));
    let s = BoardStatistics::of(&b);
    split(copper(&s, TOP), 100.0 - 16.0 + 2.0, 200.0 - 86.0);
}

/// PV-STAT-1.2: every kind of copper counts: tracks, pads, vias, fills with holes and circles.
#[test]
fn each_kind_of_copper_counts() {
    let mut b = board(2);
    let line = Shape::Line {
        start: at(2.0, 1.0),
        end: at(7.0, 1.0),
    };
    b.tracks.push(Track::new(TOP, mm(0.5), line));
    b.pads.push(Pad {
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(1.0)),
        position: at(4.0, 4.0),
        rotation: 30.0,
        copper: Some(LayerSpan::on(TOP)),
        ..Pad::default()
    });
    b.vias.push(Via::new(at(10.0, 5.0), mm(0.8), mm(0.4)));
    let mut zone = Zone::new(TOP, rect(12.0, 1.0, 6.0, 6.0));
    zone.fill.push(Polygon {
        outline: rect(12.0, 1.0, 6.0, 6.0),
        holes: vec![rect(13.0, 2.0, 1.0, 1.0)],
    });
    b.zones.push(zone);
    let ring = Shape::Circle {
        center: at(10.0, 8.0),
        radius: mm(1.0),
    };
    let stroke = Stroke {
        width: mm(0.2),
        ..Stroke::default()
    };
    b.graphics.push(Graphic::new(TOP, ring, stroke));
    let s = BoardStatistics::of(&b);
    let expected = 2.5 + disc(0.5) + 2.0 + disc(0.8) - disc(0.4) + 35.0 + disc(2.2) - disc(1.8);
    split(copper(&s, TOP), expected, 200.0 - disc(0.4) - expected);
    split(copper(&s, BOTTOM), disc(0.8) - disc(0.4), 200.0 - disc(0.8));
}

/// PV-STAT-1.4: without the holes taken out the areas are those of the artwork.
#[test]
fn holes_can_stay_in_the_areas() {
    let mut b = board(2);
    b.vias.push(Via::new(at(10.0, 5.0), mm(0.8), mm(0.4)));
    let options = StatisticsOptions {
        subtract_holes: false,
        ..StatisticsOptions::default()
    };
    let s = BoardStatistics::with(&b, &options);
    split(copper(&s, TOP), disc(0.8), 200.0 - disc(0.8));
    split(s.solder_mask[0], 200.0, 0.0);
}

/// PV-STAT-1.4: a cap is plated over the ends of a hole, and an inner layer still has the hole.
#[test]
fn a_cap_closes_the_outer_copper() {
    let mut b = board(3);
    let mut via = Via::new(at(10.0, 5.0), mm(0.8), mm(0.4));
    (via.protection.filled, via.protection.capped) = (true, true);
    b.vias.push(via);
    let s = BoardStatistics::of(&b);
    split(copper(&s, TOP), disc(0.8), 200.0 - disc(0.8));
    split(
        copper(&s, Layer::Copper(1)),
        disc(0.8) - disc(0.4),
        200.0 - disc(0.8),
    );
}

/// PV-STAT-1.5: a negative plane is the board less what is drawn, the antipads and the holes.
#[test]
fn a_negative_plane_is_what_is_left() {
    let mut b = board(3);
    let plane = Layer::Copper(1);
    b.negative_planes.push(plane);
    b.plane_clearance = Some(mm(0.3));
    b.graphics.push(area(plane, rect(0.0, 0.0, 1.0, 10.0)));
    b.vias.push(Via::new(at(10.0, 5.0), mm(0.8), mm(0.4)));
    let s = BoardStatistics::of(&b);
    split(
        copper(&s, plane),
        190.0 - disc(1.0),
        10.0 + disc(1.0) - disc(0.4),
    );
    b.outlines.clear();
    let s = BoardStatistics::of(&b);
    assert_eq!(copper(&s, plane), None);
    assert_eq!(copper(&s, TOP).unwrap().uncovered_mm2, None);
}

/// PV-STAT-1.7: a layer that an area of the board lacks has no copper and no board there.
#[test]
fn a_layer_ends_where_the_stack_of_a_region_lacks_it() {
    let mut b = board(2);
    let row = |layer| StackEntry {
        layer: Some(layer),
        material: StackMaterial::Copper,
        thickness: 35_000,
        ..StackEntry::default()
    };
    b.stack_regions.push(StackRegion {
        polygon: Polygon::simple(rect(15.0, 0.0, 5.0, 10.0)),
        layers: vec![row(TOP)],
        materials: Vec::new(),
        name: String::new(),
        stack_name: String::new(),
        is_flex: true,
        top: 100_000,
        bottom: -100_000,
    });
    for layer in [TOP, BOTTOM] {
        b.graphics.push(area(layer, rect(0.0, 0.0, 20.0, 5.0)));
    }
    let s = BoardStatistics::of(&b);
    split(copper(&s, TOP), 100.0, 100.0);
    split(copper(&s, BOTTOM), 75.0, 75.0);
}

/// PV-STAT-2.1, 2.2: the copper that a mask opening shows, and the mask around the openings.
#[test]
fn exposed_copper_is_what_the_openings_show() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(0.0, 0.0, 10.0, 10.0)));
    // Half of this opening is over copper, and the pad opens the mask 0.1 mm around it.
    b.graphics.push(area(MASK, rect(9.0, 1.0, 2.0, 1.0)));
    b.pads.push(Pad {
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        position: at(15.0, 5.0),
        copper: Some(LayerSpan::on(TOP)),
        mask: [true, false],
        mask_margin: Some(mm(0.1)),
        ..Pad::default()
    });
    let s = BoardStatistics::of(&b);
    split(s.exposed_copper[0], 2.0, 198.0);
    split(s.solder_mask[0], 200.0 - 2.0 - 1.44, 3.44);
    split(s.exposed_copper[1], 0.0, 200.0);
    split(s.solder_mask[1], 200.0, 0.0);
    split(both_sides(s.solder_mask), 396.56, 3.44);
}

/// PV-STAT-2.3: mask runs over a tented via and not over an open one or an unplated hole.
#[test]
fn mask_covers_tented_holes_only() {
    let mut b = board(2);
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.8), mm(0.4)));
    let mut open = Via::new(at(10.0, 5.0), mm(0.8), mm(0.4));
    open.mask[0] = ViaMask::Open { diameter: mm(1.0) };
    b.vias.push(open);
    b.holes.push(Hole {
        position: at(15.0, 5.0),
        drill: Drill {
            diameter: mm(3.0),
            ..Drill::default()
        },
        ..Hole::default()
    });
    let s = BoardStatistics::of(&b);
    split(
        s.solder_mask[0],
        200.0 - disc(1.0) - disc(3.0),
        disc(1.0) - disc(0.4),
    );
    split(
        s.exposed_copper[0],
        disc(0.8) - disc(0.4),
        200.0 - disc(3.0) - disc(0.8),
    );
}

/// PV-STAT-2.4: artwork that shows the mask itself, or the places without ink, is turned round.
#[test]
fn inverted_artwork_is_turned_round() {
    let mut b = board(2);
    b.graphics.push(area(TOP, rect(0.0, 0.0, 20.0, 10.0)));
    b.graphics.push(area(MASK, rect(0.0, 0.0, 20.0, 9.0)));
    let options = StatisticsOptions {
        inverted: vec![MASK, SILK],
        ..StatisticsOptions::default()
    };
    let s = BoardStatistics::with(&b, &options);
    split(s.silkscreen[0], 200.0, 0.0);
    split(s.solder_mask[0], 180.0, 20.0);
    split(s.exposed_copper[0], 20.0, 180.0);
}

/// PV-STAT-2.5, 2.6: a silkscreen without ink is 0, and a layer that the source lacks is unknown.
#[test]
fn a_missing_layer_is_unknown_and_not_empty() {
    let mut b = board(2);
    b.graphics.push(area(SILK, rect(19.0, 0.0, 5.0, 1.0)));
    let s = BoardStatistics::of(&b);
    split(s.silkscreen[0], 1.0, 199.0);
    assert_eq!(s.silkscreen[1], None);
    assert_eq!(both_sides(s.silkscreen), None);
    b.graphics.clear();
    split(BoardStatistics::of(&b).silkscreen[0], 0.0, 200.0);
    b.layers.clear();
    let s = BoardStatistics::of(&b);
    assert_eq!((s.solder_mask, s.exposed_copper), ([None; 2], [None; 2]));
}

/// PV-STAT-3.3: a drill file rounds the ends of a turned slot, and the slot stays one size.
#[test]
fn slots_that_differ_by_rounding_are_one_row() {
    let mut b = board(2);
    let lengths = [2_030_000, 2_029_428, 2_030_920, 2_040_000];
    for (x, length) in [2.0, 6.0, 10.0, 14.0].into_iter().zip(lengths) {
        b.holes.push(Hole {
            position: at(x, 5.0),
            drill: Drill {
                diameter: mm(1.02),
                slot_length: Some(length),
                ..Drill::default()
            },
            ..Hole::default()
        });
    }
    let s = BoardStatistics::of(&b);
    let counts: Vec<_> = s.drills.iter().map(|d| (d.slot_length, d.count)).collect();
    assert_eq!(counts, [(Some(2_030_000), 3), (Some(2_040_000), 1)]);
}

/// PV-STAT-3.1, 3.2: holes are counted by size, plating and layers, and one drilled twice counts once.
#[test]
fn holes_are_counted_by_size_plating_and_layers() {
    let mut b = board(4);
    for x in [1.0, 2.0, 3.0] {
        b.vias.push(Via::new(at(x, 1.0), mm(0.6), mm(0.3)));
    }
    b.vias.push(b.vias[0].clone());
    let blind = LayerSpan {
        from: TOP,
        to: Layer::Copper(1),
    };
    b.vias.push(Via {
        span: blind,
        ..Via::new(at(4.0, 1.0), mm(0.6), mm(0.3))
    });
    let slot = |slot_length, plated| Drill {
        diameter: mm(1.0),
        slot_length,
        plated,
        ..Drill::default()
    };
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        position: at(8.0, 5.0),
        size: Size::new(mm(3.0), mm(2.0)),
        drill: Some(slot(Some(mm(2.0)), true)),
        ..Pad::default()
    });
    b.holes.push(Hole {
        position: at(12.0, 5.0),
        // As long as it is wide, so round.
        drill: slot(Some(mm(1.0)), false),
        ..Hole::default()
    });
    let s = BoardStatistics::of(&b);
    let found: Vec<_> = s
        .drills
        .iter()
        .map(|d| (d.diameter, d.slot_length, d.plated, d.span, d.count))
        .collect();
    assert_eq!(
        found,
        [
            (mm(0.3), None, true, LayerSpan::THROUGH, 3),
            (mm(1.0), Some(mm(2.0)), true, LayerSpan::THROUGH, 1),
            (mm(0.3), None, true, blind, 1),
            (mm(1.0), None, false, LayerSpan::THROUGH, 1),
        ]
    );
    assert_eq!(
        s.drills[0].holes,
        [Owner::Via(0), Owner::Via(1), Owner::Via(2)]
    );
    assert_eq!(s.drills[3].holes, [Owner::Hole(0)]);
}

/// PV-STAT-4.1, 4.2, 4.3: filled and plugged holes, with their depth from the stack-up.
#[test]
fn holes_to_plug_have_the_volume_of_their_depth() {
    let mut b = board(4);
    let closed = |x: f64, span, protection| Via {
        span,
        protection,
        ..Via::new(at(x, 5.0), mm(0.6), mm(0.3))
    };
    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    let plugged = ViaProtection {
        plugged: [true, false],
        ..ViaProtection::default()
    };
    let covered = ViaProtection {
        covered: [true; 2],
        ..ViaProtection::default()
    };
    let blind = LayerSpan {
        from: TOP,
        to: Layer::Copper(1),
    };
    b.vias = vec![
        closed(1.0, LayerSpan::THROUGH, filled),
        closed(2.0, LayerSpan::THROUGH, covered),
        closed(3.0, blind, plugged),
        closed(4.0, LayerSpan::THROUGH, ViaProtection::default()),
    ];
    // Without a stack-up the depth of the blind via is unknown, and so is the sum.
    let plug = BoardStatistics::of(&b).to_plug.unwrap();
    let owners: Vec<_> = plug.holes.iter().map(|h| h.owner).collect();
    assert_eq!(owners, [Owner::Via(0), Owner::Via(2)]);
    assert_eq!(plug.holes[0].depth, Some(mm(1.6)));
    assert_eq!((plug.holes[1].depth, plug.volume_mm3), (None, None));

    let stack = Stackup::standard(4, mm(1.6));
    b.stackup = stack.layers.into_iter().map(|l| l.entry).collect();
    let prepreg = b.stackup[3].thickness;
    let plug = BoardStatistics::of(&b).to_plug.unwrap();
    // The solder mask is not part of the hole.
    let depths = [mm(1.58), 70_000 + prepreg];
    assert_eq!([plug.holes[0].depth, plug.holes[1].depth], depths.map(Some));
    let volume = disc(0.3) * (depths[0] + depths[1]) as f64 / 1e6;
    assert!((plug.volume_mm3.unwrap() - volume).abs() < 1e-9);
}

/// PV-STAT-4.4: nothing said about closed holes is not the same as none to plug.
#[test]
fn unknown_plugging_is_not_an_empty_list() {
    let mut b = board(2);
    b.vias.push(Via::new(at(1.0, 5.0), mm(0.6), mm(0.3)));
    assert_eq!(BoardStatistics::of(&b).to_plug, None);
    b.vias[0].protection.covered = [true; 2];
    let plug = BoardStatistics::of(&b).to_plug.unwrap();
    assert_eq!((plug.holes.len(), plug.volume_mm3), (0, Some(0.0)));
    assert!(plug.volume_mm3.unwrap().is_sign_positive());
}

/// PV-STAT-5.1: the thickness says where it comes from.
#[test]
fn the_thickness_says_where_it_comes_from() {
    let mut b = board(2);
    b.thickness = mm(0.8);
    let of = |b: &Board| {
        let t = BoardStatistics::of(b).thickness;
        (t.value, t.source)
    };
    assert_eq!(of(&b), (mm(0.8), ThicknessSource::Board));
    let stack = Stackup::standard(2, mm(1.0));
    b.stackup = stack.layers.into_iter().map(|l| l.entry).collect();
    assert_eq!(of(&b), (mm(1.0), ThicknessSource::Stackup));
    // The thickness of one layer is missing, so the layers do not add up to the board.
    b.stackup[3].thickness = 0;
    assert_eq!(of(&b), (mm(0.8), ThicknessSource::Board));
    b.thickness = 0;
    assert_eq!(of(&b), (mm(1.6), ThicknessSource::Assumed));
}

fn entries(stack: Stackup) -> Vec<StackEntry> {
    stack.layers.into_iter().map(|l| l.entry).collect()
}

fn thickness(b: &Board) -> FinishedThickness {
    BoardStatistics::of(b).thickness
}

/// PV-STAT-5.4: 1.6 mm that the source declares is stated, and 1.6 mm that a reader put is assumed.
#[test]
fn a_declared_usual_thickness_is_told_from_the_default() {
    let mut b = board(2);
    let of = |b: &Board| {
        let t = thickness(b);
        (t.value, t.source, t.provenance, t.declared, t.estimate)
    };
    let (usual, assumed) = (mm(1.6), Provenance::Assumed);
    let expected = (usual, ThicknessSource::Assumed, assumed, None, Some(usual));
    assert_eq!(of(&b), expected);
    b.thickness = 0;
    assert_eq!(of(&b), expected);
    b.fabrication.thickness = Some(usual);
    let stated = Provenance::Stated;
    let expected = (usual, ThicknessSource::Board, stated, Some(usual), None);
    assert_eq!(of(&b), expected);
    // Another thickness is no fallback, but no record says that the source states it.
    b.fabrication.thickness = None;
    b.thickness = mm(0.8);
    let inferred = Provenance::Inferred;
    let expected = (
        mm(0.8),
        ThicknessSource::Board,
        inferred,
        Some(mm(0.8)),
        None,
    );
    assert_eq!(of(&b), expected);
}

/// PV-STAT-5.1, 5.4: a sum with a thickness that the reader put is an estimate, and gives way to a declared one.
#[test]
fn a_sum_with_an_assumed_dielectric_is_an_estimate() {
    use Provenance::{Assumed, Stated, Unavailable};
    let mut b = board(2);
    b.stackup = entries(Stackup::standard(2, mm(1.6)));
    let sum: i64 = b.stackup.iter().map(|e| e.thickness).sum();
    let core = b.stackup[3].thickness;
    b.thickness = sum;
    b.fabrication.assumed_layers = vec![3];
    let t = thickness(&b);
    assert_eq!((t.value, t.source), (sum, ThicknessSource::Assumed));
    assert_eq!(t.provenance, Assumed);
    assert_eq!((t.declared, t.stackup), (None, None));
    assert_eq!((t.partial, t.estimate), (Some(sum - core), Some(sum)));
    assert_eq!(t.layers_without_thickness, 1);
    let build = BoardStatistics::of(&b).build;
    let how: Vec<_> = build
        .layers
        .iter()
        .map(|l| l.thickness_provenance)
        .collect();
    let expected = [
        Unavailable,
        Stated,
        Stated,
        Assumed,
        Stated,
        Stated,
        Unavailable,
    ];
    assert_eq!(how, expected);
    // The declared thickness is better, and the estimate stays beside it.
    b.fabrication.thickness = Some(mm(1.55));
    let t = thickness(&b);
    assert_eq!((t.value, t.source), (mm(1.55), ThicknessSource::Board));
    assert_eq!((t.provenance, t.estimate), (Stated, Some(sum)));
    // An assumed solder mask is left out, and the source gives all of the structure.
    b.fabrication.thickness = None;
    b.fabrication.assumed_layers = vec![1];
    let t = thickness(&b);
    let rest = sum - b.stackup[1].thickness;
    assert_eq!(
        (t.provenance, t.stackup, t.estimate),
        (Stated, Some(rest), None)
    );
    assert_eq!((t.declared, t.layers_without_thickness), (None, 1));
}

/// PV-STAT-5.1: usual thicknesses of the solder masks alone do not put the stack-up in doubt.
#[test]
fn an_assumed_mask_leaves_the_structure_known() {
    let mut b = board(2);
    b.stackup = entries(Stackup::standard(2, mm(1.22)));
    b.fabrication.assumed_layers = vec![1, 5];
    b.fabrication.thickness = Some(mm(1.6));
    let t = thickness(&b);
    assert_eq!((t.value, t.source), (mm(1.2), ThicknessSource::Stackup));
    assert_eq!((t.stackup, t.declared), (Some(mm(1.2)), Some(mm(1.6))));
    assert_eq!((t.partial, t.layers_without_thickness), (None, 2));
}

/// PV-STAT-5.4: the declared thickness and that of a complete stack-up are both there when they differ.
#[test]
fn a_declared_thickness_stands_beside_that_of_the_stackup() {
    let mut b = board(2);
    b.stackup = entries(Stackup::standard(2, mm(1.5)));
    b.fabrication.thickness = Some(mm(1.6));
    let t = thickness(&b);
    assert_eq!((t.value, t.source), (mm(1.5), ThicknessSource::Stackup));
    assert_eq!((t.declared, t.stackup), (Some(mm(1.6)), Some(mm(1.5))));
    let stated = Provenance::Stated;
    assert_eq!((t.provenance, t.declared_provenance), (stated, stated));
    assert_eq!((t.partial, t.estimate), (None, None));
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let details = measured.construction(&DetailOptions::default());
    assert_eq!(details.declared_mm, Some(1.6));
    // The masks of 10 µm are not structural.
    let difference = details.declared_to_structural.unwrap();
    assert!((difference.difference_um - 120.0).abs() < 1e-6);
}

/// PV-STAT-5.5, 4.2: the sum of a stack-up that lacks a layer is partial. It is neither declared nor an estimate, and no
/// hole has it as its depth.
#[test]
fn a_sum_that_lacks_a_layer_is_partial() {
    let mut b = board(2);
    b.stackup = entries(Stackup::standard(2, mm(1.6)));
    b.stackup[3].thickness = 0;
    // Two foils of 35 µm and two masks of 10 µm, as a reader adds them up.
    b.thickness = 90_000;
    let mut via = Via::new(at(1.0, 5.0), mm(0.6), mm(0.3));
    via.protection.filled = true;
    b.vias.push(via);
    let s = BoardStatistics::of(&b);
    let t = s.thickness;
    assert_eq!((t.value, t.source), (90_000, ThicknessSource::Assumed));
    assert_eq!((t.partial, t.layers_without_thickness), (Some(90_000), 1));
    assert_eq!((t.declared, t.stackup, t.estimate), (None, None, None));
    let plug = s.to_plug.unwrap();
    assert_eq!((plug.holes[0].depth, plug.volume_mm3), (None, None));
    let measured = Measurements::new(&b, &StatisticsOptions::default());
    let drilling = measured.drilling(&DetailOptions::default());
    assert_eq!((drilling.unknown_depth, drilling.depth_mm), (1, None));
}

/// PV-STAT-4.5: the volume of holes with a known depth is apart from estimates and from holes without a depth.
#[test]
fn estimated_plugs_are_apart_from_known_ones() {
    let mut b = board(4);
    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    let inner = |a, b| LayerSpan {
        from: Layer::Copper(a),
        to: Layer::Copper(b),
    };
    let via = |x: f64, span| Via {
        span,
        protection: filled,
        ..Via::new(at(x, 5.0), mm(0.6), mm(0.3))
    };
    b.vias = vec![via(1.0, LayerSpan::THROUGH), via(3.0, inner(1, 2))];
    let plug = |b: &Board| BoardStatistics::of(b).to_plug.unwrap();
    let close = |found: Option<f64>, depth: f64| {
        let found = found.unwrap();
        assert!((found - disc(0.3) * depth).abs() < 1e-9, "{found}");
    };
    // No stack-up: the usual thickness for the through hole and nothing for the buried one.
    let p = plug(&b);
    let how: Vec<_> = p.holes.iter().map(|h| h.provenance).collect();
    assert_eq!(how, [Provenance::Assumed, Provenance::Unavailable]);
    assert_eq!((p.volume_mm3, p.known_volume_mm3), (None, None));
    assert_eq!(
        (p.provenance, p.unknown_depth),
        (Provenance::Unavailable, 1)
    );
    close(p.estimated_volume_mm3, 1.6);
    let notes = BoardStatistics::of(&b).notes;
    let note = notes
        .iter()
        .find(|n| n.code == "model.statistics.plug-depth");
    assert_eq!(note.and_then(|n| n.count), Some(1));

    // The reader put the upper prepreg: only the through hole passes it.
    b.stackup = entries(Stackup::standard(4, mm(1.6)));
    b.thickness = mm(1.6);
    b.fabrication.assumed_layers = vec![3];
    let core = 70_000 + b.stackup[5].thickness;
    let p = plug(&b);
    let how: Vec<_> = p.holes.iter().map(|h| h.provenance).collect();
    assert_eq!(how, [Provenance::Assumed, Provenance::Stated]);
    assert_eq!((p.provenance, p.unknown_depth), (Provenance::Assumed, 0));
    let core = core as f64 / 1e6;
    close(p.known_volume_mm3, core);
    close(p.estimated_volume_mm3, 1.58);
    close(p.volume_mm3, 1.58 + core);

    // All of it is stated.
    b.fabrication.assumed_layers.clear();
    let p = plug(&b);
    assert_eq!(p.provenance, Provenance::Stated);
    assert_eq!(
        (p.known_volume_mm3, p.estimated_volume_mm3),
        (p.volume_mm3, None)
    );
}

/// PV-STAT-4.5: a plug in a hole whose layers the reader only took for granted is an estimate.
#[test]
fn a_plug_with_an_assumed_span_is_an_estimate() {
    use ecad_model::fabrication::{Evidence, HoleRecord};
    let mut b = board(4);
    b.stackup = entries(Stackup::standard(4, mm(1.6)));
    b.holes.push(Hole {
        position: at(5.0, 5.0),
        drill: Drill {
            diameter: mm(0.3),
            plated: true,
            ..Drill::default()
        },
        protection: ViaProtection {
            filled: true,
            ..ViaProtection::default()
        },
        ..Hole::default()
    });
    for (evidence, expected) in [
        (Evidence::Stated, Provenance::Stated),
        (Evidence::Inferred, Provenance::Inferred),
        (Evidence::Unknown, Provenance::Assumed),
    ] {
        b.fabrication.holes = vec![HoleRecord {
            span: evidence,
            ..HoleRecord::new(Owner::Hole(0))
        }];
        let plug = BoardStatistics::of(&b).to_plug.unwrap();
        assert_eq!(plug.holes[0].depth, Some(mm(1.58)));
        assert_eq!(plug.provenance, expected);
    }
}

/// PV-STAT-5.2, 5.3: each layer of the build is a foil, clad copper, a core, a prepreg or a coating.
#[test]
fn the_build_tells_foils_cores_and_prepregs() {
    use BuildPart::{CladCopper, Core, Dielectric, Foil, Prepreg, Silkscreen, SolderMask};
    let mut b = board(4);
    let parts = |b: &Board| -> Vec<BuildPart> {
        let build = BoardStatistics::of(b).build;
        build.layers.iter().map(|l| l.part).collect()
    };
    let four = [
        Silkscreen, SolderMask, Foil, Prepreg, CladCopper, Core, CladCopper, Prepreg, Foil,
        SolderMask, Silkscreen,
    ];
    assert_eq!(parts(&b), four);
    assert!(BoardStatistics::of(&b).build.assumed);

    b.stackup = Stackup::standard(4, mm(1.6))
        .layers
        .into_iter()
        .map(|l| l.entry)
        .collect();
    b.stackup[5].substance = "FR408HR".into();
    let build = BoardStatistics::of(&b).build;
    assert!(!build.assumed);
    assert_eq!(build.layers[5].entry.substance, "FR408HR");
    assert_eq!(build.layers[5].entry.kind, Some(DielectricKind::Core));
    assert!((build.layers[2].copper_ounces.unwrap() - 1.0).abs() < 0.01);
    for entry in &mut b.stackup {
        entry.kind = None;
    }
    assert_eq!(parts(&b)[2..5], [Foil, Dielectric, Foil]);
}

/// PV-STAT-1.6: what has no area here is in the notes, with its layer and number.
#[test]
fn what_is_left_out_is_noted() {
    let mut b = board(2);
    let line = |width, dash| {
        let shape = Shape::Line {
            start: at(1.0, 1.0),
            end: at(5.0, 1.0),
        };
        let stroke = Stroke {
            width,
            dash,
            ..Stroke::default()
        };
        Graphic::new(SILK, shape, stroke)
    };
    b.graphics = vec![line(0, Dash::Solid), line(mm(0.2), Dash::Dash)];
    let text =
        |words: &str| ecad_model::board::BoardText::new(SILK, Text::new(words, at(1.0, 1.0)));
    b.texts = vec![text("R1"), text("R2"), text(" ")];
    b.zones.push(Zone::new(TOP, rect(1.0, 1.0, 5.0, 5.0)));
    let notes = BoardStatistics::of(&b).notes;
    let found: Vec<_> = notes
        .iter()
        .map(|n| (n.code.as_str(), n.count, n.layer.as_deref()))
        .collect();
    let silk = Some("top_silkscreen");
    assert_eq!(
        found,
        [
            (
                "model.statistics.unfilled-zone",
                Some(1),
                Some("top_copper")
            ),
            ("model.statistics.text", Some(2), silk),
            ("model.statistics.no-width", Some(1), silk),
            ("model.statistics.line-style", Some(1), silk),
        ]
    );
}

/// PV-STAT-6.1: saved as JSON and read back.
#[cfg(feature = "serde")]
#[test]
fn statistics_are_saved_as_json() {
    let mut b = board(2);
    b.vias.push(Via::new(at(1.0, 5.0), mm(0.6), mm(0.3)));
    b.vias[0].protection.filled = true;
    let s = BoardStatistics::of(&b);
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains(r#""holes":["via-0"]"#), "{json}");
    assert_eq!(serde_json::from_str::<BoardStatistics>(&json).unwrap(), s);
}

/// PV-STAT-6.2: a file from before provenance was told is read, and says that it is not told.
#[cfg(feature = "serde")]
#[test]
fn an_older_file_is_read() {
    let old = r#"{"value":1600000,"source":"board"}"#;
    let read: FinishedThickness = serde_json::from_str(old).unwrap();
    assert_eq!((read.value, read.source), (mm(1.6), ThicknessSource::Board));
    assert_eq!((read.declared, read.stackup), (None, None));
    assert_eq!(read.provenance, Provenance::Unavailable);

    let mut b = board(2);
    b.vias.push(Via::new(at(1.0, 5.0), mm(0.6), mm(0.3)));
    b.vias[0].protection.filled = true;
    let now = BoardStatistics::of(&b);
    let mut old = serde_json::to_value(&now).unwrap();
    old["thickness"] = serde_json::json!({"value": 1_600_000, "source": "assumed"});
    let mut drop = |at: &str, key: &str| {
        let part = old.pointer_mut(at).unwrap().as_object_mut().unwrap();
        assert!(part.remove(key).is_some(), "{at} {key}");
    };
    for key in [
        "provenance",
        "known_volume_mm3",
        "estimated_volume_mm3",
        "unknown_depth",
    ] {
        drop("/to_plug", key);
    }
    drop("/to_plug/holes/0", "provenance");
    drop("/build/layers/2", "thickness_provenance");
    let read: BoardStatistics = serde_json::from_value(old).unwrap();
    let plug = read.to_plug.unwrap();
    assert_eq!(plug.volume_mm3, now.to_plug.unwrap().volume_mm3);
    assert_eq!(plug.holes[0].provenance, Provenance::Unavailable);
}

/// PV-STAT-6.2: an older file did not count what is unknown, so its counts are 0 beside a hole without a depth.
#[cfg(feature = "serde")]
#[test]
fn an_older_file_has_no_count_of_unknown_depths() {
    let old = r#"{"holes":[{"owner":"via-0","position":{"x":0,"y":0},"diameter":300000,"slot_length":null,
        "span":{"from":{"kind":"copper","index":0},"to":{"kind":"copper","index":1}},
        "protection":{"filled":true,"capped":false,"plugged":[false,false],"covered":[false,false]},
        "depth":null,"volume_mm3":null}],"volume_mm3":null}"#;
    let read: HolesToPlug = serde_json::from_str(old).unwrap();
    assert_eq!((read.holes[0].depth, read.unknown_depth), (None, 0));
    assert_eq!(read.provenance, Provenance::Unavailable);
}

/// PV-BOARD-13.1, 13.5: the records of a source are saved with the board, and a board without any is read.
#[cfg(feature = "serde")]
#[test]
fn fabrication_records_are_saved() {
    let mut board = Board::new(2);
    let plain = serde_json::to_string(&board).unwrap();
    assert!(!plain.contains("fabrication"));
    assert_eq!(serde_json::from_str::<Board>(&plain).unwrap(), board);
    board.fabrication.thickness = Some(1_600_000);
    board
        .fabrication
        .holes
        .push(ecad_model::fabrication::HoleRecord {
            plating: ecad_model::fabrication::Evidence::Stated,
            tented: Some([true, false]),
            source: Some(0),
            ..ecad_model::fabrication::HoleRecord::new(Owner::Hole(0))
        });
    let saved = serde_json::to_string(&board).unwrap();
    assert_eq!(serde_json::from_str::<Board>(&saved).unwrap(), board);
}

/// PV-STAT-5.6: a stack-up with nothing between two copper layers is not complete, so its sum is a part of the board.
#[test]
fn a_missing_dielectric_leaves_the_thickness_partial() {
    let mut b = board(2);
    b.stackup = entries(Stackup::standard(2, mm(1.6)));
    let whole = thickness(&b);
    assert_eq!((whole.missing_dielectrics, whole.partial), (0, None));
    let core = b.stackup.remove(3).thickness;
    b.thickness = mm(1.2);
    let t = thickness(&b);
    assert_eq!((t.value, t.source), (mm(1.2), ThicknessSource::Board));
    assert_eq!(t.missing_dielectrics, 1);
    let rest = whole.stackup.map(|sum| sum - core);
    assert_eq!((t.stackup, t.partial), (None, rest));
}

/// PV-STAT-1.9: the round ends of a line have the area of their circle, and the line its width.
#[test]
fn round_line_ends_have_the_area_of_their_circle() {
    for width in [0.2, 1.0, 3.0] {
        let mut b = board(2);
        let shape = Shape::Line {
            start: at(5.0, 5.0),
            end: at(5.5, 5.0),
        };
        b.tracks.push(Track::new(TOP, mm(width), shape));
        let found = copper(&BoardStatistics::of(&b), TOP).unwrap().covered_mm2;
        near(found, 0.5 * width + disc(width), 1e-5);
    }
}

/// PV-STAT-1.7, 8.1: an area with a stack of its own has no copper on a layer that it lacks, with and without an outline.
#[test]
fn a_region_lacks_a_layer_without_an_outline_too() {
    let mut b = board(2);
    b.graphics.push(Graphic {
        net: Some(0),
        ..area(BOTTOM, rect(0.0, 0.0, 20.0, 10.0))
    });
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(15.0, 0.0, 5.0, 10.0)),
        layers: vec![StackEntry {
            layer: Some(TOP),
            material: StackMaterial::Copper,
            ..StackEntry::default()
        }],
        materials: Vec::new(),
        top: 0,
        bottom: 0,
    });
    for outlines in [b.outlines.clone(), Vec::new()] {
        b.outlines = outlines;
        let s = BoardStatistics::of(&b);
        close(copper(&s, BOTTOM).unwrap().covered_mm2, 150.0);
    }
}

/// PV-STAT-2.2: exposed copper of an unknown plane is unknown, and a side without a copper layer shows none.
#[test]
fn exposed_copper_of_an_unknown_plane_is_unknown() {
    let mut b = board(2);
    b.graphics.push(area(MASK, rect(1.0, 1.0, 2.0, 2.0)));
    b.negative_planes = [TOP].into_iter().collect();
    close(
        BoardStatistics::of(&b).exposed_copper[0]
            .unwrap()
            .covered_mm2,
        4.0,
    );
    b.outlines.clear();
    let s = BoardStatistics::of(&b);
    assert_eq!((copper(&s, TOP), s.exposed_copper[0]), (None, None));

    // A board with copper on top only.
    let mut b = board(1);
    b.graphics.push(area(
        Layer::SolderMask(Side::Bottom),
        rect(1.0, 1.0, 2.0, 2.0),
    ));
    let s = BoardStatistics::of(&b);
    assert_eq!(s.copper.len(), 1);
    close(s.exposed_copper[1].unwrap().covered_mm2, 0.0);
}

/// PV-STAT-5.1: a thickness at the end of the range is bounded as that of `Stackup::thickness`, without a panic.
#[test]
fn an_extreme_thickness_is_bounded_and_does_not_panic() {
    let foil = |layer| StackEntry {
        layer: Some(layer),
        material: StackMaterial::Copper,
        thickness: 35_000,
        ..StackEntry::default()
    };
    let core = StackEntry {
        material: StackMaterial::Dielectric,
        thickness: Coord::MAX,
        ..StackEntry::default()
    };
    let mut b = board(2);
    b.stackup = vec![foil(TOP), core.clone(), core, foil(BOTTOM)];
    b.vias.push(Via {
        protection: ViaProtection {
            filled: true,
            ..ViaProtection::default()
        },
        ..Via::new(at(3.0, 3.0), mm(0.6), mm(0.3))
    });
    let thickness = BoardStatistics::of(&b).thickness;
    assert_eq!(thickness.value, b.stack().thickness());
    assert_eq!(thickness.stackup, Some(Coord::MAX));
    let details = DetailedStatistics::of(&b);
    near(
        details.drilling.depth_mm.map(|d| d.max),
        Coord::MAX as f64 / 1e6,
        1.0,
    );
}
