//! Recognises power and ground rails by name.

/// Rail words that must be followed by nothing, a digit or a separator.
const WORDS: [&str; 27] = [
    "GND", "AGND", "DGND", "PGND", "SGND", "CGND", "GNDA", "GNDD", "GROUND", "EARTH", "VSS", "VCC",
    "VDD", "VEE", "VBAT", "VBATT", "VBUS", "VIN", "VSYS", "VMAIN", "VPP", "VIO", "VREF", "VSUPPLY",
    "PWR", "POWER", "VCORE",
];

/// Longest letter prefix before an open rail word in a first token (`A`VDD, `IO`VDD, `PLL`VDD).
/// Longer prefixes are ordinary words that happen to end in a rail word.
const RAIL_PREFIX: usize = 3;

/// Rail words that take any suffix: VDDIO, VCCINT, VSSA, GNDA, GNDPWR.
const OPEN: [&str; 5] = ["GND", "VCC", "VDD", "VSS", "VEE"];

/// Whether a net is a power or ground rail, from its name and net class.
///
/// A net is a rail when its class name contains `power`, `pwr`, `gnd`, `ground` or `supply`,
/// or when its name, after dropping a sheet path (`/sub/`), a leading `+`, `-` or `~` and
/// case, is or starts with a rail word followed by nothing, a digit or a separator:
/// `GND`, `AGND`, `DGND`, `PGND`, `SGND`, `CGND`, `GNDA`, `GNDD`, `GROUND`, `EARTH`, `VSS`,
/// `VCC`, `VDD`, `VEE`, `VBAT`, `VBUS`, `VIN`, `VSYS`, `VMAIN`, `VPP`, `VIO`, `VREF`, `VSUPPLY`,
/// `PWR`, `POWER`, `VCORE`, `VBATT`, or it is a voltage such as `3V3`, `1V8`, `5V`, `12V`, `3.3V`,
/// `+5V0`, `V3P3`, `P3V3`, optionally followed by a suffix (`3V3_AUX`, `VDD_IO`, `GND_ISO`).
/// `GND`, `VCC`, `VDD`, `VSS` and `VEE` also count behind a prefix of at most three letters
/// (`AVDD`, `DVSS`, `IOVDD_1V8`, `DVDD18`), and as a later token (`LCD_VCC`, `IO_AVDD`), as do
/// `VBUS`, `VBAT`, `VBATT`, `VSYS`, `VIN` and `PWR` (`USB_VBUS`, `SYS_PWR`).
pub fn is_power_net(name: &str, class: Option<&str>) -> bool {
    if let Some(class) = class {
        let c = class.to_ascii_lowercase();
        if ["power", "pwr", "gnd", "ground", "supply"]
            .iter()
            .any(|w| c.contains(w))
        {
            return true;
        }
    }
    let base = name.rsplit('/').next().unwrap_or(name);
    let base = base
        .trim_start_matches(['+', '-', '~'])
        .to_ascii_uppercase();
    if base.is_empty() {
        return false;
    }
    let separator = |rest: &str| {
        rest.is_empty()
            || rest
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '_' | '-' | '.' | '(' | ' '))
    };
    if OPEN.iter().any(|w| base.starts_with(w))
        || WORDS
            .iter()
            .any(|w| base.strip_prefix(w).is_some_and(separator))
    {
        return true;
    }
    // A short prefix before an open rail word: AVDD, DVSS, PVDD, IOVDD, AVDD_3V3, DVDD18.
    if OPEN.iter().any(|w| {
        base.match_indices(w).any(|(at, _)| {
            (1..=RAIL_PREFIX).contains(&at)
                && base[..at].bytes().all(|b| b.is_ascii_alphabetic())
                && separator(&base[at + w.len()..])
        })
    }) {
        return true;
    }
    let tokens: Vec<&str> = base.split(['_', ' ']).filter(|t| !t.is_empty()).collect();
    // A rail word as its own token: BATT_VDD, LCD_VCC, CHASSIS_GND, USB_VBUS, IO_AVDD, SYS_PWR.
    let rail_token = |t: &str| {
        OPEN.iter().any(|w| t.starts_with(w) || t.ends_with(w))
            || ["VBUS", "VBAT", "VBATT", "VSYS", "VIN", "PWR"].contains(&t)
    };
    if tokens.iter().skip(1).any(|t| rail_token(t)) {
        return true;
    }
    // A voltage first (`3V3`, `P1.8VA_REG`, `5V0_USB`) or a `P`-prefixed voltage last
    // (`USB_VID_P5V`).
    if tokens.first().is_some_and(|t| is_voltage(t, true)) {
        return true;
    }
    tokens.len() > 1
        && tokens
            .last()
            .is_some_and(|t| t.starts_with('P') && is_voltage(t, false))
}

