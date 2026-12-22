//! Changes planned for one version of a board, on another one.

use std::collections::{BTreeMap, BTreeSet, HashMap};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::check::violations;
use crate::snapshot::hashed;
use crate::{Change, ChangeError, ItemId, Snapshot, Violation, ViolationKind};

/// Why changes were left out.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum Reason {
    /// The change did not go with the board it was planned for, or its net is gone.
    Unusable {
        /// What is wrong.
        error: ChangeError,
    },
    /// The part was moved or turned meanwhile.
    PartMoved,
    /// The part was deleted or locked meanwhile.
    PartDeleted,
    /// A pad, track or via of the net was changed meanwhile, so that new copper may end nowhere.
    NetChanged,
    /// The net's copper was planned for another place of this part, which was left out.
    NeedsPart {
        /// The part.
        component: String,
    },
    /// Something is in the way.
    Blocked {
        /// The first place.
        violation: Violation,
        /// How many places there are.
        count: usize,
    },
}

/// Changes that were left out together.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Conflict {
    /// The changes, by their places in the list.
    pub changes: Vec<usize>,
    /// The net whose copper they are. A net is left out as a whole.
    pub net: Option<String>,
    /// The part they move.
    pub component: Option<String>,
    /// Why.
    pub reason: Reason,
}

/// What [`merge()`] found.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Merge {
    /// The changes that fit, for the current board and with its ids.
    pub changes: Vec<Change>,
    /// The changes that do not.
    pub conflicts: Vec<Conflict>,
    /// Changes with nothing left to do, by their places in the list: someone else made them.
    pub already: Vec<usize>,
    /// Distances under the rules that the plan had from the start. The board can allow them by a rule that is
    /// not in [`Rules`](crate::Rules).
    pub warnings: Vec<Violation>,
}

/// A group of changes that stand or fall together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Net(Option<String>),
    /// By index in the board it was planned for.
    Part(usize),
}

/// Finds the items of `base` again in `now`.
struct Finder<'a> {
    base: &'a Snapshot,
    now: &'a Snapshot,
    tracks: HashMap<u64, Vec<usize>>,
    vias: HashMap<u64, Vec<usize>>,
}

fn by_key(count: usize, key: impl Fn(usize) -> u64) -> HashMap<u64, Vec<usize>> {
    let mut out: HashMap<_, Vec<_>> = HashMap::new();
    for i in (0..count).rev() {
        out.entry(key(i)).or_default().push(i);
    }
    out
}

enum Found {
    At(ItemId),
    Gone,
    Changed,
}

impl<'a> Finder<'a> {
    fn new(base: &'a Snapshot, now: &'a Snapshot) -> Self {
        Self {
            base,
            now,
            tracks: by_key(now.board.tracks.len(), |i| now.track_key(i)),
            vias: by_key(now.board.vias.len(), |i| now.via_key(i)),
        }
    }

    /// The track or via of `base` with this id, as it is in `now`.
    fn copper(&mut self, id: &str, via: bool) -> Result<Found, ChangeError> {
        let (key, list, ids) = if via {
            let key = self.base.via_key(self.base.via(id)?);
            (key, &mut self.vias, &self.now.ids.vias)
        } else {
            let key = self.base.track_key(self.base.track(id)?);
            (key, &mut self.tracks, &self.now.ids.tracks)
        };
        let named = |i: usize| ids.get(i).cloned().flatten();
        let equal = list.entry(key).or_default();
        if self.now.ids.stable && self.base.ids.stable {
            let same = equal.iter().position(|&i| named(i).as_deref() == Some(id));
            return Ok(match same {
                Some(_) => Found::At(id.to_owned()),
                None if ids.iter().any(|i| i.as_deref() == Some(id)) => Found::Changed,
                None => Found::Gone,
            });
        }
        // Ids name places in a file: any item that is the same will do, and each only once.
        Ok(match equal.pop().and_then(named) {
            Some(id) => Found::At(id),
            None => Found::Gone,
        })
    }

    fn part(&self, id: &str) -> Result<(usize, Option<usize>), ChangeError> {
        Ok((self.base.component(id)?, self.now.component(id).ok()))
    }
}

