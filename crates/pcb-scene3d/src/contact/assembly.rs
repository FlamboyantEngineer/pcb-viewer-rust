//! Many bodies at once, and only what changed the next time.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use crate::jobs::run_indexed;
use crate::math::{Mat4, rigid_inverse};
use crate::nearest::{Box3, apart};
use crate::sweep::{Flat, sweep};

use super::overlap::is_rigid;
use super::pair::{check, class_of};
use super::patch::Placed;
use super::{BodyId, Class, Geometry, PairResult, Settings, SurfaceRef, Validity};

/// Most threads a check uses.
const THREADS: usize = 8;

/// Why an assembly did not take a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// How far a check is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Pairs done, with those kept from an earlier check.
    pub done: usize,
    /// Pairs near enough to be looked at.
    pub total: usize,
}

/// What a check knew about a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// The body.
    pub body: BodyId,
    /// The revision of the geometry looked at.
    pub revision: u64,
    /// Whether it is closed; or why there is no geometry, for a body that was not checked at all.
    pub geometry: Result<Validity, String>,
}

/// The answer for a whole assembly.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// The distances it was made with.
    pub settings: Settings,
    /// Every body, in the order of their numbers.
    pub bodies: Vec<Coverage>,
    /// The pairs whose boxes come within [`Settings::gap`] of each other, in the order of their
    /// numbers. All others are [`Class::Separated`]. A result that stays is shared with the
    /// assembly and with its later reports.
    pub pairs: Vec<Arc<PairResult>>,
    /// Pairs separated by their boxes alone.
    pub separated_by_box: usize,
    /// Pairs computed for this report; the rest of [`Self::pairs`] was kept from an earlier one.
    pub computed: usize,
    /// Pairs not looked at because the check was stopped. The next check goes on with them.
    pub pending: Vec<[BodyId; 2]>,
}

impl Report {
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

    /// The result for two bodies, in either order. `None` when their boxes are apart, when the pair
    /// is pending and when either body is not there.
    pub fn pair(&self, a: BodyId, b: BodyId) -> Option<&PairResult> {
        let key = [a.min(b), a.max(b)];
        let place = self.pairs.binary_search_by_key(&key, |p| p.bodies).ok()?;
        self.pairs.get(place).map(Arc::as_ref)
    }
}

#[derive(Debug)]
struct Body {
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

    /// Checks one pair, whatever the distance, and leaves the results of [`Self::check`] alone.
    /// `None` when a body is not there or has no geometry, and when both are the same.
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

    /// Pairs whose boxes are no farther apart than the gap, and how many others there are.
    fn candidates(&self) -> (Vec<[BodyId; 2]>, usize) {
        let bodies: Vec<(BodyId, Box3)> = (self.bodies.iter())
            .filter(|(_, b)| b.geometry.is_ok())
            .map(|(id, b)| (*id, b.bounds))
            .collect();
        let flat: Vec<Flat> = (bodies.iter())
            .map(|(_, (low, high))| [low[0], low[1], high[0], high[1]])
            .collect();
        // Boxes are rounded otherwise than the triangles in them.
        let reach = self.settings.gap + 1e-6;
        let mut near = Vec::new();
        sweep(&flat, reach, |i, j| {
            let ((a, box_a), (b, box_b)) = (&bodies[i], &bodies[j]);
            if apart(box_a, box_b) <= reach * reach {
                near.push([*a.min(b), *a.max(b)]);
            }
        });
        near.sort_unstable();
        let all = bodies.len() * bodies.len().saturating_sub(1) / 2;
        let others = all - near.len();
        (near, others)
    }

    /// Checks all pairs, on several threads where there are any. Pairs of which neither body changed
    /// since the last check are taken from it.
    ///
    /// `keep_going` is asked again and again, from these threads; when it says no the check ends soon
    /// with what it has. Results are the same whatever the number of threads.
    pub fn check(&mut self, keep_going: &(dyn Fn(Progress) -> bool + Sync)) -> Report {
        let (near, separated_by_box) = self.candidates();
        let bodies = &self.bodies;
        self.known.retain(|[a, b], (stamps, _)| {
            let stamp = |id| bodies.get(id).map(|b| b.stamp);
            (stamp(a), stamp(b)) == (Some(stamps[0]), Some(stamps[1]))
        });
        let open: Vec<[BodyId; 2]> = (near.iter())
            .filter(|pair| !self.known.contains_key(*pair))
            .copied()
            .collect();

        let done = AtomicUsize::new(near.len() - open.len());
        let is_stopped = AtomicBool::new(false);
        let go = || {
            let progress = Progress {
                done: done.load(Ordering::Relaxed),
                total: near.len(),
            };
            if !is_stopped.load(Ordering::Relaxed) && !keep_going(progress) {
                is_stopped.store(true, Ordering::Relaxed);
            }
            !is_stopped.load(Ordering::Relaxed)
        };
        // Large bodies first, so that no thread is left with one at the end.
        let size = |id: &BodyId| {
            let geometry = self.bodies.get(id).and_then(|b| b.geometry.as_ref().ok());
            geometry.map_or(0, |g| g.triangle_count())
        };
        let mut order: Vec<usize> = (0..open.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(open[i].iter().map(size).sum::<usize>()));
        let threads = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        let results = run_indexed(&order, threads.min(THREADS), |i| {
            let [a, b] = open[i];
            let result = go()
                .then(|| check(self.placed(a)?, self.placed(b)?, &self.settings, &go))
                .flatten();
            done.fetch_add(usize::from(result.is_some()), Ordering::Relaxed);
            result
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
            bodies: (self.bodies.iter())
                .map(|(id, body)| Coverage {
                    body: *id,
                    revision: body.revision,
                    geometry: match &body.geometry {
                        Ok(geometry) => Ok(geometry.validity()),
                        Err(reason) => Err(reason.clone()),
                    },
                })
                .collect(),
            pairs: known.map(|(_, result)| Arc::clone(result)).collect(),
            separated_by_box,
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
