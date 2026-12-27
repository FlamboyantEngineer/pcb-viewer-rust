//! Parts and pins that share a designator or a number (PV-PRJ).

use std::collections::BTreeMap;

use ecad_model::board::{Board, Component, Pad};
use ecad_model::geometry::{Point, Text, TextStyle, mm};
use ecad_model::schematic::{
    LabelKind, LabelShape, NetLabel, Pin, SchSymbol, Schematic, Sheet, SheetSymbol,
};
use ecad_model::{Design, SourceFormat};
use ecad_project::Project;

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

/// Adds a part with one pin for each `(number, global net)`.
fn part(sheet: &mut Sheet, des: &str, pins: &[(&str, &str)]) {
    let y = 10.0 * sheet.symbols.len() as f64;
    let mut symbol = SchSymbol {
        designator: des.into(),
        value: "1k".into(),
        ..SchSymbol::default()
    };
    for (i, (number, net)) in pins.iter().enumerate() {
        let position = p(i as f64, y);
        symbol.pins.push(Pin {
            number: (*number).into(),
            name: format!("P{i}"),
            position,
            ..Pin::default()
        });
        sheet.labels.push(NetLabel {
            kind: LabelKind::Global,
            shape: LabelShape::None,
            text: Text {
                text: (*net).into(),
                position,
                rotation: 0.0,
                style: TextStyle::default(),
                visible: true,
            },
            graphics: vec![],
            length: None,
            parameters: BTreeMap::new(),
        });
    }
    sheet.symbols.push(symbol);
}

fn sheet(name: &str) -> Sheet {
    Sheet {
        name: name.into(),
        file_name: format!("{name}.sch"),
        ..Sheet::default()
    }
}

/// A board with the pads `(designator, number, net)`.
fn board(pads: &[(&str, &str, &str)]) -> Board {
    let mut b = Board::default();
    for (des, number, net) in pads {
        let component = b
            .components
            .iter()
            .position(|c| c.designator == *des)
            .unwrap_or_else(|| {
                b.components.push(Component {
                    designator: (*des).into(),
                    ..Component::default()
                });
                b.components.len() - 1
            });
        let net = Some(b.intern_net(net));
        b.pads.push(Pad {
            component: Some(component),
            number: (*number).into(),
            net,
            ..Pad::default()
        });
    }
    b
}

fn analyze(sheets: Vec<Sheet>, board: Option<Board>) -> Project {
    let mut s = Schematic {
        sheets,
        ..Schematic::default()
    };
    s.build_instances();
    let mut d = Design::new(SourceFormat::KiCad, "t");
    d.schematic = Some(s);
    d.board = board;
    Project::analyze(&d, None)
}

fn messages(project: &Project, code: &str) -> Vec<String> {
    let found = project.checks.iter().filter(|c| c.code == code);
    found.map(|c| c.message.clone()).collect()
}

/// `(number, schematic net, board net)` of the pins of one part.
fn pins<'a>(project: &'a Project, des: &str) -> Vec<(&'a str, &'a str, &'a str)> {
    let of = project.pins.iter().filter(|r| r.designator == des);
    of.map(|r| {
        (
            r.number.as_str(),
            r.schematic_net.as_deref().unwrap_or("-"),
            r.board_net.as_deref().unwrap_or("-"),
        )
    })
    .collect()
}

/// PJ8-7, PV-PRJ-5: one designator on two sheets.
#[test]
fn a_part_copied_to_another_sheet_is_reported() {
    let copy = |unit: u32| {
        let (mut a, mut b) = (sheet("a"), sheet("b"));
        part(&mut a, "R1", &[("1", "X")]);
        part(&mut b, "R1", &[("1", "Y")]);
        a.symbols[0].unit = 1;
        b.symbols[0].unit = unit;
        b.symbols[0].pins[0].number = unit.to_string();
        analyze(vec![a, b], None)
    };
    let twice = copy(1);
    assert_eq!(
        messages(&twice, "DUPLICATE_REFERENCE"),
        ["R1 is placed more than once in the schematic."]
    );
    // Neither net is lost.
    assert_eq!(pins(&twice, "R1"), [("1", "X", "-"), ("1", "Y", "-")]);
    // Two units of one part are no duplicate.
    let units = copy(2).checks;
    assert!(units.is_empty(), "{units:?}");
}

