//! Electrical properties joined over whole designs.
#![cfg(feature = "electrical")]

use std::collections::BTreeMap;

use ecad_model::electrical::{FaultKind, Level, Property, Resolved, Role, Value};
use ecad_model::geometry::Point;
use ecad_model::schematic::{
    CustomProperties, LabelKind, NetLabel, Pin, PinElectrical, SchSymbol, Sheet, SheetSymbol,
};
use ecad_model::{AlternatePart, Design, Variant};
use ecad_project::electrical::{Basis, Electrical, Place, revision};
use ecad_project::{PinRef, Project};

mod common;
use common::{board_of, kicad, label, p, sheet, wire};

type Pairs<'a> = &'a [(&'a str, &'a str)];

fn properties(all: Pairs<'_>) -> BTreeMap<String, String> {
    let named = all
        .iter()
        .map(|(k, v)| (format!("em.v1.{k}"), (*v).to_owned()));
    named.collect()
}

#[expect(
    clippy::unnecessary_box_returns,
    reason = "the model keeps them in a box"
)]
fn custom(own: Pairs<'_>, library: Pairs<'_>) -> Box<CustomProperties> {
    Box::new(CustomProperties {
        own: properties(own),
        library: properties(library),
    })
}

fn pin(number: &str, electrical: PinElectrical, at: Point) -> Pin {
    Pin {
        number: number.into(),
        position: at,
        electrical,
        ..Pin::default()
    }
}

fn part(designator: &str, pins: Vec<Pin>) -> SchSymbol {
    SchSymbol {
        designator: designator.into(),
        lib_id: "lab:Part".into(),
        uid: Some(format!("uid-{designator}")),
        unit: 1,
        pins,
        ..SchSymbol::default()
    }
}

/// A label with properties.
fn stating(kind: LabelKind, name: &str, at: Point, all: Pairs<'_>) -> NetLabel {
    NetLabel {
        custom: properties(all),
        uid: Some(format!("uid-{name}")),
        ..label(kind, name, at)
    }
}

fn analyze(design: &Design) -> Electrical {
    Electrical::analyze(design, &Project::analyze(design, None))
}

fn kinds(found: &Electrical) -> Vec<(Place, FaultKind)> {
    found.faults().map(|(place, f)| (place, f.kind)).collect()
}

/// U1 pin 1 drives U2 pin 1 over a wire, and nothing names the net.
fn pair() -> Sheet {
    let mut s = sheet("root");
    let mut driver = pin("1", PinElectrical::Output, p(0.0, 0.0));
    driver.custom = Some(custom(
        &[("rise_time_s", "1e-9")],
        &[("rise_time_s", "2e-9"), ("voltage_swing_v", "3.3")],
    ));
    let mut load = pin("1", PinElectrical::Input, p(10.0, 0.0));
    load.custom = Some(custom(&[("allowable_noise_v", "0.1")], &[]));
    s.symbols = vec![part("U1", vec![driver]), part("U2", vec![load])];
    s.wires.push(wire(p(0.0, 0.0), p(10.0, 0.0)));
    s
}

const U1_1: PinRef = PinRef {
    instance: 0,
    symbol: 0,
    pin: 0,
};

#[test]
fn a_net_without_a_name_has_the_values_of_its_pins_and_directives() {
    // PV-EM-4.1, 4.2, 4.5
    let mut s = pair();
    let spectrum = r#"[{"f_min_hz":20000,"f_max_hz":20000}]"#;
    s.labels.push(stating(
        LabelKind::Directive,
        "",
        p(5.0, 0.0),
        &[("spectrum", spectrum)],
    ));
    let board = board_of(&[
        ("U1", "1", "N1"),
        ("U2", "1", "N1"),
        ("H1", "1", "N1"),
        ("U2", "9", "X"),
    ]);
    let found = analyze(&kicad(vec![s], Some(board)));
    assert_eq!(found.basis, Basis::Schematic);
    let net = found.board_net_named("N1").unwrap();
    assert!(net.name.starts_with("Net-("), "{}", net.name);
    let e = &net.electrical;
    assert_eq!(
        (e.aggressor.rise_time_s, e.aggressor.voltage_swing_v),
        (Some(1e-9), Some(3.3))
    );
    assert_eq!(e.victim.allowable_noise_v, Some(0.1));
    assert_eq!(e.from[&Property::Spectrum], ["directive"]);
    assert_eq!(
        (&e.drivers[..], &e.receivers[..]),
        (&["U1 pin 1".to_owned()][..], &["U2 pin 1".to_owned()][..])
    );

    // The pin is the same from the sheet, from its pad and in the net. A pad without a pin has the net alone.
    let u1 = found.pin(U1_1).unwrap();
    assert_eq!(found.pad(0), Some(u1));
    assert_eq!((found.pad(2), found.pad(3)), (None, None));
    assert_eq!(found.board_net(0), Some(net));
    assert_eq!(found.board_net(1), None);
    assert_eq!(found.net(&net.name), Some(net));
    let rise = &u1.values.values[&Property::RiseTimeS];
    assert_eq!(
        (rise.origins[0].level, rise.origins[0].object.as_str()),
        (Level::Pin, "U1 pin 1")
    );
    assert_eq!(
        (
            rise.origins[0].uid.as_deref(),
            rise.origins[0].pin.as_deref()
        ),
        (Some("uid-U1"), Some("1"))
    );
    assert_eq!(rise.replaced[0].0.object, "library symbol lab:Part pin 1");
    assert_eq!(
        u1.values.values[&Property::Spectrum].origins[0].level,
        Level::Net
    );
    assert_eq!(kinds(&found), []);
    let c = found.coverage;
    assert_eq!(
        (c.nets, c.nets_with_values, c.pins, c.pins_with_values),
        (1, 1, 2, 2)
    );
    assert_eq!((c.board_nets, c.board_nets_with_values), (2, 1));
}

