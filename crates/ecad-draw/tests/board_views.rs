//! What a board drawing tells its callers: the layers it shows, the other side without a second
//! drawing, what lies behind an owner, and the labels of pads.

use ecad_draw::board::{
    BoardOptions, PAD_LABELS_KEY, PadLabel, PadLabels, board_drawing, pad_labels,
};
use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::{Bounds, Owner, OwnerKind, OwnerKinds, Prim, Pt};
use ecad_model::Board;
use ecad_model::board::{
    Component, Drill, Graphic, Net, Pad, PadShape, Track, Via, ViaProtection, Zone,
};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry};
use ecad_model::schematic::Sheet;

fn square(x: f64, y: f64, half: f64) -> Contour {
    Contour::rect(
        Point::from_mm(x - half, y - half),
        Point::from_mm(x + half, y + half),
    )
}

fn pad(number: &str, x: f64, side: Side, component: usize) -> Pad {
    Pad {
        number: number.into(),
        component: Some(component),
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(1.0)),
        position: Point::from_mm(x, 5.0),
        copper: Some(LayerSpan::on(Layer::outer_copper(side))),
        net: Some(1),
        ..Pad::default()
    }
}

/// A part on each side of a four-layer board, a track, a via, a pour and a hole.
fn board() -> Board {
    let line = |layer, component| Graphic {
        component,
        ..Graphic::new(
            layer,
            Shape::Line {
                start: Point::from_mm(1.0, 2.0),
                end: Point::from_mm(4.0, 2.0),
            },
            Stroke {
                width: mm(0.1),
                ..Stroke::default()
            },
        )
    };
    Board {
        copper_layer_count: 4,
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(30.0, 10.0))],
        nets: ["GND", "SIG"].map(Net::new).into(),
        components: [Side::Top, Side::Bottom]
            .map(|side| Component {
                side,
                ..Component::default()
            })
            .into(),
        pads: vec![pad("1", 4.0, Side::Top, 0), pad("2", 12.0, Side::Bottom, 1)],
        tracks: vec![Track {
            net: Some(1),
            ..Track::new(
                Layer::Copper(1),
                mm(0.2),
                Shape::Line {
                    start: Point::from_mm(4.0, 5.0),
                    end: Point::from_mm(12.0, 5.0),
                },
            )
        }],
        vias: vec![Via {
            net: Some(0),
            protection: ViaProtection {
                filled: true,
                ..ViaProtection::default()
            },
            ..Via::new(Point::from_mm(20.0, 5.0), mm(0.6), mm(0.3))
        }],
        zones: vec![Zone {
            net: Some(0),
            fill: vec![Polygon::simple(square(24.0, 5.0, 3.0))],
            component: Some(1),
            ..Zone::new(Layer::BOTTOM_COPPER, square(24.0, 5.0, 3.0))
        }],
        graphics: vec![
            line(Layer::Fabrication(Side::Top), Some(0)),
            line(Layer::Fabrication(Side::Bottom), Some(1)),
            line(Layer::Mechanical(3), None),
            line(Layer::BoardOutline, None),
        ],
        ..Board::default()
    }
}

fn from(side: Side) -> BoardOptions {
    BoardOptions {
        side,
        ..BoardOptions::default()
    }
}

/// PV-DRAW-2.14: turning a drawing over gives the drawing of the other side, with the items of
/// every layer where they were.
#[test]
fn a_drawing_turned_over_is_that_of_the_other_side_and_keeps_its_items() {
    let mut b = board();
    for silkscreen in [false, true] {
        if silkscreen {
            b.graphics[0].layer = Layer::Silkscreen(Side::Top);
        }
        for side in [Side::Top, Side::Bottom] {
            let mut options = from(side.flipped());
            options.pad_labels = PadLabels::Numbers;
            let first = board_drawing(&b, &from(side));
            let items: Vec<_> = first
                .layers
                .iter()
                .map(|l| (l.key.clone(), l.items.as_ptr()))
                .collect();
            let turned = first.seen_from(&b, &options);
            assert_eq!(turned, board_drawing(&b, &options));
            for (key, at) in items {
                assert_eq!(turned.layer(&key).unwrap().items.as_ptr(), at, "{key}");
            }
        }
    }
}

/// PV-DRAW-2.15: every layer says which board layer it shows.
#[test]
fn a_layer_says_which_board_layer_it_shows() {
    let b = board();
    let d = board_drawing(&b, &BoardOptions::default());
    for l in &d.layers {
        match l.layer {
            Some(layer) => {
                assert_eq!(layer.key(), l.key);
                assert_eq!(d.layer_of(layer), Some(l));
            }
            None => assert_eq!(l.key, "holes"),
        }
    }
    assert!(d.layer_of(Layer::Copper(9)).is_none());
    let sheet = sheet_drawing(&Sheet::default(), &SheetTheme::kicad());
    assert!(sheet.layers.iter().all(|l| l.layer.is_none()));
}

