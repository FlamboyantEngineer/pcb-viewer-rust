//! Corner cases of the schematic model: hierarchy paths, sheet files, label artwork and bounds.
use std::collections::{BTreeMap, BTreeSet};

use ecad_model::geometry::*;
use ecad_model::schematic::*;

type Child<'a> = (&'a str, &'a str, Option<&'a str>);

/// A sheet called `name` in `file` whose sheet symbols are (name, file, uid).
fn sheet(name: &str, file: &str, children: &[Child]) -> Sheet {
    Sheet {
        name: name.into(),
        file_name: file.into(),
        sheet_symbols: children
            .iter()
            .map(|(name, file, uid)| SheetSymbol {
                name: (*name).into(),
                file_name: (*file).into(),
                uid: uid.map(str::to_owned),
                ..SheetSymbol::default()
            })
            .collect(),
        ..Sheet::default()
    }
}

/// (path, sheet index) of every instance, after checking that no path repeats.
fn instances(sheets: Vec<Sheet>, by_path: bool) -> Vec<(String, usize)> {
    let mut s = Schematic {
        sheets,
        ..Schematic::default()
    };
    if by_path {
        s.try_build_instances_by_path().unwrap();
    } else {
        s.try_build_instances().unwrap();
    }
    let paths: BTreeSet<&str> = s.instances.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths.len(), s.instances.len(), "{:?}", s.instances);
    s.instances.into_iter().map(|i| (i.path, i.sheet)).collect()
}

