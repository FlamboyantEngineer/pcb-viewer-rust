//! Many bodies at once, and only what changed the next time.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::jobs::{Progress, Watch, run_indexed, threads};
use crate::math::{Mat4, rigid_inverse};
use crate::nearest::{Box3, apart};
use crate::sweep::{Flat, sweep};

use super::overlap::is_rigid;
use super::pair::{check, class_of};
use super::patch::Placed;
use super::{BodyId, Class, Geometry, GroupId, PairResult, Settings, SurfaceRef, Validity};

/// Why an assembly did not take a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum AssemblyError {
    /// There is a body with this number already.
    Taken(BodyId),
    /// There is no body with this number.
    Unknown(BodyId),
    /// The matrix scales, mirrors or is not finite. Such a placement belongs in the geometry.
    Pose,
    /// Another geometry was given under the revision that the body already has.
    SameRevision(u64),
    /// The settings are not usable, see [`Settings::is_valid`].
    Settings,
}

impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Taken(id) => write!(f, "body {id} is in the assembly already"),
            Self::Unknown(id) => write!(f, "there is no body {id}"),
            Self::Pose => write!(f, "a placement may only turn and move"),
            Self::SameRevision(revision) => {
                write!(f, "revision {revision} names another geometry already")
            }
            Self::Settings => write!(f, "the distances are not usable"),
        }
    }
}

impl std::error::Error for AssemblyError {}

/// Why a reference no longer names something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Stale {
    /// The body is not in the assembly.
    Body,
    /// The body has another geometry now.
    Revision {
        /// The revision it has.
        now: u64,
    },
    /// The geometry has no such surface.
    Surface,
}

impl fmt::Display for Stale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Body => write!(f, "the body is gone"),
            Self::Revision { now } => write!(f, "the body has revision {now} now"),
            Self::Surface => write!(f, "the geometry has no such surface"),
        }
    }
}

impl std::error::Error for Stale {}

/// Which pairs a check looks at. Two bodies of one group are never among them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", content = "group", rename_all = "snake_case")
)]
pub enum Scope {
    /// All others.
    #[default]
    All,
    /// Those of a body in this group with one outside it. There are none when no body is in it.
    Group(GroupId),
}

impl Scope {
    fn has(self, [a, b]: [Option<GroupId>; 2]) -> bool {
        let is_within = a.is_some() && a == b;
        !is_within
            && match self {
                Self::All => true,
                Self::Group(group) => a == Some(group) || b == Some(group),
            }
    }

    /// How many pairs it has among bodies of these groups.
    fn count(self, groups: impl Iterator<Item = Option<GroupId>>) -> usize {
        let mut sizes: BTreeMap<GroupId, usize> = BTreeMap::new();
        let mut all = 0;
        for group in groups {
            all += 1;
            if let Some(group) = group {
                *sizes.entry(group).or_default() += 1;
            }
        }
        match self {
            Self::All => pairs_of(all) - sizes.into_values().map(pairs_of).sum::<usize>(),
            Self::Group(group) => {
                let own = sizes.get(&group).copied().unwrap_or(0);
                own * (all - own)
            }
        }
    }
}

/// How many pairs so many bodies make.
fn pairs_of(bodies: usize) -> usize {
    bodies * bodies.saturating_sub(1) / 2
}

/// What a check knew about a body.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Coverage {
    /// The body.
    pub body: BodyId,
    /// The group it was in.
    pub group: Option<GroupId>,
    /// The revision of the geometry looked at.
    pub revision: u64,
    /// Whether it is closed; or why there is no geometry, for a body that was not checked at all.
    #[cfg_attr(feature = "serde", serde(with = "saved::geometry"))]
    pub geometry: Result<Validity, String>,
}

