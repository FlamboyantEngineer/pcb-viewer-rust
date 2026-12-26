//! The steps of aligning one instance with another: what was picked and what follows from it.
//!
//! This knows the scene and its features and no view. Whoever shows the scene asks [`Session::moving`]
//! and [`Session::place`] after each step and moves the instance there.

use std::collections::{BTreeSet, HashSet};

use ecad_field::Transform;

use super::{
    AlignPicks, AlignState, AlignStep, Alignment, AssemblyError, Feature, FeatureId, Features,
    MovingPick, Pose, align,
};
use crate::scene3d::{CpuMesh, Looks, MeshId, Scene3dData};

/// The part of an alignment that its source decides.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moving {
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

/// What the steps of an alignment look at.
pub(crate) struct Stage<'a> {
    pub scene: &'a Scene3dData,
    pub features: &'a mut Features,
    pub locked: &'a BTreeSet<u32>,
    pub looks: &'a Looks,
}

impl Stage<'_> {
    fn free(&self, instance: u32) -> Result<Pose, AssemblyError> {
        let pose = self.scene.movable(instance)?;
        if self.locked.contains(&instance) {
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

/// Align mode while it is on.
#[derive(Debug, Default)]
pub(crate) struct Session {
    picks: Picks,
    how: Alignment,
    pub problem: Option<AssemblyError>,
}

impl Session {
    /// What moves, once there is a source.
    pub fn moving(&self) -> Option<Moving> {
        match self.picks {
            Picks::None => None,
            Picks::Source(moving) | Picks::Both { moving, .. } => Some(moving),
        }
    }

    /// The instance that moves and where it is to be shown: where it goes, or where it was while there
    /// is no result.
    pub fn place(&self) -> Option<(u32, (Transform, Pose))> {
        let moving = self.moving()?;
        let goes = match self.picks {
            Picks::Both { result, .. } => result.ok(),
            Picks::None | Picks::Source(_) => None,
        };
        let goes = goes.and_then(|pose| Some((pose.transform().ok()?, pose)));
        Some((moving.instance, goes.unwrap_or(moving.start)))
    }

    /// What moves and where it goes.
    ///
    /// # Errors
    /// Why there is no result, [`AssemblyError::Incomplete`] while something was not picked.
    pub fn result(&self) -> Result<(Moving, Pose), AssemblyError> {
        match self.picks {
            Picks::None | Picks::Source(_) => Err(AssemblyError::Incomplete),
            Picks::Both { moving, result, .. } => result.map(|pose| (moving, pose)),
        }
    }

    /// Forgets the source and the target. The options stay.
    pub fn drop_picks(&mut self) {
        self.picks = Picks::None;
        self.problem = None;
    }

    /// What was picked, with the features where they are in `scene`. Each step has looked at them, so
    /// `features` knows them.
    pub fn state(
        &self,
        scene: &Scene3dData,
        features: &Features,
        hovered: Option<Feature>,
    ) -> AlignState {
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
            hovered: hovered.and_then(|f| get(f.id)),
            problem: self.problem,
            picks: picks.unwrap_or(AlignPicks::None),
        }
    }

    /// The features that can be picked next on meshes that are `seen`: those of every instance that can
    /// be moved, or those that can have the relation with the source, of all other instances.
    pub fn eligible(
        &self,
        stage: &mut Stage<'_>,
        seen: impl Fn(&CpuMesh) -> bool,
    ) -> Result<Vec<Feature>, AssemblyError> {
        let source = match self.moving() {
            Some(moving) => Some(stage.features.get(stage.scene, moving.source)?),
            None => None,
        };
        // There can be a thousand features to each of a thousand meshes.
        let meshes = stage.scene.meshes.iter().filter(|m| seen(m));
        let seen: HashSet<MeshId> = meshes.map(|m| m.id).collect();
        let mut out = Vec::new();
        for instance in stage.scene.instances() {
            let is_asked = match source {
                None => stage.free(instance).is_ok(),
                Some(source) => instance != source.id.mesh.instance,
            };
            if !is_asked || !stage.looks.shows(instance) {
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

    /// Takes a feature as the source or the target. When it cannot be used the picks before stay, and
    /// the reason is kept.
    pub fn pick(
        &mut self,
        stage: &mut Stage<'_>,
        id: FeatureId,
        seen: impl Fn(&CpuMesh) -> bool,
    ) -> Result<AlignStep, AssemblyError> {
        let picked = self.picked(stage, id, seen);
        self.problem = picked.err();
        self.picks = picked?;
        Ok(match self.picks {
            Picks::None => AlignStep::Source,
            Picks::Source(_) => AlignStep::Target,
            Picks::Both { .. } => AlignStep::Ready,
        })
    }

    fn picked(
        &self,
        stage: &mut Stage<'_>,
        id: FeatureId,
        seen: impl Fn(&CpuMesh) -> bool,
    ) -> Result<Picks, AssemblyError> {
        let feature = stage.features.get(stage.scene, id)?;
        let is_seen = |id: &MeshId| stage.scene.mesh(*id).is_some_and(&seen);
        let is_there = stage.looks.shows(id.mesh.instance);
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
    pub fn set(&mut self, stage: &mut Stage<'_>, how: Alignment) -> Result<(), AssemblyError> {
        if !how.offset.is_finite() {
            return Err(AssemblyError::Range);
        }
        self.how = how;
        self.problem = None;
        self.solve_again(stage);
        Ok(())
    }

    fn solve_again(&mut self, stage: &mut Stage<'_>) {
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
    /// along. Tells whether the instance still began where it did.
    pub fn scene_replaced(&mut self, scene: &Scene3dData) -> bool {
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
    pub fn refresh(&mut self, stage: &mut Stage<'_>) {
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
