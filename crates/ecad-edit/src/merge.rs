//! Changes planned for one version of a board, on another one.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::change::Lookup;
use crate::check::{Found, violations};
use crate::snapshot::hashed;
use crate::{Change, ChangeError, ItemId, Snapshot, Violation, ViolationKind};

/// Why changes were left out.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Reason {
    /// The change did not go with the board it was planned for, or does not go with the board as it is now.
    Unusable {
        /// What is wrong.
        error: ChangeError,
    },
    /// The target cannot make it, see [`Target::unsupported`](crate::Target::unsupported).
    Unsupported {
        /// The target's reason.
        why: String,
    },
    /// The part was moved or turned meanwhile.
    PartMoved,
    /// The part was deleted or locked meanwhile.
    PartDeleted,
    /// A pad, track or via of the net was changed meanwhile, so that new copper may end nowhere.
    NetChanged,
    /// The net's copper was planned for another place of this part, which was left out.
    NeedsPart {
        /// The part's designator.
        component: String,
        /// The part's id, since parts can share a designator or have none.
        component_id: ItemId,
    },
    /// Nothing is wrong with this net, but it goes with another one that was left out. See
    /// [`Options::bonded`](crate::Options::bonded).
    NeedsNet {
        /// The other net.
        net: String,
    },
    /// Something is in the way.
    Blocked {
        /// Every place, at least one, in the order of the changes.
        violations: Vec<Violation>,
    },
}

impl std::fmt::Display for Reason {
    /// One clause for the user, such as `the part was moved or turned meanwhile`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unusable { error } => error.fmt(f),
            Self::Unsupported { why } => f.write_str(why),
            Self::PartMoved => f.write_str("the part was moved or turned meanwhile"),
            Self::PartDeleted => f.write_str("the part was deleted or locked meanwhile"),
            Self::NetChanged => f.write_str("a pad, track or via of the net was changed meanwhile"),
            Self::NeedsPart {
                component,
                component_id,
            } => {
                let part = if component.is_empty() {
                    component_id
                } else {
                    component
                };
                write!(
                    f,
                    "it was planned for the new place of {part}, which was left out"
                )
            }
            Self::NeedsNet { net } => {
                write!(f, "it goes together with {net}, which was left out")
            }
            Self::Blocked { .. } => f.write_str("something is in the way"),
        }
    }
}

/// Changes that were left out together.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Conflict {
    /// The changes, by their places in the list.
    pub changes: Vec<usize>,
    /// The net whose copper they are. A net is left out as a whole.
    pub net: Option<String>,
    /// The designator of the part they move.
    pub component: Option<String>,
    /// The id of that part, since parts can share a designator or have none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub component_id: Option<ItemId>,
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
    /// Changes with nothing left to do, by their places in the list: someone else made them, or another change in the
    /// list does.
    pub already: Vec<usize>,
    /// Distances under the rules that the plan had from the start. The board can allow them by a rule that is
    /// not in [`Rules`](crate::Rules).
    pub warnings: Vec<Violation>,
    /// Parts that move while the copper planned for one of their nets stays out.
    pub detached: Vec<Detached>,
}

/// A part that moves away from the copper of a net, which can be open now: its changes are a [`Conflict`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Detached {
    /// The part's designator.
    pub component: String,
    /// The part's id, since parts can share a designator or have none.
    pub component_id: ItemId,
    /// The net.
    pub net: String,
}

/// The parts that `changes` move and that have a pad on a net in conflict.
pub(crate) fn detached(on: &Snapshot, changes: &[Change], conflicts: &[Conflict]) -> Vec<Detached> {
    let nets: BTreeSet<&str> = conflicts.iter().filter_map(|c| c.net.as_deref()).collect();
    let lookup = Lookup::new(on);
    let moved = changes.iter().filter_map(|change| match change {
        Change::MoveComponent { id, .. } => Some((lookup.component(id).ok()?, id)),
        _ => None,
    });
    let moved: HashMap<usize, &ItemId> = moved.collect();
    let pads = on.board.pads.iter().filter_map(|pad| {
        let part = pad.component?;
        let id = moved.get(&part)?;
        let net = on.net(pad.net).filter(|net| nets.contains(net))?;
        Some(Detached {
            component: on.board.components[part].designator.clone(),
            component_id: (*id).clone(),
            net: net.to_owned(),
        })
    });
    pads.collect::<BTreeSet<_>>().into_iter().collect()
}