/// The answer for a whole assembly.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Report {
    /// The distances it was made with.
    pub settings: Settings,
    /// Which pairs were asked for.
    pub scope: Scope,
    /// Every body, in the order of their numbers.
    pub bodies: Vec<Coverage>,
    /// The pairs asked for whose boxes come within [`Settings::gap`] of each other, in the order of
    /// their numbers. The others asked for are [`Class::Separated`]. A result that stays is shared
    /// with the assembly and with its later reports.
    #[cfg_attr(feature = "serde", serde(with = "saved::pairs"))]
    pub pairs: Vec<Arc<PairResult>>,
    /// Pairs asked for that are separated by their boxes alone.
    pub separated_by_box: usize,
    /// Pairs of bodies with geometry that were not asked for: within one group, or outside
    /// [`Self::scope`]. Nothing is said about them.
    pub left_out: usize,
    /// Pairs computed for this report; the rest of [`Self::pairs`] was kept from an earlier one.
    pub computed: usize,
    /// Pairs not looked at because the check was stopped. The next check goes on with them.
    pub pending: Vec<[BodyId; 2]>,
}

/// The JSON of what has another form in memory.
#[cfg(feature = "serde")]
mod saved {
    /// A [`Validity`](super::Validity) as it is, or `{"kind":"unavailable","reason":"..."}`.
    pub mod geometry {
        use serde::{Deserialize, Deserializer, Serialize, Serializer};

        use crate::contact::Validity;

        #[derive(Serialize, Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Form {
            Closed,
            Rewound,
            Open { edges: usize },
            Unavailable { reason: String },
        }

        pub fn serialize<S: Serializer>(
            geometry: &Result<Validity, String>,
            to: S,
        ) -> Result<S::Ok, S::Error> {
            let form = match geometry {
                Ok(Validity::Closed) => Form::Closed,
                Ok(Validity::Rewound) => Form::Rewound,
                Ok(Validity::Open { edges }) => Form::Open { edges: *edges },
                Err(reason) => Form::Unavailable {
                    reason: reason.clone(),
                },
            };
            form.serialize(to)
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            from: D,
        ) -> Result<Result<Validity, String>, D::Error> {
            Ok(match Form::deserialize(from)? {
                Form::Closed => Ok(Validity::Closed),
                Form::Rewound => Ok(Validity::Rewound),
                Form::Open { edges } => Ok(Validity::Open { edges }),
                Form::Unavailable { reason } => Err(reason),
            })
        }
    }

    /// Results without the pointers to them.
    pub mod pairs {
        use std::sync::Arc;

        use serde::{Deserialize, Deserializer, Serializer};

        use crate::contact::PairResult;

        pub fn serialize<S: Serializer>(
            pairs: &[Arc<PairResult>],
            to: S,
        ) -> Result<S::Ok, S::Error> {
            to.collect_seq(pairs.iter().map(Arc::as_ref))
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(
            from: D,
        ) -> Result<Vec<Arc<PairResult>>, D::Error> {
            let pairs = Vec::<PairResult>::deserialize(from)?;
            Ok(pairs.into_iter().map(Arc::new).collect())
        }
    }
}

/// What a pair is listed by, worked out once for each.
struct Rank {
    class: usize,
    thickness: f64,
    area: f64,
    separation: f64,
    bodies: [BodyId; 2],
}

impl Rank {
    fn of(pair: &PairResult) -> Self {
        let order = Class::WORST_FIRST;
        let class = order.iter().position(|c| *c == pair.class);
        Self {
            class: class.unwrap_or(order.len()),
            thickness: pair.overlap.as_ref().map_or(0.0, |o| o.thickness),
            area: pair.area(),
            separation: pair.separation,
            bodies: pair.bodies,
        }
    }

    fn order(&self, other: &Self) -> std::cmp::Ordering {
        (self.class.cmp(&other.class))
            .then_with(|| other.thickness.total_cmp(&self.thickness))
            .then_with(|| other.area.total_cmp(&self.area))
            .then_with(|| self.separation.total_cmp(&other.separation))
            .then_with(|| self.bodies.cmp(&other.bodies))
    }
}

