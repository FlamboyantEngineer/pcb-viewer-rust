//! Missing connections and jumper wires as layers of a board drawing (PV-RAT-2).

use ecad_draw::board::{
    BoardOptions, JUMPERS_KEY, PadLabels, RATSNEST_KEY, RatsnestLines, board_drawing,
};
use ecad_draw::{Drawing, Item, LayerKind, Prim, Pt, Rgba};
use ecad_model::board::{Board, Jumper, Net, Pad};
use ecad_model::geometry::{Color, Point, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};

const TOP: LayerSpan = LayerSpan {
    from: Layer::TOP_COPPER,
    to: Layer::TOP_COPPER,
};

/// Two nets of two pads, 10 mm apart. The pads of the first net are one above the other.
fn board() -> Board {
    let pad = |net, number: &str, x, y| Pad {
        number: number.into(),
        position: Point::from_mm(x, y),
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(TOP),
        net: Some(net),
        ..Pad::default()
    };
    let net = |name: &str| Net {
        name: name.into(),
        class: None,
    };
    Board {
        copper_layer_count: 2,
        nets: vec![net("A"), net("B")],
        pads: vec![
            pad(0, "1", 0.0, 0.0),
            pad(0, "2", 0.0, 10.0),
            pad(1, "3", 5.0, 0.0),
            pad(1, "4", 15.0, 0.0),
        ],
        ..Board::default()
    }
}

fn options(lines: RatsnestLines) -> BoardOptions {
    BoardOptions {
        ratsnest: Some(lines),
        ..BoardOptions::default()
    }
}

fn items<'a>(drawing: &'a Drawing, key: &str) -> &'a [Item] {
    drawing.layer(key).map_or(&[], |l| &l.items)
}

fn points(item: &Item) -> &[Pt] {
    match &item.prim {
        Prim::Stroke {
            points,
            closed: false,
            ..
        } => points,
        other => panic!("not a line: {other:?}"),
    }
}

/// PV-RAT-2.1, 2.5: the layer is there when asked for, over the others, and is not picked.
#[test]
fn the_ratsnest_is_a_layer_on_request() {
    let b = board();
    let plain = board_drawing(&b, &BoardOptions::default());
    assert!(plain.layer(RATSNEST_KEY).is_none());
    assert!(plain.layers.iter().all(|l| l.kind != LayerKind::Ratsnest));

    let with = board_drawing(&b, &options(RatsnestLines::Straight));
    let layer = with.layers.last().unwrap();
    assert_eq!((layer.key.as_str(), layer.visible), (RATSNEST_KEY, true));
    assert!(with.layer(JUMPERS_KEY).is_none(), "there is no jumper");
    let nets: Vec<_> = layer.items.iter().map(|i| i.net).collect();
    assert_eq!(nets, [Some(0), Some(1)]);
    assert_eq!(with.frame, plain.frame);
    assert_eq!(with.hit([0.0, 5.0], 0.5, |_| true), []);

    let labelled = BoardOptions {
        pad_labels: PadLabels::Numbers,
        ..options(RatsnestLines::Straight)
    };
    let keys: Vec<_> = board_drawing(&b, &labelled)
        .layers
        .into_iter()
        .map(|l| l.key)
        .collect();
    assert_eq!(keys[keys.len() - 2..], [RATSNEST_KEY, "pad_labels"]);
}

/// PV-RAT-2.2: straight lines have two points; curved ones leave their middle to one side.
#[test]
fn lines_are_straight_or_curved() {
    let b = board();
    let straight = board_drawing(&b, &options(RatsnestLines::Straight));
    let lines: Vec<_> = items(&straight, RATSNEST_KEY).iter().map(points).collect();
    assert_eq!(
        lines,
        [[[0.0, 0.0], [0.0, 10.0]], [[5.0, 0.0], [15.0, 0.0]]]
    );

    let curved = board_drawing(&b, &options(RatsnestLines::Curved));
    let lines: Vec<_> = items(&curved, RATSNEST_KEY).iter().map(points).collect();
    // At its middle the curve is three quarters of the way to its control point, which lies a
    // tenth of the length to the side.
    for (line, ends, middle) in [
        (lines[0], [[0.0, 0.0], [0.0, 10.0]], [0.75, 5.0]),
        (lines[1], [[5.0, 0.0], [15.0, 0.0]], [10.0, -0.75]),
    ] {
        assert_eq!([line[0], line[line.len() - 1]], ends);
        let [x, y] = line[line.len() / 2];
        assert!(
            (x - middle[0]).abs() < 1e-4 && (y - middle[1]).abs() < 1e-4,
            "{x} {y}"
        );
    }
}

