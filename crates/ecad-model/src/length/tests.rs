use super::*;
use crate::board::{Board, DiffPair, Pad, PinLength, PinRef, Track, ValueSource, XSignal};
use crate::board::{Component, Net, PadKind, PadShape, Via};
use crate::geometry::{Point, Shape};
use crate::geometry::{Size, mm};
use crate::layer::{Layer, LayerSpan};
use crate::layer::{StackEntry, StackMaterial};

fn smd(board: &mut Board, comp: usize, number: &str, at: Point, layer: Layer) -> usize {
    board.pads.push(Pad {
        component: Some(comp),
        number: number.into(),
        kind: PadKind::Smd,
        position: at,
        shape: PadShape::Rect,
        size: Size {
            width: mm(1.0),
            height: mm(1.0),
        },
        copper: Some(LayerSpan::on(layer)),
        net: Some(0),
        ..Default::default()
    });
    board.pads.len() - 1
}

fn line(board: &mut Board, layer: Layer, a: Point, b: Point) {
    board.tracks.push(Track {
        net: Some(0),
        ..Track::new(layer, mm(0.2), Shape::Line { start: a, end: b })
    });
}

fn base() -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        nets: vec![Net::new("SIG")],
        ..Default::default()
    };
    for d in ["U1", "U2", "U3"] {
        b.components.push(Component {
            designator: d.into(),
            ..Default::default()
        });
    }
    b
}

#[test]
fn stacked_microvias_share_only_their_common_copper_layer() {
    let mut b = base();
    b.copper_layer_count = 4;
    let top = Layer::TOP_COPPER;
    let bottom = Layer::BOTTOM_COPPER;
    let at = Point::from_mm(5.0, 0.0);
    let end = Point::from_mm(10.0, 0.0);
    smd(&mut b, 0, "1", Point::ZERO, top);
    smd(&mut b, 1, "1", end, bottom);
    line(&mut b, top, Point::ZERO, at);
    line(&mut b, bottom, at, end);
    let via = |from, to| Via {
        span: LayerSpan { from, to },
        net: Some(0),
        ..Via::new(at, mm(0.35), mm(0.15))
    };
    b.vias = vec![via(top, Layer::Copper(1)), via(Layer::Copper(2), bottom)];
    assert_eq!(compute(&b).nets[0].unrouted.len(), 1);
    b.vias.push(via(Layer::Copper(1), Layer::Copper(2)));
    let lengths = compute(&b);
    assert_eq!(lengths.nets[0].unrouted.len(), 0);
    let pair = &lengths.nets[0].pairs[0];
    assert_eq!(pair.vias, [0, 2, 1]);
    assert_eq!(pair.length, mm(11.6));
    assert_eq!(pair.via_length, mm(1.6));
    assert_eq!(pair.stubs.len(), 0);
}

/// PV-LEN-1.3: pads whose copper overlaps are joined, as the two parts of a land of one number. One does not branch off the
/// other.
#[test]
fn pads_that_overlap_are_joined() {
    let top = Layer::TOP_COPPER;
    let mut b = base();
    smd(&mut b, 0, "1", Point::ZERO, top);
    smd(&mut b, 0, "1", Point::from_mm(0.8, 0.0), top);
    smd(&mut b, 1, "1", Point::from_mm(10.0, 0.0), top);
    line(
        &mut b,
        top,
        Point::from_mm(0.8, 0.0),
        Point::from_mm(10.0, 0.0),
    );
    // The track does not reach the first part.
    let net = &compute(&b).nets[0];
    assert!(net.unrouted.is_empty(), "{net:?}");
    let found = net.pairs.iter().map(|p| (p.from.pad, p.to.pad, p.length));
    let found: Vec<_> = found.collect();
    assert_eq!(found, [(0, 1, mm(0.8)), (0, 2, mm(10.0)), (1, 2, mm(9.2))]);
    let to_the_end = net.pairs.iter().filter(|p| p.to.pad == 2);
    assert!(
        to_the_end.flat_map(|p| &p.stubs).next().is_none(),
        "{net:?}"
    );

    // One inside the other, side by side, and apart.
    b.pads[0].size = Size::new(mm(0.2), mm(0.2));
    for (x, missing) in [(0.8, 0), (0.2, 0), (0.1, 2)] {
        b.pads[0].position = Point::from_mm(x, 0.0);
        assert_eq!(compute(&b).nets[0].unrouted.len(), missing, "{x}");
    }
    // On the other side of the board.
    b.pads[0].position = Point::from_mm(0.8, 0.0);
    b.pads[0].copper = Some(LayerSpan::on(Layer::BOTTOM_COPPER));
    assert_eq!(compute(&b).nets[0].unrouted.len(), 2);
}

