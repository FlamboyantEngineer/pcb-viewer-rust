//! The steps of aligning one instance with another: what was picked and what follows from it.
//!
//! This knows the scene and its features and no view. Whoever shows the scene asks
//! [`AlignSession::moving`] and [`AlignSession::place`] after each step and moves the instance there.

use std::collections::{BTreeSet, HashSet};

use ecad_field::Transform;

use super::{
    AlignPicks, AlignState, AlignStep, Alignment, AssemblyError, Feature, FeatureId, Features,
    MovingPick, Pose, align,
};
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// The part of an alignment that its source decides.
#[derive(Debug, Clone, Copy)]
pub struct Moving {
    pub instance: u32,
    /// Where it was before.
    pub start: (Transform, Pose),
    source: FeatureId,
}

#[derive(Debug, Clone, Copy, Default)]
enum Picks {
    #[default]
    None,
    Source(Moving),
    Both {
        moving: Moving,
        target: FeatureId,
        result: Result<Pose, AssemblyError>,
    },
}

/// What a user can see of a scene. It is asked with an instance alone for what has no mesh of its own.
type IsShown<'a> = dyn Fn(u32, Option<&CpuMesh>) -> bool + 'a;

/// What the steps of an [`AlignSession`] look at: the scene as it is now, and what of it may be used.
pub struct AlignStage<'a> {
    scene: &'a Scene3dData,
    features: &'a mut Features,
    locked: Option<&'a BTreeSet<u32>>,
    is_shown: Option<&'a IsShown<'a>>,
}

impl<'a> AlignStage<'a> {
    /// All of a scene. `features` keeps what was found in it, so give the same ones each time.
    pub fn new(scene: &'a Scene3dData, features: &'a mut Features) -> Self {
        Self {
            scene,
            features,
            locked: None,
            is_shown: None,
        }
    }

    /// Holds instances in place. They can be aligned with and do not move.
    #[must_use]
    pub fn with_locked(mut self, locked: &'a BTreeSet<u32>) -> Self {
        self.locked = Some(locked);
        self
    }

    /// Leaves out what is not shown. `is_shown` is asked for an instance as a whole, with `None`, and for
    /// each of its meshes.
    #[must_use]
    pub fn with_shown(mut self, is_shown: &'a IsShown<'a>) -> Self {
        self.is_shown = Some(is_shown);
        self
    }

    fn shows(&self, instance: u32, mesh: Option<&CpuMesh>) -> bool {
        self.is_shown
            .is_none_or(|is_shown| is_shown(instance, mesh))
    }

    fn free(&self, instance: u32) -> Result<Pose, AssemblyError> {
        let pose = self.scene.movable(instance)?;
        if self.locked.is_some_and(|l| l.contains(&instance)) {
            return Err(AssemblyError::Locked);
        }
        Ok(pose)
    }

    /// Where the instance goes for its source to be aligned with a target.
    fn solve(
        &mut self,
        moving: &Moving,
        target: FeatureId,
        how: Alignment,
    ) -> Result<Pose, AssemblyError> {
        // Always from the start, so that trying one thing after the other leaves no trace.
        let (place, pose) = &moving.start;
        let source = self.features.get_at(self.scene, moving.source, place)?;
        let target = self.features.get(self.scene, target)?;
        let pivot = self.scene.instance_pivot(moving.instance);
        let pivot = place.point(pivot.unwrap_or_default());
        align(pose, pivot, &source.shape, &target.shape, how)
    }
}

/// The steps of aligning instances, one alignment after the other. Align mode of
/// `Scene3dView` is made of these, and a program without a window can take them too.
///
/// The session changes no scene: [`Self::solve`] says where the instance goes. After anything else in the
/// scene has changed call [`Self::refresh`].
///
/// ```
/// # use ecad_scene::Scene3dData;
/// # use ecad_scene::assembly::{AlignSession, AlignStage, AssemblyError, FeatureId, Features};
/// /// Puts the instance of `source` on `target`.
/// fn mate(
///     scene: &mut Scene3dData,
///     [source, target]: [FeatureId; 2],
/// ) -> Result<(), AssemblyError> {
///     let mut features = Features::default();
///     let mut stage = AlignStage::new(scene, &mut features);
///     let mut session = AlignSession::default();
///     session.pick(&mut stage, source)?;
///     session.pick(&mut stage, target)?;
///     let (instance, pose) = session.solve()?;
///     scene.set_instance_pose(instance, pose)
/// }
/// ```
#[derive(Debug, Default)]
pub struct AlignSession {
    picks: Picks,
    how: Alignment,
    #[doc(hidden)]
    pub problem: Option<AssemblyError>,
    /// The feature under the pointer, where there is one.
    #[doc(hidden)]
    pub hovered: Option<Feature>,
}

