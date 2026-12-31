//! What the ends of a net and its own annotations say about the whole net.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{
    Annotated, Band, Chosen, EdgeBasis, LOAD, Level, MAX_BANDS, Property, Resolved, Role, SOURCE,
    Value,
};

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
    /// A pin has no role; its type in the schematic tells whether it drives or receives.
    RoleFromPinType,
    /// A driver or receiver lacks a value that others state, or a derived extreme exceeds the numeric range.
    PartlyUnknown,
    /// The levels of the drivers leave a receiver no distance to its thresholds, so the noise budget is not known.
    NoNoiseMargin,
    /// There were too many bands. The nearest ones were taken together.
    BandsJoined,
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
    /// Properties that are not known since objects disagree. One pin with such a property is enough: its value could be the
    /// worst of the net.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub conflicts: BTreeSet<Property>,
}

impl NetElectrical {
    /// Whether nothing is known: no value and no conflict. Pins that drive or listen are no values.
    pub fn is_empty(&self) -> bool {
        // Requests from outside the model can supply values without their provenance.
        self.conflicts.is_empty()
            && self.aggressor == Aggressor::default()
            && self.victim == Victim::default()
            && self.target_impedance_ohm.is_none()
            && self.target_diff_impedance_ohm.is_none()
            && self.aggressiveness.is_none()
            && self.susceptibility.is_none()
            && self.routing_priority.is_none()
    }

    /// Whether every value is one that its property can have, for a net that comes from elsewhere.
    ///
    /// # Errors
    ///
    /// The first property that is wrong, and why.
    pub fn check(&self) -> Result<(), (Property, String)> {
        let (a, v) = (&self.aggressor, &self.victim);
        let numbers = [
            (Property::VoltageSwingV, a.voltage_swing_v),
            (Property::CurrentSwingA, a.current_swing_a),
            (Property::RiseTimeS, a.rise_time_s),
            (Property::FallTimeS, a.fall_time_s),
            (Property::SourceImpedanceOhm, a.source_impedance_ohm),
            (Property::RepetitionFrequencyHz, a.repetition_frequency_hz),
            (Property::LoadImpedanceOhm, v.load_impedance_ohm),
            (Property::InputCapacitanceF, v.input_capacitance_f),
            (Property::AllowableNoiseV, v.allowable_noise_v),
            (Property::TargetImpedanceOhm, self.target_impedance_ohm),
            (
                Property::TargetDiffImpedanceOhm,
                self.target_diff_impedance_ohm,
            ),
            (Property::Aggressiveness, self.aggressiveness),
            (Property::Susceptibility, self.susceptibility),
            (Property::RoutingPriority, self.routing_priority),
        ];
        for (property, number) in numbers {
            if let Some(value) = number {
                Value::Number(value)
                    .check(property)
                    .map_err(|why| (property, why))?;
            }
        }
        for (property, bands) in [
            (Property::Spectrum, &a.spectrum),
            (Property::SusceptibilitySpectrum, &v.susceptibility_spectrum),
        ] {
            if let Some(bands) = bands {
                super::value::check_bands(bands).map_err(|why| (property, why))?;
            }
        }
        Ok(())
    }
}

/// What a pin does on its net.
#[derive(Debug, Clone, Copy, Default)]
struct Side {
    drives: bool,
    receives: bool,
    /// Whether a role or the type of the pin says so, or that it does neither.
    known: bool,
}

/// What a pin says about one number.
enum Said {
    /// The number, whether it is a guess and what it rests on.
    Number(f64, bool, Option<Assumption>),
    /// Objects disagree about this property.
    Conflict(Property),
    /// The levels of the drivers are past the thresholds of the pin.
    NoMargin,
    Nothing,
}

