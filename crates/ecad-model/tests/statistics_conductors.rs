//! Widths and clearances of copper on boards small enough to work out by hand (`specs/STATISTICS-CONDUCTORS.md`).
#![cfg(feature = "statistics")]

use ecad_model::board::{Drill, Graphic, Hole, NetId, Pad, PadShape, Track, Via, Zone};
use ecad_model::fabrication::{Evidence, HoleFunction, HoleRecord};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::statistics::conductors::{
    ConductorLayer, ConductorLimits, ConductorStatistics, Spread,
};
use ecad_model::statistics::{
    Completeness, DetailOptions, Located, Measurements, MinimumState, StatisticsOptions,
};
use ecad_model::{Board, Owner};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Contour {
    Contour::rect(at(x, y), at(x + w, y + h))
}

/// A board of 30 mm by 20 mm with two copper layers.
fn board() -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 30.0, 20.0)],
        ..Board::new(2)
    }
}

fn area(layer: Layer, contour: Contour, net: Option<NetId>) -> Graphic {
    let shape = Shape::Polygon(Polygon::simple(contour));
    Graphic {
        filled: true,
        net,
        ..Graphic::new(layer, shape, Stroke::default())
    }
}

fn track(from: Point, to: Point, width: f64, net: Option<NetId>) -> Track {
    let line = Shape::Line {
        start: from,
        end: to,
    };
    Track {
        net,
        ..Track::new(TOP, mm(width), line)
    }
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

fn statistics(board: &Board) -> ConductorStatistics {
    Measurements::new(board, &StatisticsOptions::default()).conductors(&DetailOptions::default())
}

fn top(board: &Board) -> ConductorLayer {
    statistics(board).layers.remove(0)
}

fn codes(statistics: &ConductorStatistics) -> Vec<(&str, Option<u32>)> {
    let notes = statistics.notes.iter();
    notes
        .map(|n| {
            let code = n.code.strip_prefix("model.statistics.");
            (code.expect("a code of the statistics"), n.count)
        })
        .collect()
}

/// Within 2 µm, which is what the chords of round ends leave.
#[track_caller]
fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 2.0, "{value} is not {expected}");
}

#[track_caller]
fn least(spread: &Spread) -> &Located {
    let least = spread.least_um.as_ref().expect("a smallest value");
    let values = spread.spread_um.as_ref().expect("a spread");
    assert_eq!(values.min, least.value);
    least
}

fn count(spread: &Spread) -> usize {
    spread.spread_um.as_ref().map_or(0, |s| s.count)
}

/// PV-STAT-14.1, 14.2: the width of the pen counts with the length that it draws.
#[test]
fn nominal_widths_count_by_length() {
    let mut b = board();
    b.tracks
        .push(track(at(1.0, 1.0), at(10.0, 1.0), 0.2, Some(0)));
    b.tracks
        .push(track(at(1.0, 5.0), at(4.0, 5.0), 0.12, Some(0)));
    b.tracks
        .push(track(at(1.0, 9.0), at(1.0, 9.0), 0.05, Some(0)));
    let layer = top(&b);
    let nominal = layer.nominal.expect("tracks");
    let narrowest = least(&nominal);
    assert_eq!(narrowest.value, 120.0);
    assert_eq!((narrowest.from, narrowest.to), (at(1.0, 5.0), at(4.0, 5.0)));
    assert_eq!(narrowest.owners, [Owner::Track(1)]);
    let spread = nominal.spread_um.expect("a spread");
    assert_eq!((spread.count, spread.median, spread.p5), (2, 200.0, 120.0));
    assert!((spread.mean - 180.0).abs() < 1e-9);
    let filled = nominal.intervals_um.iter().filter(|i| i.count > 0);
    let rows: Vec<_> = filled.map(|i| (i.from, i.weight, i.percent)).collect();
    assert_eq!(rows, [(100.0, 3.0, 25.0), (200.0, 9.0, 75.0)]);
}

/// PV-STAT-14.3, 14.4, 14.5: the width of the copper and its necks, whatever it is drawn with.
#[test]
fn copper_is_as_wide_as_it_is_and_not_as_it_is_drawn() {
    let mut b = board();
    // Two lines that overlap make one of 0.3 mm, between two plates of 3 mm.
    for y in [5.0, 5.1] {
        b.tracks.push(track(at(3.0, y), at(10.0, y), 0.2, Some(0)));
    }
    for x in [1.0, 9.0] {
        b.graphics.push(area(TOP, rect(x, 3.5, 3.0, 3.0), Some(0)));
    }
    let layer = top(&b);
    let narrowest = least(&layer.width);
    close(narrowest.value, 300.0);
    assert_eq!(narrowest.layer, Some(TOP));
    let [low, high] = [narrowest.from.y, narrowest.to.y];
    assert_eq!(low.min(high), mm(4.9));
    assert_eq!(low.max(high), mm(5.2));
    let mut samples = layer.width.intervals_um.iter();
    let samples = samples.find(|i| i.to == Some(400.0));
    // Both sides of the 5 mm between the plates.
    let samples = samples.expect("the interval from 300");
    assert!((samples.weight - 10.0).abs() < 0.3, "{samples:?}");
    assert_eq!((count(&layer.neck), count(&layer.piece_width)), (1, 1));
    close(least(&layer.neck).value, 300.0);
    assert_eq!(statistics(&b).limits.neck_um, layer.neck.least_um);
}

