//! Round 8: what must hold for any net, checked on random small ones.

use ecad_model::board::{
    Board, Drill, Net, Pad, PadKind, PadShape, Track, Via, ViaMask, ViaProtection,
};
use ecad_model::geometry::{Coord, Point, Shape, Size, mm};
use ecad_model::layer::LayerSpan;
use ecad_model::length::{NetLengths, compute};

/// A small xorshift generator: the same nets on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, n: Coord) -> Coord {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as Coord
    }

    fn point(&mut self) -> Point {
        Point::new(self.below(16) * GRID, self.below(16) * GRID)
    }
}

/// Everything lies on a grid, so that ends, pads and vias often meet.
const GRID: Coord = 250_000;

fn random_net(r: &mut Random) -> Board {
    let count = 1 + r.below(4) as u8;
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: count,
        nets: vec![Net::new("S")],
        ..Default::default()
    };
    let layers = b.copper_layers();
    let layer = |r: &mut Random| layers[r.below(Coord::from(count)) as usize];
    for i in 0..2 + r.below(4) {
        let l = layer(r);
        let mut pad = Pad {
            number: i.to_string(),
            kind: PadKind::Smd,
            position: r.point(),
            shape: PadShape::Rect,
            size: Size {
                width: mm(0.3) + r.below(4) * GRID,
                height: mm(0.3) + r.below(4) * GRID,
            },
            copper: Some(LayerSpan { from: l, to: l }),
            net: Some(0),
            ..Default::default()
        };
        if r.below(4) == 0 {
            pad.kind = PadKind::ThroughHole;
            pad.copper = Some(LayerSpan::THROUGH);
            pad.drill = Some(Drill {
                diameter: mm(0.2),
                plated: true,
                ..Default::default()
            });
        }
        b.pads.push(pad);
    }
    for _ in 0..=r.below(10) {
        let l = layer(r);
        let shape = if r.below(5) == 0 {
            Shape::Arc {
                center: r.point(),
                radius: (1 + r.below(6)) * GRID,
                start_angle: r.below(8) as f64 * 45.0,
                sweep: (r.below(17) - 8) as f64 * 45.0,
            }
        } else {
            Shape::Line {
                start: r.point(),
                end: r.point(),
            }
        };
        b.tracks.push(Track {
            layer: l,
            width: r.below(4) * mm(0.13),
            shape,
            net: Some(0),
            component: None,
            id: None,
        });
    }
    for _ in 0..r.below(4) {
        b.vias.push(Via {
            position: r.point(),
            diameter: mm(0.4),
            drill: mm(0.2),
            span: LayerSpan {
                from: layer(r),
                to: layer(r),
            },
            net: Some(0),
            mask: [ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
    }
    b
}

fn net(b: &Board) -> NetLengths {
    compute(b).nets[0].clone()
}

/// The same pads are joined, over the same lengths but for rounding.
fn assert_same(what: &str, case: usize, want: &NetLengths, got: &NetLengths) {
    let list = |n: &NetLengths| -> Vec<(usize, usize, Coord)> {
        n.pairs
            .iter()
            .map(|p| (p.from.pad, p.to.pad, p.length))
            .collect()
    };
    let (want, got) = (list(want), list(got));
    assert!(
        want.len() == got.len()
            && want
                .iter()
                .zip(&got)
                .all(|(a, b)| (a.0, a.1) == (b.0, b.1) && (a.2 - b.2).abs() <= 20),
        "{what}, case {case}: {want:?} is not {got:?}"
    );
}

fn moved(b: &Board, by: Point) -> Board {
    let mut b = b.clone();
    for t in &mut b.tracks {
        match &mut t.shape {
            Shape::Line { start, end } => {
                *start = *start + by;
                *end = *end + by;
            }
            Shape::Arc { center, .. } => *center = *center + by,
            _ => {}
        }
    }
    for p in &mut b.pads {
        p.position = p.position + by;
    }
    for v in &mut b.vias {
        v.position = v.position + by;
    }
    b
}

#[test]
fn lengths_do_not_depend_on_order_direction_place_or_the_index() {
    let mut r = Random(88_172_645_463_325_252);
    for case in 0..1_500 {
        let b = random_net(&mut r);
        let want = net(&b);

        let mut c = b.clone();
        c.tracks.reverse();
        c.vias.reverse();
        assert_same("reversed lists", case, &want, &net(&c));

        let mut c = b.clone();
        for t in &mut c.tracks {
            match &mut t.shape {
                Shape::Line { start, end } => std::mem::swap(start, end),
                Shape::Arc {
                    start_angle, sweep, ..
                } => {
                    *start_angle += *sweep;
                    *sweep = -*sweep;
                }
                _ => {}
            }
        }
        assert_same("swapped ends", case, &want, &net(&c));

        assert_same(
            "moved",
            case,
            &want,
            &net(&moved(&b, Point::from_mm(-37.3, -11.1))),
        );

        // Enough far tracks and vias for the lookups to use the index.
        let mut c = b.clone();
        for i in 0..40 {
            let at = Point::new(mm(100.0) + i * mm(1.0), 0);
            c.tracks.push(Track {
                layer: b.copper_layers()[0],
                width: mm(0.2),
                shape: Shape::Line {
                    start: at,
                    end: at + Point::new(0, mm(0.5)),
                },
                net: Some(0),
                component: None,
                id: None,
            });
            c.vias.push(Via {
                position: at + Point::new(0, mm(5.0)),
                diameter: mm(0.4),
                drill: mm(0.2),
                span: LayerSpan::THROUGH,
                net: Some(0),
                mask: [ViaMask::Covered; 2],
                layer_diameters: Vec::new(),
                protection: ViaProtection::default(),
                component: None,
                id: None,
            });
        }
        let indexed = net(&c);
        assert_same("indexed", case, &want, &indexed);
        for (a, b) in want.pairs.iter().zip(&indexed.pairs) {
            assert_eq!(a.stubs, b.stubs, "case {case}");
        }

        for p in &want.pairs {
            assert_eq!(p.length, p.track_length + p.via_length);
            let layers: Coord = p.layers.iter().map(|l| l.length).sum();
            assert!((layers - p.track_length).abs() <= 4, "case {case}: {p:?}");
            let apart = b.pads[p.from.pad]
                .position
                .distance(b.pads[p.to.pad].position);
            assert!(
                p.track_length as f64 >= apart - 3_000.0,
                "case {case}: {p:?}"
            );
            for s in &p.stubs {
                assert!((s.from_start + s.from_end - p.length).abs() <= 3, "{s:?}");
                // A branch is no longer than the copper drawn for it and the legs to it.
                let drawn: f64 = s
                    .tracks
                    .iter()
                    .map(|&t| ecad_model::length::track_length(&b.tracks[t]))
                    .sum();
                let joints = 2 * s.tracks.len() + s.vias.len() * 4 + s.pads.len() * 4 + 4;
                assert!(
                    s.track_length as f64 <= drawn + joints as f64 * 1e6,
                    "case {case}: {s:?}"
                );
            }
        }
    }
}
