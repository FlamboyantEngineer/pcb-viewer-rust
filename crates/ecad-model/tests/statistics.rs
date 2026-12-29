//! Areas, holes and layers of boards small enough to work out by hand (`specs/STATISTICS.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{
    Drill, Graphic, Hole, Pad, PadKind, PadShape, StackRegion, Track, Via, ViaMask, ViaProtection,
    Zone,
};
use ecad_model::geometry::{Contour, Dash, Point, Polygon, Shape, Size, Stroke, Text, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry, StackMaterial};
use ecad_model::stackup::{DielectricKind, Stackup};
use ecad_model::statistics::{
    BoardStatistics, BuildPart, StatisticsOptions, Surface, ThicknessSource, both_sides,
};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
const MASK: Layer = Layer::SolderMask(Side::Top);
const SILK: Layer = Layer::Silkscreen(Side::Top);

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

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

fn area(layer: Layer, contour: Contour) -> Graphic {
    Graphic {
        filled: true,
        ..Graphic::new(
            layer,
            Shape::Polygon(Polygon::simple(contour)),
            Stroke {
                width: -1,
                ..Stroke::default()
            },
        )
    }
}

fn disc(diameter: f64) -> f64 {
    PI * diameter * diameter / 4.0
}

#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 1e-3, "{value} is not {expected}");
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
        copper: Some(LayerSpan { from: TOP, to: TOP }),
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
        copper: Some(LayerSpan { from: TOP, to: TOP }),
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
