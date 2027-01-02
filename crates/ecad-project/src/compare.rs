//! What differs between two designs: their parts and what these are connected to.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ecad_model::Design;
use ecad_model::geometry::degrees_apart;
use ecad_model::nets::is_unconnected;

#[cfg(feature = "serde")]
use serde::Serialize;

use crate::{ComponentRow, NetRow, Project, annotated, by_pin, footprint_name, natural_cmp};

/// A property of a part that [`compare`] or [`compare_designs`] looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
#[non_exhaustive]
pub enum ChangedField {
    /// [`ComponentRow::value`].
    Value,
    /// [`ComponentRow::footprint`] or, when both designs have a board, [`ComponentRow::board_footprint`], without the
    /// library.
    Footprint,
    /// [`ComponentRow::part_number`].
    PartNumber,
    /// Whether the part is fitted ([`ComponentRow::dnp`]).
    Fitted,
    /// The place, angle or side of the part on the board. Only [`compare_designs`] sees the boards.
    Moved,
}

impl ChangedField {
    /// The name in the JSON form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Value => "value",
            Self::Footprint => "footprint",
            Self::PartNumber => "part-number",
            Self::Fitted => "fitted",
            Self::Moved => "moved",
        }
    }
}

/// A part of one design beside the same part of the other.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct PartChange {
    /// Designator, the same on both sides.
    pub designator: String,
    /// Index into the first project's components, or `None` when only the second has the part.
    pub left: Option<usize>,
    /// Index into the second project's components, or `None` when only the first has the part.
    pub right: Option<usize>,
    /// What differs. Empty for equal parts and for a part of one side.
    pub fields: Vec<ChangedField>,
}

/// What is compared, in the order of [`ChangedField`].
type Fields<'a> = (&'a str, &'a str, Option<&'a str>, bool);

fn fields(c: &ComponentRow) -> Fields<'_> {
    (
        &c.value,
        footprint_name(&c.footprint),
        c.part_number(),
        c.dnp,
    )
}

fn changed(left: &ComponentRow, right: &ComponentRow) -> Vec<ChangedField> {
    let (a, b) = (fields(left), fields(right));
    let placed = left
        .board_footprint
        .as_deref()
        .zip(right.board_footprint.as_deref());
    let other_placed = placed.is_some_and(|(a, b)| footprint_name(a) != footprint_name(b));
    [
        (ChangedField::Value, a.0 != b.0),
        (ChangedField::Footprint, a.1 != b.1 || other_placed),
        (ChangedField::PartNumber, a.2 != b.2),
        (ChangedField::Fitted, a.3 != b.3),
    ]
    .into_iter()
    .filter_map(|(field, differs)| differs.then_some(field))
    .collect()
}

/// Puts the parts of two designs side by side by designator, in natural order. Equal parts are listed too.
///
/// When several parts share a designator, equal ones go together first, so that another order or a missing part does
/// not look like changes. The rest go together in order.
///
/// Places on the board and connections are not looked at: [`compare_designs`] does that.
pub fn compare(left: &Project, right: &Project) -> Vec<PartChange> {
    compare_matching(left, right, &|_| true)
}

/// Like [`compare`], restricted to designators accepted by `include`.
/// The indices still refer to the full projects. Each spelling is paired separately.
pub fn compare_matching(
    left: &Project,
    right: &Project,
    include: &dyn Fn(&str) -> bool,
) -> Vec<PartChange> {
    type Part<'a> = (usize, &'a ComponentRow);
    let mut by_designator: BTreeMap<&str, [Vec<Part<'_>>; 2]> = BTreeMap::new();
    for (side, project) in [left, right].into_iter().enumerate() {
        for (i, row) in project.components.iter().enumerate() {
            if include(&row.designator) {
                by_designator.entry(&row.designator).or_default()[side].push((i, row));
            }
        }
    }
    let mut out = Vec::with_capacity(by_designator.len());
    for (designator, [lefts, rights]) in by_designator {
        let mut push = |l: Option<Part<'_>>, r: Option<Part<'_>>| {
            out.push(PartChange {
                designator: designator.to_owned(),
                left: l.map(|(i, _)| i),
                right: r.map(|(i, _)| i),
                fields: match (l, r) {
                    (Some((_, l)), Some((_, r))) => changed(l, r),
                    _ => Vec::new(),
                },
            });
        };
        // Only a repeated designator can have more than one possible pairing.
        if lefts.len() <= 1 && rights.len() <= 1 {
            push(lefts.first().copied(), rights.first().copied());
            continue;
        }
        // The places in `rights` of each kind of part, the first one last.
        let mut equal: BTreeMap<Fields<'_>, Vec<usize>> = BTreeMap::new();
        for (i, (_, row)) in rights.iter().enumerate().rev() {
            equal.entry(fields(row)).or_default().push(i);
        }
        let mut free: Vec<_> = rights.into_iter().map(Some).collect();
        let found: Vec<_> = lefts
            .iter()
            .map(|(_, row)| {
                let i = equal.get_mut(&fields(row)).and_then(Vec::pop)?;
                free.get_mut(i).and_then(Option::take)
            })
            .collect();
        let mut rest = free.into_iter().flatten();
        for (l, r) in lefts.into_iter().zip(found) {
            push(Some(l), r.or_else(|| rest.next()));
        }
        for r in rest {
            push(None, Some(r));
        }
    }
    out.sort_by(|a, b| natural_cmp(&a.designator, &b.designator));
    out
}

