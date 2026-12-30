//! Lookups by the names that people and tools use, and the views over measured lengths.
use std::collections::BTreeMap;

use ecad_model::board::{Board, Component, DiffPair, Net, Pad, PinRef, ValueSource, XSignal};
use ecad_model::layer::{LayerInfo, StackEntry};
use ecad_model::length::{NetLengths, Row, RowKind, SkipReason, rows};
use ecad_model::schematic::{Pin, SchSymbol, Schematic, Sheet, UnitBody};
use ecad_model::{Layer, Point, Side};
#[cfg(feature = "serde")]
use ecad_model::{
    board::{Jumper, TestPoint},
    geometry::Color,
};

fn layer(layer: Layer, name: &str) -> LayerInfo {
    LayerInfo::new(layer, name)
}

#[test]
fn a_layer_is_found_by_any_of_its_names_when_the_board_has_it() {
    // PV-BOARD-1.7
    let mut board = Board {
        copper_layer_count: 2,
        layers: vec![
            layer(Layer::TOP_COPPER, "Signal"),
            layer(Layer::BOTTOM_COPPER, "signal"),
            layer(Layer::Mechanical(1), "Assembly"),
        ],
        ..Board::default()
    };
    for name in ["Signal", "SIGNAL", "top_copper", "F.Cu", "f.cu", " top "] {
        assert_eq!(board.layer_named(name), Some(Layer::TOP_COPPER), "{name}");
    }
    assert_eq!(board.layer_named("signal"), Some(Layer::BOTTOM_COPPER));
    assert_eq!(board.layer_named("assembly"), Some(Layer::Mechanical(1)));
    assert_eq!(board.copper_layer_named("Assembly"), None);
    assert_eq!(board.layer_named("drill"), Some(Layer::Drill));

    // Two layers of copper have none between them, and nothing is drawn on the silkscreen.
    for name in ["In1.Cu", "inner1_copper", "F.SilkS", "keep_out", "GND", ""] {
        assert_eq!(board.layer_named(name), None, "{name}");
    }
    board.copper_layer_count = 4;
    assert_eq!(board.layer_named("In1.Cu"), Some(Layer::Copper(1)));

    // Openings of pads make a mask layer without an entry in the table.
    assert_eq!(board.layer_named("gts"), None);
    board.pads = vec![Pad {
        mask: [true, false],
        paste: [false; 2],
        ..Pad::default()
    }];
    assert_eq!(board.layer_named("gts"), Some(Layer::SolderMask(Side::Top)));
    assert_eq!(board.layer_named("gbs"), None);
}

#[test]
fn the_name_of_a_layer_leads_back_to_it() {
    // PV-BOARD-1.7
    let board = Board {
        copper_layer_count: 4,
        layers: vec![
            layer(Layer::TOP_COPPER, "Signal"),
            layer(Layer::Copper(2), ""),
        ],
        stackup: vec![StackEntry {
            layer: Some(Layer::Copper(1)),
            name: "GND plane".into(),
            ..StackEntry::default()
        }],
        ..Board::default()
    };
    let names: Vec<_> = board
        .copper_layers()
        .into_iter()
        .map(|l| board.layer_name(l))
        .collect();
    assert_eq!(
        names,
        ["Signal", "GND plane", "inner2_copper", "bottom_copper"]
    );
    for layer in board.copper_layers() {
        assert_eq!(board.layer_named(&board.layer_name(layer)), Some(layer));
    }
}

fn pad(component: usize, number: &str, net: Option<usize>, x: f64) -> Pad {
    Pad {
        component: Some(component),
        number: number.into(),
        net,
        position: Point::from_mm(x, 0.0),
        ..Pad::default()
    }
}

fn parts(names: &[&str]) -> Vec<Component> {
    let part = |name: &&str| Component {
        designator: (*name).into(),
        ..Component::default()
    };
    names.iter().map(part).collect()
}

