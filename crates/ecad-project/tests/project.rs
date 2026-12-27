//! Builds small designs by hand and checks nets, matching, BOM and checks.

use std::collections::{BTreeMap, BTreeSet};

use ecad_model::board::{Board, Component, Pad};
use ecad_model::geometry::{Point, Text, TextStyle, mm};
use ecad_model::schematic::UnitBody;
use ecad_model::schematic::{
    LabelKind, LabelShape, NetLabel, Pin, SchSymbol, Schematic, Sheet, SheetSymbol, Wire,
};
use ecad_model::{AlternatePart, Design, SourceFormat, Variant, VariantPart};
use ecad_project::{Project, Reconciliation};

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

fn pin(number: &str, at: Point) -> Pin {
    Pin {
        number: number.into(),
        position: at,
        ..Pin::default()
    }
}

fn label(kind: LabelKind, name: &str, at: Point) -> NetLabel {
    NetLabel {
        kind,
        shape: LabelShape::None,
        text: Text {
            text: name.into(),
            position: at,
            rotation: 0.0,
            style: TextStyle::default(),
            visible: true,
        },
        graphics: Vec::new(),
        length: None,
        parameters: BTreeMap::new(),
    }
}

fn resistor(des: &str, value: &str, a: Point, b: Point) -> SchSymbol {
    SchSymbol {
        designator: des.into(),
        value: value.into(),
        footprint: Some("R_0603".into()),
        pins: vec![pin("1", a), pin("2", b)],
        ..SchSymbol::default()
    }
}

fn wire(a: Point, b: Point) -> Wire {
    Wire {
        points: vec![a, b],
        ..Wire::default()
    }
}

/// Root: R1 between a local label IN and a sheet pin OUT into `child.sch`, placed twice.
/// Child: R2 from hierarchical label OUT to global GND.
fn design() -> Design {
    let mut root = Sheet {
        name: "root".into(),
        file_name: "root.sch".into(),
        ..Sheet::default()
    };
    root.symbols
        .push(resistor("R1", "10k", p(0.0, 0.0), p(10.0, 0.0)));
    root.labels.push(label(LabelKind::Local, "IN", p(0.0, 0.0)));
    root.wires.push(wire(p(10.0, 0.0), p(20.0, 0.0)));
    for (i, uid) in ["a", "b"].iter().enumerate() {
        let y = -20.0 * i as f64;
        root.sheet_symbols.push(SheetSymbol {
            name: format!("ch{i}"),
            file_name: "child.sch".into(),
            uid: Some((*uid).into()),
            pins: vec![label(LabelKind::SheetPin, "OUT", p(20.0, y))],
            ..SheetSymbol::default()
        });
    }
    // Only the first sheet pin is wired to R1.
    let mut child = Sheet {
        name: "child".into(),
        file_name: "child.sch".into(),
        ..Sheet::default()
    };
    let mut r2 = resistor("R2", "1k", p(0.0, 0.0), p(10.0, 0.0));
    r2.properties.insert("Reference".into(), "R2".into());
    r2.instance_designators.insert("/a".into(), "R2".into());
    r2.instance_designators.insert("/b".into(), "R3".into());
    child.symbols.push(r2);
    child
        .labels
        .push(label(LabelKind::Hierarchical, "OUT", p(0.0, 0.0)));
    child.wires.push(wire(p(10.0, 0.0), p(15.0, 0.0)));
    child
        .labels
        .push(label(LabelKind::Global, "GND", p(15.0, 0.0)));
    let mut schematic = Schematic {
        sheets: vec![root, child],
        ..Schematic::default()
    };
    schematic.build_instances();

    let mut board = Board::default();
    for (des, value) in [("R1", "10k"), ("R2", "1k"), ("R3", "2k2"), ("R9", "0")] {
        board.components.push(Component {
            designator: des.into(),
            value: value.into(),
            footprint: "R_0603".into(),
            ..Component::default()
        });
    }
    let gnd = board.intern_net("GND");
    board.pads.push(Pad {
        component: Some(1),
        number: "2".into(),
        net: Some(gnd),
        ..Pad::default()
    });

    let mut d = Design::new(SourceFormat::KiCad, "test");
    d.schematic = Some(schematic);
    d.board = Some(board);
    let mut lite = Variant::new("Lite");
    lite.part_mut("R3").dnp = Some(true);
    d.variants.push(lite);
    d
}

#[test]
fn duplicate_board_references_keep_each_footprint_and_its_pads() {
    let mut d = design();
    let b = d.board.as_mut().unwrap();
    b.components.push(b.components[3].clone());
    b.components.push(b.components[1].clone());
    b.pads.push(Pad {
        component: Some(5),
        number: "3".into(),
        ..Pad::default()
    });
    let project = Project::analyze(&d, None);
    let rows = |des: &str| {
        project
            .components
            .iter()
            .filter(|c| c.designator == des)
            .map(|c| (c.board, c.reconciliation))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows("R9"),
        [
            (Some(3), Reconciliation::PcbOnly),
            (Some(4), Reconciliation::PcbOnly)
        ]
    );
    assert_eq!(
        rows("R2"),
        [
            (Some(1), Reconciliation::Matched),
            (Some(5), Reconciliation::PcbOnly)
        ]
    );
    assert_eq!(codes(&project, "AMBIGUOUS_REFERENCE").len(), 2);
    assert!(
        project
            .pins
            .iter()
            .any(|p| p.designator == "R2" && p.number == "3")
    );
    assert!(
        project
            .pins
            .iter()
            .any(|p| p.designator == "R2" && p.board_net.as_deref() == Some("GND"))
    );
    assert_eq!(project.bom.iter().map(|row| row.quantity).sum::<usize>(), 6);
}

#[test]
fn damaged_saved_instance_indices_are_rebuilt_and_reported() {
    use ecad_project::{LabelRef, child_instance, label_links, schematic_nets};
    let mut d = design();
    let expected = Project::analyze(&d, None);
    let sch = d.schematic.as_mut().unwrap();
    sch.instances[1].sheet = usize::MAX;
    sch.instances[2].parent = Some(2);
    assert_eq!(child_instance(sch, 0, 0), None);
    assert_eq!(label_links(&d, 1, LabelRef::Label { label: 0 }).len(), 0);
    assert_eq!(schematic_nets(&d), expected.nets);
    let project = Project::analyze(&d, None);
    assert_eq!(codes(&project, "model.schematic.invalid-instance").len(), 1);
    assert_eq!(project.nets, expected.nets);
    assert_eq!(project.pins, expected.pins);
}

#[test]
fn a_finding_of_the_reader_keeps_its_file_and_place() {
    // PV-PRJ-5.5
    let mut d = design();
    let note = ecad_model::Diagnostic::warning("a.b.c", "Cannot be read.")
        .in_file("io.kicad_sch")
        .on_line(4)
        .about("U1.3")
        .on_layer("F.Cu")
        .at(p(1.0, 2.0))
        .times(5);
    d.diagnostics.push(note);
    let project = Project::analyze(&d, None);
    let found = project.checks.iter().find(|c| c.code == "a.b.c").unwrap();
    assert_eq!(found.file.as_deref(), Some("io.kicad_sch"));
    assert_eq!((found.line, found.count), (Some(4), Some(5)));
    assert_eq!(found.items, ["U1.3"]);
    assert_eq!(found.layer.as_deref(), Some("F.Cu"));
    assert_eq!(found.at, Some(p(1.0, 2.0)));
}

#[test]
fn a_variant_says_which_parts_of_the_board_are_not_fitted() {
    // PV-PRJ-2.4
    let part = |designator: &str, do_not_populate| Component {
        designator: designator.into(),
        do_not_populate,
        ..Default::default()
    };
    let mut variant = Variant::new("Lite");
    variant.part_mut("R1").dnp = Some(false);
    variant.part_mut("R2").dnp = Some(true);
    let board = Board {
        components: vec![part("R1", true), part("R2", false), part("R3", true)],
        ..Board::default()
    };
    let d = Design {
        board: Some(board.clone()),
        variants: vec![variant],
        ..Design::default()
    };
    let not_fitted = |project: &Project| Vec::from_iter(project.not_fitted(&board));
    assert_eq!(not_fitted(&Project::analyze(&d, None)), [0, 2]);
    let mut lite = Project::analyze(&d, Some("Lite"));
    assert_eq!(not_fitted(&lite), [1, 2]);
    // A part without a row is as the board says.
    lite.components.retain(|row| row.designator != "R3");
    assert_eq!(not_fitted(&lite), [1, 2]);
}

#[test]
fn exact_variant_name_wins_and_metadata_tracks_the_selected_part() {
    let mut d = design();
    let symbol = &mut d.schematic.as_mut().unwrap().sheets[0].symbols[0];
    for key in [
        "Description",
        "description",
        "Datasheet",
        "datasheet",
        "Footprint",
    ] {
        symbol.properties.insert(key.to_owned(), "old".into());
    }
    let mut upper = Variant::new("LITE");
    let part = upper.part_mut("R1");
    part.fields.insert("Description".into(), "new".into());
    part.fields.insert("Datasheet".into(), "~".into());
    part.alternate = Some(AlternatePart {
        footprint: Some("R_0402".into()),
        ..AlternatePart::default()
    });
    d.variants.push(upper);
    let p = Project::analyze(&d, Some("LITE"));
    assert!(!p.component("R3").unwrap().dnp);
    let c = p.component("R1").unwrap();
    assert_eq!(c.properties["description"], "new");
    assert!(!c.properties.contains_key("datasheet"));
    assert_eq!(c.footprint, "R_0402");
    assert_eq!(c.properties["Footprint"], c.footprint);
}

#[test]
fn instances_follow_sheet_symbols() {
    let d = design();
    let project = Project::analyze(&d, None);
    for name in ["R2", "R3"] {
        assert_eq!(
            project.component(name).unwrap().properties["Reference"],
            name
        );
    }
    let s = d.schematic.unwrap();
    let paths: Vec<&str> = s.instances.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths, ["/", "/a", "/b"]);
}

