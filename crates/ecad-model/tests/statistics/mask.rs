//! Openings, webs and coverage of the solder mask, by hand (`specs/STATISTICS-MASK.md`).
use std::f64::consts::PI;

use ecad_model::board::{Drill, Graphic, Pad, PadShape, StackRegion, Track, Via, ViaMask};
use ecad_model::fabrication::{LandDefinition, LandRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, StackEntry, StackMaterial};
use ecad_model::statistics::mask::{MaskSide, MaskStatistics};
use ecad_model::statistics::{DetailOptions, Measurements, MinimumState, StatisticsOptions};
use ecad_model::{Board, Owner};

use crate::common::{MASK, TOP, area, at, codes, dot, hole, measured, near, rect};

#[track_caller]
fn close(value: f64, expected: f64) {
    near(value, expected, 1e-2);
}

/// A board of 20 mm by 10 mm with a solder mask on top.
fn board() -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 20.0, 10.0)],
        layers: vec![LayerInfo::new(MASK, "mask")],
        ..Board::new(2)
    }
}

fn of(board: &Board) -> MaskStatistics {
    Measurements::new(board, &StatisticsOptions::default()).mask(&DetailOptions::default())
}

#[track_caller]
fn top(board: &Board) -> MaskSide {
    of(board).sides[0].clone().expect("a solder mask on top")
}

/// A square surface pad with an opening that is larger by `margin` on every side.
fn pad(x: f64, y: f64, size: f64, margin: f64, net: Option<usize>) -> Pad {
    Pad {
        shape: PadShape::Rect,
        size: Size::new(mm(size), mm(size)),
        position: at(x, y),
        copper: Some(LayerSpan::on(TOP)),
        mask: [true, false],
        mask_margin: Some(mm(margin)),
        net,
        ..Pad::default()
    }
}

/// PV-STAT-17.1, 17.2: openings that touch are one, and only the part on the board counts.
#[test]
fn openings_are_connected_pieces_on_the_board() {
    let mut b = board();
    b.graphics.push(area(MASK, rect(2.0, 2.0, 2.0, 2.0)));
    b.graphics.push(area(MASK, rect(3.0, 2.0, 3.0, 2.0)));
    b.graphics.push(area(MASK, rect(19.0, 4.0, 3.0, 1.0)));
    b.graphics.push(area(MASK, rect(25.0, 4.0, 1.0, 1.0)));
    let s = top(&b);
    assert_eq!(s.opening_count, 2);
    close(s.opening_area_mm2, 9.0);
    let areas = s.opening_areas_mm2.unwrap();
    close(areas.min, 1.0);
    close(areas.max, 8.0);
    close(s.opening_perimeter_mm, 12.0 + 4.0);
}

/// PV-STAT-17.3, 17.4: how wide openings and the mask between them are, and where.
#[test]
fn openings_and_webs_have_widths() {
    let mut b = board();
    b.graphics.push(area(MASK, rect(2.0, 2.0, 1.0, 3.0)));
    b.graphics.push(area(MASK, rect(3.3, 2.0, 0.5, 3.0)));
    let s = top(&b);
    let places = measured(s.opening_widths.narrowest_um.as_ref(), 500.0);
    assert!(places.iter().all(|p| p.x >= mm(3.29) && p.x <= mm(3.81)));
    close(s.opening_widths.spread_um.unwrap().max, 1000.0);
    let [from, to] = measured(s.web_widths.narrowest_um.as_ref(), 300.0);
    assert_eq!(from.x.min(to.x), mm(3.0));
    assert_eq!(from.x.max(to.x), mm(3.3));
    let spread = s.web_widths.spread_um.unwrap();
    close(spread.min, 300.0);
    // The two sides of the web, 3 mm each.
    let row = s.web_widths.intervals_um.iter().find(|i| i.count > 0);
    let row = row.unwrap();
    assert_eq!((row.from, row.to), (300.0, Some(400.0)));
    assert!((row.weight - 6.0).abs() < 0.3, "{row:?}");
}

/// PV-STAT-17.4: the web between two round openings is measured where they are nearest.
#[test]
fn the_web_of_round_openings_is_exact() {
    let mut b = board();
    b.graphics.push(dot(MASK, 5.0, 5.0, 1.0));
    b.graphics.push(dot(MASK, 6.0, 5.75, 1.0));
    let narrowest = top(&b).web_widths.narrowest_um.unwrap();
    // The chords of a circle are at most 1 um from it.
    assert!((narrowest.value - 250.0).abs() < 2.0, "{narrowest:?}");
}