fn paths(sheets: Vec<Sheet>) -> Vec<String> {
    instances(sheets, true)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

#[test]
fn top_sheets_of_one_name_have_different_paths() {
    let flat = paths(vec![
        sheet("Top", "Top.sch", &[]),
        sheet("Power", "a/Power.sch", &[]),
        sheet("Power", "b/Power.sch", &[]),
        sheet("Power", "c/Power.sch", &[]),
    ]);
    assert_eq!(flat, ["/", "/Power", "/Power #2", "/Power #3"]);
    // A further root named like a child of the first one.
    let child_and_root = paths(vec![
        sheet("Top", "Top.sch", &[("Power", "x.sch", None)]),
        sheet("x", "x.sch", &[]),
        sheet("Power", "Power.sch", &[("Sub", "y.sch", None)]),
        sheet("y", "y.sch", &[]),
    ]);
    assert_eq!(
        child_and_root,
        ["/", "/Power", "/Power #2", "/Power #2/Sub"]
    );
}

#[test]
fn an_unnamed_sheet_does_not_take_the_root_path() {
    let unnamed = paths(vec![
        sheet("Top", "Top.sch", &[("", "x.sch", None)]),
        sheet("x", "x.sch", &[("Sub", "y.sch", None)]),
        sheet("y", "y.sch", &[]),
        sheet("", "z.sch", &[]),
    ]);
    assert_eq!(unnamed, ["/", "/?", "/?/Sub", "/? #2"]);
    // An empty uid is no uid.
    let empty_uid = paths(vec![
        sheet("Top", "Top.sch", &[("U_x", "x.sch", Some(""))]),
        sheet("x", "x.sch", &[]),
    ]);
    assert_eq!(empty_uid, ["/", "/U_x"]);
}

#[test]
fn sheet_symbols_of_one_name_have_different_paths() {
    let children = [
        ("ch", "x.sch", None),
        ("ch", "x.sch", None),
        ("ch #2", "x.sch", None),
    ];
    let twins = paths(vec![
        sheet("Top", "Top.sch", &children),
        sheet("x", "x.sch", &[]),
    ]);
    assert_eq!(twins, ["/", "/ch", "/ch #2", "/ch #2 #2"]);
    // A slash inside a name.
    let slash = paths(vec![
        sheet("Top", "t", &[("A/B", "x", None), ("A", "y", None)]),
        sheet("x", "x", &[]),
        sheet("y", "y", &[("B", "z", None)]),
        sheet("z", "z", &[]),
    ]);
    assert_eq!(slash, ["/", "/A/B", "/A", "/A/B #2"]);
}

#[test]
fn paths_stay_unique_when_the_hierarchy_is_too_large() {
    // Each level places the next one twice, and all sheets have one name.
    let level = |i: usize| {
        let next = format!("{}.sch", i + 1);
        let children = [("a", next.as_str(), None), ("b", next.as_str(), None)];
        sheet("Level", &format!("{i}.sch"), &children)
    };
    let mut s = Schematic {
        sheets: (0..20).map(level).collect(),
        ..Schematic::default()
    };
    s.sheets[3].name.clear();
    assert!(s.try_build_instances_by_path().is_err());
    assert_eq!(s.instances.len(), 20);
    let paths: BTreeSet<&str> = s.instances.iter().map(|i| i.path.as_str()).collect();
    assert_eq!(paths.len(), 20, "{paths:?}");
    assert_eq!(s.instances[0].path, "/");
}

#[test]
fn files_that_differ_only_in_case_are_different_sheets() {
    for by_path in [true, false] {
        let children = [
            ("A", "Power.sch", Some("ua")),
            ("B", "power.sch", Some("ub")),
        ];
        let own = instances(
            vec![
                sheet("Top", "Top.sch", &children),
                sheet("Power", "Power.sch", &[]),
                sheet("power", "power.sch", &[]),
            ],
            by_path,
        );
        assert_eq!(own, [("/".into(), 0), ("/ua".into(), 1), ("/ub".into(), 2)]);
        // One file: its name still matches whatever the case and the slashes.
        let any_case = instances(
            vec![
                sheet("Top", "Top.sch", &[("A", "SUB\\CHILD.sch", None)]),
                sheet("child", "sub/child.sch", &[]),
            ],
            by_path,
        );
        assert_eq!(any_case, [("/".into(), 0), ("/A".into(), 1)]);
        // A third spelling names neither of the two for certain: both are kept as roots.
        let unclear = instances(
            vec![
                sheet("Top", "Top.sch", &[("A", "POWER.sch", None)]),
                sheet("Power", "Power.sch", &[]),
                sheet("power", "power.sch", &[]),
            ],
            by_path,
        );
        assert_eq!(
            unclear,
            [("/".into(), 0), ("/Power".into(), 1), ("/power".into(), 2)]
        );
    }
}

fn text(s: &str, x: f64, y: f64, rotation: f64) -> Text {
    Text {
        text: s.into(),
        position: Point::from_mm(x, y),
        rotation,
        style: TextStyle::default(),
        visible: true,
    }
}

fn line(a: Point, b: Point) -> SchGraphic {
    SchGraphic {
        shape: Shape::Line { start: a, end: b },
        stroke: Stroke::default(),
        fill: Fill::None,
    }
}

fn port(kind: LabelKind, shape: LabelShape, rotation: f64) -> NetLabel {
    NetLabel {
        kind,
        shape,
        text: text("GND", 10.0, 10.0, rotation),
        graphics: vec![line(Point::ZERO, Point::new(1, 1))],
        length: Some(mil(90.0)),
        parameters: BTreeMap::new(),
    }
}

#[test]
fn a_power_port_keeps_its_caption_when_it_becomes_local() {
    for r in [0.0, 90.0, 180.0, 270.0] {
        let power = port(LabelKind::Power, LabelShape::Ground, r).artwork_text();
        assert!(power.is_some(), "{r}");
        assert_eq!(
            port(LabelKind::Local, LabelShape::Ground, r).artwork_text(),
            power
        );
        // An angle a rounding error away from a quarter turn places the caption the same.
        for near in [r - 1e-9, r + 1e-9] {
            let t = port(LabelKind::Power, LabelShape::Ground, near).artwork_text();
            assert_eq!(t, power, "{near}");
        }
    }
    // An ordinary net label has no artwork to follow.
    assert_eq!(
        port(LabelKind::Local, LabelShape::None, 0.0).artwork_text(),
        None
    );
}

#[test]
fn an_angle_that_is_not_finite_counts_as_zero() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for (kind, shape) in [
            (LabelKind::Power, LabelShape::Ground),
            (LabelKind::Local, LabelShape::Ground),
            (LabelKind::Global, LabelShape::Input),
            (LabelKind::SheetPin, LabelShape::Input),
        ] {
            assert_eq!(
                port(kind, shape, bad).artwork_text(),
                port(kind, shape, 0.0).artwork_text(),
                "{kind:?} {bad}"
            );
        }
        let pin = |direction| Pin {
            position: Point::from_mm(50.0, 50.0),
            direction,
            length: mil(100.0),
            ..Pin::default()
        };
        assert_eq!(pin(bad).body_end(), pin(0.0).body_end());
    }
}