#[test]
fn a_wide_trace_at_a_shared_end_reaches_the_pad_in_either_order() {
    let mut b = base();
    let layer = Layer::TOP_COPPER;
    let junction = Point::from_mm(5.0, 0.0);
    smd(&mut b, 0, "1", Point::ZERO, layer);
    smd(&mut b, 1, "1", Point::from_mm(5.8, 0.0), layer);
    line(&mut b, layer, Point::ZERO, junction);
    line(&mut b, layer, junction, Point::from_mm(5.0, 2.0));
    b.tracks[1].width = mm(0.8);
    for _ in 0..2 {
        let lengths = compute(&b);
        assert_eq!(lengths.nets[0].pairs.len(), 1);
        assert_eq!(lengths.nets[0].pairs[0].length, mm(5.8));
        b.tracks.reverse();
    }
}

#[test]
fn a_via_overlapping_the_side_of_a_trace_connects() {
    let mut b = base();
    let top = Layer::TOP_COPPER;
    let bottom = Layer::BOTTOM_COPPER;
    let via = Point::from_mm(5.0, 0.35);
    let end = Point::from_mm(5.0, 4.0);
    smd(&mut b, 0, "1", Point::ZERO, top);
    smd(&mut b, 1, "1", end, bottom);
    line(&mut b, top, Point::ZERO, Point::from_mm(10.0, 0.0));
    line(&mut b, bottom, via, end);
    b.vias.push(Via {
        net: Some(0),
        ..Via::new(via, mm(0.6), mm(0.2))
    });
    assert_eq!(compute(&b).nets[0].pairs.len(), 1);
    b.vias[0].layer_diameters.push((top, mm(0.4)));
    assert_eq!(compute(&b).nets[0].unrouted.len(), 1);
}

#[test]
fn power_class_on_either_side_excludes_inferred_pairs() {
    let mut b = base();
    b.nets[0].name = "RX_P".into();
    let n = net(&mut b, "RX_N");
    assert_eq!(infer_diff_pairs(&b).len(), 1);
    b.nets[n].class = Some("Power".into());
    assert_eq!(infer_diff_pairs(&b).len(), 0);
    b.nets[n].class = None;
    for i in [0, n] {
        b.nets[i].class = Some("Digital".into());
        b.nets[i].classes = vec!["Digital".into(), "IO Supply".into()];
        assert_eq!(infer_diff_pairs(&b), []);
        b.nets[i].classes.clear();
        assert_eq!(infer_diff_pairs(&b).len(), 1);
    }
}

#[test]
fn a_secondary_power_class_skips_measurement_unless_requested() {
    let mut b = base();
    b.nets[0].class = Some("Digital".into());
    b.nets[0].classes = vec!["Digital".into(), "Analog PWR".into()];
    let end = Point::from_mm(4.0, 0.0);
    let top = Layer::TOP_COPPER;
    smd(&mut b, 0, "1", Point::ZERO, top);
    smd(&mut b, 1, "1", end, top);
    line(&mut b, top, Point::ZERO, end);
    assert_eq!(compute(&b).nets[0].skipped, Some(SkipReason::Power));
    let options = LengthOptions {
        skip_power: false,
        ..LengthOptions::default()
    };
    let measured = compute_nets(&b, options, &[0]);
    assert_eq!(measured[0].pairs[0].length, mm(4.0));
}

#[test]
fn inferred_pairs_use_the_first_net_of_each_name() {
    let mut b = base();
    for name in ["RX_N", "RX_P", "RX_N", "RX_P"] {
        net(&mut b, name);
    }
    let pairs = infer_diff_pairs(&b);
    assert_eq!(pairs.len(), 1);
    assert_eq!((pairs[0].positive, pairs[0].negative), (2, 1));
}

#[test]
fn snap_across_negative_cells_keeps_the_same_route_on_long_nets() {
    let mut b = base();
    let top = Layer::TOP_COPPER;
    smd(&mut b, 0, "1", Point::from_mm(-16.0, 0.0), top);
    smd(&mut b, 1, "1", Point::from_mm(16.0, 0.0), top);
    for i in -16..16 {
        let a = i * mm(1.0);
        line(
            &mut b,
            top,
            Point::new(a + 300, 0),
            Point::new(a + mm(1.0) - 300, 0),
        );
    }
    let result = compute(&b);
    let pair = &result.nets[0].pairs[0];
    assert_eq!(pair.tracks.len(), 32);
    assert_eq!(pair.length, mm(32.0) - 31 * 600);
}