/// PV-STAT-14.3, 14.5, 14.6: copper and gaps that taper have widths, and are not beyond reach.
#[test]
fn tapers_have_widths() {
    let mut b = board();
    let taper = [at(1.0, 9.5), at(11.0, 7.5), at(11.0, 12.5), at(1.0, 10.5)];
    b.graphics
        .push(area(TOP, Contour::from_points(&taper), Some(0)));
    let layer = top(&b);
    let width = least(&layer.width);
    // Half the narrow end over the cosine less the sine that each side turns by, for the circle that touches it too.
    let side = 0.2_f64.atan();
    let circle = 1000.0 * side.cos() / (1.0 - side.sin());
    assert!((width.value - circle).abs() < 0.01 * circle, "{width:?}");
    assert!(count(&layer.width) > 130, "{}", count(&layer.width));
    assert_eq!(layer.piece_width.beyond_reach, 0);
    assert_eq!(least(&layer.piece_width).value, width.value);
}

/// PV-STAT-14.3, 14.6: the copper around a plated hole is no narrow place, the web beside an unplated one is, and no
/// hole is a gap.
#[test]
fn plated_holes_are_copper_and_no_hole_is_a_gap() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(1.0, 1.0, 2.0, 2.0), None));
    b.holes.push(hole(1.4, 2.0, 0.5, true));
    let layer = top(&b);
    close(least(&layer.width).value, 2000.0);
    assert_eq!(count(&layer.gap), 0);
    b.holes.push(hole(2.6, 2.0, 0.5, false));
    let layer = top(&b);
    close(least(&layer.width).value, 150.0);
    assert_eq!((count(&layer.gap), layer.gap.least_um), (0, None));
}

/// PV-STAT-14.6, 14.7: gaps between pieces are exact, and notches count as gaps of one piece.
#[test]
fn gaps_lie_between_and_inside_pieces() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(1.0, 1.0, 2.0, 2.0), None));
    b.graphics.push(area(TOP, rect(3.3, 3.4, 2.0, 2.0), None));
    let layer = top(&b);
    let gap = least(&layer.piece_gap);
    close(gap.value, 500.0);
    let mut ends = [gap.from, gap.to];
    ends.sort();
    assert_eq!(ends, [at(3.0, 3.0), at(3.3, 3.4)]);
    assert_eq!(gap.owners.len(), 2);
    assert_eq!(
        (count(&layer.piece_gap), layer.piece_gap.beyond_reach),
        (2, 0)
    );
    assert_eq!(layer.gap.least_um, layer.piece_gap.least_um);

    // A slot of 0.1 mm into one piece.
    let mut slot = Graphic {
        clear: true,
        ..area(TOP, rect(2.0, 1.0, 0.1, 1.0), None)
    };
    slot.net = None;
    b.graphics.push(slot);
    let layer = top(&b);
    close(least(&layer.gap).value, 100.0);
    close(least(&layer.piece_gap).value, 500.0);
}

/// PV-STAT-14.8: clearance counts between known different nets only, and is unknown without nets.
#[test]
fn clearance_is_between_known_nets() {
    let mut b = board();
    b.graphics
        .push(area(TOP, rect(1.0, 1.0, 4.0, 1.0), Some(0)));
    b.graphics
        .push(area(TOP, rect(1.0, 2.2, 4.0, 1.0), Some(0)));
    b.graphics
        .push(area(TOP, rect(5.5, 1.0, 1.0, 1.0), Some(1)));
    b.graphics.push(area(TOP, rect(6.6, 1.0, 1.0, 1.0), None));
    let s = statistics(&b);
    let layer = &s.layers[0];
    close(least(&layer.piece_gap).value, 100.0);
    let clearance = layer.net_clearance.as_ref().expect("known nets");
    let nearest = least(clearance);
    close(nearest.value, 500.0);
    assert_eq!(nearest.owners, [Owner::Graphic(0), Owner::Graphic(2)]);
    // Every side of the two pieces of net 0 and that of net 1 has samples, and none is out of reach.
    let (samples, far) = (count(clearance), clearance.beyond_reach);
    assert_eq!(samples + far, 240);
    assert!(samples > 200, "{samples}");
    assert_eq!(s.limits.net_clearance_um, clearance.least_um);
    assert!(codes(&s).contains(&("copper-without-net", Some(1))));

    for graphic in &mut b.graphics {
        graphic.net = None;
    }
    assert_eq!(top(&b).net_clearance, None);
}

