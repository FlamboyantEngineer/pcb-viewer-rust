//! Reading, choosing and gathering electrical properties.
#![cfg(feature = "electrical")]

use std::collections::BTreeMap;

use ecad_model::electrical::{
    Annotations, Band, Endpoint, FaultKind, Level, Origin, Property, Source, Target, Value,
    net_electrical, resolve,
};

fn properties(all: &[(&str, &str)]) -> BTreeMap<String, String> {
    let named = all
        .iter()
        .map(|(k, v)| (format!("em.v1.{k}"), (*v).to_owned()));
    named.collect()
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

#[test]
fn names_of_the_serde_form_are_those_of_the_contract() {
    for property in Property::ALL {
        let json = serde_json::to_string(&property).unwrap();
        assert_eq!(json, format!("\"{}\"", property.name()));
        assert_eq!(Property::from_key(&property.key()), Some(property));
    }
}

#[test]
fn spectrum_keeps_its_ranges_and_its_missing_levels() {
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
    let read = Annotations::read(&properties(&[
        ("rise_time_s", "0"),
        ("voltage_low_v", "\"1 V\""),
    ]));
    assert!(read.values.is_empty());
    assert!(read.faults.iter().all(|f| f.kind == FaultKind::Invalid));
    assert_eq!(read.faults.len(), 2);
}