#[test]
fn invalid_arcs_do_not_create_graph_edges() {
    let mut b = base();
    let top = Layer::TOP_COPPER;
    smd(&mut b, 0, "1", Point::from_mm(-1.0, 0.0), top);
    smd(&mut b, 1, "1", Point::from_mm(0.0, -1.1), top);
    b.tracks.push(Track {
        net: Some(0),
        ..Track::new(
            top,
            mm(0.1),
            Shape::Arc {
                center: Point::ZERO,
                radius: -mm(1.0),
                start_angle: 0.0,
                sweep: 90.0,
            },
        )
    });
    assert_eq!(track_length(&b.tracks[0]).to_bits(), 0.0_f64.to_bits());
    assert_eq!(compute(&b).nets[0].unrouted.len(), 1);
}

#[test]
fn straight_with_offset_entry() {
    let mut b = base();
    smd(&mut b, 0, "1", Point::from_mm(0.0, 0.0), Layer::TOP_COPPER);
    smd(&mut b, 1, "1", Point::from_mm(10.0, 0.0), Layer::TOP_COPPER);
    // Starts 0.3 mm off the centre of pad A, inside its copper.
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(0.3, 0.0),
        Point::from_mm(10.0, 0.0),
    );
    let nets = compute(&b).nets;
    let p = &nets[0].pairs[0];
    assert_eq!(p.length, mm(10.0));
    assert_eq!(p.from.designator, "U1");
    assert!(p.stubs.is_empty(), "{:?}", p.stubs);
}

#[test]
fn via_adds_vertical_travel_and_stub_is_reported() {
    let mut b = base();
    b.stackup = vec![
        StackEntry {
            layer: Some(Layer::TOP_COPPER),
            material: StackMaterial::Copper,
            thickness: mm(0.035),
            name: "F.Cu".into(),
            color: None,
            ..Default::default()
        },
        StackEntry {
            layer: None,
            material: StackMaterial::Dielectric,
            thickness: mm(1.5),
            name: "core".into(),
            color: None,
            ..Default::default()
        },
        StackEntry {
            layer: Some(Layer::BOTTOM_COPPER),
            material: StackMaterial::Copper,
            thickness: mm(0.035),
            name: "B.Cu".into(),
            color: None,
            ..Default::default()
        },
    ];
    smd(&mut b, 0, "1", Point::from_mm(0.0, 0.0), Layer::TOP_COPPER);
    smd(
        &mut b,
        1,
        "1",
        Point::from_mm(10.0, 0.0),
        Layer::BOTTOM_COPPER,
    );
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(0.0, 0.0),
        Point::from_mm(5.0, 0.0),
    );
    b.vias.push(Via {
        net: Some(0),
        ..Via::new(Point::from_mm(5.0, 0.0), mm(0.6), mm(0.3))
    });
    line(
        &mut b,
        Layer::BOTTOM_COPPER,
        Point::from_mm(5.0, 0.0),
        Point::from_mm(10.0, 0.0),
    );
    // A 2 mm T-branch on the top layer 2 mm from A.
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(2.0, 0.0),
        Point::from_mm(2.0, 2.0),
    );
    let nets = compute(&b).nets;
    let p = &nets[0].pairs[0];
    assert_eq!(p.via_length, mm(1.535));
    assert_eq!(p.track_length, mm(10.0));
    assert_eq!(p.length, mm(11.535));
    assert_eq!(p.vias, vec![0]);
    assert_eq!(p.layers.len(), 2);
    assert_eq!(p.stubs.len(), 1, "{:?}", p.stubs);
    let s = &p.stubs[0];
    assert_eq!(s.length, mm(2.0));
    assert_eq!(s.from_start, mm(2.0));
    assert_eq!(s.from_end, mm(9.535));
}

