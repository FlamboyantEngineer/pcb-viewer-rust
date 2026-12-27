//! Round 8: which copper joins, which route is measured and what is listed beside it.

use ecad_model::board::{
    Board, Component, Drill, Net, Pad, PadKind, PadShape, Track, Via, ViaMask, ViaProtection,
};
use ecad_model::geometry::{Contour, Coord, Point, Polygon, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::length::{NetLengths, PadToPad, compute};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn base() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        nets: vec![Net::new("SIG")],
        components: ["U1", "U2", "U3", "R1"]
            .map(|d| Component {
                designator: d.into(),
                ..Default::default()
            })
            .into(),
        ..Default::default()
    }
}

fn pad(b: &mut Board, part: usize, at: Point, layer: Layer, (w, h): (f64, f64)) -> usize {
    b.pads.push(Pad {
        component: Some(part),
        number: "1".into(),
        kind: PadKind::Smd,
        position: at,
        shape: PadShape::Rect,
        size: Size {
            width: mm(w),
            height: mm(h),
        },
        copper: Some(LayerSpan {
            from: layer,
            to: layer,
        }),
        net: Some(0),
        ..Default::default()
    });
    b.pads.len() - 1
}

fn track(b: &mut Board, layer: Layer, width: f64, shape: Shape) {
    b.tracks.push(Track {
        layer,
        width: mm(width),
        shape,
        net: Some(0),
        component: None,
        id: None,
    });
}

fn line(b: &mut Board, layer: Layer, width: f64, start: Point, end: Point) {
    track(b, layer, width, Shape::Line { start, end });
}

fn via(b: &mut Board, at: Point, diameter: f64, from: Layer, to: Layer) {
    b.vias.push(Via {
        position: at,
        diameter: mm(diameter),
        drill: mm(diameter / 2.0),
        span: LayerSpan { from, to },
        net: Some(0),
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    });
}

/// Pads A and B 10 mm apart, joined by one straight track.
fn trunk(width: f64) -> Board {
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0), TOP, (1.0, 1.0));
    pad(&mut b, 1, p(10.0, 0.0), TOP, (1.0, 1.0));
    line(&mut b, TOP, width, p(0.0, 0.0), p(10.0, 0.0));
    b
}

fn measured(b: &Board) -> NetLengths {
    compute(b).nets[0].clone()
}

fn pair(b: &Board, from: usize, to: usize) -> PadToPad {
    let net = measured(b);
    net.pairs
        .iter()
        .find(|q| q.from.pad == from && q.to.pad == to)
        .unwrap_or_else(|| panic!("{from}-{to} is not routed: {:?}", net.unrouted))
        .clone()
}

fn close(got: Coord, want: f64) {
    assert!((got - mm(want)).abs() <= 1_000, "{got} is not {want} mm");
}

/// The only stub of A-B is a dead end of `want` millimetres.
fn dead_end(b: &Board, want: f64) {
    let q = pair(b, 0, 1);
    close(q.length, 10.0);
    assert_eq!(q.stubs.len(), 1, "{:?}", q.stubs);
    close(q.stubs[0].track_length, want);
    assert!(!q.stubs[0].rejoins, "{:?}", q.stubs);
}

#[test]
fn a_branch_is_as_long_as_its_tracks_however_they_are_cut() {
    // A first piece shorter than the trunk is wide, either way along the trunk.
    for (width, d) in [(0.2, 0.05), (1.0, 0.3), (1.0, -0.3)] {
        let mut b = trunk(width);
        let mid = p(5.0 + d, d.abs());
        line(&mut b, TOP, 0.2, p(5.0, 0.0), mid);
        line(&mut b, TOP, 0.2, mid, p(5.0 + d, 2.0 + d.abs()));
        dead_end(&b, 2.0 + d.abs() * 2f64.sqrt());
    }
    // A wide branch on a thin trunk that has a joint beside it.
    let mut b = trunk(0.2);
    b.tracks[0].shape = Shape::Line {
        start: p(0.0, 0.0),
        end: p(5.4, 0.0),
    };
    line(&mut b, TOP, 0.2, p(5.4, 0.0), p(10.0, 0.0));
    line(&mut b, TOP, 1.0, p(5.0, 0.0), p(5.3, 0.3));
    line(&mut b, TOP, 1.0, p(5.3, 0.3), p(5.3, 3.3));
    dead_end(&b, 3.0 + 0.3 * 2f64.sqrt());

    for pieces in [1, 2, 10, 20, 40, 80] {
        let mut b = trunk(0.2);
        let at = |i: i32| p(5.0, 2.0 * f64::from(i) / f64::from(pieces));
        for i in 0..pieces {
            line(&mut b, TOP, 0.2, at(i), at(i + 1));
        }
        dead_end(&b, 2.0);
    }
    // A quarter turn of 3 mm radius in 5° chords, wider than the chords are long.
    let mut b = trunk(0.5);
    let at = |i: i32| {
        let (s, c) = (f64::from(i) * 5.0).to_radians().sin_cos();
        p(8.0 - 3.0 * c, 3.0 * s)
    };
    for i in 0..18 {
        line(&mut b, TOP, 0.5, at(i), at(i + 1));
    }
    dead_end(&b, 18.0 * 6.0 * 2.5f64.to_radians().sin());
}

