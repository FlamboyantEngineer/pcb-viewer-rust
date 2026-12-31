//! The invented design that the readers, the router and the apps share, and what follows from it.
//!
//! After a wanted change run the test with `ECAD_WRITE_GOLDEN=1` and read the difference.
#![cfg(feature = "electrical")]

use std::collections::BTreeMap;
use std::path::Path;

use ecad_model::Design;
use ecad_model::electrical::{Assumption, FaultKind, NetElectrical, Property};
use ecad_model::schematic::{
    CustomProperties, LabelKind, NetLabel, Pin, PinElectrical, SchSymbol, SheetSymbol,
};
use ecad_project::Project;
use ecad_project::electrical::Electrical;
use serde::Serialize;

mod common;
use common::{board_of, kicad, label, p, sheet, wire};

type Pairs<'a> = &'a [(&'a str, &'a str)];

/// Three ranges of a switching signal: its frequency, its edges and a tone, the last with a level of its own.
const PWM: &str = r#"[{"f_min_hz":20000,"f_max_hz":20000,"kind":"switching"},{"f_min_hz":10000000,"f_max_hz":350000000,"kind":"edge"},{"f_min_hz":80000000,"f_max_hz":80000000,"level":0.25,"kind":"tone"}]"#;
const DATASHEET: &str = r#"{"source_kind":"datasheet","source_ref":"lab-driver.pdf rev B, table 6","confidence":"high","conditions":{"supply_v":3.3}}"#;
const ESTIMATE: &str =
    r#"{"source_kind":"estimate","confidence":"low","note":"from the edge of a similar part"}"#;

fn properties(all: Pairs<'_>) -> BTreeMap<String, String> {
    let named = all
        .iter()
        .map(|(k, v)| (format!("em.v1.{k}"), (*v).to_owned()));
    named.collect()
}

