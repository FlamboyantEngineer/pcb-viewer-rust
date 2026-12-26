//! Align mode: the source and the target that were chosen, and where the instance goes by them.

use std::collections::HashSet;

use ecad_field::Transform;

use super::{MeshId, Scene3dView};
use crate::assembly::{
    AlignState, AlignStep, Alignment, AssemblyError, AssemblyEvent, Feature, FeatureId, Pose, align,
};

/// The part of an alignment that its source decides.
#[derive(Clone, Copy)]
pub(super) struct Moving {
    pub(super) instance: u32,
    pub(super) start: (Transform, Pose),
    pub(super) source: FeatureId,
}

#[derive(Default)]
pub(super) struct Session {
    pub(super) moving: Option<Moving>,
    /// Only while something moves.
    target: Option<FeatureId>,
    how: Alignment,
    pub(super) proposal: Option<Pose>,
    pub(super) problem: Option<AssemblyError>,
}

impl Scene3dView {
    pub(super) fn is_aligning(&self) -> bool {
        self.editing.as_ref().is_some_and(|e| e.align.is_some())
    }

    /// Drops the source and the target of the alignment that the instances no longer have. Without its
    /// source it begins anew.
    pub(super) fn drop_gone(&mut self) {
        let align = self.editing.as_mut().and_then(|e| e.align.as_mut());
        let Some(session) = align else {
            return;
        };
        let (features, data) = (&mut self.finder.features, &self.data);
        let mut is_gone = |id: FeatureId| features.get(data, id).is_err();
        let is_target_gone = session.target.is_some_and(&mut is_gone);
        let is_source_gone = session.moving.is_some_and(|m| is_gone(m.source));
        if is_target_gone {
            session.target = None;
        }
        if is_target_gone || is_source_gone {
            session.problem = Some(AssemblyError::Stale);
        }
        if is_source_gone {
            self.drop_source();
        }
    }

    /// Puts the instance back that the alignment moves, and waits for a source.
    fn drop_source(&mut self) {
        let align = self.editing.as_mut().and_then(|e| e.align.as_mut());
        let Some(session) = align else {
            return;
        };
        (session.target, session.proposal) = (None, None);
        if let Some(moving) = session.moving.take() {
            self.revert(moving.instance, moving.start);
        }
    }

    /// Begins to align one instance with another. The handles make place for faces and edges, and clicks
    /// choose those until [`Self::apply_align`] or [`Self::cancel_gesture`]. What is chosen first goes
    /// to what is chosen second: nothing has to be selected before.
    ///
    /// # Errors
    /// [`AssemblyError::Off`], and [`AssemblyError::Busy`] during a drag or an alignment.
    pub fn begin_align(&mut self) -> Result<(), AssemblyError> {
        let is_busy = self.is_busy() || self.is_aligning();
        let editing = self.edit()?;
        if is_busy {
            return Err(AssemblyError::Busy);
        }
        editing.hot = None;
        editing.align = Some(Session::default());
        Ok(())
    }

    /// The alignment under way: what it waits for, what was chosen and where the instance goes.
    pub fn align_state(&mut self) -> Option<AlignState> {
        let editing = self.editing.as_deref()?;
        let session = editing.align.as_ref()?;
        let mut get = |id: Option<FeatureId>| self.finder.features.get(&self.data, id?).ok();
        Some(AlignState {
            instance: session.moving.map(|m| m.instance),
            step: match (session.moving, session.target) {
                (None, _) => AlignStep::Source,
                (Some(_), None) => AlignStep::Target,
                (Some(_), Some(_)) => AlignStep::Ready,
            },
            source: get(session.moving.map(|m| m.source)),
            target: get(session.target),
            hovered: get(editing.hovered.map(|f| f.id)),
            how: session.how,
            from: session.moving.map(|m| m.start.1),
            proposal: session.proposal,
            problem: session.problem,
        })
    }

