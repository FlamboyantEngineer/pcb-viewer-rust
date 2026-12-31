//! Reading, choosing and gathering electrical properties.
#![cfg(feature = "electrical")]

use std::collections::BTreeMap;

use ecad_model::electrical::{
    Annotations, Assumption, Band, Endpoint, FaultKind, Level, MAX_BANDS, MAX_TEXT, Meta,
    NetElectrical, Origin, Property, Resolved, Source, Target, Value, ValueKind, is_key,
    net_electrical, resolve,
};

fn properties(all: &[(&str, &str)]) -> BTreeMap<String, String> {
    let named = all
        .iter()
        .map(|(k, v)| (format!("em.v1.{k}"), (*v).to_owned()));
    named.collect()
}

fn fault_keys(read: &Annotations) -> Vec<(FaultKind, &str)> {
    read.faults
        .iter()
        .map(|f| (f.kind, f.key.as_str()))
        .collect()
}

fn source<'a>(level: Level, object: &str, properties: &'a BTreeMap<String, String>) -> Source<'a> {
    Source {
        origin: Origin {
            level,
            object: object.to_owned(),
            sheet: String::new(),
            uid: None,
            pin: None,
        },
        properties,
    }
}

/// The values of one pin, stated on the pin itself.
fn pin(name: &str, all: &[(&str, &str)]) -> Resolved {
    resolve(
        &[source(Level::Pin, name, &properties(all))],
        Target::Endpoint,
    )
}

/// A net of pins, by name and values, on which nothing is stated for the whole.
fn net_of(pins: &[(&str, &Resolved)]) -> NetElectrical {
    let pins: Vec<_> = pins
        .iter()
        .map(|&(name, values)| Endpoint { name, values })
        .collect();
    net_electrical(&Resolved::default(), &pins)
}

#[test]
fn names_of_the_serde_form_are_those_of_the_contract() {
    // PV-EM-1.1
    for property in Property::ALL {
        let json = serde_json::to_string(&property).unwrap();
        assert_eq!(json, format!("\"{}\"", property.name()));
        assert_eq!(Property::from_key(&property.key()), Some(property));
    }
}

#[test]
fn spectrum_keeps_its_ranges_and_its_missing_levels() {
    // PV-EM-1.5
    let text = r#"[{"f_min_hz":20000,"f_max_hz":20000,"kind":"switching"},{"f_min_hz":10000000,"f_max_hz":350000000,"kind":"edge"},{"f_min_hz":80000000,"f_max_hz":80000000,"level":0.25,"kind":"tone"}]"#;
    let value = Value::parse(Property::Spectrum, text).unwrap();
    let Value::Spectrum(bands) = &value else {
        panic!("not a spectrum")
    };
    assert_eq!(bands[0].level, None);
    assert_eq!((bands[0].level(), bands[2].level()), (1.0, 0.25));
    assert_eq!(value.text(), text);
}