impl Report {
    /// The pairs in the order in which they need a look: overlaps from the thickest, so that a body
    /// buried in another comes before one that dips into it, then unresolved ones, contacts
    /// from the largest and gaps from the smallest.
    pub fn worst_first(&self) -> Vec<&Arc<PairResult>> {
        let mut pairs: Vec<_> = self.pairs.iter().map(|p| (Rank::of(p), p)).collect();
        pairs.sort_by(|(a, _), (b, _)| a.order(b));
        pairs.into_iter().map(|(_, pair)| pair).collect()
    }

    /// Whether every pair was looked at that could be.
    pub fn is_finished(&self) -> bool {
        self.pending.is_empty()
    }

    /// How many pairs have a class.
    pub fn count(&self, class: Class) -> usize {
        let listed = self.pairs.iter().filter(|p| p.class == class).count();
        match class {
            Class::Separated => listed + self.separated_by_box,
            _ => listed,
        }
    }

    /// Whether two bodies are both there and their pair was not asked for.
    pub fn is_left_out(&self, a: BodyId, b: BodyId) -> bool {
        let group_of = |id| {
            let place = self.bodies.binary_search_by_key(&id, |c| c.body).ok()?;
            self.bodies.get(place).map(|c| c.group)
        };
        let groups = group_of(a).zip(group_of(b));
        a != b && groups.is_some_and(|(a, b)| !self.scope.has([a, b]))
    }

    /// The result for two bodies, in either order. `None` when their boxes are apart, when the pair
    /// is pending or was left out, and when either body is not there.
    pub fn pair(&self, a: BodyId, b: BodyId) -> Option<&PairResult> {
        let key = [a.min(b), a.max(b)];
        let place = self.pairs.binary_search_by_key(&key, |p| p.bodies).ok()?;
        self.pairs.get(place).map(Arc::as_ref)
    }
}

#[derive(Debug)]
struct Body {
    group: Option<GroupId>,
    revision: u64,
    geometry: Result<Arc<Geometry>, String>,
    pose: Mat4,
    inverse: Mat4,
    bounds: Box3,
    /// Another number after each change.
    stamp: u64,
}

/// Bodies at their places, with the results of the last check.
#[derive(Debug)]
pub struct Assembly {
    settings: Settings,
    scope: Scope,
    bodies: BTreeMap<BodyId, Body>,
    stamps: u64,
    /// How many times the share of [`Self::check_some`] the next one gets.
    patience: u32,
    known: BTreeMap<[BodyId; 2], ([u64; 2], Arc<PairResult>)>,
}

impl Assembly {
    /// An empty assembly.
    ///
    /// # Errors
    /// [`AssemblyError::Settings`] when they are not usable.
    pub fn new(settings: Settings) -> Result<Self, AssemblyError> {
        if !settings.is_valid() {
            return Err(AssemblyError::Settings);
        }
        Ok(Self {
            settings,
            scope: Scope::default(),
            bodies: BTreeMap::new(),
            stamps: 0,
            patience: 1,
            known: BTreeMap::new(),
        })
    }

    fn stamp(&mut self) -> u64 {
        self.stamps += 1;
        self.stamps
    }

    /// Adds a body. `revision` is the host's name for this geometry, the same for the same geometry.
    /// `pose` moves it from its own frame into that of the assembly; for a body in a nested assembly
    /// it is the product of all placements around it.
    ///
    /// # Errors
    /// When the number is taken or the matrix does more than turn and move.
    pub fn insert(
        &mut self,
        id: BodyId,
        revision: u64,
        geometry: Arc<Geometry>,
        pose: Mat4,
    ) -> Result<(), AssemblyError> {
        self.add(id, revision, Ok(geometry), pose)
    }

    /// Adds a body whose geometry cannot be had, so that reports name it with the reason and do not
    /// pass over it.
    ///
    /// # Errors
    /// [`AssemblyError::Taken`].
    pub fn insert_unavailable(
        &mut self,
        id: BodyId,
        revision: u64,
        reason: impl Into<String>,
    ) -> Result<(), AssemblyError> {
        self.add(id, revision, Err(reason.into()), crate::math::IDENTITY)
    }