/// PV-STAT-14.8: copper that two nets share has no clearance between them.
#[test]
fn a_net_tie_joins_its_nets() {
    let mut b = board();
    b.graphics
        .push(area(TOP, rect(1.0, 1.0, 2.0, 1.0), Some(0)));
    b.graphics
        .push(area(TOP, rect(3.0, 1.0, 2.0, 1.0), Some(1)));
    b.graphics
        .push(area(TOP, rect(5.4, 1.0, 1.0, 1.0), Some(1)));
    b.graphics
        .push(area(TOP, rect(7.0, 1.0, 1.0, 1.0), Some(2)));
    let layer = top(&b);
    assert_eq!(count(&layer.piece_gap), 3);
    close(least(&layer.piece_gap).value, 400.0);
    let clearance = layer.net_clearance.expect("known nets");
    close(least(&clearance).value, 600.0);
}

/// PV-STAT-14.9: the way from each piece to the outer edge and to cut-outs.
#[test]
fn copper_keeps_off_the_edge_and_cutouts() {
    let mut b = board();
    b.cutouts.push(rect(10.0, 5.0, 2.0, 2.0));
    b.graphics.push(area(TOP, rect(0.4, 5.0, 2.0, 2.0), None));
    b.graphics.push(area(TOP, rect(8.0, 5.0, 1.75, 2.0), None));
    // It runs over the edge.
    b.graphics.push(area(TOP, rect(28.0, 9.0, 4.0, 2.0), None));
    let layer = top(&b);
    let edge = layer.to_edge.expect("an outline");
    assert_eq!((count(&edge), edge.beyond_reach), (3, 0));
    close(edge.spread_um.as_ref().expect("a spread").median, 400.0);
    let nearest = least(&edge);
    assert_eq!((nearest.value, nearest.from.x), (0.0, mm(30.0)));
    let cutout = layer.to_cutout.expect("an outline");
    assert_eq!((count(&cutout), cutout.beyond_reach), (1, 2));
    let nearest = least(&cutout);
    close(nearest.value, 250.0);
    assert_eq!((nearest.from.x, nearest.to.x), (mm(9.75), mm(10.0)));

    b.outlines.clear();
    b.cutouts.clear();
    let s = statistics(&b);
    assert_eq!(
        (&s.layers[0].to_edge, &s.layers[0].to_cutout),
        (&None, &None)
    );
    assert!(codes(&s).contains(&("no-outline", None)));
}

/// PV-STAT-14.10: unplated holes and slots keep off all copper, measured from their wall.
#[test]
fn unplated_holes_keep_off_all_copper() {
    let mut b = board();
    b.graphics
        .push(area(TOP, rect(1.0, 1.0, 2.0, 8.0), Some(0)));
    b.holes.push(hole(4.0, 2.0, 1.0, false));
    let mut slot = hole(5.0, 7.0, 1.0, false);
    slot.drill.slot_length = Some(mm(3.0));
    b.holes.push(slot);
    b.holes.push(hole(20.0, 7.0, 1.0, false));
    let layer = top(&b);
    let holes = &layer.to_unplated_hole;
    assert_eq!((count(holes), holes.beyond_reach), (2, 1));
    let nearest = least(holes);
    close(nearest.value, 500.0);
    close(holes.spread_um.as_ref().expect("a spread").max, 500.0);
    assert_eq!((nearest.from, nearest.to), (at(3.5, 2.0), at(3.0, 2.0)));
    assert_eq!(nearest.owners, [Owner::Hole(0), Owner::Graphic(0)]);

    // In the middle of copper it has none between.
    b.holes.push(hole(2.0, 5.0, 0.6, false));
    assert_eq!(least(&top(&b).to_unplated_hole).value, 0.0);
}

/// PV-STAT-14.11: a plated hole keeps off copper of other nets, not off that of its own.
#[test]
fn plated_holes_keep_off_other_nets() {
    let mut b = board();
    let via = Via {
        net: Some(0),
        ..Via::new(at(5.0, 5.0), mm(0.8), mm(0.4))
    };
    b.vias.push(via);
    b.tracks
        .push(track(at(2.0, 5.5), at(8.0, 5.5), 0.1, Some(0)));
    b.tracks
        .push(track(at(2.0, 6.0), at(8.0, 6.0), 0.2, Some(1)));
    let s = statistics(&b);
    let holes = &s.layers[0].to_plated_hole;
    let nearest = least(holes);
    close(nearest.value, 700.0);
    assert_eq!(nearest.owners, [Owner::Via(0), Owner::Track(1)]);
    assert_eq!(count(holes), 1);
    let bottom = &s.layers[1].to_plated_hole;
    assert_eq!((count(bottom), bottom.beyond_reach), (0, 1));
}