/// PV-STAT-17.4: a cut-out or an open unplated hole between two openings leaves no web, and nor does the outside.
#[test]
fn a_gap_without_mask_is_no_web() {
    let mut b = board();
    b.graphics.push(area(MASK, rect(2.0, 2.0, 1.0, 1.0)));
    b.graphics.push(area(MASK, rect(4.0, 2.0, 1.0, 1.0)));
    b.cutouts.push(rect(3.2, 1.0, 0.6, 3.0));
    let s = top(&b);
    assert_eq!(s.web_widths.narrowest_um, None);
    assert_eq!(s.web_widths.spread_um, None);

    // It can lie nearer to one of the two, or start at the opening.
    for x in [3.0, 3.05, 3.1, 3.6, 3.7] {
        b.cutouts = vec![rect(x, 1.0, 0.3, 3.0)];
        assert_eq!(top(&b).web_widths.narrowest_um, None, "cut-out at {x}");
    }
    b.cutouts = vec![rect(3.1, 5.0, 0.3, 3.0)];
    measured(top(&b).web_widths.narrowest_um.as_ref(), 1000.0);

    b.cutouts.clear();
    b.holes.push(hole(
        at(3.5, 2.5),
        Drill {
            diameter: mm(0.6),
            slot_length: Some(mm(3.0)),
            slot_rotation: 90.0,
            plated: false,
            ..Drill::default()
        },
    ));
    assert_eq!(top(&b).web_widths.narrowest_um, None);

    // Two openings that end at the edges of a cut-out.
    let mut b = board();
    b.cutouts.push(rect(3.0, 1.0, 1.0, 3.0));
    b.graphics.push(area(MASK, rect(2.0, 2.0, 1.0, 1.0)));
    b.graphics.push(area(MASK, rect(4.0, 2.0, 1.0, 1.0)));
    assert_eq!(top(&b).web_widths.narrowest_um, None);

    let mut b = board();
    b.graphics.push(area(MASK, rect(19.0, 2.0, 3.0, 1.0)));
    b.graphics.push(area(MASK, rect(19.0, 5.0, 1.5, 1.0)));
    b.graphics.push(area(MASK, rect(20.5, 3.5, 1.0, 1.0)));
    let s = top(&b);
    measured(s.web_widths.narrowest_um.as_ref(), 2000.0);
}

/// PV-STAT-17.5: from openings and from the mask to the profile.
#[test]
fn distances_to_the_profile() {
    let mut b = board();
    b.cutouts.push(rect(10.0, 4.0, 2.0, 2.0));
    b.graphics.push(area(MASK, rect(2.0, 1.0, 1.0, 1.0)));
    b.graphics.push(area(MASK, rect(9.0, 4.5, 0.6, 0.6)));
    let s = top(&b);
    let [from, to] = measured(s.min_opening_to_profile_um.as_ref(), 400.0);
    assert_eq!((from.x, to.x), (mm(9.6), mm(10.0)));
    measured(s.min_mask_to_profile_um.as_ref(), 0.0);
    // An opening that reaches the edge, then a frame without mask all around.
    b.graphics.push(area(MASK, rect(19.0, 5.0, 2.0, 1.0)));
    measured(top(&b).min_opening_to_profile_um.as_ref(), 0.0);
    let mut b = board();
    let frame = Polygon {
        outline: rect(-1.0, -1.0, 22.0, 12.0),
        holes: vec![rect(0.5, 0.5, 19.0, 9.0)],
    };
    let mut opening = area(MASK, rect(0.0, 0.0, 1.0, 1.0));
    opening.shape = Shape::Polygon(frame);
    b.graphics.push(opening);
    measured(top(&b).min_mask_to_profile_um.as_ref(), 500.0);
}

/// PV-STAT-17.6: copper, laminate and holes, under the mask and in the openings, make up the board.
#[test]
fn mask_and_openings_split_the_board() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(0.0, 0.0, 10.0, 10.0)));
    b.graphics.push(area(MASK, rect(9.0, 1.0, 3.0, 1.0)));
    b.vias.push(Via::new(at(5.0, 5.0), mm(0.8), mm(0.4)));
    b.vias[0].protection.covered = [true, true];
    b.holes.push(hole(
        at(15.0, 5.0),
        Drill {
            diameter: mm(2.0),
            ..Drill::default()
        },
    ));
    let s = top(&b);
    let via = PI * 0.04;
    close(s.exposed_copper_mm2.unwrap(), 1.0);
    close(s.exposed_substrate_mm2.unwrap(), 2.0);
    close(s.mask_over_copper_mm2.unwrap(), 99.0 - via);
    close(s.mask_over_holes_mm2.unwrap(), via);
    close(s.mask_over_substrate_mm2.unwrap(), 98.0 - PI);
}

