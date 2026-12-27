//! Round 8: the time to measure a net grows with its size, not with its square.

use std::time::{Duration, Instant};

use ecad_model::board::{Board, Net, Pad, PadKind, PadShape, Track, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Coord, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::length::{Lengths, compute};

const TOP: Layer = Layer::TOP_COPPER;
/// Generous for an unoptimised build on a busy machine; each case took minutes before.
const LIMIT: Duration = Duration::from_secs(20);

/// Two pads joined by `pieces` tracks of `step` each.
fn row(pieces: Coord, step: Coord, width: Coord) -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 4,
        nets: vec![Net::new("SHIELD")],
        ..Default::default()
    };
    for x in [0, pieces * step] {
        b.pads.push(Pad {
            number: b.pads.len().to_string(),
            kind: PadKind::Smd,
            position: Point::new(x, 0),
            shape: PadShape::Rect,
            size: Size {
                width: mm(1.0),
                height: mm(1.0),
            },
            copper: Some(LayerSpan { from: TOP, to: TOP }),
            net: Some(0),
            ..Default::default()
        });
    }
    for i in 0..pieces {
        b.tracks.push(Track {
            layer: TOP,
            width,
            shape: Shape::Line {
                start: Point::new(i * step, 0),
                end: Point::new((i + 1) * step, 0),
            },
            net: Some(0),
            component: None,
            id: None,
        });
    }
    b
}

fn timed(b: &Board) -> Lengths {
    let started = Instant::now();
    let lengths = compute(b);
    let elapsed = started.elapsed();
    assert!(elapsed < LIMIT, "{elapsed:?}");
    lengths
}

#[test]
fn a_stitched_net_is_measured_in_linear_time() {
    let n = 20_000;
    let mut b = row(n, mm(1.0), mm(0.2));
    for i in 0..n {
        b.vias.push(Via {
            position: Point::new(i * mm(1.0), 0),
            diameter: mm(0.5),
            drill: mm(0.3),
            span: LayerSpan::THROUGH,
            net: Some(0),
            mask: [ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
    }
    let lengths = timed(&b);
    let pair = &lengths.nets[0].pairs[0];
    assert_eq!(pair.length, n * mm(1.0));
    // Every barrel is an unused one; the first is inside pad A.
    assert_eq!(pair.stubs.len(), n as usize);
}

#[test]
fn tracks_much_wider_than_long_are_measured_in_linear_time() {
    let n = 4_000;
    let lengths = timed(&row(n, 2_000, mm(20.0)));
    assert_eq!(lengths.nets[0].pairs[0].length, n * 2_000);
}