    fn add(
        &mut self,
        id: BodyId,
        revision: u64,
        geometry: Result<Arc<Geometry>, String>,
        pose: Mat4,
    ) -> Result<(), AssemblyError> {
        if self.bodies.contains_key(&id) {
            return Err(AssemblyError::Taken(id));
        }
        if !is_rigid(&pose) {
            return Err(AssemblyError::Pose);
        }
        let stamp = self.stamp();
        let mut body = Body {
            group: None,
            revision,
            geometry,
            pose,
            inverse: rigid_inverse(&pose),
            bounds: ([0.0; 3], [0.0; 3]),
            stamp,
        };
        body.settle();
        self.bodies.insert(id, body);
        Ok(())
    }

    /// Takes a body out.
    ///
    /// # Errors
    /// [`AssemblyError::Unknown`].
    pub fn remove(&mut self, id: BodyId) -> Result<(), AssemblyError> {
        let gone = self.bodies.remove(&id);
        self.known.retain(|pair, _| !pair.contains(&id));
        gone.map(|_| ()).ok_or(AssemblyError::Unknown(id))
    }

    /// Moves a body. Results of pairs without it stay.
    ///
    /// # Errors
    /// When there is no such body or the matrix does more than turn and move.
    pub fn set_pose(&mut self, id: BodyId, pose: Mat4) -> Result<(), AssemblyError> {
        if !is_rigid(&pose) {
            return Err(AssemblyError::Pose);
        }
        let stamp = self.stamp();
        let body = (self.bodies.get_mut(&id)).ok_or(AssemblyError::Unknown(id))?;
        let is_moved = |(old, new): (&f64, &f64)| (old - new).abs() > 0.0;
        if body.pose.iter().zip(&pose).any(is_moved) {
            body.pose = pose;
            body.inverse = rigid_inverse(&pose);
            body.stamp = stamp;
            body.settle();
        }
        Ok(())
    }

    /// Gives a body another geometry at the same place. References to its old surfaces are
    /// [`Stale`] from then on.
    ///
    /// # Errors
    /// When there is no such body, or `revision` is the one it has.
    pub fn replace(
        &mut self,
        id: BodyId,
        revision: u64,
        geometry: Arc<Geometry>,
    ) -> Result<(), AssemblyError> {
        let stamp = self.stamp();
        let body = (self.bodies.get_mut(&id)).ok_or(AssemblyError::Unknown(id))?;
        if body.revision == revision {
            return Err(AssemblyError::SameRevision(revision));
        }
        body.revision = revision;
        body.geometry = Ok(geometry);
        body.stamp = stamp;
        body.settle();
        Ok(())
    }

    /// Puts a body in a group, or in none. Pairs of two bodies in one group are not looked at: the
    /// components of one board, the bodies of one subassembly. A body in no group, as each is at
    /// first, is checked with all others. Known results stay, also those of pairs left out from now.
    ///
    /// # Errors
    /// [`AssemblyError::Unknown`].
    pub fn set_group(&mut self, id: BodyId, group: Option<GroupId>) -> Result<(), AssemblyError> {
        let body = (self.bodies.get_mut(&id)).ok_or(AssemblyError::Unknown(id))?;
        body.group = group;
        Ok(())
    }

    /// The group of a body.
    pub fn group(&self, id: BodyId) -> Option<GroupId> {
        self.bodies.get(&id)?.group
    }

    /// Which pairs the next check looks at.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// Chooses which pairs the next checks look at. Known results stay for when they are asked for
    /// again.
    pub fn set_scope(&mut self, scope: Scope) {
        self.scope = scope;
    }