/// PV-STAT-14.11, 14.12: on a board without nets, copper that a hole touches on any layer is its own.
#[test]
fn holes_without_nets_own_what_they_touch() {
    let mut b = board();
    b.graphics.push(area(TOP, rect(1.0, 1.0, 1.0, 1.0), None));
    b.graphics.push(area(TOP, rect(2.2, 1.0, 1.0, 1.0), None));
    b.graphics.push(area(TOP, rect(4.0, 1.0, 1.0, 1.0), None));
    b.graphics
        .push(area(BOTTOM, rect(1.0, 1.0, 3.0, 1.0), None));
    b.holes.push(hole(1.5, 1.5, 0.4, true));
    b.holes.push(hole(2.7, 1.5, 0.4, true));
    let s = statistics(&b);
    // Both holes join both pieces through the bottom, so only the third piece is other copper.
    let holes = &s.layers[0].to_plated_hole;
    assert_eq!(count(holes), 2);
    close(least(holes).value, 1100.0);
    assert_eq!(s.layers[1].to_plated_hole.beyond_reach, 2);

    // One that touches nothing, and one of unknown plating, are not decided.
    b.holes.push(hole(6.0, 1.5, 0.4, true));
    b.holes.push(hole(8.0, 1.5, 0.4, true));
    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Unknown,
        ..HoleRecord::new(Owner::Hole(3))
    });
    let s = statistics(&b);
    assert_eq!(s.layers[0].undecided_holes, 2);
    assert_eq!(count(&s.layers[0].to_plated_hole), 2);
    assert!(codes(&s).contains(&("hole-undecided", Some(4))));
}

/// PV-STAT-14.13: curves are measured as curves.
#[test]
fn curved_copper_is_measured() {
    let mut b = board();
    let arc = |radius: f64, width: f64| {
        let shape = Shape::Arc {
            center: at(10.0, 10.0),
            radius: mm(radius),
            start_angle: 0.0,
            sweep: 180.0,
        };
        Track::new(TOP, mm(width), shape)
    };
    b.tracks.extend([arc(3.0, 0.3), arc(3.5, 0.3)]);
    let layer = top(&b);
    let width = layer.width.spread_um.expect("a spread");
    assert!(width.count > 300);
    close(width.min, 300.0);
    close(width.p99, 300.0);
    let gap = layer.gap.spread_um.expect("a spread");
    close(gap.min, 200.0);
    close(gap.median, 200.0);
}

/// PV-STAT-14.1, 14.13: what is unknown is `None`, and nothing gives no value.
#[test]
fn what_cannot_be_measured_is_unknown() {
    let mut b = Board::new(3);
    b.negative_planes.push(Layer::Copper(1));
    b.graphics.push(area(TOP, rect(1.0, 1.0, 9.0, 0.2), None));
    let s = statistics(&b);
    assert_eq!(s.layers[0].nominal, None);
    close(least(&s.layers[0].width).value, 200.0);
    assert_eq!(
        (count(&s.layers[1].width), &s.layers[1].to_edge),
        (0, &None)
    );
    let codes = codes(&s);
    assert!(codes.contains(&("conductors-unknown", None)));
    assert!(codes.contains(&("endless-plane", None)));

    let empty = statistics(&board());
    assert_eq!(empty.limits, ConductorLimits::default());
    let nominal = empty.layers[0].nominal.as_ref().expect("known to be none");
    assert_eq!((count(nominal), nominal.intervals_um.len()), (0, 13));
}

/// PV-STAT-14.13: odd sizes and options do not panic, and give no value that is not a number.
#[test]
fn odd_boards_do_not_panic() {
    let mut b = board();
    b.tracks
        .push(track(at(1.0, 1.0), at(1.0, 1.0), 0.2, Some(7)));
    b.tracks
        .push(track(at(1.0, 1.0), at(5.0, 1.0), -0.2, Some(0)));
    b.pads.push(Pad {
        shape: PadShape::Oval,
        size: Size::new(mm(1.0), mm(2.0)),
        rotation: f64::NAN,
        ..Pad::default()
    });
    b.zones.push(Zone::new(TOP, Contour::default()));
    b.vias.push(Via::new(at(3.0, 3.0), 0, 0));
    for (sample, reach) in [
        (0.0, 5.0),
        (-1.0, -1.0),
        (0.1, f64::NAN),
        (f64::INFINITY, 1e300),
    ] {
        let mut options = DetailOptions::default();
        (options.sample_mm, options.reach_mm) = (sample, reach);
        options.width_intervals_um.clear();
        let measured = Measurements::new(&b, &StatisticsOptions::default());
        let s = measured.conductors(&options);
        let spreads = s.layers.iter().filter_map(|l| l.width.spread_um.as_ref());
        assert!(spreads.into_iter().all(|d| d.mean.is_finite()));
    }
}

/// PV-STAT-14.14: the statistics are saved and read back as JSON.
#[cfg(feature = "serde")]
#[test]
fn conductor_statistics_are_saved_as_json() {
    let mut b = board();
    b.tracks
        .push(track(at(1.0, 1.0), at(5.0, 1.0), 0.25, Some(0)));
    b.tracks
        .push(track(at(1.0, 2.0), at(5.0, 2.0), 0.25, Some(1)));
    b.vias.push(Via::new(at(5.0, 1.0), mm(0.8), mm(0.4)));
    let s = statistics(&b);
    assert!(s.limits.net_clearance_um.is_some());
    let json = serde_json::to_string(&s).expect("JSON");
    let read: ConductorStatistics = serde_json::from_str(&json).expect("statistics");
    let widths = |s: &ConductorStatistics| s.layers.iter().map(|l| count(&l.width)).sum::<usize>();
    assert_eq!((read.layers.len(), widths(&read)), (2, widths(&s)));
    assert_eq!(read.notes, s.notes);
}