impl Endpoint<'_> {
    /// Whether it drives and whether it receives. A role that is stated decides. Without one the type of the pin and the
    /// values of the pin itself tell, and those of its symbol when neither says anything.
    fn side(&self, assumptions: &mut BTreeSet<Assumption>) -> Side {
        let role = self.values.values.get(&Property::Role);
        let typed = role.is_some_and(|c| c.origins.iter().any(|o| o.level == Level::PinType));
        let role = match self.values.value(Property::Role) {
            Some(Value::Role(role)) => *role,
            _ => Role::Unknown,
        };
        let known = |drives, receives| Side {
            drives,
            receives,
            known: true,
        };
        let by_role = match role {
            Role::Driver => known(true, false),
            Role::Receiver => known(false, true),
            Role::Bidirectional => known(true, true),
            Role::Passive | Role::Power | Role::Ground => known(false, false),
            Role::Unknown => Side::default(),
        };
        if by_role.known && !typed {
            return by_role;
        }
        let states = |of: &[Property], level: fn(Level) -> bool| {
            let mut all = of.iter().filter_map(|p| self.values.values.get(p));
            // A spectrum on the net can replace the pin's bands without taking away its role.
            all.any(|c| {
                c.origins.iter().any(|o| level(o.level))
                    || c.replaced.iter().any(|(o, _)| level(o.level))
            })
        };
        let mut stated = (states(&SOURCE, Level::of_pin), states(&LOAD, Level::of_pin));
        if !by_role.known && stated == (false, false) {
            stated = (
                states(&SOURCE, Level::of_symbol),
                states(&LOAD, Level::of_symbol),
            );
        }
        if (stated.0 && !by_role.drives) || (stated.1 && !by_role.receives) {
            assumptions.insert(Assumption::RoleFromValues);
        }
        if by_role.drives || by_role.receives {
            assumptions.insert(Assumption::RoleFromPinType);
        }
        Side {
            drives: by_role.drives || stated.0,
            receives: by_role.receives || stated.1,
            known: by_role.known,
        }
    }

    /// Class defaults for a whole net are tried once, after its pins. A default for an endpoint, such as an
    /// edge time, belongs in the envelope of that pin.
    fn statement(&self, property: Property) -> Option<&Chosen> {
        let chosen = self.values.values.get(&property)?;
        let inherited = property.of_net()
            && chosen
                .origins
                .iter()
                .any(|o| o.level == Level::ClassDefault);
        (!inherited).then_some(chosen)
    }

    fn said(&self, property: Property) -> Said {
        match self.statement(property) {
            None => Said::Nothing,
            Some(Chosen { value: None, .. }) => Said::Conflict(property),
            Some(Chosen { value: Some(v), .. }) => match v.value.number() {
                Some(number) => Said::Number(number, guessed(v), None),
                None => Said::Nothing,
            },
        }
    }

    /// Two numbers at once: a conflict of either counts, and both have to be there.
    fn both(&self, low: Property, high: Property) -> Result<(f64, f64, bool), Said> {
        match (self.said(low), self.said(high)) {
            (Said::Number(low, a, _), Said::Number(high, b, _)) => Ok((low, high, a || b)),
            (Said::Conflict(p), _) | (_, Said::Conflict(p)) => Err(Said::Conflict(p)),
            _ => Err(Said::Nothing),
        }
    }

    /// Whether the value is one that the pin has from its part or itself, not from its net.
    fn own(&self, property: Property) -> bool {
        let chosen = self.values.values.get(&property);
        chosen.is_some_and(|c| {
            let mut levels = c.origins.iter().map(|o| o.level);
            levels.any(|level| level.of_pin() || level.of_symbol())
        })
    }
}

/// The voltage step of a driver: as stated, or from its levels.
fn step(pin: &Endpoint<'_>) -> Said {
    match pin.said(Property::VoltageSwingV) {
        Said::Nothing => {}
        stated => return stated,
    }
    match pin.both(Property::VoltageLowV, Property::VoltageHighV) {
        Ok((low, high, guess)) if high >= low => {
            Said::Number(high - low, guess, Some(Assumption::SwingFromLevels))
        }
        Ok(_) => Said::Nothing,
        Err(said) => said,
    }
}

/// The highest low level and the lowest high level of all drivers. `None` when one of them is not known.
fn worst_levels(drivers: &[Endpoint<'_>]) -> Option<(f64, f64, bool)> {
    let mut worst: Option<(f64, f64, bool)> = None;
    for pin in drivers {
        let (low, high, guess) = pin
            .both(Property::VoltageLowV, Property::VoltageHighV)
            .ok()?;
        worst = Some(worst.map_or((low, high, guess), |(l, h, g)| {
            (l.max(low), h.min(high), g || guess)
        }));
    }
    worst
}

/// The noise budget of a receiver: as stated, or how far the levels of the drivers stay from its thresholds.
fn budget(pin: &Endpoint<'_>, levels: Option<(f64, f64, bool)>) -> Said {
    match pin.said(Property::AllowableNoiseV) {
        Said::Nothing => {}
        stated => return stated,
    }
    let Some((low, high, guess)) = levels else {
        return Said::Nothing;
    };
    match pin.both(Property::ReceiverVilMaxV, Property::ReceiverVihMinV) {
        Ok((below, above, own_guess)) if below <= above => {
            let margin = (below - low).min(high - above);
            if margin > 0.0 {
                let why = Some(Assumption::NoiseFromThresholds);
                Said::Number(margin, guess || own_guess, why)
            } else {
                Said::NoMargin
            }
        }
        Ok(_) => Said::Nothing,
        Err(said) => said,
    }
}

/// Collects the values of a net and where they come from.
struct Collector<'a> {
    net: &'a Resolved,
    out: NetElectrical,
}