#[test]
fn a_design_without_properties_has_no_values() {
    // PV-EM-4.9: the type of a pin alone is no value.
    let mut s = pair();
    for symbol in &mut s.symbols {
        symbol.pins[0].custom = None;
    }
    let found = analyze(&kicad(vec![s], None));
    assert_eq!(found.requests().len(), 0);
    assert!(found.pins.iter().all(|p| p.values.values.is_empty()));
    assert_eq!(
        (found.coverage.nets, found.coverage.nets_with_values),
        (1, 0)
    );
}

#[test]
fn a_directive_of_a_class_states_defaults_for_its_own_net_alone() {
    // PV-EM-4.3
    let class = |key: &str, at, all: Pairs<'_>| {
        let mut l = stating(LabelKind::Directive, "", at, all);
        l.parameters.insert(key.into(), "FAST".into());
        l
    };
    let mut s = pair();
    let stated: Pairs<'_> = &[
        ("target_impedance_ohm", "50"),
        ("rise_time_s", "9e-9"),
        ("fall_time_s", "3e-9"),
    ];
    s.labels.push(class("Netclass", p(5.0, 0.0), stated));
    // The same class on another net, without values.
    s.symbols.push(part(
        "R1",
        vec![pin("1", PinElectrical::Passive, p(0.0, 20.0))],
    ));
    s.symbols.push(part(
        "R2",
        vec![pin("1", PinElectrical::Passive, p(10.0, 20.0))],
    ));
    s.wires.push(wire(p(0.0, 20.0), p(10.0, 20.0)));
    s.labels.push(class("Net Class Name", p(5.0, 20.0), &[]));
    let mut design = kicad(vec![s], None);
    let found = analyze(&design);
    assert_eq!(kinds(&found), []);
    let net = &found.nets[found.pin(U1_1).unwrap().net.unwrap()];
    assert_eq!(net.electrical.target_impedance_ohm, Some(50.0));
    // The pin is stronger where it states a value, and the default reaches the driver where it does not.
    assert_eq!(net.electrical.aggressor.rise_time_s, Some(1e-9));
    assert_eq!(net.electrical.aggressor.fall_time_s, Some(3e-9));
    assert_eq!(found.coverage.nets_with_values, 1);

    // An annotation of the net is stronger than its class, and cannot state what belongs to a pin.
    let sheet = &mut design.schematic.as_mut().unwrap().sheets[0];
    let own: Pairs<'_> = &[
        ("target_impedance_ohm", "45"),
        ("source_impedance_ohm", "30"),
    ];
    sheet
        .labels
        .push(stating(LabelKind::Global, "CLK", p(2.0, 0.0), own));
    let found = analyze(&design);
    let net = found.net("CLK").unwrap();
    assert_eq!(net.electrical.target_impedance_ohm, Some(45.0));
    assert_eq!(net.electrical.aggressor.source_impedance_ohm, None);
    let faults: Vec<_> = found.faults().collect();
    assert_eq!(faults.len(), 1);
    assert_eq!(
        (faults[0].1.kind, faults[0].1.origins[0].uid.as_deref()),
        (FaultKind::WrongScope, Some("uid-CLK"))
    );
}