/// PV-DRAW-2.15: a layer has the name that the layer list or the stack-up gives it.
#[test]
fn a_layer_is_named_as_in_the_source() {
    let mut b = board();
    b.copper_layer_count = 4;
    let name = |b: &Board| {
        let d = board_drawing(b, &BoardOptions::default());
        d.layer_of(Layer::Copper(1)).unwrap().name.clone()
    };
    assert_eq!(name(&b), "Inner 1 copper");
    b.stackup.push(StackEntry {
        layer: Some(Layer::Copper(1)),
        name: "GND plane".into(),
        ..StackEntry::default()
    });
    assert_eq!(name(&b), "GND plane");
}

/// PV-DRAW-2.15: a choice of layers takes the holes only when asked for.
#[test]
fn a_choice_of_layers_leaves_the_holes_to_their_own_switch() {
    let d = board_drawing(&board(), &BoardOptions::default());
    let shown = |layers: Option<&[Layer]>, holes| -> Vec<&str> {
        d.layers
            .iter()
            .filter(|l| l.is_chosen(layers, holes))
            .map(|l| l.key.as_str())
            .collect()
    };
    let one = [Layer::Mechanical(3)];
    assert_eq!(shown(Some(&one), false), ["mechanical3"]);
    assert_eq!(shown(Some(&one), true), ["mechanical3", "holes"]);
    let open = shown(None, false);
    assert!(open.contains(&"top_copper") && !open.contains(&"mechanical3"));
}

/// PV-DRAW-2.16: the physical order is the same from both sides.
#[test]
fn the_physical_order_does_not_depend_on_the_side() {
    let mut b = board();
    let names = |b: &Board, side| -> Vec<String> {
        let d = board_drawing(b, &from(side));
        d.physical_order(b)
            .into_iter()
            .map(|i| d.layers[i].key.clone())
            .collect()
    };
    let top = names(&b, Side::Top);
    assert_eq!(top, names(&b, Side::Bottom));
    let copper: Vec<_> = top.iter().filter(|k| k.contains("copper")).collect();
    assert_eq!(
        copper,
        [
            "top_copper",
            "inner1_copper",
            "inner2_copper",
            "bottom_copper"
        ]
    );
    assert_eq!(top.last().unwrap(), "holes");
    // The stackup decides over the numbers, and the list of layers over the rest.
    b.stackup = [
        Layer::TOP_COPPER,
        Layer::Copper(2),
        Layer::Copper(1),
        Layer::BOTTOM_COPPER,
    ]
    .map(|l| StackEntry {
        layer: Some(l),
        ..StackEntry::default()
    })
    .into();
    b.layers = vec![LayerInfo::new(Layer::Mechanical(3), "Notes")];
    let order = names(&b, Side::Bottom);
    assert_eq!(
        order[..5],
        [
            "top_copper",
            "inner2_copper",
            "inner1_copper",
            "bottom_copper",
            "mechanical3"
        ]
    );
}

/// PV-DRAW-1.10: the net and the component behind each board owner.
#[test]
fn owners_give_their_net_and_component() {
    let b = board();
    let of = |o: Owner| (o.net(&b), o.component(&b));
    assert_eq!(of(Owner::Component(1)), (None, Some(1)));
    assert_eq!(of(Owner::Pad(0)), (Some(1), Some(0)));
    assert_eq!(of(Owner::Track(0)), (Some(1), None));
    assert_eq!(of(Owner::Via(0)), (Some(0), None));
    assert_eq!(of(Owner::Zone(0)), (Some(0), Some(1)));
    for gone in [
        Owner::Component(2),
        Owner::Pad(2),
        Owner::Track(1),
        Owner::Via(1),
        Owner::Zone(1),
        Owner::Symbol(0),
        Owner::Wire(0),
    ] {
        assert_eq!(of(gone), (None, None), "{gone:?}");
    }
}