impl AlignSession {
    /// What moves, once there is a source.
    #[doc(hidden)]
    pub fn moving(&self) -> Option<Moving> {
        match self.picks {
            Picks::None => None,
            Picks::Source(moving) | Picks::Both { moving, .. } => Some(moving),
        }
    }

    /// The instance that moves and where it is to be shown, as a transform and as a pose: where it goes, or where
    /// it was while there is no result. Ask after each step, and before one: an instance that was shown elsewhere
    /// and is not named any more goes back to where its [`MovingPick::from`] was.
    pub fn place(&self) -> Option<(u32, (Transform, Pose))> {
        let moving = self.moving()?;
        let goes = match self.picks {
            Picks::Both { result, .. } => result.ok(),
            Picks::None | Picks::Source(_) => None,
        };
        let goes = goes.and_then(|pose| Some((pose.transform().ok()?, pose)));
        Some((moving.instance, goes.unwrap_or(moving.start)))
    }

    /// The instance that moves and where it goes.
    ///
    /// # Errors
    /// Why there is no result, [`AssemblyError::Incomplete`] while something was not picked.
    pub fn solve(&self) -> Result<(u32, Pose), AssemblyError> {
        self.result().map(|(moving, pose)| (moving.instance, pose))
    }

    /// The same with where it was.
    #[doc(hidden)]
    pub fn result(&self) -> Result<(Moving, Pose), AssemblyError> {
        match self.picks {
            Picks::None | Picks::Source(_) => Err(AssemblyError::Incomplete),
            Picks::Both { moving, result, .. } => result.map(|pose| (moving, pose)),
        }
    }

    /// Forgets the source and the target, and tells whether there were any. The options stay.
    pub fn cancel(&mut self) -> bool {
        self.problem = None;
        !matches!(std::mem::take(&mut self.picks), Picks::None)
    }

    /// The options, what was picked and where the instance goes, with the features where they are in
    /// `scene`. Each step has looked at them, so the `features` of its stage know them.
    pub fn state(&self, scene: &Scene3dData, features: &Features) -> AlignState {
        let get = |id: FeatureId| features.known(scene, id).ok();
        let pick = |moving: Moving| {
            Some(MovingPick {
                instance: moving.instance,
                from: moving.start.1,
                source: get(moving.source)?,
            })
        };
        let picks = match self.picks {
            Picks::None => None,
            Picks::Source(moving) => pick(moving).map(AlignPicks::Source),
            Picks::Both {
                moving,
                target,
                result,
            } => pick(moving).and_then(|moving| {
                let target = get(target)?;
                Some(AlignPicks::Both {
                    moving,
                    target,
                    result,
                })
            }),
        };
        AlignState {
            how: self.how,
            hovered: self.hovered.and_then(|f| get(f.id)),
            problem: self.problem,
            picks: picks.unwrap_or(AlignPicks::None),
        }
    }

    /// The features that can be picked next: those of every instance that can be moved, or those that can
    /// have the relation with the source, of all other instances.
    ///
    /// # Errors
    /// Those of [`Features::all`].
    pub fn eligible(&self, stage: &mut AlignStage<'_>) -> Result<Vec<Feature>, AssemblyError> {
        let source = match self.moving() {
            Some(moving) => Some(stage.features.get(stage.scene, moving.source)?),
            None => None,
        };
        // There can be a thousand features to each of a thousand meshes.
        let meshes = stage.scene.meshes.iter();
        let meshes = meshes.filter(|m| stage.shows(m.id.instance, Some(m)));
        let seen: HashSet<MeshId> = meshes.map(|m| m.id).collect();
        let mut out = Vec::new();
        for instance in stage.scene.instances() {
            let is_asked = match source {
                None => stage.free(instance).is_ok(),
                Some(source) => instance != source.id.mesh.instance,
            };
            if !is_asked || !stage.shows(instance, None) {
                continue;
            }
            let all = match stage.features.all(stage.scene, instance) {
                Ok(all) => all,
                // A scaled one has none.
                Err(AssemblyError::NotRigid) => continue,
                Err(e) => return Err(e),
            };
            let goes = |f: &Feature| match source {
                None => f.shape.usable().is_ok(),
                Some(source) => {
                    let relation = self.how.relation.between(&source.shape, &f.shape);
                    relation.is_ok()
                }
            };
            let is_seen =
                |f: &Feature| (stage.features).is_on(stage.scene, f.id, |id| seen.contains(id));
            out.extend(all.into_iter().filter(|f| goes(f) && is_seen(f)));
        }
        Ok(out)
    }