#[test]
fn a_via_over_the_end_of_a_branch_counts_its_copper_once() {
    let mut b = trunk(0.2);
    pad(&mut b, 2, p(5.0, 4.0), TOP, (2.0, 2.0));
    line(&mut b, TOP, 0.2, p(5.0, 0.0), p(5.0, 3.2));
    via(&mut b, p(5.0, 3.3), 0.5, TOP, BOTTOM);
    let q = pair(&b, 0, 1);
    assert_eq!(q.stubs.len(), 1, "{:?}", q.stubs);
    close(q.stubs[0].track_length, 4.0);
    assert!(!q.stubs[0].rejoins, "{:?}", q.stubs);
    // From A to the pad on the branch the via's barrel is a dead end.
    let q = pair(&b, 0, 2);
    close(q.length, 9.0);
    let barrel = q.stubs.iter().find(|s| s.via_length > 0).unwrap();
    assert_eq!(barrel.vias, [0]);
    assert!(!barrel.rejoins, "{barrel:?}");
}

#[test]
fn a_loop_beside_the_path_rejoins() {
    let mut b = trunk(0.2);
    line(&mut b, TOP, 0.2, p(3.0, 0.0), p(5.0, 2.0));
    line(&mut b, TOP, 0.2, p(5.0, 2.0), p(7.0, 0.0));
    let q = pair(&b, 0, 1);
    assert_eq!(q.stubs.len(), 1, "{:?}", q.stubs);
    assert!(q.stubs[0].rejoins, "{:?}", q.stubs);
    close(q.stubs[0].length, 4.0 * 2f64.sqrt());
    // The same when the loop ends beside the centre line, inside the trunk's copper.
    let mut b = trunk(1.0);
    line(&mut b, TOP, 0.2, p(3.0, 0.3), p(5.0, 2.0));
    line(&mut b, TOP, 0.2, p(5.0, 2.0), p(7.0, 0.3));
    let q = pair(&b, 0, 1);
    assert_eq!(q.stubs.len(), 1, "{:?}", q.stubs);
    assert!(q.stubs[0].rejoins, "{:?}", q.stubs);
}

fn plated(at: Point) -> Pad {
    Pad {
        number: "1".into(),
        kind: PadKind::ThroughHole,
        position: at,
        shape: PadShape::Circle,
        size: Size {
            width: mm(1.5),
            height: mm(1.5),
        },
        copper: Some(LayerSpan::THROUGH),
        drill: Some(Drill {
            diameter: mm(0.8),
            plated: true,
            ..Default::default()
        }),
        net: Some(0),
        ..Default::default()
    }
}

