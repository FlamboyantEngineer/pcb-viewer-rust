//! What one object of a design says about itself.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::text::{check_size, json, optional_word};
use super::{EdgeBasis, MAX_TEXT, META, Origin, PREFIX, Property, Value, is_key};

/// Where a value was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Data sheet.
    Datasheet,
    /// IBIS model.
    Ibis,
    /// Measured.
    Measurement,
    /// The user said so.
    User,
    /// Estimated.
    Estimate,
    /// Follows from other values.
    Derived,
}

/// How sure a value is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// Sure.
    High,
    /// Likely.
    Medium,
    /// A guess.
    Low,
    /// Not said.
    #[default]
    Unknown,
}

/// The evidence for a value. Its texts are data and never instructions.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Meta {
    /// Where it was found.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_word"
    )]
    pub source_kind: Option<SourceKind>,
    /// The file or address, with revision, page, table, model, pin or corner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    /// How sure it is.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_word"
    )]
    pub confidence: Option<Confidence>,
    /// Under what conditions it holds: supply, temperature, load, mode, points of an edge.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conditions: Option<BTreeMap<String, serde_json::Value>>,
    /// A remark.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// What it follows from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<Vec<String>>,
    /// Members that this version does not know, kept as they are.
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl Meta {
    /// Reads the text that a design tool keeps.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in words.
    pub fn parse(text: &str) -> Result<Self, String> {
        let meta = json(text)?;
        check_size(&meta)?;
        Ok(meta)
    }

    /// The JSON text for a design tool.
    ///
    /// # Panics
    ///
    /// Never: all members have a JSON form.
    pub fn text(&self) -> String {
        serde_json::to_string(self).expect("text and JSON values have a JSON form")
    }
}

/// A value with its evidence.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Annotated {
    /// The value.
    pub value: Value,
    /// Its evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Meta>,
}

/// What is wrong with the text of a property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum FaultKind {
    /// Its text is no value of the property. The text stays as it is and counts for nothing.
    Invalid,
    /// A key of this version that this library does not know.
    UnknownProperty,
    /// A key of another version.
    UnknownVersion,
    /// Evidence without its value.
    OrphanMeta,
    /// Two values of one object do not go together.
    Inconsistent,
    /// The object cannot state this property, such as the impedance of a driver on a label.
    WrongScope,
    /// Several objects of the same rank state different values. None of them is taken.
    Conflict,
    /// The label or directive is on no net.
    Unattached,
    /// The variant fits another part. What the library says of the drawn one is left out.
    OtherPart,
    /// A net of the board belongs to several nets of the schematic, so it has no values.
    AmbiguousNet,
}

/// Something wrong with a property, with the object it is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fault {
    /// What kind.
    pub kind: FaultKind,
    /// The key as written.
    pub key: String,
    /// In words.
    pub message: String,
    /// The objects it is on, in words. Empty from [`Annotations::read`], which does not know the object.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<String>,
    /// The same objects for a program that goes to them or changes them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub origins: Vec<Origin>,
}

impl Fault {
    /// A fault of some objects.
    pub fn new(
        kind: FaultKind,
        key: impl Into<String>,
        message: &str,
        origins: Vec<Origin>,
    ) -> Self {
        Self {
            kind,
            key: key.into(),
            message: message.to_owned(),
            objects: origins.iter().map(|o| o.object.clone()).collect(),
            origins,
        }
    }
}

/// The electrical properties of one object.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Annotations {
    /// The valid ones.
    pub values: BTreeMap<Property, Annotated>,
    /// The keys that are not read, all of which stay in the design as they are.
    pub faults: Vec<Fault>,
}

impl Annotations {
    /// Reads the properties of one object. Keys [of others](is_key) are left alone, and `null` counts as no value.
    pub fn read(properties: &BTreeMap<String, String>) -> Self {
        let mut out = Self::default();
        let mut evidence = BTreeSet::new();
        for (key, text) in properties.iter().filter(|(k, _)| is_key(k)) {
            let Some(name) = key.strip_prefix(PREFIX) else {
                out.fault(FaultKind::UnknownVersion, key, "this version is not known");
                continue;
            };
            if let Some(property) = name.strip_suffix(META).and_then(Property::from_name) {
                evidence.insert(property);
                continue;
            }
            let Some(property) = Property::from_name(name) else {
                out.fault(
                    FaultKind::UnknownProperty,
                    key,
                    "this property is not known",
                );
                continue;
            };
            if is_null(text) {
                continue;
            }
            match Value::parse(property, text) {
                Ok(value) => {
                    let value = Annotated { value, meta: None };
                    out.values.insert(property, value);
                }
                Err(why) => out.fault(FaultKind::Invalid, key, &why),
            }
        }
        for property in evidence {
            let key = property.meta_key();
            if properties.get(&property.key()).is_none_or(|v| is_null(v)) {
                out.fault(FaultKind::OrphanMeta, &key, "its value is missing");
            }
            match Meta::parse(&properties[&key]) {
                Ok(meta) => {
                    if let Some(value) = out.values.get_mut(&property) {
                        value.meta = Some(meta);
                    }
                }
                Err(why) => out.fault(FaultKind::Invalid, &key, &why),
            }
        }
        out.compare();
        out
    }

    fn fault(&mut self, kind: FaultKind, key: &str, message: &str) {
        self.faults.push(Fault::new(kind, key, message, Vec::new()));
    }

    /// Values that do not go together. They stay, since either can be the wrong one.
    fn compare(&mut self) {
        for (property, _, message) in inconsistent(|p| self.values.get(&p)) {
            self.fault(FaultKind::Inconsistent, &property.key(), message);
        }
    }
}

fn is_null(text: &str) -> bool {
    text.len() <= MAX_TEXT && text.trim_matches([' ', '\t', '\r', '\n']) == "null"
}

/// The values that do not go together, as the property to report, the one it is compared with and the reason.
pub(super) fn inconsistent<'a>(
    of: impl Fn(Property) -> Option<&'a Annotated>,
) -> Vec<(Property, Property, &'static str)> {
    let number = |p| of(p).and_then(|v| v.value.number());
    let crossed = |low, high| {
        number(low)
            .zip(number(high))
            .is_some_and(|(low, high)| low > high)
    };
    let vague = of(Property::EdgeTimeBasis).is_some_and(|v| {
        v.value == Value::EdgeBasis(EdgeBasis::Other)
            && v.meta.as_ref().is_none_or(|m| m.conditions.is_none())
    });
    let mut found = Vec::new();
    if crossed(Property::VoltageLowV, Property::VoltageHighV) {
        let why = "the high level is below the low level";
        found.push((Property::VoltageHighV, Property::VoltageLowV, why));
    }
    if crossed(Property::ReceiverVilMaxV, Property::ReceiverVihMinV) {
        let why = "the high threshold is below the low threshold";
        found.push((Property::ReceiverVihMinV, Property::ReceiverVilMaxV, why));
    }
    if vague {
        let why = "other needs the points of the edge in the conditions of its evidence";
        found.push((Property::EdgeTimeBasis, Property::EdgeTimeBasis, why));
    }
    found
}