/// The copper of each net, as a number for each item.
fn copper_of(s: &Snapshot, nets: &BTreeSet<Option<String>>) -> BTreeMap<Option<String>, Vec<u64>> {
    let mut out: BTreeMap<Option<String>, Vec<u64>> = BTreeMap::new();
    let b = &s.board;
    let mut add = |net: Option<usize>, key: &dyn Fn() -> u64| {
        let net = s.net(net).map(str::to_owned);
        // What has no net is not one thing.
        if net.is_some() && nets.contains(&net) {
            out.entry(net).or_default().push(key());
        }
    };
    for (i, pad) in b.pads.iter().enumerate() {
        add(pad.net, &|| s.pad_key(i));
    }
    for (i, track) in b.tracks.iter().enumerate() {
        add(track.net, &|| s.track_key(i));
    }
    for (i, via) in b.vias.iter().enumerate() {
        add(via.net, &|| hashed(&("via", s.via_key(i))));
    }
    for list in out.values_mut() {
        list.sort_unstable();
    }
    out
}

fn net_of(s: &Snapshot, change: &Change) -> Result<Group, ChangeError> {
    let name = |net| Group::Net(s.net(net).map(str::to_owned));
    Ok(match change {
        Change::AddTrack { net, .. } | Change::AddVia { net, .. } => Group::Net(net.clone()),
        Change::RemoveTrack { id } => name(s.board.tracks[s.track(id)?].net),
        Change::RemoveVia { id } => name(s.board.vias[s.via(id)?].net),
        Change::MoveComponent { id, .. } => Group::Part(s.component(id)?),
    })
}

/// The nets with a pad on a part.
fn nets_on(s: &Snapshot, part: usize) -> BTreeSet<Option<String>> {
    let pads = s.board.pads.iter().filter(|p| p.component == Some(part));
    pads.filter_map(|p| s.net(p.net))
        .map(|n| Some(n.to_owned()))
        .collect()
}