#[test]
fn a_second_track_from_pad_to_pad_is_listed() {
    let mut one = base();
    one.pads = vec![plated(p(0.0, 0.0)), plated(p(10.0, 0.0))];
    line(&mut one, TOP, 0.2, p(0.0, 0.0), p(10.0, 0.0));
    let only = |b: &Board| {
        let q = pair(b, 0, 1);
        close(q.length, 10.0);
        assert_eq!(q.tracks, [0]);
        assert_eq!(q.stubs.len(), 1, "{:?}", q.stubs);
        q.stubs[0].clone()
    };

    // The same route on the other side, in one piece and in two.
    let mut b = one.clone();
    line(&mut b, BOTTOM, 0.2, p(0.0, 0.0), p(10.0, 0.0));
    let whole = only(&b);
    let mut b = one.clone();
    line(&mut b, BOTTOM, 0.2, p(0.0, 0.0), p(5.0, 0.0));
    line(&mut b, BOTTOM, 0.2, p(5.0, 0.0), p(10.0, 0.0));
    let cut = only(&b);
    for stub in [&whole, &cut] {
        close(stub.length, 10.0);
        assert!(stub.rejoins, "{stub:?}");
        assert_eq!(stub.layer, BOTTOM);
    }

    // A half circle from A to B, and a loop from A back to A.
    let arc = |x: f64, sweep: f64| Shape::Arc {
        center: p(x, 0.0),
        radius: mm(5.0),
        start_angle: 0.0,
        sweep,
    };
    let mut b = one.clone();
    track(&mut b, TOP, 0.2, arc(5.0, 180.0));
    let half = only(&b);
    close(half.length, 5.0 * std::f64::consts::PI);
    assert!(half.rejoins, "{half:?}");
    let mut b = one.clone();
    track(&mut b, TOP, 0.2, arc(-5.0, 359.0));
    let around = only(&b);
    assert_eq!(around.tracks, [1]);
    assert_eq!(around.from_start, 0);

    // Tracks inside the pad and a repeated track add no copper.
    let mut b = one.clone();
    line(&mut b, TOP, 0.2, p(-0.4, 0.0), p(0.0, 0.4));
    line(&mut b, TOP, 0.2, p(10.0, 0.0), p(0.0, 0.0));
    let q = pair(&b, 0, 1);
    assert!(q.stubs.is_empty(), "{:?}", q.stubs);
}

#[test]
fn a_track_joins_a_pad_it_crosses_far_from_the_centre() {
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0), TOP, (4.0, 0.5));
    pad(&mut b, 1, p(5.5, 4.0), TOP, (1.0, 1.0));
    line(&mut b, TOP, 0.2, p(-0.5, -2.0), p(5.5, 4.0));
    // Straight from the centre to (1.25, -0.25), then along the track.
    let want = 1.25f64.hypot(0.25) + 4.25 * 2f64.sqrt();
    close(pair(&b, 0, 1).length, want);
    // The point nearest to the centre is the track's end, outside the copper.
    b.tracks[0].shape = Shape::Line {
        start: p(0.5, -1.0),
        end: p(5.5, 4.0),
    };
    close(pair(&b, 0, 1).length, want);

    // An L whose anchor is in one arm, crossed at the other, by a line and by an arc.
    let mut b = base();
    let corner = |a: Point, c: Point| Polygon {
        outline: Contour::rect(a, c),
        holes: Vec::new(),
    };
    let l = pad(&mut b, 0, p(0.0, 0.0), TOP, (1.0, 1.0));
    b.pads[l].shape = PadShape::Custom {
        polygons: vec![
            corner(p(-0.5, -0.5), p(4.0, 0.5)),
            corner(p(3.0, 0.5), p(4.0, 4.0)),
        ],
    };
    pad(&mut b, 1, p(9.0, 3.0), TOP, (1.0, 1.0));
    line(&mut b, TOP, 0.2, p(1.5, 3.0), p(9.0, 3.0));
    close(pair(&b, 0, 1).length, 3f64.hypot(3.0) + 6.0);
    b.tracks[0].shape = Shape::Arc {
        center: p(5.25, 3.0),
        radius: mm(3.75),
        start_angle: 180.0,
        sweep: 180.0,
    };
    assert_eq!(measured(&b).pairs.len(), 1);

    // Beside the pad nothing joins.
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0), TOP, (4.0, 0.5));
    pad(&mut b, 1, p(5.5, 2.5), TOP, (1.0, 1.0));
    line(&mut b, TOP, 0.2, p(1.0, -2.0), p(5.5, 2.5));
    assert_eq!(measured(&b).unrouted.len(), 1);
}

