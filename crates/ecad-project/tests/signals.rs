//! PV-PRJ-7.7: signals of a circuit simulation on the sheets.

mod common;

use common::{kicad, label, p, pin, two_pin_symbol, wire};
use ecad_model::Design;
use ecad_model::geometry::Point;
use ecad_model::schematic::{LabelKind, SchSymbol, Sheet, SimProbeKind, UnitBody, Wire};
use ecad_project::{Project, place_signal};

fn design() -> Design {
    let part = |designator: &str, x: f64, pins: &str| SchSymbol {
        position: p(x, 0.0),
        properties: [("Sim.Pins".to_owned(), pins.to_owned())].into(),
        ..two_pin_symbol(designator, "", p(x - 5.0, 0.0), p(x + 5.0, 0.0))
    };
    let sheet = Sheet {
        symbols: vec![part("R1", 10.0, "1=+ 2=-"), part("U1", 40.0, "1=IN 2=OUT")],
        wires: vec![Wire {
            points: vec![p(15.0, 0.0), p(35.0, 0.0), p(35.0, 2.0)],
            ..Wire::default()
        }],
        labels: vec![label(LabelKind::Local, "out", p(45.0, 0.0))],
        ..Sheet::default()
    };
    kicad(vec![sheet], None)
}

#[test]
fn signals_are_found_on_nets_pins_and_parts() {
    let design = design();
    let project = Project::analyze(&design, None);
    let at = |signal: &str| {
        let (instance, probe) = place_signal(&design, &project, signal)?;
        assert_eq!((instance, probe.name.as_str()), (0, signal));
        Some((probe.kind, probe.position))
    };
    // The middle of the longer piece of the wire.
    assert_eq!(
        at("V(net-_r1-pad2_)"),
        Some((SimProbeKind::Voltage, p(25.0, 0.0)))
    );
    assert_eq!(at("V(/OUT)"), Some((SimProbeKind::Voltage, p(45.0, 0.0))));
    assert_eq!(at("I(R1)"), Some((SimProbeKind::Current, p(5.0, 0.0))));
    assert_eq!(
        at("i(xu1:out)"),
        Some((SimProbeKind::Current, p(45.0, 0.0)))
    );
    assert_eq!(at("P(U1)"), Some((SimProbeKind::Power, p(40.0, 0.0))));
    for wrong in [
        "V(/in)",
        "I(R2)",
        "V(/out) * 2",
        "X(R1)",
        "",
        "P()",
        "I(U1:)",
        "I(U1:missing)",
        "I(U1:OUT) * I(R1)",
        "P(1U1)",
    ] {
        assert_eq!(at(wrong), None, "{wrong}");
    }
}