#[test]
fn typed_pins_cannot_promote_inherited_net_defaults_over_explicit_values() {
    let mut s = pair();
    let driver = &mut s.symbols[0].pins[0];
    let stated = [("repetition_frequency_hz", "10"), ("spectrum", "[]")];
    driver.custom = Some(custom(&stated, &[]));
    for (name, kind, x) in [
        ("U3", PinElectrical::Output, 3.0),
        ("U4", PinElectrical::Input, 7.0),
    ] {
        s.symbols.push(part(name, vec![pin("1", kind, p(x, 0.0))]));
    }
    let defaults = [
        ("allowable_noise_v", "0.01"),
        ("repetition_frequency_hz", "1000"),
        ("spectrum", r#"[{"f_min_hz":10,"f_max_hz":20}]"#),
        ("fall_time_s", "2e-9"),
    ];
    let mut class = stating(LabelKind::Directive, "", p(5.0, 0.0), &defaults);
    class.parameters.insert("Netclass".into(), "FAST".into());
    s.labels.push(class);
    let found = analyze(&kicad(vec![s], None));
    let net = &found.nets[0].electrical;
    assert_eq!(net.victim.allowable_noise_v, Some(0.1));
    assert_eq!(net.from[&Property::AllowableNoiseV], ["U2 pin 1"]);
    assert_eq!(net.aggressor.repetition_frequency_hz, Some(10.0));
    assert_eq!(net.aggressor.spectrum, Some(vec![]));
    assert_eq!(net.aggressor.fall_time_s, Some(2e-9));
    assert_eq!(
        found.pins[3].values.number(Property::AllowableNoiseV),
        Some(0.01)
    );
}

fn clock_with_labels(local: Pairs<'_>) -> Sheet {
    let mut s = pair();
    s.labels.push(stating(
        LabelKind::Global,
        "CLK",
        p(2.0, 0.0),
        &[("routing_priority", "1")],
    ));
    s.labels
        .push(stating(LabelKind::Local, "CLK", p(4.0, 0.0), local));
    s
}

#[test]
fn conflicts_alone_do_not_count_as_pin_values() {
    let mut s = clock_with_labels(&[("routing_priority", "2")]);
    for symbol in &mut s.symbols {
        symbol.pins[0].custom = None;
    }
    let found = analyze(&kicad(vec![s], None));
    assert_eq!(found.coverage.pins_with_values, 0);
    assert_eq!(found.coverage.nets_with_values, 0);
    assert_eq!(found.coverage.nets_with_conflicts, 1);
    assert_eq!(kinds(&found), [(Place::Net(0), FaultKind::Conflict)]);
}

#[test]
fn labels_of_one_net_that_disagree_are_reported_once() {
    // PV-EM-4.2, 4.8
    let s = clock_with_labels(&[("routing_priority", "2")]);
    let found = analyze(&kicad(vec![s], None));
    let net = found.net("CLK").unwrap();
    assert_eq!(net.electrical.routing_priority, None);
    assert!(
        net.electrical
            .conflicts
            .contains(&Property::RoutingPriority)
    );
    assert_eq!(kinds(&found), [(Place::Net(0), FaultKind::Conflict)]);
    let (_, fault) = found.faults().next().unwrap();
    assert_eq!(fault.objects, ["global label CLK", "label CLK"]);
    assert_eq!(found.coverage.nets_with_conflicts, 1);
}

#[test]
fn supply_pins_do_not_become_sources() {
    // PV-EM-2.5, 4.4: by their type, by a power symbol on the net and by the name of a ground.
    let mut s = sheet("root");
    let mut u1 = part(
        "U1",
        vec![
            pin("1", PinElectrical::Output, p(0.0, 0.0)),
            pin("2", PinElectrical::PowerIn, p(0.0, 10.0)),
            pin("3", PinElectrical::Passive, p(0.0, 20.0)),
            pin("4", PinElectrical::Passive, p(0.0, 30.0)),
        ],
    );
    let stated: Pairs<'_> = &[
        ("voltage_swing_v", "5"),
        ("aggressiveness", "3"),
        ("role", "\"driver\""),
    ];
    u1.custom = Some(custom(stated, &[]));
    let mut supply = part(
        "#PWR1",
        vec![pin("1", PinElectrical::PowerIn, p(0.0, 30.0))],
    );
    supply.power = true;
    supply.value = "+3V3".into();
    supply.custom = Some(custom(&[], &[("allowable_noise_v", "0.05")]));
    s.symbols = vec![u1, supply];
    s.labels = vec![
        label(LabelKind::Local, "SIG", p(0.0, 0.0)),
        label(LabelKind::Local, "RAIL", p(0.0, 10.0)),
        label(LabelKind::Local, "GND", p(0.0, 20.0)),
        label(LabelKind::Power, "+3V3", p(0.0, 30.0)),
    ];
    let found = analyze(&kicad(vec![s], None));
    let requests = found.requests();
    assert_eq!(
        requests.keys().copied().collect::<Vec<_>>(),
        ["+3V3", "/SIG"]
    );
    assert_eq!(requests["/SIG"].aggressiveness, Some(3.0));
    // The library of a power symbol gives a default for its nets.
    let rail = requests["+3V3"];
    assert_eq!(
        (rail.aggressiveness, rail.victim.allowable_noise_v),
        (None, Some(0.05))
    );
    assert_eq!(
        rail.from[&Property::AllowableNoiseV],
        ["library symbol lab:Part"]
    );
    let role = |i: usize| found.pins[i].values.value(Property::Role).cloned();
    assert_eq!(role(2), Some(Value::Role(Role::Ground)));
    assert_eq!(role(3), Some(Value::Role(Role::Power)));
    // The power symbol is no end of the net.
    let power = PinRef {
        instance: 0,
        symbol: 1,
        pin: 0,
    };
    assert_eq!((found.pins.len(), found.pin(power)), (4, None));
}

