//! Nets: buses across sheets, their names, and work that stays bounded (PV-NET).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use ecad_model::board::{Board, Component, Pad};
use ecad_model::geometry::{Contour, Fill, Point, Polygon, Shape, Stroke, Text, TextStyle, mm};
use ecad_model::schematic::{
    Junction, LabelKind, LabelShape, NetLabel, Pin, PinElectrical, SchArea, SchAreaKind,
    SchGraphic, SchSymbol, Schematic, Sheet, SheetSymbol, Wire,
};
use ecad_model::{Design, SourceFormat};
use ecad_project::{LabelRef, Project, label_links, schematic_nets};

const TOOLS: [SourceFormat; 2] = [SourceFormat::KiCad, SourceFormat::Altium];

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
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
        graphics: vec![],
        length: None,
        parameters: BTreeMap::new(),
    }
}

fn local(name: &str, at: Point) -> NetLabel {
    label(LabelKind::Local, name, at)
}

fn global(name: &str, at: Point) -> NetLabel {
    label(LabelKind::Global, name, at)
}

fn hier(name: &str, at: Point) -> NetLabel {
    label(LabelKind::Hierarchical, name, at)
}

fn port(name: &str, at: Point) -> NetLabel {
    NetLabel {
        shape: LabelShape::Input,
        ..global(name, at)
    }
}

fn part(des: &str, a: Point, b: Point) -> SchSymbol {
    let pin = |number: &str, position| Pin {
        number: number.into(),
        position,
        ..Pin::default()
    };
    SchSymbol {
        designator: des.into(),
        value: "1k".into(),
        pins: vec![pin("1", a), pin("2", b)],
        ..SchSymbol::default()
    }
}

/// Adds a part whose pin 1 has the label `name`, and pin 2 nothing.
fn labelled_part(sheet: &mut Sheet, des: &str, name: &str) {
    let y = -10.0 * (sheet.symbols.len() + 1) as f64;
    sheet.symbols.push(part(des, p(0.0, y), p(10.0, y)));
    sheet.labels.push(local(name, p(0.0, y)));
}

fn wire(a: Point, b: Point) -> Wire {
    Wire {
        points: vec![a, b],
        ..Wire::default()
    }
}

fn sheet(name: &str) -> Sheet {
    Sheet {
        name: name.into(),
        file_name: format!("{name}.sch"),
        ..Sheet::default()
    }
}

/// A sheet symbol `name` of the sheet `file` with entries.
fn block(name: &str, file: &str, entries: &[(&str, Point)]) -> SheetSymbol {
    SheetSymbol {
        name: name.into(),
        file_name: format!("{file}.sch"),
        uid: Some(name.into()),
        pins: entries
            .iter()
            .map(|(n, at)| label(LabelKind::SheetPin, n, *at))
            .collect(),
        ..SheetSymbol::default()
    }
}

fn design(format: SourceFormat, sheets: Vec<Sheet>) -> Design {
    let mut s = Schematic {
        sheets,
        ..Schematic::default()
    };
    if format == SourceFormat::Altium {
        s.ports_name_nets = Some(false);
        s.labels_name_nets_before_power = true;
        s.higher_level_names_win = Some(false);
    }
    s.build_instances();
    let mut d = Design::new(format, "t");
    d.schematic = Some(s);
    d
}

fn analyze(format: SourceFormat, sheets: Vec<Sheet>) -> Project {
    Project::analyze(&design(format, sheets), None)
}

/// Whether pin 1 of two parts is on one net, by the net itself and not by its name.
fn joined(project: &Project, a: &str, b: &str) -> bool {
    let find = |des: &str| {
        let r = project.component(des).unwrap().symbols[0];
        project.nets.iter().position(|n| {
            n.pins
                .iter()
                .any(|q| (q.instance, q.symbol, q.pin) == (r.instance, r.symbol, 0))
        })
    };
    let (a, b) = (find(a), find(b));
    a.is_some() && a == b
}

fn net(project: &Project, des: &str) -> Option<String> {
    project
        .pins
        .iter()
        .find(|x| x.designator == des && x.number == "1")
        .and_then(|x| x.schematic_net.clone())
}

fn codes(project: &Project) -> Vec<&str> {
    project.checks.iter().map(|c| c.code.as_str()).collect()
}