/// Who made something: a net or a part by its id. `None` for copper without a net.
pub(crate) type Owner = Option<(&'static str, String)>;

fn owner(change: &Change, on: &Snapshot, lookup: &Lookup<'_>) -> Owner {
    let net = |net: Option<&str>| Some(("net", net?.to_owned()));
    let board = &on.board;
    match change {
        Change::AddTrack { net: name, .. } | Change::AddVia { net: name, .. } => {
            net(name.as_deref())
        }
        Change::RemoveTrack { id } => net(on.net(board.tracks[lookup.track(id).ok()?].net)),
        Change::RemoveVia { id } => net(on.net(board.vias[lookup.via(id).ok()?].net)),
        Change::MoveComponent { id, .. } => Some(("part", id.clone())),
    }
}

/// The owners of changes.
pub(crate) fn owners(changes: &[Change], on: &Snapshot) -> Vec<Owner> {
    let lookup = Lookup::new(on);
    let owners = changes.iter().map(|change| owner(change, on, &lookup));
    owners.collect()
}

/// The distances under the rules that a plan has on the board it was made for. The board can have a rule
/// that allows them.
#[derive(Default)]
pub(crate) struct Allowed(HashMap<(ViolationKind, Owner, u64), i64>);

impl Allowed {
    pub(crate) fn of(base: &Snapshot, changes: &[Change]) -> Self {
        let lookup = Lookup::new(base);
        let usable = changes.iter().filter(|c| lookup.fits(c).is_ok());
        let usable: Vec<Change> = usable.cloned().collect();
        let mut out = Self::default();
        let Ok(after) = base.made(&usable) else {
            return out;
        };
        for Found {
            violation,
            identity,
        } in violations(base, &after)
        {
            let owner = owner(&usable[violation.change], base, &lookup);
            let gap = out.0.entry((violation.kind, owner, identity));
            let gap = gap.or_insert(violation.gap);
            *gap = violation.gap.min(*gap);
        }
        out
    }

    /// Whether the plan had this one already, and was no farther away.
    fn has(&self, found: &Found, owner: Owner) -> bool {
        let Found {
            violation,
            identity,
        } = found;
        let planned = self.0.get(&(violation.kind, owner, *identity));
        violation.kind != ViolationKind::Short
            && planned.is_some_and(|gap| violation.gap + 10 >= *gap)
    }
}

/// A group of changes that stand or fall together.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Net(String),
    /// By index in the board it was planned for.
    Part(usize),
    /// What has no net is not one thing: a change by its place in the list.
    Alone(usize),
}

/// Finds the items of `base` again in `now`.
struct Finder<'a> {
    base: &'a Snapshot,
    now: &'a Snapshot,
    of_base: &'a Lookup<'a>,
    of_now: &'a Lookup<'a>,
    tracks: HashMap<u64, Vec<usize>>,
    vias: HashMap<u64, Vec<usize>>,
    /// Where tracks and vias are, whatever their size and net.
    places: HashMap<u64, HashSet<u64>>,
}

/// The first of equal items is the last in its list.
fn by_key(items: &[usize], key: impl Fn(usize) -> u64) -> HashMap<u64, Vec<usize>> {
    let mut out: HashMap<_, Vec<_>> = HashMap::new();
    for &i in items.iter().rev() {
        out.entry(key(i)).or_default().push(i);
    }
    out
}

enum Match {
    At(ItemId),
    Gone,
    Changed,
}

fn track_place(s: &Snapshot, index: usize) -> u64 {
    let track = &s.board.tracks[index];
    hashed(&(track.layer, &track.shape))
}

fn via_place(s: &Snapshot, index: usize) -> u64 {
    hashed(&("via", s.board.vias[index].position))
}

