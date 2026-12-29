//! What the name of a net says about it.

/// Words that stand for ground alone or with letters around them (`AGND`, `GNDA`, `VSSIO`).
const OPEN: [&str; 2] = ["GND", "VSS"];
/// Words that stand for ground alone.
const WHOLE: [&str; 2] = ["GROUND", "EARTH"];
/// Longest prefix that can name a ground: `A`GND, `IO`GND, `PLL`GND. Longer ones are listed.
const PREFIX: usize = 3;
const LONG_PREFIXES: [&str; 7] = [
    "ANALOG", "CHASSIS", "DIGITAL", "EARTH", "POWER", "SHIELD", "SIGNAL",
];
/// What can follow besides a single letter and digits.
const SUFFIXES: [&str; 21] = [
    "ADC", "ANA", "BAT", "CORE", "DAC", "DIG", "EXT", "HV", "IN", "IO", "ISO", "LV", "OUT", "PLL",
    "POWER", "PWR", "REF", "RF", "SYS", "USB", "XTAL",
];
/// Words that make a name with ground in it one of a signal about the ground.
const SIGNALS: [&str; 24] = [
    "ALERT", "CHECK", "CS", "CTRL", "DET", "DETECT", "EN", "ENABLE", "FAULT", "FB", "FLT", "GATE",
    "GOOD", "LIFT", "MON", "MONITOR", "OK", "OPEN", "SEL", "SENSE", "SNS", "STAT", "STATUS",
    "SWITCH",
];

/// Whether a net is a ground, from its name: `GND`, `AGND`, `DGND`, `PGND`, `SGND`, `GNDA`, `GND1`, `GND_ISO`,
/// `CHASSIS_GND`, `GROUND`, `EARTH`, `VSS`, `VSSA` or `0V`, in any case and below any sheet path (`/io/GND`).
///
/// A signal whose name merely contains one of these is none: `GND_SENSE`, `GND_DET`, `MONITORGND`. Neither is the net
/// of an unconnected pin, `unconnected-(J1-GND-Pad3)`. A net that the tool named after a connected ground pin, such as
/// `Net-(U1-AGND)`, is one.
///
/// ```
/// use ecad_model::nets::is_ground;
/// assert!(is_ground("/power/AGND"));
/// assert!(!is_ground("GND_SENSE"));
/// ```
pub fn is_ground(name: &str) -> bool {
    if is_unconnected(name) {
        return false;
    }
    let base = name.rsplit('/').next().unwrap_or(name).trim();
    let base = base.to_ascii_uppercase();
    // `5.0V` is a supply and `0V9` too.
    let mut words = base.split(|c: char| !c.is_ascii_alphanumeric() && c != '.');
    if words.next() == Some("0V") {
        return true;
    }
    let words = || {
        let words = base.split(|c: char| !c.is_ascii_alphanumeric());
        words.map(|w| w.trim_end_matches(|c: char| c.is_ascii_digit()))
    };
    words().any(is_ground_word) && !words().any(|w| SIGNALS.contains(&w))
}

/// Whether a net is the one that `KiCad` makes for a pin that nothing is connected to, such as `unconnected-(U1-Pad3)`.
pub fn is_unconnected(name: &str) -> bool {
    name.starts_with("unconnected-(")
}

fn is_ground_word(word: &str) -> bool {
    if WHOLE.contains(&word) {
        return true;
    }
    OPEN.iter().any(|open| {
        word.split_once(open).is_some_and(|(before, after)| {
            let before = before.len() <= PREFIX && before.bytes().all(|b| b.is_ascii_alphabetic())
                || LONG_PREFIXES.contains(&before);
            before && (after.len() <= 1 || SUFFIXES.contains(&after))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grounds_are_known_by_name_and_signals_about_them_are_not() {
        // PV-NET-6.1, PV-NET-6.2
        for name in [
            "GND",
            "gnd",
            "AGND",
            "DGND",
            "PGND",
            "SGND",
            "CGND",
            "GNDA",
            "GNDD",
            "GND1",
            "GND_1",
            "GND_ISO",
            "GND-A",
            "GND.1",
            "IOGND",
            "PLLGND",
            "GNDPWR",
            "CHASSIS_GND",
            "ShieldGND",
            "GROUND",
            "Power Ground",
            "Earth",
            "VSS",
            "VSSA",
            "AVSS",
            "DVSS",
            "VSSIO",
            "VSS_3V3",
            "0V",
            "0V_ISO",
            "/GND",
            "/io/GND_1",
            "Net-(U1-AGND)",
            "NetU1_GND",
        ] {
            assert!(is_ground(name), "{name}");
        }
        for name in [
            "",
            "/",
            "GND_SENSE",
            "GND_SNS1",
            "AGND_DET",
            "GNDSEL",
            "MONITORGND",
            "GNDFAULT",
            "EN_GND",
            "BACKGROUND",
            "GROUNDED",
            "UNEARTHED",
            "VSYNC",
            "VSENSE",
            "+3V3",
            "VDD",
            "0V9",
            "5.0V",
            "10V",
            "CLK",
            "unconnected-(J1-GND-Pad3)",
            "unconnected-(J1-/GND-Pad3)",
        ] {
            assert!(!is_ground(name), "{name}");
            assert_eq!(is_unconnected(name), name.contains("-Pad3"), "{name}");
        }
        assert!(!is_unconnected("Net-(U1-Pad3)"));
    }
}