#[test]
fn unused_via_barrel_is_a_stub_and_die_length_counts() {
    let mut b = base();
    b.copper_layer_count = 4;
    let a = smd(&mut b, 0, "1", Point::from_mm(0.0, 0.0), Layer::TOP_COPPER);
    smd(&mut b, 1, "1", Point::from_mm(4.0, 0.0), Layer::TOP_COPPER);
    b.pads[a].die = Some(PinLength {
        length: mm(1.0),
        delay_ps: Some(7.0),
        source: ValueSource::Datasheet,
        note: String::new(),
    });
    // Route dips to inner layer 1 and back through two through vias.
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(0.0, 0.0),
        Point::from_mm(1.0, 0.0),
    );
    line(
        &mut b,
        Layer::Copper(1),
        Point::from_mm(1.0, 0.0),
        Point::from_mm(3.0, 0.0),
    );
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(3.0, 0.0),
        Point::from_mm(4.0, 0.0),
    );
    for x in [1.0, 3.0] {
        b.vias.push(Via {
            net: Some(0),
            ..Via::new(Point::from_mm(x, 0.0), mm(0.6), mm(0.3))
        });
    }
    let nets = compute(&b).nets;
    let p = &nets[0].pairs[0];
    let step = mm(1.6) / 3; // even spacing without a stack-up
    assert!((p.via_length - 2 * step).abs() <= 1, "{}", p.via_length);
    assert_eq!(p.die_length, mm(1.0));
    assert!((p.die_delay_ps - 7.0).abs() < 1e-9);
    // Each via leaves a barrel stub from inner 1 down to bottom.
    assert_eq!(p.stubs.len(), 2, "{:?}", p.stubs);
    assert!(
        p.stubs
            .iter()
            .all(|s| (s.via_length - 2 * step).abs() <= 1 && s.track_length == 0)
    );
}

#[test]
fn three_pads_unrouted_and_floating() {
    let mut b = base();
    smd(&mut b, 0, "1", Point::from_mm(0.0, 0.0), Layer::TOP_COPPER);
    smd(&mut b, 1, "1", Point::from_mm(5.0, 0.0), Layer::TOP_COPPER);
    smd(&mut b, 2, "1", Point::from_mm(5.0, 5.0), Layer::TOP_COPPER);
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(0.0, 0.0),
        Point::from_mm(5.0, 0.0),
    );
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(9.0, 9.0),
        Point::from_mm(9.0, 8.0),
    );
    let nets = compute(&b).nets;
    assert_eq!(nets[0].pairs.len(), 1);
    assert_eq!(nets[0].unrouted.len(), 2);
    assert_eq!(nets[0].floating_tracks, vec![1]);
}

#[test]
fn arc_length_and_skip() {
    let mut b = base();
    smd(&mut b, 0, "1", Point::from_mm(1.0, 0.0), Layer::TOP_COPPER);
    smd(&mut b, 1, "1", Point::from_mm(0.0, 1.0), Layer::TOP_COPPER);
    b.tracks.push(Track {
        net: Some(0),
        ..Track::new(
            Layer::TOP_COPPER,
            mm(0.2),
            Shape::Arc {
                center: Point::ZERO,
                radius: mm(1.0),
                start_angle: 0.0,
                sweep: 90.0,
            },
        )
    });
    let nets = compute(&b).nets;
    assert_eq!(
        nets[0].pairs[0].length,
        (1e6 * std::f64::consts::FRAC_PI_2).round() as Coord
    );
    let skipped = compute_with(
        &b,
        LengthOptions {
            max_pads: 1,
            skip_power: true,
        },
    )
    .nets;
    assert_eq!(skipped[0].skipped, Some(SkipReason::TooManyPads));
    assert!(skipped[0].pairs.is_empty(), "{:?}", skipped[0].pairs);
    b.nets[0].name = "+3V3".into();
    assert_eq!(compute(&b).nets[0].skipped, Some(SkipReason::Power));
}

fn net(b: &mut Board, name: &str) -> usize {
    b.nets.push(Net::new(name));
    b.nets.len() - 1
}

#[test]
fn via_depth_and_delay_agree_on_stack_order_and_missing_gaps() {
    let mut b = base();
    let foil = |layer| StackEntry {
        layer: Some(layer),
        material: StackMaterial::Copper,
        thickness: mm(0.04),
        ..StackEntry::default()
    };
    let top = foil(Layer::TOP_COPPER);
    let bottom = foil(Layer::BOTTOM_COPPER);
    b.stackup = vec![
        StackEntry {
            material: StackMaterial::Coverlay,
            thickness: mm(0.03),
            ..StackEntry::default()
        },
        top.clone(),
        StackEntry {
            material: StackMaterial::Adhesive,
            thickness: mm(0.2),
            dielectric_constant: Some(3.2),
            ..StackEntry::default()
        },
        bottom.clone(),
    ];
    let depths = copper_heights(&b);
    assert_eq!(
        depths,
        [
            (Layer::TOP_COPPER, 20_000.0),
            (Layer::BOTTOM_COPPER, 260_000.0)
        ]
    );
    assert!(!DelayModel::from_board(&b).assumed);
    b.stackup[2].dielectric_constant = Some(f64::INFINITY);
    let delayed = DelayModel::from_board(&b);
    assert!(delayed.assumed && delayed.via_ps_per_mm.is_finite());
    b.stackup[2].dielectric_constant = Some(6e302);
    b.stackup.insert(2, b.stackup[2].clone());
    let delayed = DelayModel::from_board(&b);
    assert!(delayed.assumed && delayed.via_ps_per_mm.is_finite());
    let gap = StackEntry {
        thickness: mm(0.3),
        dielectric_constant: Some(4.0),
        ..StackEntry::default()
    };
    for stack in [
        vec![bottom.clone(), gap.clone(), top.clone()],
        vec![top.clone(), bottom.clone()],
        vec![top.clone(), gap.clone(), top, gap, bottom],
    ] {
        b.stackup = stack;
        assert!(stackup_copper_heights(&b).is_none());
        assert_eq!(
            copper_heights(&b)[1],
            (Layer::BOTTOM_COPPER, b.thickness as f64)
        );
        assert!(DelayModel::from_board(&b).assumed);
    }
}

