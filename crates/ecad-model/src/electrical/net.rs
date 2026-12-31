//! What the ends of a net and its own annotations say about the whole net.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{Band, EdgeBasis, Property, Resolved, Role, Value};

/// One pin on a net, with the values in force for it.
#[derive(Debug, Clone, Copy)]
pub struct Endpoint<'a> {
    /// In words, such as `U3 pin 7`.
    pub name: &'a str,
    /// The values in force.
    pub values: &'a Resolved,
}

/// What a net does to others.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Aggressor {
    /// Largest voltage step of a driver, peak to peak.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voltage_swing_v: Option<f64>,
    /// Largest current step of a driver, peak to peak.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_swing_a: Option<f64>,
    /// Shortest rise time of a driver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rise_time_s: Option<f64>,
    /// Shortest fall time of a driver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fall_time_s: Option<f64>,
    /// Between which points both are measured. `None` when it is not known or not the same for all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_time_basis: Option<EdgeBasis>,
    /// Lowest impedance of a driver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_impedance_ohm: Option<f64>,
    /// Highest switching frequency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repetition_frequency_hz: Option<f64>,
    /// All bands of all drivers, without repeats. `None` is unknown, an empty list says that there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spectrum: Option<Vec<Band>>,
}

impl Aggressor {
    /// The shorter of the two edges.
    pub fn edge_time_s(&self) -> Option<f64> {
        let edges = [self.rise_time_s, self.fall_time_s];
        edges.into_iter().flatten().min_by(f64::total_cmp)
    }
}

/// What disturbs a net.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Victim {
    /// Highest impedance of a receiver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_impedance_ohm: Option<f64>,
    /// Lowest capacitance of a receiver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_capacitance_f: Option<f64>,
    /// Smallest budget of a receiver, as a magnitude.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowable_noise_v: Option<f64>,
    /// All bands that disturb a receiver, without repeats. `None` is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub susceptibility_spectrum: Option<Vec<Band>>,
}

/// Something that the values of a net rest on, for the reader of an estimate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Assumption {
    /// The extremes come from different drivers, so no single one behaves like this.
    SeveralDrivers,
    /// The extremes come from different receivers.
    SeveralReceivers,
    /// Edge times measured between different points were compared as they are.
    MixedEdgeBasis,
    /// The points between which an edge time is measured are not known.
    UnknownEdgeBasis,
    /// A voltage step is the difference of the two levels of its driver.
    SwingFromLevels,
    /// The noise budget is the distance from the levels of the drivers to the thresholds of a receiver.
    NoiseFromThresholds,
    /// A pin has no role; its values tell whether it drives or receives.
    RoleFromValues,
    /// A value is an estimate or of low confidence.
    Estimated,
}

/// What routing needs to know about a net. A field that is `None` is not known.
///
/// It is the cautious side of all pins, not the state of the net at one moment: the largest step, the shortest edge and
/// the smallest budget can belong to different pins.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NetElectrical {
    /// As a source of coupling.
    pub aggressor: Aggressor,
    /// As a victim.
    pub victim: Victim,
    /// Impedance that its track should have.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_impedance_ohm: Option<f64>,
    /// Impedance that its pair should have.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_diff_impedance_ohm: Option<f64>,
    /// Weight as a source. `None` counts as 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aggressiveness: Option<f64>,
    /// Weight as a victim. `None` counts as 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub susceptibility: Option<f64>,
    /// Weight in the order of routing. `None` counts as 1.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_priority: Option<f64>,
    /// The pins that drive it, in words.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drivers: Vec<String>,
    /// The pins that listen, in words.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub receivers: Vec<String>,
    /// The objects that each value comes from, in words.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub from: BTreeMap<Property, Vec<String>>,
    /// What the values rest on.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub assumptions: BTreeSet<Assumption>,
    /// Properties that are not known since objects disagree.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub conflicts: BTreeSet<Property>,
}

