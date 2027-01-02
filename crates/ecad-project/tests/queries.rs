//! What a program asks about a finished analysis (PV-PRJ, PV-NET-5).

use std::collections::BTreeMap;

use ecad_model::board::{Board, Component, Hole, Net, Pad, TestPoint, Track, Via};
use ecad_model::geometry::Point;
use ecad_model::schematic::{
    LabelKind, NetRules, Pin, SchSymbol, Schematic, Sheet, SheetInstance, SheetSymbol,
};
use ecad_model::{Design, Owner, SourceFormat, Variant, VariantPart};
use ecad_project::{
    ChangedField, DesignIndex, Hit, LabelRef, Mention, NetChange, NetRow, PinRef, Project, bom_by,
    compare, compare_designs, compare_matching, label_links, schematic_nets,
};

mod common;
use common::{label, wire};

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
    names.iter().copied().map(Net::new).collect()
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

fn root_pin(symbol: usize, pin: usize) -> PinRef {
    PinRef {
        instance: 0,
        symbol,
        pin,
    }
}

fn index_of(design: &Design) -> DesignIndex {
    DesignIndex::new(design, &Project::analyze(design, None))
}

fn net_row<'a>(index: &'a DesignIndex, name: &str) -> &'a NetRow {
    index
        .net_rows()
        .iter()
        .find(|row| row.name == name)
        .unwrap_or_else(|| panic!("missing net {name}"))
}

#[test]
fn a_pin_row_leads_to_its_part_pins_and_pads() {
    // PV-PRJ-4.4
    let design = linked();
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    let r1 = index.component("R1").unwrap();
    let one = project.pin(r1, "1").unwrap();
    // The pad without a net is a pad of the pin too.
    assert_eq!(one.symbol_pins, [root_pin(1, 0)]);
    assert_eq!(one.pads, [0, 4]);
    assert_eq!(project.pin(r1, "2").unwrap().symbol_pins, [root_pin(1, 1)]);
    assert_eq!(project.pin(r1, "9"), None);

    // The second `R1` of the board is a part of its own.
    let of_placement = |place| {
        let mut parts = project.components.iter();
        parts.position(|c| c.board == Some(place))
    };
    let second = of_placement(3).unwrap();
    assert_eq!(of_placement(4), None, "artwork is no part");
    assert_ne!(second, r1);
    let pins = project.pins_of(second);
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].component, Some(second));
    assert_eq!(pins[0].pads, [5]);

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

fn point(designator: &str, pin: &str, net: Option<usize>) -> TestPoint {
    TestPoint {
        designator: designator.into(),
        pin: pin.into(),
        net,
        position: Point::default(),
        side: None,
    }
}