fn reaching(board: &Board, reach_mm: f64) -> ConductorStatistics {
    let mut options = DetailOptions::default();
    options.reach_mm = reach_mm;
    Measurements::new(board, &StatisticsOptions::default()).conductors(&options)
}

fn squares(places: &[(f64, NetId)]) -> Board {
    let mut b = board();
    for &(x, net) in places {
        let square = rect(x, 9.0, 1.0, 1.0);
        b.graphics.push(area(TOP, square, Some(net)));
    }
    b
}

/// The state, and how many things are measured, beyond reach and unknown.
fn tally(c: &Completeness) -> (MinimumState, usize, usize, usize) {
    (c.state, c.measured, c.beyond_reach, c.unknown)
}

/// PV-STAT-7.10, 7.11: a gap of 8 mm is above a reach of 5 mm, and exact within 10 mm.
#[test]
fn a_gap_beyond_the_reach_is_a_lower_bound() {
    let b = squares(&[(2.0, 0), (11.0, 1)]);
    let near = reaching(&b, 5.0);
    let layer = &near.layers[0];
    let clearance = layer.net_clearance.as_ref().expect("known nets");
    for spread in [&layer.gap, &layer.piece_gap, clearance] {
        assert_eq!((&spread.least_um, &spread.spread_um), (&None, &None));
        let found = spread.completeness;
        assert_eq!(found.state, MinimumState::LowerBound);
        assert_eq!((found.reach_mm, found.measured), (Some(5.0), 0));
        assert!(!found.is_complete() && found.beyond_reach > 0);
    }
    assert_eq!(layer.piece_gap.completeness.beyond_reach, 2);
    assert_eq!(clearance.completeness.beyond_reach, clearance.beyond_reach);
    // The bottom has no copper, which takes nothing from what is known of the top.
    let limits = &near.limit_completeness;
    assert_eq!(limits.net_clearance, clearance.completeness);

    let far = reaching(&b, 10.0);
    let layer = &far.layers[0];
    let clearance = layer.net_clearance.as_ref().expect("known nets");
    for spread in [&layer.gap, &layer.piece_gap, clearance] {
        assert_eq!(least(spread).value, 8000.0);
        assert_eq!(spread.completeness.state, MinimumState::Exact);
        assert_eq!(spread.completeness.reach_mm, Some(10.0));
    }
    assert!(layer.piece_gap.completeness.is_complete());
    assert_eq!(far.limit_completeness.gap.state, MinimumState::Exact);
}

/// PV-STAT-7.11: every measurement has a value of exactly the reach, and none of 1 µm more.
#[test]
fn a_value_of_exactly_the_reach_is_measured() {
    // Sums like 8.1 + 5 are not exact in binary.
    for x in [2.0, 2.1, 7.3] {
        let mut b = squares(&[(x, 0), (x + 6.0, 1)]);
        b.graphics
            .push(area(TOP, rect(1.0, 0.0, 28.0, 4.0), Some(0)));
        let mut unplated = hole(x + 0.5, 15.5, 1.0, false);
        unplated.drill.diameter = mm(1.0);
        b.holes.push(unplated);
        let s = reaching(&b, 5.0);
        let layer = &s.layers[0];
        let clearance = layer.net_clearance.as_ref().expect("known nets");
        for spread in [
            &layer.gap,
            &layer.piece_gap,
            clearance,
            &layer.to_unplated_hole,
        ] {
            assert_eq!(least(spread).value, 5000.0, "{x}");
            assert_eq!(spread.completeness.state, MinimumState::Exact);
        }
        let s = reaching(&b, 4.999);
        let layer = &s.layers[0];
        let clearance = layer.net_clearance.as_ref().expect("known nets");
        for spread in [
            &layer.gap,
            &layer.piece_gap,
            clearance,
            &layer.to_unplated_hole,
        ] {
            assert_eq!(spread.least_um, None, "{x}");
            assert_eq!(spread.completeness.state, MinimumState::LowerBound);
        }
    }
    // Corners are rounded more on a large board, and a wide reach needs no more luck.
    let mut b = squares(&[(2.1, 0), (33.4, 1)]);
    b.outlines = vec![rect(0.0, 0.0, 500.0, 400.0)];
    let s = reaching(&b, 30.3);
    let layer = &s.layers[0];
    let clearance = layer.net_clearance.as_ref().expect("known nets");
    let found = [&layer.gap, &layer.piece_gap, clearance];
    assert!(
        found
            .iter()
            .all(|s| s.completeness.state == MinimumState::Exact)
    );
    // A width too.
    let mut b = board();
    b.graphics
        .push(area(TOP, rect(1.1, 1.3, 20.0, 5.0), Some(0)));
    let wide = |reach| reaching(&b, reach).layers.remove(0);
    let layer = wide(5.0);
    assert_eq!(least(&layer.width).value, 5000.0);
    assert!(
        layer.width.completeness.is_complete(),
        "{:?}",
        layer.width.completeness
    );
    let layer = wide(4.999);
    assert_eq!(layer.width.completeness.state, MinimumState::LowerBound);
    let state = (MinimumState::LowerBound, 0, 1, 0);
    assert_eq!(tally(&layer.piece_width.completeness), state);
}