impl<'a> Finder<'a> {
    fn new(
        (base, of_base): (&'a Snapshot, &'a Lookup<'a>),
        (now, of_now): (&'a Snapshot, &'a Lookup<'a>),
    ) -> Self {
        // With ids that stay, what has the id of an item of the base is that item, and no other one that
        // came back under a new id.
        let stable = now.ids.stable && base.ids.stable;
        let free = |ids: &[Option<ItemId>], known: &dyn Fn(&str) -> bool, count: usize| {
            let id = |i: usize| ids.get(i).and_then(Option::as_deref);
            let mut free: Vec<usize> = (0..count)
                .filter(|&i| !stable || id(i).is_none_or(|id| !known(id)))
                .collect();
            // What can be removed is taken before an equal one that is locked.
            if stable {
                free.sort_by_key(|&i| id(i).is_none());
            }
            free
        };
        let known = |found: Result<usize, ChangeError>| {
            !matches!(found, Err(ChangeError::UnknownItem { .. }))
        };
        let tracks = free(
            &now.ids.tracks,
            &|id| known(of_base.track(id)),
            now.board.tracks.len(),
        );
        let vias = free(
            &now.ids.vias,
            &|id| known(of_base.via(id)),
            now.board.vias.len(),
        );
        let mut places: HashMap<_, HashSet<_>> = HashMap::new();
        for &i in &tracks {
            let same = places.entry(track_place(now, i)).or_default();
            same.insert(now.track_key(i));
        }
        for &i in &vias {
            let same = places.entry(via_place(now, i)).or_default();
            same.insert(now.via_key(i));
        }
        Self {
            base,
            now,
            of_base,
            of_now,
            tracks: by_key(&tracks, |i| now.track_key(i)),
            vias: by_key(&vias, |i| now.via_key(i)),
            places,
        }
    }

    /// The track or via of `base` with this id, as it is in `now`.
    fn copper(&mut self, id: &str, via: bool) -> Result<Match, ChangeError> {
        let (base, now) = (self.base, self.now);
        let (key, place) = if via {
            let index = self.of_base.via(id)?;
            (base.via_key(index), via_place(base, index))
        } else {
            let index = self.of_base.track(id)?;
            (base.track_key(index), track_place(base, index))
        };
        if now.ids.stable && base.ids.stable {
            let there = if via {
                self.of_now.via(id).map(|i| now.via_key(i))
            } else {
                self.of_now.track(id).map(|i| now.track_key(i))
            };
            match there {
                Ok(now) if now == key => return Ok(Match::At(id.to_owned())),
                Ok(_) => return Ok(Match::Changed),
                // It can be back under another id, after an undo or a burst that was taken back.
                Err(ChangeError::UnknownItem { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        // Ids name places in a file, or are not known here: any item that is the same will do, and each only
        // once.
        let (list, ids) = if via {
            (&mut self.vias, &now.ids.vias)
        } else {
            (&mut self.tracks, &now.ids.tracks)
        };
        if let Some(index) = list.get_mut(&key).and_then(Vec::pop) {
            let id = ids.get(index).cloned().flatten();
            // What is there and has no id is locked by now.
            return Ok(id.map_or(Match::Changed, Match::At));
        }
        let others = self.places.get(&place);
        let changed = others.is_some_and(|keys| keys.iter().any(|k| *k != key));
        Ok(if changed { Match::Changed } else { Match::Gone })
    }
}

/// The copper of each net, as a number for each item.
fn copper_of(s: &Snapshot, nets: &BTreeSet<String>) -> BTreeMap<String, Vec<u64>> {
    let mut out: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let b = &s.board;
    let mut add = |net: Option<usize>, key: &dyn Fn() -> u64| {
        if let Some(net) = s.net(net).filter(|net| nets.contains(*net)) {
            out.entry(net.to_owned()).or_default().push(key());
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

/// The nets with a pad on each part.
fn nets_by_part(s: &Snapshot) -> HashMap<usize, BTreeSet<&str>> {
    let mut out: HashMap<usize, BTreeSet<&str>> = HashMap::new();
    for pad in &s.board.pads {
        if let (Some(part), Some(net)) = (pad.component, s.net(pad.net)) {
            out.entry(part).or_default().insert(net);
        }
    }
    out
}

/// The changes that another one in the list makes needless: all moves of a part but the last, and all removals of
/// an item but the first.
fn repeated(changes: &[Change]) -> HashSet<usize> {
    let mut seen = HashSet::new();
    let later_moves = (0..changes.len()).rev().filter(|&i| match &changes[i] {
        Change::MoveComponent { id, .. } => !seen.insert(id),
        _ => false,
    });
    let mut out: HashSet<usize> = later_moves.collect();
    let mut seen = HashSet::new();
    out.extend((0..changes.len()).filter(|&i| match &changes[i] {
        Change::RemoveTrack { id } => !seen.insert((false, id)),
        Change::RemoveVia { id } => !seen.insert((true, id)),
        _ => false,
    }));
    out
}

/// What became of a change on the board as it is now.
enum Fate {
    Kept(Change),
    Already,
    Out(Reason),
}

fn fate(change: &Change, finder: &mut Finder<'_>) -> Fate {
    match change {
        Change::AddTrack { .. } | Change::AddVia { .. } => match finder.of_now.fits(change) {
            Ok(()) => Fate::Kept(change.clone()),
            Err(error) => Fate::Out(Reason::Unusable { error }),
        },
        Change::RemoveTrack { id } | Change::RemoveVia { id } => {
            let via = matches!(change, Change::RemoveVia { .. });
            match finder.copper(id, via) {
                Ok(Match::At(id)) if via => Fate::Kept(Change::RemoveVia { id }),
                Ok(Match::At(id)) => Fate::Kept(Change::RemoveTrack { id }),
                Ok(Match::Gone) => Fate::Already,
                Ok(Match::Changed) => Fate::Out(Reason::NetChanged),
                Err(error) => Fate::Out(Reason::Unusable { error }),
            }
        }
        Change::MoveComponent {
            id,
            position,
            rotation,
        } => {
            let was = match finder.of_base.component(id) {
                Ok(index) => &finder.base.board.components[index],
                Err(error) => return Fate::Out(Reason::Unusable { error }),
            };
            let Ok(is) = finder.of_now.component(id) else {
                return Fate::Out(Reason::PartDeleted);
            };
            let is = &finder.now.board.components[is];
            let place = |c: &ecad_model::board::Component| (c.position, c.side);
            let turned = |a: f64, b: f64| {
                let by = ecad_model::geometry::normalize_degrees(a - b);
                by.min(360.0 - by) > 0.001
            };
            // A file can round places to its own unit.
            if is.position.distance(*position) < 10.0 && !turned(is.rotation, *rotation) {
                Fate::Already
            } else if place(was) == place(is) && !turned(was.rotation, is.rotation) {
                Fate::Kept(change.clone())
            } else {
                Fate::Out(Reason::PartMoved)
            }
        }
    }
}

/// Puts `changes`, which were planned on `base`, on the board as it is `now`.
///
/// Where both sides changed the same thing, the board as it is now wins, and the change is a
/// [`Conflict`]. All new and removed copper of a net stays together. Copper that would touch another net is
/// always a conflict; a distance under the rules only when the plan did not have it already.
pub fn merge(base: &Snapshot, now: &Snapshot, changes: &[Change]) -> Merge {
    let allowed = Allowed::of(base, changes);
    merge_with(base, now, changes, &allowed, &[], &mut |_| Vec::new()).0
}

/// Picks the changes that a target cannot make, by their places, with the reason.
pub(crate) type Refused<'a> = dyn FnMut(&[Change]) -> Vec<(usize, String)> + 'a;

/// [`merge()`], with the distances under the rules that are no conflicts, and what the target refuses of the changes that
/// fit. Also gives the places in the list of the
/// changes that fit.
pub(crate) fn merge_with(
    base: &Snapshot,
    now: &Snapshot,
    changes: &[Change],
    allowed: &Allowed,
    bonded: &[Vec<String>],
    refused: &mut Refused<'_>,
) -> (Merge, Vec<usize>) {
    let mut out = Merge::default();
    let mut groups: BTreeMap<Group, Vec<usize>> = BTreeMap::new();
    let mut left_out: BTreeMap<Group, Reason> = BTreeMap::new();
    let (of_base, of_now) = (Lookup::new(base), Lookup::new(now));
    let mut finder = Finder::new((base, &of_base), (now, &of_now));
    let repeated = repeated(changes);
    let mut current: BTreeMap<usize, Change> = BTreeMap::new();
    let mut group_of: Vec<Group> = Vec::with_capacity(changes.len());
    for (i, change) in changes.iter().enumerate() {
        // A change that is not possible at all still takes the rest of its net or part with it.
        let group = match (change, owner(change, base, &of_base)) {
            (Change::MoveComponent { id, .. }, _) => of_base.component(id).ok().map(Group::Part),
            (_, Some((_, net))) => Some(Group::Net(net)),
            (_, None) => None,
        };
        let group = group.unwrap_or(Group::Alone(i));
        groups.entry(group.clone()).or_default().push(i);
        group_of.push(group.clone());
        let fate = match of_base.fits(change) {
            Err(error) => Fate::Out(Reason::Unusable { error }),
            Ok(()) if repeated.contains(&i) => Fate::Already,
            Ok(()) => fate(change, &mut finder),
        };
        match fate {
            Fate::Kept(change) => drop(current.insert(i, change)),
            Fate::Already => out.already.push(i),
            Fate::Out(reason) => drop(left_out.entry(group).or_insert(reason)),
        }
    }

    // Copper is planned for the pads and tracks of its net.
    let nets = groups.keys().filter_map(|g| match g {
        Group::Net(net) => Some(net.clone()),
        _ => None,
    });
    let nets: BTreeSet<String> = nets.collect();
    let (before, after) = (copper_of(base, &nets), copper_of(now, &nets));
    for net in nets
        .iter()
        .filter(|net| before.get(*net) != after.get(*net))
    {
        let group = Group::Net(net.clone());
        left_out.entry(group).or_insert(Reason::NetChanged);
    }

    // What breaks a rule goes, and what depends on it, until all fits.
    let on_part = nets_by_part(base);
    let id_of = |part: usize| base.ids.components.get(part).cloned().flatten();
    let kept = loop {
        let parts = left_out.keys().filter_map(|g| match g {
            Group::Part(part) => Some(*part),
            _ => None,
        });
        for part in parts.collect::<Vec<_>>() {
            let own = on_part.get(&part).into_iter().flatten();
            for net in own.filter(|net| nets.contains(**net)) {
                let component = base.board.components[part].designator.clone();
                let component_id = id_of(part).unwrap_or_default();
                left_out
                    .entry(Group::Net((*net).to_owned()))
                    .or_insert(Reason::NeedsPart {
                        component,
                        component_id,
                    });
            }
        }
        // One bond can lead to the next.
        for _ in 0..bonded.len() {
            for bond in bonded {
                let out = |net: &&String| left_out.contains_key(&Group::Net((*net).clone()));
                let Some(needed) = bond.iter().find(out).cloned() else {
                    continue;
                };
                for net in bond.iter().filter(|net| nets.contains(*net)) {
                    let net_of = needed.clone();
                    left_out
                        .entry(Group::Net(net.clone()))
                        .or_insert(Reason::NeedsNet { net: net_of });
                }
            }
        }
        let kept: Vec<usize> = current
            .keys()
            .copied()
            .filter(|i| !left_out.contains_key(&group_of[*i]))
            .collect();
        out.changes = kept.iter().map(|i| current[i].clone()).collect();
        let after = match now.made(&out.changes) {
            Ok(after) => after,
            Err((place, error)) => {
                let group = group_of[kept[place]].clone();
                left_out.insert(group, Reason::Unusable { error });
                continue;
            }
        };
        out.warnings.clear();
        let mut blocked: BTreeMap<&Group, Vec<Violation>> = BTreeMap::new();
        for mut found in violations(now, &after) {
            let change = kept[found.violation.change];
            found.violation.change = change;
            if allowed.has(&found, owner(&changes[change], base, &of_base)) {
                out.warnings.push(found.violation);
                continue;
            }
            let places = blocked.entry(&group_of[change]).or_default();
            places.push(found.violation);
        }
        if blocked.is_empty() {
            let refused = refused(&out.changes).into_iter();
            let refused = refused.filter_map(|(i, why)| Some((*kept.get(i)?, why)));
            let refused: Vec<(usize, String)> = refused.collect();
            if refused.is_empty() {
                break kept;
            }
            for (change, why) in refused {
                left_out
                    .entry(group_of[change].clone())
                    .or_insert(Reason::Unsupported { why });
            }
            continue;
        }
        for (group, violations) in blocked {
            left_out.insert(group.clone(), Reason::Blocked { violations });
        }
    };

    out.already
        .retain(|i| !left_out.contains_key(&group_of[*i]));
    for (group, reason) in left_out {
        let (net, part) = match &group {
            Group::Net(net) => (Some(net.clone()), None),
            Group::Part(part) => (None, Some(*part)),
            Group::Alone(_) => (None, None),
        };
        out.conflicts.push(Conflict {
            changes: groups.remove(&group).unwrap_or_default(),
            net,
            component: part.map(|part| base.board.components[part].designator.clone()),
            component_id: part.and_then(id_of),
            reason,
        });
    }
    out.detached = detached(now, &out.changes, &out.conflicts);
    (out, kept)
}