    /// The features that the alignment can take in its step: those of every instance that can be moved,
    /// or those that go with the source, of all other instances. Only what is shown and what can be
    /// aligned.
    ///
    /// # Errors
    /// [`AssemblyError::Incomplete`] without an alignment.
    pub fn eligible_features(&mut self) -> Result<Vec<Feature>, AssemblyError> {
        let state = self.align_state().ok_or(AssemblyError::Incomplete)?;
        let mut out = Vec::new();
        for instance in self.data.instances() {
            let is_asked = match state.instance {
                None => self.free(instance).is_ok(),
                Some(moving) => instance != moving,
            };
            if !is_asked {
                continue;
            }
            match self.features(instance) {
                Ok(all) => out.extend(all.into_iter().filter(|f| {
                    let goes = |source: Feature| source.shape.fits(&f.shape).is_ok();
                    state.source.is_none_or(goes)
                })),
                // A scaled one has none.
                Err(AssemblyError::NotRigid) => {}
                Err(e) => return Err(e),
            }
        }
        let shown = self.filter();
        // There can be a thousand features to each of a thousand meshes.
        let meshes = self.data.meshes.iter().filter(|m| shown.has(m));
        let seen: HashSet<MeshId> = meshes.map(|m| m.id).collect();
        out.retain(|f| {
            f.shape.usable().is_ok()
                && self
                    .finder
                    .features
                    .is_on(&self.data, f.id, |id| seen.contains(id))
        });
        Ok(out)
    }

    /// Chooses a feature, as a click on it does. The first one becomes the source: its instance is the
    /// one that moves, and is selected. After that, one of another instance becomes the target and one of
    /// the moving instance the source, in place of an earlier one. With both the instance is shown where
    /// it goes.
    ///
    /// # Errors
    /// What was chosen before stays with every one of these.
    /// - [`AssemblyError::Incomplete`] without an alignment.
    /// - [`AssemblyError::Locked`], [`AssemblyError::Fixed`] and [`AssemblyError::NotRigid`] for a source
    ///   on an instance that cannot be moved.
    /// - [`AssemblyError::Hidden`] when the part it is on is not shown.
    /// - [`AssemblyError::Unsupported`], [`AssemblyError::Ambiguous`] and
    ///   [`AssemblyError::Incompatible`] for a shape that cannot be used.
    /// - [`AssemblyError::Stale`] and the others of
    ///   [`Features::get`](crate::assembly::Features::get).
    pub fn align_pick(&mut self, id: FeatureId) -> Result<AlignStep, AssemblyError> {
        let picked = self.try_pick(id);
        if let Some(session) = self.editing.as_mut().and_then(|e| e.align.as_mut()) {
            session.problem = picked.err();
        }
        picked
    }

    fn try_pick(&mut self, id: FeatureId) -> Result<AlignStep, AssemblyError> {
        let state = self.align_state().ok_or(AssemblyError::Incomplete)?;
        let picked = self.feature(id)?;
        if !self.is_shown(id, &self.filter()) {
            return Err(AssemblyError::Hidden);
        }
        picked.shape.usable()?;
        let instance = id.mesh.instance;
        let is_first = state.instance.is_none();
        let is_source = is_first || state.instance == Some(instance);
        let other = if is_source {
            state.target
        } else {
            state.source
        };
        if let Some(other) = other {
            picked.shape.fits(&other.shape)?;
        }
        if is_first {
            let start = (self.data.instance_transform(instance), self.free(instance)?);
            self.begin_moving(Moving {
                instance,
                start,
                source: id,
            })?;
            return Ok(AlignStep::Target);
        }
        let session = self.session()?;
        let kept = (session.moving, session.target);
        if is_source {
            session.moving = session.moving.map(|m| Moving { source: id, ..m });
        } else {
            session.target = Some(id);
        }
        if let Err(e) = self.solve() {
            let session = self.session()?;
            (session.moving, session.target) = kept;
            return Err(e);
        }
        Ok(match self.session()?.target {
            Some(_) => AlignStep::Ready,
            None => AlignStep::Target,
        })
    }

