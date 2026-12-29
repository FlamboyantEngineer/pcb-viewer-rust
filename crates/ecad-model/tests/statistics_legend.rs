//! Strokes, texts, clearances and overlaps of the silkscreen, by hand (`specs/STATISTICS-LEGEND.md`).
#![cfg(feature = "statistics")]

use std::f64::consts::PI;

use ecad_model::board::{BoardText, Drill, Graphic, Hole, Pad, PadShape, Via};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, Text, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side};
use ecad_model::statistics::legend::{LegendOverlap, LegendSide, LegendStatistics};
use ecad_model::statistics::{
    DetailOptions, Located, Measurements, MinimumState, StatisticsOptions,
};
use ecad_model::{Board, Diagnostic, Owner};

const TOP: Layer = Layer::TOP_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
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

fn dot(layer: Layer, x: f64, y: f64, diameter: f64) -> Graphic {
    let ring = Shape::Circle {
        center: at(x, y),
        radius: mm(diameter / 2.0),
    };
    Graphic {
        filled: true,
        ..Graphic::new(layer, ring, Stroke::default())
    }
}

fn hole(position: Point, drill: Drill) -> Hole {
    Hole {
        position,
        drill,
        ..Hole::default()
    }
}

#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 1e-2, "{value} is not {expected}");
}

#[track_caller]
fn measured(value: Option<&Located>, expected: f64) -> [Point; 2] {
    let found = value.expect("a place");
    close(found.value, expected);
    [found.from, found.to]
}

fn codes(notes: &[Diagnostic]) -> Vec<(&str, Option<u32>)> {
    notes.iter().map(|n| (n.code.as_str(), n.count)).collect()
}

const MASK: Layer = Layer::SolderMask(Side::Top);
const SILK: Layer = Layer::Silkscreen(Side::Top);

/// A board of 20 mm by 10 mm with mask and silkscreen on top.
fn board() -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 20.0, 10.0)],
        layers: [MASK, SILK].map(|l| LayerInfo::new(l, l.key())).to_vec(),
        ..Board::new(2)
    }
}

fn of(board: &Board) -> LegendStatistics {
    Measurements::new(board, &StatisticsOptions::default()).legend(&DetailOptions::default())
}

#[track_caller]
fn top(board: &Board) -> LegendSide {
    of(board).sides[0].clone().expect("a silkscreen on top")
}

fn line(from: (f64, f64), to: (f64, f64), width: f64) -> Graphic {
    let shape = Shape::Line {
        start: at(from.0, from.1),
        end: at(to.0, to.1),
    };
    let stroke = Stroke {
        width: mm(width),
        ..Stroke::default()
    };
    Graphic::new(SILK, shape, stroke)
}

#[track_caller]
fn overlap(found: Option<&LegendOverlap>, area_mm2: f64, percent: f64) {
    let found = found.expect("an overlap");
    close(found.area_mm2, area_mm2);
    close(found.percent.expect("some ink"), percent);
    let places: f64 = found.places.iter().map(|p| p.area_mm2).sum();
    close(places, area_mm2);
}

/// PV-STAT-18.2, 18.4: the thinnest pen on the board and the narrowest space between pieces of ink.
#[test]
fn strokes_and_spaces_between_them() {
    let mut b = board();
    b.graphics.push(line((2.0, 2.0), (6.0, 2.0), 0.15));
    b.graphics.push(line((2.0, 2.4), (6.0, 2.4), 0.25));
    // Thinner, but beside the board, hidden in wider ink, or along the edge of a filled area.
    b.graphics.push(line((22.0, 2.0), (26.0, 2.0), 0.05));
    b.graphics.push(line((3.0, 2.4), (5.0, 2.4), 0.05));
    b.graphics.push(area(SILK, rect(10.0, 2.0, 2.0, 2.0)));
    b.graphics.push(line((10.0, 2.0), (10.0, 4.0), 0.01));
    let s = top(&b);
    let place = measured(s.min_stroke_um.as_ref(), 150.0);
    assert_eq!(place, [at(4.0, 2.0); 2]);
    assert_eq!(s.min_stroke_um.unwrap().owners, [Owner::Graphic(0)]);
    let [from, to] = measured(s.min_spacing_um.as_ref(), 200.0);
    assert_eq!(from.y.abs_diff(to.y), mm(0.2).unsigned_abs());
}

/// PV-STAT-18.3: ink drawn as filled areas has a width and no pen.
#[test]
fn filled_ink_has_a_width_and_no_stroke() {
    let mut b = board();
    b.graphics.push(area(SILK, rect(2.0, 2.0, 4.0, 0.12)));
    b.graphics.push(dot(SILK, 10.0, 5.0, 1.0));
    let s = top(&b);
    assert_eq!(s.min_stroke_um, None);
    measured(s.ink_widths.narrowest_um.as_ref(), 120.0);
    let widest = s.ink_widths.spread_um.unwrap().max;
    // The chords of a circle are at most 1/200 of its radius from it.
    assert!((widest - 1000.0).abs() < 5.0, "{widest}");
}