fn pin(
    (number, name): (&str, &str),
    electrical: PinElectrical,
    row: f64,
    column: f64,
    [own, library]: [Pairs<'_>; 2],
) -> Pin {
    let custom = CustomProperties {
        own: properties(own),
        library: properties(library),
    };
    Pin {
        number: number.into(),
        name: name.into(),
        electrical,
        position: p(column, row),
        custom: (custom != CustomProperties::default()).then(|| Box::new(custom)),
        ..Pin::default()
    }
}

fn part(
    designator: &str,
    lib_id: &str,
    [own, library]: [Pairs<'_>; 2],
    pins: Vec<Pin>,
) -> SchSymbol {
    let custom = CustomProperties {
        own: properties(own),
        library: properties(library),
    };
    SchSymbol {
        designator: designator.into(),
        value: lib_id.trim_start_matches("lab:").into(),
        lib_id: lib_id.into(),
        uid: Some(format!("0000-{designator}")),
        unit: 1,
        custom: (custom != CustomProperties::default()).then(|| Box::new(custom)),
        pins,
        ..SchSymbol::default()
    }
}

fn stating(
    uid: &str,
    kind: LabelKind,
    name: &str,
    row: f64,
    column: f64,
    all: Pairs<'_>,
) -> NetLabel {
    NetLabel {
        custom: properties(all),
        uid: Some(uid.into()),
        ..label(kind, name, p(column, row))
    }
}

/// U1 drives a PWM line with two loads. U1 and U3 both drive a fault line. Two labels of a mode line disagree. A channel
/// sheet is placed twice. One net has no name, and one value is malformed.
fn design() -> Design {
    use PinElectrical::{Input, Output, Passive, PowerIn};
    const NONE: [Pairs<'_>; 2] = [&[], &[]];
    let mut root = sheet("root");
    let symbol: [Pairs<'_>; 2] = [
        &[("supply_voltage_v", "3.3"), ("operating_mode", r#""pwm""#)],
        &[
            ("supply_voltage_v", "5"),
            ("source_impedance_ohm", "33"),
            ("future_field", r#"{"kept":[1,2]}"#),
        ],
    ];
    let pwm: [Pairs<'_>; 2] = [
        &[("rise_time_s", "2e-9"), ("rise_time_s__meta", ESTIMATE)],
        &[
            ("role", r#""driver""#),
            ("rise_time_s", "5e-9"),
            ("rise_time_s__meta", DATASHEET),
            ("fall_time_s", "4e-9"),
            ("edge_time_basis", r#""10_90""#),
            ("voltage_low_v", "0"),
            ("voltage_high_v", "3.3"),
            ("spectrum", r#"[{"f_min_hz":0,"f_max_hz":1000000}]"#),
        ],
    ];
    root.symbols = vec![
        part(
            "U1",
            "lab:Driver",
            symbol,
            vec![
                pin(("1", "PWM"), Output, 0.0, 0.0, pwm),
                pin(
                    ("2", "FAULT"),
                    Output,
                    10.0,
                    0.0,
                    [&[("voltage_swing_v", "3.3")], &[]],
                ),
                pin(
                    ("3", "MODE"),
                    Input,
                    20.0,
                    0.0,
                    [&[("input_capacitance_f", "0")], &[]],
                ),
                pin(("4", "GND"), PowerIn, 30.0, 0.0, NONE),
            ],
        ),
        part(
            "U2",
            "lab:Load",
            NONE,
            vec![
                pin(
                    ("1", "IN"),
                    Input,
                    0.0,
                    50.0,
                    [
                        &[],
                        &[("allowable_noise_v", "0.4"), ("load_impedance_ohm", "1e5")],
                    ],
                ),
                pin(("2", "GND"), PowerIn, 30.0, 50.0, NONE),
                // Without a pad on the board.
                pin(("3", "TEST"), Passive, 40.0, 50.0, NONE),
            ],
        ),
        part(
            "U3",
            "lab:Load",
            NONE,
            vec![
                pin(
                    ("1", "IN"),
                    Input,
                    0.0,
                    100.0,
                    [
                        &[("allowable_noise_v", "0.05")],
                        &[("allowable_noise_v", "0.4"), ("load_impedance_ohm", "1e5")],
                    ],
                ),
                pin(
                    ("2", "FAULT"),
                    Output,
                    10.0,
                    100.0,
                    [&[("voltage_swing_v", "5"), ("rise_time_s", "fast")], &[]],
                ),
                pin(
                    ("3", "SENSE"),
                    Input,
                    60.0,
                    0.0,
                    [&[("susceptibility", "0")], &[]],
                ),
            ],
        ),
        part(
            "R1",
            "lab:R",
            NONE,
            vec![
                pin(
                    ("1", ""),
                    Passive,
                    60.0,
                    50.0,
                    [
                        &[(
                            "susceptibility_spectrum",
                            r#"[{"f_min_hz":0,"f_max_hz":0},{"f_min_hz":1000,"f_max_hz":2000}]"#,
                        )],
                        &[],
                    ],
                ),
                pin(("2", ""), Passive, 30.0, 60.0, NONE),
            ],
        ),
    ];
    root.wires.push(wire(p(0.0, 60.0), p(50.0, 60.0)));
    for (name, row, columns) in [
        ("PWM", 0.0, &[0.0, 50.0, 100.0][..]),
        ("FAULT", 10.0, &[0.0, 100.0]),
        ("GND", 30.0, &[0.0, 50.0, 60.0]),
    ] {
        for (i, &column) in columns.iter().enumerate() {
            let uid = format!("0000-{name}-{i}");
            let own: Pairs<'_> = match (name, i) {
                ("PWM", 0) => &[("spectrum", PWM), ("repetition_frequency_hz", "20000")],
                _ => &[],
            };
            root.labels
                .push(stating(&uid, LabelKind::Global, name, row, column, own));
        }
    }
    root.labels.push(stating(
        "0000-MODE-0",
        LabelKind::Global,
        "MODE",
        20.0,
        0.0,
        &[("routing_priority", "1")],
    ));
    root.labels.push(stating(
        "0000-MODE-1",
        LabelKind::Global,
        "MODE",
        20.0,
        0.0,
        &[("routing_priority", "2")],
    ));
    for (i, uid) in ["ch-a", "ch-b"].into_iter().enumerate() {
        let row = 100.0 + 10.0 * i as f64;
        root.sheet_symbols.push(SheetSymbol {
            name: format!("Channel {}", i + 1),
            file_name: "channel.sch".into(),
            uid: Some(uid.into()),
            pins: vec![label(LabelKind::SheetPin, "OUT", p(0.0, row))],
            ..SheetSymbol::default()
        });
        root.labels.push(label(
            LabelKind::Global,
            &format!("OUT{}", i + 1),
            p(0.0, row),
        ));
    }
    let mut channel = sheet("channel");
    let output: Pairs<'_> = &[("current_swing_a", "1.5"), ("spectrum", "[]")];
    let mut q = part(
        "Q1",
        "lab:Switch",
        NONE,
        vec![pin(("1", "D"), Output, 0.0, 0.0, [output, &[]])],
    );
    q.instance_designators = [("/ch-a", "Q1"), ("/ch-b", "Q2")]
        .map(|(k, v)| (k.into(), v.into()))
        .into();
    channel.symbols.push(q);
    channel
        .labels
        .push(label(LabelKind::Hierarchical, "OUT", p(0.0, 0.0)));
    let mut class = stating(
        "0000-CLASS",
        LabelKind::Directive,
        "",
        0.0,
        0.0,
        &[("target_impedance_ohm", "50"), ("aggressiveness", "2")],
    );
    class.parameters.insert("Netclass".into(), "POWER".into());
    channel.labels.push(class);
    let board = board_of(&[
        ("U1", "1", "PWM"),
        ("U1", "2", "FAULT"),
        ("U1", "3", "MODE"),
        ("U1", "4", "GND"),
        ("U2", "1", "PWM"),
        ("U2", "2", "GND"),
        ("U3", "1", "PWM"),
        ("U3", "2", "FAULT"),
        ("U3", "3", "SENSE_PCB"),
        ("R1", "1", "SENSE_PCB"),
        ("R1", "2", "GND"),
        ("Q1", "1", "OUT1"),
        ("Q2", "1", "OUT2"),
        // A pad without a pin.
        ("U3", "EP", "GND"),
    ]);
    kicad(vec![root, channel], Some(board))
}

fn text(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap() + "\n"
}

#[test]
fn the_shared_design_gives_the_shared_values() {
    // PV-EM-5.1, 5.2; KT-EM-3.1, 3.3, AR-EM-19, EM-PC-02
    let design = design();
    let found = Electrical::analyze(&design, &Project::analyze(&design, None));
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/electrical");
    let files = [
        ("design.json", text(&design)),
        ("resolved.json", text(&found)),
        ("requests.json", text(&found.requests())),
    ];
    for (name, new) in &files {
        let file = dir.join(name);
        if std::env::var_os("ECAD_WRITE_GOLDEN").is_some() {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&file, new).unwrap();
        }
        let old = std::fs::read_to_string(&file)
            .unwrap()
            .replace("\r\n", "\n");
        assert!(old == *new, "{name} differs from what the code gives now");
    }

    // A reader of the files gets the same.
    let read: Design = serde_json::from_str(&files[0].1).unwrap();
    assert_eq!(
        Electrical::analyze(&read, &Project::analyze(&read, None)),
        found
    );
    let requests: BTreeMap<String, NetElectrical> = serde_json::from_str(&files[2].1).unwrap();
    assert_eq!(
        requests
            .iter()
            .map(|(k, v)| (k.as_str(), v))
            .collect::<BTreeMap<_, _>>(),
        found.requests()
    );
}

#[test]
fn the_shared_design_shows_what_it_is_for() {
    // PV-EM-5.1
    let design = design();
    let found = Electrical::analyze(&design, &Project::analyze(&design, None));
    let requests = found.requests();
    let pwm = requests["PWM"];
    assert_eq!(pwm.aggressor.spectrum.as_ref().map(Vec::len), Some(3));
    assert_eq!(pwm.victim.allowable_noise_v, Some(0.05));
    assert_eq!(
        (pwm.aggressor.rise_time_s, pwm.aggressor.voltage_swing_v),
        (Some(2e-9), Some(3.3))
    );
    assert!(pwm.assumptions.contains(&Assumption::Estimated));
    let fault = requests["FAULT"];
    assert_eq!(
        (fault.drivers.len(), fault.aggressor.voltage_swing_v),
        (2, Some(5.0))
    );
    assert!(fault.assumptions.contains(&Assumption::SeveralDrivers));
    assert!(
        requests["MODE"]
            .conflicts
            .contains(&Property::RoutingPriority)
    );
    // Zero is a value, and what nobody gives is missing.
    assert_eq!(requests["MODE"].victim.input_capacitance_f, Some(0.0));
    assert_eq!(requests["MODE"].victim.load_impedance_ohm, None);
    assert!(!requests.contains_key("GND"));
    for name in ["OUT1", "OUT2"] {
        assert_eq!(requests[name].target_impedance_ohm, Some(50.0));
        assert_eq!(requests[name].aggressor.spectrum, Some(Vec::new()));
    }
    let sense = found.board_net_named("SENSE_PCB").unwrap();
    assert!(sense.name.starts_with("Net-("));
    assert_eq!(sense.electrical.susceptibility, Some(0.0));
    let kinds: Vec<_> = found
        .faults()
        .map(|(_, f)| (f.kind, f.key.as_str()))
        .collect();
    let expected = [
        (FaultKind::UnknownProperty, "em.v1.future_field"),
        (FaultKind::Invalid, "em.v1.rise_time_s"),
        (FaultKind::Conflict, "em.v1.routing_priority"),
    ];
    assert_eq!(kinds, expected);
}