#[test]
fn a_power_symbol_marks_a_supply_even_with_only_an_ordinary_net_label() {
    let mut s = sheet("root");
    let at = p(0.0, 0.0);
    let mut input = part("U1", vec![pin("1", PinElectrical::Passive, at)]);
    input.custom = Some(custom(&[("voltage_swing_v", "5")], &[]));
    let mut supply = part("#PWR1", vec![pin("1", PinElectrical::PowerIn, at)]);
    supply.power = true;
    supply.value = "VCC".into();
    supply.custom = Some(custom(&[("routing_priority", "4")], &[]));
    s.symbols = vec![input, supply];
    s.labels.push(label(LabelKind::Global, "VCC", at));
    let found = analyze(&kicad(vec![s], None));
    let net = &found.net("VCC").unwrap().electrical;
    assert_eq!(net.routing_priority, Some(4.0));
    assert_eq!(net.aggressor.voltage_swing_v, None);
    assert_eq!(net.drivers, [""; 0]);
    assert_eq!(
        found.pins[0].values.value(Property::Role),
        Some(&Value::Role(Role::Power))
    );
}

#[test]
fn pins_on_top_of_each_other_are_one_end() {
    // PV-EM-4.6
    let mut s = sheet("root");
    let mut stacked: Vec<_> = ["10", "2", "3"]
        .map(|n| pin(n, PinElectrical::Output, p(0.0, 0.0)))
        .into();
    stacked[0].custom = Some(custom(&[("voltage_swing_v", "5")], &[]));
    stacked[2].name = "OTHER".into();
    s.symbols = vec![
        part("U1", stacked),
        part("U2", vec![pin("1", PinElectrical::Input, p(5.0, 0.0))]),
    ];
    s.wires.push(wire(p(0.0, 0.0), p(5.0, 0.0)));
    let board = board_of(&[("U1", "2", "A"), ("U1", "10", "A"), ("U1", "3", "A")]);
    let found = analyze(&kicad(vec![s], Some(board)));
    let ends: Vec<_> = found
        .pins
        .iter()
        .map(|p| (p.name.as_str(), p.numbers.len(), p.pads.clone()))
        .collect();
    assert_eq!(
        ends,
        [
            ("U1 pin 2", 2, vec![0, 1]),
            ("U1 pin 3", 1, vec![2]),
            ("U2 pin 1", 1, vec![])
        ]
    );
    assert_eq!(found.pad(0), found.pad(1));
    assert_eq!(
        found.nets[0].electrical.aggressor.voltage_swing_v,
        Some(5.0)
    );
}

#[test]
fn units_of_a_part_keep_their_own_values() {
    // PV-EM-4.6: pin 9 is drawn in both units and is one end.
    let unit = |unit: u32, number: &str, x: f64, strength: &str| {
        let mut signal = pin(number, PinElectrical::Output, p(x, 0.0));
        signal.custom = Some(custom(&[("voltage_swing_v", "1")], &[]));
        let shared = pin("9", PinElectrical::Input, p(x, 10.0));
        SchSymbol {
            unit,
            unit_count: 2,
            custom: Some(custom(&[("drive_setting", strength)], &[])),
            ..part("U1", vec![signal, shared])
        }
    };
    let mut s = sheet("root");
    s.symbols = vec![
        unit(1, "1", 0.0, "\"weak\""),
        unit(2, "2", 50.0, "\"strong\""),
    ];
    for x in [0.0, 50.0] {
        s.labels.push(label(LabelKind::Local, "EN", p(x, 10.0)));
    }
    let found = analyze(&kicad(vec![s], None));
    let names: Vec<_> = found
        .pins
        .iter()
        .map(|p| (p.name.as_str(), p.symbol_pins.len()))
        .collect();
    assert_eq!(names, [("U1 pin 1", 1), ("U1 pin 2", 1), ("U1 pin 9", 2)]);
    let drive = |i: usize| found.pins[i].values.value(Property::DriveSetting).cloned();
    assert_eq!(drive(0), Some(Value::Text("weak".into())));
    assert_eq!(drive(1), Some(Value::Text("strong".into())));
    assert_eq!(drive(2), None);
    // The part as a whole has no one setting. That is said once and not again for the shared pin.
    assert_eq!(kinds(&found), [(Place::Part(0), FaultKind::Conflict)]);
}

