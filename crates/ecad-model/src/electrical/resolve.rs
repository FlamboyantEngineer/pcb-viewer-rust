//! Which of several objects a value is taken from.

use std::collections::BTreeMap;

use serde::Serialize;

use super::annotations::inconsistent;
use super::{Annotated, Annotations, Fault, FaultKind, LOAD, Property, Role, SOURCE, Value};

/// How strong an object is. A later one replaces an earlier one, property by property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Level {
    /// The type that the design tool checks connections with. It gives a [`Role`] and nothing else.
    PinType,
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
    /// Path of the sheet instance as the schematic lists it. Empty for a library.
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

impl Level {
    /// Whether the object is the pin itself, in the library or placed.
    pub(super) fn of_pin(self) -> bool {
        matches!(self, Self::LibraryPin | Self::Pin)
    }

    /// Whether the object is the symbol, in the library or placed.
    pub(super) fn of_symbol(self) -> bool {
        matches!(self, Self::LibrarySymbol | Self::Symbol)
    }
}

/// The values that objects state for one property.
type Stated<'a> = BTreeMap<Property, Vec<(&'a Origin, Annotated)>>;

/// Whether the values are those of a supply pin. Its own role tells, or the type of the pin when no signal is stated for
/// the pin itself.
fn is_supply(stated: &Stated<'_>) -> bool {
    let role = |of: fn(Level) -> bool| {
        let all = stated.get(&Property::Role)?;
        let found = all.iter().find(|(o, _)| of(o.level))?;
        match found.1.value {
            Value::Role(role) => Some(role),
            _ => None,
        }
    };
    let supply = |role| matches!(role, Some(Role::Power | Role::Ground));
    match role(Level::of_pin) {
        None | Some(Role::Unknown) => {
            let mut signals = SOURCE.iter().chain(&LOAD);
            let own = signals.any(|p| {
                let all = stated.get(p);
                all.is_some_and(|all| all.iter().any(|(o, _)| o.level.of_pin()))
            });
            !own && supply(role(|level| level == Level::PinType))
        }
        own => supply(own),
    }
}

/// The fault of objects of one rank that state different values.
fn conflict(property: Property, same: &[(&Origin, Annotated)]) -> Option<Fault> {
    let (_, first) = same.first()?;
    let agree = same.iter().all(|(_, v)| v.value.same(&first.value));
    (!agree).then(|| {
        let why = "objects of the same rank state different values";
        let origins = same.iter().map(|(o, _)| (*o).clone()).collect();
        Fault::new(FaultKind::Conflict, property.key(), why, origins)
    })
}

/// Takes each property from the strongest object that states a valid value. Objects of the same rank that state
/// different values are a [conflict](FaultKind::Conflict), and the property stays unknown. The order of `sources` does
/// not matter.
///
/// What a symbol states holds for its signal pins. A supply pin takes only [what concerns the part](Property::of_part)
/// from it, so that the default of a driver does not make its ground pin one.
pub fn resolve(sources: &[Source<'_>], target: Target) -> Resolved {
    let mut out = Resolved::default();
    let mut order: Vec<_> = sources.iter().collect();
    order.sort_by(|a, b| {
        let strongest = b.origin.level.cmp(&a.origin.level);
        strongest
            .then_with(|| a.origin.cmp(&b.origin))
            .then_with(|| a.properties.cmp(b.properties))
    });
    // The library symbol of a part with several units is one object.
    order.dedup_by(|a, b| a.origin == b.origin && a.properties == b.properties);
    let (mut stated, mut of_pins) = (Stated::new(), Stated::new());
    for source in order {
        let origin = &source.origin;
        let read = Annotations::read(source.properties);
        for fault in read.faults {
            let at = vec![origin.clone()];
            let fault = Fault::new(fault.kind, fault.key, &fault.message, at);
            out.faults.push(fault);
        }
        for (property, value) in read.values {
            if !property.of_net() {
                if origin.level == Level::Net {
                    let why = "it belongs to a pin and not to a whole net";
                    let at = vec![origin.clone()];
                    let fault = Fault::new(FaultKind::WrongScope, property.key(), why, at);
                    out.faults.push(fault);
                    continue;
                }
                // A default for a class of nets can also be one for the pins on them.
                if target == Target::Net {
                    of_pins.entry(property).or_default().push((origin, value));
                    continue;
                }
            }
            stated.entry(property).or_default().push((origin, value));
        }
    }
    if target == Target::Endpoint && is_supply(&stated) {
        for (property, values) in &mut stated {
            values.retain(|(o, _)| property.of_part() || !o.level.of_symbol());
        }
    }
    // Defaults of a class for its pins have no value here, but where they disagree it is a fault of the net.
    let disputed = of_pins.iter();
    let disputed = disputed.filter_map(|(property, values)| conflict(*property, values));
    out.faults.extend(disputed);
    for (property, values) in stated {
        let Some((first, _)) = values.first() else {
            continue;
        };
        // Values are strongest first. Move the winning annotation and its evidence without copying them.
        let count = values.partition_point(|(origin, _)| origin.level == first.level);
        let same = &values[..count];
        let conflict = conflict(property, same);
        let agree = conflict.is_none();
        out.faults.extend(conflict);
        let origins = same.iter().map(|(o, _)| (*o).clone()).collect();
        let mut values = values.into_iter();
        let best = values.next().map(|(_, v)| v);
        let weaker = values.skip(count - 1);
        let chosen = Chosen {
            value: best.filter(|_| agree),
            origins,
            replaced: weaker.map(|(o, v)| (o.clone(), v)).collect(),
        };
        out.values.insert(property, chosen);
    }
    out.compare();
    out
}

impl Resolved {
    /// Values of different objects that do not go together. Those of one object are reported already.
    fn compare(&mut self) {
        let of = |p| self.values.get(&p)?.value.as_ref();
        for (property, with, message) in inconsistent(of) {
            let key = property.key();
            let mut origins: Vec<_> = [property, with]
                .iter()
                .filter_map(|p| self.values.get(p))
                .flat_map(|chosen| &chosen.origins)
                .cloned()
                .collect();
            origins.sort();
            origins.dedup();
            // A weaker object can already have the same fault for a different pair of levels.
            let known = |f: &Fault| {
                f.kind == FaultKind::Inconsistent && f.key == key && f.origins == origins
            };
            if self.faults.iter().any(known) {
                continue;
            }
            let fault = Fault::new(FaultKind::Inconsistent, key, message, origins);
            self.faults.push(fault);
        }
    }
}