/// Two uses of `ch`, each with a bus without a label to an entry of its own on `cpu`.
fn channels() -> Vec<Sheet> {
    let mut root = sheet("root");
    root.sheet_symbols = vec![
        block("ch1", "ch", &[("D[0..7]", p(0.0, 0.0))]),
        block("ch2", "ch", &[("D[0..7]", p(0.0, 20.0))]),
        block(
            "cpu",
            "cpu",
            &[("PA[0..7]", p(40.0, 0.0)), ("PB[0..7]", p(40.0, 20.0))],
        ),
    ];
    root.buses = vec![
        wire(p(0.0, 0.0), p(40.0, 0.0)),
        wire(p(0.0, 20.0), p(40.0, 20.0)),
    ];
    let mut ch = sheet("ch");
    labelled_part(&mut ch, "R1", "D3");
    ch.symbols[0].instance_designators = [("/ch1", "R1"), ("/ch2", "R2")]
        .map(|(a, b)| (a.into(), b.into()))
        .into();
    ch.labels.push(hier("D[0..7]", p(50.0, 50.0)));
    let mut cpu = sheet("cpu");
    labelled_part(&mut cpu, "R3", "PA3");
    labelled_part(&mut cpu, "R4", "PB3");
    cpu.labels.push(hier("PA[0..7]", p(50.0, 50.0)));
    cpu.labels.push(hier("PB[0..7]", p(50.0, 60.0)));
    vec![root, ch, cpu]
}

fn four(project: &Project) -> [bool; 4] {
    [("R1", "R3"), ("R2", "R4"), ("R1", "R2"), ("R3", "R4")].map(|(a, b)| joined(project, a, b))
}

/// PJ8-1, PV-NET-4.5: sheet entries of one name are not labels.
#[test]
fn buses_without_labels_stay_apart_when_their_entries_read_the_same() {
    for format in TOOLS {
        let project = analyze(format, channels());
        assert_eq!(four(&project), [true, true, false, false], "{format:?}");
    }
}

/// PJ8-1, PV-NET-4.5: a bus entry tells which of two such buses a breakout belongs to.
#[test]
fn a_breakout_joins_the_bus_its_bus_entry_is_on() {
    for format in TOOLS {
        for (y, with) in [(0.0, "R1"), (20.0, "R2")] {
            let mut sheets = channels();
            let root = &mut sheets[0];
            root.symbols
                .push(part("R9", p(30.0, y + 5.0), p(90.0, 90.0)));
            root.wires.push(wire(p(12.0, y + 2.0), p(12.0, y + 5.0)));
            root.wires.push(wire(p(12.0, y + 5.0), p(30.0, y + 5.0)));
            root.labels.push(local("D3", p(20.0, y + 5.0)));
            let without = analyze(format, sheets.clone());
            assert!(!joined(&without, "R9", "R1") && !joined(&without, "R9", "R2"));
            assert_eq!(four(&without), [true, true, false, false], "{format:?}");
            sheets[0]
                .bus_entries
                .push(wire(p(10.0, y), p(12.0, y + 2.0)));
            let project = analyze(format, sheets);
            assert!(joined(&project, "R9", with), "{format:?} {y}");
            assert_eq!(four(&project), [true, true, false, false], "{format:?}");
        }
    }
}

/// PV-NET-4.5: a bus with a label and one without, both with members of one name.
#[test]
fn a_labelled_bus_keeps_its_breakouts_from_an_unlabelled_one() {
    let mut sheets = channels();
    let root = &mut sheets[0];
    root.labels.push(local("D[0..7]", p(5.0, 0.0)));
    labelled_part(root, "R9", "D3");
    let project = analyze(SourceFormat::KiCad, sheets);
    assert!(joined(&project, "R9", "R1"));
    assert_eq!(four(&project), [true, true, false, false]);
}