#[test]
fn pins_come_from_test_points_where_no_pad_has_them() {
    // PV-PRJ-4.2, 4.5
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
fn multiple_test_points_keep_every_net_unless_a_pad_defines_the_pin() {
    // PV-PRJ-4.5: a pad without a net still owns its pin.
    let project = analyze(Board {
        nets: nets(&["A", "B"]),
        components: vec![part("U1", "", "", "")],
        pads: vec![pad(0, "1", None)],
        test_points: vec![
            point("U1", "1", Some(0)),
            point("U1", "2", Some(1)),
            point("U1", "2", Some(0)),
        ],
        ..Board::default()
    });
    let pins: Vec<_> = project
        .pins_of(0)
        .iter()
        .map(|p| (p.number.as_str(), p.board_net.as_deref()))
        .collect();
    assert_eq!(pins, [("1", None), ("2", Some("A")), ("2", Some("B"))]);
}

#[test]
fn the_net_check_sees_pins_of_test_points() {
    // PV-PRJ-5.4
    let mut design = linked();
    // One drawn wire joins these two pins.
    design.board = Some(Board {
        nets: nets(&["A", "B"]),
        test_points: vec![point("R1", "2", Some(0)), point("R2", "1", Some(1))],
        ..Board::default()
    });
    let project = Project::analyze(&design, None);
    let found = project.checks.iter().filter(|c| c.code == "NET_SPLIT");
    assert_eq!(
        found.map(|c| c.message.as_str()).collect::<Vec<_>>(),
        [
            "Schematic net Net-(R1-Pad2) is split on the board between A, B. R1.2 is on A, R2.1 is on B."
        ]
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
fn a_board_only_pad_seen_first_keeps_the_schematic_net_name() {
    // PV-PRJ-4.2: C1 precedes R1 and has no corresponding symbol.
    let mut design = linked();
    design.board = Some(Board {
        nets: nets(&["VCC"]),
        components: vec![part("C1", "", "", "")],
        pads: vec![pad(0, "1", Some(0))],
        ..Board::default()
    });
    let rows = Project::analyze(&design, None).net_rows();
    let row = rows.iter().find(|row| row.name == "VCC").unwrap();
    assert_eq!(row.schematic_name.as_deref(), Some("VCC"));
    assert_eq!(row.designators, ["C1", "R1"]);
    assert_eq!(row.board_names, ["VCC"]);
}

#[test]
fn a_generated_net_cannot_take_another_schematic_nets_name() {
    // PV-PRJ-4.2, 7.2: VCC on the board is now a different net on the schematic.
    let mut design = linked();
    let board = design.board.as_mut().unwrap();
    board.nets[0].name = "VCC".into();
    board.nets[1].name = "PWR".into();
    board.pads[5].net = Some(0);
    let index = index_of(&design);
    let generated = "Net-(R1-Pad2)";
    let row = net_row(&index, generated);
    assert_eq!(row.board_names, ["VCC"]);
    assert_eq!(row.pins.len(), 3);
    assert_eq!(net_row(&index, "VCC").board_names, ["PWR"]);
    assert_eq!(index.board_nets(generated), [0]);
    assert_eq!(index.board_nets("VCC"), [1]);
}

#[test]
fn a_bare_board_net_matches_the_original_name_even_when_the_row_has_an_alias() {
    // PV-PRJ-4.2, 7.2: the board retains its old net after moving the pins.
    let mut design = linked();
    let generated = "Net-(R1-Pad2)";
    let alias = "Net-(R2-Pad1)";
    design.board.as_mut().unwrap().nets[3].name = generated.into();
    let index = index_of(&design);
    let mut matches = index
        .net_rows()
        .iter()
        .filter(|r| r.name == alias || r.name == generated);
    let row = matches.next().unwrap();
    assert_eq!(matches.next(), None);
    assert_eq!(row.schematic_name.as_deref(), Some(generated));
    assert_eq!(row.board_names, [alias, generated]);
    assert_eq!(index.board_nets(generated), [0, 3]);
    assert_eq!(index.board_nets(alias), [0, 3]);
}

#[test]
fn an_isolated_pin_name_is_reserved_even_though_it_is_not_a_wired_net() {
    // PV-PRJ-4.2, 4.3: a stale board name must not produce two rows with one title.
    let mut design = linked();
    let isolated = "unconnected-(R3-Pad1)";
    design.board.as_mut().unwrap().nets[0].name = isolated.into();
    let rows = Project::analyze(&design, None).net_rows();
    let mut matching = rows.iter().filter(|r| r.name == isolated);
    assert_eq!(matching.next().unwrap().designators, ["R3"]);
    assert_eq!(matching.next(), None);
    let wired = rows.iter().find(|r| r.name == "Net-(R1-Pad2)").unwrap();
    assert_eq!(wired.board_names, [isolated]);
    assert_eq!(wired.designators, ["R1", "R2"]);
}

#[test]
fn swapped_generated_names_do_not_merge_their_pins_or_board_selections() {
    // PV-PRJ-4.2, 7.2: each schematic name is the other net's board name.
    let mut design = linked();
    let sheet = &mut design.schematic.as_mut().unwrap().sheets[0];
    sheet.labels.clear();
    sheet.symbols.push(symbol("R4", &[("1", at(0, 0))]));
    let one = "Net-(R1-Pad1)";
    let two = "Net-(R1-Pad2)";
    let board = design.board.as_mut().unwrap();
    board.nets[0].name = one.into();
    board.nets[1].name = two.into();
    let index = index_of(&design);
    assert_eq!(net_row(&index, one).designators, ["R1", "R4"]);
    assert_eq!(net_row(&index, two).designators, ["R1", "R2"]);
    assert_eq!(index.board_nets(one), [1]);
    assert_eq!(index.board_nets(two), [0]);
    assert_eq!(index.shown_net(0), Some(two));
    assert_eq!(index.shown_net(1), Some(one));
}

#[test]
fn a_split_pin_keeps_board_names_in_first_seen_order_and_appears_once() {
    // PV-PRJ-4.1, 4.2
    let mut project = Project::analyze(&linked(), None);
    let pin = project
        .pins
        .iter()
        .position(|p| p.designator == "R1" && p.number == "2")
        .unwrap();
    let mut split = project.pins[pin].clone();
    split.board_net = Some("A".into());
    project.pins.insert(pin + 1, split);
    project
        .board_nets
        .extend(["A".to_owned(), "SHIELD".to_owned()]);
    let rows = project.net_rows();
    let row = rows.iter().find(|r| r.name == "Net-(R1-Pad2)").unwrap();
    assert_eq!(row.board_names, ["Net-(R2-Pad1)", "A"]);
    assert_eq!(row.designators, ["R1", "R2"]);
    assert_eq!(
        row.pins,
        [("R1".into(), "2".into()), ("R2".into(), "1".into())]
    );
    assert_eq!(rows.iter().filter(|r| r.name == "SHIELD").count(), 1);
}

#[test]
fn the_index_links_what_is_drawn_to_parts_and_nets() {
    // PV-PRJ-7.1, 7.2, 7.3
    let design = linked();
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    let wired = "Net-(R1-Pad2)";

    assert_eq!(index.net_of_pin(root_pin(2, 0)), Some(wired));
    assert_eq!(index.net_of_wire(0, 0), Some(wired));
    assert_eq!(
        index.net_of_label(0, LabelRef::Label { label: 0 }),
        Some("VCC")
    );
    assert_eq!(
        index.net_of_pin(root_pin(3, 0)),
        None,
        "nothing is connected"
    );

    // The board calls the wired net otherwise. An isolated pin does not rename the net of its pad.
    assert_eq!(index.shown_net(0), Some(wired));
    assert_eq!(index.shown_net(2), Some("R3_NC"));
    assert_eq!(index.shown_net(3), Some("SHIELD"));
    assert_eq!(index.shown_net(9), None);
    for name in [wired, "Net-(R2-Pad1)"] {
        assert_eq!(index.board_net_ids(name), [0]);
        assert_eq!(
            index.schematic_net(name).map(|i| &project.nets[i].name[..]),
            Some(wired)
        );
    }
    assert_eq!(index.board_net_ids("SHIELD"), [3]);
    assert_eq!(index.board_net_ids("MISSING"), [] as [usize; 0]);
    assert_eq!(index.schematic_net("SHIELD"), None);
    assert_eq!(index.net_rows().to_vec(), project.net_rows());

    // All places of a designator are found, artwork too; a supply symbol is no part.
    assert_eq!(index.placements("R1"), [0, 3]);
    assert_eq!(index.placements("LOGO"), [4]);
    assert_eq!(index.component_of_symbol(0, 1), index.component("R1"));
    assert_eq!(index.component_of_symbol(0, 0), None);
    assert_eq!(index.sheets_of(&project, "R2"), [0, 1]);
}

#[test]
fn a_shared_designator_highlights_all_its_symbols_on_each_sheet() {
    // PV-PRJ-7.1, 7.5
    let mut design = linked();
    let sheets = &mut design.schematic.as_mut().unwrap().sheets;
    sheets[0]
        .symbols
        .extend(["R?", "r?", "R?"].map(|name| symbol(name, &[])));
    sheets[1].symbols.push(symbol("R?", &[]));
    let project = Project::analyze(&design, None);
    let index = DesignIndex::new(&design, &project);
    assert_eq!(index.component("R?"), index.component_of_symbol(0, 4));
    assert_eq!(index.sheets_of(&project, "R?"), [0, 1]);
    assert_eq!(index.sheets_of(&project, "r?"), [0]);
    let selected = ["R?".to_owned()].into();
    let empty = std::collections::BTreeSet::new();
    assert_eq!(
        index.sheet_owners(&project, 0, &selected, &empty),
        [Owner::Symbol(4), Owner::Symbol(6)].into()
    );
    assert_eq!(
        index.sheet_owners(&project, 1, &selected, &empty),
        [Owner::Symbol(1)].into()
    );
    let nets = ["Net-(R1-Pad2)".to_owned()].into();
    assert!(
        index
            .sheet_owners(&project, 0, &empty, &nets)
            .contains(&Owner::Wire(0))
    );
}

#[test]
fn footprint_drills_have_an_owner_but_a_via_still_selects_its_net() {
    // PV-DRAW-1.10, PV-PRJ-7.5
    let mut design = linked();
    let board = design.board.as_mut().unwrap();
    for component in [Some(1), None, Some(99)] {
        board.vias.push(Via {
            component,
            net: Some(3),
            ..Via::new(Point::ZERO, 600_000, 300_000)
        });
        board.holes.push(Hole {
            component,
            ..Hole::default()
        });
    }
    for (i, expected) in [Some(1), None, None, None].into_iter().enumerate() {
        assert_eq!(Owner::Via(i).component(board), expected);
        assert_eq!(Owner::Hole(i).component(board), expected);
    }
    let index = index_of(&design);
    let board = design.board.as_ref().unwrap();
    let pick = |owner| index.board_pick(board, &[owner]);
    assert_eq!(pick(Owner::Hole(0)).part, Some("R2"));
    assert_eq!(pick(Owner::Via(0)).net, Some("SHIELD"));
    assert_eq!(pick(Owner::Hole(1)), Hit::default());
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
        net: Some(net),
        component,
        ..Track::new(ecad_model::Layer::TOP_COPPER, 1, line.clone())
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
    let index = index_of(&design);
    let shown = index.shown_net(0).unwrap().to_owned();
    assert_eq!(shown, "Net-(R1-Pad2)");
    assert_eq!(index.board_nets(&shown), [0]);
    assert_eq!(index.board_nets("VCC"), [0, 1]);
}

#[test]
fn a_pad_on_the_wrong_net_does_not_rename_a_board_net_or_join_two() {
    // PV-PRJ-7.2: the schematic has R1.2 on A_VCC and the board has its pad on GND.
    let mut design = linked();
    let sheet = &mut design.schematic.as_mut().unwrap().sheets[0];
    sheet.labels = vec![
        label(LabelKind::Global, "GND", at(0, 0)),
        label(LabelKind::Global, "A_VCC", at(10, 0)),
    ];
    let board = design.board.as_mut().unwrap();
    board.nets[0].name = "A_VCC".into();
    board.nets[1].name = "GND".into();
    board.pads[1].net = Some(1);
    let index = index_of(&design);
    assert_eq!(net_row(&index, "A_VCC").board_names, ["GND", "A_VCC"]);
    assert_eq!(index.shown_net(0), Some("A_VCC"));
    assert_eq!(index.shown_net(1), Some("GND"));
    assert_eq!(index.board_nets("A_VCC"), [0]);
    assert_eq!(index.board_nets("GND"), [1]);
}

#[test]
fn of_several_schematic_nets_the_one_with_most_pins_names_a_board_net() {
    // PV-PRJ-7.2: Net-(R1-Pad2) is first in the net list and has one pin on SUPPLY, VCC has two.
    let mut design = linked();
    let sheet = &mut design.schematic.as_mut().unwrap().sheets[0];
    sheet.symbols.push(symbol("R4", &[("1", at(0, 0))]));
    let board = design.board.as_mut().unwrap();
    board.components.push(part("R4", "", "", ""));
    board
        .pads
        .push(pad(board.components.len() - 1, "1", Some(1)));
    board.pads[1].net = Some(1);
    board.nets[1].name = "SUPPLY".into();
    let index = index_of(&design);
    assert_eq!(index.shown_net(1), Some("VCC"));
    for name in ["Net-(R1-Pad2)", "VCC"] {
        assert!(index.board_nets(name).contains(&1), "{name}");
    }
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
        nets: nets(&["/main/SDA", "SDA", "+3V3", "U1.9", "/Power Supply/EN", "EN"]),
        components: names.iter().map(|d| part(d, "", "", "")).collect(),
        pads: vec![
            pad(4, "5", Some(0)),
            pad(4, "9", Some(1)),
            pad(4, "A1", None),
            pad(4, "A1-2", None),
            pad(4, "EP 1", None),
            pad(4, "µ-3", None),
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
    check(
        "U1.A1-2, U1:EP 1",
        &[("U1.A1-2", pin("A1-2")), ("U1:EP 1", pin("EP 1"))],
    );
    check("U1 pad µ-3", &[("U1 pad µ-3", pin("µ-3"))]);
    check("U1 pin EP 12", &[("U1", part("U1"))]);
    check("U1 pin 55 is not there", &[("U1", part("U1"))]);
    // The longest name wins: this one is a net.
    check("U1.9", &[("U1.9", net("U1.9"))]);
    check(
        "on /main/SDA and +3V3.",
        &[("/main/SDA", net("/main/SDA")), ("+3V3", net("+3V3"))],
    );
    check("\u{b5}C1 \u{2126}", &[("\u{b5}C1", part("\u{b5}C1"))]);
    check("R? \u{1f600} sda", &[]);
    // A sheet can have a space in its name, and the nets below it have too.
    check(
        "see /Power Supply/EN now, not EN",
        &[
            ("/Power Supply/EN", net("/Power Supply/EN")),
            ("EN", net("EN")),
        ],
    );
    check("see /Power now", &[]);
    check(&format!("{}µC1", "-".repeat(4096)), &[("µC1", part("µC1"))]);
    // The longest possible match can end inside a UTF-8 character.
    check("/Power Supply/ENµ", &[]);
    check("/Power Supply/Eµ C1", &[("C1", part("C1"))]);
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
    design.source.format = SourceFormat::KiCad;
    assert_eq!(label_links(&design, 1, port), []);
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
fn selected_designators_keep_their_indices_spelling_and_pairings() {
    // PV-PRJ-8.1, PV-PRJ-8.2
    let board = |parts: &[(&str, &str)]| {
        analyze(Board {
            components: parts
                .iter()
                .map(|&(name, value)| part(name, value, "", ""))
                .collect(),
            ..Board::default()
        })
    };
    let left = board(&[("C1", ""), ("R2", "1k"), ("R2", "2k"), ("R10", "5k")]);
    let right = board(&[("C2", ""), ("R2", "2k"), ("R02", "1k"), ("r2", "1k")]);
    let include = |name: &str| name.starts_with(['R', 'r']);
    let selected = compare_matching(&left, &right, &include);
    let mut expected = compare(&left, &right);
    expected.retain(|row| include(&row.designator));
    assert_eq!(selected, expected);
    let names: Vec<_> = selected.iter().map(|row| row.designator.as_str()).collect();
    assert_eq!(names, ["R02", "R2", "R2", "r2", "R10"]);
    assert_eq!(compare_matching(&left, &right, &|_| false), []);
}

/// A board of parts with their pads, each pad `(number, net)`.
fn wired(parts: &[(&str, &[(&str, &str)])]) -> Design {
    let mut board = Board::default();
    for (i, (designator, pads)) in parts.iter().enumerate() {
        board.components.push(part(designator, "", "", ""));
        for (number, net) in *pads {
            let net = board.intern_net(net);
            board.pads.push(pad(i, number, Some(net)));
        }
    }
    design(board)
}

/// The changed nets as `left > right -removed +added`.
fn net_changes(left: &Design, right: &Design) -> Vec<String> {
    let (a, b) = (Project::analyze(left, None), Project::analyze(right, None));
    let pins = |list: &[(String, String)], sign: &str| {
        let pins = list
            .iter()
            .map(|(part, pin)| format!(" {sign}{part}.{pin}"));
        pins.collect::<Vec<_>>().concat()
    };
    let row = |c: &NetChange| {
        let [left, right] = [&c.left, &c.right].map(|n| n.as_deref().unwrap_or("none"));
        format!(
            "{left} > {right}{}{}",
            pins(&c.removed, "-"),
            pins(&c.added, "+")
        )
    };
    let changes = compare_designs((left, &a), (right, &b));
    changes.nets.iter().map(row).collect()
}

#[test]
fn nets_of_two_designs_are_compared_by_their_pins() {
    // PV-PRJ-8.3
    let left = wired(&[
        ("C1", &[("1", "A")]),
        ("C2", &[("1", "A")]),
        ("J1", &[("1", "B")]),
        ("R1", &[("1", "A"), ("2", "B")]),
    ]);
    let mut right = left.clone();
    assert_eq!(net_changes(&left, &right), [""; 0]);

    // The two pins of R1 changed places.
    let pads = &mut right.board.as_mut().unwrap().pads;
    (pads[3].net, pads[4].net) = (pads[4].net, pads[3].net);
    let swapped = ["A > A -R1.1 +R1.2", "B > B -R1.2 +R1.1"];
    assert_eq!(net_changes(&left, &right), swapped);

    // Another name is one change without pins, and a new part says itself that its pins are new.
    right = left.clone();
    let board = right.board.as_mut().unwrap();
    board.nets[0].name = "SDA".into();
    board.components.push(part("C9", "", "", ""));
    board.pads.push(pad(4, "1", Some(0)));
    assert_eq!(net_changes(&left, &right), ["A > SDA"]);

    // A whole net is new or gone.
    let more = wired(&[("C1", &[("1", "A"), ("2", "N")]), ("C2", &[("2", "N")])]);
    let less = wired(&[("C1", &[("1", "A")]), ("C2", &[])]);
    assert_eq!(net_changes(&less, &more), ["none > N +C1.2"]);
    assert_eq!(net_changes(&more, &less), ["N > none -C1.2"]);
}

#[test]
fn a_generated_net_name_that_moves_with_its_part_is_no_change() {
    // PV-PRJ-8.3
    let left = linked();
    let mut right = left.clone();
    for sheet in &mut right.schematic.as_mut().unwrap().sheets {
        for symbol in sheet.symbols.iter_mut().filter(|s| s.designator == "R1") {
            symbol.designator = "R7".into();
        }
    }
    for part in &mut right.board.as_mut().unwrap().components {
        if part.designator == "R1" {
            part.designator = "R7".into();
        }
    }
    let names = |design: &Design| -> Vec<String> {
        schematic_nets(design).into_iter().map(|n| n.name).collect()
    };
    assert_ne!(names(&left), names(&right));
    assert_eq!(net_changes(&left, &right), [""; 0]);
    // A label on the same wire is a change.
    let mut named = left.clone();
    let sheet = &mut named.schematic.as_mut().unwrap().sheets[0];
    sheet
        .labels
        .push(label(LabelKind::Global, "SDA", at(10, 0)));
    assert_eq!(net_changes(&left, &named), ["Net-(R2-Pad1) > SDA"]);

    // A board alone tells it by the form of the name.
    let one = |net| wired(&[("R1", &[("2", net)]), ("R2", &[("1", net)])]);
    assert_eq!(net_changes(&one("NetR1_2"), &one("NetR2_1")), [""; 0]);
    assert_eq!(
        net_changes(&one("NetR1_2"), &one("NetX")),
        ["NetR1_2 > NetX"]
    );
}

#[test]
fn a_part_at_another_place_has_moved() {
    // PV-PRJ-8.4
    let left = wired(&[("D1", &[]), ("D2", &[]), ("D3", &[]), ("D4", &[])]);
    let mut right = left.clone();
    let parts = &mut right.board.as_mut().unwrap().components;
    parts[0].position = at(1, 0);
    parts[1].rotation = 90.0;
    parts[2].side = ecad_model::Side::Bottom;
    parts[3].rotation = 360.0;
    parts[3].position = Point::new(3, 0);
    let (a, b) = (
        Project::analyze(&left, None),
        Project::analyze(&right, None),
    );
    let changes = compare_designs((&left, &a), (&right, &b)).parts;
    let moved: Vec<_> = changes.iter().map(|c| c.fields.as_slice()).collect();
    let yes: &[ChangedField] = &[ChangedField::Moved];
    assert_eq!(moved, [yes, yes, yes, &[]]);
}

#[test]
fn a_bom_can_have_lines_by_another_field() {
    // PV-PRJ-3.5
    let capacitor = |designator: &str, voltage: &str| {
        let mut part = part(designator, "100n", "C_0603", "");
        part.properties.insert("Voltage".into(), voltage.into());
        part
    };
    let mut open = capacitor("C3", "50V");
    open.do_not_populate = true;
    let project = analyze(Board {
        components: vec![capacitor("C1", "50V"), capacitor("C2", "16V"), open],
        ..Board::default()
    });
    assert_eq!(project.bom.len(), 1);
    let lines = bom_by(&project.components, |c| {
        (!c.dnp).then(|| (&c.value, c.properties.get("Voltage")))
    });
    let lines: Vec<_> = lines
        .iter()
        .map(|b| (b.designators.join(" "), b.quantity))
        .collect();
    assert_eq!(lines, [("C1".to_owned(), 1), ("C2".to_owned(), 1)]);

    // A line has a part number only when all its parts have it.
    let project = analyze(Board {
        components: vec![part("R1", "1k", "", "A"), part("R2", "1k", "", "B")],
        ..Board::default()
    });
    let lines = bom_by(&project.components, |c| Some(&c.value));
    assert_eq!((lines[0].quantity, &lines[0].part_number), (2, &None));
    assert_eq!(bom_by(&project.components, |_| None::<()>), []);
}

#[test]
fn an_unknown_variant_is_an_error_and_says_what_there_is() {
    // PV-PRJ-2.1
    let mut design = linked();
    design.variants = vec![Variant::new("Lite"), Variant::new("Prod")];
    let found = |name| {
        let project = Project::analyze(&design, Some(name));
        let checks = project
            .checks
            .iter()
            .filter(|c| c.code == "UNKNOWN_VARIANT");
        let messages: Vec<_> = checks.map(|c| c.message.clone()).collect();
        (project.variant, messages)
    };
    assert_eq!(found("lite"), (Some("Lite".into()), vec![]));
    let text = "The design has no variant Lit. It has Lite, Prod. The parts are as drawn.";
    assert_eq!(found("Lit"), (None, vec![text.to_owned()]));
    assert_eq!(Project::analyze(&design, None).variant, None);
}

#[test]
fn a_large_split_reports_each_board_net_in_first_seen_order_and_keeps_the_majority() {
    // PV-PRJ-5.6: the second side gains a majority only after every side has appeared.
    let mut project = Project::analyze(&linked(), None);
    let seed = project
        .pins
        .iter()
        .find(|p| p.schematic_net.as_deref() == Some("VCC"))
        .unwrap();
    let order = (0..256).rev();
    project.pins = order
        .clone()
        .chain([254, 254])
        .map(|side| {
            let mut pin = seed.clone();
            pin.board_net = Some(format!("P{side}"));
            pin
        })
        .collect();
    let checks = project.net_mismatches();
    assert_eq!(checks.len(), 1);
    let check = &checks[0];
    let names = order.map(|side| format!("P{side}")).collect::<Vec<_>>();
    assert_eq!(check.nets[0], "VCC");
    assert_eq!(check.nets[1..], names);
    assert_eq!(check.pins, (0..256).filter(|&i| i != 1).collect::<Vec<_>>());
}

#[test]
fn a_net_check_names_the_pins_that_are_astray() {
    // PV-PRJ-5.6: R1 is turned round on the board.
    let sheet = |parts: &[(&str, &[(&str, &str)])]| {
        let mut sheet = Sheet::default();
        for (y, (designator, pins)) in (0..).zip(parts) {
            let places = (0..).zip(*pins);
            let places: Vec<_> = places
                .map(|(x, (pin, net))| (*pin, *net, at(x * 10, y * 10)))
                .collect();
            let pins: Vec<_> = places.iter().map(|(pin, _, at)| (*pin, *at)).collect();
            sheet.symbols.push(symbol(designator, &pins));
            let labels = places
                .iter()
                .map(|(_, net, at)| label(LabelKind::Global, net, *at));
            sheet.labels.extend(labels);
        }
        sheet
    };
    let parts = |a, b| {
        [
            ("C1", vec![("1", "A")]),
            ("C2", vec![("1", "A")]),
            ("J1", vec![("1", "B")]),
            ("R1", vec![("1", a), ("2", b)]),
            ("U1", vec![("1", "B")]),
        ]
    };
    let drawn = parts("A", "B");
    let drawn: Vec<_> = drawn.iter().map(|(d, p)| (*d, p.as_slice())).collect();
    let placed = parts("B", "A");
    let placed: Vec<_> = placed.iter().map(|(d, p)| (*d, p.as_slice())).collect();
    let mut design = wired(&placed);
    design.schematic = Some(Schematic {
        sheets: vec![sheet(&drawn)],
        ..Schematic::default()
    });
    let project = Project::analyze(&design, None);
    let r1 = project
        .component("R1")
        .and_then(|r| project.components.iter().position(|c| c == r));
    let rows: Vec<_> = project
        .checks
        .iter()
        .map(|c| {
            let pins = c.pins.iter().map(|&i| project.pins[i].number.as_str());
            assert_eq!(c.designator.as_deref(), Some("R1"), "{}", c.message);
            assert_eq!(c.components, r1.into_iter().collect::<Vec<_>>());
            (c.code.as_str(), c.nets.join(" "), pins.collect::<String>())
        })
        .collect();
    let row = |code, nets: &str, pins: &str| (code, nets.to_owned(), pins.to_owned());
    let expected = [
        row("NET_SPLIT", "A A B", "1"),
        row("NET_SPLIT", "B B A", "2"),
        row("NET_JOINED", "A A B", "2"),
        row("NET_JOINED", "B B A", "1"),
    ];
    assert_eq!(rows, expected);
    assert_eq!(
        project.checks[0].message,
        "Schematic net A is split on the board between A, B. R1.1 is on B."
    );
}

#[test]
fn a_check_leads_to_its_parts_and_values() {
    // PV-PRJ-5.6
    let mut design = linked();
    let sheets = &mut design.schematic.as_mut().unwrap().sheets;
    sheets[0].symbols[2].value = "4k7".into();
    sheets[1].symbols[0].value = "4k7".into();
    design.board.as_mut().unwrap().components[1].value = "10k".into();
    let project = Project::analyze(&design, None);
    let of = |code: &str| project.checks.iter().find(|c| c.code == code).unwrap();
    let r2 = project
        .components
        .iter()
        .position(|c| c.designator == "R2")
        .unwrap();
    let value = of("VALUE_MISMATCH");
    assert_eq!(
        (&value.components, &value.items[..]),
        (&vec![r2], &["4k7".to_owned(), "10k".to_owned()][..])
    );
    assert!(value.message.ends_with("4k7 and 10k."), "{}", value.message);
    // Two footprints share R1, and the second has no symbol.
    let shared = &of("AMBIGUOUS_REFERENCE").components;
    let names: Vec<_> = shared
        .iter()
        .map(|&i| &project.components[i].designator[..])
        .collect();
    assert_eq!(names, ["R1", "R1"]);
    let lone = &of("UNMATCHED_REFERENCE").components;
    assert_eq!(project.components[lone[0]].board, Some(3));
}

#[test]
fn footprints_and_assembly_marks_that_differ_are_found() {
    // PV-PRJ-5.2, PV-PRJ-5.6
    let of = |drawn: [&str; 2], placed: [&str; 2], marks: [[bool; 2]; 2]| {
        let mut design = linked();
        for sheet in &mut design.schematic.as_mut().unwrap().sheets {
            for symbol in &mut sheet.symbols {
                symbol.value = drawn[0].into();
                symbol.footprint = Some(drawn[1].into());
                symbol.do_not_populate = marks[0][0];
                symbol.exclude_from_bom = marks[0][1];
            }
        }
        let parts = &mut design.board.as_mut().unwrap().components;
        for part in parts.iter_mut() {
            part.value = placed[0].into();
            part.footprint = placed[1].into();
            part.do_not_populate = marks[1][0];
            part.exclude_from_bom = marks[1][1];
        }
        Project::analyze(&design, None)
    };
    let found = |project: &Project| -> Vec<String> {
        let checks = project.checks.iter();
        let of_r2 = checks.filter(|c| c.designator.as_deref() == Some("R2"));
        let own = of_r2.filter(|c| c.code.ends_with("_MISMATCH"));
        own.map(|c| format!("{} {}", c.code, c.message)).collect()
    };
    let fitted = [[false; 2]; 2];
    let same = of(["10k ", "R:R_0603"], ["10k", "r_0603"], fitted);
    assert_eq!(found(&same), [""; 0]);
    let none = of(["10k", ""], ["10k", "R_0603"], [[true; 2]; 2]);
    assert_eq!(found(&none), [""; 0]);
    let other = of(["10k", "R:R_0603"], ["11k", "R:R_1206"], fitted);
    assert_eq!(
        found(&other),
        [
            "VALUE_MISMATCH R2 has different saved schematic and PCB values: 10k and 11k.",
            "FOOTPRINT_MISMATCH R2 has different saved schematic and PCB footprints: R_0603 and R_1206.",
        ]
    );
    let row = other.component("R2").unwrap();
    assert_eq!(row.board_footprint.as_deref(), Some("R:R_1206"));
    let marked = of(["", "R"], ["", "R"], [[false, true], [true, false]]);
    assert_eq!(
        found(&marked),
        [
            "ASSEMBLY_MISMATCH R2 is marked do not populate only on the PCB, not in the schematic.",
            "ASSEMBLY_MISMATCH R2 is marked exclude from BOM only in the schematic, not on the PCB.",
        ]
    );
    // PV-PRJ-8.1: another footprint on the board alone is a change too.
    let changes = compare(&same, &of(["10k", "R_0603"], ["10k", "R_1206"], fitted));
    let r2 = changes.iter().find(|c| c.designator == "R2").unwrap();
    assert!(r2.fields.contains(&ChangedField::Footprint), "{r2:?}");
}

/// The codes of what R2 has different in schematic and board, after `change` of the design, its symbol and its footprint.
fn differences_of_r2(
    change: impl Fn(&mut Design, &mut dyn FnMut(&mut Design, &dyn Fn(&mut SchSymbol))),
) -> Vec<String> {
    let mut design = linked();
    change(&mut design, &mut |design, edit| {
        let sheets = &mut design.schematic.as_mut().unwrap().sheets;
        let symbols = sheets.iter_mut().flat_map(|s| &mut s.symbols);
        symbols.for_each(edit);
    });
    let project = Project::analyze(&design, None);
    let checks = project.checks.iter();
    let of_r2 = checks.filter(|c| c.designator.as_deref() == Some("R2"));
    let own = of_r2.filter(|c| c.code.ends_with("_MISMATCH"));
    own.map(|c| c.code.clone()).collect()
}

#[test]
fn a_footprint_that_the_symbol_allows_is_no_difference() {
    // PV-PRJ-5.7
    for (list, placed, is_told) in [
        ("C0402_BGA", "c0402_bga", false),
        ("(T:C0402_BGA,C0402_X;B:C0402_B)", "C0402_BGA", false),
        ("(T:C0402_BGA,C0402_X;B:C0402_B)", "C0402_B", false),
        ("(T:C0402_BGA)", "C0603", true),
        ("", "C0603", true),
    ] {
        let found = differences_of_r2(|design, symbols| {
            symbols(design, &|s| {
                s.footprint = Some("C0402".into());
                s.properties.insert("Alt_Symbols".into(), list.into());
            });
            for part in &mut design.board.as_mut().unwrap().components {
                part.footprint = placed.into();
            }
        });
        assert_eq!(
            found.len(),
            usize::from(is_told),
            "{list} {placed}: {found:?}"
        );
    }
}

#[test]
fn marks_that_a_file_cannot_hold_are_no_difference() {
    // PV-PRJ-5.8
    use ecad_model::SourceFormat as Format;
    let kicad = |drawn: &'static str, placed: Option<&'static str>| (Format::KiCad, drawn, placed);
    for ((format, drawn, placed), marks) in [
        // KiCad 7, then a schematic of KiCad 8 with a board of KiCad 7, and one of KiCad 7 with a newer board.
        (kicad("20230121", None), [false, true]),
        (kicad("20231120", Some("20221018")), [false, true]),
        (kicad("20230121", Some("20240108")), [true, true]),
        (kicad("20231120", None), [true, true]),
        // KiCad 5.
        (kicad("4", Some("20171130")), [false, false]),
        ((Format::Altium, "", None), [false, true]),
        ((Format::Eagle, "", None), [false, false]),
        ((Format::OrCad, "", None), [false, false]),
    ] {
        for (i, is_told) in marks.into_iter().enumerate() {
            let found = differences_of_r2(|design, symbols| {
                design.source.format = format;
                design.source.version = Some(drawn.into());
                design.source.board_version = placed.map(str::to_owned);
                symbols(design, &|s| {
                    s.do_not_populate = i == 0;
                    s.exclude_from_bom = i == 1;
                });
            });
            let what = format!("{format:?} {drawn} {placed:?} {i}: {found:?}");
            assert_eq!(found.len(), usize::from(is_told), "{what}");
        }
    }
}

#[test]
fn a_board_saved_for_a_variant_is_no_difference() {
    // PV-PRJ-5.9
    let of = |variant: Option<Variant>| {
        differences_of_r2(|design, symbols| {
            symbols(design, &|s| {
                s.value = "10k".into();
                s.footprint = Some("R_0603".into());
            });
            design.variants.extend(variant.clone());
            for part in &mut design.board.as_mut().unwrap().components {
                part.value = "22k".into();
                part.footprint = "R_0805".into();
                part.do_not_populate = true;
            }
        })
    };
    let all = ["VALUE_MISMATCH", "FOOTPRINT_MISMATCH", "ASSEMBLY_MISMATCH"];
    assert_eq!(of(None), all);
    let mut lite = Variant::new("Lite");
    lite.part_mut("R1").dnp = Some(true);
    assert_eq!(of(Some(lite.clone())), all, "another part");
    let part = lite.part_mut("R2");
    part.dnp = Some(true);
    part.fields.insert("Value".into(), "22k".into());
    part.fields.insert("Footprint".into(), "R_0805".into());
    assert_eq!(of(Some(lite)), [""; 0]);
}

#[test]
fn a_board_net_of_another_schematic_net_is_not_taken_for_its_name() {
    // PV-PRJ-7.2: the board is a step behind, and what is `Net-(R1-Pad2)` there is another net now.
    let mut design = linked();
    let board = design.board.as_mut().unwrap();
    board.nets[1].name = "Net-(R1-Pad2)".into();
    let index = index_of(&design);
    assert_eq!(index.board_nets("Net-(R1-Pad2)"), [0]);
    assert_eq!(index.board_nets("VCC"), [1]);
    // A footprint that only the board has is on the net of its pad, not on the one of that name.
    let vcc = net_row(&index, "VCC");
    assert_eq!(vcc.pins.len(), 2);
    assert_eq!(vcc.board_names, ["Net-(R1-Pad2)"]);

    // Either board name of a split net gives both.
    let board = design.board.as_mut().unwrap();
    board.pads[2].net = Some(2);
    board.pads[3].net = None;
    let index = index_of(&design);
    for name in ["Net-(R1-Pad2)", "Net-(R2-Pad1)", "R3_NC"] {
        assert_eq!(index.board_nets(name), [0, 2], "{name}");
    }
}

#[test]
fn a_tool_that_is_not_known_has_plain_net_names() {
    // PV-NET-3.4, 3.9
    let sheet = |file: &str, designator: &str| Sheet {
        name: file.into(),
        file_name: file.into(),
        symbols: vec![symbol(designator, &[("1", at(0, 0))])],
        labels: vec![label(LabelKind::Local, "SDA", at(0, 0))],
        ..Sheet::default()
    };
    let mut design = Design::new(SourceFormat::Other, "a");
    design.schematic = Some(Schematic {
        sheets: vec![sheet("a", "R1")],
        ..Schematic::default()
    });
    let names = |design: &Design| -> Vec<String> {
        schematic_nets(design).into_iter().map(|n| n.name).collect()
    };
    assert_eq!(names(&design), ["SDA"]);
    design.source.format = SourceFormat::KiCad;
    assert_eq!(names(&design), ["/SDA"]);

    // Its reader can say otherwise, whatever the tool.
    let schematic = design.schematic.as_mut().unwrap();
    schematic.net_rules = Some(NetRules::of(SourceFormat::Other));
    assert_eq!(names(&design), ["SDA"]);

    // Two nets of one name keep their sheets.
    let schematic = design.schematic.as_mut().unwrap();
    schematic.sheets.push(sheet("b", "R2"));
    let two = names(&design);
    assert_eq!(two.len(), 2);
    assert!(
        two.iter().all(|n| n.ends_with("/SDA")) && two[0] != two[1],
        "{two:?}"
    );
}

#[test]
fn the_nets_alone_are_those_of_the_analysis() {
    // PV-NET-5.5
    let mut design = Design::new(SourceFormat::Altium, "a.PrjPcb");
    let parent = Sheet {
        name: "top".into(),
        symbols: vec![symbol("R1", &[("1", at(0, 0))])],
        labels: vec![label(LabelKind::Local, "Clock", at(0, 0))],
        sheet_symbols: vec![SheetSymbol {
            name: "io".into(),
            file_name: "io".into(),
            pins: vec![label(LabelKind::SheetPin, "Sda", at(0, 0))],
            ..SheetSymbol::default()
        }],
        ..Sheet::default()
    };
    let child = Sheet {
        name: "io".into(),
        file_name: "io".into(),
        symbols: vec![symbol("R2", &[("1", at(0, 0))])],
        labels: vec![label(LabelKind::Hierarchical, "SDA", at(0, 0))],
        ..Sheet::default()
    };
    design.schematic = Some(Schematic {
        sheets: vec![parent, child],
        ..Schematic::default()
    });
    design.board = Some(Board {
        nets: nets(&["CLOCK"]),
        ..Board::default()
    });
    let alone = schematic_nets(&design);
    assert_eq!(alone, Project::analyze(&design, None).nets);
    let names: Vec<_> = alone
        .iter()
        .map(|n| (n.name.as_str(), n.pins.len()))
        .collect();
    assert_eq!(names, [("CLOCK", 2)]);
    assert_eq!(schematic_nets(&Design::default()), []);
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