#[test]
fn a_pin_replaces_its_library_and_a_net_joins_its_pins() {
    // PV-EM-2.1, 3.1
    let library = properties(&[("rise_time_s", "2e-9"), ("voltage_swing_v", "3.3")]);
    let placed = properties(&[("rise_time_s", "1e-9")]);
    let load = properties(&[("load_impedance_ohm", "1e6"), ("allowable_noise_v", "0.02")]);
    let driver = resolve(
        &[
            source(Level::LibraryPin, "library pin 1", &library),
            source(Level::Pin, "U1 pin 1", &placed),
        ],
        Target::Endpoint,
    );
    assert_eq!(driver.number(Property::RiseTimeS), Some(1e-9));
    assert_eq!(driver.values[&Property::RiseTimeS].replaced.len(), 1);
    let load = resolve(&[source(Level::Pin, "U2 pin 3", &load)], Target::Endpoint);
    let label = properties(&[("spectrum", r#"[{"f_min_hz":0,"f_max_hz":1e6}]"#)]);
    let net = resolve(&[source(Level::Net, "label CLK", &label)], Target::Net);
    let pins = [
        Endpoint {
            name: "U1 pin 1",
            values: &driver,
        },
        Endpoint {
            name: "U2 pin 3",
            values: &load,
        },
    ];
    let all = net_electrical(&net, &pins);
    assert_eq!(all.aggressor.edge_time_s(), Some(1e-9));
    assert_eq!(all.aggressor.voltage_swing_v, Some(3.3));
    assert_eq!(all.aggressor.spectrum, Some(vec![Band::new(0.0, 1e6)]));
    assert_eq!(all.victim.allowable_noise_v, Some(0.02));
    assert_eq!(all.from[&Property::Spectrum], ["label CLK"]);
}

#[test]
fn an_invalid_value_is_reported_and_not_read() {
    // PV-EM-1.4
    let read = Annotations::read(&properties(&[
        ("rise_time_s", "0"),
        ("voltage_low_v", "\"1 V\""),
    ]));
    assert!(read.values.is_empty());
    assert!(read.faults.iter().all(|f| f.kind == FaultKind::Invalid));
    assert_eq!(read.faults.len(), 2);
}

#[test]
fn every_property_keeps_its_canonical_text_and_refuses_others() {
    // PV-EM-1.2, 1.3: property by property, a text that stays as it is, one that is made canonical and some that are
    // no value.
    for property in Property::ALL {
        let (canonical, other, wrong): (&str, [&str; 2], &[&str]) = match property.kind() {
            ValueKind::Number => (
                "-1.5e-9",
                [" -0.0000000015 ", "-1.5e-9"],
                &["\"1\"", "true"],
            ),
            ValueKind::NotNegative => ("0", ["0.0", "-0.0"], &["-1", "-1e-300", "[0]"]),
            ValueKind::Positive => (
                "4.7e-12",
                ["0.0000000000047", "47e-13"],
                &["0", "-1", "-0.0"],
            ),
            ValueKind::Text => (
                r#""a \"b\" µ""#,
                [r#""a \u0022b\u0022 \u00b5""#; 2],
                &["a", "1", "\"a"],
            ),
            ValueKind::EdgeBasis => (
                "\"10_90\"",
                [" \"10_90\" "; 2],
                &["\"0_100\"", r#"{"10_90":null}"#],
            ),
            ValueKind::Role => (
                "\"driver\"",
                ["\"\\u0064river\""; 2],
                &["\"Driver\"", r#"{"driver":null}"#],
            ),
            ValueKind::Spectrum => (
                r#"[{"f_min_hz":0,"f_max_hz":1.5e+20,"level":0,"kind":"x","new":{"a":[1,2.5]}}]"#,
                [r#"[ {"new":{"a":[1,2.5]},"kind":"x","level":0.0,"f_max_hz":150e18,"f_min_hz":-0.0} ]"#;
                    2],
                &[
                    "{}",
                    "[[1,2]]",
                    r#"[{"f_min_hz":1}]"#,
                    r#"[{"f_min_hz":2,"f_max_hz":1}]"#,
                    r#"[{"f_min_hz":-1,"f_max_hz":1}]"#,
                    r#"[{"f_min_hz":1,"f_max_hz":1,"level":-0.5}]"#,
                ],
            ),
            ValueKind::Rails => (
                r#"{"":0,"VDD":-3.3,"VIO":1.8}"#,
                [r#"{"VIO":1.80,"VDD":-3.3e0,"":0e5}"#; 2],
                &["[]", r#"{"VDD":null}"#, r#"{"VDD":"3.3"}"#, "3.3"],
            ),
            kind => panic!("{kind:?} has no case"),
        };
        assert_eq!(
            Value::parse(property, canonical).unwrap().text(),
            canonical,
            "{property}"
        );
        for text in other {
            let value = Value::parse(property, text).unwrap();
            assert_eq!(value.text(), canonical, "{property}: {text}");
            assert_eq!(value.check(property), Ok(()));
        }
        let never = [
            "", "NaN", "Infinity", "1e400", "-1e400", "1e-400", "1,5", "1 V", "1 1",
        ];
        for text in wrong.iter().chain(&never) {
            assert!(Value::parse(property, text).is_err(), "{property}: {text}");
        }
        let elsewhere = Value::Spectrum(vec![Band::new(f64::NAN, 1.0)]);
        assert!(elsewhere.check(property).is_err() && elsewhere.text().len() < 60);
    }
}

#[test]
fn zero_is_a_value_and_null_is_none() {
    // PV-EM-1.4: null counts as missing, so evidence for it has no value.
    let read = Annotations::read(&properties(&[
        ("aggressiveness", "0"),
        ("susceptibility", " null\n"),
        ("susceptibility__meta", r#"{"confidence":"high"}"#),
    ]));
    assert_eq!(read.values.len(), 1);
    assert_eq!(
        read.values[&Property::Aggressiveness].value,
        Value::Number(0.0)
    );
    assert_eq!(
        fault_keys(&read),
        [(FaultKind::OrphanMeta, "em.v1.susceptibility__meta")]
    );
}

#[test]
fn text_that_would_lose_something_is_refused() {
    // PV-EM-1.4, 1.6
    let refused = |property, text: &str| Value::parse(property, text).unwrap_err();
    let twice = r#"{"VDD":1,"VDD":2}"#;
    assert!(refused(Property::SupplyRailsV, twice).contains("twice"));
    let twice = r#"[{"f_min_hz":1,"f_max_hz":2,"new":{"a":1,"a":1}}]"#;
    assert!(refused(Property::Spectrum, twice).contains("twice"));
    let small = r#"[{"f_min_hz":1e-999,"f_max_hz":2}]"#;
    assert!(refused(Property::Spectrum, small).contains("too small"));
    // Not a number but text that looks like one, with a quote before it.
    let text = r#""\" 1e-999""#;
    assert_eq!(
        Value::parse(Property::OperatingMode, text).unwrap().text(),
        text
    );

    let long = format!("\"{}\"", "x".repeat(MAX_TEXT));
    assert!(refused(Property::OperatingMode, &long).contains("65536"));
    let fits = format!("\"{}\"", "x".repeat(MAX_TEXT - 2));
    assert_eq!(
        Value::parse(Property::OperatingMode, &fits).unwrap().text(),
        fits
    );
    // Text that grows past the limit when it is written cannot be read again.
    let quotes = Value::Text("\"".repeat(MAX_TEXT - 2));
    assert!(quotes.check(Property::OperatingMode).is_err());
    let word = format!("\"{}\"", "µ".repeat(20_000));
    let reason = refused(Property::Role, &word);
    assert!(reason.len() < 300, "{}", reason.len());
    // Nesting that would exhaust the stack.
    let deep = "[".repeat(MAX_TEXT);
    assert!(refused(Property::Spectrum, &deep).contains("recursion"));

    let bands = |n: usize| {
        let band = r#"{"f_min_hz":1,"f_max_hz":2}"#;
        format!("[{}]", vec![band; n].join(","))
    };
    assert!(Value::parse(Property::Spectrum, &bands(MAX_BANDS)).is_ok());
    assert!(refused(Property::Spectrum, &bands(MAX_BANDS + 1)).contains("256"));
}

#[test]
fn underflow_checks_skip_strings_and_reject_tiny_decimals_without_an_exponent() {
    let tiny = format!("0.{}1", "0".repeat(350));
    assert!(
        Value::parse(Property::VoltageLowV, &tiny)
            .unwrap_err()
            .contains("too small")
    );
    let evidence = r#"{"note":"µ \" 1e-900 \\","future":[0e-999,5e-324]}"#;
    assert_eq!(
        Meta::parse(evidence).unwrap().note.as_deref(),
        Some("µ \" 1e-900 \\")
    );
    let invalid = evidence.replace("5e-324", "-1e-999");
    assert!(Meta::parse(&invalid).unwrap_err().contains("too small"));
}

#[test]
fn canonical_text_must_fit_and_band_extensions_cannot_hide_fields() {
    let expanded = format!(r#"{{"future":[{}]}}"#, vec!["1e12"; 5000].join(","));
    assert!(expanded.len() < MAX_TEXT);
    assert!(Meta::parse(&expanded).unwrap_err().contains("65536"));
    let padded_null = format!("{}null", " ".repeat(MAX_TEXT));
    let read = Annotations::read(&properties(&[("voltage_low_v", &padded_null)]));
    assert_eq!(read.faults[0].kind, FaultKind::Invalid);
    let mut band = Band::new(0.0, 10.0);
    band.other.insert("f_min_hz".into(), 1.into());
    assert!(
        Value::Spectrum(vec![band])
            .check(Property::Spectrum)
            .is_err()
    );
}

#[test]
fn keys_of_others_and_of_later_versions_stay_out() {
    // PV-EM-1.1
    let all = BTreeMap::from(
        [
            ("em.v1.rise_time_s", "1e-9"),
            ("em.v1.Rise_time_s", "1e-9"),
            ("em.v1.future", "{"),
            ("em.v2.rise_time_s", "1e-9"),
            ("em.view", "1"),
            ("Tolerance", "5%"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned())),
    );
    let read = Annotations::read(&all);
    assert_eq!(
        fault_keys(&read),
        [
            (FaultKind::UnknownProperty, "em.v1.Rise_time_s"),
            (FaultKind::UnknownProperty, "em.v1.future"),
            (FaultKind::UnknownVersion, "em.v2.rise_time_s"),
        ]
    );
    assert_eq!(read.values.len(), 1);
    assert!(is_key("em.v2.x") && !is_key("em.view") && !is_key("em.v"));
}

#[test]
fn evidence_keeps_what_it_does_not_know() {
    // PV-EM-1.7
    let text = r#"{"source_kind":"datasheet","source_ref":"part.pdf rev C, p. 12","confidence":"medium","conditions":{"supply_v":3.3},"note":"typ","dependencies":["em.v1.supply_voltage_v"],"corner":["slow"]}"#;
    assert_eq!(Meta::parse(text).unwrap().text(), text);
    for wrong in [
        "[]",
        r#"{"confidence":"sure"}"#,
        r#"{"confidence":{"high":null}}"#,
        r#"{"note":1}"#,
        r#"{"note":"a","note":"b"}"#,
    ] {
        assert!(Meta::parse(wrong).is_err(), "{wrong}");
    }
    let read = Annotations::read(&properties(&[
        ("rise_time_s", "1e-9"),
        ("rise_time_s__meta", "{"),
        ("fall_time_s", "fast"),
        ("fall_time_s__meta", "{}"),
        ("edge_time_basis", "\"other\""),
    ]));
    // Wrong evidence does not take the value away, and a wrong value is still there for its evidence.
    assert_eq!(read.values[&Property::RiseTimeS].meta, None);
    let mut kinds: Vec<_> = read.faults.iter().map(|f| f.kind).collect();
    kinds.sort();
    assert_eq!(
        kinds,
        [
            FaultKind::Invalid,
            FaultKind::Invalid,
            FaultKind::Inconsistent
        ]
    );
}

#[test]
fn objects_of_one_rank_that_differ_are_a_conflict() {
    // PV-EM-2.2: in either order, and with the weaker values still there.
    let (a, b) = (
        properties(&[("repetition_frequency_hz", "1000")]),
        properties(&[("repetition_frequency_hz", "2e3")]),
    );
    let class = properties(&[("repetition_frequency_hz", "5")]);
    let sources = [
        source(Level::Net, "label A", &a),
        source(Level::ClassDefault, "directive", &class),
        source(Level::Net, "label B", &b),
    ];
    let found = resolve(&sources, Target::Net);
    let mut reversed = sources.clone();
    reversed.reverse();
    assert_eq!(resolve(&reversed, Target::Net), found);
    let chosen = &found.values[&Property::RepetitionFrequencyHz];
    assert_eq!(
        (&chosen.value, chosen.origins.len(), chosen.replaced.len()),
        (&None, 2, 1)
    );
    assert_eq!(found.faults[0].kind, FaultKind::Conflict);
    assert_eq!(found.faults[0].objects, ["label A", "label B"]);
    assert_eq!(found.faults[0].origins, chosen.origins);
    let net = net_electrical(&found, &[]);
    assert_eq!(net.aggressor.repetition_frequency_hz, None);
    assert!(net.conflicts.contains(&Property::RepetitionFrequencyHz));

    // A level that is not given is 1, so these agree.
    let plain = properties(&[("spectrum", r#"[{"f_min_hz":1,"f_max_hz":2}]"#)]);
    let given = properties(&[("spectrum", r#"[{"f_min_hz":1,"f_max_hz":2,"level":1}]"#)]);
    let same = [
        source(Level::Net, "a", &plain),
        source(Level::Net, "b", &given),
    ];
    let found = resolve(&same, Target::Net);
    assert!(found.faults.is_empty() && found.value(Property::Spectrum).is_some());
}

#[test]
fn a_net_states_only_what_holds_for_all_its_pins() {
    // PV-EM-2.3: of the 32 properties 10.
    let of_net: Vec<_> = Property::ALL.into_iter().filter(|p| p.of_net()).collect();
    assert_eq!(of_net.len(), 10);
    let stated = properties(&[
        ("source_impedance_ohm", "50"),
        ("target_impedance_ohm", "50"),
    ]);
    let found = resolve(&[source(Level::Net, "label A", &stated)], Target::Net);
    assert_eq!(found.values.len(), 1);
    assert_eq!(found.faults[0].kind, FaultKind::WrongScope);
    // The default of a class can hold for the pins on its nets.
    let class = [source(Level::ClassDefault, "directive", &stated)];
    assert_eq!(resolve(&class, Target::Net).faults, []);
    assert_eq!(resolve(&class, Target::Endpoint).values.len(), 2);
}

#[test]
fn values_of_two_objects_are_compared_too() {
    // PV-EM-2.4
    let library = properties(&[("voltage_low_v", "3")]);
    let placed = properties(&[("voltage_high_v", "1.8")]);
    let sources = [
        source(Level::LibraryPin, "library", &library),
        source(Level::Pin, "U1 pin 1", &placed),
    ];
    let found = resolve(&sources, Target::Endpoint);
    assert_eq!(found.faults.len(), 1);
    assert_eq!(
        (found.faults[0].kind, found.faults[0].origins.len()),
        (FaultKind::Inconsistent, 2)
    );
    assert_eq!(
        net_of(&[("U1 pin 1", &found)]).aggressor.voltage_swing_v,
        None
    );
}

#[test]
fn a_weaker_fault_does_not_hide_an_inconsistent_pair_of_chosen_levels() {
    let library = properties(&[("voltage_low_v", "3"), ("voltage_high_v", "1.5")]);
    let placed = properties(&[("voltage_high_v", "1.8")]);
    let values = resolve(
        &[
            source(Level::LibraryPin, "library", &library),
            source(Level::Pin, "placed", &placed),
        ],
        Target::Endpoint,
    );
    assert_eq!(values.faults.len(), 2);
    assert_eq!(values.faults[0].objects, ["library"]);
    assert_eq!(values.faults[1].objects, ["library", "placed"]);
}

#[test]
fn a_symbol_does_not_make_its_supply_pins_drive() {
    // PV-EM-2.5
    let symbol = properties(&[
        ("role", "\"driver\""),
        ("voltage_swing_v", "3.3"),
        ("aggressiveness", "2"),
        ("supply_voltage_v", "3.3"),
    ]);
    let power = properties(&[("role", "\"power\"")]);
    let of = |level, own: &BTreeMap<String, String>| {
        let sources = [
            source(Level::Symbol, "U1", &symbol),
            source(level, "pin", own),
        ];
        resolve(&sources, Target::Endpoint)
    };
    for level in [Level::PinType, Level::LibraryPin, Level::Pin] {
        let values = of(level, &power);
        assert_eq!(
            values.number(Property::SupplyVoltageV),
            Some(3.3),
            "{level:?}"
        );
        assert_eq!(values.values.len(), 2);
        assert!(net_of(&[("U1 pin 1", &values)]).is_empty());
    }
    // The switching output of a converter is a power pin by its type. What is stated for the pin itself counts.
    let weight = properties(&[("aggressiveness", "2")]);
    let swing = properties(&[("voltage_swing_v", "12")]);
    let sources = [
        source(Level::Symbol, "U1", &weight),
        source(Level::Pin, "U1 pin 1", &swing),
        source(Level::PinType, "type", &power),
    ];
    let net = net_of(&[("U1 pin 1", &resolve(&sources, Target::Endpoint))]);
    assert_eq!(
        (net.aggressor.voltage_swing_v, net.aggressiveness),
        (Some(12.0), Some(2.0))
    );
    assert!(net.assumptions.contains(&Assumption::RoleFromValues));
}

#[test]
fn the_type_of_a_pin_is_the_weakest_role() {
    // PV-EM-2.5, 3.2
    let output = properties(&[("role", "\"driver\"")]);
    let symbol = properties(&[("voltage_swing_v", "5"), ("allowable_noise_v", "0.1")]);
    let sources = [
        source(Level::PinType, "type", &output),
        source(Level::Symbol, "U1", &symbol),
    ];
    let typed = resolve(&sources, Target::Endpoint);
    let net = net_of(&[("U1 pin 1", &typed)]);
    assert_eq!(
        (net.aggressor.voltage_swing_v, net.victim.allowable_noise_v),
        (Some(5.0), None)
    );
    assert!(net.assumptions.contains(&Assumption::RoleFromPinType));
    let receiver = properties(&[("role", "\"receiver\"")]);
    let stated = [
        sources[0].clone(),
        sources[1].clone(),
        source(Level::LibraryPin, "library", &receiver),
    ];
    let net = net_of(&[("U1 pin 1", &resolve(&stated, Target::Endpoint))]);
    assert_eq!(
        (net.aggressor.voltage_swing_v, net.victim.allowable_noise_v),
        (None, Some(0.1))
    );
    assert!(net.assumptions.is_empty());
}

#[test]
fn a_net_takes_the_worst_of_its_pins() {
    // PV-EM-3.1, 3.3
    let fast = pin(
        "U1 pin 1",
        &[
            ("rise_time_s", "1e-9"),
            ("voltage_swing_v", "1.8"),
            ("edge_time_basis", "\"20_80\""),
        ],
    );
    let slow = pin(
        "U2 pin 1",
        &[
            ("rise_time_s", "5e-9"),
            ("voltage_low_v", "0.4"),
            ("voltage_high_v", "5"),
        ],
    );
    let quiet = pin(
        "U3 pin 1",
        &[
            ("allowable_noise_v", "0.05"),
            ("load_impedance_ohm", "1e3"),
            ("input_capacitance_f", "2e-12"),
        ],
    );
    let loose = pin(
        "U4 pin 1",
        &[("allowable_noise_v", "0.4"), ("load_impedance_ohm", "1e6")],
    );
    let pins = [
        ("U1 pin 1", &fast),
        ("U2 pin 1", &slow),
        ("U3 pin 1", &quiet),
        ("U4 pin 1", &loose),
    ];
    let net = net_of(&pins);
    assert_eq!(net.aggressor.rise_time_s, Some(1e-9));
    assert_eq!(net.aggressor.voltage_swing_v, Some(4.6));
    assert_eq!(net.aggressor.edge_time_basis, None);
    assert_eq!(net.victim.allowable_noise_v, Some(0.05));
    assert_eq!(net.victim.load_impedance_ohm, Some(1e6));
    assert_eq!(net.victim.input_capacitance_f, Some(2e-12));
    assert_eq!(net.from[&Property::VoltageSwingV], ["U2 pin 1"]);
    let rests_on = [
        Assumption::SeveralDrivers,
        Assumption::SeveralReceivers,
        Assumption::MixedEdgeBasis,
        Assumption::UnknownEdgeBasis,
        Assumption::SwingFromLevels,
        Assumption::RoleFromValues,
        Assumption::PartlyUnknown,
    ];
    assert_eq!(net.assumptions, rests_on.into());
    let mut other = pins;
    other.reverse();
    let other = net_of(&other);
    assert_eq!(
        (&other.aggressor, &other.victim),
        (&net.aggressor, &net.victim)
    );

    let text = serde_json::to_string(&net).unwrap();
    assert_eq!(serde_json::from_str::<NetElectrical>(&text).unwrap(), net);
    assert_eq!(net.check(), Ok(()));
    let mut wrong = net;
    wrong.victim.allowable_noise_v = Some(-1.0);
    assert_eq!(wrong.check().unwrap_err().0, Property::AllowableNoiseV);
}

#[test]
fn one_pin_in_conflict_leaves_the_net_unknown() {
    // PV-EM-3.4: the disputed value could be the worst.
    let (a, b) = (
        properties(&[("allowable_noise_v", "0.01")]),
        properties(&[("allowable_noise_v", "0.02")]),
    );
    let disputed = resolve(
        &[source(Level::Pin, "a", &a), source(Level::Pin, "b", &b)],
        Target::Endpoint,
    );
    let clear = pin(
        "U2 pin 1",
        &[("allowable_noise_v", "0.5"), ("load_impedance_ohm", "10")],
    );
    let net = net_of(&[("U1 pin 1", &disputed), ("U2 pin 1", &clear)]);
    assert_eq!(net.victim.allowable_noise_v, None);
    assert_eq!(net.conflicts, [Property::AllowableNoiseV].into());
    assert_eq!(net.victim.load_impedance_ohm, Some(10.0));
}

#[test]
fn an_unrepresentable_step_cannot_leave_a_smaller_driver_as_the_worst_case() {
    let large = pin(
        "a",
        &[("voltage_low_v", "-1e308"), ("voltage_high_v", "1e308")],
    );
    let small = pin("b", &[("voltage_swing_v", "3.3")]);
    let net = net_of(&[("a", &large), ("b", &small)]);
    assert_eq!(net.aggressor.voltage_swing_v, None);
    assert!(!net.from.contains_key(&Property::VoltageSwingV));
    assert!(net.assumptions.contains(&Assumption::PartlyUnknown));
    assert_eq!(net.check(), Ok(()));
}

#[test]
fn a_noise_budget_follows_from_levels_and_thresholds() {
    // PV-EM-3.5
    let driver = |low, high| {
        pin(
            "U1 pin 1",
            &[("voltage_low_v", low), ("voltage_high_v", high)],
        )
    };
    let receiver = pin(
        "U2 pin 1",
        &[("receiver_vil_max_v", "0.8"), ("receiver_vih_min_v", "2")],
    );
    let good = driver("0.5", "2.75");
    let net = net_of(&[("U1 pin 1", &good), ("U2 pin 1", &receiver)]);
    assert!((net.victim.allowable_noise_v.unwrap() - 0.3).abs() < 1e-12);
    assert!(net.assumptions.contains(&Assumption::NoiseFromThresholds));
    // A receiver that states more than another one has left does not hide it.
    let generous = pin("U3 pin 1", &[("allowable_noise_v", "1")]);
    let more = net_of(&[
        ("U1 pin 1", &good),
        ("U2 pin 1", &receiver),
        ("U3 pin 1", &generous),
    ]);
    assert_eq!(more.victim.allowable_noise_v, net.victim.allowable_noise_v);
    // Without a distance nothing is left, which is no budget of zero and no unknown receiver either.
    let weak = driver("1", "2.75");
    let net = net_of(&[
        ("U1 pin 1", &weak),
        ("U2 pin 1", &receiver),
        ("U3 pin 1", &generous),
    ]);
    assert_eq!(net.victim.allowable_noise_v, None);
    assert!(net.assumptions.contains(&Assumption::NoNoiseMargin));
}

#[test]
fn a_class_default_gives_way_to_the_pins() {
    // PV-EM-2.1, 3.6
    let class = properties(&[
        ("target_impedance_ohm", "50"),
        ("allowable_noise_v", "0.5"),
        ("routing_priority", "3"),
    ]);
    let class = source(Level::ClassDefault, "directive", &class);
    let own = properties(&[("target_impedance_ohm", "60"), ("allowable_noise_v", "0.1")]);
    let own = resolve(
        &[class.clone(), source(Level::Pin, "U1 pin 1", &own)],
        Target::Endpoint,
    );
    let other = resolve(std::slice::from_ref(&class), Target::Endpoint);
    let net = resolve(&[class], Target::Net);
    let ends =
        [("U1 pin 1", &own), ("U2 pin 1", &other)].map(|(name, values)| Endpoint { name, values });
    let of_pins = net_electrical(&net, &ends);
    assert_eq!(of_pins.target_impedance_ohm, Some(60.0));
    assert_eq!(of_pins.victim.allowable_noise_v, Some(0.1));
    assert_eq!(of_pins.routing_priority, Some(3.0));
    assert_eq!(
        net_electrical(&net, &[]).victim.allowable_noise_v,
        Some(0.5)
    );
}

#[test]
fn a_net_spectrum_replaces_the_bands_but_keeps_the_pin_as_a_driver() {
    let bands = properties(&[("spectrum", r#"[{"f_min_hz":1,"f_max_hz":2}]"#)]);
    let empty = properties(&[("spectrum", "[]")]);
    let label = source(Level::Net, "label", &empty);
    let net = resolve(std::slice::from_ref(&label), Target::Net);
    let driver = resolve(
        &[label, source(Level::Pin, "pin", &bands)],
        Target::Endpoint,
    );
    let all = net_electrical(
        &net,
        &[Endpoint {
            name: "pin",
            values: &driver,
        }],
    );
    assert_eq!(all.drivers, ["pin"]);
    assert_eq!(all.aggressor.spectrum, Some(vec![]));
    assert_eq!(all.from[&Property::Spectrum], ["label"]);
}

#[test]
fn requests_without_provenance_still_have_values() {
    for text in [
        r#"{"routing_priority":0}"#,
        r#"{"aggressor":{"spectrum":[]}}"#,
        r#"{"victim":{"input_capacitance_f":0}}"#,
    ] {
        let net: NetElectrical = serde_json::from_str(text).unwrap();
        assert!(!net.is_empty(), "{text}");
        assert_eq!(net.check(), Ok(()));
    }
    let wrong = r#"{"victim":{"susceptibility_spectrum":[{"f_min_hz":2,"f_max_hz":1}]}}"#;
    let net: NetElectrical = serde_json::from_str(wrong).unwrap();
    assert_eq!(net.check().unwrap_err().0, Property::SusceptibilitySpectrum);
}

#[test]
fn pins_that_want_different_impedances_are_a_conflict() {
    // PV-EM-3.4
    let fifty = pin("a", &[("target_impedance_ohm", "50")]);
    let sixty = pin("b", &[("target_impedance_ohm", "60")]);
    assert_eq!(
        net_of(&[("a", &fifty), ("b", &fifty)]).target_impedance_ohm,
        Some(50.0)
    );
    let net = net_of(&[("a", &fifty), ("b", &sixty)]);
    assert_eq!(net.target_impedance_ohm, None);
    assert_eq!(net.conflicts, [Property::TargetImpedanceOhm].into());
    assert!(net.from.is_empty());
}

#[test]
fn the_closest_ratio_can_be_below_one_hertz() {
    let slow = [0.0, 0.001, 0.1, 0.10001].map(|f| Band::new(f, f));
    let fast = (1..=MAX_BANDS - 3).map(|i| Band::new(i as f64, i as f64));
    let driver = |name, bands| pin(name, &[("spectrum", &Value::Spectrum(bands).text())]);
    let a = driver("a", slow.to_vec());
    let b = driver("b", fast.collect());
    let net = net_of(&[("a", &a), ("b", &b)]);
    let bands = net.aggressor.spectrum.unwrap();
    assert_eq!(bands.len(), MAX_BANDS);
    assert_eq!(bands[..2], slow[..2]);
    assert_eq!((bands[2].f_min_hz, bands[2].f_max_hz), (0.1, 0.10001));
}

#[test]
fn a_net_has_a_limited_number_of_bands() {
    // PV-EM-3.7: past the limit the nearest are joined, and every frequency stays covered.
    let bands = |start: usize| {
        let of = |i: usize| {
            let f = 10.0_f64.powf((start + 2 * i) as f64 / 100.0);
            Band {
                level: Some(i as f64),
                ..Band::new(f, f)
            }
        };
        let text = Value::Spectrum((0..200).map(of).collect()).text();
        properties(&[("spectrum", &text)])
    };
    let ends =
        [bands(0), bands(1)].map(|p| resolve(&[source(Level::Pin, "a", &p)], Target::Endpoint));
    let net = net_of(&[("a", &ends[0]), ("b", &ends[1])]);
    let all = net.aggressor.spectrum.unwrap();
    assert_eq!(all.len(), MAX_BANDS);
    assert!(net.assumptions.contains(&Assumption::BandsJoined));
    for end in &ends {
        let Some(Value::Spectrum(own)) = end.value(Property::Spectrum) else {
            panic!("no spectrum")
        };
        for band in own {
            let covers = |b: &Band| b.f_min_hz <= band.f_min_hz && b.f_max_hz >= band.f_max_hz;
            assert!(all.iter().any(|b| covers(b) && b.level() >= band.level()));
        }
    }
    // The same band of two drivers is there once, and an empty list is no unknown one.
    let one = net_of(&[("a", &ends[0]), ("b", &ends[0])]);
    assert_eq!(one.aggressor.spectrum.unwrap().len(), 200);
    let none = pin("a", &[("spectrum", "[]"), ("role", "\"driver\"")]);
    assert_eq!(net_of(&[("a", &none)]).aggressor.spectrum, Some(Vec::new()));
}
