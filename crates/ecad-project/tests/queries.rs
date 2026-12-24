//! What a program asks about a finished analysis (PV-PRJ, PV-NET-5).

use std::collections::BTreeMap;

use ecad_model::board::{Board, Component, Net, Pad, TestPoint, Track};
use ecad_model::geometry::{Point, Text, TextStyle};
use ecad_model::schematic::{
    LabelKind, LabelShape, NetLabel, Pin, SchSymbol, Schematic, Sheet, SheetInstance, SheetSymbol,
    Wire,
};
use ecad_model::{Design, Owner, SourceFormat, Variant, VariantPart};
use ecad_project::{
    ChangedField, DesignIndex, Hit, LabelRef, Mention, PinRef, Project, compare, label_links,
    label_targets,
};

/// A fitted part with a part number, or none when it is empty.
fn part(designator: &str, value: &str, footprint: &str, number: &str) -> Component {
    let mut properties = BTreeMap::new();
    if !number.is_empty() {
        properties.insert("MPN".to_owned(), number.to_owned());
    }
    Component {
        designator: designator.into(),
        value: value.into(),
        footprint: footprint.into(),
        properties,
        ..Component::default()
    }
}

fn nets(names: &[&str]) -> Vec<Net> {
    names
        .iter()
        .map(|name| Net {
            name: (*name).into(),
            class: None,
        })
        .collect()
}

fn pad(component: usize, number: &str, net: Option<usize>) -> Pad {
    Pad {
        component: Some(component),
        number: number.into(),
        net,
        ..Pad::default()
    }
}

fn design(board: Board) -> Design {
    let mut design = Design::new(SourceFormat::KiCad, "a.kicad_pcb");
    design.board = Some(board);
    design
}

fn analyze(board: Board) -> Project {
    Project::analyze(&design(board), None)
}

#[test]
fn different_part_numbers_are_different_lines_of_the_bom() {
    // PV-PRJ-3.2
    let project = analyze(Board {
        components: vec![
            part("C1", "100n", "C_0603", "A-16V"),
            part("C2", "100n", "C_0603", "B-50V"),
            part("C3", "100n", "Capacitor_SMD:C_0603", "A-16V"),
            part("C4", "100n", "C_0603", ""),
            part("C5", "100n", "C_0603", " "),
        ],
        ..Board::default()
    });
    let lines: Vec<_> = project
        .bom
        .iter()
        .map(|b| b.designators.join(" "))
        .collect();
    assert_eq!(lines, ["C1 C3", "C2", "C4 C5"]);
}

#[test]
fn board_nets_without_pins_have_a_row() {
    // PV-PRJ-4.2
    let project = analyze(Board {
        nets: nets(&["Z", "GND", "SHIELD", ""]),
        components: vec![part("R1", "", "", "")],
        pads: vec![pad(0, "1", Some(1)), pad(0, "2", Some(0))],
        ..Board::default()
    });
    let rows = project.net_rows();
    let names: Vec<_> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["GND", "SHIELD", "Z"]);
    assert_eq!(rows[1].board_names, ["SHIELD"]);
    assert_eq!((rows[1].pins.len(), &rows[1].schematic_name), (0, &None));
}

#[test]
fn a_bom_line_leads_to_its_own_parts() {
    // PV-PRJ-3.2, 3.4: the parts of a line, also when they share a designator with parts of another.
    let project = analyze(Board {
        components: vec![
            part("R?", "1k", "R_0603", "A"),
            part("R?", "2k", "R_0603", "B"),
            part("R1", "2k", "R_0603", "B"),
        ],
        ..Board::default()
    });
    let lines: Vec<_> = project
        .bom
        .iter()
        .map(|b| (b.part_number.as_deref(), b.quantity, b.components.clone()))
        .collect();
    assert_eq!(lines, [(Some("B"), 2, vec![0, 2]), (Some("A"), 1, vec![1])]);
    for line in &project.bom {
        for &i in &line.components {
            assert_eq!(project.components[i].value, line.value);
        }
    }
}

