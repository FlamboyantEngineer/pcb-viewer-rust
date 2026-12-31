//! Which of several objects a value is taken from.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{Annotated, Annotations, Fault, FaultKind, Property, Value};

/// How strong an object is. A later one replaces an earlier one, property by property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Level {
    /// A directive that gives a class of nets its values.
    ClassDefault,
    /// The symbol in the library.
    LibrarySymbol,
    /// The pin in the library.
    LibraryPin,
    /// The placed symbol.
    Symbol,
    /// The pin of the placed symbol.
    Pin,
    /// A label or directive on the net.
    Net,
}

/// The object that states a value.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct Origin {
    /// How strong it is.
    pub level: Level,
    /// In words, such as `U3 pin 7`.
    pub object: String,
    /// Path of the sheet instance. Empty for the root and for a library.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sheet: String,
    /// The tool's id of the symbol, label or directive.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uid: Option<String>,
    /// The number of the pin, for a pin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

/// An object with its properties as the tool keeps them.
#[derive(Debug, Clone)]
pub struct Source<'a> {
    /// The object.
    pub origin: Origin,
    /// All its properties. Those of others are left alone.
    pub properties: &'a BTreeMap<String, String>,
}

/// What the values are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// One end of a net, or a part.
    Endpoint,
    /// A whole net: only properties that [can be said of one](Property::of_net) count.
    Net,
}

/// The value in force, and those it replaces.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chosen {
    /// The value with its evidence. `None` when objects of the same rank disagree.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Annotated>,
    /// The objects that state it: one, or several that agree or disagree.
    pub origins: Vec<Origin>,
    /// Weaker values that it replaces, strongest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub replaced: Vec<(Origin, Annotated)>,
}

/// The values in force for one thing.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Resolved {
    /// By property. One that is missing is not known.
    pub values: BTreeMap<Property, Chosen>,
    /// What is wrong, by object.
    pub faults: Vec<Fault>,
}

impl Resolved {
    /// The value in force.
    pub fn value(&self, property: Property) -> Option<&Value> {
        Some(&self.values.get(&property)?.value.as_ref()?.value)
    }

    /// The number in force.
    pub fn number(&self, property: Property) -> Option<f64> {
        self.value(property)?.number()
    }
}

/// Takes each property from the strongest object that states a valid value. Objects of the same rank that state
/// different values are a [conflict](FaultKind::Conflict), and the property stays unknown. The order of `sources` does
/// not matter.
pub fn resolve(sources: &[Source<'_>], target: Target) -> Resolved {
    let mut out = Resolved::default();
    let mut order: Vec<_> = sources.iter().collect();
    order.sort_by(|a, b| {
        let strongest = b.origin.level.cmp(&a.origin.level);
        strongest.then_with(|| a.origin.cmp(&b.origin))
    });
    let mut stated: BTreeMap<Property, Vec<(&Origin, Annotated)>> = BTreeMap::new();
    for source in order {
        let read = Annotations::read(source.properties);
        for mut fault in read.faults {
            fault.objects.push(source.origin.object.clone());
            out.faults.push(fault);
        }
        let whole_net = target == Target::Net || source.origin.level == Level::Net;
        for (property, value) in read.values {
            if whole_net && !property.of_net() {
                out.faults.push(Fault {
                    kind: FaultKind::WrongScope,
                    key: property.key(),
                    message: "it belongs to a pin and not to a whole net".to_owned(),
                    objects: vec![source.origin.object.clone()],
                });
                continue;
            }
            stated
                .entry(property)
                .or_default()
                .push((&source.origin, value));
        }
    }
    for (property, values) in stated {
        let Some((first, best)) = values.first().cloned() else {
            continue;
        };
        let (same, weaker): (Vec<_>, Vec<_>) = values
            .into_iter()
            .partition(|(o, _)| o.level == first.level);
        let agree = same.iter().all(|(_, v)| v.value == best.value);
        if !agree {
            out.faults.push(Fault {
                kind: FaultKind::Conflict,
                key: property.key(),
                message: "objects of the same rank state different values".to_owned(),
                objects: same.iter().map(|(o, _)| o.object.clone()).collect(),
            });
        }
        let chosen = Chosen {
            value: agree.then_some(best),
            origins: same.into_iter().map(|(o, _)| o.clone()).collect(),
            replaced: weaker.into_iter().map(|(o, v)| (o.clone(), v)).collect(),
        };
        out.values.insert(property, chosen);
    }
    out
}
