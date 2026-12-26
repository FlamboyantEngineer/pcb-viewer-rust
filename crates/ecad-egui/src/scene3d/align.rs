//! Align mode in the view: it hands the steps to [`AlignSession`] and shows and tells what follows.

use super::tool::Tool;
use super::{CpuMesh, Scene3dView};
use crate::assembly::{
    AlignSession, AlignStage, AlignState, AlignStep, Alignment, AssemblyError, AssemblyEvent,
    Feature, FeatureId, Pose,
};

impl Scene3dView {
    /// Turns align mode on or off. It needs assembly editing, is off at first and starts with the
    /// default [`Alignment`]. While it is on, the handles make place for faces and edges and clicks
    /// choose those, one alignment after the other. What is chosen first goes to what is chosen second:
    /// nothing has to be selected before. Turning it on ends a drag and Measure mode, and turning it off
    /// an alignment under way, as cancelled. The end of the mode, by this, by Escape or by
    /// [`Self::set_measuring`], is told as [`AssemblyEvent::AlignEnded`].
    ///
    /// # Errors
    /// [`AssemblyError::Off`] for turning it on without assembly editing.
    pub fn set_aligning(&mut self, on: bool) -> Result<(), AssemblyError> {
        if on == self.is_aligning() {
            return Ok(());
        }
        if on {
            self.edit()?;
            self.switch_to(Tool::Align(AlignSession::default()));
        } else {
            self.switch_to(Tool::Select);
        }
        Ok(())
    }

    /// Whether align mode is on.
    pub fn is_aligning(&self) -> bool {
        matches!(self.tools.on, Tool::Align(_))
    }

    pub(super) fn session(&mut self) -> Result<&mut AlignSession, AssemblyError> {
        self.edit()?;
        match &mut self.tools.on {
            Tool::Align(session) => Ok(session),
            Tool::Select | Tool::Measure(_) => Err(AssemblyError::Incomplete),
        }
    }