#[test]
fn a_part_answers_for_its_order_data_with_the_variant_applied() {
    // PV-PRJ-1.7
    let mut design = design(Board {
        components: vec![part("R1", "1k", "", "OLD")],
        ..Board::default()
    });
    let properties = &mut design.board.as_mut().unwrap().components[0].properties;
    properties.insert("MFN".into(), "Maker".into());
    properties.insert("ki_description".into(), "Resistor".into());
    design.variants = vec![Variant {
        parts: BTreeMap::from([(
            "R1".into(),
            VariantPart {
                fields: BTreeMap::from([("MPN".into(), "NEW".into())]),
                ..VariantPart::default()
            },
        )]),
        ..Variant::new("Pilot")
    }];
    let base = Project::analyze(&design, None);
    let pilot = Project::analyze(&design, Some("pilot"));
    assert_eq!(base.components[0].part_number(), Some("OLD"));
    assert_eq!(pilot.components[0].part_number(), Some("NEW"));
    assert_eq!(pilot.bom[0].part_number.as_deref(), Some("NEW"));
    assert_eq!(pilot.components[0].manufacturer(), Some("Maker"));
    assert_eq!(pilot.components[0].description(), Some("Resistor"));
}

fn at(x: i64, y: i64) -> Point {
    Point::new(x * 1_000_000, y * 1_000_000)
}

fn label(kind: LabelKind, name: &str, position: Point) -> NetLabel {
    NetLabel {
        kind,
        shape: LabelShape::None,
        text: Text {
            text: name.into(),
            position,
            rotation: 0.0,
            style: TextStyle::default(),
            visible: true,
        },
        graphics: vec![],
        length: None,
        parameters: BTreeMap::new(),
    }
}

fn symbol(designator: &str, pins: &[(&str, Point)]) -> SchSymbol {
    SchSymbol {
        designator: designator.into(),
        pins: pins
            .iter()
            .map(|(number, position)| Pin {
                number: (*number).into(),
                position: *position,
                ..Pin::default()
            })
            .collect(),
        ..SchSymbol::default()
    }
}

fn wire(a: Point, b: Point) -> Wire {
    Wire {
        points: vec![a, b],
        ..Wire::default()
    }
}

/// Two sheets with `R1` to `R3` and a board: `R1.2` and `R2.1` are wired without a label, `R1.1` is on the global
/// net `VCC`, and `R3.1` is wired to nothing. The sheet symbol opens the second sheet with another unit of `R2`.
fn linked() -> Design {
    let mut design = design(Board {
        nets: nets(&["Net-(R2-Pad1)", "VCC", "R3_NC", "SHIELD"]),
        components: vec![
            part("R1", "", "", ""),
            part("R2", "", "", ""),
            part("R3", "", "", ""),
            part("R1", "", "", ""),
            Component {
                board_only: true,
                ..part("LOGO", "", "", "")
            },
        ],
        pads: vec![
            pad(0, "1", Some(1)),
            pad(0, "2", Some(0)),
            pad(1, "1", Some(0)),
            pad(2, "1", Some(2)),
            pad(0, "1", None),
            pad(3, "1", Some(1)),
        ],
        ..Board::default()
    });
    let main = Sheet {
        file_name: "a.kicad_sch".into(),
        symbols: vec![
            symbol("#PWR1", &[("1", at(50, 0))]),
            symbol("R1", &[("1", at(0, 0)), ("2", at(10, 0))]),
            symbol("R2", &[("1", at(20, 0))]),
            symbol("R3", &[("1", at(30, 0))]),
        ],
        wires: vec![wire(at(10, 0), at(20, 0))],
        labels: vec![label(LabelKind::Global, "VCC", at(0, 0))],
        sheet_symbols: vec![SheetSymbol {
            file_name: "b.kicad_sch".into(),
            name: "b".into(),
            ..SheetSymbol::default()
        }],
        ..Sheet::default()
    };
    let other = Sheet {
        file_name: "b.kicad_sch".into(),
        symbols: vec![SchSymbol {
            unit: 2,
            ..symbol("R2", &[("3", at(0, 0))])
        }],
        ..Sheet::default()
    };
    design.schematic = Some(Schematic {
        sheets: vec![main, other],
        ..Schematic::default()
    });
    design.ensure_instances();
    design
}