#[test]
fn delay_uses_stackup_permittivity() {
    let mut b = base();
    let copper = |l| StackEntry {
        layer: Some(l),
        material: StackMaterial::Copper,
        thickness: mm(0.035),
        ..Default::default()
    };
    b.stackup = vec![
        copper(Layer::TOP_COPPER),
        StackEntry {
            thickness: mm(0.2),
            dielectric_constant: Some(4.0),
            ..Default::default()
        },
        copper(Layer::BOTTOM_COPPER),
    ];
    smd(&mut b, 0, "1", Point::from_mm(0.0, 0.0), Layer::TOP_COPPER);
    smd(
        &mut b,
        1,
        "1",
        Point::from_mm(100.0, 0.0),
        Layer::TOP_COPPER,
    );
    line(
        &mut b,
        Layer::TOP_COPPER,
        Point::from_mm(0.0, 0.0),
        Point::from_mm(100.0, 0.0),
    );
    let l = compute(&b);
    let model = l.delay.as_ref().unwrap();
    assert!(!model.assumed);
    assert_eq!(model.layers[0].structure, TraceStructure::Microstrip);
    // w/h = 1: Er_eff = 2.5 + 1.5 / sqrt(13) = 2.916 -> 5.70 ps/mm.
    let p = &l.nets[0].pairs[0];
    let expected = 100.0 * (2.5 + 1.5 / 13f64.sqrt()).sqrt() * 3.335_640_95;
    assert!(
        (p.delay_ps - expected).abs() < 0.01,
        "{} vs {expected}",
        p.delay_ps
    );
}

#[test]
fn diff_pair_skew_and_xsignal_through_series_resistor() {
    let mut b = base();
    b.nets.clear();
    let (p, n, p2) = (net(&mut b, "D_P"), net(&mut b, "D_N"), net(&mut b, "D_P_R"));
    let pad = |b: &mut Board, comp, num: &str, x, net| {
        let i = smd(b, comp, num, Point::from_mm(x, 0.0), Layer::TOP_COPPER);
        b.pads[i].net = Some(net);
        b.pads[i].position.y = mm(if num == "2" { 5.0 } else { 0.0 });
        i
    };
    let track = |b: &mut Board, net, a: Point, c: Point| {
        line(b, Layer::TOP_COPPER, a, c);
        b.tracks.last_mut().unwrap().net = Some(net);
    };
    // U1.1 -> U2.1 (P, 10 mm), U1.2 -> U2.2 (N, 10.5 mm via a jog).
    pad(&mut b, 0, "1", 0.0, p);
    pad(&mut b, 1, "1", 10.0, p);
    pad(&mut b, 0, "2", 0.0, n);
    pad(&mut b, 1, "2", 10.0, n);
    track(
        &mut b,
        p,
        Point::from_mm(0.0, 0.0),
        Point::from_mm(10.0, 0.0),
    );
    track(
        &mut b,
        n,
        Point::from_mm(0.0, 5.0),
        Point::from_mm(5.0, 5.0),
    );
    track(
        &mut b,
        n,
        Point::from_mm(5.0, 5.0),
        Point::from_mm(5.0, 5.25),
    );
    track(
        &mut b,
        n,
        Point::from_mm(5.0, 5.25),
        Point::from_mm(10.0, 5.25),
    );
    // U2.3 (same part, net D_P_R) -> U3.1 4 mm away.
    let r = pad(&mut b, 1, "3", 12.0, p2);
    b.pads[r].position = Point::from_mm(10.0, 10.0);
    let e = pad(&mut b, 2, "1", 14.0, p2);
    b.pads[e].position = Point::from_mm(14.0, 10.0);
    track(
        &mut b,
        p2,
        Point::from_mm(10.0, 10.0),
        Point::from_mm(14.0, 10.0),
    );
    b.diff_pairs.push(DiffPair {
        name: "D".into(),
        positive: p,
        negative: n,
        classes: Vec::new(),
        source: ValueSource::File,
    });
    let pin = |d: &str, n: &str| PinRef {
        designator: d.into(),
        pad: n.into(),
    };
    b.xsignals.push(XSignal {
        name: "X".into(),
        pins: vec![
            pin("U1", "1"),
            pin("U2", "1"),
            pin("U2", "3"),
            pin("U3", "1"),
        ],
        classes: Vec::new(),
    });
    let l = compute(&b);
    let seg = &l.diff_pairs[0].segments[0];
    assert_eq!((seg.positive, seg.negative), (mm(10.0), mm(10.5)));
    assert_eq!(seg.skew, -mm(0.5));
    let x = &l.xsignals[0];
    assert!(x.complete);
    assert_eq!(x.length, mm(14.0));
    assert_eq!(x.hops.len(), 3);
}

