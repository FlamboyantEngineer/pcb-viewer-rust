//! What one object of a design says about itself.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{EdgeBasis, FAMILY, META, PREFIX, Property, Value};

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<SourceKind>,
    /// The file or address, with revision, page, table, model, pin or corner.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_ref: Option<String>,
    /// How sure it is.
    #[serde(skip_serializing_if = "Option::is_none")]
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
        serde_json::from_str(text).map_err(|e| e.to_string())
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
    /// Reads the properties of one object. Keys that do not start with `em.v` belong to others and are left alone.
    pub fn read(properties: &BTreeMap<String, String>) -> Self {
        let mut out = Self::default();
        let mut evidence = BTreeSet::new();
        for (key, text) in properties.iter().filter(|(k, _)| k.starts_with(FAMILY)) {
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
            if !properties.contains_key(&property.key()) {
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
        self.faults.push(Fault {
            kind,
            key: key.to_owned(),
            message: message.to_owned(),
            objects: Vec::new(),
        });
    }

    /// Values that do not go together. They stay, since either can be the wrong one.
    fn compare(&mut self) {
        let number = |p| {
            self.values
                .get(&p)
                .and_then(|v: &Annotated| v.value.number())
        };
        let low_above_high = number(Property::VoltageLowV)
            .zip(number(Property::VoltageHighV))
            .is_some_and(|(low, high)| low > high);
        let thresholds = number(Property::ReceiverVilMaxV)
            .zip(number(Property::ReceiverVihMinV))
            .is_some_and(|(low, high)| low > high);
        let vague = self.values.get(&Property::EdgeTimeBasis).is_some_and(|v| {
            v.value == Value::EdgeBasis(EdgeBasis::Other)
                && v.meta.as_ref().is_none_or(|m| m.conditions.is_none())
        });
        let faults = [
            (
                low_above_high,
                Property::VoltageHighV,
                "the high level is below the low level",
            ),
            (
                thresholds,
                Property::ReceiverVihMinV,
                "the high threshold is below the low threshold",
            ),
            (
                vague,
                Property::EdgeTimeBasis,
                "other needs the points of the edge in the conditions of its evidence",
            ),
        ];
        for (_, property, message) in faults.into_iter().filter(|(wrong, ..)| *wrong) {
            self.fault(FaultKind::Inconsistent, &property.key(), message);
        }
    }
}