/// PV-STAT-18.2: a dot and an arc are lines too.
#[test]
fn a_dot_and_an_arc_have_pens() {
    let mut b = board();
    b.graphics.push(line((3.0, 3.0), (3.0, 3.0), 0.2));
    let arc = Shape::Arc {
        center: at(7.0, 5.0),
        radius: mm(1.0),
        start_angle: 0.0,
        sweep: 180.0,
    };
    b.graphics.push(Graphic {
        shape: arc,
        ..line((0.0, 0.0), (0.0, 0.0), 0.3)
    });
    let place = measured(top(&b).min_stroke_um.as_ref(), 200.0);
    assert_eq!(place, [at(3.0, 3.0); 2]);
    b.graphics.remove(0);
    measured(top(&b).min_stroke_um.as_ref(), 300.0);
}

/// PV-STAT-18.5: texts are counted where the source has them, and artwork alone does not tell.
#[test]
fn texts_are_counted_where_they_are_objects() {
    let mut b = board();
    let s = top(&b);
    assert_eq!((s.text_count, s.min_text_height_mm), (Some(0), None));
    let text = |words: &str, layer, height: f64| {
        let mut text = Text::new(words, at(3.0, 4.0));
        text.style.height = mm(height);
        BoardText::new(layer, text)
    };
    b.texts = vec![
        text("R1", SILK, 1.0),
        text("C7", SILK, 0.8),
        text(" ", SILK, 0.1),
        text("note", TOP, 0.2),
    ];
    let mut hidden = text("hidden", SILK, 0.3);
    hidden.text.visible = false;
    b.texts.push(hidden);
    let s = of(&b);
    let side = s.sides[0].as_ref().unwrap();
    assert_eq!(side.text_count, Some(2));
    let height = side.min_text_height_mm.as_ref();
    assert_eq!(measured(height, 0.8), [at(3.0, 4.0); 2]);
    assert_eq!(height.unwrap().owners, [Owner::Text(1)]);
    // The model has no font, so the letters are not in the areas.
    assert_eq!(codes(&s.notes)[0], ("model.statistics.text", Some(2)));

    b.texts.clear();
    b.graphics.push(line((2.0, 2.0), (3.0, 2.0), 0.1));
    let s = of(&b);
    assert_eq!(s.sides[0].as_ref().unwrap().text_count, None);
    let expected = [
        ("model.statistics.drawn-text", None),
        ("model.statistics.no-silkscreen", None),
    ];
    assert_eq!(codes(&s.notes), expected);
}

/// PV-STAT-18.6: how near ink comes to the profile and to mask openings.
#[test]
fn clearances_to_profile_and_openings() {
    let mut b = board();
    b.graphics.push(area(SILK, rect(5.0, 5.0, 2.0, 1.0)));
    b.graphics.push(area(MASK, rect(7.4, 5.0, 1.0, 1.0)));
    b.cutouts.push(rect(4.0, 1.0, 5.0, 3.2));
    let s = top(&b);
    let [from, to] = measured(s.min_profile_clearance_um.as_ref(), 800.0);
    assert_eq!((from.y, to.y), (mm(5.0), mm(4.2)));
    let [from, to] = measured(s.min_opening_clearance_um.as_ref(), 400.0);
    assert_eq!((from.x, to.x), (mm(7.0), mm(7.4)));
    // Ink that lies wholly in an opening is far from its edge and still on it.
    b.graphics.push(area(MASK, rect(12.0, 3.0, 6.0, 6.0)));
    b.graphics.push(area(SILK, rect(14.0, 5.0, 1.0, 1.0)));
    let place = measured(top(&b).min_opening_clearance_um.as_ref(), 0.0)[0];
    assert!((mm(14.0)..=mm(15.0)).contains(&place.x), "{place:?}");
    // Ink that leaves the board reaches the profile.
    b.graphics.push(area(SILK, rect(19.0, 1.0, 2.0, 1.0)));
    measured(top(&b).min_profile_clearance_um.as_ref(), 0.0);
}

/// PV-STAT-18.7, 18.8: ink over openings, exposed copper, holes, cut-outs and beside the board, each by itself.
#[test]
fn overlaps_are_told_apart() {
    let mut b = board();
    b.cutouts.push(rect(12.0, 4.0, 2.0, 2.0));
    // A bar over the whole board and 1 mm beyond it: 21 mm2 of ink.
    b.graphics.push(area(SILK, rect(0.0, 4.5, 21.0, 1.0)));
    b.pads.push(Pad {
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(3.0)),
        position: at(3.0, 5.0),
        copper: Some(LayerSpan { from: TOP, to: TOP }),
        mask: [true, false],
        mask_margin: Some(mm(0.5)),
        ..Pad::default()
    });
    let mut via = Via::new(at(7.0, 5.0), mm(0.8), mm(0.4));
    via.protection.covered = [true; 2];
    b.vias.push(via);
    b.holes.push(hole(
        at(17.0, 5.0),
        Drill {
            diameter: mm(0.8),
            ..Drill::default()
        },
    ));
    let s = top(&b);
    close(s.drawn_mm2, 21.0);
    let share = |area: f64| area / 21.0 * 100.0;
    overlap(s.on_openings.as_ref(), 2.0, share(2.0));
    overlap(s.on_exposed_copper.as_ref(), 1.0, share(1.0));
    let holes = PI * (0.16 + 0.04);
    overlap(Some(&s.on_holes), holes, share(holes));
    assert_eq!(s.on_holes.places.len(), 2);
    assert!(s.on_holes.places[0].position.x > mm(16.0));
    overlap(s.on_cutouts.as_ref(), 2.0, share(2.0));
    overlap(s.beyond_board.as_ref(), 1.0, share(1.0));
    close(s.clear_mm2.unwrap(), 21.0 - 2.0 - holes - 2.0 - 1.0);
}