/// PV-DRAW-4.6: with a set of kinds, the first owner left of a hit is what a click picks.
#[test]
fn owner_kinds_tell_what_can_be_picked() {
    let mut b = board();
    b.tracks[0].layer = Layer::TOP_COPPER;
    let d = board_drawing(&b, &BoardOptions::default());
    let hits = d.hit([6.0, 5.0], 0.0, |_| true);
    assert_eq!(hits, [Owner::Track(0)]);
    // On the pad of the part, under the track.
    let hits = d.hit([4.5, 5.0], 0.0, |_| true);
    let first = |kinds: OwnerKinds| hits.iter().copied().find(|o| kinds.allow(*o));
    assert_eq!(first(OwnerKinds::ALL), Some(Owner::Pad(0)));
    let no_pads = OwnerKinds::ALL.set(OwnerKind::Pad, false);
    assert_eq!(first(no_pads), Some(Owner::Track(0)));
    let parts = OwnerKinds::from_iter([OwnerKind::Component]);
    assert_eq!(first(parts), Some(Owner::Component(0)));
    assert_eq!(first(OwnerKinds::NONE), None);
    assert_eq!(no_pads.set(OwnerKind::Pad, true), OwnerKinds::ALL);
}

/// PV-DRAW-4.7: the box around several owners.
#[test]
fn owners_are_framed_together() {
    let d = board_drawing(&board(), &BoardOptions::default());
    let bounds = d.owner_bounds(|_| true);
    let b = Bounds::around(&bounds, [Owner::Pad(0), Owner::Via(0), Owner::Via(9)]).unwrap();
    assert!(
        (b.min[0] - 3.0).abs() < 1e-4 && (b.max[0] - 20.3).abs() < 1e-4,
        "{b:?}"
    );
    assert_eq!(Bounds::around(&bounds, [Owner::Via(9)]), None);
}

/// Whether `p` is on the copper of pad `i` as drawn on `layer`.
fn on_pad(b: &Board, layer: Layer, i: usize, p: Pt) -> bool {
    board_drawing(b, &BoardOptions::default())
        .layer_of(layer)
        .unwrap()
        .items
        .iter()
        .filter(|it| it.owner == Some(Owner::Pad(i)))
        .any(|it| match &it.prim {
            Prim::Fill { rings } => rings.iter().all(|r| ecad_draw::point_in_ring(r, p)),
            _ => false,
        })
}

/// PV-DRAW-7.1: a label stands on the copper of its pad, also when that is turned, or lies
/// beside the origin of the pad.
#[test]
fn pad_labels_stand_on_the_copper_of_the_side_in_view() {
    let mut b = board();
    b.pads[0].rotation = 30.0;
    let mut beside = pad("3", 8.0, Side::Top, 0);
    // An L whose corner is empty: the origin and the middle of its box are off the copper.
    let l = [
        [1.0, -3.0],
        [4.0, -3.0],
        [4.0, 3.0],
        [3.0, 3.0],
        [3.0, -2.0],
        [1.0, -2.0],
    ];
    beside.shape = PadShape::Custom {
        polygons: vec![Polygon::simple(Contour::from_points(
            &l.map(|[x, y]| Point::from_mm(x, y)),
        ))],
    };
    b.pads.push(beside);
    let labels = pad_labels(&b, Layer::TOP_COPPER);
    assert_eq!(labels.iter().map(|l| l.pad).collect::<Vec<_>>(), [0, 2]);
    assert_eq!((labels[0].number, labels[0].net), ("1", Some("SIG")));
    for label in &labels {
        assert!(
            on_pad(&b, Layer::TOP_COPPER, label.pad, label.center),
            "{label:?}"
        );
        // The room is there on the left and right too.
        for side in [-1.0, 1.0] {
            let p = [label.center[0] + side * 0.35 * label.room, label.center[1]];
            assert!(on_pad(&b, Layer::TOP_COPPER, label.pad, p), "{label:?}");
        }
    }
    assert!((labels[1].room - 1.0).abs() < 0.4, "{:?}", labels[1]);
    let below = pad_labels(&b, Layer::BOTTOM_COPPER);
    assert_eq!(below.iter().map(|l| l.number).collect::<Vec<_>>(), ["2"]);
}

/// PV-DRAW-7.2: a thermal via in an exposed pad repeats no number.
#[test]
fn a_pad_inside_a_larger_one_of_its_number_has_no_label() {
    let mut b = board();
    let mut via = pad("1", 4.3, Side::Top, 0);
    via.shape = PadShape::Circle;
    via.size = Size::new(mm(0.5), mm(0.5));
    via.copper = Some(LayerSpan::THROUGH);
    via.drill = Some(Drill {
        diameter: mm(0.2),
        ..Drill::default()
    });
    b.pads.push(via.clone());
    // The same number on another part, and beside the large pad.
    via.component = Some(1);
    b.pads.push(via.clone());
    via.component = Some(0);
    via.position = Point::from_mm(7.0, 5.0);
    b.pads.push(via);
    let labelled: Vec<_> = pad_labels(&b, Layer::TOP_COPPER)
        .iter()
        .map(|l| l.pad)
        .collect();
    assert_eq!(labelled, [0, 3, 4]);
}