/// What differs between two designs, see [`compare_designs`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[non_exhaustive]
pub struct DesignChanges {
    /// The parts as [`compare`] lists them, equal ones too, with [`ChangedField::Moved`].
    pub parts: Vec<PartChange>,
    /// The nets that differ, in natural order.
    pub nets: Vec<NetChange>,
}

/// A net that has another name or other pins in the second design.
///
/// Only pins of parts that both designs have are listed. A part that is new or gone is a [`PartChange`], and says itself
/// that its pins are.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[non_exhaustive]
pub struct NetChange {
    /// Its name in the first design, or `None` when only the second has the net.
    pub left: Option<String>,
    /// Its name in the second design, or `None` when only the first has the net.
    pub right: Option<String>,
    /// The pins that are on it no more, as designator and number.
    pub removed: Vec<(String, String)>,
    /// The pins that came to it.
    pub added: Vec<(String, String)>,
}

impl NetChange {
    /// The name in the first design, else that in the second.
    fn name(&self) -> &str {
        let name = self.left.as_deref().or(self.right.as_deref());
        name.unwrap_or_default()
    }
}

/// Compares two designs with their analyses, such as two revisions of one: parts by designator, and nets by their pins,
/// so that a new name is one change of one net.
///
/// Nets are those of [`Project::net_rows`]. A net without a name of its own is called after one of its pins, so another
/// name of that kind is no change. Parts whose designator names no one part (`R?`) have no comparable pins.
pub fn compare_designs(left: (&Design, &Project), right: (&Design, &Project)) -> DesignChanges {
    let mut parts = compare(left.1, right.1);
    let placed = |(design, project): (&Design, &Project), row: Option<usize>| {
        let place = project.components.get(row?)?.board?;
        let part = design.board.as_ref()?.components.get(place)?;
        Some((part.position, part.rotation, part.side))
    };
    for part in &mut parts {
        if let (Some(a), Some(b)) = (placed(left, part.left), placed(right, part.right))
            && moved(a, b)
        {
            part.fields.push(ChangedField::Moved);
        }
    }
    DesignChanges {
        parts,
        nets: net_changes(left.1, right.1),
    }
}

type Place = (ecad_model::Point, f64, ecad_model::Side);

/// Whether two places differ by more than what a file can round.
fn moved(a: Place, b: Place) -> bool {
    a.2 != b.2 || a.0.distance(b.0) >= 10.0 || degrees_apart(a.1, b.1) > 0.001
}

type Pin<'a> = (&'a str, &'a str);

/// A net to compare.
struct Net<'a> {
    name: &'a str,
    /// Whether the tool made the name up from a pin.
    generated: bool,
    pins: BTreeSet<Pin<'a>>,
}

/// Whether nobody gave a net its name. A board does not say so: there the form tells, which names a pin of the net.
fn generated(row: &NetRow, named: &HashMap<&str, bool>) -> bool {
    if let Some(name) = &row.schematic_name {
        return !named.get(name.as_str()).copied().unwrap_or(false);
    }
    let altium = |pin: &(String, String)| row.name == format!("Net{}_{}", pin.0, pin.1);
    row.name.starts_with("Net-(") || row.pins.iter().any(altium)
}

