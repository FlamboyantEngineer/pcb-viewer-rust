//! The typed values and their JSON text.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize, Serializer};

use super::text::{self, json};
use super::{Property, ValueKind};

/// Most bytes in the text of a value or of its evidence. A longer one is refused.
pub const MAX_TEXT: usize = 65_536;
/// Most ranges in one spectrum. A longer list is refused, and a net with more takes the nearest ones together.
pub const MAX_BANDS: usize = 256;

/// A range of frequencies, both ends included. Equal ends are a tone, and a tone at zero is DC.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Band {
    /// Lower end in Hz.
    #[serde(serialize_with = "short")]
    pub f_min_hz: f64,
    /// Upper end in Hz.
    #[serde(serialize_with = "short")]
    pub f_max_hz: f64,
    /// Weight against the other bands, without a unit: neither dBm nor a power. `None` counts as 1, see [`Band::level`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "short_option"
    )]
    pub level: Option<f64>,
    /// What makes it, such as `switching`, `edge` or `tone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Members that this version does not know, kept as they are.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Band {
    /// A band with the usual weight.
    pub fn new(f_min_hz: f64, f_max_hz: f64) -> Self {
        Self {
            f_min_hz,
            f_max_hz,
            ..Self::default()
        }
    }

    /// The weight: 1 when none is given.
    pub fn level(&self) -> f64 {
        self.level.unwrap_or(1.0)
    }

    /// Whether both say the same: a level that is not given is 1.
    pub(super) fn same(&self, other: &Self) -> bool {
        let numbers = |b: &Self| (b.f_min_hz, b.f_max_hz, b.level());
        numbers(self) == numbers(other) && (&self.kind, &self.other) == (&other.kind, &other.other)
    }

    fn fault(&self) -> Option<&'static str> {
        let (low, high) = (self.f_min_hz, self.f_max_hz);
        if !low.is_finite() || !high.is_finite() || low < 0.0 {
            Some("a frequency is a finite number, zero or more")
        } else if low > high {
            Some("f_min_hz is above f_max_hz")
        } else if self.level.is_some_and(|l| !l.is_finite() || l < 0.0) {
            Some("a level is a finite number, zero or more")
        } else if self
            .other
            .keys()
            .any(|k| matches!(k.as_str(), "f_min_hz" | "f_max_hz" | "level" | "kind"))
        {
            Some("an extra member has the name of a band field")
        } else {
            None
        }
    }
}

/// Both design properties and routing requests contain the same bands.
pub(super) fn check_bands(bands: &[Band]) -> Result<(), String> {
    if bands.len() > MAX_BANDS {
        return Err(format!("a spectrum has at most {MAX_BANDS} ranges"));
    }
    if let Some(fault) = bands.iter().find_map(Band::fault) {
        return Err(fault.to_owned());
    }
    text::check_size(bands)
}

/// Between which points of the step an edge time is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EdgeBasis {
    /// From 10 % to 90 %.
    #[serde(rename = "10_90")]
    From10To90,
    /// From 20 % to 80 %.
    #[serde(rename = "20_80")]
    From20To80,
    /// Other points, which the evidence has to name.
    #[serde(rename = "other")]
    Other,
}

/// What a pin does on its net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// It drives.
    Driver,
    /// It listens.
    Receiver,
    /// Both.
    Bidirectional,
    /// Neither, such as a resistor.
    Passive,
    /// A supply.
    Power,
    /// A ground.
    Ground,
    /// Stated as not known.
    Unknown,
}