/// PJ8-2, PV-NET-2.2: members of a global bus are global names.
#[test]
fn a_global_bus_joins_its_members_across_sheets() {
    for format in TOOLS {
        let mut sheets = vec![];
        for (n, des) in [("a", "R1"), ("b", "R2")] {
            let mut s = sheet(n);
            labelled_part(&mut s, des, "D3");
            s.buses.push(wire(p(0.0, 50.0), p(40.0, 50.0)));
            s.labels.push(local("D[0..7]", p(20.0, 50.0)));
            s.labels.push(if format == SourceFormat::Altium {
                port("D[0..7]", p(40.0, 50.0))
            } else {
                global("D[0..7]", p(40.0, 50.0))
            });
            sheets.push(s);
        }
        // One bit as a single global label, and an unrelated local label.
        let mut c = sheet("c");
        c.symbols.push(part("R3", p(0.0, 0.0), p(10.0, 0.0)));
        c.labels.push(global("D3", p(0.0, 0.0)));
        let mut d = sheet("d");
        labelled_part(&mut d, "R4", "D3");
        sheets.extend([c, d]);
        let project = analyze(format, sheets);
        assert!(joined(&project, "R1", "R2"), "{format:?}");
        assert!(joined(&project, "R1", "R3"), "{format:?}");
        assert!(!joined(&project, "R1", "R4"), "{format:?}");
        assert_eq!(net(&project, "R1").as_deref(), Some("D3"), "{format:?}");
        assert_eq!(net(&project, "R4").as_deref(), Some("/d/D3"), "{format:?}");
    }
}

/// PJ8-2: with ports that name no nets, a local label on the bus keeps its plain name.
#[test]
fn a_port_bus_leaves_the_names_of_its_wires_alone() {
    let mut sheets = vec![];
    for (n, des) in [("a", "R1"), ("b", "R2")] {
        let mut s = sheet(n);
        labelled_part(&mut s, des, "D3");
        s.buses.push(wire(p(0.0, 50.0), p(40.0, 50.0)));
        s.labels.push(port("D[0..7]", p(40.0, 50.0)));
        sheets.push(s);
    }
    let project = analyze(SourceFormat::Altium, sheets);
    assert!(joined(&project, "R1", "R2"));
    assert_eq!(project.nets.len(), 1, "{:?}", project.nets);
    assert_eq!(net(&project, "R1").as_deref(), Some("D3"));
}

/// PJ8-3, PV-NET-4.4: the name that drives a bus does not decide what meets on it.
#[test]
fn a_narrow_name_does_not_cut_a_wide_bus() {
    for narrow in ["A[0..3]", "Z[0..3]", "A{X Y}"] {
        let mut root = sheet("root");
        root.buses.push(wire(p(0.0, 0.0), p(40.0, 0.0)));
        let mut sheets = vec![];
        for (i, (name, bus, member)) in [
            ("cpu", "D[0..7]", "D6"),
            ("ram", "D[0..7]", "D6"),
            ("aux", narrow, "none"),
        ]
        .into_iter()
        .enumerate()
        {
            root.sheet_symbols
                .push(block(name, name, &[(bus, p(20.0 * i as f64, 0.0))]));
            let mut c = sheet(name);
            labelled_part(&mut c, &format!("R{}", i + 1), member);
            c.labels.push(hier(bus, p(50.0, 50.0)));
            sheets.push(c);
        }
        labelled_part(&mut root, "R9", "D6");
        sheets.insert(0, root);
        let project = analyze(SourceFormat::KiCad, sheets);
        assert!(joined(&project, "R1", "R2"), "{narrow}");
        assert!(joined(&project, "R1", "R9"), "{narrow}");
        // The member the driver lacks is named by the best bus that has it.
        assert_eq!(net(&project, "R2").as_deref(), Some("/cpu/D6"), "{narrow}");
    }
}

/// A root with the bus entry `entry` and `D3` or `Data3` on R1, and a child with R2 on
/// `member` and the ports `ports`.
fn boundary(format: SourceFormat, entry: &str, ports: &[&str], member: &str) -> bool {
    let mut root = sheet("root");
    labelled_part(&mut root, "R1", "D3");
    root.labels.push(local("D[0..7]", p(0.0, 50.0)));
    root.buses.push(wire(p(0.0, 50.0), p(40.0, 50.0)));
    root.sheet_symbols
        .push(block("c", "c", &[(entry, p(40.0, 50.0))]));
    let mut child = sheet("c");
    labelled_part(&mut child, "R2", member);
    for (i, name) in ports.iter().enumerate() {
        child.labels.push(hier(name, p(50.0, 50.0 + i as f64)));
    }
    joined(&analyze(format, vec![root, child]), "R1", "R2")
}

