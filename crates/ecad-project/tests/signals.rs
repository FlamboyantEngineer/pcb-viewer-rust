//! PV-PRJ-7.7: signals of a circuit simulation on the sheets.

use ecad_model::Design;
use ecad_model::geometry::{Point, Text};
use ecad_model::schematic::{
    LabelKind, NetLabel, Pin, SchSymbol, Schematic, Sheet, SimProbeKind, Wire,
};
use ecad_project::{Project, place_signal};

fn design() -> Design {
    let pin = |number: &str, x: f64| Pin {
        number: number.into(),
        position: Point::from_mm(x, 0.0),
        ..Pin::default()
    };
    let wire = |points: &[(f64, f64)]| Wire {
        points: points.iter().map(|&(x, y)| Point::from_mm(x, y)).collect(),
        ..Wire::default()
    };
    let part = |designator: &str, x: f64, pins: &str| SchSymbol {
        designator: designator.into(),
        position: Point::from_mm(x, 0.0),
        pins: vec![pin("1", x - 5.0), pin("2", x + 5.0)],
        properties: [("Sim.Pins".to_owned(), pins.to_owned())].into(),
        ..SchSymbol::default()
    };
    let sheet = Sheet {
        symbols: vec![part("R1", 10.0, "1=+ 2=-"), part("U1", 40.0, "1=IN 2=OUT")],
        wires: vec![wire(&[(15.0, 0.0), (35.0, 0.0), (35.0, 2.0)])],
        labels: vec![NetLabel::new(
            LabelKind::Local,
            Text::new("out", Point::from_mm(45.0, 0.0)),
        )],
        ..Sheet::default()
    };
    let schematic = Schematic {
        sheets: vec![sheet],
        ..Schematic::default()
    };
    let mut design = Design::new(ecad_model::SourceFormat::KiCad, "a.kicad_sch");
    design.schematic = Some(schematic);
    design.ensure_instances();
    design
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
        Some((SimProbeKind::Voltage, Point::from_mm(25.0, 0.0)))
    );
    assert_eq!(
        at("V(/OUT)"),
        Some((SimProbeKind::Voltage, Point::from_mm(45.0, 0.0)))
    );
    assert_eq!(
        at("I(R1)"),
        Some((SimProbeKind::Current, Point::from_mm(5.0, 0.0)))
    );
    assert_eq!(
        at("i(xu1:out)"),
        Some((SimProbeKind::Current, Point::from_mm(45.0, 0.0)))
    );
    assert_eq!(
        at("P(U1)"),
        Some((SimProbeKind::Power, Point::from_mm(40.0, 0.0)))
    );
    for wrong in ["V(/in)", "I(R2)", "V(/out) * 2", "X(R1)", "", "P()"] {
        assert_eq!(at(wrong), None, "{wrong}");
    }
}