    /// The distances in use.
    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// Changes the distances. With the same [`Settings::touch`] distances that are known stay, and
    /// only pairs that come within a larger gap are computed.
    ///
    /// # Errors
    /// [`AssemblyError::Settings`] when they are not usable.
    pub fn set_settings(&mut self, settings: Settings) -> Result<(), AssemblyError> {
        if !settings.is_valid() {
            return Err(AssemblyError::Settings);
        }
        if (settings.touch - self.settings.touch).abs() > 0.0 {
            self.known.clear();
        }
        for (_, result) in self.known.values_mut() {
            if matches!(result.class, Class::Separated | Class::WithinTolerance) {
                let class = class_of(result.separation, &settings);
                if class != result.class {
                    Arc::make_mut(result).class = class;
                }
            }
        }
        self.settings = settings;
        Ok(())
    }

    /// Where a body is.
    pub fn pose(&self, id: BodyId) -> Option<&Mat4> {
        self.bodies.get(&id).map(|b| &b.pose)
    }

    /// The geometry of a body, with its revision.
    pub fn geometry(&self, id: BodyId) -> Option<(u64, &Arc<Geometry>)> {
        let body = self.bodies.get(&id)?;
        Some((body.revision, body.geometry.as_ref().ok()?))
    }

    /// The triangles of a surface that a result names, as places in the geometry of its body.
    ///
    /// # Errors
    /// [`Stale`] when the body is gone or has another geometry.
    pub fn triangles(&self, surface: &SurfaceRef) -> Result<Vec<usize>, Stale> {
        let body = self.bodies.get(&surface.body).ok_or(Stale::Body)?;
        if body.revision != surface.revision {
            return Err(Stale::Revision { now: body.revision });
        }
        let geometry = body.geometry.as_ref().map_err(|_| Stale::Surface)?;
        let triangles: Vec<usize> = geometry.triangles_of(surface.surface).collect();
        if triangles.is_empty() {
            return Err(Stale::Surface);
        }
        Ok(triangles)
    }

    /// Whether a result still holds: neither body has moved or changed since.
    pub fn is_current(&self, result: &PairResult) -> bool {
        self.known.get(&result.bodies).is_some_and(|(stamps, own)| {
            Some(*stamps) == self.stamps_of(result.bodies) && **own == *result
        })
    }

    fn stamps_of(&self, [a, b]: [BodyId; 2]) -> Option<[u64; 2]> {
        Some([self.bodies.get(&a)?.stamp, self.bodies.get(&b)?.stamp])
    }

    /// Checks one pair, whatever the distance, the groups and the scope, and leaves the results of
    /// [`Self::check`] alone. `None` when a body is not there or has no geometry, and when both are the same.
    pub fn check_pair(&self, a: BodyId, b: BodyId) -> Option<PairResult> {
        if a == b {
            return None;
        }
        let (a, b) = (self.placed(a.min(b))?, self.placed(a.max(b))?);
        check(a, b, &self.settings, &|| true)
    }

