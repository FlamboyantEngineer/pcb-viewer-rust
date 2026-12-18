//! Recognises power and ground rails by name.

/// Whether a net is a power or ground rail, from its name and net class.
///
/// A net is a rail when its class name contains `power`, `pwr`, `gnd`, `ground` or `supply`,
/// or when its name, after dropping a sheet path (`/sub/`), a leading `+`, `-` or `~` and
/// case, is or starts with a rail word followed by nothing, a digit or a separator:
/// `GND`, `AGND`, `DGND`, `PGND`, `SGND`, `CGND`, `GNDA`, `GNDD`, `GROUND`, `EARTH`, `VSS`,
/// `VCC`, `VDD`, `VEE`, `VBAT`, `VBUS`, `VIN`, `VSYS`, `VMAIN`, `VPP`, `VIO`, `VREF`, `VSUPPLY`,
/// `PWR`, `POWER`, `VCORE`, or it is a voltage such as `3V3`, `1V8`, `5V`, `12V`, `3.3V`,
/// `+5V0`, `V3P3`, `P3V3`, optionally followed by a suffix (`3V3_AUX`, `VDD_IO`, `GND_ISO`).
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
    let base = base.trim_start_matches(['+', '-', '~']).to_ascii_uppercase();
    if base.is_empty() {
        return false;
    }
    const WORDS: [&str; 26] = [
        "GND", "AGND", "DGND", "PGND", "SGND", "CGND", "GNDA", "GNDD", "GROUND", "EARTH", "VSS",
        "VCC", "VDD", "VEE", "VBAT", "VBUS", "VIN", "VSYS", "VMAIN", "VPP", "VIO", "VREF",
        "VSUPPLY", "PWR", "POWER", "VCORE",
    ];
    let separator = |rest: &str| {
        rest.is_empty()
            || rest
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '_' | '-' | '.' | '(' | ' '))
    };
    // These take any suffix: VDDIO, VCCINT, VSSA, GNDA, GNDPWR.
    const OPEN: [&str; 5] = ["GND", "VCC", "VDD", "VSS", "VEE"];
    if OPEN.iter().any(|w| base.starts_with(w))
        || WORDS
            .iter()
            .any(|w| base.strip_prefix(w).is_some_and(separator))
    {
        return true;
    }
    // Ends in GND: AGND, ISO_GND, GND_ISO handled above; PE_GND, CHASSIS_GND here.
    if base.ends_with("_GND") || base.ends_with("GND") && base.len() <= 5 {
        return true;
    }
    is_voltage(&base)
}

/// `3V3`, `1V8`, `5V`, `12V`, `3.3V`, `5V0`, `V3P3`, `P3V3`, `3V3_AUX`, `5V_USB`, `12V0`.
fn is_voltage(s: &str) -> bool {
    let s = s.strip_prefix('P').filter(|r| r.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(s);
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
        .map(|r| r.trim_start_matches(|c: char| c.is_ascii_digit()))
        .unwrap_or(int);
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
            "GND", "/GND", "AGND", "GND_ISO", "GNDA", "+3V3", "3V3", "1V8", "+5V", "5V", "12V",
            "3.3V", "+3.3V", "VCC", "VCC_IO", "VDD", "VDDIO", "VDD1V8", "VBUS", "VBAT", "VIN",
            "V3P3", "P3V3", "5V_USB", "-12V", "VSS", "PWR_IN", "CHASSIS_GND", "Earth",
        ] {
            assert!(is_power_net(n, None), "{n}");
        }
        for n in [
            "USB_D_P", "SDA", "SCL", "CLK", "GPIO3", "V_SENSE_EN", "LVDS0_CLK_P", "RESET",
            "Net-(U1-Pad3)", "VGA_R", "TX", "EN_3V3", "LED1", "VSYNC", "PGOOD",
        ] {
            assert!(!is_power_net(n, None), "{n}");
        }
        assert!(is_power_net("RAIL", Some("Power")));
        assert!(!is_power_net("CLK", Some("HighSpeed")));
    }
}