/// PJ8-4 and PJ8-5, PV-NET-2.3 and 2.4: a bus entry needs its port, spelled as a single
/// entry's port may be.
#[test]
fn a_bus_entry_joins_only_the_port_it_matches() {
    let (kicad, altium) = (SourceFormat::KiCad, SourceFormat::Altium);
    for format in TOOLS {
        assert!(!boundary(format, "D[0..7]", &[], "D3"), "{format:?}");
        assert!(!boundary(format, "D[0..7]", &["E[0..7]"], "D3"));
        assert!(boundary(format, "D[0..7]", &["D[0..7]"], "D3"));
        assert!(boundary(format, "Data[0..7]", &["Data[0..7]"], "Data3"));
    }
    assert!(boundary(altium, "DATA[0..7]", &["Data[0..7]"], "Data3"));
    assert!(!boundary(kicad, "DATA[0..7]", &["Data[0..7]"], "Data3"));
    // Two ports that differ only by case: neither is meant for sure.
    let two = ["Data[0..7]", "dATA[0..7]"];
    assert!(!boundary(altium, "DATA[0..7]", &two, "Data3"));
}

fn mask(a: Point, b: Point) -> SchArea {
    let region = Polygon::simple(Contour::rect(a, b));
    SchArea {
        kind: SchAreaKind::CompileMask,
        graphic: SchGraphic {
            shape: Shape::Polygon(region.clone()),
            stroke: Stroke::default(),
            fill: Fill::default(),
        },
        region,
        parameters: BTreeMap::new(),
        collapsed: false,
    }
}

/// PJ8-12 and PJ8-15, PV-NET-1.2 and 1.4: junctions and compile masks on buses.
#[test]
fn junctions_join_crossing_buses_and_masks_switch_them_off() {
    let cross = |junction: bool| {
        let mut s = sheet("root");
        labelled_part(&mut s, "R1", "A1");
        labelled_part(&mut s, "R2", "B1");
        s.buses.push(wire(p(-10.0, 50.0), p(10.0, 50.0)));
        s.buses.push(wire(p(0.0, 40.0), p(0.0, 60.0)));
        s.labels.push(local("A[0..3]", p(-10.0, 50.0)));
        s.labels.push(local("B[0..3]", p(0.0, 60.0)));
        if junction {
            s.junctions.push(Junction {
                position: p(0.0, 50.0),
                diameter: 0,
                color: None,
            });
        }
        s
    };
    let meets = |s: Sheet| joined(&analyze(SourceFormat::Altium, vec![s]), "R1", "R2");
    assert!(!meets(cross(false)));
    assert!(meets(cross(true)));
    // The second bus as a branch of the first, then with the branch in a mask.
    let mut s = cross(false);
    s.buses[1] = wire(p(0.0, 50.0), p(0.0, 60.0));
    assert!(meets(s.clone()));
    s.areas.push(mask(p(-1.0, 49.0), p(1.0, 61.0)));
    assert!(!meets(s));
    // A masked junction joins nothing.
    let mut s = cross(true);
    s.areas.push(mask(p(-1.0, 49.0), p(1.0, 51.0)));
    assert!(!meets(s));
}

/// PJ8-16, PV-NET-4.6: the name of a bus does not depend on the order in the file.
#[test]
fn bus_names_do_not_depend_on_label_order() {
    let names = ["D[0..7]", "D[0..3]", "D[0..5]P"];
    let mut results = BTreeSet::new();
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut s = sheet("root");
        for (des, name) in [
            ("R0", "D0"),
            ("R1", "D0P"),
            ("R2", "D5"),
            ("R3", "D5P"),
            ("R4", "D7"),
        ] {
            labelled_part(&mut s, des, name);
        }
        s.buses.push(wire(p(0.0, 50.0), p(40.0, 50.0)));
        for (x, i) in order.into_iter().enumerate() {
            s.labels.push(local(names[i], p(x as f64, 50.0)));
        }
        let project = analyze(SourceFormat::KiCad, vec![s]);
        assert!(joined(&project, "R0", "R1") && joined(&project, "R2", "R3"));
        results.insert(["R0", "R2", "R4"].map(|d| net(&project, d)));
    }
    let want = ["/D0P", "/D5P", "/D7"].map(|n| Some(n.to_owned()));
    assert_eq!(results, BTreeSet::from([want]));
}