#[test]
fn a_pin_row_leads_to_its_part_pins_and_pads() {
    // PV-PRJ-4.4
    let design = linked();
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    let r1 = index.component("R1").unwrap();
    let pin = |symbol, pin| PinRef {
        instance: 0,
        symbol,
        pin,
    };
    let one = project.pin(r1, "1").unwrap();
    // The pad without a net is a pad of the pin too.
    assert_eq!(
        (&one.symbol_pins, &one.pads),
        (&vec![pin(1, 0)], &vec![0, 4])
    );
    assert_eq!(project.pin(r1, "2").unwrap().symbol_pins, [pin(1, 1)]);
    assert_eq!(project.pin(r1, "9"), None);

    // The second `R1` of the board is a part of its own.
    let second = index.component_of_placement(3).unwrap();
    assert_ne!(second, r1);
    let pins = project.pins_of(second);
    assert_eq!(pins.len(), 1);
    assert_eq!((pins[0].component, &pins[0].pads), (Some(second), &vec![5]));

    // Every row is found by its part, and both units of `R2` belong to one.
    let found: usize = (0..project.components.len())
        .map(|i| project.pins_of(i).len())
        .sum();
    assert_eq!(found, project.pins.len());
    assert_eq!(project.pins_of(index.component("R2").unwrap()).len(), 2);
    assert_eq!(project.pins_of(project.components.len()), []);
}

#[test]
fn a_pin_on_two_nets_keeps_its_pads_apart() {
    // PV-PRJ-4.4
    let project = analyze(Board {
        nets: nets(&["A", "B"]),
        components: vec![part("U1", "", "", "")],
        pads: vec![
            pad(0, "1", Some(1)),
            pad(0, "1", Some(0)),
            pad(0, "1", None),
            pad(0, "1", Some(1)),
        ],
        ..Board::default()
    });
    let rows: Vec<_> = project
        .pins_of(0)
        .iter()
        .map(|p| (p.board_net.as_deref(), p.pads.clone()))
        .collect();
    assert_eq!(rows, [(Some("A"), vec![1, 2]), (Some("B"), vec![0, 3])]);
}

#[test]
fn pins_come_from_test_points_where_no_pad_has_them() {
    // PV-PRJ-4.2, 4.5
    let point = |designator: &str, pin: &str, net| TestPoint {
        designator: designator.into(),
        pin: pin.into(),
        net,
        position: Point::default(),
        side: None,
    };
    let project = analyze(Board {
        nets: nets(&["GND", "SDA", "LOOP"]),
        components: vec![part("U2", "", "", "")],
        pads: vec![pad(0, "1", Some(0))],
        test_points: vec![
            point("U10", "2", Some(1)),
            point("U2", "2", Some(1)),
            point("U2", "2", Some(1)),
            point("U2", "1", Some(1)),
            point("U3", "7", None),
            point("", "1", Some(1)),
            point("U3", "", Some(1)),
        ],
        ..Board::default()
    });
    let pins: Vec<_> = project
        .pins
        .iter()
        .map(|p| {
            let net = p.board_net.as_deref().unwrap_or("-");
            (format!("{}.{} {net}", p.designator, p.number), p.component)
        })
        .collect();
    assert_eq!(
        pins,
        [
            ("U2.1 GND".to_owned(), Some(0)),
            ("U2.2 SDA".to_owned(), Some(0)),
            ("U3.7 -".to_owned(), None),
            ("U10.2 SDA".to_owned(), None),
        ]
    );
    let rows = project.net_rows();
    let nets: Vec<_> = rows
        .iter()
        .map(|r| (r.name.as_str(), r.pins.len()))
        .collect();
    assert_eq!(nets, [("GND", 1), ("LOOP", 0), ("SDA", 2)]);
}

#[test]
fn the_net_check_sees_pins_of_test_points() {
    // PV-PRJ-5.4
    let mut design = linked();
    let point = |designator: &str, pin: &str, net| TestPoint {
        designator: designator.into(),
        pin: pin.into(),
        net: Some(net),
        position: Point::default(),
        side: None,
    };
    // One drawn wire joins these two pins.
    design.board = Some(Board {
        nets: nets(&["A", "B"]),
        test_points: vec![point("R1", "2", 0), point("R2", "1", 1)],
        ..Board::default()
    });
    let project = Project::analyze(&design, None);
    let found = project.checks.iter().filter(|c| c.code == "NET_MISMATCH");
    assert_eq!(
        found.map(|c| c.message.as_str()).collect::<Vec<_>>(),
        ["Schematic net Net-(R1-Pad2) is split on the board between A, B."]
    );
}