/// PV-STAT-7.10: a gap that is found is exact, also when other pieces have none within the reach.
#[test]
fn mixed_distances_have_an_exact_minimum_and_an_incomplete_spread() {
    let b = squares(&[(2.0, 0), (4.0, 1), (13.0, 2)]);
    let s = reaching(&b, 5.0);
    let layer = &s.layers[0];
    assert_eq!(least(&layer.piece_gap).value, 1000.0);
    let state = (MinimumState::Exact, 2, 1, 0);
    assert_eq!(tally(&layer.piece_gap.completeness), state);
    assert!(!layer.piece_gap.completeness.is_complete());
    let clearance = layer.net_clearance.as_ref().expect("known nets");
    assert_eq!(clearance.completeness.state, MinimumState::Exact);
    assert_eq!(clearance.completeness.measured, count(clearance));
    assert!(clearance.completeness.beyond_reach >= 40);
}

/// PV-STAT-7.10: without two things to measure between there is no pair, and that is not beyond reach.
#[test]
fn nothing_to_measure_to_is_no_pair() {
    let no_pair = (MinimumState::NoPair, 0, 0, 0);
    let mut b = squares(&[(2.0, 0)]);
    b.vias.push(Via {
        net: Some(0),
        ..Via::new(at(12.0, 9.5), mm(0.8), mm(0.4))
    });
    let s = reaching(&b, 5.0);
    let top = &s.layers[0];
    let clearance = top.net_clearance.as_ref().expect("known nets");
    let cutout = top.to_cutout.as_ref().expect("an outline");
    for spread in [
        clearance,
        cutout,
        &top.to_plated_hole,
        &top.to_unplated_hole,
    ] {
        assert_eq!(tally(&spread.completeness), no_pair);
        assert!(spread.completeness.is_complete());
    }
    // Both are copper of one net, but two pieces.
    let gap = top.piece_gap.completeness;
    assert_eq!(gap.state, MinimumState::LowerBound);
    // One piece has a gap only where it turns back towards itself.
    let mut b = squares(&[(2.0, 0)]);
    assert_eq!(
        tally(&reaching(&b, 5.0).layers[0].gap.completeness),
        no_pair
    );
    assert_eq!(tally(&reaching(&b, 5.0).limit_completeness.gap), no_pair);
    let bracket = [(10.0, 1.0), (22.0, 1.0), (22.0, 11.0), (20.0, 11.0)];
    let bracket = bracket
        .into_iter()
        .chain([(20.0, 2.0), (12.0, 2.0), (12.0, 11.0), (10.0, 11.0)]);
    let points: Vec<Point> = bracket.map(|(x, y)| at(x, y)).collect();
    b.graphics[0] = area(TOP, Contour::from_points(&points), Some(0));
    let gap = |reach| reaching(&b, reach).layers.remove(0).gap;
    assert_eq!(gap(5.0).completeness.state, MinimumState::LowerBound);
    assert_eq!(least(&gap(10.0)).value, 8000.0);
}

/// PV-STAT-7.10: what the source does not tell is missing, not beyond reach.
#[test]
fn unknown_geometry_is_told_apart() {
    let mut b = Board::new(3);
    b.negative_planes.push(Layer::Copper(1));
    b.graphics.push(area(TOP, rect(1.0, 1.0, 9.0, 0.2), None));
    let s = reaching(&b, 5.0);
    let missing = (MinimumState::MissingGeometry, 0, 0, 1);
    assert_eq!(tally(&s.layers[1].width.completeness), missing);
    assert_eq!(tally(&s.layers[1].piece_gap.completeness), missing);
    let limits = &s.limit_completeness;
    assert_eq!(limits.to_edge.state, MinimumState::MissingGeometry);
    assert_eq!(limits.net_clearance.state, MinimumState::MissingGeometry);
    // The width of the top is known, and that of the plane is not.
    assert_eq!(
        (limits.width.state, limits.width.unknown),
        (MinimumState::Exact, 1)
    );
    assert!(!limits.width.is_complete());

    // A hole of unknown plating, and copper without a net.
    let mut b = squares(&[(2.0, 0)]);
    b.graphics.push(area(TOP, rect(5.0, 9.0, 1.0, 1.0), None));
    b.holes.push(hole(12.0, 9.5, 0.4, true));
    let layer = top(&b);
    assert_eq!(tally(&layer.to_plated_hole.completeness), missing);
    let clearance = layer.net_clearance.expect("known nets");
    assert_eq!(tally(&clearance.completeness), missing);
}

