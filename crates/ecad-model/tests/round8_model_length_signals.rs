//! Round 8: signals through several parts, pair skew and the delay model.

use ecad_model::board::{
    Board, Component, DiffPair, Net, Pad, PadKind, PadShape, PinLength, PinRef, Track, ValueSource,
    XSignal,
};
use ecad_model::geometry::{Coord, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_model::length::compute;

const TOP: Layer = Layer::TOP_COPPER;

fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn base() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        nets: vec![Net {
            name: "SIG".into(),
            class: None,
        }],
        components: ["U1", "U2", "U3", "R1"]
            .map(|d| Component {
                designator: d.into(),
                ..Default::default()
            })
            .into(),
        ..Default::default()
    }
}

fn pad(b: &mut Board, part: usize, at: Point) -> usize {
    b.pads.push(Pad {
        component: Some(part),
        number: "1".into(),
        kind: PadKind::Smd,
        position: at,
        shape: PadShape::Rect,
        size: Size {
            width: mm(1.0),
            height: mm(1.0),
        },
        copper: Some(LayerSpan { from: TOP, to: TOP }),
        net: Some(0),
        ..Default::default()
    });
    b.pads.len() - 1
}

fn line(b: &mut Board, start: Point, end: Point) {
    b.tracks.push(Track {
        layer: TOP,
        width: mm(0.2),
        shape: Shape::Line { start, end },
        net: Some(0),
        component: None,
    });
}

/// Pads A and B 10 mm apart, joined by one straight track.
fn trunk() -> Board {
    let mut b = base();
    pad(&mut b, 0, p(0.0, 0.0));
    pad(&mut b, 1, p(10.0, 0.0));
    line(&mut b, p(0.0, 0.0), p(10.0, 0.0));
    b
}

fn pin(designator: &str, number: &str) -> PinRef {
    PinRef {
        designator: designator.into(),
        pad: number.into(),
    }
}

#[test]
fn a_signal_that_returns_to_its_part_is_measured_outside_it() {
    let mut b = base();
    b.nets.push(Net {
        name: "FB".into(),
        class: None,
    });
    pad(&mut b, 0, p(0.0, 0.0));
    pad(&mut b, 3, p(10.0, 0.0));
    for (part, x) in [(3, 10.0), (0, 0.0)] {
        let i = pad(&mut b, part, p(x, 3.0));
        b.pads[i].number = "2".into();
        b.pads[i].net = Some(1);
    }
    line(&mut b, p(0.0, 0.0), p(10.0, 0.0));
    line(&mut b, p(0.0, 3.0), p(10.0, 3.0));
    b.tracks[1].net = Some(1);
    let signal = |pins: &[PinRef]| XSignal {
        name: "X".into(),
        pins: pins.to_vec(),
        classes: Vec::new(),
    };
    b.xsignals = vec![
        signal(&[
            pin("U1", "1"),
            pin("R1", "1"),
            pin("R1", "2"),
            pin("U1", "2"),
        ]),
        signal(&[pin("U1", "1"), pin("U1", "2")]),
        // A signal may still start at a series part.
        signal(&[pin("R1", "1"), pin("R1", "2"), pin("U1", "2")]),
    ];
    let found = compute(&b).xsignals;
    assert!(found[0].complete);
    assert_eq!(found[0].length, mm(20.0));
    assert_eq!(found[0].hops.len(), 3);
    assert!(!found[1].complete, "{:?}", found[1]);
    assert_eq!((found[2].complete, found[2].length), (true, mm(10.0)));
    b.tracks.clear();
    assert!(compute(&b).xsignals.iter().all(|x| !x.complete));
}

#[test]
fn a_signal_with_many_pins_is_searched_quickly() {
    let count = 4_000;
    let mut b = Board {
        copper_layer_count: 2,
        ..Default::default()
    };
    for d in ["U1", "U2"] {
        b.components.push(Component {
            designator: d.into(),
            ..Default::default()
        });
    }
    let mut pins = Vec::new();
    for i in 0..count {
        let part = usize::from(i + 1 == count);
        b.pads.push(Pad {
            component: Some(part),
            number: i.to_string(),
            ..Default::default()
        });
        pins.push(PinRef {
            designator: b.components[part].designator.clone(),
            pad: i.to_string(),
        });
    }
    b.xsignals.push(XSignal {
        name: "X".into(),
        pins,
        classes: Vec::new(),
    });
    let started = std::time::Instant::now();
    assert!(!compute(&b).xsignals[0].complete);
    let elapsed = started.elapsed();
    // Generous for an unoptimised build on a busy machine; it took minutes before.
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
}

#[test]
fn a_pairs_skew_saturates() {
    let mut b = trunk();
    b.nets.push(Net {
        name: "SIG2".into(),
        class: None,
    });
    for i in 0..2 {
        let mut other = b.pads[i].clone();
        other.net = Some(1);
        b.pads.push(other);
    }
    let mut t = b.tracks[0].clone();
    t.net = Some(1);
    b.tracks.push(t);
    let die = |length| {
        Some(PinLength {
            length,
            delay_ps: None,
            source: ValueSource::File,
            note: String::new(),
        })
    };
    b.pads[0].die = die(Coord::MAX);
    b.pads[2].die = die(-mm(30.0));
    b.diff_pairs.push(DiffPair {
        name: "D".into(),
        positive: 0,
        negative: 1,
        classes: Vec::new(),
        source: ValueSource::File,
    });
    let segment = compute(&b).diff_pairs[0].segments[0].clone();
    assert_eq!(segment.negative, -mm(20.0));
    assert_eq!(segment.skew, Coord::MAX);
}

#[test]
fn one_copper_layer_uses_the_permittivity_it_lies_on() {
    let row = |er, thickness| StackEntry {
        thickness: mm(thickness),
        dielectric_constant: er,
        ..Default::default()
    };
    let foil = StackEntry {
        layer: Some(TOP),
        material: StackMaterial::Copper,
        thickness: mm(0.035),
        ..Default::default()
    };
    let mut b = trunk();
    b.copper_layer_count = 1;
    let mut check = |stack: Vec<StackEntry>, er: f64, assumed: bool| {
        b.stackup = stack;
        let delay = compute(&b).delay.unwrap();
        assert_eq!(delay.assumed, assumed);
        assert!((delay.layers[0].dielectric_constant - er).abs() < 1e-9);
        delay.layers[0].height
    };
    let base = row(Some(2.2), 1.5);
    assert_eq!(check(vec![foil.clone(), base.clone()], 2.2, false), mm(1.5));
    // The thicker side counts, whatever covers the other one.
    let stack = vec![row(None, 0.05), foil.clone(), base];
    assert_eq!(check(stack, 2.2, false), mm(1.5));
    check(vec![foil.clone(), row(None, 1.5)], 4.5, true);
    assert_eq!(check(vec![foil], 4.5, true), mm(1.6));
}