/// A child sheet with U3 behind the port OUT, placed twice below a root that has a label on each entry.
fn channels(per_use: bool) -> Design {
    let mut root = sheet("root");
    for (i, uid) in ["a", "b"].into_iter().enumerate() {
        let at = p(0.0, 20.0 * i as f64);
        root.sheet_symbols.push(SheetSymbol {
            name: format!("ch{i}"),
            file_name: "child.sch".into(),
            uid: Some(uid.into()),
            pins: vec![label(LabelKind::SheetPin, "OUT", at)],
            ..SheetSymbol::default()
        });
        root.labels
            .push(label(LabelKind::Local, &format!("OUT{i}"), at));
    }
    let mut child = sheet("child");
    let mut output = pin("1", PinElectrical::Output, p(0.0, 0.0));
    output.custom = Some(custom(&[("current_swing_a", "2")], &[]));
    let mut u3 = part("U3", vec![output]);
    if per_use {
        for (path, name) in [("/a", "U3"), ("/b", "U4")] {
            u3.instance_designators.insert(path.into(), name.into());
        }
    }
    child.symbols.push(u3);
    child
        .labels
        .push(label(LabelKind::Hierarchical, "OUT", p(0.0, 0.0)));
    kicad(vec![root, child], None)
}

#[test]
fn each_use_of_a_sheet_has_its_own_pins() {
    // PV-EM-4.7
    for (per_use, names) in [
        (true, ["U3 pin 1", "U4 pin 1"]),
        (false, ["U3 pin 1", "U3 pin 1"]),
    ] {
        let found = analyze(&channels(per_use));
        let ends: Vec<_> = found.pins.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(ends, names);
        let sheets: Vec<_> = found
            .pins
            .iter()
            .map(|p| {
                p.values.values[&Property::CurrentSwingA].origins[0]
                    .sheet
                    .as_str()
            })
            .collect();
        assert_eq!(sheets, ["/a", "/b"]);
        let nets: Vec<_> = found
            .nets
            .iter()
            .map(|n| n.electrical.aggressor.current_swing_a)
            .collect();
        assert_eq!(nets, [Some(2.0), Some(2.0)]);
    }
}

#[test]
fn a_sheet_entry_speaks_for_the_net_behind_it() {
    // PV-EM-4.2
    let mut design = channels(true);
    let root = &mut design.schematic.as_mut().unwrap().sheets[0];
    root.sheet_symbols[1].pins[0].custom = properties(&[("routing_priority", "7")]);
    let found = analyze(&design);
    let priorities: Vec<_> = found
        .nets
        .iter()
        .map(|n| n.electrical.routing_priority)
        .collect();
    assert_eq!(priorities, [None, Some(7.0)]);
    assert_eq!(kinds(&found), []);
}

#[test]
fn what_is_stated_on_a_bus_is_a_default_for_its_nets() {
    // PV-EM-4.3
    let mut s = sheet("root");
    s.buses.push(wire(p(0.0, 50.0), p(40.0, 50.0)));
    s.labels.push(stating(
        LabelKind::Local,
        "D[0..1]",
        p(0.0, 50.0),
        &[("target_impedance_ohm", "50")],
    ));
    s.labels.push(stating(
        LabelKind::Directive,
        "",
        p(40.0, 50.0),
        &[("routing_priority", "4")],
    ));
    for (i, name) in ["D0", "D1", "D2"].into_iter().enumerate() {
        let at = p(10.0 * i as f64, 0.0);
        s.symbols.push(part(
            &format!("U{i}"),
            vec![pin("1", PinElectrical::Output, at)],
        ));
        let own: Pairs<'_> = if i == 1 {
            &[("target_impedance_ohm", "40")]
        } else {
            &[]
        };
        s.labels.push(stating(LabelKind::Local, name, at, own));
    }
    let found = analyze(&kicad(vec![s], None));
    assert_eq!(kinds(&found), []);
    let of = |name: &str| {
        let e = &found.net(name).unwrap().electrical;
        (e.target_impedance_ohm, e.routing_priority)
    };
    assert_eq!(of("/D0"), (Some(50.0), Some(4.0)));
    assert_eq!(of("/D1"), (Some(40.0), Some(4.0)));
    assert_eq!(of("/D2"), (None, None));
}