#[test]
fn all_pads_of_one_number_are_found() {
    // PV-BOARD-5.10
    let board = Board {
        components: parts(&["J1", "J2"]),
        pads: vec![
            pad(0, "S", None, 0.0),
            pad(1, "S", None, 1.0),
            pad(0, "S", Some(0), 2.0),
            pad(0, "1", None, 3.0),
        ],
        ..Board::default()
    };
    assert_eq!(board.pads_named(0, "S").collect::<Vec<_>>(), [0, 2]);
    assert_eq!(board.pads_named(1, "1").count(), 0);
}

#[test]
fn each_signal_has_its_own_length() {
    // PV-LEN-4.4
    let net = |name: &str| Net {
        class: Some("Fast".into()),
        ..Net::new(name)
    };
    let signal = |name: &str, pins: &[(&str, &str)]| XSignal {
        name: name.into(),
        pins: pins
            .iter()
            .map(|(d, p)| PinRef {
                designator: (*d).into(),
                pad: (*p).into(),
            })
            .collect(),
        classes: Vec::new(),
    };
    let mut board = Board {
        copper_layer_count: 2,
        nets: vec![net("A"), net("B")],
        components: parts(&["U1", "U2"]),
        pads: vec![
            pad(0, "1", Some(0), 0.0),
            pad(1, "1", Some(0), 5.0),
            pad(0, "2", Some(1), 0.0),
            pad(1, "2", Some(1), 5.0),
        ],
        xsignals: vec![
            signal("first", &[("U1", "1"), ("U2", "1")]),
            signal("stub", &[("U1", "1")]),
            signal("last", &[("U1", "2"), ("U2", "2")]),
        ],
        diff_pairs: vec![DiffPair {
            name: "D".into(),
            positive: 0,
            negative: 1,
            classes: Vec::new(),
            source: ValueSource::File,
        }],
        ..Board::default()
    };
    board.update_lengths();
    let signals: Vec<_> = rows(&board, RowKind::Signals)
        .map(|row| match row {
            Row::Signal(signal, length) => (signal.name.as_str(), length.name.as_str()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(signals, [("first", "first"), ("last", "last")]);

    // Nothing is routed: two rows of open pads, and a pair without a segment.
    let paths: Vec<_> = rows(&board, RowKind::Paths).collect();
    assert!(matches!(paths[..], [Row::Unrouted(..), Row::Unrouted(..)]));
    assert_eq!(paths[1].nets(&board), [1]);
    assert!(paths[0].references(|r| r == "U2"));
    assert!(paths[0].matches(&board, "fast") && !paths[0].matches(&board, "u3"));
    let pair = rows(&board, RowKind::Pairs).next().unwrap();
    assert!(matches!(pair, Row::Pair(_, None)));
    assert_eq!(pair.nets(&board), [0, 1]);
    // It has no ends, and is still about the parts on its nets.
    assert!(!pair.references(|r| r == "U1"));
    assert!(pair.touches(&board, |r| r == "U1") && !pair.touches(&board, |r| r == "U3"));
    assert!(paths[0].touches(&board, |r| r == "U2") && !paths[0].touches(&board, |r| r == "U3"));
    board.lengths.nets[1].skipped = Some(SkipReason::Power);
    let skipped = rows(&board, RowKind::Paths).last().unwrap();
    assert!(matches!(skipped, Row::Skipped(_)));
    assert!(skipped.touches(&board, |r| r == "U1") && !skipped.touches(&board, |r| r == "U3"));
    for kind in [RowKind::Paths, RowKind::Pairs, RowKind::Signals] {
        for row in rows(&board, kind) {
            let ids = row.nets(&board);
            for id in 0..=board.nets.len() {
                assert_eq!(row.any_net(&board, |n| n == id), ids.contains(&id));
            }
        }
    }
}

#[test]
fn a_net_says_whether_stubs_were_looked_for() {
    // PV-LEN-1.10
    let net = |pad_count, skipped| NetLengths {
        pad_count,
        skipped,
        ..NetLengths::default()
    };
    assert!(net(32, None).stubs_measured());
    assert!(!net(33, None).stubs_measured());
    assert!(!net(2, Some(SkipReason::Power)).stubs_measured());
}

#[test]
fn a_library_symbol_comes_apart_into_its_units() {
    // PV-SCH-3.9
    let pin = |number: &str| Pin {
        number: number.into(),
        ..Pin::default()
    };
    let symbol = SchSymbol {
        lib_id: "Dual".into(),
        unit: 1,
        pins: vec![pin("1")],
        other_units: vec![UnitBody {
            unit: 2,
            graphics: Vec::new(),
            pins: vec![pin("5"), pin("6")],
        }],
        ..SchSymbol::default()
    };
    let expected = |unit, pins| SchSymbol {
        lib_id: "Dual".into(),
        unit,
        pins,
        ..SchSymbol::default()
    };
    let units: Vec<_> = symbol.units().collect();
    assert_eq!(
        units,
        [
            expected(1, vec![pin("1")]),
            expected(2, vec![pin("5"), pin("6")]),
        ]
    );
    assert_eq!(units[0].units().collect::<Vec<_>>(), units[..1]);
}

#[test]
fn a_sheet_title_is_shown_with_its_fields_filled_in() {
    // PV-SCH-1.7
    let title = |fields: &[(&str, &str)]| {
        let fields = fields.iter().map(|(k, v)| ((*k).into(), (*v).into()));
        let mut schematic = Schematic {
            sheets: vec![Sheet {
                name: "main".into(),
                file_name: "boards/main.kicad_sch".into(),
                title_block: fields.collect::<BTreeMap<String, String>>(),
                ..Sheet::default()
            }],
            ..Schematic::default()
        };
        schematic.build_instances();
        schematic.sheet_title(0, "Controller")
    };
    let is = |s: &str| Some(s.to_owned());
    assert_eq!(title(&[("title", "Power")]), is("Power"));
    let kicad = [
        ("PRODUCT", "Motor"),
        ("title", "${PRODUCT} - ${PROJECTNAME} (${FILENAME})"),
    ];
    assert_eq!(title(&kicad), is("Motor - Controller (main.kicad_sch)"));
    let altium = [("title", "=DocTitle"), ("DocTitle", "Supply")];
    assert_eq!(title(&altium), is("Supply"));
    for nothing in [
        "",
        "*",
        " - ",
        "=Nowhere",
        "${NOWHERE}",
        "${TITLE}${TITLE}",
        "=title",
    ] {
        assert_eq!(title(&[("title", nothing)]), None, "{nothing}");
    }
    assert_eq!(title(&[]), None);
}

#[cfg(feature = "serde")]
#[test]
fn jumpers_and_the_look_of_nets_are_saved_and_left_out_when_plain() {
    // PV-JSON-1.5, PV-BOARD-10.4
    let mut design = ecad_model::Design {
        board: Some(Board::default()),
        ..ecad_model::Design::default()
    };
    let plain = serde_json::to_string(&design).unwrap();
    assert!(!plain.contains("jumpers") && !plain.contains("net_display"));
    let board = design.board.as_mut().unwrap();
    board.jumpers = vec![Jumper {
        pads: vec![3, 4],
        drawn: true,
    }];
    board.net_display.colors.insert(2, Color::rgba(1, 2, 3, 4));
    board.net_display.hidden.insert(5);
    let json = serde_json::to_string(&design).unwrap();
    let back: ecad_model::Design = serde_json::from_str(&json).unwrap();
    assert_eq!(back, design);
}

#[cfg(feature = "serde")]
#[test]
fn the_board_file_and_test_points_are_saved_and_older_files_still_read() {
    // PV-JSON-3.2, PV-BOARD-3.5
    let mut design = ecad_model::Design::default();
    let old = serde_json::to_string(&Board::default()).unwrap();
    assert!(!old.contains("test_points"));
    design.board = Some(serde_json::from_str(&old).unwrap());
    assert!(
        !serde_json::to_string(&design)
            .unwrap()
            .contains("board_file")
    );
    design.source.board_file = Some("main.PcbDoc".into());
    design.board.as_mut().unwrap().test_points = vec![TestPoint {
        designator: "U1".into(),
        pin: "3".into(),
        net: Some(0),
        position: Point::from_mm(1.0, 2.0),
        side: Some(Side::Top),
    }];
    let json = serde_json::to_string(&design).unwrap();
    let back: ecad_model::Design = serde_json::from_str(&json).unwrap();
    assert_eq!(back, design);
}

#[test]
fn parts_and_nets_have_a_box_around_their_copper() {
    // PV-BOARD-2.6
    use ecad_model::board::{Component, Pad, Track};
    use ecad_model::geometry::{BBox, Shape, Size, mm};
    let mut b = Board::default();
    let [lone, other] = ["LONE", "OTHER"].map(|n| b.intern_net(n));
    let track = |net, y: f64| Track {
        net: Some(net),
        ..Track::new(
            Layer::TOP_COPPER,
            mm(2.0),
            Shape::Line {
                start: Point::from_mm(0.0, y),
                end: Point::from_mm(10.0, y),
            },
        )
    };
    b.tracks = vec![track(lone, 5.0), track(other, 50.0)];
    b.components = vec![Component {
        position: Point::from_mm(20.0, 20.0),
        ..Component::default()
    }];
    let boxed = |[x0, y0, x1, y1]: [f64; 4]| BBox {
        min: Point::from_mm(x0, y0),
        max: Point::from_mm(x1, y1),
    };
    let of = |b: &Board, parts: &[usize], nets: &[usize]| {
        b.bbox_of(
            &parts.iter().copied().collect(),
            &nets.iter().copied().collect(),
        )
    };
    assert_eq!(of(&b, &[], &[lone]), boxed([-1.0, 4.0, 11.0, 6.0]));
    assert_eq!(of(&b, &[0], &[]), boxed([20.0, 20.0, 20.0, 20.0]));
    assert_eq!(of(&b, &[0], &[lone]), boxed([-1.0, 4.0, 20.0, 20.0]));
    b.pads.push(Pad {
        component: Some(0),
        position: Point::from_mm(22.0, 20.0),
        size: Size::new(mm(2.0), mm(2.0)),
        ..Pad::default()
    });
    assert_eq!(of(&b, &[0], &[]), boxed([20.0, 19.0, 23.0, 21.0]));
    assert!(of(&b, &[7], &[7]).is_empty());
}

#[test]
fn every_use_of_a_sheet_has_a_title_of_its_own() {
    // PV-SCH-2.8
    use ecad_model::schematic::{Schematic, Sheet, SheetInstance};
    let instance = |name: &str, parent| SheetInstance {
        name: name.into(),
        parent,
        ..SheetInstance::default()
    };
    let sheet = Sheet {
        file_name: "io.kicad_sch".into(),
        ..Sheet::default()
    };
    let schematic = Schematic {
        sheets: vec![sheet],
        instances: vec![
            instance("Main", None),
            instance("Left", Some(0)),
            instance("Right", Some(0)),
            instance("Port", Some(1)),
            instance("Port", Some(2)),
            instance("Port", Some(2)),
            instance("", Some(0)),
        ],
        ..Schematic::default()
    };
    assert_eq!(
        schematic.instance_titles(),
        [
            "Main",
            "Left",
            "Right",
            "Main / Left / Port",
            "Main / Right / Port (1)",
            "Main / Right / Port (2)",
            "io.kicad_sch",
        ]
    );
}