/// PJ8-6, PV-NET-3.5 and 2.8: a supply flag is no part and names no net.
#[test]
fn supply_flags_do_not_name_nets() {
    let flag = |des: &str, at: Point| {
        let mut f = part(des, at, at);
        f.pins.truncate(1);
        f.power = true;
        f.pins[0].name = "pwr".into();
        f.pins[0].electrical = PinElectrical::PowerOut;
        f
    };
    let mut s = sheet("root");
    let mut d = part("D1", p(0.0, 0.0), p(5.0, 0.0));
    d.pins[0].name = "K".into();
    s.symbols = vec![
        d,
        part("R1", p(0.0, 0.0), p(5.0, 10.0)),
        flag("#FLG01", p(0.0, 0.0)),
        part("R2", p(0.0, 20.0), p(5.0, 20.0)),
        flag("#FLG02", p(0.0, 20.0)),
    ];
    let project = analyze(SourceFormat::KiCad, vec![s.clone()]);
    assert_eq!(net(&project, "R1").as_deref(), Some("Net-(D1-K)"));
    assert_eq!(net(&project, "R2"), None);
    let open = project
        .pins
        .iter()
        .find(|p| p.designator == "R2" && p.number == "2");
    assert_eq!(
        open.and_then(|p| p.schematic_net.as_deref()),
        Some("unconnected-(R2-Pad2)")
    );
    assert_eq!(project.nets.len(), 1);
    assert_eq!(project.nets[0].pins.len(), 3, "the flag stays on the net");
    let project = analyze(SourceFormat::Altium, vec![s]);
    assert_eq!(net(&project, "R1").as_deref(), Some("NetD1_1"));
}

/// PJ8-9 and MD8-2, PV-NET-3.6: different nets have different names.
#[test]
fn nets_never_share_a_name() {
    let pair = |file: &str, a: &str, b: &str, name: &str| {
        let mut s = sheet(file);
        s.symbols.push(part(a, p(0.0, 0.0), p(5.0, 0.0)));
        s.symbols.push(part(b, p(0.0, 0.0), p(5.0, 9.0)));
        s.labels.push(local(name, p(0.0, 0.0)));
        s
    };
    // Two sheet symbols of one name.
    let mut root = sheet("root");
    root.sheet_symbols = vec![block("u1", "c1", &[]), block("u2", "c2", &[])];
    for s in &mut root.sheet_symbols {
        s.name = "io".into();
    }
    let below = vec![
        root,
        pair("c1", "R1", "R2", "SDA"),
        pair("c2", "R3", "R4", "SDA"),
    ];
    // Two flat sheets of one name from two folders.
    let mut flat = vec![
        sheet("Top"),
        pair("Power", "R1", "R2", "SDA"),
        pair("Power", "R3", "R4", "SDA"),
    ];
    flat[1].file_name = "a/Power.sch".into();
    flat[2].file_name = "b/Power.sch".into();
    for format in TOOLS {
        for (sheets, name) in [(&below, "io"), (&flat, "Power")] {
            let project = analyze(format, sheets.clone());
            let rows: Vec<(String, usize)> = project
                .net_rows()
                .into_iter()
                .map(|r| (r.name, r.pins.len()))
                .collect();
            let mut want =
                BTreeSet::from([(format!("/{name}/SDA"), 2), (format!("/{name} #2/SDA"), 2)]);
            if format == SourceFormat::KiCad {
                // The open second pins, which KiCad exports by name (PV-PRJ-4.3).
                want.extend((1..=4).map(|r| (format!("unconnected-(R{r}-Pad2)"), 1)));
            }
            assert_eq!(BTreeSet::from_iter(rows), want, "{format:?}");
        }
    }
    // A label that reads like the generated name of another net keeps it.
    let mut s = pair("root", "R1", "R2", "X");
    s.labels.clear();
    s.symbols.push(part("R3", p(0.0, 20.0), p(5.0, 20.0)));
    s.symbols.push(part("R4", p(0.0, 20.0), p(5.0, 40.0)));
    s.labels.push(global("NetR1_1", p(0.0, 20.0)));
    let project = analyze(SourceFormat::Altium, vec![s]);
    assert_eq!(net(&project, "R1").as_deref(), Some("NetR1_1 #2"));
    assert_eq!(net(&project, "R3").as_deref(), Some("NetR1_1"));
    assert_eq!(project.net_rows().len(), 2);
}