/// The nets with their pins on parts that both designs have, without those of a single unconnected pin.
fn nets_of<'a>(project: &Project, rows: &'a [NetRow], shared: &HashSet<&str>) -> Vec<Net<'a>> {
    let named = project.nets.iter().map(|n| (n.name.as_str(), n.named));
    let named: HashMap<&str, bool> = named.collect();
    let wired = rows.iter().filter(|row| {
        let isolated = |name: &String| !named.contains_key(name.as_str());
        !row.schematic_name.as_ref().is_some_and(isolated) && !is_unconnected(&row.name)
    });
    wired
        .map(|row| {
            let pins = row
                .pins
                .iter()
                .map(|(part, pin)| (part.as_str(), pin.as_str()));
            Net {
                name: &row.name,
                generated: generated(row, &named),
                pins: pins.filter(|(part, _)| shared.contains(part)).collect(),
            }
        })
        .collect()
}

/// The designators that name one part, of those with pins.
fn parts_with_pins(project: &Project) -> HashSet<&str> {
    let parts = project.pins.iter().map(|p| p.designator.as_str());
    parts.filter(|d| annotated(d)).collect()
}

fn net_changes(left: &Project, right: &Project) -> Vec<NetChange> {
    let shared = &parts_with_pins(left) & &parts_with_pins(right);
    let (left_rows, right_rows) = (left.net_rows(), right.net_rows());
    let lefts = nets_of(left, &left_rows, &shared);
    let rights = nets_of(right, &right_rows, &shared);

    // Nets with the most pins in common belong together, and of these the ones with one name first.
    let mut on_right: HashMap<Pin<'_>, Vec<usize>> = HashMap::new();
    for (r, net) in rights.iter().enumerate() {
        for pin in &net.pins {
            on_right.entry(*pin).or_default().push(r);
        }
    }
    let mut pairs = Vec::new();
    for (l, net) in lefts.iter().enumerate() {
        let mut common: BTreeMap<usize, usize> = BTreeMap::new();
        for r in net
            .pins
            .iter()
            .filter_map(|pin| on_right.get(pin))
            .flatten()
        {
            *common.entry(*r).or_default() += 1;
        }
        pairs.extend(common.into_iter().map(|(r, count)| {
            let same_name = rights.get(r).is_some_and(|other| other.name == net.name);
            (Reverse(count), !same_name, l, r)
        }));
    }
    pairs.sort_unstable();
    let by_name: HashMap<&str, usize> = (rights.iter().enumerate())
        .map(|(r, net)| (net.name, r))
        .collect();
    let same_name = lefts.iter().enumerate();
    let same_name = same_name.filter_map(|(l, net)| Some((l, *by_name.get(net.name)?)));
    let mut of_left: BTreeMap<usize, usize> = BTreeMap::new();
    let mut taken = HashSet::new();
    for (l, r) in pairs
        .into_iter()
        .map(|(_, _, l, r)| (l, r))
        .chain(same_name)
    {
        if !of_left.contains_key(&l) && taken.insert(r) {
            of_left.insert(l, r);
        }
    }

    let of_lefts = lefts.iter().enumerate();
    let of_lefts =
        of_lefts.map(|(l, net)| (Some(net), of_left.get(&l).and_then(|r| rights.get(*r))));
    let new = rights
        .iter()
        .enumerate()
        .filter(|(r, _)| !taken.contains(r));
    let all = of_lefts.chain(new.map(|(_, net)| (None, Some(net))));
    let mut out: Vec<NetChange> = all.filter_map(|(l, r)| net_change(l, r)).collect();
    out.sort_by(|a, b| natural_cmp(a.name(), b.name()));
    out
}

fn net_change(left: Option<&Net<'_>>, right: Option<&Net<'_>>) -> Option<NetChange> {
    let only = |a: Option<&Net<'_>>, b: Option<&Net<'_>>| -> Vec<(String, String)> {
        let other = |pin: &&Pin<'_>| b.is_some_and(|b| b.pins.contains(*pin));
        let own = a.into_iter().flat_map(|a| &a.pins);
        let own = own.filter(|pin| !other(pin));
        let mut own: Vec<_> = own
            .map(|(part, pin)| ((*part).to_owned(), (*pin).to_owned()))
            .collect();
        own.sort_by(by_pin);
        own
    };
    let (removed, added) = (only(left, right), only(right, left));
    let nameless = |net: Option<&Net<'_>>| net.is_none_or(|net| net.generated);
    let names = [left, right].map(|net| net.map(|net| net.name));
    let same_name = names[0] == names[1] || nameless(left) && nameless(right);
    let [left, right] = names.map(|name| name.map(str::to_owned));
    (!removed.is_empty() || !added.is_empty() || !same_name).then_some(NetChange {
        left,
        right,
        removed,
        added,
    })
}
