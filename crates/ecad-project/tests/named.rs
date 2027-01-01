//! What objects are called, and whether footprints are the same (`PV-PRJ-7.6`, `PV-PRJ-9`).

use ecad_model::board::{
    Board, Component, Drill, Graphic, Hole, Net, Pad, PadCopper, PadShape, Track, Via, Zone,
};
use ecad_model::geometry::{Contour, Polygon, Shape, Size, Stroke, Text, mm};
use ecad_model::layer::{Layer, Side};
use ecad_model::schematic::{
    Field, FieldRole, LabelKind, NetLabel, Pin, PinStack, SchSymbol, Schematic, Sheet,
    SheetInstance, SimProbe, SimProbeKind,
};
use ecad_model::{Design, Owner, Point};
use ecad_project::{DesignIndex, Named, Project, compare_footprints};

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn pin(number: &str, pads: &[&str]) -> Pin {
    Pin {
        number: number.into(),
        pad_numbers: pads.iter().map(|&p| p.to_owned()).collect(),
        ..Pin::default()
    }
}

/// A sheet used twice, on which the second use has the part `U2`.
fn schematic() -> Schematic {
    let field = |name: &str, text: &str, role| Field {
        name: name.into(),
        text: Text::new(text, Point::ZERO),
        role,
        show_name: false,
    };
    let stack = PinStack {
        items: vec!["1".into(), "2".into()],
        count: 2,
        ..PinStack::default()
    };
    let first = Pin {
        stack: Some(Box::new(stack)),
        ..pin("1", &[])
    };
    let mut symbol = SchSymbol {
        designator: "U1".into(),
        pins: vec![
            first,
            pin("2", &[]),
            pin("3", &["8"]),
            pin("4", &["9", "6"]),
            pin("5", &["5"]),
        ],
        fields: vec![
            field("Reference", "U1", FieldRole::Reference),
            field("Value", "10k", FieldRole::Value),
        ],
        ..SchSymbol::default()
    };
    for (pin, y) in symbol.pins.iter_mut().zip([0.0, 0.0, 1.0, 2.0, 3.0]) {
        pin.position = at(0.0, y);
    }
    symbol.instance_designators.insert("/b".into(), "U2".into());
    let label = NetLabel::new(LabelKind::Local, Text::new("SDA", Point::ZERO));
    let sheet = Sheet {
        symbols: vec![symbol],
        labels: vec![label],
        probes: vec![SimProbe {
            kind: SimProbeKind::Current,
            position: Point::ZERO,
            name: "ISENSE".into(),
            value: String::new(),
            color: None,
            inactive: false,
            uid: None,
        }],
        ..Sheet::default()
    };
    let instance = |path: &str| SheetInstance {
        path: path.into(),
        sheet: 0,
        ..SheetInstance::default()
    };
    Schematic {
        sheets: vec![sheet],
        instances: vec![instance("/a"), instance("/b")],
        ..Schematic::default()
    }
}

#[test]
fn objects_of_a_sheet_are_named_as_they_are_read() {
    // PV-PRJ-7.6
    let design = Design {
        schematic: Some(schematic()),
        ..Design::default()
    };
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    let schematic = design.schematic.as_ref().unwrap();
    let named = |instance, owner| {
        let named = index.describe_sheet(schematic, instance, owner);
        named.map(|n| n.to_string())
    };
    let pins = (0..5).map(|pin| named(0, Owner::Pin { symbol: 0, pin }).unwrap());
    assert_eq!(
        pins.collect::<Vec<_>>(),
        [
            "U1 · Pins 1, 2",
            "U1 · Pins 1, 2",
            "U1 · Pin 3 · Pad 8",
            "U1 · Pin 4 · Pads 9, 6",
            "U1 · Pin 5",
        ]
    );
    let probe = named(0, Owner::Probe(0));
    assert_eq!(probe.as_deref(), Some("Current probe ISENSE"));
    // The number of the pin itself is there for a program.
    let second = index.describe_sheet(schematic, 0, Owner::Pin { symbol: 0, pin: 1 });
    assert!(matches!(second, Some(Named::PinStack { number: "2", .. })));
    let field = |field| Owner::Field { symbol: 0, field };
    assert_eq!(named(0, field(1)).unwrap(), "U1 · Value: 10k");
    assert_eq!(named(1, field(0)).unwrap(), "U2 · Reference: U2");
    assert_eq!(named(1, Owner::Symbol(0)).unwrap(), "U2");
    assert_eq!(named(0, Owner::Label(0)).unwrap(), "SDA");
    assert_eq!(named(0, Owner::Pin { symbol: 0, pin: 9 }), None);
    assert_eq!(named(5, Owner::Symbol(0)), None);
}