impl Collector<'_> {
    fn note<'a>(
        &mut self,
        property: Property,
        objects: impl IntoIterator<Item = &'a str>,
        guess: bool,
    ) {
        // Two drawn pins can have one name. Only the surviving names need owned strings.
        let objects = objects.into_iter();
        let single = objects.size_hint().1 == Some(1);
        let mut seen = BTreeSet::new();
        let objects = objects
            .filter(|o| single || seen.insert(*o))
            .map(str::to_owned)
            .collect();
        self.out.from.insert(property, objects);
        if guess {
            self.out.assumptions.insert(Assumption::Estimated);
        }
    }

    /// What the net itself states, or with `default` what holds for its class. `Err` when objects disagree.
    fn stated(&mut self, property: Property, default: bool) -> Result<Option<Value>, ()> {
        let level = if default {
            Level::ClassDefault
        } else {
            Level::Net
        };
        let chosen = self.net.values.get(&property);
        let Some(chosen) = chosen.filter(|c| c.origins.iter().any(|o| o.level == level)) else {
            return Ok(None);
        };
        let Some(annotated) = &chosen.value else {
            self.out.conflicts.insert(property);
            return Err(());
        };
        let objects = chosen.origins.iter().map(|o| o.object.as_str());
        let value = annotated.value.clone();
        self.note(property, objects, guessed(annotated));
        Ok(Some(value))
    }

    /// The value of a property: from the net, else `of_pins`, else the default of its class. `of_pins` answers `Err`
    /// after a conflict.
    fn choose(
        &mut self,
        property: Property,
        of_pins: impl FnOnce(&mut Self) -> Result<Option<Value>, ()>,
    ) -> Option<Value> {
        let mut found = self.stated(property, false);
        if found == Ok(None) {
            found = of_pins(self);
        }
        if found == Ok(None) {
            found = self.stated(property, true);
        }
        found.unwrap_or_default()
    }

    /// The number that `better` puts before those of all other pins.
    fn best(
        &mut self,
        property: Property,
        pins: &[Endpoint<'_>],
        better: fn(f64, f64) -> bool,
        said: impl Fn(&Endpoint<'_>) -> Said,
    ) -> Result<Option<Value>, ()> {
        let mut best: Option<f64> = None;
        let (mut from, mut guess, mut rests_on) = (Vec::new(), false, BTreeSet::new());
        let (mut missing, mut conflict, mut no_margin) = (false, false, false);
        for pin in pins {
            let (value, guessed, why) = match said(pin) {
                Said::Number(value, guessed, why) => (value, guessed, why),
                Said::Conflict(property) => {
                    self.out.conflicts.insert(property);
                    conflict = true;
                    continue;
                }
                Said::NoMargin => {
                    no_margin = true;
                    continue;
                }
                Said::Nothing => {
                    missing = true;
                    continue;
                }
            };
            if best.is_none_or(|b| better(value, b)) {
                (best, guess) = (Some(value), false);
                from.clear();
                rests_on.clear();
            }
            if best == Some(value) {
                from.push(pin.name);
                guess |= guessed;
                rests_on.extend(why);
            }
        }
        if no_margin {
            self.out.assumptions.insert(Assumption::NoNoiseMargin);
        }
        if conflict || no_margin {
            return Err(());
        }
        let Some(best) = best else {
            return Ok(None);
        };
        // Opposite finite levels can have an unrepresentable difference. A smaller step on another pin
        // would understate the worst case, and infinity would become null on export.
        if !best.is_finite() {
            self.out.assumptions.insert(Assumption::PartlyUnknown);
            return Err(());
        }
        if missing {
            rests_on.insert(Assumption::PartlyUnknown);
        }
        self.out.assumptions.append(&mut rests_on);
        self.note(property, from, guess);
        Ok(Some(Value::Number(best)))
    }

    fn extreme(
        &mut self,
        property: Property,
        pins: &[Endpoint<'_>],
        better: fn(f64, f64) -> bool,
    ) -> Option<f64> {
        let of_pins = |c: &mut Self| c.best(property, pins, better, |p| p.said(property));
        self.choose(property, of_pins)?.number()
    }

    /// The largest of the weights that pins state. A pin says nothing by not having one.
    fn weight<'a>(
        &mut self,
        property: Property,
        pins: impl Iterator<Item = (Endpoint<'a>, Side)>,
    ) -> Option<f64> {
        let pins: Vec<_> = pins.map(|(p, _)| p).filter(|p| p.own(property)).collect();
        self.extreme(property, &pins, |a, b| a > b)
    }

    /// The one impedance that all who state it agree on.
    fn agreed(&mut self, property: Property, pins: &[Endpoint<'_>]) -> Option<f64> {
        let pins: Vec<_> = pins.iter().copied().filter(|p| p.own(property)).collect();
        let of_pins = |c: &mut Self| {
            let smallest = c.best(property, &pins, |a, b| a < b, |p| p.said(property))?;
            let differs = |p: &Endpoint<'_>| p.values.value(property) != smallest.as_ref();
            if pins.iter().any(differs) {
                c.out.conflicts.insert(property);
                c.out.from.remove(&property);
                return Err(());
            }
            Ok(smallest)
        };
        self.choose(property, of_pins)?.number()
    }

    /// The bands of the net, or of all pins without repeats and in a fixed order.
    fn bands(&mut self, property: Property, pins: &[Endpoint<'_>]) -> Option<Vec<Band>> {
        let of_pins = |c: &mut Self| {
            let mut all: Option<Vec<Band>> = None;
            let (mut from, mut guess) = (Vec::new(), false);
            let (mut missing, mut conflict) = (false, false);
            for pin in pins {
                match pin.statement(property) {
                    Some(Chosen { value: None, .. }) => conflict = true,
                    Some(Chosen { value: Some(v), .. }) => {
                        if let Value::Spectrum(bands) = &v.value {
                            all.get_or_insert_default().extend(bands.iter().cloned());
                            from.push(pin.name);
                            guess |= guessed(v);
                        }
                    }
                    None => missing = true,
                }
            }
            if conflict {
                c.out.conflicts.insert(property);
                return Err(());
            }
            let Some(all) = all else {
                return Ok(None);
            };
            if missing {
                c.out.assumptions.insert(Assumption::PartlyUnknown);
            }
            c.note(property, from, guess);
            let mut all = distinct(all);
            if all.len() > MAX_BANDS {
                all = joined(all);
                c.out.assumptions.insert(Assumption::BandsJoined);
            }
            Ok(Some(Value::Spectrum(all)))
        };
        match self.choose(property, of_pins)? {
            Value::Spectrum(bands) => Some(bands),
            _ => None,
        }
    }

    fn edge_basis(&mut self, drivers: &[Endpoint<'_>]) -> Option<EdgeBasis> {
        let timed = drivers.iter().filter(|d| {
            let has = |p| d.values.number(p).is_some();
            has(Property::RiseTimeS) || has(Property::FallTimeS)
        });
        let bases: Vec<_> = timed
            .map(|pin| match pin.values.value(Property::EdgeTimeBasis) {
                Some(Value::EdgeBasis(basis)) => Some(*basis),
                _ => None,
            })
            .collect();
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

/// The bands in a fixed order, without those that say the same.
fn distinct(mut bands: Vec<Band>) -> Vec<Band> {
    bands.sort_by(|a, b| {
        let low = a.f_min_hz.total_cmp(&b.f_min_hz);
        let other = |band: &Band| {
            serde_json::to_string(&band.other)
                .expect("extra members have JSON values and string keys")
        };
        low.then(a.f_max_hz.total_cmp(&b.f_max_hz))
            .then(b.level().total_cmp(&a.level()))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| {
                if a.other.is_empty() && b.other.is_empty() {
                    std::cmp::Ordering::Equal
                } else {
                    other(a).cmp(&other(b))
                }
            })
            .then(a.level.is_some().cmp(&b.level.is_some()))
    });
    bands.dedup_by(|b, a| a.same(b));
    bands
}

/// At most [`MAX_BANDS`] bands that cover all of `bands`, which are in order. The widest gaps, as ratios of
/// frequencies, stay open. A band has the highest level of those it covers.
fn joined(bands: Vec<Band>) -> Vec<Band> {
    let mut reach = 0.0_f64;
    let mut gaps: Vec<(usize, f64)> = Vec::new();
    for (i, band) in bands.iter().enumerate() {
        if i > 0 && band.f_min_hz > reach {
            // A gap from DC has an infinite ratio. Positive sub-hertz frequencies keep their actual ratios.
            gaps.push((i, band.f_min_hz / reach));
        }
        reach = reach.max(band.f_max_hz);
    }
    gaps.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let starts: BTreeSet<usize> = gaps.iter().take(MAX_BANDS - 1).map(|(i, _)| *i).collect();
    let mut out: Vec<Band> = Vec::new();
    for (i, band) in bands.into_iter().enumerate() {
        match out.last_mut() {
            Some(last) if !starts.contains(&i) => {
                last.f_max_hz = last.f_max_hz.max(band.f_max_hz);
                last.level = Some(last.level().max(band.level()));
                if last.kind != band.kind {
                    last.kind = None;
                }
                last.other.clear();
            }
            _ => out.push(band),
        }
    }
    out
}

fn guessed(value: &Annotated) -> bool {
    use super::{Confidence, SourceKind};
    value.meta.as_ref().is_some_and(|m| {
        m.source_kind == Some(SourceKind::Estimate) || m.confidence == Some(Confidence::Low)
    })
}

/// What follows for a net from its own values, resolved for [`Target::Net`](super::Target::Net), and those of its pins.
/// What the net states stands in place of its pins, and the default of its class counts where neither says anything.
///
/// The order of `pins` does not change a value. It is the order of the names in the result.
pub fn net_electrical(net: &Resolved, pins: &[Endpoint<'_>]) -> NetElectrical {
    let mut c = Collector {
        net,
        out: NetElectrical::default(),
    };
    let sides: Vec<_> = pins
        .iter()
        .map(|pin| (*pin, pin.side(&mut c.out.assumptions)))
        .collect();
    let of = |on: fn(&Side) -> bool| -> Vec<Endpoint<'_>> {
        let there = sides.iter().filter(|(_, side)| on(side));
        there.map(|(pin, _)| *pin).collect()
    };
    let (drivers, receivers) = (of(|s| s.drives), of(|s| s.receives));
    let less: fn(f64, f64) -> bool = |a, b| a < b;
    let more: fn(f64, f64) -> bool = |a, b| a > b;
    let swing = |c: &mut Collector<'_>| c.best(Property::VoltageSwingV, &drivers, more, step);
    let aggressor = Aggressor {
        voltage_swing_v: c
            .choose(Property::VoltageSwingV, swing)
            .and_then(|v| v.number()),
        current_swing_a: c.extreme(Property::CurrentSwingA, &drivers, more),
        rise_time_s: c.extreme(Property::RiseTimeS, &drivers, less),
        fall_time_s: c.extreme(Property::FallTimeS, &drivers, less),
        edge_time_basis: c.edge_basis(&drivers),
        source_impedance_ohm: c.extreme(Property::SourceImpedanceOhm, &drivers, less),
        repetition_frequency_hz: c.extreme(Property::RepetitionFrequencyHz, &drivers, more),
        spectrum: c.bands(Property::Spectrum, &drivers),
    };
    let levels = worst_levels(&drivers);
    let noise = |c: &mut Collector<'_>| {
        c.best(Property::AllowableNoiseV, &receivers, less, |p| {
            budget(p, levels)
        })
    };
    let victim = Victim {
        load_impedance_ohm: c.extreme(Property::LoadImpedanceOhm, &receivers, more),
        input_capacitance_f: c.extreme(Property::InputCapacitanceF, &receivers, less),
        allowable_noise_v: c
            .choose(Property::AllowableNoiseV, noise)
            .and_then(|v| v.number()),
        susceptibility_spectrum: c.bands(Property::SusceptibilitySpectrum, &receivers),
    };
    c.out.target_impedance_ohm = c.agreed(Property::TargetImpedanceOhm, pins);
    c.out.target_diff_impedance_ohm = c.agreed(Property::TargetDiffImpedanceOhm, pins);
    // The weight of a part as a source says nothing about the nets that it only listens to.
    let stated = |p: &Endpoint<'_>, property: Property| {
        let chosen = p.values.values.get(&property);
        chosen.is_some_and(|c| c.origins.iter().any(|o| o.level.of_pin()))
    };
    let all = || sides.iter().copied();
    let property = Property::Aggressiveness;
    let pins_of = all().filter(|(p, s)| s.drives || !s.known || stated(p, property));
    c.out.aggressiveness = c.weight(property, pins_of);
    let property = Property::Susceptibility;
    let pins_of = all().filter(|(p, s)| s.receives || !s.known || stated(p, property));
    c.out.susceptibility = c.weight(property, pins_of);
    c.out.routing_priority = c.weight(Property::RoutingPriority, all());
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