#[test]
fn a_label_on_no_net_is_reported() {
    // PV-EM-4.2
    let mut s = pair();
    s.labels.push(stating(
        LabelKind::Local,
        "LOST",
        p(90.0, 90.0),
        &[("routing_priority", "4")],
    ));
    let found = analyze(&kicad(vec![s], None));
    assert_eq!(kinds(&found), [(Place::Design, FaultKind::Unattached)]);
    assert_eq!(
        found.other_faults[0].origins[0].uid.as_deref(),
        Some("uid-LOST")
    );
    assert_eq!(found.other_faults[0].key, "em.v1.routing_priority");
}

#[test]
fn parts_that_are_not_fitted_do_not_count() {
    // PV-EM-4.10
    let mut design = kicad(vec![pair()], None);
    let mut bare = Variant::new("bare");
    bare.part_mut("U1").dnp = Some(true);
    let mut other = Variant::new("other");
    other.part_mut("U1").alternate = Some(AlternatePart {
        lib_id: "lab:Other".into(),
        ..AlternatePart::default()
    });
    design.variants = vec![bare, other];
    let of = |name| Electrical::analyze(&design, &Project::analyze(&design, Some(name)));
    let bare = of("bare");
    assert_eq!(bare.variant.as_deref(), Some("bare"));
    assert_eq!(bare.nets[0].electrical.aggressor.rise_time_s, None);
    assert_eq!(bare.nets[0].electrical.victim.allowable_noise_v, Some(0.1));
    // The pin still has its values for a view.
    assert_eq!(
        bare.pin(U1_1).unwrap().values.number(Property::RiseTimeS),
        Some(1e-9)
    );
    assert!(!bare.part(0).unwrap().fitted);
    // Another part: what its library would say is not known.
    let other = of("other");
    let u1 = other.pin(U1_1).unwrap();
    assert_eq!(u1.values.number(Property::RiseTimeS), Some(1e-9));
    assert_eq!(u1.values.number(Property::VoltageSwingV), None);
    assert_eq!(kinds(&other), [(Place::Part(0), FaultKind::OtherPart)]);
    let all = [analyze(&design).revision, bare.revision, other.revision];
    assert!(all[0] != all[1] && all[1] != all[2] && all[0] != all[2]);
}

#[test]
fn a_board_net_of_several_nets_has_no_values_unless_one_has_its_name() {
    // PV-EM-4.5
    let two = |board_net: &str| {
        let mut s = sheet("root");
        for (i, name) in ["A", "B"].into_iter().enumerate() {
            let at = p(10.0 * i as f64, 0.0);
            s.symbols.push(part(
                &format!("U{i}"),
                vec![pin("1", PinElectrical::Output, at)],
            ));
            s.labels.push(stating(
                LabelKind::Global,
                name,
                at,
                &[("routing_priority", "4")],
            ));
        }
        analyze(&kicad(
            vec![s],
            Some(board_of(&[("U0", "1", board_net), ("U1", "1", board_net)])),
        ))
    };
    let joined = two("X");
    assert_eq!(
        (joined.board_net(0), joined.board_requests().len()),
        (None, 0)
    );
    assert_eq!(kinds(&joined), [(Place::Design, FaultKind::AmbiguousNet)]);
    assert_eq!(
        joined.other_faults[0].objects,
        ["board net X", "net A", "net B"]
    );
    let named = two("B");
    assert_eq!(named.board_net(0).unwrap().name, "B");
    assert_eq!((named.board_requests().len(), kinds(&named)), (1, vec![]));
}

#[test]
fn a_board_alone_and_a_library_say_what_they_lack() {
    // PV-EM-4.9
    let mut design = Design {
        board: Some(board_of(&[("U1", "1", "A")])),
        ..Design::default()
    };
    let found = analyze(&design);
    assert_eq!(
        (found.basis, found.nets.len(), found.coverage.board_nets),
        (Basis::None, 0, 1)
    );
    assert_eq!((found.board_net(0), found.pad(0)), (None, None));

    design.board = None;
    let mut ground = pin("2", PinElectrical::Passive, p(0.0, 0.0));
    ground.name = "GND".into();
    ground.custom = Some(custom(&[], &[("role", "\"loud\"")]));
    let mut symbol = part(
        "U",
        vec![pin("1", PinElectrical::Output, p(0.0, 0.0)), ground],
    );
    symbol.custom = Some(custom(
        &[],
        &[
            ("voltage_swing_v", "5"),
            ("supply_voltage_v", "5"),
            ("rise_time_s", "-1"),
        ],
    ));
    design.symbols = vec![symbol];
    let found = analyze(&design);
    assert_eq!(found.basis, Basis::Library);
    let library = &found.library[0];
    assert_eq!(library.values.number(Property::VoltageSwingV), Some(5.0));
    assert_eq!(
        library.pins[0].values.number(Property::VoltageSwingV),
        Some(5.0)
    );
    assert_eq!(library.pins[1].values.number(Property::VoltageSwingV), None);
    assert_eq!(
        library.pins[1].values.number(Property::SupplyVoltageV),
        Some(5.0)
    );
    // Once for the symbol and not again for its pins, and once for the pin.
    assert_eq!(kinds(&found), [(Place::Library(0), FaultKind::Invalid); 2]);
}

