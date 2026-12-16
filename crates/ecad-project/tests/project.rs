//! Builds small designs by hand and checks nets, matching, BOM and checks.

use ecad_model::board::{Board, Component, Pad};
use ecad_model::geometry::{Point, Text, TextStyle, mm};
use ecad_model::schematic::{
    LabelKind, LabelShape, NetLabel, Pin, SchSymbol, Schematic, Sheet, SheetSymbol, Wire,
};
use ecad_model::{Design, SourceFormat, Variant};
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
        instances: Vec::new(),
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
    d.variants.push(Variant {
        name: "Lite".into(),
        not_fitted: ["R3".to_owned()].into(),
        ..Variant::default()
    });
    d
}

#[test]
fn instances_follow_sheet_symbols() {
    let d = design();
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
    use ecad_project::{LabelRef, child_instance, label_targets};
    let d = design();
    let mut sch = d.schematic.unwrap();
    sch.build_instances();
    // The first child instance is placed by sheet symbol 0 of the root.
    let child = child_instance(&sch, 0, 0).expect("child instance");
    let out_label = sch.sheets[sch.instances[child].sheet]
        .labels
        .iter()
        .position(|l| l.kind == LabelKind::Hierarchical)
        .expect("hierarchical label");
    let up = label_targets(&sch, child, LabelRef::Label { label: out_label });
    assert_eq!(up, vec![(0, LabelRef::SheetPin { sheet: 0, pin: 0 })]);
    let down = label_targets(&sch, 0, LabelRef::SheetPin { sheet: 0, pin: 0 });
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