    /// Asks the session about the scene, and about what of it is shown.
    fn ask_session<R>(
        &mut self,
        ask: impl FnOnce(&mut AlignSession, &mut AlignStage<'_>) -> R,
    ) -> Result<R, AssemblyError> {
        self.session()?;
        let shown = self.filter();
        let is_shown = |instance: u32, mesh: Option<&CpuMesh>| {
            mesh.map_or_else(|| shown.looks.shows(instance), |mesh| shown.has(mesh))
        };
        let Tool::Align(session) = &mut self.tools.on else {
            return Err(AssemblyError::Incomplete);
        };
        let stage = AlignStage::new(&self.data, &mut self.tools.finder.features);
        let mut stage = (stage.with_locked(&self.assembly.locked)).with_shown(&is_shown);
        Ok(ask(session, &mut stage))
    }

    /// Does a step of the alignment and shows and tells what comes of it: a gesture that ended, one that
    /// began, and where the instance is now.
    fn align_step<R>(
        &mut self,
        step: impl FnOnce(&mut AlignSession, &mut AlignStage<'_>) -> R,
    ) -> Result<R, AssemblyError> {
        let (before, out, now, place) = self.ask_session(|session, stage| {
            let before = session.moving();
            let out = step(session, stage);
            (before, out, session.moving(), session.place())
        })?;
        let is_same = before.map(|m| m.instance) == now.map(|m| m.instance);
        if let Some(moving) = before.filter(|_| !is_same) {
            self.revert(moving.instance, moving.start);
        }
        if let Some(moving) = now.filter(|_| !is_same) {
            self.begin_moving(moving.instance, moving.start.1);
        }
        if let Some((instance, place)) = place {
            self.show_at(instance, place, false);
        }
        Ok(out)
    }

    /// The first pick of an alignment: it selects what moves.
    fn begin_moving(&mut self, instance: u32, pose: Pose) {
        let before = self.edit().ok();
        let before = before.and_then(|e| e.selected.replace(instance));
        if before != Some(instance) {
            let event = AssemblyEvent::Selected(Some(instance));
            self.tools.editor.events.push(event);
        }
        self.tools
            .editor
            .events
            .push(AssemblyEvent::Began { instance, pose });
    }

    /// Ends the alignment under way as cancelled and stays in align mode. Tells whether there was one.
    pub(super) fn cancel_alignment(&mut self) -> bool {
        let dropped = self.align_step(|session, _| {
            let had = session.moving().is_some();
            session.drop_picks();
            had
        });
        dropped.unwrap_or(false)
    }

    /// Something that an alignment looks at has changed.
    pub(super) fn align_again_after_change(&mut self) {
        // Outside of align mode there is nothing to do.
        let _ = self.align_step(AlignSession::refresh);
    }

    /// Another scene is shown.
    pub(super) fn align_in_other_scene(&mut self) {
        let Tool::Align(session) = &mut self.tools.on else {
            return;
        };
        if session.scene_replaced(&self.data)
            && let (Some(moving), Some((instance, shown))) = (session.moving(), session.place())
        {
            self.carry(instance, moving.start, shown);
        }
        self.align_again_after_change();
    }

    /// Align mode while it is on: the options, what was picked and where the instance goes.
    pub fn align_state(&self) -> Option<AlignState> {
        let Tool::Align(session) = &self.tools.on else {
            return None;
        };
        Some(session.state(&self.data, &self.tools.finder.features))
    }

    /// The features that can be picked next: those of every instance that can be moved, or those that
    /// can have the [`Relation`](crate::assembly::Relation) of the options with the source, of all other
    /// instances. Only what is shown and what can be aligned.
    ///
    /// # Errors
    /// [`AssemblyError::Off`] and [`AssemblyError::Incomplete`] outside of align mode.
    pub fn eligible_features(&mut self) -> Result<Vec<Feature>, AssemblyError> {
        self.ask_session(|session, stage| session.eligible(stage))?
    }

    /// Chooses a feature, as a click on it does. The first one becomes the source: its instance is the
    /// one that moves, and is selected. After that, one of another instance becomes the target and one of
    /// the moving instance the source, in place of an earlier one. With both the instance is shown where
    /// it goes.
    ///
    /// # Errors
    /// What was chosen before stays with every one of these.
    /// - [`AssemblyError::Off`] and [`AssemblyError::Incomplete`] outside of align mode.
    /// - [`AssemblyError::Locked`], [`AssemblyError::Fixed`] and [`AssemblyError::NotRigid`] for a source
    ///   on an instance that cannot be moved.
    /// - [`AssemblyError::Hidden`] when the part it is on is not shown.
    /// - [`AssemblyError::Unsupported`] and [`AssemblyError::Ambiguous`] for a shape that cannot be used,
    ///   and [`AssemblyError::Incompatible`] for two that cannot have the relation of the options.
    /// - [`AssemblyError::Stale`] and the others of
    ///   [`Features::get`](crate::assembly::Features::get).
    pub fn align_pick(&mut self, id: FeatureId) -> Result<AlignStep, AssemblyError> {
        self.align_step(|session, stage| session.pick(stage, id))?
    }

    /// Goes back to a step: the source or the target is chosen again, and what comes after it. The next
    /// source can be on any instance, and the gesture of the one before ends as cancelled.
    ///
    /// # Errors
    /// [`AssemblyError::Off`] and [`AssemblyError::Incomplete`] outside of align mode.
    pub fn align_again(&mut self, step: AlignStep) -> Result<(), AssemblyError> {
        self.align_step(|session, _| session.again(step))
    }

    /// Sets the relation, the offset and the direction. They can change at any step, hold for the
    /// alignments that follow too, and the instance is shown accordingly. When the two features cannot
    /// have the relation, they stay chosen and
    /// [`AlignPicks::Both`](crate::assembly::AlignPicks::Both) says so.
    ///
    /// # Errors
    /// [`AssemblyError::Off`] and [`AssemblyError::Incomplete`] outside of align mode,
    /// [`AssemblyError::Range`] for an offset that is not finite. Nothing is changed then.
    pub fn set_alignment(&mut self, how: Alignment) -> Result<(), AssemblyError> {
        self.align_step(|session, stage| session.set(stage, how))?
    }

    /// Ends the alignment with the instance where it is shown, and tells the host once. It stays there
    /// when the target moves later. Align mode stays on for the next one, with nothing picked and the
    /// same options.
    ///
    /// # Errors
    /// [`AssemblyError::Off`], [`AssemblyError::Incomplete`] without a source and a target, and the
    /// reason when they give no result. [`AssemblyError::Locked`] when the instance was locked since it
    /// was picked: then it goes back.
    pub fn apply_align(&mut self) -> Result<Pose, AssemblyError> {
        let (moving, pose) = self.session()?.result()?;
        if let Err(problem) = self.free(moving.instance) {
            self.align_again_after_change();
            return Err(problem);
        }
        let session = self.session()?;
        session.drop_picks();
        session.hovered = None;
        self.commit(moving.instance, moving.start);
        Ok(pose)
    }
}