/// The value of a [`Property`]. The serde form is the JSON that the design tool keeps.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
#[non_exhaustive]
pub enum Value {
    /// A number in the SI unit of the property.
    Number(#[serde(serialize_with = "short")] f64),
    /// Points of an edge time.
    EdgeBasis(EdgeBasis),
    /// Role of a pin.
    Role(Role),
    /// Text.
    Text(String),
    /// Bands in the order they were written. An empty list says that there are none, which is not the same as unknown.
    Spectrum(Vec<Band>),
    /// Supplies in volts by name.
    Rails(#[serde(serialize_with = "short_map")] BTreeMap<String, f64>),
}

impl Value {
    /// Reads the text that a design tool keeps for `property`.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in words.
    pub fn parse(property: Property, text: &str) -> Result<Self, String> {
        fn word<T: DeserializeOwned>(text: &str) -> Result<T, String> {
            text::word(json(text)?).map_err(|e: serde::de::value::Error| text::cut(&e))
        }
        let value = match property.kind() {
            ValueKind::Number | ValueKind::NotNegative | ValueKind::Positive => {
                // Minus zero is zero.
                Self::Number(json::<f64>(text)? + 0.0)
            }
            ValueKind::Text => Self::Text(json(text)?),
            ValueKind::EdgeBasis => Self::EdgeBasis(word(text)?),
            ValueKind::Role => Self::Role(word(text)?),
            ValueKind::Spectrum => {
                let mut bands: Vec<Band> = json(text)?;
                for band in &mut bands {
                    band.f_min_hz += 0.0;
                    band.f_max_hz += 0.0;
                }
                Self::Spectrum(bands)
            }
            ValueKind::Rails => Self::Rails(json(text)?),
        };
        value.check(property)?;
        Ok(value)
    }

    /// The JSON text for a design tool: numbers as short as they can be without loss, members in a fixed order.
    ///
    /// # Panics
    ///
    /// Never for a value that passes [`Value::check`].
    pub fn text(&self) -> String {
        serde_json::to_string(self).expect("numbers, text and maps with text keys have a JSON form")
    }

    /// Whether `property` can have this value.
    ///
    /// # Errors
    ///
    /// Why not, in words.
    pub fn check(&self, property: Property) -> Result<(), String> {
        let fault = match (property.kind(), self) {
            (ValueKind::Number, Self::Number(v)) if v.is_finite() => None,
            (ValueKind::NotNegative, Self::Number(v)) if v.is_finite() && *v >= 0.0 => None,
            (ValueKind::Positive, Self::Number(v)) if v.is_finite() && *v > 0.0 => None,
            (ValueKind::Number, _) => Some("it takes a finite number"),
            (ValueKind::NotNegative, _) => Some("it takes a finite number, zero or more"),
            (ValueKind::Positive, _) => Some("it takes a finite number above zero"),
            (ValueKind::Text, Self::Text(_))
            | (ValueKind::EdgeBasis, Self::EdgeBasis(_))
            | (ValueKind::Role, Self::Role(_)) => None,
            (ValueKind::Text, _) => Some("it takes text"),
            (ValueKind::EdgeBasis, _) => Some("it takes 10_90, 20_80 or other"),
            (ValueKind::Role, _) => Some("it takes a role such as driver"),
            (ValueKind::Spectrum, Self::Spectrum(bands)) => return check_bands(bands),
            (ValueKind::Spectrum, _) => Some("it takes a list of frequency ranges"),
            (ValueKind::Rails, Self::Rails(rails)) => rails
                .values()
                .any(|v| !v.is_finite())
                .then_some("a supply is a finite number"),
            (ValueKind::Rails, _) => Some("it takes supplies by name"),
        };
        match fault {
            Some(fault) => Err(fault.to_owned()),
            None if matches!(self, Self::Text(_) | Self::Rails(_)) => text::check_size(self),
            None => Ok(()),
        }
    }

    /// Whether both say the same. A level that is not given is 1.
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Spectrum(a), Self::Spectrum(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same(b))
            }
            _ => self == other,
        }
    }

    /// The number, when it is one.
    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Number(v) => Some(*v),
            _ => None,
        }
    }
}

/// Whole numbers up to here have an exact integer form.
const EXACT: f64 = 9_007_199_254_740_992.0;

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde passes a reference"
)]
fn short<S: Serializer>(value: &f64, to: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() < EXACT {
        to.serialize_i64(*value as i64)
    } else {
        to.serialize_f64(*value)
    }
}

#[expect(clippy::ref_option, reason = "serde passes a reference to the field")]
fn short_option<S: Serializer>(value: &Option<f64>, to: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => short(value, to),
        None => to.serialize_none(),
    }
}

fn short_map<S: Serializer>(values: &BTreeMap<String, f64>, to: S) -> Result<S::Ok, S::Error> {
    struct Short(f64);
    impl Serialize for Short {
        fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
            short(&self.0, to)
        }
    }
    to.collect_map(values.iter().map(|(name, &v)| (name, Short(v))))
}