/// PV-STAT-7.10: statistics without the completeness still read, and do not claim any.
#[cfg(feature = "serde")]
#[test]
fn older_statistics_have_no_recorded_completeness() {
    let s = reaching(&squares(&[(2.0, 0), (4.0, 1)]), 5.0);
    let mut json = serde_json::to_value(&s).expect("JSON");
    let gap = &mut json["layers"][0]["piece_gap"];
    assert_eq!(gap["completeness"]["state"], "exact");
    gap.as_object_mut()
        .expect("a spread")
        .remove("completeness");
    json.as_object_mut()
        .expect("statistics")
        .remove("limit_completeness");
    let read: ConductorStatistics = serde_json::from_value(json).expect("statistics");
    let found = read.layers[0].piece_gap.completeness;
    assert_eq!(found.state, MinimumState::Unrecorded);
    assert!(!found.is_complete());
    assert_eq!(read.limits, s.limits);
}

/// Two bars that a strip on the bottom can join: a plated hole joins it to the left one, and a hole of this plating to the
/// right one, 2 mm further.
fn joined_by(usual: bool, plating: Evidence) -> ConductorStatistics {
    let mut b = board();
    b.graphics.push(area(TOP, rect(1.0, 1.0, 1.0, 1.0), None));
    b.graphics.push(area(TOP, rect(4.0, 1.0, 1.0, 1.0), None));
    b.graphics
        .push(area(BOTTOM, rect(1.0, 1.0, 4.0, 1.0), None));
    b.holes.push(hole(1.5, 1.5, 0.4, true));
    b.holes.push(hole(4.5, 1.5, 0.4, usual));
    b.fabrication.holes.push(HoleRecord {
        plating,
        ..HoleRecord::new(Owner::Hole(1))
    });
    statistics(&b)
}

/// PV-STAT-14.16, 22.14: the way to copper that only an uncertain join connects is no clearance, and is not left out.
#[test]
fn an_uncertain_join_leaves_a_clearance_uncertain() {
    for usual in [true, false] {
        let s = joined_by(usual, Evidence::Unknown);
        let layer = &s.layers[0];
        let uncertain = least(&layer.uncertain_to_plated_hole);
        close(uncertain.value, 2300.0);
        assert_eq!(uncertain.owners[0], Owner::Hole(0));
        assert_eq!(count(&layer.to_plated_hole), 0);
        assert_eq!(layer.to_plated_hole.completeness.unknown, 2);
        assert!(codes(&s).contains(&("uncertain-clearance", Some(1))));
    }
    // Known plating decides it.
    let s = joined_by(true, Evidence::Stated);
    let layer = &s.layers[0];
    assert_eq!(count(&layer.uncertain_to_plated_hole), 0);
    assert_eq!(
        tally(&layer.to_plated_hole.completeness).0,
        MinimumState::NoPair
    );
    let s = joined_by(false, Evidence::Stated);
    let layer = &s.layers[0];
    close(least(&layer.to_plated_hole).value, 2300.0);
    assert_eq!(count(&layer.uncertain_to_plated_hole), 0);
    assert_eq!(layer.to_plated_hole.completeness.unknown, 0);
}

/// PV-STAT-14.17: a plated hole has no clearance where a back drill took its wall, and an undecided one where nothing tells.
#[test]
fn a_back_drilled_hole_has_no_clearance_there() {
    let mut b = Board::new(4);
    b.outlines = board().outlines;
    let copper = [TOP, Layer::Copper(1), Layer::Copper(2), BOTTOM];
    for layer in copper {
        b.graphics
            .push(area(layer, rect(6.0, 4.0, 1.0, 2.0), Some(1)));
    }
    b.vias.push(Via {
        net: Some(0),
        ..Via::new(at(5.0, 5.0), 0, mm(0.4))
    });
    b.holes.push(Hole {
        span: Some(LayerSpan {
            from: Layer::Copper(2),
            to: BOTTOM,
        }),
        ..hole(5.0, 5.0, 0.8, false)
    });
    let of = |b: &Board| {
        let layers = statistics(b).layers;
        let row = |l: &ConductorLayer| (count(&l.to_plated_hole), l.undecided_holes);
        layers.iter().map(row).collect::<Vec<_>>()
    };
    assert_eq!(of(&b), [(1, 0), (1, 0), (0, 0), (0, 0)]);
    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Stated,
        ..HoleRecord::new(Owner::Hole(0))
    });
    let undecided = of(&b);
    assert!(
        undecided
            .iter()
            .all(|(plated, open)| *plated == 0 && *open > 0)
    );
}

/// PV-STAT-14.12: a hole has the net of any of its objects, and none when they contradict each other.
#[test]
fn a_hole_has_the_net_of_all_its_objects() {
    let via = |net| Via {
        net,
        ..Via::new(at(5.0, 5.0), 0, mm(0.4))
    };
    let of = |nets: [Option<NetId>; 2]| {
        let mut b = board();
        for (y, net) in [(6.0, 0), (8.0, 1)] {
            b.graphics
                .push(area(TOP, rect(4.0, y, 2.0, 1.0), Some(net)));
        }
        b.vias = nets.map(via).to_vec();
        let layer = top(&b);
        let found = layer.to_plated_hole.least_um.map(|l| l.value.round());
        (found, layer.undecided_holes)
    };
    for nets in [[None, Some(0)], [Some(0), None], [Some(0), Some(0)]] {
        assert_eq!(of(nets), (Some(2800.0), 0));
    }
    for nets in [[Some(1), Some(0)], [Some(0), Some(1)]] {
        assert_eq!(of(nets), (None, 1));
    }
}