#[test]
fn a_schematic_net_and_a_board_net_of_one_name_without_common_pins_are_one_row() {
    // PV-PRJ-4.2
    let mut design = linked();
    design.board = Some(Board {
        nets: nets(&["VCC"]),
        ..Board::default()
    });
    let rows = Project::analyze(&design, None).net_rows();
    let vcc: Vec<_> = rows.iter().filter(|r| r.name == "VCC").collect();
    assert_eq!(vcc.len(), 1);
    assert_eq!(vcc[0].board_names, ["VCC"]);
    assert_eq!(vcc[0].schematic_name.as_deref(), Some("VCC"));
}

#[test]
fn the_index_links_what_is_drawn_to_parts_and_nets() {
    // PV-PRJ-7.1, 7.2, 7.3
    let design = linked();
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    let wired = "Net-(R1-Pad2)";
    let pin = |symbol, pin| PinRef {
        instance: 0,
        symbol,
        pin,
    };

    assert_eq!(index.net_of_pin(pin(2, 0)), Some(wired));
    assert_eq!(index.net_of_wire(0, 0), Some(wired));
    assert_eq!(
        index.net_of_label(0, LabelRef::Label { label: 0 }),
        Some("VCC")
    );
    assert_eq!(index.net_of_pin(pin(3, 0)), None, "nothing is connected");

    // The board calls the wired net otherwise. An isolated pin does not rename the net of its pad.
    assert_eq!(index.shown_net(0), Some(wired));
    assert_eq!(index.shown_net(2), Some("R3_NC"));
    assert_eq!(index.shown_net(3), Some("SHIELD"));
    assert_eq!(index.shown_net(9), None);
    for name in [wired, "Net-(R2-Pad1)"] {
        assert_eq!(index.board_nets(name), [0]);
        assert_eq!(
            index.schematic_net(name).map(|i| &project.nets[i].name[..]),
            Some(wired)
        );
    }
    assert_eq!(index.board_nets("SHIELD"), [3]);
    assert_eq!(index.schematic_net("SHIELD"), None);
    assert_eq!(index.pads_of_net(0), [1, 2]);
    assert_eq!(index.net_rows().to_vec(), project.net_rows());

    // All places of a designator are found, artwork too; a supply symbol is no part.
    assert_eq!(index.placements("R1"), [0, 3]);
    assert_eq!(index.placements("LOGO"), [4]);
    assert_eq!(index.component_of_placement(4), None);
    assert_eq!(index.component_of_symbol(0, 1), index.component("R1"));
    assert_eq!(index.component_of_symbol(0, 0), None);
    assert_eq!(index.sheets_of(&project, "R2"), [0, 1]);
}

