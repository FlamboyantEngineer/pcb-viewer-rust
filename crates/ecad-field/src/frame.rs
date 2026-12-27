//! Which sample of a sweep or a run a field belongs to.

use std::hash::{Hash, Hasher};

/// Names one frame exactly. Two are equal when every part has the same bits, so `0.0` and `-0.0`
/// differ and a NaN equals itself: a value is never shown for a frame that is only close.
#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FrameId {
    /// Position in the host's list of frames, from 0.
    pub index: usize,
    /// Time in seconds.
    #[cfg_attr(feature = "serde", serde(default))]
    pub time: Option<f64>,
    /// Frequency in hertz.
    #[cfg_attr(feature = "serde", serde(default))]
    pub frequency: Option<f64>,
    /// Phase in degrees.
    #[cfg_attr(feature = "serde", serde(default))]
    pub phase: Option<f64>,
}

impl FrameId {
    fn bits(&self) -> (usize, [Option<u64>; 3]) {
        let parts = [self.time, self.frequency, self.phase];
        (self.index, parts.map(|v| v.map(f64::to_bits)))
    }

    /// Text such as `#3, 1.5 ns, 2.4 GHz, 90°`, with six digits at most. Only for reading: the
    /// numbers are rounded, so labels do not tell close frames apart, except by the index.
    #[must_use]
    pub fn label(&self) -> String {
        let parts = [
            Some(format!("#{}", self.index)),
            self.time.map(|v| with_prefix(v, "s")),
            self.frequency.map(|v| with_prefix(v, "Hz")),
            self.phase.map(|v| format!("{}°", six_digits(v))),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }

    /// The same with every digit, such as `#3, time 1.5e-9 s, phase 90.0°`. Two frames that differ
    /// have another text, except for kinds of NaN.
    #[must_use]
    pub fn exact(&self) -> String {
        let parts = [
            Some(format!("#{}", self.index)),
            self.time.map(|v| format!("time {v:?} s")),
            self.frequency.map(|v| format!("frequency {v:?} Hz")),
            self.phase.map(|v| format!("phase {v:?}°")),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

impl PartialEq for FrameId {
    fn eq(&self, other: &Self) -> bool {
        self.bits() == other.bits()
    }
}

impl Eq for FrameId {}

impl Hash for FrameId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bits().hash(state);
    }
}

fn six_digits(v: f64) -> f64 {
    format!("{v:.5e}").parse().unwrap_or(v)
}

/// The value with the prefix that leaves one to three digits before the point.
fn with_prefix(v: f64, unit: &str) -> String {
    const PREFIXES: [&str; 10] = ["f", "p", "n", "µ", "m", "", "k", "M", "G", "T"];
    let rounded = format!("{v:.5e}");
    let parts = rounded
        .split_once('e')
        .and_then(|(m, e)| Some((m, e.parse::<i32>().ok()?)));
    if let Some((mantissa, exponent)) = parts.filter(|_| v != 0.0) {
        let prefix = usize::try_from(exponent.div_euclid(3) + 5)
            .ok()
            .and_then(|i| PREFIXES.get(i));
        // Read back as decimal text, so that no rounding of a power of ten shows.
        let short = format!("{mantissa}e{}", exponent.rem_euclid(3)).parse::<f64>();
        if let (Some(prefix), Ok(short)) = (prefix, short) {
            return format!("{short} {prefix}{unit}");
        }
    }
    format!("{} {unit}", six_digits(v))
}

/// What a field is, beside its numbers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct FieldInfo {
    /// The host's own identifier, given back in events.
    pub id: String,
    /// Name to show.
    pub name: String,
    /// Unit of the values as text, empty for a plain number. It is compared, never converted.
    pub unit: String,
    /// The frame the values belong to.
    pub frame: FrameId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_equal_only_bit_for_bit() {
        let at = |time| FrameId {
            time: Some(time),
            ..FrameId::default()
        };
        assert_eq!(at(0.1), at(0.1));
        assert_ne!(at(0.1 + 0.2), at(0.3));
        assert_ne!(at(0.0), at(-0.0));
        assert_ne!(at(0.0), FrameId::default());
        assert_eq!(at(f64::NAN), at(f64::NAN));
        let set = std::collections::HashSet::from([at(0.1), at(0.1), at(0.0), at(-0.0)]);
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn a_label_has_every_stated_part_in_a_readable_unit() {
        let frame = FrameId {
            index: 3,
            time: Some(1.5e-9),
            frequency: Some(2.4e9),
            phase: Some(-90.0),
        };
        assert_eq!(frame.label(), "#3, 1.5 ns, 2.4 GHz, -90°");
        assert_eq!(FrameId::default().label(), "#0");
        let close = FrameId {
            time: Some(1.5e-9_f64.next_up()),
            ..frame
        };
        assert_eq!(close.label(), frame.label());
        assert_ne!(close.exact(), frame.exact());
        assert_eq!(
            frame.exact(),
            "#3, time 1.5e-9 s, frequency 2400000000.0 Hz, phase -90.0°"
        );
        for (v, text) in [
            (0.0, "0 s"),
            (0.0012, "1.2 ms"),
            (0.999_999_9, "1 s"),
            (-1234.5, "-1.2345 ks"),
            (123.456_789, "123.457 s"),
            (1e20, "100000000000000000000 s"),
            (f64::INFINITY, "inf s"),
        ] {
            assert_eq!(with_prefix(v, "s"), text);
        }
    }
}
