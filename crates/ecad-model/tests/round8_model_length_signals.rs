//! Round 8: signals through several parts, pair skew and the delay model.

use ecad_model::board::{
    Board, Component, DiffPair, LengthRule, Net, Pad, PinLength, PinRef, ValueSource, XSignal,
};
use ecad_model::geometry::{Coord, mm};
use ecad_model::layer::{StackEntry, StackMaterial};
use ecad_model::length::{LengthOptions, RowKind, compute, compute_nets, diff_pair_lengths, rows};

#[path = "support/length.rs"]
mod length;
use length::{TOP, base, line, p, pad, trunk};

fn pin(designator: &str, number: &str) -> PinRef {
    PinRef {
        designator: designator.into(),
        pad: number.into(),
    }
}

fn signal(pins: Vec<PinRef>) -> XSignal {
    XSignal {
        name: "X".into(),
        pins,
        classes: Vec::new(),
    }
}

fn series_part() -> Board {
    let mut b = base();
    b.nets.push(Net::new("FB"));
    pad(&mut b, 0, p(0.0, 0.0), TOP, (1.0, 1.0));
    pad(&mut b, 3, p(10.0, 0.0), TOP, (1.0, 1.0));
    for (part, x) in [(3, 10.0), (0, 0.0)] {
        let i = pad(&mut b, part, p(x, 3.0), TOP, (1.0, 1.0));
        b.pads[i].number = "2".into();
        b.pads[i].net = Some(1);
    }
    line(&mut b, TOP, 0.2, p(0.0, 0.0), p(10.0, 0.0));
    line(&mut b, TOP, 0.2, p(0.0, 3.0), p(10.0, 3.0));
    b.tracks[1].net = Some(1);
    b
}

#[test]
fn a_signal_that_returns_to_its_part_is_measured_outside_it() {
    let mut b = series_part();
    b.xsignals = vec![
        signal(vec![
            pin("U1", "1"),
            pin("R1", "1"),
            pin("R1", "2"),
            pin("U1", "2"),
        ]),
        signal(vec![pin("U1", "1"), pin("U1", "2")]),
        // A signal may still start at a series part.
        signal(vec![pin("R1", "1"), pin("R1", "2"), pin("U1", "2")]),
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

/// PV-LEN-4.4
#[test]
fn a_signal_and_its_rule_include_the_net_across_the_last_series_part() {
    let mut b = series_part();
    b.xsignals
        .push(signal(vec![pin("U1", "1"), pin("R1", "1"), pin("R1", "2")]));
    b.length_rules.push(LengthRule {
        nets: vec![0],
        xsignals: vec!["X".into()],
        ..LengthRule::default()
    });
    b.update_lengths();
    for kind in [RowKind::Signals, RowKind::Rules] {
        let row = rows(&b, kind).next().expect("one row");
        assert_eq!(row.nets(&b), [0, 1]);
        assert!(row.any_net(&b, |n| n == 1));
        assert!(row.matches(&b, "fb"));
    }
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
    b.xsignals.push(signal(pins));
    let started = std::time::Instant::now();
    assert!(!compute(&b).xsignals[0].complete);
    let elapsed = started.elapsed();
    // Generous for an unoptimised build on a busy machine; it took minutes before.
    assert!(elapsed.as_secs() < 20, "{elapsed:?}");
}

fn paired_tracks() -> Board {
    let mut b = trunk(0.2);
    b.nets.push(Net::new("SIG2"));
    for i in 0..2 {
        let mut other = b.pads[i].clone();
        other.net = Some(1);
        b.pads.push(other);
    }
    let mut t = b.tracks[0].clone();
    t.net = Some(1);
    b.tracks.push(t);
    b.diff_pairs.push(DiffPair {
        name: "D".into(),
        positive: 0,
        negative: 1,
        classes: Vec::new(),
        source: ValueSource::File,
    });
    b
}

/// PV-LEN-4.4
#[test]
fn length_search_checks_secondary_classes_on_each_net() {
    let mut b = paired_tracks();
    b.nets[1].class = Some("Signal".into());
    b.nets[1].classes = vec!["Signal".into(), "Matched Bus".into()];
    b.update_lengths();
    let pair = rows(&b, RowKind::Pairs).next().unwrap();
    assert!(pair.matches(&b, "matched bus"));
    let paths: Vec<_> = rows(&b, RowKind::Paths).collect();
    assert_eq!(paths.len(), 2);
    for path in paths {
        assert_eq!(
            path.matches(&b, "matched bus"),
            path.any_net(&b, |id| id == 1)
        );
    }
}

/// PV-LEN-1.1
#[test]
fn pair_measurements_need_both_routed_nets() {
    let board = paired_tracks();
    let nets = compute_nets(&board, LengthOptions::default(), &[1, 0]);
    let pairs = diff_pair_lengths(&board, &nets);
    assert_eq!(pairs, compute(&board).diff_pairs);
    assert_eq!(pairs[0].segments.len(), 1);
    for net in &nets {
        let partial = diff_pair_lengths(&board, std::slice::from_ref(net));
        assert_eq!(partial.len(), 1);
        assert_eq!(partial[0].name, "D");
        assert_eq!(partial[0].segments, []);
    }
}

#[test]
fn pair_segments_prefer_exact_endpoints_then_the_first_unused_match() {
    // PV-LEN-4.2. Both ends of C2-U1 have a candidate, and C4-U1 must
    // remain available for its exact match even though C3-U1 sorts first.
    let board = paired_tracks();
    let mut nets = compute_nets(&board, LengthOptions::default(), &[0, 1]);
    let measured = nets[0].pairs.pop().unwrap();
    let path = |from: &str, to: &str, length| {
        let mut pair = measured.clone();
        pair.from.designator = from.into();
        pair.to.designator = to.into();
        pair.length = length;
        pair
    };
    nets[0].pairs = vec![
        path("C2", "U1", 20),
        path("C2", "U3", 23),
        path("C3", "U1", 30),
        path("U1", "C3", 27),
        path("C4", "U1", 40),
        path("C5", "U1", 50),
    ];
    nets[1].pairs = vec![
        path("C4", "U1", 41),
        path("C2", "U2", 22),
        path("U1", "C1", 11),
        path("C6", "U1", 61),
        path("R1", "U1", 10),
    ];
    let pairs = diff_pair_lengths(&board, &nets);
    let segments: Vec<_> = pairs[0]
        .segments
        .iter()
        .map(|s| {
            (
                s.from.as_str(),
                s.to.as_str(),
                s.positive,
                s.negative,
                s.negative_parts
                    .as_ref()
                    .map(|p| p.each_ref().map(String::as_str)),
            )
        })
        .collect();
    assert_eq!(
        segments,
        [
            ("C4", "U1", 40, 41, None),
            ("C2", "U1", 20, 11, Some(["C1", "U1"])),
            ("C2", "U3", 23, 22, Some(["C2", "U2"])),
            ("C3", "U1", 27, 61, Some(["C6", "U1"])),
        ]
    );
}

#[test]
fn a_pairs_skew_saturates() {
    let mut b = paired_tracks();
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
    let mut b = trunk(0.2);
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