const SOURCE: [Property; 8] = [
    Property::Spectrum,
    Property::RepetitionFrequencyHz,
    Property::RiseTimeS,
    Property::FallTimeS,
    Property::VoltageSwingV,
    Property::VoltageHighV,
    Property::CurrentSwingA,
    Property::SourceImpedanceOhm,
];
const LOAD: [Property; 6] = [
    Property::SusceptibilitySpectrum,
    Property::LoadImpedanceOhm,
    Property::InputCapacitanceF,
    Property::ReceiverVilMaxV,
    Property::ReceiverVihMinV,
    Property::AllowableNoiseV,
];

impl Endpoint<'_> {
    /// Whether it drives and whether it receives. Without a role its values tell.
    fn sides(&self, assumptions: &mut BTreeSet<Assumption>) -> (bool, bool) {
        let role = match self.values.value(Property::Role) {
            Some(Value::Role(role)) => *role,
            _ => Role::Unknown,
        };
        match role {
            Role::Driver => (true, false),
            Role::Receiver => (false, true),
            Role::Bidirectional => (true, true),
            Role::Passive | Role::Power | Role::Ground => (false, false),
            Role::Unknown => {
                let has = |of: &[Property]| of.iter().any(|p| self.values.value(*p).is_some());
                let sides = (has(&SOURCE), has(&LOAD));
                if sides.0 || sides.1 {
                    assumptions.insert(Assumption::RoleFromValues);
                }
                sides
            }
        }
    }

    fn swing(&self) -> Option<(f64, bool)> {
        if let Some(stated) = self.values.number(Property::VoltageSwingV) {
            return Some((stated, false));
        }
        let high = self.values.number(Property::VoltageHighV)?;
        let swing = high - self.values.number(Property::VoltageLowV)?;
        (swing >= 0.0).then_some((swing, true))
    }
}

/// Collects the values of a net and where they come from.
struct Collector<'a> {
    net: &'a Resolved,
    out: NetElectrical,
}