#[test]
fn objects_of_a_board_are_named_by_part_and_net() {
    // PV-PRJ-7.6
    let line = Shape::Line {
        start: Point::ZERO,
        end: at(1.0, 0.0),
    };
    let pad = |component| Pad {
        component,
        number: "3".into(),
        net: Some(0),
        ..Pad::default()
    };
    let board = Board {
        nets: vec![Net::new("GND")],
        components: vec![Component {
            designator: "R1".into(),
            ..Component::default()
        }],
        pads: vec![pad(Some(0)), pad(None)],
        tracks: vec![Track {
            net: Some(0),
            ..Track::new(Layer::TOP_COPPER, 1, line)
        }],
        holes: vec![Hole::default()],
        ..Board::new(2)
    };
    let design = Design {
        board: Some(board),
        ..Design::default()
    };
    let index = DesignIndex::new(&design, &Project::analyze(&design, None));
    let board = design.board.as_ref().unwrap();
    let named = |owner| index.describe_board(board, owner).map(|n| n.to_string());
    assert_eq!(named(Owner::Pad(0)).unwrap(), "R1 · Pad 3");
    assert_eq!(named(Owner::Component(0)).unwrap(), "R1");
    assert_eq!(named(Owner::Track(0)).unwrap(), "GND");
    assert_eq!(named(Owner::Pad(1)).unwrap(), "GND");
    assert_eq!(named(Owner::Hole(0)), None);
}

/// A footprint for a board with six copper layers and pads that no turn makes the same.
fn footprint() -> Board {
    let wedge = Contour::from_points(&[at(0.0, 0.0), at(2.0, 0.0), at(0.0, 1.0)]);
    let pad = |number: &str, x, shape| Pad {
        component: Some(0),
        number: number.into(),
        position: at(x, 1.0),
        shape,
        size: Size::new(mm(2.0), mm(1.0)),
        mask: [true, false],
        ..Pad::default()
    };
    let slot = Drill {
        diameter: mm(0.4),
        slot_length: Some(mm(0.9)),
        plated: true,
        ..Drill::default()
    };
    let small = PadCopper {
        shape: PadShape::Circle,
        size: Size::new(mm(0.8), mm(0.8)),
        offset: at(0.2, 0.1),
    };
    let component = Some(0);
    Board {
        components: vec![Component::default()],
        pads: vec![
            pad(
                "1",
                0.0,
                PadShape::Chamfered {
                    chamfer: mm(0.3),
                    corners: [true, false, false, false],
                    corner_radius: 0,
                },
            ),
            pad(
                "2",
                3.0,
                PadShape::Trapezoid {
                    delta: Size::new(0, mm(0.4)),
                },
            ),
            pad(
                "3",
                6.0,
                PadShape::Custom {
                    polygons: vec![Polygon::simple(wedge.clone())],
                },
            ),
            Pad {
                drill: Some(slot),
                layer_overrides: vec![(Layer::Copper(1), small)],
                ..pad("4", 9.0, PadShape::Oval)
            },
            pad("4", 12.0, PadShape::Rect),
        ],
        graphics: vec![
            Graphic {
                component,
                ..Graphic::new(
                    Layer::Silkscreen(Side::Top),
                    Shape::Rect {
                        min: at(-1.0, -1.0),
                        max: at(13.0, 3.0),
                        corner_radius: mm(0.2),
                    },
                    Stroke::default(),
                )
            },
            Graphic {
                component,
                ..Graphic::new(
                    Layer::Silkscreen(Side::Top),
                    Shape::Arc {
                        center: Point::ZERO,
                        radius: mm(1.0),
                        start_angle: 20.0,
                        sweep: 100.0,
                    },
                    Stroke::default(),
                )
            },
        ],
        zones: vec![Zone {
            component,
            ..Zone::new(Layer::Copper(2), wedge)
        }],
        vias: vec![Via {
            component,
            ..Via::new(at(1.0, 1.0), mm(0.6), mm(0.3))
        }],
        holes: vec![Hole {
            component,
            position: at(5.0, 5.0),
            drill: slot,
            ..Hole::default()
        }],
        ..Board::new(6)
    }
}

#[test]
fn a_part_is_compared_with_its_library() {
    // PV-PRJ-9.1, PV-PRJ-9.2, PV-BOARD-12.2
    let library = footprint();
    let mut board = Board::new(6);
    let part = board.place_footprint(&library, at(40.0, 30.0), 37.0, Side::Bottom);
    let compare = |board: &Board| {
        let placed = board.footprint_of(part).unwrap();
        compare_footprints(&library, &placed, mm(0.001))
    };
    assert_eq!(compare(&board), []);

    let mut moved = board.clone();
    moved.pads[2].position.x += mm(0.01);
    let changes = compare(&moved);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].pad.as_deref(), Some("3"));
    assert_eq!(changes[0].left, Some(Owner::Pad(2)));
    assert_eq!(changes[0].right, Some(Owner::Pad(2)));

    // One of two pads with a number is gone, and it is that one.
    let mut less = board.clone();
    less.pads.remove(3);
    let changes = compare(&less);
    assert_eq!(changes.len(), 1);
    assert_eq!(
        (changes[0].left, changes[0].right),
        (Some(Owner::Pad(3)), None)
    );

    let mut other = board;
    other.graphics[1].stroke.width += 1;
    other.holes[0].drill.plated = false;
    let changed: Vec<_> = compare(&other).iter().map(|c| (c.left, c.right)).collect();
    let (arc, hole) = (Owner::Graphic(1), Owner::Hole(0));
    let expected = [
        (Some(arc), None),
        (Some(hole), None),
        (None, Some(arc)),
        (None, Some(hole)),
    ];
    assert_eq!(changed, expected);
}