/// Puts `changes`, which were planned on `base`, on the board as it is `now`.
///
/// Where both sides changed the same thing, the board as it is now wins, and the change is a
/// [`Conflict`]. All new and removed copper of a net stays together. Copper that would touch another net is
/// always a conflict; a distance under the rules only when the plan did not have it already.
pub fn merge(base: &Snapshot, now: &Snapshot, changes: &[Change]) -> Merge {
    let mut out = Merge::default();
    let mut groups: BTreeMap<Group, Vec<usize>> = BTreeMap::new();
    let mut left_out: BTreeMap<Group, Reason> = BTreeMap::new();
    let mut usable = Vec::new();
    // The plan on its own board: is each change possible at all?
    for (i, change) in changes.iter().enumerate() {
        match base.fits(change).and_then(|()| net_of(base, change)) {
            Ok(group) => {
                groups.entry(group).or_default().push(i);
                usable.push(i);
            }
            Err(error) => out.conflicts.push(Conflict {
                changes: vec![i],
                net: None,
                component: None,
                reason: Reason::Unusable { error },
            }),
        }
    }

    // The same change on the board as it is now.
    let mut finder = Finder::new(base, now);
    let mut current: BTreeMap<usize, Change> = BTreeMap::new();
    for (group, members) in &groups {
        for &i in members {
            let change = &changes[i];
            let reason = match change {
                Change::AddTrack { .. } | Change::AddVia { .. } => match now.fits(change) {
                    Ok(()) => {
                        current.insert(i, change.clone());
                        None
                    }
                    Err(error) => Some(Reason::Unusable { error }),
                },
                Change::RemoveTrack { id } | Change::RemoveVia { id } => {
                    let via = matches!(change, Change::RemoveVia { .. });
                    match finder.copper(id, via) {
                        Ok(Found::At(id)) => {
                            let change = if via {
                                Change::RemoveVia { id }
                            } else {
                                Change::RemoveTrack { id }
                            };
                            current.insert(i, change);
                            None
                        }
                        Ok(Found::Gone) => {
                            out.already.push(i);
                            None
                        }
                        Ok(Found::Changed) => Some(Reason::NetChanged),
                        Err(error) => Some(Reason::Unusable { error }),
                    }
                }
                Change::MoveComponent {
                    id,
                    position,
                    rotation,
                } => match finder.part(id) {
                    Ok((_, None)) => Some(Reason::PartDeleted),
                    Ok((was, Some(is))) => {
                        let (was, is) = (&base.board.components[was], &now.board.components[is]);
                        let place = |c: &ecad_model::board::Component| (c.position, c.side);
                        let turned = |a: f64, b: f64| {
                            let by = ecad_model::geometry::normalize_degrees(a - b);
                            by.min(360.0 - by) > 0.001
                        };
                        // A file can round places to its own unit.
                        if is.position.distance(*position) < 10.0 && !turned(is.rotation, *rotation)
                        {
                            out.already.push(i);
                            None
                        } else if place(was) == place(is) && !turned(was.rotation, is.rotation) {
                            current.insert(i, change.clone());
                            None
                        } else {
                            Some(Reason::PartMoved)
                        }
                    }
                    Err(error) => Some(Reason::Unusable { error }),
                },
            };
            if let Some(reason) = reason {
                left_out.entry(group.clone()).or_insert(reason);
            }
        }
    }

    // Copper is planned for the pads and tracks of its net.
    let nets: BTreeSet<Option<String>> = groups
        .keys()
        .filter_map(|g| match g {
            Group::Net(net) => Some(net.clone()),
            Group::Part(_) => None,
        })
        .collect();
    let (before, after) = (copper_of(base, &nets), copper_of(now, &nets));
    for net in nets
        .iter()
        .filter(|net| before.get(*net) != after.get(*net))
    {
        let group = Group::Net(net.clone());
        left_out.entry(group).or_insert(Reason::NetChanged);
    }

    // What breaks a rule goes, and what depends on it, until all fits.
    let planned: Vec<Change> = usable.iter().map(|&i| changes[i].clone()).collect();
    let planned: BTreeSet<_> = match base.made(&planned) {
        Ok((after, made)) => violations(&after, &made)
            .into_iter()
            .map(|v| key(&v, usable[v.change]))
            .collect(),
        Err(_) => BTreeSet::new(),
    };
    let group_of: HashMap<usize, &Group> = groups
        .iter()
        .flat_map(|(group, members)| members.iter().map(move |i| (*i, group)))
        .collect();
    loop {
        let parts: Vec<usize> = left_out
            .keys()
            .filter_map(|g| match g {
                Group::Part(part) => Some(*part),
                Group::Net(_) => None,
            })
            .collect();
        for part in parts {
            for net in nets_on(base, part).intersection(&nets) {
                let component = base.board.components[part].designator.clone();
                left_out
                    .entry(Group::Net(net.clone()))
                    .or_insert(Reason::NeedsPart { component });
            }
        }
        let kept: Vec<usize> = current
            .keys()
            .copied()
            .filter(|i| !left_out.contains_key(group_of[i]))
            .collect();
        out.changes = kept.iter().map(|i| current[i].clone()).collect();
        let Ok((after, made)) = now.made(&out.changes) else {
            // Each change was tried on this board before.
            unreachable!("changes that fit one by one fit together");
        };
        out.warnings.clear();
        let mut blocked: BTreeMap<&Group, (Violation, usize)> = BTreeMap::new();
        for mut violation in violations(&after, &made) {
            violation.change = kept[violation.change];
            let known = planned.contains(&key(&violation, violation.change));
            if known && violation.kind != ViolationKind::Short {
                out.warnings.push(violation);
                continue;
            }
            let group = group_of[&violation.change];
            blocked
                .entry(group)
                .and_modify(|(_, count)| *count += 1)
                .or_insert((violation, 1));
        }
        if blocked.is_empty() {
            break;
        }
        for (group, (violation, count)) in blocked {
            left_out.insert(group.clone(), Reason::Blocked { violation, count });
        }
    }

    out.already.retain(|i| !left_out.contains_key(group_of[i]));
    out.already.sort_unstable();
    for (group, reason) in left_out {
        let (net, component) = match &group {
            Group::Net(net) => (net.clone(), None),
            Group::Part(part) => (None, Some(base.board.components[*part].designator.clone())),
        };
        out.conflicts.push(Conflict {
            changes: groups.remove(&group).unwrap_or_default(),
            net,
            component,
            reason,
        });
    }
    out
}

/// What makes two violations the same one in two versions of a board.
fn key(v: &Violation, change: usize) -> (ViolationKind, usize, String, Option<String>) {
    (v.kind, change, v.other.clone(), v.net.clone())
}