fn within(b: &Board, reach: f64) -> ConductorStatistics {
    let mut options = DetailOptions::default();
    options.reach_mm = reach;
    Measurements::new(b, &StatisticsOptions::default()).conductors(&options)
}

/// PV-STAT-14.4, 7.10: a neck up to the reach is found also where its ends are wider than the reach.
#[test]
fn a_neck_near_the_reach_is_found() {
    let mut b = board();
    b.graphics = [
        (2.0, 2.0, 9.0, 9.0),
        (20.0, 2.0, 9.0, 9.0),
        (10.0, 4.0, 11.0, 4.0),
    ]
    .map(|(x, y, w, h)| area(TOP, rect(x, y, w, h), Some(0)))
    .to_vec();
    let of = |reach| {
        let s = within(&b, reach);
        let state = s.limit_completeness.neck.state;
        (s.limits.neck_um.map(|l| l.value), state)
    };
    for reach in [10.0, 5.0, 4.0] {
        assert_eq!(of(reach), (Some(4000.0), MinimumState::Exact), "{reach}");
    }
    assert_eq!(of(3.9), (None, MinimumState::LowerBound));
}

/// PV-STAT-14.15: a T turns by 90 degrees at two places apart and never back towards itself, so it has no gap.
#[test]
fn a_t_has_no_gap() {
    let mut b = board();
    let parts = [rect(5.0, 10.0, 12.0, 1.0), rect(10.5, 2.0, 1.0, 8.5)];
    b.graphics = parts.map(|r| area(TOP, r, None)).to_vec();
    let state = |b: &Board, reach| within(b, reach).layers[0].gap.completeness.state;
    assert_eq!(state(&b, 5.0), MinimumState::NoPair);
    assert_eq!(state(&b, 1000.0), MinimumState::NoPair);
    // With another foot it is a U, whose gap of 11 mm is beyond the reach.
    b.graphics[1] = area(TOP, rect(5.0, 2.0, 1.0, 8.5), None);
    b.graphics.push(area(TOP, rect(16.0, 2.0, 1.0, 8.5), None));
    assert_eq!(state(&b, 5.0), MinimumState::LowerBound);
}

/// PV-STAT-14.18: nobody knows how far a hole of unknown layers is from the copper of a layer.
#[test]
fn a_hole_of_unknown_layers_has_no_clearance() {
    let drill = Some(HoleFunction::BackDrill);
    for (plated, function, plating) in [
        (true, None, Evidence::Stated),
        (false, None, Evidence::Stated),
        (false, drill, Evidence::Stated),
        (false, drill, Evidence::Unknown),
    ] {
        let mut b = Board::new(4);
        b.outlines = board().outlines;
        b.graphics = vec![
            area(TOP, rect(4.0, 4.0, 2.0, 2.0), Some(0)),
            area(Layer::Copper(2), rect(5.3, 4.0, 2.0, 2.0), Some(1)),
        ];
        b.holes.push(hole(5.0, 5.0, 0.4, plated));
        b.fabrication.holes.push(HoleRecord {
            plating,
            span: Evidence::Unknown,
            function,
            ..HoleRecord::new(Owner::Hole(0))
        });
        let s = statistics(&b);
        assert!(codes(&s).contains(&("hole-undecided", Some(4))));
        let layer = &s.layers[2];
        let [own, other] = if plated {
            [&layer.to_plated_hole, &layer.to_unplated_hole]
        } else {
            [&layer.to_unplated_hole, &layer.to_plated_hole]
        };
        assert_eq!((count(own), count(other)), (0, 0));
        assert_eq!(own.completeness.state, MinimumState::MissingGeometry);
        assert_eq!(
            (own.completeness.unknown, other.completeness.unknown),
            (1, 0)
        );
        assert_eq!(layer.undecided_holes, 1);
    }
}

/// PV-STAT-14.15: a hole that is known to be plated is not missing among the unplated ones.
#[test]
fn a_plated_hole_is_no_unknown_unplated_one() {
    let mut b = board();
    b.graphics
        .push(area(TOP, rect(4.0, 4.0, 2.0, 2.0), Some(0)));
    b.holes.push(hole(9.0, 5.0, 0.4, true));
    let of = |b: &Board| {
        let layer = top(b);
        let [a, b] = [layer.to_unplated_hole, layer.to_plated_hole].map(|s| s.completeness);
        ((a.state, a.unknown), (b.state, b.unknown))
    };
    let missing = (MinimumState::MissingGeometry, 1);
    assert_eq!(of(&b), ((MinimumState::NoPair, 0), missing));
    // Of unknown plating it can be either.
    b.fabrication.holes.push(HoleRecord {
        plating: Evidence::Unknown,
        ..HoleRecord::new(Owner::Hole(0))
    });
    assert_eq!(of(&b), (missing, missing));
}