    /// The first pick of an alignment: it selects what moves.
    fn begin_moving(&mut self, moving: Moving) -> Result<(), AssemblyError> {
        let (instance, pose) = (moving.instance, moving.start.1);
        self.session()?.moving = Some(moving);
        let before = self.edit()?.selected.replace(instance);
        if before != Some(instance) {
            let event = AssemblyEvent::Selected(Some(instance));
            self.assembly_events.push(event);
        }
        self.assembly_events
            .push(AssemblyEvent::Began { instance, pose });
        Ok(())
    }

    pub(super) fn session(&mut self) -> Result<&mut Session, AssemblyError> {
        let align = self.edit()?.align.as_mut();
        align.ok_or(AssemblyError::Incomplete)
    }

    /// Goes back to a step: the source or the target is chosen again, and what comes after it. The next
    /// source can be on any instance, and the gesture of the one before ends as cancelled.
    ///
    /// # Errors
    /// [`AssemblyError::Incomplete`] without an alignment.
    pub fn align_again(&mut self, step: AlignStep) -> Result<(), AssemblyError> {
        let session = self.session()?;
        session.problem = None;
        match step {
            AlignStep::Source => {
                self.drop_source();
                return Ok(());
            }
            AlignStep::Target => session.target = None,
            AlignStep::Ready => {}
        }
        self.solve()
    }

    /// Sets the offset and the direction of the alignment. They can change at any step, and the
    /// instance is shown accordingly.
    ///
    /// # Errors
    /// [`AssemblyError::Incomplete`] without an alignment, [`AssemblyError::Range`] for an offset that is
    /// not finite.
    pub fn set_alignment(&mut self, how: Alignment) -> Result<(), AssemblyError> {
        let session = self.session()?;
        if !how.offset.is_finite() {
            return Err(AssemblyError::Range);
        }
        session.how = how;
        session.problem = None;
        self.solve()
    }

    /// Works out where the instance goes and shows it there, or where it was while something is missing.
    fn solve(&mut self) -> Result<(), AssemblyError> {
        let session = self.session()?;
        let (how, target) = (session.how, session.target);
        let Some(moving) = session.moving else {
            return Ok(());
        };
        let (instance, start) = (moving.instance, moving.start);
        let proposal = match target {
            Some(target) => {
                let shown = self.data.instance_transform(instance);
                let source = self.feature(moving.source)?.shape;
                // Always from the start, so that trying one thing after the other leaves no trace.
                let source = source.placed(&start.0.after(&shown.inverse()));
                let target = self.feature(target)?.shape;
                let pivot = start.0.point(self.own_pivot(instance));
                Some(align(&start.1, pivot, &source, &target, how)?)
            }
            None => None,
        };
        self.session()?.proposal = proposal;
        match proposal {
            Some(pose) => self.preview(instance, pose),
            None => self.show_at(instance, start, false),
        }
        Ok(())
    }

    /// [`Self::solve`] after something else than the alignment changed. When there is no result any more
    /// the instance is shown where it was.
    pub(super) fn solve_again(&mut self) {
        if !self.is_aligning() {
            return;
        }
        if let Err(problem) = self.solve()
            && let Ok(session) = self.session()
        {
            session.problem = Some(problem);
            session.proposal = None;
            if let Some(moving) = session.moving {
                self.show_at(moving.instance, moving.start, false);
            }
        }
    }

    /// Ends the alignment with the instance where it is shown, and tells the host once. It stays there
    /// when the target moves later.
    ///
    /// # Errors
    /// [`AssemblyError::Incomplete`] without a source and a target.
    pub fn apply_align(&mut self) -> Result<Pose, AssemblyError> {
        let session = self.session()?;
        let pose = session.proposal.ok_or(AssemblyError::Incomplete)?;
        let moving = session.moving.ok_or(AssemblyError::Incomplete)?;
        let editing = self.edit()?;
        editing.align = None;
        editing.hovered = None;
        self.commit(moving.instance, moving.start);
        Ok(pose)
    }
}