/// PV-DRAW-7.2: the two small lands exchange places on top. Only the one at x = 7 needs a label.
#[test]
fn duplicate_pad_labels_follow_the_rotated_offset_on_each_layer() {
    let mut b = board();
    b.pads[0].copper = Some(LayerSpan::THROUGH);
    for (x, offset) in [(4.0, -3.0), (7.0, 3.0)] {
        let mut small = pad("1", x, Side::Top, 0);
        small.copper = Some(LayerSpan::THROUGH);
        small.rotation = 90.0;
        small.size = Size::new(mm(0.5), mm(0.5));
        let mut top = small.own_copper();
        top.offset = Point::from_mm(0.0, offset);
        small.layer_overrides.push((Layer::TOP_COPPER, top));
        b.pads.push(small);
    }
    let labels = |layer| {
        pad_labels(&b, layer)
            .into_iter()
            .filter(|l| l.number == "1")
            .map(|l| (l.pad, l.center))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels(Layer::TOP_COPPER),
        [(0, [4.0, 5.0]), (2, [7.0, 5.0])]
    );
    assert_eq!(
        labels(Layer::BOTTOM_COPPER),
        [(0, [4.0, 5.0]), (3, [7.0, 5.0])]
    );
}

/// PV-DRAW-7.3: the lines of a label fit its pad and drop out when they would be too small.
#[test]
fn label_lines_fit_the_pad_or_drop_out() {
    let label = |number, net, room| PadLabel {
        pad: 0,
        center: [0.0, 0.0],
        room,
        number,
        net,
    };
    let texts = |l: PadLabel<'static>, smallest| -> Vec<&str> {
        l.lines(smallest, 16.0).iter().map(|l| l.text).collect()
    };
    // In points: the pad is 40 points wide.
    assert_eq!(texts(label("37", Some("GND"), 40.0), 9.0), ["37", "GND"]);
    assert_eq!(
        texts(label("37", Some("/Port1/PHY/RX_N"), 40.0), 9.0),
        ["37"]
    );
    assert_eq!(texts(label("37", None, 7.0), 9.0), [""; 0]);
    assert_eq!(label("37", None, 40.0).lines(9.0, 8.0).len(), 0);
    assert_eq!(label("37", None, 40.0).lines(0.0, 0.0).len(), 0);
    let room = 40.0;
    let lines = label("37", Some("GND"), room).lines(9.0, 16.0);
    assert!(lines[0].below < 0.0 && lines[1].below > 0.0);
    assert!(lines[0].below + lines[0].size / 2.0 <= lines[1].below - lines[1].size / 2.0 + 2.0);
    for l in &lines {
        assert!(
            l.size <= 16.0 && l.below.abs() + l.size / 2.0 <= room / 2.0,
            "{l:?}"
        );
    }
}

/// PV-DRAW-7.4: the drawing writes the labels over everything else, only when asked.
#[test]
fn the_drawing_writes_pad_labels_over_everything_when_asked() {
    let b = board();
    assert!(
        board_drawing(&b, &from(Side::Top))
            .layer(PAD_LABELS_KEY)
            .is_none()
    );
    for (side, number) in [(Side::Top, "1"), (Side::Bottom, "2")] {
        let texts = |what| -> Vec<(String, bool)> {
            let d = board_drawing(
                &b,
                &BoardOptions {
                    pad_labels: what,
                    ..from(side)
                },
            );
            let labels = d.layers.last().unwrap();
            assert_eq!(labels.key, PAD_LABELS_KEY);
            assert!(labels.is_chosen(Some(&[Layer::TOP_COPPER]), false));
            assert!(labels.items.iter().all(|it| it.owner.is_none()));
            // Each text comes twice: its dark rim, then the text.
            assert_eq!(labels.items.len() % 2, 0);
            labels
                .items
                .iter()
                .step_by(2)
                .filter_map(|it| match &it.prim {
                    Prim::Text { text, mirrored, .. } => Some((text.clone(), *mirrored)),
                    _ => None,
                })
                .collect()
        };
        let mirrored = side == Side::Bottom;
        assert_eq!(texts(PadLabels::Numbers), [(number.to_owned(), mirrored)]);
        assert_eq!(
            texts(PadLabels::NumbersAndNets),
            [(number.to_owned(), mirrored), ("SIG".to_owned(), mirrored)]
        );
    }
}