#[test]
fn only_a_plated_barrel_can_bridge_two_tracks() {
    let mut b = base();
    let (top, bottom) = (Layer::TOP_COPPER, Layer::BOTTOM_COPPER);
    let (a, mid, end) = (
        Point::ZERO,
        Point::from_mm(5.0, 0.0),
        Point::from_mm(10.0, 0.0),
    );
    smd(&mut b, 0, "1", a, top);
    smd(&mut b, 1, "1", end, bottom);
    let bridge = smd(&mut b, 2, "1", mid, top);
    b.pads[bridge].copper = Some(LayerSpan::THROUGH);
    line(&mut b, top, a, mid);
    line(&mut b, bottom, mid, end);
    for (kind, plated, connected) in [
        (PadKind::NonPlated, true, false),
        (PadKind::ThroughHole, false, false),
        (PadKind::ThroughHole, true, true),
    ] {
        b.pads[bridge].kind = kind;
        b.pads[bridge].drill = Some(crate::board::Drill {
            diameter: mm(0.4),
            plated,
            ..Default::default()
        });
        let n = &compute(&b).nets[0];
        assert_eq!(n.pairs.len(), if connected { 3 } else { 2 });
        if connected {
            assert_eq!(n.pairs[0].via_length, mm(1.6));
        } else {
            assert_eq!(n.unrouted[0].each_ref().map(|p| p.pad), [0, 1]);
        }
    }
}

#[test]
fn a_track_in_a_custom_pad_void_must_reach_its_rim() {
    use crate::geometry::{Contour, Polygon};
    let mut b = base();
    let layer = Layer::TOP_COPPER;
    let a = smd(&mut b, 0, "1", Point::ZERO, layer);
    b.pads[a].shape = PadShape::Custom {
        polygons: vec![Polygon {
            outline: Contour::rect(Point::from_mm(-2.0, -2.0), Point::from_mm(2.0, 2.0)),
            holes: vec![Contour::rect(
                Point::from_mm(-1.0, -1.0),
                Point::from_mm(1.0, 1.0),
            )],
        }],
    };
    let end = Point::from_mm(0.6, 0.0);
    let inner = smd(&mut b, 1, "1", end, layer);
    b.pads[inner].size = Size::new(mm(0.6), mm(0.6));
    line(&mut b, layer, Point::ZERO, end);
    assert_eq!(compute(&b).nets[0].unrouted.len(), 1);
    b.tracks[0].width = mm(0.9);
    assert_eq!(compute(&b).nets[0].pairs.len(), 1);
}

/// A comb on the top layer: a trunk along y = 0 cut at every tooth, and one tooth per pad up to
/// a pad at y = 2 mm, 1 mm apart.
fn comb(pads: usize) -> Board {
    let mut b = base();
    let top = Layer::TOP_COPPER;
    for i in 0..pads {
        let x = i as Coord * mm(1.0);
        let pad = smd(&mut b, 0, &(i + 1).to_string(), Point::new(x, mm(2.0)), top);
        b.pads[pad].size = Size::new(mm(0.8), mm(0.8));
        line(&mut b, top, Point::new(x, 0), Point::new(x, mm(2.0)));
        if i + 1 < pads {
            line(&mut b, top, Point::new(x, 0), Point::new(x + mm(1.0), 0));
        }
    }
    b
}

fn stub_count(lengths: &Lengths) -> usize {
    lengths
        .nets
        .iter()
        .flat_map(|n| &n.pairs)
        .map(|p| p.stubs.len())
        .sum()
}