    fn placed(&self, id: BodyId) -> Option<Placed<'_>> {
        let body = self.bodies.get(&id)?;
        Some(Placed {
            id,
            revision: body.revision,
            geometry: body.geometry.as_ref().ok()?,
            pose: &body.pose,
            inverse: &body.inverse,
        })
    }

    /// The pairs asked for whose boxes are no farther apart than the gap.
    fn candidates(&self) -> Vec<[BodyId; 2]> {
        let bodies: Vec<(BodyId, &Body)> = self.usable().collect();
        let flat: Vec<Flat> = (bodies.iter())
            .map(|(_, body)| {
                let (low, high) = body.bounds;
                [low[0], low[1], high[0], high[1]]
            })
            .collect();
        // Boxes are rounded otherwise than the triangles in them.
        let reach = self.settings.gap + 1e-6;
        let mut near = Vec::new();
        sweep(&flat, reach, |i, j| {
            let ((a, of_a), (b, of_b)) = (bodies[i], bodies[j]);
            if self.scope.has([of_a.group, of_b.group])
                && apart(&of_a.bounds, &of_b.bounds) <= reach * reach
            {
                near.push([a.min(b), a.max(b)]);
            }
        });
        near.sort_unstable();
        near
    }

    /// The bodies that have a geometry.
    fn usable(&self) -> impl Iterator<Item = (BodyId, &Body)> {
        let all = self.bodies.iter().map(|(id, body)| (*id, body));
        all.filter(|(_, body)| body.geometry.is_ok())
    }

    /// Checks all pairs of the [`Scope`], on several threads where there are any. Pairs of which
    /// neither body changed since they were last checked keep their result.
    ///
    /// `keep_going` is asked again and again, from these threads; when it says no the check ends soon
    /// with what it has. [`Progress`] counts pairs that are near enough to be looked at, those kept from an
    /// earlier check among the done ones. Results are the same whatever the number of threads.
    pub fn check(&mut self, keep_going: &(dyn Fn(Progress) -> bool + Sync)) -> Report {
        let near = self.candidates();
        let asked = self.scope.count(self.usable().map(|(_, body)| body.group));
        let left_out = pairs_of(self.usable().count()) - asked;
        let bodies = &self.bodies;
        self.known.retain(|[a, b], (stamps, _)| {
            let stamp = |id| bodies.get(id).map(|b| b.stamp);
            (stamp(a), stamp(b)) == (Some(stamps[0]), Some(stamps[1]))
        });
        let open: Vec<[BodyId; 2]> = (near.iter())
            .filter(|pair| !self.known.contains_key(*pair))
            .copied()
            .collect();

        let watch = Watch::new(keep_going, near.len() - open.len(), near.len());
        // Large bodies first, so that no thread is left with one at the end.
        let size = |id: &BodyId| {
            let geometry = self.bodies.get(id).and_then(|b| b.geometry.as_ref().ok());
            geometry.map_or(0, |g| g.triangle_count())
        };
        let mut order: Vec<usize> = (0..open.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(open[i].iter().map(size).sum::<usize>()));
        let results = run_indexed(&order, threads(), |i| {
            let [a, b] = open[i];
            let go = || watch.go();
            watch.try_step(|| check(self.placed(a)?, self.placed(b)?, &self.settings, &go))
        });

        let mut pending = Vec::new();
        let mut computed = 0;
        for (pair, result) in open.into_iter().zip(results) {
            match (result, self.stamps_of(pair)) {
                (Some(result), Some(stamps)) => {
                    computed += 1;
                    self.known.insert(pair, (stamps, Arc::new(result)));
                }
                _ => pending.push(pair),
            }
        }
        let known = near.iter().filter_map(|pair| self.known.get(pair));
        Report {
            settings: self.settings,
            scope: self.scope,
            bodies: (self.bodies.iter())
                .map(|(id, body)| Coverage {
                    body: *id,
                    group: body.group,
                    revision: body.revision,
                    geometry: match &body.geometry {
                        Ok(geometry) => Ok(geometry.validity()),
                        Err(reason) => Err(reason.clone()),
                    },
                })
                .collect(),
            pairs: known.map(|(_, result)| Arc::clone(result)).collect(),
            separated_by_box: asked - near.len(),
            left_out,
            computed,
            pending,
        }
    }

    /// [`Self::check`] for a share of time, for a host that has to draw between: it ends after asking
    /// `asks` times whether to go on, which it does at every pair and after every few hundred pairs of
    /// triangles. Call it with each frame until [`Report::is_finished`]. It needs no clock, which a
    /// browser does not have.
    ///
    /// A pair that is not done within its share starts anew, so when no pair was, the next call gets
    /// twice as much.
    pub fn check_some(&mut self, asks: u32) -> Report {
        let share = asks.max(1).saturating_mul(self.patience);
        let asked = AtomicU32::new(0);
        let report = self.check(&|_| asked.fetch_add(1, Ordering::Relaxed) < share);
        self.patience = if report.computed == 0 && !report.is_finished() {
            self.patience.saturating_mul(2)
        } else {
            1
        };
        report
    }
}

impl Body {
    fn settle(&mut self) {
        if let Ok(geometry) = &self.geometry {
            self.bounds = geometry.placed_bounds(&self.pose);
        }
    }
}