#[test]
fn nets_cross_the_hierarchy() {
    let project = Project::analyze(&design(), None);
    let net = |name: &str| {
        project
            .nets
            .iter()
            .find(|n| n.name == name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    // R1.2 reaches R2.1 through sheet pin OUT of instance /a, and names it after the child label.
    let out = project
        .pins
        .iter()
        .find(|r| r.designator == "R1" && r.number == "2")
        .unwrap();
    let r2 = project
        .pins
        .iter()
        .find(|r| r.designator == "R2" && r.number == "1")
        .unwrap();
    assert_eq!(out.schematic_net, r2.schematic_net);
    // GND joins both instances.
    assert_eq!(net("GND").pins.len(), 2);
    // Instance /b's OUT is a different net from /a's.
    let r3 = project
        .pins
        .iter()
        .find(|r| r.designator == "R3" && r.number == "1")
        .unwrap();
    assert_ne!(r3.schematic_net, r2.schematic_net);
}

#[test]
fn components_match_and_check() {
    let project = Project::analyze(&design(), None);
    let des: Vec<&str> = project
        .components
        .iter()
        .map(|c| c.designator.as_str())
        .collect();
    assert_eq!(des, ["R1", "R2", "R3", "R9"]);
    assert_eq!(
        project.component("R9").unwrap().reconciliation,
        Reconciliation::PcbOnly
    );
    assert_eq!(
        project.component("R2").unwrap().reconciliation,
        Reconciliation::Matched
    );
    let codes: Vec<&str> = project.checks.iter().map(|c| c.code.as_str()).collect();
    assert!(codes.contains(&"VALUE_MISMATCH"), "{codes:?}");
    assert!(codes.contains(&"UNMATCHED_REFERENCE"));
    let r2_gnd = project
        .pins
        .iter()
        .find(|r| r.designator == "R2" && r.number == "2")
        .unwrap();
    assert_eq!(r2_gnd.board_net.as_deref(), Some("GND"));
}

#[test]
fn variant_drops_parts_from_the_bom() {
    let all = Project::analyze(&design(), None);
    let lite = Project::analyze(&design(), Some("lite"));
    let count = |p: &Project| p.bom.iter().map(|r| r.quantity).sum::<usize>();
    assert_eq!(count(&all), 4);
    assert_eq!(count(&lite), 3);
    assert!(lite.component("R3").unwrap().dnp);
}

#[test]
fn hierarchical_labels_lead_to_sheet_pins_and_back() {
    use ecad_project::{LabelRef, child_instance, label_links};
    let d = design();
    let sch = d.schematic.as_ref().unwrap();
    // The first child instance is placed by sheet symbol 0 of the root.
    let child = child_instance(sch, 0, 0).expect("child instance");
    let out_label = sch.sheets[sch.instances[child].sheet]
        .labels
        .iter()
        .position(|l| l.kind == LabelKind::Hierarchical)
        .expect("hierarchical label");
    let up = label_links(&d, child, LabelRef::Label { label: out_label });
    assert_eq!(up, vec![(0, LabelRef::SheetPin { sheet: 0, pin: 0 })]);
    let down = label_links(&d, 0, LabelRef::SheetPin { sheet: 0, pin: 0 });
    assert_eq!(down, vec![(child, LabelRef::Label { label: out_label })]);
}

#[test]
fn net_rows_list_pins_and_wires() {
    let d = design();
    let project = Project::analyze(&d, None);
    let rows = project.net_rows();
    assert_ne!(rows, [] as [ecad_project::NetRow; 0]);
    let r1 = rows
        .iter()
        .find(|r| r.pins.iter().any(|(des, n)| des == "R1" && n == "1"))
        .expect("R1.1 net");
    assert!(r1.designators.contains(&"R1".to_owned()));
    let with_wires = project.nets.iter().filter(|n| !n.wires.is_empty()).count();
    assert!(with_wires > 0, "some net carries a wire");
}

fn sheet(name: &str) -> Sheet {
    Sheet {
        name: name.into(),
        file_name: format!("{name}.sch"),
        ..Sheet::default()
    }
}

fn flat(sheets: Vec<Sheet>, board: Option<Board>) -> Design {
    let mut schematic = Schematic {
        sheets,
        ..Schematic::default()
    };
    schematic.build_instances();
    let mut d = Design::new(SourceFormat::KiCad, "test");
    d.schematic = Some(schematic);
    d.board = board;
    d
}

/// A board with the given parts, each pad `(designator, number, net)`.
fn board_of(pads: &[(&str, &str, &str)]) -> Board {
    let mut b = Board::default();
    for &(des, number, net) in pads {
        let ci = if let Some(i) = b.components.iter().position(|c| c.designator == des) {
            i
        } else {
            b.components.push(Component {
                designator: des.into(),
                ..Component::default()
            });
            b.components.len() - 1
        };
        let net = b.intern_net(net);
        b.pads.push(Pad {
            component: Some(ci),
            number: number.into(),
            net: Some(net),
            ..Pad::default()
        });
    }
    b
}

fn net_of(project: &Project, des: &str, number: &str) -> Option<String> {
    project
        .pins
        .iter()
        .find(|r| r.designator == des && r.number == number)
        .and_then(|r| r.schematic_net.clone())
}

fn codes(project: &Project, code: &str) -> Vec<String> {
    project
        .checks
        .iter()
        .filter(|c| c.code == code)
        .map(|c| c.message.clone())
        .collect()
}

#[test]
fn a_board_net_fed_by_two_schematic_nets_is_reported() {
    // CX7 (a): R1.2 and R2.1 are apart in the schematic but share a board net.
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    s.symbols
        .push(resistor("R2", "1k", p(30.0, 0.0), p(40.0, 0.0)));
    s.labels.push(label(LabelKind::Local, "A", p(10.0, 0.0)));
    s.labels.push(label(LabelKind::Local, "B", p(30.0, 0.0)));
    let board = board_of(&[
        ("R1", "1", "X"),
        ("R1", "2", "AB"),
        ("R2", "1", "AB"),
        ("R2", "2", "Y"),
    ]);
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    let found = codes(&project, "NET_JOINED");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("Board net AB"), "{found:?}");
}

#[test]
fn stacked_pins_under_a_no_connect_stay_apart() {
    // CX7 (b): two stacked pins of U8 under one no-connect marker; KiCad gives each its own
    // `unconnected-(…)` net on the board, so nothing is reported.
    let mut s = sheet("root");
    s.symbols.push(SchSymbol {
        designator: "U8".into(),
        value: "X".into(),
        pins: vec![
            Pin {
                name: "GL".into(),
                ..pin("10", p(0.0, 0.0))
            },
            Pin {
                name: "GL".into(),
                ..pin("11", p(0.0, 0.0))
            },
            pin("12", p(1.0, 0.0)),
        ],
        ..SchSymbol::default()
    });
    s.no_connects.push(p(0.0, 0.0));
    let board = board_of(&[
        ("U8", "10", "unconnected-(U8-GL-Pad10)"),
        ("U8", "11", "unconnected-(U8-GL-Pad11)"),
    ]);
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    let mismatches = project.net_mismatches();
    assert!(mismatches.is_empty(), "{mismatches:?}");
    assert!(project.nets.is_empty(), "{:?}", project.nets);
    assert_eq!(project.pins.len(), 3);
    for row in &project.pins {
        if row.number == "12" {
            // The schematic exports even this unmarked pin. It has no board pad.
            assert_eq!(row.schematic_net.as_deref(), Some("unconnected-(U8-Pad12)"));
            assert_eq!(row.board_net, None);
        } else {
            assert_eq!(row.schematic_net, row.board_net);
        }
    }
}

/// Root sheet with a bus sheet pin `bus_pin` into `child`, where R2.1 sits on a local label
/// `member`. In the root, R1.1 is on a local label `member` too.
fn bus_design(bus_pin: &str, member: &str, aliases: &[(&str, &[&str])]) -> Design {
    let mut root = sheet("root");
    root.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    root.labels
        .push(label(LabelKind::Local, member, p(0.0, 0.0)));
    root.sheet_symbols.push(SheetSymbol {
        name: "sub".into(),
        file_name: "child.sch".into(),
        uid: Some("s".into()),
        pins: vec![label(LabelKind::SheetPin, bus_pin, p(50.0, 50.0))],
        ..SheetSymbol::default()
    });
    for (name, members) in aliases {
        root.bus_aliases.insert(
            (*name).into(),
            members.iter().map(|m| (*m).to_owned()).collect(),
        );
    }
    let mut child = sheet("child");
    child
        .symbols
        .push(resistor("R2", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    child
        .labels
        .push(label(LabelKind::Local, member, p(0.0, 0.0)));
    child
        .labels
        .push(label(LabelKind::Hierarchical, bus_pin, p(50.0, 50.0)));
    flat(vec![root, child], None)
}

#[test]
fn group_buses_and_aliases_cross_sheet_pins() {
    // CX9: a group bus, a named group with an alias inside, and a bare alias.
    for (pin_name, member, aliases) in [
        ("{D_P D_N}", "D_N", &[][..]),
        (
            "HDMI{CLK USB}",
            "HDMI.D_N",
            &[("USB", &["D_P", "D_N"][..])][..],
        ),
        ("USB", "D_N", &[("USB", &["D_P", "D_N"][..])][..]),
        ("D[0..3]", "D2", &[][..]),
    ] {
        let project = Project::analyze(&bus_design(pin_name, member, aliases), None);
        let a = net_of(&project, "R1", "1");
        assert!(a.is_some(), "{pin_name}");
        assert_eq!(a, net_of(&project, "R2", "1"), "{pin_name}");
        // The bus chain is named by its strong driver, the child's hierarchical label (a
        // sheet pin is weak), and the root's member net, a neighbour of the sheet pin's bus,
        // takes that bus's member name, as KiCad names it.
        assert_eq!(
            a.as_deref(),
            Some(format!("/sub/{member}").as_str()),
            "{pin_name}"
        );
    }
}

#[test]
fn net_names_prefer_the_shallower_sheet_before_the_alphabet() {
    // CX10: the child's `/sub/A` sorts before the root's `/zz`, but the root is shallower,
    // so the net is `/zz` as KiCad names it.
    let mut root = sheet("root");
    root.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    root.labels.push(label(LabelKind::Local, "zz", p(0.0, 0.0)));
    root.sheet_symbols.push(SheetSymbol {
        name: "sub".into(),
        file_name: "child.sch".into(),
        uid: Some("s".into()),
        pins: vec![label(LabelKind::SheetPin, "P", p(0.0, 0.0))],
        ..SheetSymbol::default()
    });
    let mut child = sheet("child");
    child
        .symbols
        .push(resistor("R2", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    child
        .labels
        .push(label(LabelKind::Hierarchical, "P", p(0.0, 0.0)));
    child.labels.push(label(LabelKind::Local, "A", p(0.0, 0.0)));
    let project = Project::analyze(&flat(vec![root, child], None), None);
    assert_eq!(net_of(&project, "R2", "1").as_deref(), Some("/zz"));
    assert_eq!(net_of(&project, "R1", "1").as_deref(), Some("/zz"));
}

#[test]
fn board_only_and_unannotated_parts_raise_no_reconciliation_noise() {
    // CX13: a board-only logo, two unannotated `REF**` footprints, an unannotated symbol.
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    s.symbols
        .push(resistor("R?", "1k", p(0.0, 20.0), p(10.0, 20.0)));
    s.symbols
        .push(resistor("R?", "2k", p(0.0, 40.0), p(10.0, 40.0)));
    let mut board = Board::default();
    for (des, value, board_only) in [
        ("R1", "1k", false),
        ("LOGO1", "", true),
        ("REF**", "a", false),
        ("REF**", "b", false),
    ] {
        board.components.push(Component {
            designator: des.into(),
            value: value.into(),
            board_only,
            ..Component::default()
        });
    }
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    assert!(project.component("LOGO1").is_none());
    let ambiguous = codes(&project, "AMBIGUOUS_REFERENCE");
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
    let mismatches = codes(&project, "VALUE_MISMATCH");
    assert!(mismatches.is_empty(), "{mismatches:?}");
    let unmatched = codes(&project, "UNMATCHED_REFERENCE");
    assert!(
        unmatched.iter().all(|m| !m.contains("LOGO1")),
        "{unmatched:?}"
    );
}

#[test]
fn generated_net_names_show_the_board_name_when_one_to_one() {
    // CX14: R1.2–R2.1 are joined by a bare wire; the board calls that net `Net-(U1-CAP+)`.
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    s.symbols
        .push(resistor("R2", "1k", p(20.0, 0.0), p(30.0, 0.0)));
    s.wires.push(wire(p(10.0, 0.0), p(20.0, 0.0)));
    let board = board_of(&[("R1", "2", "Net-(U1-CAP+)"), ("R2", "1", "Net-(U1-CAP+)")]);
    let project = Project::analyze(&flat(vec![s.clone()], Some(board)), None);
    let rows = project.net_rows();
    let row = rows
        .iter()
        .find(|r| r.pins.contains(&("R1".into(), "2".into())))
        .unwrap();
    assert_eq!(row.name, "Net-(U1-CAP+)");
    assert_eq!(row.schematic_name.as_deref(), Some("Net-(R1-Pad2)"));
    // Without a board the generated name stays.
    let alone = Project::analyze(&flat(vec![s], None), None);
    assert!(alone.net_rows().iter().any(|r| r.name == "Net-(R1-Pad2)"));
}

#[test]
fn board_only_pads_join_the_row_shown_under_the_board_name() {
    // RM6-3: R2.3 has no symbol pin and TP1 is only on the board; both sit on the board net
    // that the generated schematic net `Net-(R1-Pad2)` is shown as.
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    s.symbols
        .push(resistor("R2", "1k", p(20.0, 0.0), p(30.0, 0.0)));
    s.wires.push(wire(p(10.0, 0.0), p(20.0, 0.0)));
    let board = board_of(&[
        ("R1", "2", "Net-(U1-CAP+)"),
        ("R2", "1", "Net-(U1-CAP+)"),
        ("R2", "3", "Net-(U1-CAP+)"),
        ("TP1", "1", "Net-(U1-CAP+)"),
    ]);
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    let rows = project.net_rows();
    let shown: Vec<_> = rows.iter().filter(|r| r.name == "Net-(U1-CAP+)").collect();
    assert_eq!(shown.len(), 1, "{shown:?}");
    let row = shown[0];
    assert_eq!(row.schematic_name.as_deref(), Some("Net-(R1-Pad2)"));
    assert_eq!(row.board_names, ["Net-(U1-CAP+)"]);
    let pins: Vec<(&str, &str)> = row
        .pins
        .iter()
        .map(|(d, n)| (d.as_str(), n.as_str()))
        .collect();
    assert_eq!(pins, [("R1", "2"), ("R2", "1"), ("R2", "3"), ("TP1", "1")]);
    let mut names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    names.sort_unstable();
    let count = names.len();
    names.dedup();
    assert_eq!(names.len(), count, "{names:?}");
}

#[test]
fn generated_names_are_unique_across_sheet_instances() {
    // CX3: one sheet placed twice without per-instance designators.
    let mut root = sheet("root");
    for (i, uid) in ["a", "b"].iter().enumerate() {
        root.sheet_symbols.push(SheetSymbol {
            name: format!("CH{i}"),
            file_name: "child.sch".into(),
            uid: Some((*uid).into()),
            ..SheetSymbol::default()
        });
    }
    let mut child = sheet("child");
    child
        .symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    child
        .symbols
        .push(resistor("R2", "1k", p(20.0, 0.0), p(30.0, 0.0)));
    child.wires.push(wire(p(10.0, 0.0), p(20.0, 0.0)));
    let project = Project::analyze(&flat(vec![root, child], None), None);
    let mut names: Vec<&str> = project.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    names.dedup();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn label_kinds_keep_their_scope() {
    // A `Local` label on a (local) power symbol stays on its sheet; `Global` and `Power`
    // join across sheets; an Altium-style port emitted as `Hierarchical` meets its sheet
    // entry (CX2, CX8, KS8).
    let mut root = sheet("root");
    root.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    root.labels
        .push(label(LabelKind::Local, "VCC", p(0.0, 0.0)));
    root.labels
        .push(label(LabelKind::Power, "GND", p(10.0, 0.0)));
    root.symbols
        .push(resistor("R3", "1k", p(0.0, 20.0), p(10.0, 20.0)));
    root.labels
        .push(label(LabelKind::Global, "SIG", p(0.0, 20.0)));
    root.sheet_symbols.push(SheetSymbol {
        name: "sub".into(),
        file_name: "child.sch".into(),
        uid: Some("s".into()),
        pins: vec![label(LabelKind::SheetPin, "PORT", p(10.0, 20.0))],
        ..SheetSymbol::default()
    });
    let mut child = sheet("child");
    child.symbols.push(SchSymbol {
        designator: "#PWR1".into(),
        power: true,
        pins: vec![pin("1", p(0.0, 0.0))],
        ..SchSymbol::default()
    });
    child
        .labels
        .push(label(LabelKind::Local, "VCC", p(0.0, 0.0)));
    child
        .symbols
        .push(resistor("R2", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    child
        .labels
        .push(label(LabelKind::Power, "GND", p(10.0, 0.0)));
    child
        .symbols
        .push(resistor("R4", "1k", p(0.0, 20.0), p(10.0, 20.0)));
    child
        .labels
        .push(label(LabelKind::Global, "SIG", p(0.0, 20.0)));
    child
        .labels
        .push(label(LabelKind::Hierarchical, "PORT", p(10.0, 20.0)));
    let project = Project::analyze(&flat(vec![root, child], None), None);
    assert_ne!(net_of(&project, "R1", "1"), net_of(&project, "R2", "1"));
    assert_eq!(net_of(&project, "R1", "2"), net_of(&project, "R2", "2"));
    assert_eq!(net_of(&project, "R1", "2").as_deref(), Some("GND"));
    assert_eq!(net_of(&project, "R3", "1"), net_of(&project, "R4", "1"));
    assert_eq!(net_of(&project, "R3", "2"), net_of(&project, "R4", "2"));
    assert!(project.component("#PWR1").is_none());
}

#[test]
fn a_wired_hidden_power_pin_still_joins_the_global_net() {
    // A hidden power-input pin of an ordinary symbol is a global power driver in KiCad, wired
    // or not (ERC only warns about the wired one): pic_programmer's legacy `VPP` symbols are
    // wired to C3, R7, Q2 and the board names that net `VPP`.
    use ecad_model::schematic::PinElectrical;
    let hidden = |at: Point| Pin {
        name: "VDD".into(),
        hidden: true,
        electrical: PinElectrical::PowerIn,
        ..pin("8", at)
    };
    let mut s = sheet("root");
    s.symbols.push(SchSymbol {
        designator: "U1".into(),
        pins: vec![hidden(p(0.0, 0.0))],
        ..SchSymbol::default()
    });
    s.symbols.push(SchSymbol {
        designator: "U2".into(),
        pins: vec![hidden(p(50.0, 0.0))],
        ..SchSymbol::default()
    });
    s.symbols.push(SchSymbol {
        designator: "U3".into(),
        pins: vec![hidden(p(100.0, 0.0))],
        ..SchSymbol::default()
    });
    s.symbols
        .push(resistor("R1", "1k", p(100.0, 10.0), p(100.0, 20.0)));
    s.wires.push(wire(p(100.0, 0.0), p(100.0, 10.0)));
    let project = Project::analyze(&flat(vec![s], None), None);
    assert_eq!(net_of(&project, "U1", "8").as_deref(), Some("VDD"));
    assert_eq!(net_of(&project, "U2", "8").as_deref(), Some("VDD"));
    assert_eq!(net_of(&project, "U3", "8").as_deref(), Some("VDD"));
    assert_eq!(net_of(&project, "R1", "1").as_deref(), Some("VDD"));
}

#[test]
fn a_large_flat_sheet_is_analysed_in_near_linear_time() {
    // CX31: 4000 parts of 8 pins on one sheet, each pin on its own wire stub. The quadratic
    // version took 7 s in a release build for this size.
    let mut s = sheet("root");
    for i in 0..4000 {
        let x = f64::from(i % 100) * 20.0;
        let y = f64::from(i / 100) * 20.0;
        let pins = (0..8)
            .map(|k| pin(&(k + 1).to_string(), p(x + f64::from(k), y)))
            .collect();
        s.symbols.push(SchSymbol {
            designator: format!("U{i}"),
            pins,
            ..SchSymbol::default()
        });
        for k in 0..8 {
            s.wires
                .push(wire(p(x + f64::from(k), y), p(x + f64::from(k), y + 5.0)));
        }
    }
    let start = std::time::Instant::now();
    let project = Project::analyze(&flat(vec![s], None), None);
    assert_eq!(project.components.len(), 4000);
    let _ = project.net_rows();
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

fn sheet_pin(name: &str, at: Point) -> NetLabel {
    label(LabelKind::SheetPin, name, at)
}

fn sheet_symbol(name: &str, pins: Vec<NetLabel>) -> SheetSymbol {
    SheetSymbol {
        name: name.into(),
        file_name: format!("{name}.sch"),
        uid: Some(name.into()),
        pins,
        ..SheetSymbol::default()
    }
}

/// A child sheet named `name` with a hierarchical label `bus` and R`n` on a local label
/// `member` (pin 1).
fn bus_child(name: &str, bus: &str, member: &str, designator: &str) -> Sheet {
    let mut child = sheet(name);
    child
        .symbols
        .push(resistor(designator, "1k", p(0.0, 0.0), p(10.0, 0.0)));
    child
        .labels
        .push(label(LabelKind::Local, member, p(0.0, 0.0)));
    child
        .labels
        .push(label(LabelKind::Hierarchical, bus, p(50.0, 50.0)));
    child
}

#[test]
fn text_markup_braces_are_not_bus_groups() {
    // jetson-agx-thor: `I2C_{CAM}{I2C}` is the group `I2C_{CAM}` of alias `I2C`, its members
    // `I2C_{CAM}.SCL`; the subscript braces are text markup.
    let mut root = sheet("root");
    root.bus_aliases
        .insert("I2C".into(), vec!["SCL".into(), "SDA".into()]);
    root.sheet_symbols.push(sheet_symbol(
        "csi",
        vec![sheet_pin("I2C_{CAM}{I2C}", p(0.0, 50.0))],
    ));
    root.sheet_symbols.push(sheet_symbol(
        "som",
        vec![sheet_pin("I2C_{CAM}{I2C}", p(100.0, 50.0))],
    ));
    root.buses.push(wire(p(0.0, 50.0), p(100.0, 50.0)));
    let a = bus_child("csi", "I2C_{CAM}{I2C}", "I2C_{CAM}.SCL", "R1");
    let b = bus_child("som", "I2C_{CAM}{I2C}", "I2C_{CAM}.SCL", "R2");
    let project = Project::analyze(&flat(vec![root, a, b], None), None);
    assert_eq!(
        net_of(&project, "R1", "1").as_deref(),
        Some("/csi/I2C_{CAM}.SCL")
    );
    assert_eq!(net_of(&project, "R1", "1"), net_of(&project, "R2", "1"));
}

#[test]
fn group_buses_of_different_names_meet_member_by_member() {
    // cm5_minima: the root joins `DPHY0_P{DPHY}` (into sheet `cm5`) and `DPHY0_C{DPHY}`
    // (into `dsi`) with one bus wire. KiCad matches group members by member name and names
    // the chain after the alphabetically first hierarchical label of equal depth.
    let mut root = sheet("root");
    root.sheet_symbols.push(sheet_symbol(
        "cm5",
        vec![sheet_pin("DPHY0_P{DPHY}", p(0.0, 50.0))],
    ));
    root.sheet_symbols.push(sheet_symbol(
        "dsi",
        vec![sheet_pin("DPHY0_C{DPHY}", p(100.0, 50.0))],
    ));
    root.buses.push(wire(p(0.0, 50.0), p(100.0, 50.0)));
    let mut cm5 = bus_child("cm5", "DPHY0_P{DPHY}", "DPHY0_P.C_N", "R1");
    cm5.bus_aliases
        .insert("DPHY".into(), vec!["C_P".into(), "C_N".into()]);
    let dsi = bus_child("dsi", "DPHY0_C{DPHY}", "DPHY0_C.C_N", "R2");
    let board = board_of(&[
        ("R1", "1", "/cm5/DPHY0_P.C_N"),
        ("R2", "1", "/cm5/DPHY0_P.C_N"),
    ]);
    let project = Project::analyze(&flat(vec![root, cm5, dsi], Some(board)), None);
    assert_eq!(
        net_of(&project, "R2", "1").as_deref(),
        Some("/cm5/DPHY0_P.C_N")
    );
    assert_eq!(net_of(&project, "R1", "1"), net_of(&project, "R2", "1"));
    let mismatches = project.net_mismatches();
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

#[test]
fn vector_buses_meet_by_position_and_take_the_strongest_name() {
    // video: the root bus carries the local label `DQ[0..7]` and the sheet pin `DPC[0..7]`;
    // the local label is the strongest driver, so the child's `DPC1` net is `/DQ1`.
    // vme-wren: `F[8..15]` meets a child's `F[0..7]` by position (`F8` ↔ child `F0`), and a
    // second child on its own bus labelled `F[0..7]` stays apart.
    let mut root = sheet("root");
    root.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    root.labels
        .push(label(LabelKind::Local, "DQ1", p(0.0, 0.0)));
    root.labels
        .push(label(LabelKind::Local, "DQ[0..7]", p(0.0, 50.0)));
    root.buses.push(wire(p(0.0, 50.0), p(100.0, 50.0)));
    root.sheet_symbols.push(sheet_symbol(
        "mux",
        vec![sheet_pin("DPC[0..7]", p(100.0, 50.0))],
    ));
    root.labels
        .push(label(LabelKind::Local, "F[8..15]", p(0.0, 80.0)));
    root.buses.push(wire(p(0.0, 80.0), p(100.0, 80.0)));
    root.labels
        .push(label(LabelKind::Local, "F[0..7]", p(0.0, 90.0)));
    root.buses.push(wire(p(0.0, 90.0), p(100.0, 90.0)));
    root.sheet_symbols.push(sheet_symbol(
        "drv1",
        vec![sheet_pin("F[0..7]", p(100.0, 80.0))],
    ));
    root.sheet_symbols.push(sheet_symbol(
        "drv0",
        vec![sheet_pin("F[0..7]", p(100.0, 90.0))],
    ));
    let mux = bus_child("mux", "DPC[0..7]", "DPC1", "R2");
    let drv1 = bus_child("drv1", "F[0..7]", "F0", "R3");
    let drv0 = bus_child("drv0", "F[0..7]", "F0", "R4");
    let project = Project::analyze(&flat(vec![root, mux, drv1, drv0], None), None);
    assert_eq!(net_of(&project, "R2", "1").as_deref(), Some("/DQ1"));
    assert_eq!(net_of(&project, "R1", "1"), net_of(&project, "R2", "1"));
    assert_eq!(net_of(&project, "R3", "1").as_deref(), Some("/F8"));
    assert_eq!(net_of(&project, "R4", "1").as_deref(), Some("/F0"));
}

#[test]
fn a_local_label_meets_a_power_net_of_its_name_on_the_same_sheet() {
    // openair-max: on the battery sheet a local label `BAT-` and `BAT-` power symbols name
    // one net, which KiCad calls `BAT-`; a `BAT-` label on another sheet stays local there.
    let mut root = sheet("root");
    root.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    root.labels
        .push(label(LabelKind::Power, "BAT-", p(10.0, 0.0)));
    root.symbols
        .push(resistor("R3", "1k", p(0.0, 20.0), p(10.0, 20.0)));
    root.labels
        .push(label(LabelKind::Local, "BAT-", p(10.0, 20.0)));
    root.sheet_symbols.push(sheet_symbol("bat", Vec::new()));
    let mut bat = sheet("bat");
    bat.symbols
        .push(resistor("R2", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    bat.labels
        .push(label(LabelKind::Local, "BAT-", p(10.0, 0.0)));
    bat.symbols
        .push(resistor("R4", "1k", p(0.0, 20.0), p(10.0, 20.0)));
    bat.labels
        .push(label(LabelKind::Power, "BAT-", p(10.0, 20.0)));
    let mut other = sheet("other");
    other
        .symbols
        .push(resistor("R5", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    other
        .labels
        .push(label(LabelKind::Local, "BAT-", p(10.0, 0.0)));
    root.sheet_symbols.push(sheet_symbol("other", Vec::new()));
    let project = Project::analyze(&flat(vec![root, bat, other], None), None);
    for r in ["R1", "R2", "R3", "R4"] {
        assert_eq!(net_of(&project, r, "2").as_deref(), Some("BAT-"), "{r}");
    }
    assert_eq!(net_of(&project, "R5", "2").as_deref(), Some("/other/BAT-"));
}

/// R1 (KS16, AS7): a variant changes fitting, BOM and board states, fields and the part itself,
/// the same way whichever reader filled it.
#[test]
fn a_selected_variant_changes_parts_bom_and_checks() {
    let mut d = design();
    // R9 is DNP on the board as drawn; the variant fits it again.
    d.board.as_mut().unwrap().components[3].do_not_populate = true;
    let mut v = Variant::new("Pilot");
    v.description = Some("pilot run".into());
    v.parts.insert(
        "R1".into(),
        VariantPart {
            fields: [
                ("Value".to_owned(), "4k7".to_owned()),
                ("MPN".to_owned(), "RC0603-4K7".to_owned()),
            ]
            .into(),
            ..VariantPart::default()
        },
    );
    v.parts.insert(
        "R2".into(),
        VariantPart {
            alternate: Some(AlternatePart {
                lib_id: "Device:R_Small".into(),
                library: None,
                footprint: Some("R_0402".into()),
                fields: [("Comment".to_owned(), "1k5".to_owned())].into(),
            }),
            exclude_from_bom: Some(true),
            ..VariantPart::default()
        },
    );
    v.part_mut("R3").exclude_from_board = Some(true);
    v.part_mut("R9").dnp = Some(false);
    d.variants.push(v);

    let base = Project::analyze(&d, None);
    let pilot = Project::analyze(&d, Some("pilot"));
    let c = |p: &Project, des: &str| p.component(des).unwrap().clone();

    assert_eq!(c(&base, "R1").value, "10k");
    assert_eq!(c(&pilot, "R1").value, "4k7");
    assert_eq!(c(&pilot, "R1").properties["MPN"], "RC0603-4K7");

    let r2 = c(&pilot, "R2");
    assert_eq!(
        (r2.lib_id.as_str(), r2.footprint.as_str(), r2.value.as_str()),
        ("Device:R_Small", "R_0402", "1k5")
    );
    assert!(r2.exclude_from_bom);
    assert!(c(&base, "R9").dnp && !c(&pilot, "R9").dnp);
    assert!(c(&pilot, "R3").exclude_from_board);

    let in_bom =
        |p: &Project, des: &str| p.bom.iter().any(|r| r.designators.iter().any(|d| d == des));
    assert!(in_bom(&base, "R2") && !in_bom(&pilot, "R2"));
    assert!(!in_bom(&base, "R9") && in_bom(&pilot, "R9"));
    assert!(
        pilot
            .bom
            .iter()
            .any(|r| r.value == "4k7" && r.designators == ["R1"])
    );
    // An unknown name analyses the design as drawn, and says so.
    let mut unknown = Project::analyze(&d, Some("nope"));
    assert_eq!(unknown.checks.remove(0).code, "UNKNOWN_VARIANT");
    assert_eq!(unknown, base);
}

/// R8 (KS20): a sheet used twice can show a different unit in each instance; pins and nets
/// follow the unit of the instance.
#[test]
fn each_sheet_instance_uses_its_own_unit() {
    let mut d = design();
    let sch = d.schematic.as_mut().unwrap();
    let r2 = &mut sch.sheets[1].symbols[0];
    r2.unit = 1;
    r2.instance_units.insert("/b".into(), 2);
    // Unit 2 has pins 3 and 4 at the same places.
    r2.other_units.push(UnitBody {
        unit: 2,
        graphics: Vec::new(),
        pins: vec![pin("3", p(0.0, 0.0)), pin("4", p(10.0, 0.0))],
    });
    let project = Project::analyze(&d, None);
    let numbers = |des: &str| -> Vec<String> {
        project
            .pins
            .iter()
            .filter(|r| r.designator == des)
            .map(|r| r.number.clone())
            .collect()
    };
    // /a shows R2 unit 1, /b shows R3 = unit 2.
    assert_eq!(numbers("R2"), ["1", "2"]);
    let r3 = numbers("R3");
    assert!(
        r3.contains(&"3".to_owned()) && r3.contains(&"4".to_owned()),
        "{r3:?}"
    );
    // Unit 2's pin 4 is on GND in instance /b.
    assert_eq!(net_of(&project, "R3", "4").as_deref(), Some("GND"));
}

/// KS16: a sheet used twice can fit its parts differently per instance as drawn (one
/// instance below a DNP sheet); the variant still applies on top.
#[test]
fn each_sheet_instance_keeps_its_own_fitting_states() {
    use ecad_model::schematic::PartStates;
    let mut d = design();
    let sch = d.schematic.as_mut().unwrap();
    sch.sheets[1].symbols[0].instance_states.insert(
        "/b".into(),
        PartStates {
            dnp: true,
            exclude_from_bom: true,
            exclude_from_board: false,
        },
    );
    let project = Project::analyze(&d, None);
    let row = |p: &Project, des: &str| {
        let r = p.components.iter().find(|c| c.designator == des).unwrap();
        (r.dnp, r.exclude_from_bom)
    };
    assert_eq!(row(&project, "R2"), (false, false));
    assert_eq!(row(&project, "R3"), (true, true));
    d.variants[0].part_mut("R3").dnp = Some(false);
    let fitted = Project::analyze(&d, Some("Lite"));
    assert_eq!(row(&fitted, "R3"), (false, true));
}

/// AS5 / CX3: an Altium multi-channel design as the Altium reader writes it. A
/// `Repeat(CH,1,3)` sheet symbol becomes three sheet symbols `CH1..CH3` of one child sheet;
/// each channel's `Repeat(Input)` entry sits on its own point (off the bus end) with a
/// hidden local label `Input<i>`, and the plain entry `Shared` stays on one point for all
/// three. Channel nets stay apart, the repeated port fans out one net per channel (the
/// connector breaks the `Input[1..3]` bus out with labels), the shared entry is common.
#[test]
fn repeated_channels_fan_out_repeated_ports_and_share_the_others() {
    let entry = Point::new(mm(40.0), mm(10.0));
    let shared_at = p(40.0, -10.0);
    let mut top = Sheet {
        name: "Top".into(),
        file_name: "Top.SchDoc".into(),
        ..Sheet::default()
    };
    let mut j1 = SchSymbol {
        designator: "J1".into(),
        value: "CONN".into(),
        ..SchSymbol::default()
    };
    for i in 1..=3 {
        let y = 30.0 - 5.0 * f64::from(i);
        j1.pins.push(pin(&i.to_string(), p(0.0, y)));
        top.wires.push(wire(p(0.0, y), p(10.0, y)));
        top.labels
            .push(label(LabelKind::Local, &format!("Input{i}"), p(10.0, y)));
    }
    j1.pins.push(pin("4", p(0.0, -10.0)));
    top.wires.push(wire(p(0.0, -10.0), shared_at));
    top.symbols.push(j1);
    // The bus drawn to the repeated entry ends on the original entry point.
    top.buses
        .push(wire(p(30.0, 10.0), Point::new(mm(40.0), mm(10.0))));
    top.labels
        .push(label(LabelKind::Local, "Input[1..3]", p(30.0, 10.0)));
    for k in 0..3_i64 {
        let at = Point::new(entry.x + k + 1, entry.y);
        let mut hidden = label(LabelKind::Local, &format!("Input{}", k + 1), at);
        hidden.text.visible = false;
        top.labels.push(hidden);
        top.sheet_symbols.push(SheetSymbol {
            name: format!("CH{}", k + 1),
            file_name: "Channel.SchDoc".into(),
            uid: Some(format!("CH{}", k + 1)),
            pins: vec![
                label(LabelKind::SheetPin, "Input", at),
                label(LabelKind::SheetPin, "Shared", shared_at),
            ],
            ..SheetSymbol::default()
        });
    }
    let mut channel = Sheet {
        name: "Channel".into(),
        file_name: "Channel.SchDoc".into(),
        ..Sheet::default()
    };
    let mut r1 = resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0));
    let mut r2 = resistor("R2", "2k", p(20.0, 0.0), p(30.0, 0.0));
    for i in 1..=3 {
        r1.instance_designators
            .insert(format!("/CH{i}"), format!("R1_CH{i}"));
        r2.instance_designators
            .insert(format!("/CH{i}"), format!("R2_CH{i}"));
    }
    channel.symbols.extend([r1, r2]);
    channel.labels.extend([
        label(LabelKind::Hierarchical, "Input", p(0.0, 0.0)),
        label(LabelKind::Local, "Mid", p(10.0, 0.0)),
        label(LabelKind::Local, "Mid", p(20.0, 0.0)),
        label(LabelKind::Hierarchical, "Shared", p(30.0, 0.0)),
    ]);
    let mut schematic = Schematic {
        sheets: vec![top, channel],
        ..Schematic::default()
    };
    schematic.build_instances();
    let paths: Vec<&str> = schematic
        .instances
        .iter()
        .map(|i| i.path.as_str())
        .collect();
    assert_eq!(paths, ["/", "/CH1", "/CH2", "/CH3"]);
    let mut d = Design::new(SourceFormat::Altium, "channels");
    d.schematic = Some(schematic);
    let project = Project::analyze(&d, None);
    let net = |des: &str, number: &str| {
        net_of(&project, des, number).unwrap_or_else(|| panic!("{des}.{number} has no net"))
    };
    for i in 1..=3 {
        // Channel i's input is connector pin i, through `Input<i>` only.
        assert_eq!(
            net(&format!("R1_CH{i}"), "1"),
            net("J1", &i.to_string()),
            "CH{i}"
        );
        // Each channel's inner net is its own.
        assert_eq!(
            net(&format!("R1_CH{i}"), "2"),
            net(&format!("R2_CH{i}"), "1")
        );
        // The shared entry joins every channel to J1.4.
        assert_eq!(net(&format!("R2_CH{i}"), "2"), net("J1", "4"), "CH{i}");
    }
    let inputs: BTreeSet<String> = (1..=3).map(|i| net(&format!("R1_CH{i}"), "1")).collect();
    let inner: BTreeSet<String> = (1..=3).map(|i| net(&format!("R1_CH{i}"), "2")).collect();
    assert_eq!(inputs.len(), 3, "{inputs:?}");
    assert_eq!(inner.len(), 3, "{inner:?}");
    assert!(inputs.is_disjoint(&inner), "{inputs:?} {inner:?}");
    assert_ne!(net("J1", "4"), net("J1", "1"));
}

/// MD1: each unannotated placement is its own part, and a copy-pasted annotated part is
/// reported.
#[test]
fn unannotated_placements_count_apart_and_duplicates_are_reported() {
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R?", "10k", p(0.0, 0.0), p(10.0, 0.0)));
    s.symbols
        .push(resistor("R?", "10k", p(0.0, 20.0), p(10.0, 20.0)));
    s.symbols
        .push(resistor("R1", "1k", p(0.0, 40.0), p(10.0, 40.0)));
    s.symbols
        .push(resistor("R1", "1k", p(0.0, 60.0), p(10.0, 60.0)));
    let project = Project::analyze(&flat(vec![s], None), None);
    let des: Vec<&str> = project
        .components
        .iter()
        .map(|c| c.designator.as_str())
        .collect();
    assert_eq!(des, ["R1", "R?", "R?"]);
    let tenk = project.bom.iter().find(|r| r.value == "10k").unwrap();
    assert_eq!(tenk.quantity, 2);
    assert_eq!(
        codes(&project, "DUPLICATE_REFERENCE"),
        ["R1 is placed more than once in the schematic."]
    );
    let ambiguous = codes(&project, "AMBIGUOUS_REFERENCE");
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
}

/// MD3: what lies inside an Altium compile mask is not compiled.
#[test]
fn compile_masked_symbols_wires_and_labels_are_left_out() {
    use ecad_model::geometry::{Contour, Fill, Polygon, Shape, Stroke};
    use ecad_model::schematic::{SchArea, SchAreaKind, SchGraphic};
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R1", "10k", p(0.0, 0.0), p(10.0, 0.0)));
    s.symbols.push(SchSymbol {
        position: p(55.0, 0.0),
        ..resistor("R2", "10k", p(50.0, 0.0), p(60.0, 0.0))
    });
    // R1 pin 2 to R2 pin 1 through a wire whose second half lies in the mask; a masked
    // label would otherwise name the net.
    s.wires.push(wire(p(10.0, 0.0), p(45.0, 0.0)));
    s.wires.push(wire(p(45.0, 0.0), p(50.0, 0.0)));
    s.labels
        .push(label(LabelKind::Local, "MASKED", p(48.0, 0.0)));
    let (a, b) = (p(40.0, -10.0), p(70.0, 10.0));
    s.areas.push(SchArea {
        kind: SchAreaKind::CompileMask,
        graphic: SchGraphic {
            shape: Shape::Rect {
                min: a,
                max: b,
                corner_radius: 0,
            },
            stroke: Stroke::default(),
            fill: Fill::None,
        },
        region: Polygon::simple(Contour::rect(a, b)),
        parameters: BTreeMap::new(),
        collapsed: false,
    });
    let board = board_of(&[("R1", "1", "A"), ("R1", "2", "B")]);
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    assert!(project.component("R2").is_none());
    assert_eq!(project.bom[0].quantity, 1);
    let unmatched = codes(&project, "UNMATCHED_REFERENCE");
    assert!(unmatched.is_empty(), "{unmatched:?}");
    assert!(
        project.nets.iter().all(|n| n.name != "/MASKED"),
        "{:?}",
        project.nets
    );
    assert_eq!(net_of(&project, "R1", "2"), None);
}

/// MD8: two separate nets of one instance never share a generated name.
#[test]
fn generated_names_stay_unique_within_one_instance() {
    let mut s = sheet("root");
    for y in [0.0, 20.0] {
        s.symbols.push(resistor("R?", "10k", p(0.0, y), p(10.0, y)));
        s.symbols.push(resistor("C?", "1u", p(20.0, y), p(30.0, y)));
        s.wires.push(wire(p(10.0, y), p(20.0, y)));
    }
    let project = Project::analyze(&flat(vec![s], None), None);
    let names: BTreeSet<&str> = project.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert_eq!(project.net_rows().len(), 2);
}

/// M4-2: designators without a digit (`ANT`, `BT`) are ordinary names and match across
/// schematic and board.
#[test]
fn digitless_designators_match_between_schematic_and_board() {
    let mut s = sheet("root");
    for (i, des) in ["ANT", "BT", "R1"].into_iter().enumerate() {
        let y = 20.0 * i as f64;
        s.symbols.push(resistor(des, "x", p(0.0, y), p(10.0, y)));
    }
    let board = board_of(&[("ANT", "1", "A"), ("BT", "1", "B"), ("R1", "1", "C")]);
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    let rows: Vec<_> = project
        .components
        .iter()
        .map(|c| (c.designator.as_str(), c.reconciliation))
        .collect();
    assert_eq!(
        rows,
        [
            ("ANT", Reconciliation::Matched),
            ("BT", Reconciliation::Matched),
            ("R1", Reconciliation::Matched)
        ]
    );
    let unmatched = codes(&project, "UNMATCHED_REFERENCE");
    assert!(unmatched.is_empty(), "{unmatched:?}");
    let quantity: usize = project.bom.iter().map(|r| r.quantity).sum();
    assert_eq!(quantity, 3);
}

/// M4-3: a collapsed compile mask is Altium's "Collapsed and Disabled": it masks nothing.
#[test]
fn a_collapsed_compile_mask_compiles_what_it_covers() {
    use ecad_model::geometry::{Contour, Fill, Polygon, Shape, Stroke};
    use ecad_model::schematic::{SchArea, SchAreaKind, SchGraphic};
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R1", "10k", p(0.0, 0.0), p(10.0, 0.0)));
    let (a, b) = (p(-10.0, -10.0), p(20.0, 10.0));
    s.areas.push(SchArea {
        kind: SchAreaKind::CompileMask,
        graphic: SchGraphic {
            shape: Shape::Rect {
                min: a,
                max: b,
                corner_radius: 0,
            },
            stroke: Stroke::default(),
            fill: Fill::None,
        },
        region: Polygon::simple(Contour::rect(a, b)),
        parameters: BTreeMap::new(),
        collapsed: true,
    });
    let board = board_of(&[("R1", "1", "A"), ("R1", "2", "B")]);
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    assert_eq!(
        project.component("R1").map(|c| c.reconciliation),
        Some(Reconciliation::Matched)
    );
}

/// M4-7: a symbol's `lib:name` footprint and the board's bare `name` are one BOM line.
#[test]
fn bom_groups_library_qualified_and_bare_footprints() {
    let mut s = sheet("root");
    s.symbols.push(SchSymbol {
        footprint: Some("Resistor_SMD:R_0603".into()),
        ..resistor("R1", "10k", p(0.0, 0.0), p(10.0, 0.0))
    });
    s.symbols.push(SchSymbol {
        footprint: None,
        ..resistor("R2", "10k", p(0.0, 20.0), p(10.0, 20.0))
    });
    let mut board = board_of(&[("R1", "1", "A"), ("R2", "1", "B"), ("R3", "1", "C")]);
    for c in &mut board.components {
        c.value = "10k".into();
        c.footprint = "R_0603".into();
    }
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    assert_eq!(project.bom.len(), 1, "{:?}", project.bom);
    assert_eq!(project.bom[0].designators, ["R1", "R2", "R3"]);
    assert_eq!(project.bom[0].footprint, "Resistor_SMD:R_0603");
}

#[test]
fn harness_members_cross_a_pair_of_sheet_entries_without_shorting_the_trunk() {
    use ecad_model::schematic::{HarnessConnector, HarnessEntry};
    let port = |kind, name: &str, at| {
        let mut l = label(kind, name, at);
        l.parameters.insert("HarnessType".into(), "Pair".into());
        l
    };
    let mut root = sheet("root");
    root.harnesses.push(wire(p(0., 0.), p(20., 0.)));
    let mut children = Vec::new();
    for (name, x, device, port_name) in [("a", 0., "J1", "Input"), ("b", 15., "J2", "Output")] {
        root.sheet_symbols.push(SheetSymbol {
            name: name.into(),
            file_name: format!("{name}.sch"),
            pins: vec![port(LabelKind::SheetPin, port_name, p(x, 0.))],
            ..SheetSymbol::default()
        });
        let mut s = sheet(name);
        s.labels
            .push(port(LabelKind::Hierarchical, port_name, p(0., 0.)));
        s.harnesses.push(wire(p(0., 0.), p(10., 0.)));
        let mut entries = vec![
            HarnessEntry {
                name: "A".into(),
                position: p(20., 0.),
            },
            HarnessEntry {
                name: "B".into(),
                position: p(20., 10.),
            },
        ];
        if name == "b" {
            entries.reverse();
        }
        s.harness_connectors.push(HarnessConnector {
            harness_type: "Pair".into(),
            position: p(10., 0.),
            entries,
        });
        s.symbols
            .push(resistor(device, "x", p(30., 0.), p(30., 10.)));
        for (y, signal) in [(0., "CLK"), (10., "DATA")] {
            s.wires.push(wire(p(20., y), p(30., y)));
            if name == "a" {
                s.labels.push(label(LabelKind::Local, signal, p(25., y)));
            }
        }
        children.push(s);
    }
    let board = board_of(&[
        ("J1", "1", "CLK"),
        ("J1", "2", "DATA"),
        ("J2", "1", "CLK"),
        ("J2", "2", "DATA"),
    ]);
    let mut design = flat([root].into_iter().chain(children).collect(), Some(board));
    design.source.format = SourceFormat::Altium;
    let project = Project::analyze(&design, None);
    assert_eq!(project.nets.len(), 2);
    for row in &project.pins {
        assert_eq!(row.schematic_net, row.board_net, "{row:?}");
    }
    let mismatches = project.net_mismatches();
    assert!(mismatches.is_empty(), "{mismatches:?}");
    // A sheet pin with a different type must not match by name alone.
    design.schematic.as_mut().unwrap().sheets[0].sheet_symbols[1].pins[0]
        .parameters
        .insert("HarnessType".into(), "Other".into());
    let project = Project::analyze(&design, None);
    assert_eq!(net_of(&project, "J2", "1"), None);
}

#[test]
fn logical_pin_pairs_with_every_mapped_pad_and_keeps_its_own_number_for_naming() {
    let mut s = sheet("top");
    let mut a = resistor("A1", "1k", p(0., 0.), p(10., 0.));
    a.pins[0].pad_numbers = vec!["5".into(), "7".into()];
    s.symbols.push(a);
    s.symbols.push(resistor("R2", "1k", p(0., 0.), p(20., 0.)));
    let name = "Net-(A1-Pad1)";
    let board = board_of(&[("A1", "5", name), ("A1", "7", name), ("R2", "1", name)]);
    let project = Project::analyze(&flat(vec![s], Some(board)), None);
    for n in ["5", "7"] {
        assert_eq!(net_of(&project, "A1", n).as_deref(), Some(name));
    }
    assert!(
        !project
            .pins
            .iter()
            .any(|r| r.designator == "A1" && r.number == "1")
    );
}

#[test]
fn automatic_net_names_use_the_source_tools_pin_priority_and_ordering() {
    let mut s = sheet("top");
    let mut a = resistor("U102", "x", p(0., 0.), p(10., 0.));
    a.pins[0].name = "CAP+".into();
    s.symbols.push(a);
    s.symbols.push(resistor("C105", "x", p(0., 0.), p(20., 0.)));
    s.symbols
        .push(resistor("R103", "x", p(0., 10.), p(10., 10.)));
    s.symbols
        .push(resistor("R21", "x", p(0., 10.), p(20., 10.)));
    let mut d = flat(vec![s], None);
    let k = Project::analyze(&d, None);
    assert_eq!(net_of(&k, "C105", "1").as_deref(), Some("Net-(U102-CAP+)"));
    assert_eq!(net_of(&k, "R21", "1").as_deref(), Some("Net-(R103-Pad1)"));
    d.source.format = SourceFormat::Altium;
    let a = Project::analyze(&d, None);
    assert_eq!(net_of(&a, "C105", "1").as_deref(), Some("NetC105_1"));
    assert_eq!(net_of(&a, "R21", "1").as_deref(), Some("NetR21_1"));
}

#[test]
fn kicad_names_named_and_unnamed_unit_pins_like_the_netlist() {
    let mut s = sheet("top");
    let mut driver = resistor("U4", "x", p(0., 0.), p(10., 0.));
    driver.unit_count = 3;
    driver.unit = 3;
    driver.pins[0].name = "SIGNAL".into();
    s.symbols.push(driver);
    s.symbols.push(resistor("Z1", "x", p(0., 0.), p(10., 0.)));
    let project = Project::analyze(&flat(vec![s], None), None);
    assert_eq!(
        net_of(&project, "U4", "1").as_deref(),
        Some("Net-(U4C-SIGNAL)")
    );
    assert_eq!(
        net_of(&project, "U4", "2").as_deref(),
        Some("Net-(U4-Pad2)")
    );
}

#[test]
fn kicad_names_after_a_real_pin_even_with_a_power_flag() {
    let mut s = sheet("top");
    let mut driver = resistor("U4", "x", p(0., 0.), p(10., 0.));
    driver.pins[0].name = "SIGNAL".into();
    s.symbols.push(driver);
    s.symbols.push(resistor("Z1", "x", p(0., 0.), p(10., 0.)));
    s.symbols.push(SchSymbol {
        designator: "#FLG03".into(),
        pins: vec![Pin {
            name: "FLAG".into(),
            ..pin("1", p(0., 0.))
        }],
        ..SchSymbol::default()
    });
    let project = Project::analyze(&flat(vec![s], None), None);
    assert_eq!(
        net_of(&project, "U4", "1").as_deref(),
        Some("Net-(U4-SIGNAL)")
    );
}

#[test]
fn kicad_distinguishes_pins_with_no_number() {
    let mut s = sheet("top");
    s.symbols.push(SchSymbol {
        designator: "U6".into(),
        pins: vec![
            Pin {
                name: "IN".into(),
                ..pin("", p(0., 0.))
            },
            pin("", p(10., 0.)),
        ],
        ..SchSymbol::default()
    });
    let project = Project::analyze(&flat(vec![s], None), None);
    let names: BTreeSet<_> = project
        .pins
        .iter()
        .filter_map(|row| row.schematic_net.as_deref())
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(["unconnected-(U6-IN-Pad)", "unconnected-(U6-Pad)"])
    );
}

#[test]
fn kicad_names_isolated_pins_without_adding_wired_nets() {
    let mut s = sheet("top");
    let mut driver = resistor("U4", "x", p(0., 0.), p(10., 0.));
    driver.unit_count = 3;
    driver.unit = 3;
    driver.pins[0].name = "SIGNAL".into();
    driver.pins.push(Pin {
        name: "NC".into(),
        electrical: ecad_model::schematic::PinElectrical::NoConnect,
        ..pin("3", p(20., 0.))
    });
    driver.pins.push(Pin {
        name: "IN".into(),
        ..pin("", p(30., 0.))
    });
    s.symbols.push(driver);
    s.no_connects.push(p(0., 0.));
    let project = Project::analyze(&flat(vec![s], None), None);
    assert_eq!(project.nets, []);
    for (number, expected) in [
        ("1", "unconnected-(U4C-SIGNAL-Pad1)"),
        ("2", "unconnected-(U4-Pad2)"),
        ("3", "unconnected-(U4C-NC-Pad3)"),
        ("", "unconnected-(U4C-IN-Pad)"),
    ] {
        assert_eq!(net_of(&project, "U4", number).as_deref(), Some(expected));
    }
}

#[test]
fn kicad_uses_unit_letters_and_disambiguates_repeated_pin_names() {
    let mut s = sheet("top");
    let mut driver = resistor("U1", "x", p(0., 0.), p(10., 0.));
    driver.unit_count = 2;
    driver.unit = 2;
    for pin in &mut driver.pins {
        pin.name = "D".into();
    }
    s.symbols.push(driver);
    s.symbols.push(resistor("Z2", "x", p(0., 0.), p(10., 0.)));
    let mut d = flat(vec![s], None);
    let project = Project::analyze(&d, None);
    assert_eq!(
        net_of(&project, "U1", "2").as_deref(),
        Some("Net-(U1B-D-Pad2)")
    );
    d.schematic.as_mut().unwrap().sheets[0].symbols[1].pins[0].name = "IN".into();
    let project = Project::analyze(&d, None);
    assert_eq!(net_of(&project, "U1", "1").as_deref(), Some("Net-(Z2-IN)"));
}

#[test]
fn hidden_power_uses_the_saved_connect_to_net_over_the_pin_name() {
    let mut s = sheet("top");
    let mut driver = resistor("U1", "x", p(0., 0.), p(10., 0.));
    let pin = &mut driver.pins[0];
    pin.electrical = ecad_model::schematic::PinElectrical::PowerIn;
    pin.hidden = true;
    pin.name = "VCC".into();
    pin.hidden_net = Some("VDD".into());
    s.symbols.push(driver);
    s.symbols.push(resistor("R1", "x", p(50., 0.), p(60., 0.)));
    s.labels.push(label(LabelKind::Power, "VDD", p(50., 0.)));
    s.labels.push(label(LabelKind::Power, "VCC", p(60., 0.)));
    let mut design = flat(vec![s], None);
    design.source.format = SourceFormat::Altium;
    let project = Project::analyze(&design, None);
    assert_eq!(net_of(&project, "U1", "1").as_deref(), Some("VDD"));
    assert_eq!(net_of(&project, "R1", "2").as_deref(), Some("VCC"));
}

#[test]
fn an_untyped_harness_passes_through_an_intermediate_sheet() {
    use ecad_model::schematic::{HarnessConnector, HarnessEntry};
    let mut top = sheet("root");
    top.harnesses.push(wire(p(0., 0.), p(10., 0.)));
    let mut port = label(LabelKind::SheetPin, "LINK", p(0., 0.));
    port.parameters.insert("HarnessType".into(), "Pair".into());
    for (name, x, typed) in [("a", 0., true), ("b", 10., false)] {
        let mut pin = port.clone();
        if !typed {
            pin.parameters.clear();
        }
        pin.text.position = p(x, 0.);
        top.sheet_symbols.push(SheetSymbol {
            name: name.into(),
            file_name: format!("{name}.sch"),
            pins: vec![pin],
            ..SheetSymbol::default()
        });
    }
    let mut sheets = vec![top];
    for name in ["a", "b"] {
        let mut s = sheet(name);
        let mut l = port.clone();
        l.kind = LabelKind::Hierarchical;
        s.labels.push(l);
        s.harnesses.push(wire(p(0., 0.), p(5., 0.)));
        s.harness_connectors.push(HarnessConnector {
            position: p(5., 0.),
            harness_type: "Pair".into(),
            entries: vec![HarnessEntry {
                name: "CLK".into(),
                position: p(20., 0.),
            }],
        });
        s.symbols.push(resistor(
            if name == "a" { "R1" } else { "R2" },
            "x",
            p(20., 0.),
            p(30., 0.),
        ));
        sheets.push(s);
    }
    let mut d = flat(sheets, None);
    d.source.format = SourceFormat::Altium;
    let project = Project::analyze(&d, None);
    assert_eq!(project.nets.len(), 1);
    assert_eq!(project.nets[0].pins.len(), 2);
}

#[test]
fn an_altium_power_port_connected_to_a_child_port_stays_local_to_that_sheet() {
    let mut top = sheet("root");
    top.symbols.push(resistor("R1", "x", p(0., 0.), p(10., 0.)));
    top.labels.push(label(LabelKind::Power, "VDD", p(0., 0.)));
    top.labels
        .push(label(LabelKind::Local, "Enable", p(10., 0.)));
    top.sheet_symbols.push(SheetSymbol {
        name: "child".into(),
        file_name: "child.sch".into(),
        pins: vec![label(LabelKind::SheetPin, "P", p(10., 0.))],
        ..SheetSymbol::default()
    });
    let mut child = sheet("child");
    child.labels.push(label(LabelKind::Power, "VDD", p(5., 0.)));
    child
        .labels
        .push(label(LabelKind::Power, "VDD", p(20., 0.)));
    child
        .labels
        .push(label(LabelKind::Hierarchical, "P", p(0., 0.)));
    child.wires.push(wire(p(0., 0.), p(10., 0.)));
    child
        .symbols
        .push(resistor("R2", "x", p(20., 0.), p(30., 0.)));
    let mut d = flat(vec![top, child], None);
    d.source.format = SourceFormat::Altium;
    let project = Project::analyze(&d, None);
    assert_eq!(net_of(&project, "R1", "1").as_deref(), Some("VDD"));
    assert_eq!(net_of(&project, "R2", "1").as_deref(), Some("Enable"));
}

#[test]
fn altium_room_labels_compete_by_compiled_name_and_keep_placed_spelling() {
    let mut root = sheet("root");
    let mut leaf = sheet("leaf");
    leaf.symbols.push(resistor("R1", "x", p(0., 0.), p(1., 0.)));
    leaf.labels.push(label(LabelKind::Local, "IO", p(0., 0.)));
    leaf.labels
        .push(label(LabelKind::Hierarchical, "P", p(0., 0.)));
    for (n, x) in [("A", 0.), ("B", 10.)] {
        root.sheet_symbols.push(SheetSymbol {
            name: n.into(),
            uid: Some(n.into()),
            file_name: "leaf.sch".into(),
            pins: vec![label(LabelKind::SheetPin, "P", p(x, 0.))],
            ..SheetSymbol::default()
        });
        root.labels
            .push(label(LabelKind::Local, &format!("Port{n}"), p(x, 0.)));
    }
    leaf.symbols[0]
        .instance_designators
        .insert("/B".into(), "R2".into());
    let board = board_of(&[("R1", "1", "IO_a"), ("R2", "1", "DIFFERENT")]);
    let mut d = flat(vec![root, leaf], Some(board));
    d.source.format = SourceFormat::Altium;
    let project = Project::analyze(&d, None);
    assert_eq!(net_of(&project, "R1", "1").as_deref(), Some("IO_a"));
    assert_eq!(net_of(&project, "R2", "1").as_deref(), Some("IO_B"));
}

#[test]
fn altium_unique_parent_label_beats_a_reused_local_supply_name() {
    let mut root = sheet("root");
    for (x, name, reference) in [(0., "PIO2", "R1"), (10., "PIO3", "R2")] {
        root.labels.push(label(LabelKind::Local, name, p(x, 0.)));
        root.sheet_symbols.push(SheetSymbol {
            name: name.into(),
            file_name: format!("{name}.sch"),
            pins: vec![label(LabelKind::SheetPin, "VDD", p(x, 0.))],
            ..SheetSymbol::default()
        });
        root.symbols
            .push(resistor(reference, "x", p(x, 0.), p(x, 1.)));
    }
    let mut sheets = vec![root];
    for name in ["PIO2", "PIO3"] {
        let mut supply = sheet(name);
        supply
            .labels
            .push(label(LabelKind::Power, "VDD", p(0., 0.)));
        supply
            .labels
            .push(label(LabelKind::Hierarchical, "VDD", p(0., 0.)));
        sheets.push(supply);
    }
    let mut d = flat(sheets, None);
    d.source.format = SourceFormat::Altium;
    let project = Project::analyze(&d, None);
    assert_eq!(net_of(&project, "R1", "1").as_deref(), Some("PIO2"));
    assert_eq!(net_of(&project, "R2", "1").as_deref(), Some("PIO3"));
}

#[test]
fn altium_sheet_entry_case_does_not_split_a_child_supply() {
    let mut d = design();
    let sch = d.schematic.as_mut().unwrap();
    sch.sheets[0].sheet_symbols[0].pins[0].text.text = "EN_REF".into();
    sch.sheets[0].sheet_symbols[1].pins[0].text.text = "EN_REF".into();
    sch.sheets[0]
        .labels
        .push(label(LabelKind::Power, "VREF", p(10., 0.)));
    sch.sheets[1].labels[0].text.text = "EN_Ref".into();
    d.board = Some(board_of(&[("R1", "2", "VREF"), ("R2", "1", "VREF")]));

    // KiCad distinguishes the names, so do not bridge its sheet boundary.
    let kicad = Project::analyze(&d, None);
    assert_eq!(kicad.net_mismatches().len(), 1);
    d.source.format = SourceFormat::Altium;
    let altium = Project::analyze(&d, None);
    let mismatches = altium.net_mismatches();
    assert!(mismatches.is_empty(), "{mismatches:?}");
    assert_eq!(net_of(&altium, "R2", "1").as_deref(), Some("VREF"));
    assert_ne!(net_of(&altium, "R3", "1").as_deref(), Some("VREF"));
    assert_eq!(d.schematic.unwrap().sheets[1].labels[0].text.text, "EN_Ref");
}

#[test]
fn hierarchy_navigation_uses_the_same_unique_port_spelling_in_both_directions() {
    use ecad_project::{LabelRef, label_links};
    let mut design = design();
    let sch = design.schematic.as_mut().unwrap();
    sch.sheets[1].labels[0].text.text = "Out".into();
    let entry = LabelRef::SheetPin { sheet: 0, pin: 0 };
    let port = LabelRef::Label { label: 0 };
    let exact = label_links(&design, 0, entry);
    assert!(exact.is_empty(), "{exact:?}");
    design.source.format = SourceFormat::Altium;
    assert_eq!(label_links(&design, 1, port), [(0, entry)]);
    assert_eq!(label_links(&design, 0, entry), [(1, port)]);

    // Distinct spellings on either side cannot silently short signals.
    let alt = label(LabelKind::SheetPin, "out", p(50., 0.));
    let sch = design.schematic.as_mut().unwrap();
    sch.sheets[0].sheet_symbols[0].pins.push(alt);
    let ambiguous = label_links(&design, 1, port);
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
    let sch = design.schematic.as_mut().unwrap();
    sch.sheets[0].sheet_symbols[0].pins.pop();
    sch.sheets[1]
        .labels
        .push(label(LabelKind::Hierarchical, "out", p(50., 0.)));
    let ambiguous = label_links(&design, 0, entry);
    assert!(ambiguous.is_empty(), "{ambiguous:?}");
    let sch = design.schematic.as_mut().unwrap();
    sch.sheets[1].labels[0].text.text = "OUT".into();
    assert_eq!(label_links(&design, 0, entry), [(1, port)]);
}

/// AS5-4: `labels_name_nets_before_power` decides between a local label and a power port on
/// one net: the label with it (Altium's default), the power port without (KiCad's rule).
/// Global labels win either way.
#[test]
fn net_labels_can_name_nets_ahead_of_power_ports() {
    let analyse = |labels_first: bool, global: bool| {
        let mut s = sheet("root");
        s.symbols
            .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
        s.wires.push(wire(p(0.0, 0.0), p(0.0, 10.0)));
        s.labels.push(label(LabelKind::Local, "AGND", p(0.0, 5.0)));
        s.labels.push(label(LabelKind::Power, "GND", p(0.0, 10.0)));
        if global {
            s.labels
                .push(label(LabelKind::Global, "SHIELD", p(0.0, 0.0)));
        }
        let mut d = flat(vec![s], None);
        d.source.format = SourceFormat::Altium;
        d.schematic.as_mut().unwrap().labels_name_nets_before_power = labels_first;
        let project = Project::analyze(&d, None);
        net_of(&project, "R1", "1")
    };
    assert_eq!(analyse(false, false).as_deref(), Some("GND"));
    assert_eq!(analyse(true, false).as_deref(), Some("AGND"));
    assert_eq!(analyse(true, true).as_deref(), Some("SHIELD"));
    assert_eq!(analyse(false, true).as_deref(), Some("SHIELD"));
}

/// KS6-8: a KiCad local power symbol (its hidden label is `Local` with a power shape) names
/// its net ahead of a local label, after a global power name (KiCad: `LOCAL_POWER_PIN` between
/// `GLOBAL_POWER_PIN` and `LOCAL_LABEL`). Altium keeps its own order for the same labels.
#[test]
fn local_power_outranks_a_local_label() {
    let analyse = |format: SourceFormat, global_power: bool| {
        let mut s = sheet("root");
        s.symbols
            .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
        s.wires.push(wire(p(0.0, 0.0), p(0.0, 10.0)));
        s.labels.push(label(LabelKind::Local, "ABC", p(0.0, 5.0)));
        let mut power = label(LabelKind::Local, "VLOC", p(0.0, 10.0));
        power.shape = LabelShape::PowerBar;
        power.text.visible = false;
        s.labels.push(power);
        if global_power {
            s.labels.push(label(LabelKind::Power, "VCC", p(0.0, 0.0)));
        }
        let mut d = flat(vec![s], None);
        d.source.format = format;
        let project = Project::analyze(&d, None);
        net_of(&project, "R1", "1")
    };
    assert_eq!(
        analyse(SourceFormat::KiCad, false).as_deref(),
        Some("/VLOC")
    );
    assert_eq!(analyse(SourceFormat::KiCad, true).as_deref(), Some("VCC"));
    // Altium: a local power port and a net label of the same rank, so the first name wins.
    assert_eq!(analyse(SourceFormat::Altium, false).as_deref(), Some("ABC"));
}

/// One sheet with R1 and R2 on a wire, a port `PORTNAME` on it and, when `net_label`, a net
/// label `SIG`; `power` adds a power port `PWR`.
fn port_probe(ports_name_nets: Option<bool>, net_label: bool, power: bool) -> Option<String> {
    let mut s = sheet("root");
    s.symbols
        .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
    s.symbols
        .push(resistor("R2", "1k", p(0.0, 20.0), p(10.0, 20.0)));
    s.wires.push(wire(p(0.0, 0.0), p(0.0, 20.0)));
    s.wires.push(wire(p(0.0, 10.0), p(-10.0, 10.0)));
    let mut port = label(LabelKind::Global, "PORTNAME", p(-10.0, 10.0));
    port.shape = LabelShape::Bidirectional;
    s.labels.push(port);
    if net_label {
        s.labels.push(label(LabelKind::Local, "SIG", p(0.0, 5.0)));
    }
    if power {
        s.labels.push(label(LabelKind::Power, "PWR", p(0.0, 15.0)));
    }
    let mut d = flat(vec![s], None);
    d.source.format = SourceFormat::Altium;
    let sch = d.schematic.as_mut().unwrap();
    sch.labels_name_nets_before_power = true;
    sch.ports_name_nets = ports_name_nets;
    let project = Project::analyze(&d, None);
    let name = net_of(&project, "R1", "1");
    assert_eq!(name, net_of(&project, "R2", "1"));
    name
}

/// AS6-1: a port names its net only as the project's "Allow Ports to Name Nets" says. Off, it
/// connects and the net takes its label's name or a generated one; on, it names the net only
/// when no net label or power port does. Unset (KiCad, older data) it names the net first.
#[test]
fn ports_name_nets_only_when_the_schematic_allows_it() {
    // Unset: today's rule, the port outranks every other name.
    assert_eq!(port_probe(None, true, false).as_deref(), Some("PORTNAME"));
    assert_eq!(port_probe(None, false, false).as_deref(), Some("PORTNAME"));
    // Off (Altium's default): the label names the net, else a generated name.
    assert_eq!(port_probe(Some(false), true, false).as_deref(), Some("SIG"));
    assert_eq!(
        port_probe(Some(false), false, false).as_deref(),
        Some("NetR1_1")
    );
    assert_eq!(port_probe(Some(false), false, true).as_deref(), Some("PWR"));
    // On: below net labels and power ports, ahead of a generated name.
    assert_eq!(port_probe(Some(true), true, false).as_deref(), Some("SIG"));
    assert_eq!(port_probe(Some(true), false, true).as_deref(), Some("PWR"));
    assert_eq!(
        port_probe(Some(true), false, false).as_deref(),
        Some("PORTNAME")
    );
    assert_eq!(port_probe(Some(true), true, true).as_deref(), Some("SIG"));
}

/// AS6-1: a net label written like a port on the same net keeps its plain name when ports do
/// not outrank labels, and a pin whose only other contact is a silent port is still a net.
#[test]
fn ports_that_do_not_name_nets_leave_their_labels_and_pins_alone() {
    let analyse = |ports: Option<bool>, other_net: bool| {
        let mut s = sheet("root");
        s.symbols
            .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
        s.wires.push(wire(p(0.0, 0.0), p(0.0, 10.0)));
        s.labels.push(label(LabelKind::Local, "IN1", p(0.0, 5.0)));
        let mut port = label(LabelKind::Global, "IN1", p(0.0, 10.0));
        port.shape = LabelShape::Input;
        // On another sheet the port is on another net (a label and a port written the same
        // on one sheet join).
        let mut other = sheet("other");
        if other_net {
            port.text.position = p(0.0, 0.0);
            other
                .symbols
                .push(resistor("R3", "1k", p(0.0, 0.0), p(10.0, 0.0)));
            other.labels.push(port);
        } else {
            s.labels.push(port);
        }
        let mut out = label(LabelKind::Global, "OUT", p(30.0, 0.0));
        out.shape = LabelShape::Output;
        s.symbols
            .push(resistor("R2", "1k", p(30.0, 0.0), p(40.0, 0.0)));
        s.labels.push(out);
        let mut d = flat(vec![s, other], None);
        d.source.format = SourceFormat::Altium;
        let sch = d.schematic.as_mut().unwrap();
        sch.labels_name_nets_before_power = true;
        sch.ports_name_nets = ports;
        let project = Project::analyze(&d, None);
        (
            net_of(&project, "R1", "1"),
            net_of(&project, "R2", "1"),
            net_of(&project, "R3", "1"),
        )
    };
    let some = |s: &str| Some(s.to_owned());
    assert_eq!(analyse(None, false), (some("IN1"), some("OUT"), None));
    // The port's name is on the label's own net: the label keeps its plain name.
    assert_eq!(
        analyse(Some(false), false),
        (some("IN1"), some("NetR2_1"), None)
    );
    assert_eq!(analyse(Some(true), false), (some("IN1"), some("OUT"), None));
    // A port of that name on another net still sends the label to its sheet path.
    // A port of that name on another net still sends the label to its sheet path; alone
    // with R3 the silent port leaves a one-pin net under a generated name.
    assert_eq!(
        analyse(None, true),
        (some("/IN1"), some("OUT"), some("IN1"))
    );
    assert_eq!(
        analyse(Some(false), true),
        (some("/IN1"), some("NetR2_1"), some("NetR3_1"))
    );
    assert_eq!(
        analyse(Some(true), true),
        (some("/IN1"), some("OUT"), some("IN1"))
    );
}

/// AS6-1: "Higher Level Names Take Priority" decides between a net label on the parent sheet
/// and one on the child sheet of the same net; unset, Altium takes the alphabetically first.
#[test]
fn higher_level_names_win_only_when_the_schematic_says_so() {
    let analyse = |top: &str, child_name: &str, higher: Option<bool>| {
        let mut root = sheet("root");
        root.symbols
            .push(resistor("R1", "1k", p(0.0, 0.0), p(10.0, 0.0)));
        root.wires.push(wire(p(10.0, 0.0), p(20.0, 0.0)));
        root.labels.push(label(LabelKind::Local, top, p(15.0, 0.0)));
        root.sheet_symbols
            .push(sheet_symbol("child", vec![sheet_pin("P", p(20.0, 0.0))]));
        let mut child = sheet("child");
        child
            .symbols
            .push(resistor("R2", "1k", p(0.0, 0.0), p(10.0, 0.0)));
        child.wires.push(wire(p(10.0, 0.0), p(20.0, 0.0)));
        child
            .labels
            .push(label(LabelKind::Hierarchical, "P", p(20.0, 0.0)));
        child
            .labels
            .push(label(LabelKind::Local, child_name, p(15.0, 0.0)));
        let mut d = flat(vec![root, child], None);
        d.source.format = SourceFormat::Altium;
        let sch = d.schematic.as_mut().unwrap();
        sch.labels_name_nets_before_power = true;
        sch.higher_level_names_win = higher;
        let project = Project::analyze(&d, None);
        let name = net_of(&project, "R1", "2");
        assert_eq!(name, net_of(&project, "R2", "2"));
        name
    };
    for (top, child) in [("A_TOP", "Z_CHILD"), ("Z_TOP", "A_CHILD")] {
        let first = top.min(child);
        assert_eq!(analyse(top, child, None).as_deref(), Some(first));
        assert_eq!(analyse(top, child, Some(false)).as_deref(), Some(child));
        assert_eq!(analyse(top, child, Some(true)).as_deref(), Some(top));
    }
}