/// PV-STAT-17.7: what gives a pad its size follows from the pad and its opening.
#[test]
fn pads_are_classified_by_their_openings() {
    let mut b = board();
    b.pads.push(pad(2.0, 2.0, 1.0, 0.05, Some(1)));
    b.pads.push(pad(5.0, 2.0, 1.0, 0.0, Some(1)));
    b.pads.push(pad(8.0, 2.0, 1.0, -0.1, Some(1)));
    // Shifted, and so partly covered.
    b.pads.push(Pad {
        mask: [false; 2],
        ..pad(11.0, 2.0, 1.0, 0.0, Some(1))
    });
    b.graphics.push(area(MASK, rect(10.7, 1.5, 1.0, 1.0)));
    b.pads.push(Pad {
        mask: [false; 2],
        ..pad(14.0, 2.0, 1.0, 0.0, Some(1))
    });
    // Openings of a via and of nothing at all.
    let mut via = Via::new(at(17.0, 2.0), mm(0.8), mm(0.4));
    via.mask[0] = ViaMask::Open { diameter: mm(0.9) };
    b.vias.push(via);
    b.graphics.push(dot(MASK, 5.0, 7.0, 1.0));
    let stated = |pad, definition| LandRecord {
        definition: Some(definition),
        ..LandRecord::new(Owner::Pad(pad))
    };
    b.fabrication.lands = vec![
        stated(0, LandDefinition::SolderMask),
        stated(2, LandDefinition::SolderMask),
        stated(3, LandDefinition::Copper),
    ];
    let pads = top(&b).pads.unwrap();
    assert_eq!((pads.copper_defined, pads.mask_defined), (2, 1));
    assert_eq!((pads.mixed, pads.unclassified), (1, 1));
    assert_eq!((pads.against_source, pads.openings_without_land), (1, 1));
}

/// PV-STAT-17.7: a pad of a fabrication file is a graphic that its reader calls a land. Without such a record nothing
/// tells the pads.
#[test]
fn a_flash_is_a_pad_when_its_reader_says_so() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(2.0, 2.0, 1.0, 1.0)));
    b.graphics.push(area(MASK, rect(1.9, 1.9, 1.2, 1.2)));
    let s = of(&b);
    let side = s.sides[0].as_ref().unwrap();
    assert_eq!((side.pads, &side.expansion), (None, &None));
    let expected = [
        ("model.statistics.unknown-lands", None),
        ("model.statistics.unknown-nets", Some(1)),
        ("model.statistics.no-mask", None),
    ];
    assert_eq!(codes(&s.notes), expected);

    b.fabrication.lands = vec![LandRecord::new(Owner::Graphic(0))];
    let side = top(&b);
    assert_eq!(side.pads.unwrap().copper_defined, 1);
    let expansion = side.expansion.unwrap();
    close(expansion.min_um.value, 100.0);
    close(expansion.max_um.value, 100.0);
    assert_eq!(expansion.min_um.owners, [Owner::Graphic(0)]);
}

/// PV-STAT-17.8: the expansion is that of the margin, also at corners, and below 0 where the mask covers the pad.
#[test]
fn expansion_is_signed_and_even_at_corners() {
    let mut b = board();
    b.pads.push(pad(2.0, 2.0, 1.0, 0.05, Some(1)));
    b.pads.push(pad(5.0, 2.0, 1.0, 0.03, Some(1)));
    b.pads.push(pad(8.0, 2.0, 1.0, -0.1, Some(1)));
    let e = top(&b).expansion.unwrap();
    close(e.min_um.value, -100.0);
    close(e.max_um.value, 50.0);
    close(e.median_um, 30.0);
    assert_eq!(e.min_um.owners, [Owner::Pad(2)]);
    assert_eq!(e.max_um.owners, [Owner::Pad(0)]);

    // An opening beside its pad: 0.2 mm too far to the left.
    let mut b = board();
    b.pads.push(Pad {
        mask: [false; 2],
        ..pad(5.0, 5.0, 1.0, 0.0, Some(1))
    });
    b.graphics.push(area(MASK, rect(4.3, 4.4, 1.0, 1.2)));
    let e = top(&b).expansion.unwrap();
    close(e.min_um.value, -200.0);
    close(e.max_um.value, 200.0);
    assert_eq!((e.min_um.from.x, e.min_um.to.x), (mm(5.5), mm(5.3)));
}