/// PV-RAT-2.3: a via that is missing where two tracks end shows as a cross.
#[test]
fn a_connection_without_length_is_a_cross() {
    let mut b = board();
    b.pads.truncate(2);
    b.pads[1].position = Point::ZERO;
    b.pads[1].copper = Some(LayerSpan {
        from: Layer::BOTTOM_COPPER,
        to: Layer::BOTTOM_COPPER,
    });
    for lines in [RatsnestLines::Straight, RatsnestLines::Curved] {
        let drawing = board_drawing(&b, &options(lines));
        let [cross] = items(&drawing, RATSNEST_KEY) else {
            panic!("one line");
        };
        let bounds = cross.bounds();
        for (v, want) in bounds
            .min
            .into_iter()
            .chain(bounds.max)
            .zip([-0.2, -0.2, 0.2, 0.2])
        {
            assert!((v - want).abs() < 0.03, "{bounds:?}");
        }
    }
}

/// PV-RAT-2.4: colours and hidden nets are those of the source tool.
#[test]
fn colours_and_hidden_nets_come_from_the_board() {
    let mut b = board();
    b.net_display.colors.insert(1, Color::rgba(1, 2, 3, 200));
    let drawing = board_drawing(&b, &options(RatsnestLines::Straight));
    let colors: Vec<_> = items(&drawing, RATSNEST_KEY)
        .iter()
        .map(|i| i.color)
        .collect();
    assert_eq!(colors, [None, Some(Rgba([1, 2, 3, 200]))]);
    assert_eq!(
        drawing.layer(RATSNEST_KEY).unwrap().color,
        Rgba([0, 248, 255, 178])
    );

    b.net_display.hidden.insert(0);
    let drawing = board_drawing(&b, &options(RatsnestLines::Straight));
    let nets: Vec<_> = items(&drawing, RATSNEST_KEY)
        .iter()
        .map(|i| i.net)
        .collect();
    assert_eq!(nets, [Some(1)]);

    b.net_display.all_hidden = true;
    let drawing = board_drawing(&b, &options(RatsnestLines::Straight));
    assert!(
        !drawing.layer(RATSNEST_KEY).unwrap().visible,
        "off, and there to switch on"
    );
}

/// PV-RAT-2.2: jumper wires are curved and have a layer of their own.
#[test]
fn jumper_wires_are_curved_whatever_the_ratsnest_is() {
    let mut b = board();
    b.jumpers.push(Jumper {
        pads: vec![0, 1],
        drawn: true,
    });
    let straight = board_drawing(&b, &options(RatsnestLines::Straight));
    let nets: Vec<_> = items(&straight, RATSNEST_KEY)
        .iter()
        .map(|i| i.net)
        .collect();
    assert_eq!(nets, [Some(1)]);
    let [wire] = items(&straight, JUMPERS_KEY) else {
        panic!("one wire");
    };
    assert!(points(wire).len() > 2);
    let curved = board_drawing(&b, &options(RatsnestLines::Curved));
    assert_eq!(items(&curved, JUMPERS_KEY), std::slice::from_ref(wire));
}

/// PV-DRAW-2.14: turning the board keeps the lines.
#[test]
fn the_other_side_has_the_same_lines() {
    let mut b = board();
    b.jumpers.push(Jumper {
        pads: vec![2, 3],
        drawn: true,
    });
    let bottom = BoardOptions {
        side: Side::Bottom,
        ..options(RatsnestLines::Curved)
    };
    let turned = board_drawing(&b, &options(RatsnestLines::Curved)).seen_from(&b, &bottom);
    assert_eq!(turned, board_drawing(&b, &bottom));
}