/// `3V3`, `1V8`, `5V`, `12V`, `3.3V`, `5V0`, `V3P3`, `P3V3`, `3V3_AUX`, `5V_USB`, `12V0`.
fn is_voltage(s: &str, letter_suffix: bool) -> bool {
    let suffix_ok = |tail: &str| {
        suffix_ok(tail) || letter_suffix && tail.chars().all(|c| c.is_ascii_alphabetic())
    };
    let s = s
        .strip_prefix('P')
        .filter(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(s);
    // V3P3 / V1P8
    if let Some(rest) = s.strip_prefix('V') {
        let digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        if digits.len() < rest.len()
            && let Some(frac) = digits.strip_prefix('P')
        {
            let tail = frac.trim_start_matches(|c: char| c.is_ascii_digit());
            return tail.len() < frac.len() && suffix_ok(tail);
        }
        return false;
    }
    let int = s.trim_start_matches(|c: char| c.is_ascii_digit());
    if int.len() == s.len() {
        return false;
    }
    // 3.3V
    let after = int
        .strip_prefix('.')
        .map_or(int, |r| r.trim_start_matches(|c: char| c.is_ascii_digit()));
    let Some(tail) = after.strip_prefix('V') else {
        return false;
    };
    // 3V3, 5V0
    let tail = tail.trim_start_matches(|c: char| c.is_ascii_digit());
    suffix_ok(tail)
}

fn suffix_ok(tail: &str) -> bool {
    tail.is_empty() || tail.starts_with(['_', '-', '.', '(', ' '])
}

#[cfg(test)]
mod tests {
    use super::is_power_net;

    #[test]
    fn rails() {
        for n in [
            "GND",
            "/GND",
            "AGND",
            "GND_ISO",
            "GNDA",
            "+3V3",
            "3V3",
            "1V8",
            "+5V",
            "5V",
            "12V",
            "3.3V",
            "+3.3V",
            "VCC",
            "VCC_IO",
            "VDD",
            "VDDIO",
            "VDD1V8",
            "VBUS",
            "VBAT",
            "VIN",
            "V3P3",
            "P3V3",
            "5V_USB",
            "-12V",
            "VSS",
            "PWR_IN",
            "CHASSIS_GND",
            "Earth",
            "P1.8VA_REG",
            "BATT_VDD",
            "USB_VID_P5V",
            "LCD_VCC",
            "USB_VBUS",
            "AVDD",
            "DVDD",
            "AVCC",
            "AVSS",
            "DVSS",
            "PVDD",
            "IOVDD",
            "AVDD_3V3",
            "DVDD18",
            "HVDD",
            "PLLVDD",
            "/sub/AVDD",
            "VBATT",
            "SYS_PWR",
            "VPH_PWR",
        ] {
            assert!(is_power_net(n, None), "{n}");
        }
        for n in [
            "USB_D_P",
            "SDA",
            "SCL",
            "CLK",
            "GPIO3",
            "V_SENSE_EN",
            "LVDS0_CLK_P",
            "RESET",
            "Net-(U1-Pad3)",
            "VGA_R",
            "TX",
            "LED1",
            "VSYNC",
            "PGOOD",
            "NetC22C_1",
            "LCD_BL_ON",
            "LVDS0_TX_0_P",
            "USB_VID_P",
            "I2C_ADR",
            // A longer prefix before a rail word is an ordinary word.
            "SENSEVDD",
            "MONITORGND",
            "TESTVCC",
            // A rail word inside a token without a short letter prefix.
            "U1VDD",
            "AVDDX",
            "PWRGOOD",
        ] {
            assert!(!is_power_net(n, None), "{n}");
        }
        assert!(is_power_net("RAIL", Some("Power")));
        assert!(!is_power_net("CLK", Some("HighSpeed")));
    }
}