type Change = fn(&mut Design);

fn root(design: &mut Design) -> &mut Sheet {
    &mut design.schematic.as_mut().unwrap().sheets[0]
}

fn first_pin(design: &mut Design) -> &mut CustomProperties {
    root(design).symbols[0].pins[0].custom.as_mut().unwrap()
}

#[test]
fn a_revision_follows_the_inputs_and_nothing_else() {
    // PV-EM-4.11
    let design = kicad(
        vec![pair()],
        Some(board_of(&[("U1", "1", "N1"), ("U2", "1", "N1")])),
    );
    let of = |design: &Design| revision(design, &Project::analyze(design, None));
    let first = of(&design);
    assert_eq!(first.len(), 16);
    assert_eq!(
        (analyze(&design).revision, of(&design)),
        (first.clone(), first.clone())
    );
    let same: [Change; 3] = [
        |d| root(d).symbols[0].value = "new".into(),
        |d| {
            first_pin(d).own.insert("Vendor".into(), "x".into());
        },
        |d| d.board.as_mut().unwrap().components[0].position = p(1.0, 1.0),
    ];
    for (i, change) in same.into_iter().enumerate() {
        let mut changed = design.clone();
        change(&mut changed);
        assert_eq!(of(&changed), first, "change {i}");
    }
    let other: [Change; 7] = [
        |d| {
            first_pin(d).own.insert("em.v1.future".into(), "1".into());
        },
        |d| {
            first_pin(d).library.clear();
        },
        |d| root(d).symbols[0].pins[0].electrical = PinElectrical::Passive,
        |d| root(d).symbols[0].do_not_populate = true,
        |d| {
            let clk = label(LabelKind::Global, "CLK", p(0.0, 0.0));
            root(d).labels.push(clk);
        },
        |d| root(d).wires.clear(),
        |d| d.board.as_mut().unwrap().nets[0].name = "N2".into(),
    ];
    for (i, change) in other.into_iter().enumerate() {
        let mut changed = design.clone();
        change(&mut changed);
        assert_ne!(of(&changed), first, "change {i}");
    }
}

#[test]
fn the_order_in_the_file_changes_no_value() {
    // PV-EM-4.1
    let mut s = clock_with_labels(&[("susceptibility", "2")]);
    let first = analyze(&kicad(vec![s.clone()], None));
    s.labels.reverse();
    s.symbols.reverse();
    let second = analyze(&kicad(vec![s], None));
    assert_eq!(first.requests(), second.requests());
}

#[test]
fn a_sheet_entry_speaks_for_its_net_without_a_port_or_an_instance_list() {
    // PV-EM-4.2: the net on the parent sheet is the one of the entry, whatever the child has.
    let mut design = channels(true);
    let schematic = design.schematic.as_mut().unwrap();
    let root = &mut schematic.sheets[0];
    root.sheet_symbols[0].pins[0].custom = properties(&[("routing_priority", "7")]);
    let mut listed = design.clone();
    listed.schematic.as_mut().unwrap().instances.clear();
    assert_eq!(analyze(&listed).requests(), analyze(&design).requests());
    assert_eq!(kinds(&analyze(&listed)), []);

    let schematic = design.schematic.as_mut().unwrap();
    schematic.sheets[1].labels.clear();
    let at = schematic.sheets[0].sheet_symbols[0].pins[0].text.position;
    let load = pin("1", PinElectrical::Input, at);
    schematic.sheets[0].symbols.push(part("U9", vec![load]));
    let found = analyze(&design);
    assert_eq!(kinds(&found), []);
    let net = found.net("/OUT0").unwrap();
    assert_eq!(net.electrical.routing_priority, Some(7.0));
}