/// PV-STAT-17.9: the copper that does not belong in an opening is that of other nets than its pads.
#[test]
fn unrelated_copper_is_that_of_other_nets() {
    let line = |x: f64, net| {
        let shape = Shape::Line {
            start: at(x, 0.0),
            end: at(x, 10.0),
        };
        Track {
            net: Some(net),
            ..Track::new(TOP, mm(0.2), shape)
        }
    };
    let mut b = board();
    b.pads.push(pad(5.0, 5.0, 1.0, 0.1, Some(1)));
    // The same net close by, and another 0.3 mm from the opening.
    b.tracks.push(line(4.2, 1));
    assert_eq!(top(&b).min_unrelated_copper_um, None);
    b.tracks.push(line(6.0, 2));
    let s = of(&b);
    assert_eq!(codes(&s.notes), [("model.statistics.no-mask", None)]);
    let s = s.sides[0].clone().unwrap();
    let [from, to] = measured(s.min_unrelated_copper_um.as_ref(), 300.0);
    assert_eq!((from.x, to.x), (mm(5.6), mm(5.9)));
    // An opening that shows another net.
    b.tracks.push(line(5.65, 3));
    measured(top(&b).min_unrelated_copper_um.as_ref(), 0.0);
}

/// PV-STAT-17.9: without nets the copper that is not connected to what an opening shows is unrelated.
#[test]
fn unrelated_copper_without_nets_is_what_is_not_connected() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(2.0, 2.0, 1.0, 1.0)));
    b.graphics.push(area(TOP, rect(3.0, 2.4, 3.0, 0.2)));
    b.graphics.push(area(TOP, rect(3.4, 2.7, 1.0, 1.0)));
    b.graphics.push(area(MASK, rect(1.9, 1.9, 1.2, 1.2)));
    let s = top(&b);
    let [from, to] = measured(s.min_unrelated_copper_um.as_ref(), 300.0);
    assert_eq!((from.x, to.x), (mm(3.1), mm(3.4)));
}

/// PV-STAT-17.10: the share of openings and of exposed copper in windows side by side.
#[test]
fn windows_have_the_local_share_of_openings() {
    let mut b = board();
    b.cutouts.push(rect(15.0, 5.0, 5.0, 4.0));
    b.graphics.push(area(TOP, rect(0.0, 0.0, 2.5, 10.0)));
    b.graphics.push(area(MASK, rect(0.0, 0.0, 5.0, 5.0)));
    b.graphics.push(area(MASK, rect(15.0, 9.0, 5.0, 1.0)));
    let mut options = DetailOptions::default();
    options.windows_mm = vec![5.0, 0.0, 5.0, f64::NAN];
    let measurements = Measurements::new(&b, &StatisticsOptions::default());
    let s = measurements.mask(&options);
    assert!(codes(&s.notes).contains(&("model.statistics.window-size", Some(2))));
    let s = s.sides[0].clone().unwrap();
    // A size that is asked for twice is one.
    let [windows] = s.opening_windows.as_slice() else {
        panic!("{:?}", s.opening_windows);
    };
    assert_eq!((windows.window_mm, windows.columns), (5.0, 4));
    // The last window is only a fifth board and does not count.
    assert_eq!(windows.percent[7], None);
    for (i, share) in windows.percent.iter().take(7).enumerate() {
        close(share.unwrap(), if i == 0 { 100.0 } else { 0.0 });
    }
    close(windows.mean_percent.unwrap(), 100.0 / 7.0);
    let [low, high] = measured(windows.highest_percent.as_ref(), 100.0);
    assert_eq!((low, high), (at(0.0, 0.0), at(5.0, 5.0)));
    close(windows.lowest_percent.as_ref().unwrap().value, 0.0);
    let copper = &s.exposed_copper_windows[0];
    close(copper.percent[0].unwrap(), 50.0);
    assert_eq!(copper.highest_percent.as_ref().unwrap().layer, Some(TOP));
    // The same windows count as for the density: here the last one does too.
    options.window_board_percent = 15.0;
    let s = measurements.mask(&options).sides[0].clone().unwrap();
    close(s.opening_windows[0].percent[7].unwrap(), 100.0);
    close(s.opening_windows[0].mean_percent.unwrap(), 200.0 / 8.0);
}