/// PJ8-14, PV-NET-3.2: global names have a level only when the schematic ranks by level.
#[test]
fn global_names_rank_by_level_only_when_the_schematic_says_so() {
    let mut root = sheet("root");
    root.sheet_symbols
        .push(block("c", "c", &[("P", p(0.0, 0.0))]));
    root.symbols.push(part("R1", p(0.0, 0.0), p(5.0, 0.0)));
    let mut child = sheet("c");
    child.symbols.push(part("R2", p(0.0, 0.0), p(5.0, 0.0)));
    child.labels.push(hier("P", p(0.0, 0.0)));
    for (top, low) in [("ABC", "ZED"), ("ZED", "ABC")] {
        for (higher, want) in [(None, "ABC"), (Some(true), top), (Some(false), low)] {
            let (mut root, mut child) = (root.clone(), child.clone());
            root.labels.push(global(top, p(0.0, 0.0)));
            child.labels.push(global(low, p(0.0, 0.0)));
            let mut d = design(SourceFormat::KiCad, vec![root, child]);
            d.schematic.as_mut().unwrap().higher_level_names_win = higher;
            let project = Project::analyze(&d, None);
            assert_eq!(
                net(&project, "R1").as_deref(),
                Some(want),
                "{top} {higher:?}"
            );
        }
    }
}

/// PJ8-17, PV-NET-5.1: a global label and a supply of one name lead to each other.
#[test]
fn global_labels_lead_to_supplies_and_back() {
    let (mut a, mut b) = (sheet("a"), sheet("b"));
    a.labels.push(global("VCC", p(0.0, 0.0)));
    b.labels.push(label(LabelKind::Power, "VCC", p(0.0, 0.0)));
    b.labels.push(local("VCC", p(9.0, 0.0)));
    let d = design(SourceFormat::KiCad, vec![a, b]);
    let first = LabelRef::Label { label: 0 };
    assert_eq!(label_links(&d, 0, first), [(1, first)]);
    assert_eq!(label_links(&d, 1, first), [(0, first)]);
    let none = label_links(&d, 1, LabelRef::Label { label: 1 });
    assert!(none.is_empty(), "{none:?}");
}

/// DS8-4, PV-NET-3.5: units past the 26th have letters.
#[test]
fn units_past_the_26th_have_letters_in_net_names() {
    let mut s = sheet("root");
    for (unit, y) in [(27, 0.0), (28, 20.0)] {
        let mut u = part("U1", p(0.0, y), p(5.0, y));
        u.unit = unit;
        u.unit_count = 30;
        u.pins[0].name = "IO".into();
        u.pins[0].number = unit.to_string();
        s.symbols.push(u);
        s.symbols
            .push(part(&format!("Z{unit}"), p(0.0, y), p(9.0, y)));
    }
    let project = analyze(SourceFormat::KiCad, vec![s]);
    assert_eq!(net(&project, "Z27").as_deref(), Some("Net-(U1AA-IO)"));
    assert_eq!(net(&project, "Z28").as_deref(), Some("Net-(U1AB-IO)"));
}

fn one(sheet: Sheet) -> Design {
    let mut design = Design::new(SourceFormat::KiCad, "one");
    design.schematic = Some(Schematic {
        sheets: vec![sheet],
        ..Schematic::default()
    });
    design
}