#[test]
fn a_quoted_spice_node_uses_only_its_mapped_pin() {
    let mut design = design();
    let part = &mut design.schematic.as_mut().unwrap().sheets[0].symbols[1];
    part.pins[1].number = "B=2".into();
    part.properties
        .insert("Sim.Pins".into(), r#"1=IN "B=2"="OUT 2" 9=OUT"#.into());
    assert_eq!(place(&design, "I(XU1:out 2)"), Some(p(45.0, 0.0)));
    assert_eq!(place(&design, "I(U1:OUT)"), None);
}

#[test]
fn longest_wire_uses_the_whole_coordinate_range() {
    let mut design = design();
    let project = Project::analyze(&design, None);
    let wire = &mut design.schematic.as_mut().unwrap().sheets[0].wires[0];
    wire.points = vec![
        Point::new(i64::MIN + 1, 0),
        Point::new(i64::MAX, 0),
        Point::new(i64::MAX, 100),
    ];
    let (_, probe) = place_signal(&design, &project, "V(net-_r1-pad2_)").unwrap();
    assert_eq!(probe.position, Point::ZERO);
}

/// PV-PRJ-7.7: the number of a pin goes before the name of another.
#[test]
fn a_pin_is_found_by_its_number_before_a_name() {
    let mut design = design();
    let part = &mut design.schematic.as_mut().unwrap().sheets[0].symbols[1];
    part.properties.clear();
    for (pin, (number, name)) in part.pins.iter_mut().zip([("7", "A1"), ("A1", "VDDQ")]) {
        (pin.number, pin.name) = (number.into(), name.into());
    }
    assert_eq!(place(&design, "I(U1:a1)"), Some(p(45.0, 0.0)));
    assert_eq!(place(&design, "I(U1:7)"), Some(p(35.0, 0.0)));
    assert_eq!(place(&design, "I(U1:vddq)"), Some(p(45.0, 0.0)));
}

/// Where the probe for a signal is, on the first sheet instance.
fn place(design: &Design, signal: &str) -> Option<Point> {
    let project = Project::analyze(design, None);
    let (instance, probe) = place_signal(design, &project, signal)?;
    assert_eq!(instance, 0);
    Some(probe.position)
}

#[test]
fn a_part_has_the_pins_of_the_unit_that_the_sheet_shows() {
    let mut design = design();
    let schematic = design.schematic.as_mut().unwrap();
    let path = schematic.instances[0].path.clone();
    let sheet = &mut schematic.sheets[0];
    sheet.wires.clear();
    sheet.labels.clear();
    let part = &mut sheet.symbols[0];
    part.unit = 1;
    part.instance_units = [(path, 2)].into();
    part.other_units = vec![UnitBody {
        unit: 2,
        pins: vec![pin("5", p(25.0, 0.0)), pin("6", p(35.0, 0.0))],
        ..UnitBody::default()
    }];
    assert_eq!(place(&design, "I(R1:6)"), Some(p(35.0, 0.0)));
    assert_eq!(place(&design, "I(R1)"), Some(p(25.0, 0.0)));

    // A net that is nothing but two pins at one place.
    let project = Project::analyze(&design, None);
    let net = project.nets.iter().find(|n| n.pins.len() == 2).unwrap();
    assert!(net.wires.is_empty() && net.labels.is_empty());
    let signal = format!("V({})", net.name);
    assert_eq!(place(&design, &signal), Some(p(35.0, 0.0)));
}

#[test]
fn nets_are_found_by_the_names_that_spice_has_for_them() {
    let mut design = design();
    let sheet = &mut design.schematic.as_mut().unwrap().sheets[0];
    // The last two are one name in SPICE, and the last three but for case.
    let names = [
        "~{CLK}", "V_{OUT}", "D<1>", "a%b,c", "X{1}", "N~1", "n(1", "N[1",
    ];
    let pins = (1..=names.len()).map(|y| pin(&y.to_string(), p(-1.0, y as f64)));
    sheet.symbols = vec![SchSymbol {
        designator: "J1".into(),
        pins: pins.collect(),
        ..SchSymbol::default()
    }];
    sheet.wires = (1..=names.len())
        .map(|y| wire(p(-1.0, y as f64), p(1.0, y as f64)))
        .collect();
    sheet.labels = (1..)
        .zip(names)
        .map(|(y, name)| label(LabelKind::Local, name, p(0.0, f64::from(y))))
        .collect();
    for (signal, y) in [
        ("V(/_clk)", 1.0),
        ("V(/~{CLK})", 1.0),
        ("V(/vout)", 2.0),
        ("V(/d_1_)", 3.0),
        ("V(/a_b_c)", 4.0),
        ("V(/x_1_)", 5.0),
        ("V(/n~1)", 6.0),
        ("V(/n(1)", 7.0),
        ("V(/n[1)", 8.0),
    ] {
        assert_eq!(place(&design, signal), Some(p(0.0, y)), "{signal}");
    }
    assert!(place(&design, "V(/n_1)").is_some());
    assert_eq!(place(&design, "V(/clk)"), None);
}