/// PV-STAT-17.11: what the source does not have is unknown, and a mask without openings is not.
#[test]
fn a_missing_mask_or_outline_is_unknown() {
    let mut b = board();
    let s = of(&b);
    assert_eq!(s.sides[1], None);
    let side = s.sides[0].clone().unwrap();
    assert_eq!((side.opening_count, side.opening_areas_mm2), (0, None));
    assert_eq!(side.exposed_copper_mm2, Some(0.0));
    close(side.mask_over_substrate_mm2.unwrap(), 200.0);
    assert_eq!(side.pads.unwrap().copper_defined, 0);
    assert_eq!(side.min_opening_to_profile_um, None);

    b.outlines.clear();
    b.graphics.push(area(MASK, rect(2.0, 2.0, 1.0, 1.0)));
    b.graphics.push(area(MASK, rect(3.2, 2.0, 1.0, 1.0)));
    let s = of(&b);
    let expected = [
        ("model.statistics.unknown-nets", Some(2)),
        ("model.statistics.no-mask", None),
        ("model.statistics.no-outline", None),
    ];
    assert_eq!(codes(&s.notes), expected);
    let side = s.sides[0].clone().unwrap();
    close(side.opening_area_mm2, 2.0);
    measured(side.web_widths.narrowest_um.as_ref(), 200.0);
    assert_eq!(side.mask_over_substrate_mm2, None);
    assert_eq!(side.exposed_substrate_mm2, None);
    assert_eq!(side.opening_windows, []);

    let empty = of(&Board::new(2));
    assert_eq!(empty.sides, [None, None]);
}

/// PV-STAT-17.1: artwork drawn the other way round is the mask itself.
#[test]
fn an_inverted_mask_layer_is_turned() {
    let mut b = board();
    b.graphics.push(area(MASK, rect(0.0, 0.0, 9.0, 10.0)));
    b.graphics.push(area(MASK, rect(11.0, 0.0, 9.0, 10.0)));
    let options = StatisticsOptions {
        inverted: vec![MASK],
        ..StatisticsOptions::default()
    };
    let measurements = Measurements::new(&b, &options);
    let s = measurements.mask(&DetailOptions::default()).sides[0].clone();
    let s = s.unwrap();
    assert_eq!(s.opening_count, 1);
    close(s.opening_area_mm2, 20.0);
    measured(s.opening_widths.narrowest_um.as_ref(), 2000.0);
    assert_eq!(s.web_widths.narrowest_um, None);
}

/// PV-STAT-17.11: saved as JSON and read back.
#[cfg(feature = "serde")]
#[test]
fn mask_statistics_are_saved_as_json() {
    let mut b = board();
    b.pads.push(pad(2.0, 2.0, 1.0, 0.05, Some(1)));
    b.pads.push(pad(4.0, 2.0, 1.0, 0.05, Some(2)));
    let s = of(&b);
    crate::common::assert_json_round_trip(&s);
}

/// PV-STAT-17.7, 17.8: a pad over the edge of the board is compared with its opening as both are drawn.
#[test]
fn a_pad_over_the_edge_is_copper_defined() {
    let mut b = board();
    b.pads.push(pad(0.0, 5.0, 2.0, 0.05, None));
    // Beside the board nothing shows a pad.
    b.pads.push(pad(30.0, 5.0, 1.0, 0.05, None));
    let s = top(&b);
    let pads = s.pads.expect("pads");
    assert_eq!(
        (pads.copper_defined, pads.mixed, pads.unclassified),
        (1, 0, 1)
    );
    assert_eq!((s.opening_count, pads.openings_without_land), (1, 0));
    let e = s.expansion.expect("an expansion");
    close(e.min_um.value, 50.0);
    close(e.max_um.value, 50.0);
}