/// PJ8-7: a sheet used twice repeats a designator only when the source says so for each use.
#[test]
fn a_reused_sheet_is_a_duplicate_only_when_both_uses_name_the_part() {
    let reused = |names: &[(&str, &str)]| {
        let mut root = sheet("root");
        for name in ["c1", "c2"] {
            root.sheet_symbols.push(SheetSymbol {
                name: name.into(),
                file_name: "c.sch".into(),
                uid: Some(name.into()),
                ..SheetSymbol::default()
            });
        }
        let mut c = sheet("c");
        part(&mut c, "R1", &[("1", "X")]);
        for (path, des) in names {
            c.symbols[0]
                .instance_designators
                .insert((*path).into(), (*des).into());
        }
        messages(&analyze(vec![root, c], None), "DUPLICATE_REFERENCE").len()
    };
    assert_eq!(reused(&[]), 0);
    assert_eq!(reused(&[("/c1", "R1")]), 0);
    assert_eq!(reused(&[("/c1", "R1"), ("/c2", "R2")]), 0);
    assert_eq!(reused(&[("/c1", "R1"), ("/c2", "R1")]), 1);
}

/// PJ8-8, PV-PRJ-4.1: pads of one number on different nets.
#[test]
fn pads_of_one_number_on_two_nets_are_both_checked() {
    let mut s = sheet("root");
    part(&mut s, "R1", &[("1", "X")]);
    part(&mut s, "R2", &[("1", "X")]);
    for nets in [["X", "Z"], ["Z", "X"]] {
        let b = board(&[("R1", "1", nets[0]), ("R1", "1", nets[1]), ("R2", "1", "X")]);
        let project = analyze(vec![s.clone()], Some(b));
        assert_eq!(pins(&project, "R1"), [("1", "X", "X"), ("1", "X", "Z")]);
        assert_eq!(
            messages(&project, "NET_SPLIT"),
            ["Schematic net X is split on the board between X, Z. R1.1 is on Z."],
            "{nets:?}"
        );
        // The pin counts once on its net.
        let rows = project.net_rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        let on = [("R1", "1"), ("R2", "1")].map(|(a, b)| (a.to_owned(), b.to_owned()));
        assert_eq!(rows[0].pins, on);
        assert_eq!(rows[0].board_names, ["X", "Z"]);
    }
    // Pads that agree stay one row.
    let b = board(&[("R1", "1", "X"), ("R1", "1", "X"), ("R2", "1", "X")]);
    let project = analyze(vec![s], Some(b));
    assert_eq!(pins(&project, "R1"), [("1", "X", "X")]);
    assert!(project.checks.is_empty(), "{:?}", project.checks);
}

/// PJ8-8: pins of one number on different nets.
#[test]
fn pins_of_one_number_on_two_nets_keep_both() {
    let mut s = sheet("root");
    part(&mut s, "U1", &[("1", "X"), ("1", "Y")]);
    let project = analyze(vec![s.clone()], None);
    assert_eq!(pins(&project, "U1"), [("1", "X", "-"), ("1", "Y", "-")]);
    assert_eq!(project.nets_of("U1").len(), 2);
    let project = analyze(vec![s.clone()], Some(board(&[("U1", "1", "X")])));
    assert_eq!(
        messages(&project, "NET_JOINED"),
        ["Board net X joins schematic nets X, Y. U1.1 is on X, U1.1 is on Y."]
    );
    let both = board(&[("U1", "1", "Y"), ("U1", "1", "X")]);
    let project = analyze(vec![s], Some(both));
    assert_eq!(pins(&project, "U1"), [("1", "X", "X"), ("1", "Y", "Y")]);
    assert!(project.checks.is_empty(), "{:?}", project.checks);
}

/// PJ8-18, PV-PRJ-5.1: a schematic without parts is still a schematic.
#[test]
fn an_empty_schematic_reports_the_parts_of_the_board() {
    let b = board(&[("R1", "1", "X")]);
    let project = analyze(vec![sheet("root")], Some(b.clone()));
    assert_eq!(
        messages(&project, "UNMATCHED_REFERENCE"),
        ["R1 appears only in the PCB."]
    );
    let mut alone = Design::new(SourceFormat::KiCad, "t");
    alone.board = Some(b);
    let project = Project::analyze(&alone, None);
    assert!(project.checks.is_empty(), "{:?}", project.checks);
    alone.schematic = Some(Schematic::default());
    let project = Project::analyze(&alone, None);
    assert!(project.checks.is_empty(), "{:?}", project.checks);
}

/// PJ8-19, PV-PRJ-4.1: pins without a number.
#[test]
fn pins_without_a_number_have_a_row_each() {
    let mut s = sheet("root");
    part(&mut s, "U1", &[("", "X"), ("", "Y"), ("", "Y")]);
    let project = analyze(vec![s], None);
    let names: Vec<&str> = project.pins.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["P0", "P1", "P2"]);
    assert_eq!(
        pins(&project, "U1"),
        [("", "X", "-"), ("", "Y", "-"), ("", "Y", "-")]
    );
    let rows = project.net_rows();
    let counts: Vec<usize> = rows.iter().map(|r| r.pins.len()).collect();
    assert_eq!(counts, [1, 2]);
}