#[test]
fn a_click_selects_a_part_or_a_net_in_every_view() {
    // PV-PRJ-7.5
    let mut design = linked();
    let board = design.board.as_mut().unwrap();
    let line = ecad_model::geometry::Shape::Line {
        start: Point::ZERO,
        end: Point::from_mm(1.0, 0.0),
    };
    let track = |net, component| Track {
        layer: ecad_model::Layer::TOP_COPPER,
        width: 1,
        shape: line.clone(),
        net: Some(net),
        component,
    };
    board.tracks = vec![track(0, None), track(3, Some(0))];
    let loose = Pad {
        net: Some(3),
        ..Pad::default()
    };
    board.pads.push(loose);
    let loose = Owner::Pad(board.pads.len() - 1);
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    let board = design.board.as_ref().unwrap();
    let wired = "Net-(R1-Pad2)";
    let hit = |part, net| Hit { part, net };

    let pad = index.board_hit(board, Owner::Pad(1));
    assert_eq!(pad, hit(Some("R1"), Some(wired)));
    let logo = index.board_hit(board, Owner::Component(4));
    assert_eq!(logo, hit(Some("LOGO"), None), "artwork can be selected");
    // The track of a footprint is copper to whoever clicks it.
    let own = index.board_hit(board, Owner::Track(1));
    assert_eq!(own, hit(None, Some("SHIELD")));
    assert_eq!(index.board_hit(board, Owner::Via(9)), Hit::default());

    let over = [Owner::Track(0), Owner::Component(0)];
    assert_eq!(index.board_pick(board, &over), hit(Some("R1"), None));
    let copper = [loose, Owner::Track(0)];
    assert_eq!(index.board_pick(board, &copper), hit(None, Some(wired)));
    assert_eq!(index.board_pick(board, &[loose]), Hit::default());

    let on_sheet = |owner| index.sheet_hit(&project, 0, owner);
    let pin = Owner::Pin { symbol: 2, pin: 0 };
    assert_eq!(on_sheet(pin), hit(Some("R2"), Some(wired)));
    assert_eq!(on_sheet(Owner::Symbol(1)), hit(Some("R1"), None));
    assert_eq!(on_sheet(Owner::Symbol(0)), Hit::default(), "a supply");
    assert_eq!(on_sheet(Owner::Label(0)), hit(None, Some("VCC")));

    let names = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
    let placed = index.board_owners(&names(&["R1", "R99"]));
    assert_eq!(placed, [0, 3].map(Owner::Component).into());
    // The board's name of a net finds the wires of the schematic too.
    let lit = index.sheet_owners(&project, 0, &names(&["R1"]), &names(&["Net-(R2-Pad1)"]));
    assert!(lit.contains(&Owner::Symbol(1)) && !lit.contains(&Owner::Symbol(2)));
    assert!(lit.contains(&pin) && lit.contains(&Owner::Wire(0)));
    let elsewhere = index.sheet_owners(&project, 7, &names(&["R1"]), &names(&[wired]));
    assert!(elsewhere.is_empty());
}

#[test]
fn a_board_net_of_two_schematic_nets_has_one_name_and_belongs_to_both() {
    // PV-PRJ-7.2
    let mut design = linked();
    let board = design.board.as_mut().unwrap();
    board.pads[0].net = Some(0);
    let index = DesignIndex::new(&design, &Project::analyze(&design, None));
    let shown = index.shown_net(0).unwrap().to_owned();
    assert_eq!(shown, "Net-(R1-Pad2)");
    assert_eq!(index.board_nets(&shown), [0]);
    assert_eq!(index.board_nets("VCC"), [0, 1]);
}

/// What the text names, one after the other, as `text = meaning`.
fn mentions(index: &DesignIndex, text: &str) -> Vec<(String, Mention)> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some((range, mention)) = index.next_mention(rest) {
        found.push((rest[range.clone()].to_owned(), mention));
        rest = &rest[range.end..];
    }
    found
}

#[test]
fn texts_name_parts_pins_and_nets() {
    // PV-PRJ-7.4
    let names = ["C1", "C10", "L7", "L8", "U1", "R?", "\u{b5}C1"];
    let design = design(Board {
        nets: nets(&["/main/SDA", "SDA", "+3V3", "U1.9"]),
        components: names.iter().map(|d| part(d, "", "", "")).collect(),
        pads: vec![
            pad(4, "5", Some(0)),
            pad(4, "9", Some(1)),
            pad(4, "A1", None),
        ],
        ..Board::default()
    });
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    let part = |name: &str| Mention::Part(index.component(name).unwrap());
    let pin = |n: &str| Mention::Pin(index.component("U1").unwrap(), n.into());
    let net = |name: &str| Mention::Net(name.into());
    let check = |text: &str, expected: &[(&str, Mention)]| {
        let expected: Vec<_> = expected
            .iter()
            .map(|(t, m)| ((*t).to_owned(), m.clone()))
            .collect();
        assert_eq!(mentions(&index, text), expected, "{text}");
    };
    check("L7/L8", &[("L7", part("L7")), ("L8", part("L8"))]);
    check("C10, C100 and xC1", &[("C10", part("C10"))]);
    check("Move U1.", &[("U1", part("U1"))]);
    check(
        "U1 pin 5, U1 PAD A1",
        &[("U1 pin 5", pin("5")), ("U1 PAD A1", pin("A1"))],
    );
    check("U1.5/U1:5", &[("U1.5", pin("5")), ("U1:5", pin("5"))]);
    check("U1 pin 55 is not there", &[("U1", part("U1"))]);
    // The longest name wins: this one is a net.
    check("U1.9", &[("U1.9", net("U1.9"))]);
    check(
        "on /main/SDA and +3V3.",
        &[("/main/SDA", net("/main/SDA")), ("+3V3", net("+3V3"))],
    );
    check("\u{b5}C1 \u{2126}", &[("\u{b5}C1", part("\u{b5}C1"))]);
    check("R? \u{1f600} sda", &[]);
    assert_eq!(DesignIndex::default().next_mention("U1"), None);
}