/// PV-STAT-17.7, 17.8: a mask that is drawn the other way round ends at the board, and so do the pads then.
#[test]
fn an_inverted_mask_shows_a_pad_over_the_edge() {
    let mut b = board();
    b.pads.push(pad(0.0, 5.0, 2.0, 0.0, None));
    b.pads[0].mask = [false; 2];
    let notch = rect(-1.0, 3.95, 2.05, 2.1);
    let mask = Polygon {
        outline: rect(0.0, 0.0, 20.0, 10.0),
        holes: vec![notch],
    };
    b.graphics.push(Graphic {
        filled: true,
        ..Graphic::new(MASK, Shape::Polygon(mask), Stroke::default())
    });
    let options = StatisticsOptions {
        inverted: vec![MASK],
        ..StatisticsOptions::default()
    };
    let m = Measurements::new(&b, &options).mask(&DetailOptions::default());
    let s = m.sides[0].clone().expect("a mask");
    assert_eq!(s.pads.expect("pads").copper_defined, 1);
    let e = s.expansion.expect("an expansion");
    close(e.min_um.value, 50.0);
    close(e.max_um.value, 50.0);
    // Without an outline nothing says how far such a mask goes.
    b.outlines.clear();
    let m = Measurements::new(&b, &options);
    assert_eq!(m.summary().solder_mask[0], None);
    let m = m.mask(&DetailOptions::default());
    assert!(m.sides[0].is_none());
    assert_eq!(
        codes(&m.notes)[0],
        ("model.statistics.inverted-layer", Some(1))
    );
}

/// PV-STAT-2.7, 17.6, 23.7: an area whose own stack lacks the solder mask has none, and its copper is bare.
#[test]
fn an_area_without_mask_in_its_stack_has_none() {
    let entry = |layer: Layer, material| StackEntry {
        layer: Some(layer),
        material,
        thickness: mm(0.05),
        ..StackEntry::default()
    };
    let foil = entry(TOP, StackMaterial::Copper);
    let mut b = board();
    b.stackup = vec![entry(MASK, StackMaterial::SolderMask), foil.clone()];
    b.stack_regions.push(StackRegion {
        name: "Tail".to_owned(),
        stack_name: "Flex".to_owned(),
        is_flex: true,
        polygon: Polygon::simple(rect(15.0, 0.0, 5.0, 10.0)),
        layers: vec![foil],
        materials: Vec::new(),
        top: 0,
        bottom: 0,
    });
    b.pads.push(Pad {
        mask: [false; 2],
        ..pad(17.0, 5.0, 2.0, 0.0, None)
    });
    let areas = |b: &Board| {
        let s = top(b);
        let parts = [
            s.mask_over_substrate_mm2,
            s.mask_over_copper_mm2,
            s.exposed_copper_mm2,
            s.exposed_substrate_mm2,
        ];
        let summary = Measurements::new(b, &StatisticsOptions::default()).summary();
        let mask = summary.solder_mask[0].map(|m| m.covered_mm2);
        (
            parts.map(|p| p.expect("an area").round()),
            mask.map(f64::round),
        )
    };
    assert_eq!(areas(&b), ([150.0, 0.0, 4.0, 46.0], Some(150.0)));
    // The pad has no opening, so nothing of it shows in one.
    let pads = Measurements::new(&b, &StatisticsOptions::default()).pads(&DetailOptions::default());
    assert_eq!(pads.sides[0].as_ref().unwrap().exposed_mm2, Some(0.0));
    // A stack-up that lists no mask at all says nothing of it.
    b.stackup.remove(0);
    assert_eq!(areas(&b), ([196.0, 4.0, 0.0, 0.0], Some(200.0)));
}