/// PV-STAT-18.7: a slot under the ink counts with its whole shape.
#[test]
fn ink_over_a_slot() {
    let mut b = board();
    b.graphics.push(area(SILK, rect(2.0, 2.0, 6.0, 6.0)));
    b.holes.push(hole(
        at(5.0, 5.0),
        Drill {
            diameter: mm(1.0),
            slot_length: Some(mm(3.0)),
            slot_rotation: 45.0,
            plated: false,
            ..Drill::default()
        },
    ));
    let slot = 2.0 + PI / 4.0;
    overlap(Some(&top(&b).on_holes), slot, slot / 36.0 * 100.0);
}

/// PV-STAT-18.9: a missing silkscreen, mask or outline leaves figures unknown.
#[test]
fn missing_layers_are_unknown() {
    let empty = of(&Board::new(2));
    assert_eq!(empty.sides, [None, None]);
    let bare = top(&board());
    assert_eq!((bare.drawn_mm2, bare.clear_mm2), (0.0, Some(0.0)));
    assert_eq!(bare.on_openings.unwrap().percent, None);

    let mut b = board();
    b.layers.remove(0);
    b.outlines.clear();
    b.graphics.push(area(SILK, rect(2.0, 2.0, 1.0, 1.0)));
    let s = of(&b);
    let side = s.sides[0].clone().unwrap();
    close(side.drawn_mm2, 1.0);
    assert_eq!((&side.on_openings, side.clear_mm2), (&None, None));
    assert_eq!((side.on_cutouts, side.beyond_board), (None, None));
    assert_eq!(side.min_profile_clearance_um, None);
    let expected = [
        ("model.statistics.drawn-text", None),
        ("model.statistics.no-mask", None),
        ("model.statistics.no-silkscreen", None),
        ("model.statistics.no-outline", None),
    ];
    assert_eq!(codes(&s.notes), expected);
}

/// PV-STAT-18.9: saved as JSON and read back.
#[cfg(feature = "serde")]
#[test]
fn legend_statistics_are_saved_as_json() {
    let mut b = board();
    b.graphics.push(line((2.0, 2.0), (6.0, 2.0), 0.15));
    let json = serde_json::to_string(&of(&b)).unwrap();
    let back: LegendStatistics = serde_json::from_str(&json).unwrap();
    assert_eq!(serde_json::to_string(&back).unwrap(), json);
}

/// PV-STAT-18.6: ink that lies in an opening has no distance to it, also where both leave the board.
#[test]
fn ink_in_an_opening_over_the_edge_lies_on_it() {
    let mut b = board();
    b.graphics.push(area(MASK, rect(-9.0, 2.0, 12.0, 6.0)));
    b.graphics.push(area(SILK, rect(-8.0, 4.0, 9.0, 2.0)));
    let s = top(&b);
    let place = measured(s.min_opening_clearance_um.as_ref(), 0.0);
    assert!(place[0].x >= 0, "{place:?}");
    close(s.on_openings.expect("an overlap").area_mm2, 18.0);
}

/// PV-STAT-18.9: a layer that is drawn the other way round has no ink without an outline.
#[test]
fn an_inverted_layer_without_an_outline_is_unknown() {
    let mut b = board();
    b.outlines.clear();
    b.graphics.push(area(SILK, rect(2.0, 2.0, 1.0, 1.0)));
    let options = StatisticsOptions {
        inverted: vec![SILK],
        ..StatisticsOptions::default()
    };
    let m = Measurements::new(&b, &options);
    let s = m.legend(&DetailOptions::default());
    assert_eq!(s.sides[0], None);
    let expected = ("model.statistics.inverted-layer", Some(1));
    assert_eq!(codes(&s.notes)[0], expected);
    assert_eq!(m.summary().silkscreen[0], None);
}

/// PV-STAT-7.10, 18.10: ink that is wider than the reach is told from no ink.
#[test]
fn ink_wider_than_the_reach_is_a_lower_bound() {
    let state = |b: &Board| top(b).ink_widths.completeness.state;
    let mut b = board();
    assert_eq!(state(&b), MinimumState::NoPair);
    b.graphics.push(area(SILK, rect(2.0, 1.0, 8.0, 8.0)));
    assert_eq!(state(&b), MinimumState::LowerBound);
    b.graphics.push(area(SILK, rect(12.0, 1.0, 5.0, 8.0)));
    assert_eq!(state(&b), MinimumState::Exact);
    measured(top(&b).ink_widths.narrowest_um.as_ref(), 5000.0);
}