impl Collector<'_> {
    fn note(&mut self, property: Property, objects: Vec<String>, estimated: bool) {
        self.out.from.insert(property, objects);
        if estimated {
            self.out.assumptions.insert(Assumption::Estimated);
        }
    }

    /// What the net itself states. It stands in place of all pins.
    fn own(&mut self, property: Property) -> Option<Value> {
        let chosen = self.net.values.get(&property)?;
        let Some(annotated) = &chosen.value else {
            self.out.conflicts.insert(property);
            return None;
        };
        let objects = chosen.origins.iter().map(|o| o.object.clone()).collect();
        self.note(property, objects, estimated(self.net, property));
        Some(annotated.value.clone())
    }

    fn disputed(&self, property: Property) -> bool {
        self.out.conflicts.contains(&property)
    }

    /// The number that `better` puts before all others.
    fn extreme(
        &mut self,
        property: Property,
        pins: &[Endpoint<'_>],
        better: fn(f64, f64) -> bool,
    ) -> Option<f64> {
        if let Some(own) = self.own(property) {
            return own.number();
        }
        if self.disputed(property) {
            return None;
        }
        let mut best: Option<f64> = None;
        let mut from = Vec::new();
        let mut guessed = false;
        for pin in pins {
            let Some(value) = pin.values.number(property) else {
                if pin.values.values.contains_key(&property) {
                    self.out.conflicts.insert(property);
                }
                continue;
            };
            let new = best.is_none_or(|b| better(value, b));
            if new {
                from.clear();
                guessed = false;
            }
            if new || best == Some(value) {
                best = Some(value);
                from.push(pin.name.to_owned());
                guessed |= estimated(pin.values, property);
            }
        }
        if best.is_some() {
            self.note(property, from, guessed);
        }
        best
    }

    /// The bands of the net, or of all pins without repeats and in a fixed order.
    fn bands(&mut self, property: Property, pins: &[Endpoint<'_>]) -> Option<Vec<Band>> {
        match self.own(property) {
            Some(Value::Spectrum(own)) => return Some(own),
            Some(_) => return None,
            None if self.disputed(property) => return None,
            None => {}
        }
        let mut all: Option<Vec<Band>> = None;
        let mut from = Vec::new();
        let mut guessed = false;
        for pin in pins {
            match pin.values.value(property) {
                Some(Value::Spectrum(bands)) => {
                    let all = all.get_or_insert_default();
                    for band in bands {
                        if !all.contains(band) {
                            all.push(band.clone());
                        }
                    }
                    from.push(pin.name.to_owned());
                    guessed |= estimated(pin.values, property);
                }
                None if pin.values.values.contains_key(&property) => {
                    self.out.conflicts.insert(property);
                }
                Some(_) | None => {}
            }
        }
        if let Some(all) = &mut all {
            all.sort_by(|a, b| {
                let low = a.f_min_hz.total_cmp(&b.f_min_hz);
                low.then(a.f_max_hz.total_cmp(&b.f_max_hz))
                    .then(b.level().total_cmp(&a.level()))
                    .then_with(|| a.kind.cmp(&b.kind))
            });
            self.note(property, from, guessed);
        }
        all
    }

    /// The one impedance that all who state it agree on.
    fn agreed(&mut self, property: Property, pins: &[Endpoint<'_>]) -> Option<f64> {
        let smallest = self.extreme(property, pins, |a, b| a < b)?;
        let differs = |p: &Endpoint<'_>| {
            let stated = p.values.number(property);
            stated.is_some_and(|v| v.total_cmp(&smallest).is_ne())
        };
        if !self.net.values.contains_key(&property) && pins.iter().any(differs) {
            self.out.conflicts.insert(property);
            self.out.from.remove(&property);
            return None;
        }
        Some(smallest)
    }

    fn swing(&mut self, drivers: &[Endpoint<'_>]) -> Option<f64> {
        let mut best: Option<(f64, bool, &str, bool)> = None;
        for pin in drivers {
            let Some((swing, from_levels)) = pin.swing() else {
                continue;
            };
            if best.is_none_or(|(b, ..)| swing > b) {
                let source = if from_levels {
                    Property::VoltageHighV
                } else {
                    Property::VoltageSwingV
                };
                best = Some((swing, from_levels, pin.name, estimated(pin.values, source)));
            }
        }
        let (swing, from_levels, name, guessed) = best?;
        self.note(Property::VoltageSwingV, vec![name.to_owned()], guessed);
        if from_levels {
            self.out.assumptions.insert(Assumption::SwingFromLevels);
        }
        Some(swing)
    }

    /// How far the levels of the drivers stay from the thresholds of the receivers.
    fn margin(&mut self, drivers: &[Endpoint<'_>], receivers: &[Endpoint<'_>]) -> Option<f64> {
        let levels = |p: Property| -> Option<Vec<f64>> {
            let all: Option<Vec<f64>> = drivers.iter().map(|d| d.values.number(p)).collect();
            all.filter(|v| !v.is_empty())
        };
        let low = levels(Property::VoltageLowV)?
            .into_iter()
            .max_by(f64::total_cmp)?;
        let high = levels(Property::VoltageHighV)?
            .into_iter()
            .min_by(f64::total_cmp)?;
        let mut best: Option<(f64, &str)> = None;
        for pin in receivers {
            let below = pin.values.number(Property::ReceiverVilMaxV);
            let above = pin.values.number(Property::ReceiverVihMinV);
            let Some((below, above)) = below.zip(above) else {
                continue;
            };
            let margin = (below - low).min(high - above);
            if margin > 0.0 && best.is_none_or(|(b, _)| margin < b) {
                best = Some((margin, pin.name));
            }
        }
        let (margin, name) = best?;
        self.note(Property::AllowableNoiseV, vec![name.to_owned()], false);
        self.out.assumptions.insert(Assumption::NoiseFromThresholds);
        Some(margin)
    }

    fn edge_basis(&mut self, drivers: &[Endpoint<'_>]) -> Option<EdgeBasis> {
        let timed = drivers.iter().filter(|d| {
            let has = |p| d.values.number(p).is_some();
            has(Property::RiseTimeS) || has(Property::FallTimeS)
        });
        let mut bases = Vec::new();
        for pin in timed {
            bases.push(match pin.values.value(Property::EdgeTimeBasis) {
                Some(Value::EdgeBasis(basis)) => Some(*basis),
                _ => None,
            });
        }
        let first = *bases.first()?;
        if bases.contains(&None) {
            self.out.assumptions.insert(Assumption::UnknownEdgeBasis);
        }
        if bases.iter().any(|b| *b != first) {
            self.out.assumptions.insert(Assumption::MixedEdgeBasis);
            return None;
        }
        first
    }
}

fn estimated(values: &Resolved, property: Property) -> bool {
    use super::{Confidence, SourceKind};
    let chosen = values.values.get(&property).and_then(|c| c.value.as_ref());
    chosen.and_then(|v| v.meta.as_ref()).is_some_and(|m| {
        m.source_kind == Some(SourceKind::Estimate) || m.confidence == Some(Confidence::Low)
    })
}

/// What follows for a net from its own values, resolved for [`Target::Net`](super::Target::Net), and those of its pins.
///
/// The order of `pins` does not change a value. It is the order of the names in the result.
pub fn net_electrical(net: &Resolved, pins: &[Endpoint<'_>]) -> NetElectrical {
    let mut c = Collector {
        net,
        out: NetElectrical::default(),
    };
    let (mut drivers, mut receivers) = (Vec::new(), Vec::new());
    for pin in pins {
        let (drives, receives) = pin.sides(&mut c.out.assumptions);
        if drives {
            drivers.push(*pin);
        }
        if receives {
            receivers.push(*pin);
        }
    }
    let less: fn(f64, f64) -> bool = |a, b| a < b;
    let more: fn(f64, f64) -> bool = |a, b| a > b;
    let aggressor = Aggressor {
        voltage_swing_v: c.swing(&drivers),
        current_swing_a: c.extreme(Property::CurrentSwingA, &drivers, more),
        rise_time_s: c.extreme(Property::RiseTimeS, &drivers, less),
        fall_time_s: c.extreme(Property::FallTimeS, &drivers, less),
        edge_time_basis: c.edge_basis(&drivers),
        source_impedance_ohm: c.extreme(Property::SourceImpedanceOhm, &drivers, less),
        repetition_frequency_hz: c.extreme(Property::RepetitionFrequencyHz, &drivers, more),
        spectrum: c.bands(Property::Spectrum, &drivers),
    };
    let stated = c.extreme(Property::AllowableNoiseV, &receivers, less);
    let disputed = c.disputed(Property::AllowableNoiseV);
    let victim = Victim {
        load_impedance_ohm: c.extreme(Property::LoadImpedanceOhm, &receivers, more),
        input_capacitance_f: c.extreme(Property::InputCapacitanceF, &receivers, less),
        allowable_noise_v: match stated {
            None if !disputed => c.margin(&drivers, &receivers),
            stated => stated,
        },
        susceptibility_spectrum: c.bands(Property::SusceptibilitySpectrum, &receivers),
    };
    c.out.target_impedance_ohm = c.agreed(Property::TargetImpedanceOhm, pins);
    c.out.target_diff_impedance_ohm = c.agreed(Property::TargetDiffImpedanceOhm, pins);
    c.out.aggressiveness = c.extreme(Property::Aggressiveness, pins, more);
    c.out.susceptibility = c.extreme(Property::Susceptibility, pins, more);
    c.out.routing_priority = c.extreme(Property::RoutingPriority, pins, more);
    if drivers.len() > 1 {
        c.out.assumptions.insert(Assumption::SeveralDrivers);
    }
    if receivers.len() > 1 {
        c.out.assumptions.insert(Assumption::SeveralReceivers);
    }
    let names = |pins: &[Endpoint<'_>]| pins.iter().map(|p| p.name.to_owned()).collect();
    c.out.drivers = names(&drivers);
    c.out.receivers = names(&receivers);
    c.out.aggressor = aggressor;
    c.out.victim = victim;
    c.out
}