    /// Takes a feature: the first one as the source, one of another instance after that as the target, and
    /// one of the instance that moves as another source. When it cannot be used the picks before stay, and
    /// [`AlignState::problem`] keeps the reason.
    ///
    /// # Errors
    /// Those of `Scene3dView::align_pick`.
    pub fn pick(
        &mut self,
        stage: &mut AlignStage<'_>,
        id: FeatureId,
    ) -> Result<AlignStep, AssemblyError> {
        let picked = self.picked(stage, id);
        self.problem = picked.err();
        self.picks = picked?;
        Ok(match self.picks {
            Picks::None => AlignStep::Source,
            Picks::Source(_) => AlignStep::Target,
            Picks::Both { .. } => AlignStep::Ready,
        })
    }

    fn picked(&self, stage: &mut AlignStage<'_>, id: FeatureId) -> Result<Picks, AssemblyError> {
        let feature = stage.features.get(stage.scene, id)?;
        let is_seen = |id: &MeshId| {
            let mesh = stage.scene.mesh(*id);
            mesh.is_some_and(|m| stage.shows(id.instance, Some(m)))
        };
        let is_there = stage.shows(id.mesh.instance, None);
        if !is_there || !stage.features.is_on(stage.scene, id, is_seen) {
            return Err(AssemblyError::Hidden);
        }
        feature.shape.usable()?;
        let instance = id.mesh.instance;
        let (moving, target) = match self.picks {
            Picks::None => {
                let start = (
                    stage.scene.instance_transform(instance),
                    stage.free(instance)?,
                );
                let source = id;
                return Ok(Picks::Source(Moving {
                    instance,
                    start,
                    source,
                }));
            }
            Picks::Source(moving) if moving.instance == instance => {
                return Ok(Picks::Source(Moving {
                    source: id,
                    ..moving
                }));
            }
            Picks::Both { moving, target, .. } if moving.instance == instance => (
                Moving {
                    source: id,
                    ..moving
                },
                target,
            ),
            Picks::Source(moving) | Picks::Both { moving, .. } => (moving, id),
        };
        let result = Ok(stage.solve(&moving, target, self.how)?);
        Ok(Picks::Both {
            moving,
            target,
            result,
        })
    }

    /// Goes back to a step.
    pub fn again(&mut self, step: AlignStep) {
        self.problem = None;
        self.picks = match (step, self.picks) {
            (AlignStep::Source, _) => Picks::None,
            (AlignStep::Target, Picks::Both { moving, .. }) => Picks::Source(moving),
            (_, picks) => picks,
        };
    }

    /// Takes other options.
    ///
    /// # Errors
    /// [`AssemblyError::Range`] for an offset that is not finite.
    pub fn set(&mut self, stage: &mut AlignStage<'_>, how: Alignment) -> Result<(), AssemblyError> {
        if !how.offset.is_finite() {
            return Err(AssemblyError::Range);
        }
        self.how = how;
        self.problem = None;
        self.solve_again(stage);
        Ok(())
    }

    fn solve_again(&mut self, stage: &mut AlignStage<'_>) {
        if let Picks::Both {
            moving,
            target,
            result,
        } = &mut self.picks
        {
            *result = stage.solve(moving, *target, self.how);
        }
    }

    /// Another scene is shown. It decides where the instance was, unless it only carries the preview
    /// along. Tells whether the instance still began where it did. [`Self::refresh`] comes after it.
    pub fn scene_replaced(&mut self, scene: &Scene3dData) -> bool {
        self.hovered = None;
        let shown = self.place().map(|(_, (_, pose))| pose);
        let (Picks::Source(moving) | Picks::Both { moving, .. }) = &mut self.picks else {
            return true;
        };
        let instance = moving.instance;
        match scene.movable(instance) {
            Ok(pose) if scene.before_gesture(instance).is_none() && shown != Some(pose) => {
                moving.start = (scene.instance_transform(instance), pose);
                false
            }
            Ok(_) | Err(_) => true,
        }
    }

    /// Something else than the alignment changed. Drops what is gone, or was locked, and works out the
    /// rest again.
    pub fn refresh(&mut self, stage: &mut AlignStage<'_>) {
        let Some(moving) = self.moving() else {
            return;
        };
        let mut is_gone = |id: FeatureId| stage.features.get(stage.scene, id).is_err();
        if is_gone(moving.source) {
            self.picks = Picks::None;
            self.problem = Some(AssemblyError::Stale);
        } else if let Picks::Both { target, .. } = self.picks
            && is_gone(target)
        {
            self.picks = Picks::Source(moving);
            self.problem = Some(AssemblyError::Stale);
        }
        if self.moving().is_some()
            && let Err(e) = stage.free(moving.instance)
        {
            self.picks = Picks::None;
            self.problem = Some(e);
        }
        self.solve_again(stage);
    }
}
