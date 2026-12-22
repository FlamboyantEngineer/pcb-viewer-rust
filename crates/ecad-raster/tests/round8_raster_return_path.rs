//! Return path: reference nets, stitching vias and windows.

mod round8_raster_common;

use std::collections::BTreeSet;

use ecad_model::Layer;
use ecad_model::board::{Drill, Pad, PadKind};
use ecad_model::geometry::{Point, Size, mm};
use ecad_model::layer::LayerSpan;
use ecad_raster::FrameSpec;
use ecad_raster::checks::{GapKind, ReturnPathRequest, return_path};
use round8_raster_common::{base, check, track, via, window, zone};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
const PLANE: [f64; 4] = [1.0, 1.0, 39.0, 19.0];

fn kinds(gaps: &[ecad_raster::checks::Gap]) -> Vec<GapKind> {
    gaps.iter().map(|g| g.kind).collect()
}

/// RA8-2: a net does not carry its own return current.
#[test]
fn a_net_is_not_its_own_reference() {
    let mut b = base(&["GND", "PWM", "VCC", "SIG"]);
    b.zones.push(zone(BOTTOM, 1, PLANE));
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    b.vias.push(via(5.0, 10.0, 1));
    b.vias.push(via(35.0, 10.0, 1));
    let r = check(&b, &[1], FrameSpec::default());
    let p = &r.pairs[0];
    let ids = |n: &[ecad_raster::checks::NetRef]| n.iter().map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(ids(&p.reference_nets), [0]);
    assert_eq!(ids(&r.reference_nets), [0]);
    assert_eq!(p.nets[0].covered_pct, 0.0, "{:?}", p.nets);
    assert_eq!(kinds(&p.routes[0].gaps), [GapKind::NoPlane]);
    assert!(r.vias.iter().all(|v| v.nearest_return.is_none()), "{r:?}");

    // Another requested net still has that pour as its power plane.
    b.tracks.push(track(TOP, 3, [5.0, 12.0], [35.0, 12.0]));
    let r = check(&b, &[1, 3], FrameSpec::default());
    let p = &r.pairs[0];
    assert_eq!(ids(&p.reference_nets), [0, 1]);
    assert_eq!(p.nets[0].covered_pct, 0.0, "{:?}", p.nets);
    assert_eq!(p.nets[1].covered_pct, 100.0, "{:?}", p.nets);

    // With a third net's pour on the layer, that is the plane.
    b.zones[0] = zone(BOTTOM, 1, [1.0, 1.0, 19.0, 19.0]);
    b.zones.push(zone(BOTTOM, 2, [21.0, 1.0, 39.0, 19.0]));
    let r = check(&b, &[1], FrameSpec::default());
    let p = &r.pairs[0];
    assert_eq!(ids(&p.reference_nets), [2]);
    assert!((p.nets[0].covered_pct - 47.0).abs() < 2.0, "{:?}", p.nets);

    // Nets given by the caller are taken as given.
    let r = return_path(
        &b,
        &ReturnPathRequest {
            nets: BTreeSet::from([1]),
            reference_nets: Some(BTreeSet::from([1])),
            ..ReturnPathRequest::default()
        },
    )
    .unwrap();
    assert_eq!(ids(&r.pairs[0].reference_nets), [1]);
    assert!(r.pairs[0].nets[0].covered_pct > 40.0);
    assert!(r.vias[0].nearest_return.is_some());
}

/// RA8-2: a crossing over the measured net's own pour is a split even where that pour nearly
/// touches the pieces on both sides.
#[test]
fn an_own_pour_does_not_join_the_plane_pieces() {
    let mut b = base(&["GND", "PWM", "VCC"]);
    b.zones.push(zone(BOTTOM, 2, [1.0, 1.0, 15.0, 19.0]));
    b.zones.push(zone(BOTTOM, 1, [15.0, 1.0, 25.0, 19.0]));
    b.zones.push(zone(BOTTOM, 2, [25.0, 1.0, 39.0, 19.0]));
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    let r = check(&b, &[1], FrameSpec::default());
    let gaps = &r.pairs[0].routes[0].gaps;
    assert_eq!(kinds(gaps), [GapKind::Split]);
    assert!((gaps[0].length_mm - 10.0).abs() < 0.1, "{gaps:?}");
}

