//! Whether schematic and board connect the same pins.

use std::collections::{BTreeMap, HashMap};

use ecad_model::Severity;
use ecad_model::nets::is_unconnected;

use crate::{Check, PinRow, Project, check, codes, natural_cmp};

/// Pins that a message names. A net can have hundreds.
const NAMED: usize = 5;

/// The nets of the other side that the pins of a net are on, in the order of the pins, with the pins as indices into
/// [`Project::pins`].
type Sides<'a> = Vec<(&'a str, Vec<usize>)>;

/// The nets of one side whose pins are on several nets of the other.
fn broken<'a>(
    pins: &'a [PinRow],
    nets: impl Fn(&'a PinRow) -> (Option<&'a String>, Option<&'a String>),
) -> BTreeMap<&'a str, Sides<'a>> {
    let mut out: BTreeMap<&str, Sides<'_>> = BTreeMap::new();
    // Most nets agree. Index only the additional sides of a split or join,
    // so finding each pin's group never scans every side of a large net.
    let mut extra = HashMap::new();
    for (i, pin) in pins.iter().enumerate() {
        let (Some(net), Some(other)) = nets(pin) else {
            continue;
        };
        let sides = out.entry(net).or_default();
        match sides.first_mut() {
            None => sides.push((other, vec![i])),
            Some((first, pins)) if *first == other.as_str() => pins.push(i),
            Some(_) => {
                let side = extra.entry((net, other)).or_insert_with(|| {
                    sides.push((other, Vec::new()));
                    sides.len() - 1
                });
                sides[*side].1.push(i);
            }
        }
    }
    out.retain(|_, sides| sides.len() > 1);
    out
}

/// The pins that are not where most of the net is. When no net has the most, all of them are.
fn astray<'a>(sides: &Sides<'a>) -> Vec<(usize, &'a str)> {
    let most = sides.iter().map(|(_, pins)| pins.len()).max().unwrap_or(0);
    let mut largest = sides.iter().filter(|(_, pins)| pins.len() == most);
    let home = largest.next().filter(|_| largest.next().is_none());
    let home = home.map(|(name, _)| *name);
    let others = sides.iter().filter(|(name, _)| Some(*name) != home);
    others
        .flat_map(|(name, pins)| pins.iter().map(move |pin| (*pin, *name)))
        .collect()
}

impl Project {
    /// Checks that schematic and board agree on connectivity, in both directions: a
    /// schematic net whose pins sit on several board nets ([`codes::NET_SPLIT`]), and a board net whose pins belong
    /// to several schematic nets ([`codes::NET_JOINED`]). [`Check::pins`] are the pins that are not where most
    /// pins of the net are, and [`Check::designator`] is the part of the first of them.
    pub fn net_mismatches(&self) -> Vec<Check> {
        let mut out = Vec::new();
        for (net, sides) in broken(&self.pins, |p| {
            (p.schematic_net.as_ref(), p.board_net.as_ref())
        }) {
            // KiCad gives each pad of an unconnected pin a net of its own.
            if is_unconnected(net) && sides.iter().all(|(name, _)| is_unconnected(name)) {
                continue;
            }
            let names: Vec<&str> = sides.iter().map(|(name, _)| *name).collect();
            let text = format!(
                "Schematic net {net} is split on the board between {}.",
                names.join(", ")
            );
            out.push(self.mismatch(codes::NET_SPLIT, &text, net, &sides));
        }
        for (net, sides) in broken(&self.pins, |p| {
            (p.board_net.as_ref(), p.schematic_net.as_ref())
        }) {
            let names: Vec<&str> = sides.iter().map(|(name, _)| *name).collect();
            let text = format!("Board net {net} joins schematic nets {}.", names.join(", "));
            out.push(self.mismatch(codes::NET_JOINED, &text, net, &sides));
        }
        out
    }

    fn mismatch(&self, code: &str, text: &str, net: &str, sides: &Sides<'_>) -> Check {
        let row = |(i, other)| Some((i, self.pins.get(i)?, other));
        let mut pins: Vec<(usize, &PinRow, &str)> =
            astray(sides).into_iter().filter_map(row).collect();
        pins.sort_by(|a, b| natural_cmp(&a.1.designator, &b.1.designator).then(a.0.cmp(&b.0)));
        let named = pins.iter().take(NAMED);
        let mut named: Vec<String> = named
            .map(|(_, pin, other)| format!("{}.{} is on {other}", pin.designator, pin.number))
            .collect();
        if pins.len() > NAMED {
            named.push(format!("and {} more", pins.len() - NAMED));
        }
        let first = pins.first().map(|(_, pin, _)| pin.designator.as_str());
        let text = format!("{text} {}.", named.join(", "));
        let mut found = check(Severity::Warning, code, text, first);
        found.components = pins
            .iter()
            .filter_map(|(_, pin, _)| pin.component)
            .collect();
        found.components.dedup();
        found.pins = pins.iter().map(|(i, _, _)| *i).collect();
        let others = sides.iter().map(|(name, _)| *name);
        found.nets = std::iter::once(net)
            .chain(others)
            .map(str::to_owned)
            .collect();
        found
    }
}