/// PJ8-10, PV-NET-4.4: aliases that contain themselves.
#[test]
fn a_bus_alias_that_names_itself_ends_at_once_and_is_reported() {
    let start = Instant::now();
    for (a, b) in [("A", "A"), ("A", "B")] {
        let mut s = sheet("root");
        s.bus_aliases.insert(a.into(), vec![b.to_owned(); 40]);
        s.bus_aliases.insert(b.into(), vec![a.to_owned(); 40]);
        labelled_part(&mut s, "R1", "X");
        s.labels.push(local("{A}", p(0.0, 50.0)));
        let project = analyze(SourceFormat::KiCad, vec![s]);
        assert_eq!(codes(&project), ["BUS_MEMBER_LIMIT"]);
        assert_eq!(project.nets.len(), 1);
    }
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

/// PJ8-11: work grows with the drawing, not with its square.
#[test]
fn large_drawings_are_analysed_in_near_linear_time() {
    const N: i32 = 50_000;
    let run = |what: &str, s: Sheet, nets: usize| {
        let start = Instant::now();
        assert_eq!(schematic_nets(&one(s)).len(), nets, "{what}");
        assert!(
            start.elapsed().as_secs() < 30,
            "{what}: {:?}",
            start.elapsed()
        );
    };
    let at = |i: i32| 2.0 * f64::from(i);
    let mut line = Sheet::default();
    let mut nested = Sheet::default();
    let mut diagonal = Sheet::default();
    let mut buses = Sheet::default();
    for i in 0..N {
        let (x, y) = (at(i), f64::from(i) * 0.1);
        line.wires.push(wire(p(x, 0.0), p(x + 1.0, 0.0)));
        nested.wires.push(wire(p(-x - 1.0, 0.0), p(x + 1.0, 0.0)));
        diagonal.wires.push(wire(p(x, y), p(x + 1.0, y + 1.0)));
        buses.buses.push(wire(p(x, 0.0), p(x + 1.0, 0.0)));
    }
    // Pins at both ends of the nested wires share a net.
    let ends = part("R1", p(-at(N - 1) - 1.0, 0.0), p(at(N - 1) + 1.0, 0.0));
    nested.symbols.push(ends);
    buses.labels.push(local("D[0..7]", p(0.0, 0.0)));
    run("wires on one line", line, 0);
    run("wires over each other", nested, 1);
    run("diagonal wires", diagonal, 0);
    run("buses", buses, 0);
    let mut groups = Sheet::default();
    groups.buses.push(wire(p(0.0, 0.0), p(100.0, 0.0)));
    let members = (0..4).map(|i| format!("W{i}_[0..999]")).collect();
    groups.bus_aliases.insert("A".into(), members);
    for i in 0..40 {
        let name = format!("N{i}{{A}}");
        groups.labels.push(local(&name, p(f64::from(i), 0.0)));
    }
    run("groups on one bus", groups, 0);
}

/// PJ8-11: a board of another revision, where every net differs.
#[test]
fn many_net_mismatches_are_found_in_one_pass() {
    let mut s = Sheet::default();
    let mut b = Board::default();
    for i in 0..8000_usize {
        let at = p(i as f64 * 10.0, 0.0);
        for k in 0..2 {
            let des = format!("R{}", i * 2 + k);
            let mut r = part(&des, at, at);
            r.pins.truncate(1);
            s.symbols.push(r);
            let net = b.intern_net(&format!("B{des}"));
            b.components.push(Component {
                designator: des,
                ..Component::default()
            });
            b.pads.push(Pad {
                component: Some(i * 2 + k),
                number: "1".into(),
                net: Some(net),
                ..Pad::default()
            });
        }
        s.labels.push(global(&format!("S{i}"), at));
    }
    let mut d = design(SourceFormat::KiCad, vec![s]);
    d.board = Some(b);
    let project = Project::analyze(&d, None);
    let start = Instant::now();
    let checks = project.net_mismatches();
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    assert_eq!(checks.len(), 8000);
    let first = checks.iter().find(|c| c.message.contains(" S5 ")).unwrap();
    assert_eq!(first.designator.as_deref(), Some("R10"));
}

/// PJ8-13, PV-NET-3.8: a deep chain of sheets with long names.
#[test]
fn long_sheet_paths_do_not_fill_the_net_names() {
    const DEPTH: usize = 2000;
    let sheets = (0..DEPTH)
        .map(|i| {
            let mut s = sheet(&format!("s{i}"));
            labelled_part(&mut s, &format!("R{i}"), "X");
            let mut next = block("u", &format!("s{}", i + 1), &[]);
            next.name = "n".repeat(1000);
            s.sheet_symbols.push(next);
            s
        })
        .collect();
    let project = analyze(SourceFormat::KiCad, sheets);
    assert_eq!(project.nets.len(), DEPTH);
    let names: BTreeSet<&str> = project.nets.iter().map(|n| n.name.as_str()).collect();
    assert_eq!(names.len(), DEPTH);
    let bytes: usize = names.iter().map(|n| n.len()).sum();
    assert!(bytes < 16 * 1024 * 1024, "{bytes}");
    assert_eq!(codes(&project), ["SHEET_PATH_LIMIT"]);
}