/// RA8-3: the plated barrel of the plane's own net is part of the return path.
#[test]
fn stitching_vias_are_not_plane_edges() {
    let mut b = base(&["GND", "SIG", "VCC"]);
    b.zones.push(zone(BOTTOM, 0, PLANE));
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    let left = |b: &ecad_model::Board| {
        let r = check(b, &[1], FrameSpec::default());
        let side = r.pairs[0].routes[0].left.clone();
        (side.min_mm.unwrap(), side.capped)
    };
    let plain = left(&b);
    assert_eq!(plain, (1.0, true));
    b.vias.push(via(20.0, 10.6, 0));
    assert_eq!(left(&b), plain);
    let pad = |plated, net| Pad {
        kind: if plated {
            PadKind::ThroughHole
        } else {
            PadKind::NonPlated
        },
        position: Point::from_mm(20.0, 10.6),
        size: Size::new(mm(0.6), mm(0.6)),
        drill: Some(Drill {
            diameter: mm(0.3),
            plated,
            ..Drill::default()
        }),
        net: Some(net),
        ..Pad::default()
    };
    b.vias.clear();
    b.pads = vec![pad(true, 0)];
    assert_eq!(left(&b), plain);
    // Any other hole is still an edge: not plated, or of another net.
    let is_edge = |(margin, capped): (f32, bool)| !capped && (margin - 0.35).abs() < 0.06;
    b.pads = vec![pad(false, 0)];
    assert!(is_edge(left(&b)), "{:?}", left(&b));
    b.pads = vec![pad(true, 2)];
    assert!(is_edge(left(&b)), "{:?}", left(&b));
    b.pads.clear();
    b.vias.push(via(20.0, 10.6, 2));
    assert!(is_edge(left(&b)), "{:?}", left(&b));

    // A buried via under the trace makes no void in a solid inner plane.
    b.vias.clear();
    b.copper_layer_count = 4;
    b.zones = vec![zone(Layer::Copper(1), 0, PLANE)];
    let mut buried = via(20.0, 10.0, 0);
    buried.span = LayerSpan {
        from: Layer::Copper(1),
        to: BOTTOM,
    };
    b.vias.push(buried);
    let r = check(&b, &[1], FrameSpec::default());
    let route = &r.pairs[0].routes[0];
    assert!(route.gaps.is_empty(), "{:?}", route.gaps);
}

/// RA8-4: a closer look gives a crossing the kind it has on the whole board.
#[test]
fn a_window_does_not_change_the_kind_of_a_gap() {
    let mut b = base(&["GND", "SIG"]);
    for r in [[1.0, 1.0, 19.0, 19.0], [21.0, 1.0, 39.0, 19.0]] {
        b.zones.push(zone(BOTTOM, 0, r));
    }
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    let windows = [
        None,
        Some([10.0, 5.0, 20.0, 10.0]),
        Some([19.5, 9.0, 1.0, 2.0]),
        Some([19.5, 9.0, 5.0, 2.0]),
    ];
    for (joined, kind) in [(false, GapKind::Split), (true, GapKind::Void)] {
        if joined {
            // The slot ends 2 mm above the lower edge of the plane.
            b.zones.push(zone(BOTTOM, 0, [18.0, 1.0, 22.0, 3.0]));
        }
        for w in windows {
            for mirrored in [false, true] {
                let r = check(
                    &b,
                    &[1],
                    FrameSpec {
                        mirrored,
                        ..window(w)
                    },
                );
                let gaps = &r.pairs[0].routes[0].gaps;
                assert_eq!(kinds(gaps), [kind], "{w:?} {gaps:?}");
            }
        }
    }
    // A trace that really leaves the plane, seen in a window that cuts the bare stretch.
    b.zones.truncate(1);
    let r = check(&b, &[1], window(Some([17.0, 9.0, 5.0, 2.0])));
    assert_eq!(kinds(&r.pairs[0].routes[0].gaps), [GapKind::EndsOff]);
    b.zones.clear();
    let r = check(&b, &[1], window(Some([17.0, 9.0, 5.0, 2.0])));
    assert_eq!(kinds(&r.pairs[0].routes[0].gaps), [GapKind::NoPlane]);
}

/// RA8-4: a split too narrow for the whole-board picture stays a split close up.
#[test]
fn a_narrow_split_stays_a_split_in_a_window() {
    let mut b = base(&["GND", "SIG"]);
    for r in [[1.0, 1.0, 20.0, 19.0], [20.03, 1.0, 39.0, 19.0]] {
        b.zones.push(zone(BOTTOM, 0, r));
    }
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    let r = check(&b, &[1], window(Some([19.0, 9.0, 2.0, 2.0])));
    assert_eq!(kinds(&r.pairs[0].routes[0].gaps), [GapKind::Split]);
}