#[test]
fn a_via_land_joins_the_pads_and_vias_it_overlaps() {
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0), TOP, (1.0, 1.0));
    pad(&mut b, 1, p(5.0, 0.0), BOTTOM, (1.0, 1.0));
    via(&mut b, p(0.7, 0.0), 0.6, TOP, BOTTOM);
    line(&mut b, BOTTOM, 0.2, p(0.7, 0.0), p(5.0, 0.0));
    close(pair(&b, 0, 1).length, 5.0 + 1.6);
    // Without a land on that layer only the hole is left, clear of the pad.
    b.vias[0].layer_diameters.push((TOP, 0));
    assert_eq!(measured(&b).unrouted.len(), 1);
    b.vias[0].layer_diameters.clear();
    // Clear of the pad by more than the 1 µm that joins.
    b.vias[0].position = Point::new(mm(0.8) + 2_000, 0);
    b.tracks[0].shape = Shape::Line {
        start: b.vias[0].position,
        end: p(5.0, 0.0),
    };
    assert_eq!(measured(&b).unrouted.len(), 1);

    // Stacked microvias: 1 nm apart, staggered with overlapping lands, and apart.
    for (offset, joined) in [(1, true), (mm(0.35), true), (mm(0.45), false)] {
        let mut b = base();
        b.copper_layer_count = 4;
        pad(&mut b, 0, p(0.0, 0.0), TOP, (1.0, 1.0));
        pad(&mut b, 1, p(5.0, 0.0), BOTTOM, (1.0, 1.0));
        line(&mut b, TOP, 0.2, p(0.0, 0.0), p(2.0, 0.0));
        via(&mut b, p(2.0, 0.0), 0.4, TOP, Layer::Copper(1));
        let second = Point::new(mm(2.0) + offset, 0);
        via(&mut b, second, 0.4, Layer::Copper(1), BOTTOM);
        line(&mut b, BOTTOM, 0.2, second, p(5.0, 0.0));
        let net = measured(&b);
        assert_eq!(net.pairs.len(), usize::from(joined), "{offset}");
        if joined {
            close(net.pairs[0].length, 5.0 + 1.6);
            assert_eq!(net.pairs[0].vias, [0, 1]);
        }
    }
}

#[test]
fn the_route_from_a_large_pads_edge_wins_when_it_is_shorter() {
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0), TOP, (6.0, 6.0));
    pad(&mut b, 1, p(20.0, 0.0), TOP, (1.0, 1.0));
    line(&mut b, TOP, 0.2, p(2.9, 0.0), p(20.0, 0.0));
    line(&mut b, TOP, 0.2, p(0.0, 0.0), p(10.0, 3.5));
    line(&mut b, TOP, 0.2, p(10.0, 3.5), p(20.0, 0.0));
    let q = pair(&b, 0, 1);
    assert_eq!(q.length, mm(20.0));
    assert_eq!(q.tracks, [0]);
    assert_eq!(q.stubs.len(), 1, "{:?}", q.stubs);
    assert!(q.stubs[0].rejoins, "{:?}", q.stubs);

    // A track that bends inside the pad is still followed to the centre.
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0), TOP, (6.0, 6.0));
    pad(&mut b, 1, p(20.0, 2.0), TOP, (1.0, 1.0));
    line(&mut b, TOP, 0.2, p(0.0, 0.0), p(1.0, 2.0));
    line(&mut b, TOP, 0.2, p(1.0, 2.0), p(20.0, 2.0));
    close(pair(&b, 0, 1).length, 5f64.sqrt() + 19.0);
}

#[test]
fn a_ring_or_a_dot_that_touches_nothing_is_floating() {
    let mut b = trunk(0.2);
    let ring = |x: f64| Shape::Arc {
        center: p(x, 30.0),
        radius: mm(2.0),
        start_angle: 0.0,
        sweep: 360.0,
    };
    track(&mut b, TOP, 0.2, ring(30.0));
    line(&mut b, TOP, 0.2, p(40.0, 40.0), p(40.0, 40.0));
    line(&mut b, TOP, 0.2, p(50.0, 40.0), p(51.0, 40.0));
    assert_eq!(measured(&b).floating_tracks, [1, 2, 3]);
    // Rings and dots that touch the net's copper are not.
    let mut b = trunk(0.2);
    pad(&mut b, 2, p(28.0, 30.0), TOP, (1.0, 1.0));
    pad(&mut b, 2, p(30.0, 32.0), TOP, (1.0, 1.0));
    track(&mut b, TOP, 0.2, ring(30.0));
    line(&mut b, TOP, 0.2, p(5.0, 0.0), p(5.0, 0.0));
    let net = measured(&b);
    assert!(net.floating_tracks.is_empty(), "{:?}", net.floating_tracks);
    close(pair(&b, 2, 3).length, std::f64::consts::PI);
}