#[test]
fn a_label_leads_to_its_sheet_entry_by_the_rule_of_the_source() {
    // PV-NET-5.1
    let mut design = Design::new(SourceFormat::Altium, "a.PrjPcb");
    let parent = Sheet {
        sheet_symbols: vec![SheetSymbol {
            pins: vec![label(LabelKind::SheetPin, "sda", at(0, 0))],
            ..SheetSymbol::default()
        }],
        ..Sheet::default()
    };
    let child = Sheet {
        labels: vec![label(LabelKind::Hierarchical, "SDA", at(0, 0))],
        ..Sheet::default()
    };
    design.schematic = Some(Schematic {
        sheets: vec![parent, child],
        instances: vec![
            SheetInstance::default(),
            SheetInstance {
                sheet: 1,
                parent: Some(0),
                symbol: Some(0),
                ..SheetInstance::default()
            },
        ],
        ..Schematic::default()
    });
    let port = LabelRef::Label { label: 0 };
    let entry = LabelRef::SheetPin { sheet: 0, pin: 0 };
    assert_eq!(label_links(&design, 1, port), [(0, entry)]);
    assert_eq!(label_links(&design, 0, entry), [(1, port)]);
    let schematic = design.schematic.as_ref().unwrap();
    assert_eq!(label_targets(schematic, 1, port), []);
    assert_eq!(label_links(&Design::default(), 0, port), []);
}

#[test]
fn parts_of_two_designs_are_compared_by_designator() {
    // PV-PRJ-8.1
    let left = analyze(Board {
        components: vec![
            part("R10", "1k", "lib:R_0603", "A"),
            part("R2", "1k", "R_0603", "A"),
            part("R3", "1k", "R_0603", ""),
        ],
        ..Board::default()
    });
    let mut r2 = part("R2", "2k", "R_0805", "B");
    r2.do_not_populate = true;
    let right = analyze(Board {
        components: vec![part("R4", "", "", ""), r2, part("R10", "1k", "R_0603", "A")],
        ..Board::default()
    });
    let changes = compare(&left, &right);
    let rows: Vec<_> = changes
        .iter()
        .map(|c| (c.designator.as_str(), c.left, c.right, c.fields.as_slice()))
        .collect();
    let all = [
        ChangedField::Value,
        ChangedField::Footprint,
        ChangedField::PartNumber,
        ChangedField::Fitted,
    ];
    let expected: [(&str, _, _, &[_]); 4] = [
        ("R2", Some(0), Some(0), &all),
        ("R3", Some(1), None, &[]),
        ("R4", None, Some(1), &[]),
        ("R10", Some(2), Some(2), &[]),
    ];
    assert_eq!(rows, expected);
    assert_eq!(
        all.map(ChangedField::as_str),
        ["value", "footprint", "part-number", "fitted"]
    );
}

#[test]
fn parts_that_share_a_designator_are_compared_with_their_equals_first() {
    // PV-PRJ-8.2
    let board = |values: &[&str]| {
        analyze(Board {
            components: values.iter().map(|v| part("R1", v, "", "")).collect(),
            ..Board::default()
        })
    };
    let pairs = |left: &[&str], right: &[&str]| {
        let (left, right) = (board(left), board(right));
        let value = |p: &Project, i: Option<usize>| i.map(|i| p.components[i].value.clone());
        let mut pairs: Vec<_> = compare(&left, &right)
            .into_iter()
            .map(|c| {
                let sides = [value(&left, c.left), value(&right, c.right)];
                sides.map(|v| v.unwrap_or("-".into())).join(" ")
            })
            .collect();
        pairs.sort();
        pairs
    };
    assert_eq!(
        pairs(&["1k", "2k", "3k"], &["3k", "1k"]),
        ["1k 1k", "2k -", "3k 3k"]
    );
    assert_eq!(
        pairs(&["1k", "2k"], &["2k", "4k", "5k"]),
        ["- 5k", "1k 4k", "2k 2k"]
    );
}