#[test]
fn a_sheet_entry_of_a_bus_states_a_default_for_its_nets() {
    // PV-EM-4.3
    let mut root = sheet("root");
    let mut entry = label(LabelKind::SheetPin, "D[0..1]", p(0.0, 0.0));
    entry.custom = properties(&[("target_impedance_ohm", "50")]);
    root.sheet_symbols.push(SheetSymbol {
        name: "ch".into(),
        file_name: "child.sch".into(),
        uid: Some("a".into()),
        pins: vec![entry],
        ..SheetSymbol::default()
    });
    let mut child = sheet("child");
    child
        .labels
        .push(label(LabelKind::Hierarchical, "D[0..1]", p(0.0, 50.0)));
    for (i, name) in ["D0", "D1", "D2"].into_iter().enumerate() {
        let at = p(10.0 * i as f64, 0.0);
        let output = pin("1", PinElectrical::Output, at);
        child.symbols.push(part(&format!("U{i}"), vec![output]));
        child.labels.push(label(LabelKind::Local, name, at));
    }
    let found = analyze(&kicad(vec![root, child], None));
    assert_eq!(kinds(&found), []);
    let targets: Vec<_> = (found.pins.iter())
        .map(|p| {
            let net = &found.nets[p.net.unwrap()];
            net.electrical.target_impedance_ohm
        })
        .collect();
    assert_eq!(targets, [Some(50.0), Some(50.0), None]);
}

#[test]
fn class_defaults_for_pins_that_disagree_are_reported_once() {
    // PV-EM-2.2, 4.8
    let mut s = pair();
    for (x, time) in [(3.0, "3e-9"), (6.0, "4e-9")] {
        let mut l = stating(
            LabelKind::Directive,
            "",
            p(x, 0.0),
            &[("fall_time_s", time)],
        );
        l.parameters.insert("Netclass".into(), "FAST".into());
        s.labels.push(l);
    }
    let found = analyze(&kicad(vec![s], None));
    let net = &found.nets[0].electrical;
    assert_eq!(net.aggressor.fall_time_s, None);
    assert!(net.conflicts.contains(&Property::FallTimeS));
    assert_eq!(kinds(&found), [(Place::Net(0), FaultKind::Conflict)]);
}

#[test]
fn what_is_wrong_in_the_library_is_reported_once_for_a_part_of_units() {
    // PV-EM-4.8
    let unit = |unit: u32, x: f64| {
        let mut shared = pin("9", PinElectrical::Input, p(x, 10.0));
        shared.custom = Some(custom(&[], &[("rise_time_s", "0")]));
        SchSymbol {
            unit,
            unit_count: 2,
            custom: Some(custom(&[], &[("future", "1")])),
            ..part("U1", vec![shared])
        }
    };
    let mut s = sheet("root");
    s.symbols = vec![unit(1, 0.0), unit(2, 50.0)];
    for x in [0.0, 50.0] {
        s.labels.push(label(LabelKind::Local, "EN", p(x, 10.0)));
    }
    assert_eq!(
        kinds(&analyze(&kicad(vec![s], None))),
        [
            (Place::Part(0), FaultKind::UnknownProperty),
            (Place::Pin(0), FaultKind::Invalid)
        ]
    );
}

#[test]
fn a_revision_names_the_part_that_the_variant_fits() {
    // PV-EM-4.11: the fault names it.
    let fitted = |lib_id: &str| {
        let mut design = kicad(vec![pair()], None);
        let mut other = Variant::new("other");
        other.part_mut("U1").alternate = Some(AlternatePart {
            lib_id: lib_id.into(),
            ..AlternatePart::default()
        });
        design.variants = vec![other];
        Electrical::analyze(&design, &Project::analyze(&design, Some("other")))
    };
    let (a, b) = (fitted("lab:A"), fitted("lab:B"));
    assert_ne!(a.parts, b.parts);
    assert_ne!(a.revision, b.revision);
}

#[test]
fn a_pin_names_one_of_the_objects_that_state_the_same_for_its_net() {
    // PV-EM-4.2: with one entry for each pin and label a large supply would take their product.
    let mut s = sheet("root");
    for i in 0..4 {
        let at = p(5.0 * f64::from(i), 0.0);
        let input = pin("1", PinElectrical::PowerIn, at);
        s.symbols.push(part(&format!("U{i}"), vec![input.clone()]));
        let mut supply = part(&format!("#PWR{i}"), vec![input]);
        supply.power = true;
        supply.value = "VCC".into();
        let budget = if i == 3 { "0.1" } else { "0.05" };
        supply.custom = Some(custom(&[("allowable_noise_v", budget)], &[]));
        s.symbols.push(supply);
        s.labels.push(label(LabelKind::Power, "VCC", at));
    }
    let found = analyze(&kicad(vec![s], None));
    let origins = |values: &Resolved| values.values[&Property::AllowableNoiseV].origins.len();
    assert_eq!(origins(&found.nets[0].values), 4);
    // Those that differ are both there, so the pin is in conflict too.
    assert_eq!(found.pins.len(), 4);
    assert!(found.pins.iter().all(|p| origins(&p.values) == 2));
    assert_eq!(kinds(&found), [(Place::Net(0), FaultKind::Conflict)]);
}