#[test]
fn large_nets_do_not_store_cubic_stubs() {
    // RM6-1: every pair of a bus-shaped net branches at every other tooth.
    let small = compute(&comb(MAX_STUB_PADS));
    let pairs = MAX_STUB_PADS * (MAX_STUB_PADS - 1) / 2;
    assert_eq!(small.nets[0].pairs.len(), pairs);
    let stubs = stub_count(&small);
    assert!(stubs > 0 && stubs <= pairs * MAX_STUB_PADS, "{stubs}");

    let pads = 128;
    let board = comb(pads);
    assert_eq!(
        compute(&board).nets[0].skipped,
        Some(SkipReason::TooManyPads)
    );
    let started = std::time::Instant::now();
    let large = compute_with(
        &board,
        LengthOptions {
            max_pads: pads,
            skip_power: true,
        },
    );
    let elapsed = started.elapsed();
    let net = &large.nets[0];
    assert_eq!(net.skipped, None);
    assert_eq!(net.pairs.len(), pads * (pads - 1) / 2);
    assert!(net.unrouted.is_empty(), "{:?}", net.unrouted);
    // Neighbouring teeth: one trunk step and two teeth.
    assert_eq!(net.pairs[0].length, mm(5.0));
    assert_eq!(stub_count(&large), 0);
    // A generous bound: storing the stubs took seconds even in a release build.
    assert!(elapsed.as_secs() < 60, "{elapsed:?}");
}

#[test]
fn long_segmented_nets_build_in_linear_time() {
    // RM6-6: two pads joined by 8,000 collinear pieces of 50 µm.
    let segments: Coord = 8_000;
    let step = mm(0.05);
    let top = Layer::TOP_COPPER;
    let end = Point::new(segments * step, 0);
    let mut whole = base();
    smd(&mut whole, 0, "1", Point::ZERO, top);
    smd(&mut whole, 1, "1", end, top);
    let mut cut = whole.clone();
    line(&mut whole, top, Point::ZERO, end);
    for i in 0..segments {
        line(
            &mut cut,
            top,
            Point::new(i * step, 0),
            Point::new((i + 1) * step, 0),
        );
    }
    let expected = compute(&whole).nets[0].pairs[0].length;
    near::TESTED.with(|n| n.set(0));
    let started = std::time::Instant::now();
    let lengths = compute(&cut);
    let elapsed = started.elapsed();
    let tested = near::TESTED.with(std::cell::Cell::get);
    let pair = &lengths.nets[0].pairs[0];
    assert_eq!(pair.length, expected);
    assert_eq!(pair.tracks.len(), segments as usize);
    // Each point meets only the tracks around it, not all 8,000 (64 million before).
    assert!(tested < 64 * segments as usize, "{tested}");
    assert!(elapsed.as_secs() < 60, "{elapsed:?}");
}