/// PV-STAT-7.10, 17.12: webs and openings wider than the reach are told from none at all.
#[test]
fn webs_beyond_the_reach_are_told_apart() {
    let of = |b: &Board, reach: f64| {
        let mut options = DetailOptions::default();
        options.reach_mm = reach;
        let measured = Measurements::new(b, &StatisticsOptions::default());
        let [top, _] = measured.mask(&options).sides;
        top.expect("a solder mask on top")
    };
    let mut b = board();
    b.graphics.push(area(MASK, rect(2.0, 2.0, 1.0, 6.0)));
    let s = of(&b, 5.0);
    assert_eq!(s.web_widths.completeness.state, MinimumState::NoPair);
    assert_eq!(s.opening_widths.completeness.state, MinimumState::Exact);
    assert_eq!(
        of(&b, 0.5).opening_widths.completeness.state,
        MinimumState::LowerBound
    );
    // The shortest way between two openings has no limit, so it is exact with a spread that has nothing.
    b.graphics.push(area(MASK, rect(11.0, 2.0, 1.0, 6.0)));
    let webs = of(&b, 5.0).web_widths;
    measured(webs.narrowest_um.as_ref(), 8000.0);
    assert_eq!((webs.spread_um, webs.completeness.measured), (None, 0));
    assert_eq!(webs.completeness.state, MinimumState::Exact);
    assert!(webs.completeness.beyond_reach > 0 && !webs.completeness.is_complete());
    let webs = of(&b, 10.0).web_widths;
    assert_eq!(webs.completeness.state, MinimumState::Exact);
    assert!(webs.completeness.measured > 0);
    // With a slot of 6 mm in one of them, the way between the two is not the narrowest web.
    let frame = [(11.0, 1.0), (19.0, 1.0), (19.0, 9.0), (11.0, 9.0)];
    let slot = [(11.0, 8.0), (18.0, 8.0), (18.0, 2.0), (11.0, 2.0)];
    let points = frame.into_iter().chain(slot);
    let points: Vec<Point> = points.map(|(x, y)| at(x, y)).collect();
    b.graphics[1] = area(MASK, Contour::from_points(&points));
    let webs = of(&b, 5.0).web_widths;
    measured(webs.narrowest_um.as_ref(), 8000.0);
    assert_eq!(webs.completeness.state, MinimumState::LowerBound);
    let webs = of(&b, 6.0).web_widths;
    measured(webs.narrowest_um.as_ref(), 6000.0);
    assert_eq!(webs.completeness.state, MinimumState::Exact);
}

/// PV-STAT-17.12: an opening like a T has no web between its own edges, alone and beside another opening.
#[test]
fn a_t_has_no_web() {
    let mut b = board();
    for part in [rect(1.0, 7.0, 5.0, 1.0), rect(3.0, 2.0, 1.0, 5.5)] {
        b.graphics.push(area(MASK, part));
    }
    let of = |b: &Board| {
        let mut options = DetailOptions::default();
        options.reach_mm = 5.0;
        let measured = Measurements::new(b, &StatisticsOptions::default());
        let [top, _] = measured.mask(&options).sides;
        top.expect("a solder mask on top").web_widths
    };
    assert_eq!(of(&b).completeness.state, MinimumState::NoPair);
    b.graphics.push(area(MASK, rect(14.0, 7.0, 1.0, 1.0)));
    let webs = of(&b);
    measured(webs.narrowest_um.as_ref(), 8000.0);
    assert_eq!(webs.completeness.state, MinimumState::Exact);
}

/// PV-STAT-17.1, 17.7 to 17.9: pads that share one opening are sorted and measured as those with an opening of their own.
#[test]
fn pads_in_one_opening_are_sorted_one_by_one() {
    let mut b = board();
    let bare = |x: f64, y: f64, net| Pad {
        mask: [false; 2],
        ..pad(x, y, 0.6, 0.0, Some(net))
    };
    for net in 0..7 {
        b.nets.push(ecad_model::board::Net {
            name: format!("N{net}"),
            class: None,
            classes: Vec::new(),
        });
    }
    // Six discs in a row that overlap, a land in each, and one land over the edge of the last.
    for i in 0..6_u8 {
        let x = 2.0 + f64::from(i);
        b.graphics.push(dot(MASK, x, 5.0, 1.1));
        b.pads.push(bare(x, 5.0, usize::from(i)));
    }
    b.pads.push(bare(7.55, 5.0, 6));
    b.pads[5].position = at(2.0, 8.0);
    b.graphics.push(dot(MASK, 2.0, 8.0, 0.4));
    let s = top(&b);
    assert_eq!(s.opening_count, 2);
    let pads = s.pads.unwrap();
    let sorted = [
        pads.copper_defined,
        pads.mixed,
        pads.mask_defined,
        pads.unclassified,
    ];
    assert_eq!(sorted, [5, 1, 1, 0]);
    let expansion = s.expansion.unwrap();
    // From the middle of a side of a land to the notch where two discs meet, and from the edge of the last disc, which lies
    // on the middle of the land over it, to the edge of that.
    let notch = 0.2_f64.hypot((0.55_f64 * 0.55 - 0.25).sqrt());
    near(expansion.max_um.value, notch * 1e3, 1.0);
    near(expansion.min_um.value, -300.0, 1.0);
    // Every land belongs in its opening, so no copper is out of place.
    assert_eq!(s.min_unrelated_copper_um.map(|l| l.value > 0.0), Some(true));
}