#[test]
fn paste_ratios_compare_by_the_opening_on_both_axes() {
    // PV-PRJ-9.2
    for paste in [[true, false], [false, true]] {
        let mut a = Board::new(2);
        a.pads.push(Pad {
            shape: PadShape::Rect,
            size: Size::new(mm(2.0), mm(1.0)),
            paste,
            paste_margin_ratio: Some(-0.1),
            ..Pad::default()
        });
        let mut b = a.clone();
        b.pads[0].paste_margin_ratio = Some(-0.05);
        assert_eq!(compare_footprints(&a, &b, 1000).len(), 1);
        b.pads[0].paste_margin_ratio = None;
        // A library can leave the paste setting to the board.
        assert_eq!(compare_footprints(&a, &b, 1000), []);
        // The same shrink on X, but twice the shrink on Y.
        b.pads[0].paste_margin = Some(-mm(0.2));
        assert_eq!(compare_footprints(&a, &b, 1000).len(), 1);
        // On a square pad the distance and the ratio agree on both axes.
        a.pads[0].paste_margin = Some(0);
        a.pads[0].size.height = mm(2.0);
        b.pads[0].size = a.pads[0].size;
        assert_eq!(compare_footprints(&a, &b, 1000), []);
    }
}

#[test]
fn missing_via_lands_match_only_on_the_same_copper_layer() {
    // PV-PRJ-9.2
    let mut a = Board::new(4);
    let mut via = Via::new(Point::ZERO, mm(0.6), mm(0.3));
    via.layer_diameters = vec![(Layer::Copper(1), 0), (Layer::TOP_COPPER, mm(0.7))];
    a.vias.push(via);
    let mut b = a.clone();
    b.vias[0].layer_diameters.reverse();
    b.vias[0].layer_diameters[1].1 = mm(0.3);
    assert_eq!(compare_footprints(&a, &b, 1000), []);
    b.vias[0].layer_diameters[1].0 = Layer::Copper(2);
    let changed = compare_footprints(&a, &b, 1000);
    let via = Some(Owner::Via(0));
    let owners: Vec<_> = changed.iter().map(|c| (c.left, c.right)).collect();
    assert_eq!(owners, [(via, None), (None, via)]);
}

#[test]
fn repeated_pad_numbers_pair_equal_pads_before_changed_ones() {
    // PV-PRJ-9.1
    let mut a = footprint();
    for pad in &mut a.pads[3..] {
        pad.number.clear();
    }
    let mut b = a.clone();
    b.pads.reverse();
    b.pads[1].position.x += mm(1.0);
    b.pads[3].number = "7".to_owned();
    let changed = compare_footprints(&a, &b, 1000);
    let pads: Vec<_> = changed
        .iter()
        .map(|c| (c.pad.as_deref(), c.left, c.right))
        .collect();
    assert_eq!(
        pads,
        [
            (Some("2"), Some(Owner::Pad(1)), None),
            (Some(""), Some(Owner::Pad(3)), Some(Owner::Pad(1))),
            (Some("7"), None, Some(Owner::Pad(3))),
        ]
    );
}

#[test]
fn lines_across_the_whole_range_of_coordinates_are_compared() {
    // PV-PRJ-9.2
    let far = Point::new(i64::MAX / 2 + 9, 0);
    let line = |y| {
        let ends = [Point::new(-far.x, y), Point::new(far.x, y)];
        let mut footprint = Board::default();
        footprint.graphics.push(Graphic::new(
            Layer::Silkscreen(Side::Top),
            Shape::Line {
                start: ends[0],
                end: ends[1],
            },
            Stroke::default(),
        ));
        footprint
    };
    assert_eq!(compare_footprints(&line(0), &line(0), 1000), []);
    assert_eq!(compare_footprints(&line(0), &line(mm(1.0)), 1000).len(), 2);
}

#[test]
fn how_an_outline_is_written_does_not_matter() {
    // PV-PRJ-9.2
    let library = footprint();
    let mut same = library.clone();
    same.pads.reverse();
    same.pads[2].shape = PadShape::Custom {
        // From another corner and the other way round.
        polygons: vec![Polygon::simple(Contour::from_points(&[
            at(0.0, 1.0),
            at(2.0, 0.0),
            at(0.0, 0.0),
        ]))],
    };
    same.pads[1].drill.as_mut().unwrap().slot_rotation = 180.0;
    // A board has its rule where the library says nothing.
    same.pads[0].mask_margin = Some(mm(0.05));
    assert_eq!(compare_footprints(&library, &same, 1000), []);
    let mut library = library;
    library.pads[4].mask_margin = Some(0);
    assert_eq!(compare_footprints(&library, &same, 1000).len(), 1);
}