#[test]
fn diff_pairs_with_an_index_after_the_polarity_are_found() {
    // RM6-4: KiCad skips trailing digits and `_` before the polarity.
    let mut b = base();
    b.nets.clear();
    for name in [
        "ETH_TX_P1",
        "ETH_TX_N1",
        "USB_D+_1",
        "USB_D-_1",
        "HDMI_D0P",
        "HDMI_D0N",
        "LVDS_P12",
        "LVDS_N12",
        "GPIO_P1",
        "GPIO_N2",
        "P1",
        "N1",
    ] {
        net(&mut b, name);
    }
    let pairs = infer_diff_pairs(&b);
    let found: Vec<(&str, &str, &str)> = pairs
        .iter()
        .map(|p| {
            (
                p.name.as_str(),
                b.nets[p.positive].name.as_str(),
                b.nets[p.negative].name.as_str(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("ETH_TX_1", "ETH_TX_P1", "ETH_TX_N1"),
            ("USB_D_1", "USB_D+_1", "USB_D-_1"),
            ("HDMI_D0", "HDMI_D0P", "HDMI_D0N"),
            ("LVDS_12", "LVDS_P12", "LVDS_N12"),
        ]
    );
}

#[test]
fn vias_meet_only_the_track_ends_around_them() {
    // ML8-6: a via on every joint of a long row.
    let pieces: Coord = 4_000;
    let top = Layer::TOP_COPPER;
    let mut b = base();
    smd(&mut b, 0, "1", Point::ZERO, top);
    smd(&mut b, 1, "1", Point::new(pieces * mm(1.0), 0), top);
    for i in 0..pieces {
        let at = Point::new(i * mm(1.0), 0);
        line(&mut b, top, at, Point::new((i + 1) * mm(1.0), 0));
        b.vias.push(Via {
            net: Some(0),
            ..Via::new(at, mm(0.5), mm(0.3))
        });
    }
    near::TESTED.with(|n| n.set(0));
    let net = &compute(&b).nets[0];
    let tested = near::TESTED.with(std::cell::Cell::get);
    assert!(tested < 32 * pieces as usize, "{tested}");
    assert_eq!(net.pairs[0].length, pieces * mm(1.0));
    assert!(!net.joints_limited);
}

#[test]
fn overlapping_short_wide_tracks_join_a_bounded_number_and_say_so() {
    // ML8-7: every end lies on every track.
    let pieces: Coord = 2_000;
    let top = Layer::TOP_COPPER;
    let mut b = base();
    let end = Point::new(pieces * 2_000, 0);
    smd(&mut b, 0, "1", Point::ZERO, top);
    smd(&mut b, 1, "1", end, top);
    for i in 0..pieces {
        let (from, to) = (Point::new(i * 2_000, 0), Point::new((i + 1) * 2_000, 0));
        line(&mut b, top, from, to);
        b.tracks[i as usize].width = mm(20.0);
    }
    near::TESTED.with(|n| n.set(0));
    let net = &compute(&b).nets[0];
    let tested = near::TESTED.with(std::cell::Cell::get);
    assert!(tested < 100 * pieces as usize, "{tested}");
    assert!(net.joints_limited);
    assert_eq!(net.pairs[0].length, end.x);
    // The same copper in few pieces needs no limit.
    b.tracks.truncate(20);
    b.pads[1].position = Point::new(40_000, 0);
    let net = &compute(&b).nets[0];
    assert!(!net.joints_limited);
    assert_eq!(net.pairs[0].length, 40_000);
}

#[test]
fn a_long_or_wide_track_among_many_is_found() {
    // The index files tracks by size; a crossing must show whatever the sizes are.
    let top = Layer::TOP_COPPER;
    for scale in [0.05, 1.0, 40.0] {
        let mut b = base();
        smd(&mut b, 0, "1", Point::from_mm(-3.0, 0.0), top);
        smd(&mut b, 1, "1", Point::from_mm(-3.0, 9.0), top);
        // A tooth from pad A, and a trunk beside its tip that only its width reaches.
        let tip = Point::from_mm(-3.0, 4.0);
        line(&mut b, top, Point::from_mm(-3.0, 0.0), tip);
        line(
            &mut b,
            top,
            Point::from_mm(-60.0, 5.0),
            Point::from_mm(60.0, 5.0),
        );
        b.tracks[1].width = mm(2.0);
        line(
            &mut b,
            top,
            Point::from_mm(-3.0, 5.0),
            Point::from_mm(-3.0, 9.0),
        );
        for i in 0..100 {
            let x = mm(5.0) + i * mm(0.3);
            let far = Point::new(x, -mm(1.0) - (scale * 1e6) as Coord);
            line(&mut b, top, Point::new(x, -mm(1.0)), far);
        }
        let net = &compute(&b).nets[0];
        assert_eq!(net.pairs.len(), 1, "{scale}");
        assert_eq!(net.pairs[0].length, mm(9.0), "{scale}");
        assert_eq!(net.floating_tracks.len(), 100, "{scale}");
    }
}

/// PV-LEN-1.1: one net can be measured alone, and gives what the whole board gives for it.
#[test]
fn some_nets_are_measured_alone() {
    let mut b = base();
    let other = net(&mut b, "OTHER");
    for (net, y) in [(0, 0.0), (other, 5.0)] {
        for x in [0.0, 9.0] {
            let i = smd(&mut b, 0, "1", Point::from_mm(x, y), Layer::TOP_COPPER);
            b.pads[i].net = Some(net);
        }
        line(
            &mut b,
            Layer::TOP_COPPER,
            Point::from_mm(0.0, y),
            Point::from_mm(9.0, y),
        );
        b.tracks.last_mut().unwrap().net = Some(net);
    }
    let all = compute(&b).nets;
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].pairs.len(), 1);
    let options = LengthOptions::default();
    assert_eq!(compute_nets(&b, options, &[other]), all[1..]);
    assert_eq!(compute_nets(&b, options, &[other, 0, 99, 0]), all);
    assert_eq!(compute_nets(&b, options, &[]), []);

    // Nothing is measured before a program asks for it.
    b.length_rules = vec![crate::board::LengthRule::default()];
    let count = |b: &Board, kind| rows(b, kind).count();
    assert_eq!(
        (count(&b, RowKind::Paths), count(&b, RowKind::Rules)),
        (0, 1)
    );
    b.update_lengths();
    assert_eq!(count(&b, RowKind::Paths), 2);
}
