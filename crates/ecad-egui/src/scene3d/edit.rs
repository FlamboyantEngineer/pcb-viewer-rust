//! Assembly editing: which instance is selected, the drag of a handle and the steps of an alignment.
//!
//! A drag and an alignment are both a gesture: they begin, show poses and end once, as committed or as
//! cancelled. The scene of the view always has the pose that is shown, so all that draws or picks it
//! agrees.

use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, scaled, sub};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{
    Align2, Color32, CursorIcon, FontId, Key, Modifiers, Painter, Pos2, Rect, Response, Shape,
    Stroke, Ui, Vec2, vec2,
};

use super::gizmo::{Hold, along_segment, box_lines};
use super::instance::corners;
use super::{Filter, Handle, MeshId, PickKey, Remembered, Scene3dView};
use crate::assembly::{
    Alignment, AssemblyError, Drawn, Feature, FeatureId, FeatureKind, FeaturePart, Features,
    LengthUnit, Pose, Snap, SuppliedFeature, align, is_body, trimmed,
};

/// How near to an edge the pointer finds it, in points: while faces can be found too, and alone.
const EDGE_REACH: [f32; 2] = [6.0, 11.0];
/// How many edges under the pointer are looked at for one that nothing hides.
const TRIED: usize = 16;
/// An edge this far behind the surface before it is still seen, in millimetres: coatings lie over the
/// rims of a board.
const BEHIND: f64 = 0.3;
/// How far beside a rim or a thin part a click still takes it, in points.
const CLICK_REACH: f32 = 5.0;

const SELECTED: Color32 = Color32::from_rgb(0x4d, 0xc3, 0xff);
const SOURCE: Color32 = Color32::from_rgb(0x36, 0xd6, 0xe7);
const TARGET: Color32 = Color32::from_rgb(0xff, 0x9f, 0x43);
const HOVER: Color32 = Color32::from_rgb(0xff, 0xf0, 0x8a);
const DARK: Color32 = Color32::from_black_alpha(190);

/// Which features the pointer finds in align mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum FeatureFilter {
    /// Faces, and edges near the pointer.
    #[default]
    All,
    /// Faces only.
    Faces,
    /// Edges only.
    Edges,
}

/// What a host sets for assembly editing. It takes effect at once and moves nothing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AssemblySettings {
    /// The unit of what is written on the screen and of the drag step.
    pub unit: LengthUnit,
    /// The steps of a drag.
    pub snap: Snap,
    /// The instances that stay where they are. They can be selected and aligned with. A gesture that
    /// moves one ends as cancelled when it is locked.
    pub locked: BTreeSet<u32>,
    /// What the pointer finds in align mode. [`Scene3dView::align_pick`] takes any feature.
    pub filter: FeatureFilter,
}

/// What happened in assembly editing.
///
/// `Began`, any number of `Previewed`, then one of `Committed` and `Cancelled` make a gesture, a drag
/// of a handle or an alignment. A commit is one step for an undo history. What a host does itself with
/// [`Scene3dView::select_instance`] and [`Scene3dView::set_instance_pose`] is not told back to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AssemblyEvent {
    /// A click selected an instance, or none on empty space. Also when the selected one is gone.
    Selected(Option<u32>),
    /// A gesture began at this pose. An alignment does with its source, which tells what moves.
    Began {
        /// The instance.
        instance: u32,
        /// Where it is.
        pose: Pose,
    },
    /// The instance is shown at another pose.
    Previewed {
        /// The instance.
        instance: u32,
        /// Where it is shown.
        pose: Pose,
    },
    /// The gesture ended and the instance stays where it is.
    Committed {
        /// The instance.
        instance: u32,
        /// Where it was before.
        from: Pose,
        /// Where it is now.
        to: Pose,
    },
    /// The gesture ended without a change, by Escape, by the host, or because nothing was moved.
    Cancelled {
        /// The instance.
        instance: u32,
        /// Where it is again.
        pose: Pose,
    },
    /// A face or an edge was clicked that cannot be taken. Those chosen before stay.
    Refused(AssemblyError),
}

/// What an alignment waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AlignStep {
    /// A face or an edge of the instance that is to move.
    Source,
    /// A face or an edge of another instance.
    Target,
    /// Both are there and the result is shown. It can be applied.
    Ready,
}

/// An alignment under way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlignState {
    /// The instance that moves: the one that the source is on.
    pub instance: Option<u32>,
    /// What it waits for.
    pub step: AlignStep,
    /// The feature of the moving instance, where it is shown now.
    pub source: Option<Feature>,
    /// The feature it is aligned with.
    pub target: Option<Feature>,
    /// The feature under the pointer.
    pub hovered: Option<Feature>,
    /// Offset and direction.
    pub how: Alignment,
    /// Where the instance was.
    pub from: Option<Pose>,
    /// Where it goes. It is shown there.
    pub proposal: Option<Pose>,
    /// Why the last pick or option was refused.
    pub problem: Option<AssemblyError>,
}

/// A drag of a handle under way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DragState {
    /// The instance that moves.
    pub instance: u32,
    /// The handle.
    pub handle: Handle,
    /// How far it has gone, in millimetres for an arrow and in degrees for an arc.
    pub travel: f64,
}

struct Drag {
    instance: u32,
    handle: Handle,
    start: (Transform, Pose),
    pivot: V3,
    hold: Hold,
    travel: f64,
    /// Where the instance is shown.
    shown: Pose,
    /// It has ended while the button is still down. The rest of the way belongs to nobody.
    over: bool,
}

/// The part of an alignment that its source decides.
#[derive(Clone, Copy)]
struct Moving {
    instance: u32,
    start: (Transform, Pose),
    source: FeatureId,
}

#[derive(Default)]
struct Session {
    moving: Option<Moving>,
    /// Only while something moves.
    target: Option<FeatureId>,
    how: Alignment,
    proposal: Option<Pose>,
    problem: Option<AssemblyError>,
}

/// What the pointer found and all that it depends on.
type LastFound = Remembered<(PickKey, FeatureFilter), Found>;
pub(super) type Found = Result<Option<Feature>, AssemblyError>;

/// What a picture of a feature on the screen depends on beside the feature: the view, where the
/// instances are and the colour.
type PaintKey = ((Rect, [f32; 16]), u64, Color32);

struct Picture {
    id: FeatureId,
    drawn: Arc<Drawn>,
    painted: Remembered<PaintKey, Arc<[Shape]>>,
}

/// How many pictures are kept: the source, the target, the one under the pointer, or some picks.
const PICTURES: usize = 16;

/// Finds the faces and edges of the scene, also while assembly editing is off.
#[derive(Default)]
pub(super) struct Finder {
    pub features: Features,
    last: LastFound,
    /// Those of the features that are painted, the last used at the end.
    pictures: Vec<Picture>,
}

impl Finder {
    /// Forgets what was found in features that are others now.
    fn features_changed(&mut self) {
        self.pictures.clear();
        self.last.forget();
    }
}

#[cfg(test)]
thread_local! {
    /// How many points [`Scene3dView::nearest_on`] has put on the screen.
    static SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The state of assembly editing while it is on.
#[derive(Default)]
pub(super) struct Editing {
    selected: Option<u32>,
    /// In the frames of the instances.
    pivots: BTreeMap<u32, V3>,
    hot: Option<Handle>,
    drag: Option<Drag>,
    align: Option<Session>,
    hovered: Option<Feature>,
    /// Whether a text field had the focus in the frame before. Escape takes it away before the view is
    /// shown, and is meant for that field.
    was_typing: bool,
}

impl Scene3dView {
    /// Turns assembly editing on or off. It is off at first, and the view then behaves as if there were
    /// none. While it is on, a click selects the instance it hits, and the selected one has handles.
    /// Turning it off cancels a gesture and forgets the selection and the pivots.
    pub fn set_assembly_editing(&mut self, on: bool) {
        if !on {
            self.cancel_gesture();
            self.editing = None;
        } else if self.editing.is_none() {
            self.editing = Some(Box::default());
        }
    }

    /// Whether assembly editing is on.
    pub fn is_assembly_editing(&self) -> bool {
        self.editing.is_some()
    }

    fn edit(&mut self) -> Result<&mut Editing, AssemblyError> {
        self.editing.as_deref_mut().ok_or(AssemblyError::Off)
    }

    /// The selected instance.
    pub fn selected_instance(&self) -> Option<u32> {
        self.editing.as_ref()?.selected
    }

    /// Selects an instance, also a locked one, or none.
    ///
    /// # Errors
    /// [`AssemblyError::Off`], [`AssemblyError::UnknownInstance`], and [`AssemblyError::Busy`] during a
    /// gesture.
    pub fn select_instance(&mut self, instance: Option<u32>) -> Result<(), AssemblyError> {
        let is_there = instance.is_none_or(|i| self.data.instance_revision(i).is_some());
        let is_busy = self.is_busy();
        let editing = self.edit()?;
        if !is_there {
            return Err(AssemblyError::UnknownInstance);
        }
        if is_busy && editing.selected != instance {
            return Err(AssemblyError::Busy);
        }
        editing.selected = instance;
        Ok(())
    }

    /// Whether an instance can be moved now.
    fn free(&self, instance: u32) -> Result<Pose, AssemblyError> {
        let pose = self.data.movable(instance)?;
        if self.assembly.locked.contains(&instance) {
            return Err(AssemblyError::Locked);
        }
        Ok(pose)
    }

    /// Moves an instance to a pose, exactly as given and in no step. The geometry and the handles follow
    /// in the next frame. A pose that it has already is nothing new, so a host may write back what
    /// [`AssemblyEvent::Previewed`] told it. This works with assembly editing on and off.
    ///
    /// # Errors
    /// [`AssemblyError::Locked`], [`AssemblyError::Busy`] for the instance that a gesture moves, and
    /// those of [`Scene3dData::set_instance_pose`](super::Scene3dData::set_instance_pose).
    pub fn set_instance_pose(&mut self, instance: u32, pose: Pose) -> Result<(), AssemblyError> {
        if self.data.movable(instance)? == pose {
            return Ok(());
        }
        self.free(instance)?;
        if self.moving() == Some(instance) {
            return Err(AssemblyError::Busy);
        }
        Arc::make_mut(&mut self.data).set_instance_pose(instance, pose)?;
        self.instances_moved();
        // What it is aligned with may just have moved.
        self.solve_again();
        Ok(())
    }

    /// Where the handles of an instance are and what an arc turns it about, in the frame of the instance.
    /// It is the origin at first, in the middle of a board. The pose stays that of the origin.
    ///
    /// # Errors
    /// [`AssemblyError::Off`], [`AssemblyError::UnknownInstance`], [`AssemblyError::Range`], and
    /// [`AssemblyError::Busy`] for the instance that a gesture moves.
    pub fn set_pivot(&mut self, instance: u32, pivot: V3) -> Result<(), AssemblyError> {
        let is_there = self.data.instance_revision(instance).is_some();
        let is_moving = self.moving() == Some(instance);
        let editing = self.edit()?;
        if !is_there {
            return Err(AssemblyError::UnknownInstance);
        }
        if !pivot.iter().all(|v| v.is_finite()) {
            return Err(AssemblyError::Range);
        }
        if is_moving {
            return Err(AssemblyError::Busy);
        }
        editing.pivots.insert(instance, pivot);
        Ok(())
    }

    /// The pivot of an instance in the scene.
    pub fn pivot(&self, instance: u32) -> Option<V3> {
        self.data.instance_revision(instance)?;
        let own = self.own_pivot(instance);
        Some(self.data.instance_transform(instance).point(own))
    }

    fn own_pivot(&self, instance: u32) -> V3 {
        let pivots = self.editing.as_ref().map(|e| &e.pivots);
        let own = pivots.and_then(|p| p.get(&instance));
        own.copied().unwrap_or_default()
    }

    /// The instance that a gesture moves.
    fn moving(&self) -> Option<u32> {
        let editing = self.editing.as_ref()?;
        let drag = editing.drag.as_ref().filter(|d| !d.over);
        let align = editing.align.as_ref().and_then(|a| a.moving);
        drag.map(|d| d.instance).or(align.map(|m| m.instance))
    }

    fn is_busy(&self) -> bool {
        self.moving().is_some()
    }

    pub(super) fn is_aligning(&self) -> bool {
        self.editing.as_ref().is_some_and(|e| e.align.is_some())
    }

    /// The instance to tint. In align mode the faces are to be seen in their own colours.
    pub(super) fn tinted_instance(&self) -> Option<u32> {
        let editing = self.editing.as_ref().filter(|e| e.align.is_none());
        editing.and_then(|e| e.selected)
    }

    /// The drag under way.
    pub fn drag_state(&self) -> Option<DragState> {
        let drag = self.editing.as_ref()?.drag.as_ref().filter(|d| !d.over)?;
        Some(DragState {
            instance: drag.instance,
            handle: drag.handle,
            travel: drag.travel,
        })
    }

    /// A point of the screen where a handle of the selected instance can be taken hold of, as in the last
    /// frame. `None` when there are no handles or others lie over this one.
    pub fn handle_position(&self, handle: Handle) -> Option<Pos2> {
        let place = self.handles(self.last.0)?.place(handle)?;
        self.last.0.contains(place).then_some(place)
    }

    /// The handles, while there are any: none in align and Measure mode, where they would take the clicks
    /// that pick, beside the handles in the middle of a plane, and for what cannot be moved.
    fn handles(&self, rect: Rect) -> Option<super::gizmo::Gizmo> {
        if self.is_measuring() || self.plane_turns && self.plane_handle.is_some() {
            return None;
        }
        let editing = self.editing.as_ref().filter(|e| e.align.is_none())?;
        let instance = editing.selected?;
        self.free(instance).ok()?;
        self.gizmo(rect, self.pivot(instance)?)
    }

    /// Shows the moving instance somewhere. The smallest boxes are worked out at the end only.
    fn show_at(&mut self, instance: u32, (place, pose): (Transform, Pose), is_last: bool) {
        let before = self.data.instance_pose(instance);
        if before == Some(pose) && !is_last {
            return;
        }
        let data = Arc::make_mut(&mut self.data);
        if data.place_instance(instance, place, pose, is_last).is_err() {
            return;
        }
        self.instances_moved();
        if before != Some(pose) && !is_last {
            let event = AssemblyEvent::Previewed { instance, pose };
            self.assembly_events.push(event);
        }
    }

    fn preview(&mut self, instance: u32, pose: Pose) {
        if let Ok(place) = pose.transform() {
            self.show_at(instance, (place, pose), false);
        }
    }

    /// Ends a gesture where the instance is shown.
    fn commit(&mut self, instance: u32, start: (Transform, Pose)) {
        let Some(to) = self.data.instance_pose(instance) else {
            return;
        };
        if to == start.1 {
            self.revert(instance, start);
            return;
        }
        let place = self.data.instance_transform(instance);
        self.show_at(instance, (place, to), true);
        self.assembly_events.push(AssemblyEvent::Committed {
            instance,
            from: start.1,
            to,
        });
    }

    /// Ends a gesture where it began.
    fn revert(&mut self, instance: u32, start: (Transform, Pose)) {
        self.show_at(instance, start, true);
        self.assembly_events.push(AssemblyEvent::Cancelled {
            instance,
            pose: start.1,
        });
    }

    /// Ends a drag or an alignment and puts the instance back. Does nothing without one.
    pub fn cancel_gesture(&mut self) {
        let Some(editing) = self.editing.as_deref_mut() else {
            return;
        };
        if let Some(drag) = editing.drag.as_mut().filter(|d| !d.over) {
            drag.over = true;
            let (instance, start) = (drag.instance, drag.start);
            self.revert(instance, start);
        } else if let Some(session) = editing.align.take() {
            editing.hovered = None;
            if let Some(moving) = session.moving {
                self.revert(moving.instance, moving.start);
            }
        }
    }

    /// Another scene is shown. Its host has decided where its instances are.
    pub(super) fn scene_replaced(&mut self) {
        self.finder.features.retain(&self.data);
        self.finder.features_changed();
        let Some(editing) = self.editing.as_deref_mut() else {
            return;
        };
        editing.hovered = None;
        if let Some(drag) = editing.drag.as_mut().filter(|d| !d.over) {
            drag.over = true;
            let (instance, start, shown) = (drag.instance, drag.start, drag.shown);
            match self.data.instance_pose(instance).filter(|p| *p != shown) {
                Some(pose) => {
                    let event = AssemblyEvent::Cancelled { instance, pose };
                    self.assembly_events.push(event);
                }
                // A scene that was made from the one shown carries the preview along.
                None => self.revert(instance, start),
            }
        }
        let data = &self.data;
        let Some(editing) = self.editing.as_deref_mut() else {
            return;
        };
        if let Some(session) = &mut editing.align
            && let Some(moving) = &mut session.moving
        {
            let instance = moving.instance;
            if let Ok(pose) = data.movable(instance) {
                // As for a drag: where only the preview was carried along, the start stays.
                if session.proposal != Some(pose) {
                    moving.start = (data.instance_transform(instance), pose);
                }
            } else {
                let pose = moving.start.1;
                editing.align = None;
                let event = AssemblyEvent::Cancelled { instance, pose };
                self.assembly_events.push(event);
            }
        }
        if editing
            .selected
            .is_some_and(|i| data.instance_revision(i).is_none())
        {
            editing.selected = None;
            self.assembly_events.push(AssemblyEvent::Selected(None));
        }
        self.drop_gone();
        self.solve_again();
    }

    /// Drops the source and the target of the alignment that the instances no longer have. Without its
    /// source it begins anew.
    fn drop_gone(&mut self) {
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

    /// Gives the features the host knows of an instance, see [`Features::supply`]. This and asking for
    /// features works with assembly editing on and off. An alignment under way and dimensions follow the
    /// new shapes, and lose those that are gone.
    ///
    /// # Errors
    /// Those of [`Features::supply`].
    pub fn supply_features(
        &mut self,
        instance: u32,
        features: Vec<SuppliedFeature>,
    ) -> Result<(), AssemblyError> {
        (self.finder.features).supply(&self.data, instance, features)?;
        self.finder.features_changed();
        self.measuring.features_changed();
        if let Some(editing) = self.editing.as_deref_mut() {
            editing.hovered = None;
        }
        self.drop_gone();
        self.solve_again();
        Ok(())
    }

    /// All faces and edges of an instance, see [`Features::all`].
    ///
    /// # Errors
    /// Those of [`Features::all`].
    pub fn features(&mut self, instance: u32) -> Result<Vec<Feature>, AssemblyError> {
        self.finder.features.all(&self.data, instance)
    }

    /// A feature by its name, see [`Features::get`].
    ///
    /// # Errors
    /// Those of [`Features::get`].
    pub fn feature(&mut self, id: FeatureId) -> Result<Feature, AssemblyError> {
        self.finder.features.get(&self.data, id)
    }

    /// Whether a feature is on a part of the scene that is shown.
    pub(super) fn is_shown(&self, id: FeatureId, shown: &Filter) -> bool {
        self.is_on(id, |id| self.data.mesh(*id).is_some_and(|m| shown.has(m)))
    }

    /// Whether a feature is on a mesh that is seen.
    fn is_on(&self, id: FeatureId, seen: impl Fn(&MeshId) -> bool) -> bool {
        if !matches!(id.part, FeaturePart::Supplied(_)) {
            return seen(&id.mesh);
        }
        let meshes = self.finder.features.meshes_of(&self.data, id);
        // One that the host gave without triangles is on no part, so none can be hidden.
        meshes.is_empty() || meshes.iter().any(seen)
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
        out.retain(|f| f.shape.usable().is_ok() && self.is_on(f.id, |id| seen.contains(id)));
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
    /// - [`AssemblyError::Stale`] and the others of [`Features::get`].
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

    fn session(&mut self) -> Result<&mut Session, AssemblyError> {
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
    fn solve_again(&mut self) {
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

    /// The feature at a point of the last frame that a click there would take in align mode, with
    /// [`AssemblySettings::filter`]. Works without an alignment too.
    ///
    /// # Errors
    /// Why the surface there has no feature.
    pub fn feature_at(&mut self, at: Pos2) -> Result<Option<Feature>, AssemblyError> {
        let (rect, _) = self.last;
        if !rect.contains(at) {
            return Ok(None);
        }
        let shown = self.filter();
        self.feature_under(rect, &shown, at, self.assembly.filter)
    }

    /// The feature of any instance at a point of the screen, once the camera of the frame is known.
    pub(super) fn feature_under(
        &mut self,
        rect: Rect,
        shown: &Filter,
        at: Pos2,
        filter: FeatureFilter,
    ) -> Found {
        let key = (self.solid_key(rect, shown, at), filter);
        if let Some(found) = self.finder.last.get(&key) {
            return found;
        }
        let found = self.look_for(rect, shown, at, filter);
        self.finder.last.put(key, found)
    }

    fn look_for(&mut self, rect: Rect, shown: &Filter, at: Pos2, filter: FeatureFilter) -> Found {
        if filter != FeatureFilter::Faces {
            let reach = EDGE_REACH[usize::from(filter == FeatureFilter::Edges)];
            if let Some(id) = self.edge_at(rect, shown, at, reach) {
                return self.feature(id).map(Some);
            }
        }
        if filter == FeatureFilter::Edges {
            return Ok(None);
        }
        let Some(hit) = self.solid(rect, shown, at) else {
            return Ok(None);
        };
        // The face that a cut leaves is no part of the body.
        let (Some(mesh), false) = (hit.mesh, hit.cut_face) else {
            return Ok(None);
        };
        let features = &mut self.finder.features;
        let face = features.face_at(&self.data, mesh, hit.primitive, hit.world)?;
        Ok(self.is_shown(face.id, shown).then_some(face))
    }

    /// Screen position of a point and its depth, for a place between two of them.
    pub(super) fn seen_at(&self, p: V3) -> Option<(Pos2, f32)> {
        let (_, m) = self.last;
        let q = p.map(|v| v as f32);
        let w = m[3] * q[0] + m[7] * q[1] + m[11] * q[2] + m[15];
        Some((self.project(q)?, w))
    }

    /// The place of a line, given in the frame that `place` moves, that is nearest to a point of the
    /// screen, and how far it is from that.
    pub(super) fn nearest_on(&self, line: &[V3], place: &Transform, at: Pos2) -> Option<(f32, V3)> {
        let mut best: Option<(f32, V3)> = None;
        let mut before = None;
        for p in line {
            #[cfg(test)]
            SEEN.set(SEEN.get() + 1);
            let b = place.point(*p);
            let here = self.seen_at(b).map(|seen| (b, seen));
            if let (Some((a, (p, near))), Some((b, (q, far)))) = (before, here) {
                let (nearest, t) = along_segment(at, p, q);
                // Even steps on the screen are longer in space where it is farther.
                let part = t * near / ((1.0 - t) * far + t * near);
                let off = nearest.distance(at);
                if best.is_none_or(|(least, _)| off < least) {
                    best = Some((off, add(a, scaled(sub(b, a), f64::from(part)))));
                }
            }
            before = here;
        }
        best
    }

    /// The nearest edge to a point of the screen that nothing hides.
    fn edge_at(&mut self, rect: Rect, shown: &Filter, at: Pos2, reach: f32) -> Option<FeatureId> {
        /// Nearest place of an edge on the screen, how far it is from the pointer, and where it is.
        struct Near {
            off: f32,
            id: FeatureId,
            place: V3,
        }
        let mut near: Vec<Near> = Vec::new();
        let data = Arc::clone(&self.data);
        let mut features = std::mem::take(&mut self.finder.features);
        let mut look = |id: FeatureId, points: &[V3], place: &Transform, view: &Self| {
            if let Some((off, place)) = view.nearest_on(points, place, at)
                && off <= reach
            {
                near.push(Near { off, id, place });
            }
        };
        for instance in data.instances() {
            if data.instance_pose(instance).is_none() {
                continue;
            }
            let place = data.instance_transform(instance);
            let revision = data.instance_revision(instance).unwrap_or_default();
            for (part, lines) in features.given_edges(&data, instance) {
                let mesh = MeshId {
                    instance,
                    ..MeshId::default()
                };
                let id = FeatureId {
                    mesh,
                    revision,
                    part,
                };
                for line in lines {
                    look(id, line, &place, self);
                }
            }
            let meshes = data.meshes.iter().filter(|m| m.id.instance == instance);
            for mesh in meshes.filter(|m| is_body(m) && shown.has(m)) {
                let (low, high) = mesh.bounds;
                let (low, high) = (low.map(f64::from), high.map(f64::from));
                if !self.is_near(low, high, &Transform::IDENTITY, at, reach) {
                    continue;
                }
                let topology = features.topology(&data, mesh);
                let near = |low, high| self.is_near(low, high, &place, at, reach);
                for i in topology.edges_near(near) {
                    let edge = &topology.edges[i];
                    let id = FeatureId {
                        mesh: mesh.id,
                        revision,
                        part: FeaturePart::Edge(i as u32),
                    };
                    look(id, &edge.points, &place, self);
                }
            }
        }
        self.finder.features = features;
        // What the host gave stands for the edge found at the same place.
        let rank = |n: &Near| {
            let given = matches!(n.id.part, FeaturePart::Supplied(_));
            n.off - if given { 2.0 } else { 0.0 }
        };
        near.sort_by(|a, b| rank(a).total_cmp(&rank(b)));
        let frame = self.solid_frame();
        let surfaces = LazyCell::new(|| frame.candidates(&data, shown));
        near.into_iter().take(TRIED).find_map(|n| {
            let clip = data.mesh(n.id.mesh).and_then(|m| self.cuts.frame.of(m));
            if clip.is_some_and(|c| c.removes(n.place)) || !self.is_shown(n.id, shown) {
                return None;
            }
            let (grain, _) = self.grain_at(rect, n.place)?;
            self.sees(&surfaces, n.place, BEHIND + 2.0 * grain)
                .then_some(n.id)
        })
    }

    /// Whether a box in the frame that `place` moves comes within reach of a point of the screen.
    fn is_near(&self, low: V3, high: V3, place: &Transform, at: Pos2, reach: f32) -> bool {
        let mut around = Rect::NOTHING;
        for corner in corners(low, high) {
            let Some(seen) = self.seen(place.point(corner)) else {
                // Partly behind the eye, so anywhere on the screen.
                return true;
            };
            around.extend_with(seen);
        }
        around.expand(reach).contains(at)
    }

    /// The instance that a click hits. Beside a rim or a thin part it is that one's.
    fn instance_at(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<u32> {
        let aside = (0..8_u8).map(|i| {
            let angle = f32::from(i) * std::f32::consts::FRAC_PI_4;
            Vec2::angled(angle) * CLICK_REACH
        });
        std::iter::once(Vec2::ZERO)
            .chain(aside)
            .find_map(|by| Some(self.solid(rect, shown, at + by)?.mesh?.instance))
    }

    /// Takes what belongs to a drag of the handles before the camera gets it. Tells whether it did.
    pub(super) fn edit_input(&mut self, ui: &Ui, rect: Rect, response: &Response) -> bool {
        if self.editing.is_none() {
            return false;
        }
        if let Some(instance) = self.moving()
            && self.assembly.locked.contains(&instance)
        {
            self.cancel_gesture();
        }
        let is_dragging = self.editing.as_ref().is_some_and(|e| e.drag.is_some());
        let is_typing = ui.ctx().text_edit_focused();
        let was_typing = (self.editing.as_mut())
            .is_some_and(|e| std::mem::replace(&mut e.was_typing, is_typing));
        if (is_dragging || self.is_aligning() && !is_typing && !was_typing)
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.cancel_gesture();
        }
        let (is_pressed, is_down, at, origin) = ui.input(|i| {
            let p = &i.pointer;
            (
                p.primary_pressed(),
                p.primary_down(),
                p.interact_pos(),
                p.press_origin(),
            )
        });
        let mut is_captured = is_dragging;
        if !is_dragging {
            let gizmo = self.handles(rect);
            let over = |p: Option<Pos2>| gizmo.as_ref().and_then(|g| g.at(p?));
            let is_ours = response.is_pointer_button_down_on() || response.clicked();
            let taken = over(origin.or(at)).filter(|_| is_pressed && is_ours);
            let is_free = response.hovered() && !response.dragged();
            let hot = taken.or_else(|| over(at).filter(|_| is_free));
            if let Some(editing) = self.editing.as_deref_mut() {
                editing.hot = hot;
            }
            if let (Some(handle), Some(gizmo), Some(from)) = (taken, &gizmo, origin.or(at)) {
                let hold = self.hold(rect, gizmo, handle, from);
                self.take_hold(handle, hold);
                response.request_focus();
                is_captured = true;
            }
        }
        if is_captured {
            self.drag_to(rect, at);
            if !is_down {
                self.let_go();
            }
        }
        if self.editing.as_ref().is_some_and(|e| e.hot.is_some()) {
            ui.set_cursor_icon(if is_captured {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        is_captured
    }

    fn take_hold(&mut self, handle: Handle, hold: Hold) {
        let Some(instance) = self.selected_instance() else {
            return;
        };
        let (Ok(pose), Some(pivot)) = (self.free(instance), self.pivot(instance)) else {
            return;
        };
        let start = (self.data.instance_transform(instance), pose);
        if let Some(editing) = self.editing.as_deref_mut() {
            editing.drag = Some(Drag {
                instance,
                handle,
                start,
                pivot,
                hold,
                travel: 0.0,
                shown: pose,
                over: false,
            });
            self.assembly_events
                .push(AssemblyEvent::Began { instance, pose });
        }
    }

    fn drag_to(&mut self, rect: Rect, at: Option<Pos2>) {
        let Some(drag) = self.editing.as_ref().and_then(|e| e.drag.as_ref()) else {
            return;
        };
        let (instance, handle, pivot, start) = (drag.instance, drag.handle, drag.pivot, drag.start);
        let (mut hold, is_over) = (drag.hold, drag.over);
        let Some(at) = at.filter(|_| !is_over) else {
            return;
        };
        let Some(raw) = self.held(rect, pivot, handle, &mut hold, at) else {
            return;
        };
        let snap = self.assembly.snap;
        // Always from the start, so that nothing adds up over the steps of a drag.
        let (travel, pose) = match handle {
            Handle::Move(axis) => {
                let mm = snap.travel(self.assembly.unit, raw);
                (mm, start.1.moved(axis.direction(), mm))
            }
            Handle::Turn(axis) => {
                let degrees = snap.turn(raw);
                let turned = start.1.turned(axis.direction(), degrees, pivot);
                (degrees, turned)
            }
        };
        if let Some(drag) = self.editing.as_mut().and_then(|e| e.drag.as_mut()) {
            drag.hold = hold;
            drag.travel = travel;
            drag.shown = if travel == 0.0 { start.1 } else { pose };
        }
        if travel == 0.0 {
            // Exactly where it was, whatever the angles are that say so.
            self.show_at(instance, start, false);
        } else {
            self.preview(instance, pose);
        }
    }

    fn let_go(&mut self) {
        let drag = self.editing.as_deref_mut().and_then(|e| e.drag.take());
        if let Some(drag) = drag.filter(|d| !d.over) {
            self.commit(drag.instance, drag.start);
        }
    }

    /// What the pointer finds and clicks, once the camera is where it is in this frame.
    pub(super) fn edit_pointer(&mut self, rect: Rect, shown: &Filter, response: &Response) {
        if self.editing.is_none() {
            return;
        }
        let clicked = response
            .interact_pointer_pos()
            .filter(|_| response.clicked());
        if !self.is_aligning() {
            if let Some(at) = clicked {
                let found = self.instance_at(rect, shown, at);
                if self.selected_instance() != found && self.select_instance(found).is_ok() {
                    self.assembly_events.push(AssemblyEvent::Selected(found));
                }
            }
            return;
        }
        let at = response.hover_pos().filter(|_| !response.dragged());
        let found = at
            .or(clicked)
            .map(|p| self.feature_under(rect, shown, p, self.assembly.filter));
        if let Some(editing) = self.editing.as_deref_mut() {
            editing.hovered = found.and_then(Result::ok).flatten();
        }
        if clicked.is_none() {
            return;
        }
        let picked = match found {
            Some(Ok(Some(feature))) => self.align_pick(feature.id).map(|_| ()),
            Some(Err(problem)) => {
                if let Ok(session) = self.session() {
                    session.problem = Some(problem);
                }
                Err(problem)
            }
            // Beside everything: a click that means nothing.
            Some(Ok(None)) | None => Ok(()),
        };
        if let Err(problem) = picked {
            self.assembly_events.push(AssemblyEvent::Refused(problem));
        }
    }

    fn picture(&mut self, id: FeatureId) -> &mut Picture {
        let pictures = &mut self.finder.pictures;
        let picture = if let Some(i) = pictures.iter().position(|p| p.id == id) {
            pictures.remove(i)
        } else {
            if pictures.len() >= PICTURES {
                pictures.remove(0);
            }
            Picture {
                id,
                drawn: Arc::new(self.finder.features.drawn(&self.data, id)),
                painted: Remembered::default(),
            }
        };
        pictures.push_mut(picture)
    }

    /// The triangles and lines of a feature in the frame of its instance.
    pub(super) fn drawn(&mut self, id: FeatureId) -> Arc<Drawn> {
        Arc::clone(&self.picture(id).drawn)
    }

    /// Draws a feature over the scene.
    pub(super) fn paint_feature(&mut self, painter: &Painter, feature: &Feature, color: Color32) {
        let key = (self.last, self.data.arrangement(), color);
        let picture = self.picture(feature.id);
        let shapes = if let Some(shapes) = picture.painted.get(&key) {
            shapes
        } else {
            let drawn = Arc::clone(&picture.drawn);
            let shapes = self.project_feature(feature, &drawn, color).into();
            self.picture(feature.id).painted.put(key, shapes)
        };
        painter.extend(shapes.iter().cloned());
    }

    /// The picture of a feature as it is on the screen.
    fn project_feature(&self, feature: &Feature, drawn: &Drawn, color: Color32) -> Vec<Shape> {
        let place = self.data.instance_transform(feature.id.mesh.instance);
        let seen = |p: &V3| self.seen(place.point(*p));
        let corners: Vec<Option<Pos2>> = drawn.corners.iter().map(seen).collect();
        let fill = color.gamma_multiply(0.32);
        let vertex = |pos: &Option<Pos2>| Vertex {
            // Of a corner behind the eye nothing is drawn.
            pos: pos.unwrap_or_default(),
            uv: WHITE_UV,
            color: fill,
        };
        let is_seen = |t: &&[u32; 3]| t.iter().all(|i| corners[*i as usize].is_some());
        let mut shapes = vec![Shape::mesh(Mesh {
            indices: (drawn.fill.iter().filter(is_seen).flatten().copied()).collect(),
            vertices: corners.iter().map(vertex).collect(),
            ..Mesh::default()
        })];
        let width = match feature.kind {
            FeatureKind::Face => 1.5,
            FeatureKind::Edge => 3.5,
        };
        for line in &drawn.lines {
            let points: Vec<Option<Pos2>> = line.iter().map(seen).collect();
            for part in points.split(Option::is_none).filter(|p| p.len() > 1) {
                let part: Vec<Pos2> = part.iter().flatten().copied().collect();
                if feature.kind == FeatureKind::Edge {
                    shapes.push(Shape::line(part.clone(), Stroke::new(width + 2.0, DARK)));
                }
                shapes.push(Shape::line(part, Stroke::new(width, color)));
            }
        }
        shapes
    }

    /// Draws the selection, the handles, the features and the numbers over the scene.
    pub(super) fn paint_editing(&mut self, painter: &Painter, rect: Rect) {
        // In align mode the box is around what moves, not around what happened to be selected before.
        let boxed = if self.is_aligning() {
            self.moving()
        } else {
            self.selected_instance()
        };
        if let Some(instance) = boxed {
            self.paint_box(painter, instance);
        }
        if let Some(state) = self.align_state() {
            let chosen = [(state.source, SOURCE), (state.target, TARGET)];
            for (feature, color) in chosen {
                if let Some(feature) = feature {
                    self.paint_feature(painter, &feature, color);
                }
            }
            let is_chosen =
                |f: &Feature| chosen.iter().any(|(c, _)| c.is_some_and(|c| c.id == f.id));
            if let Some(feature) = state.hovered.filter(|f| !is_chosen(f)) {
                self.paint_feature(painter, &feature, HOVER);
            }
            return;
        }
        let Some(gizmo) = self.handles(rect) else {
            return;
        };
        let drag = self.drag_state();
        let hot = self.editing.as_ref().and_then(|e| e.hot);
        gizmo.paint(painter, drag.map(|d| d.handle).or(hot));
        if let Some(drag) = drag
            && let Some(at) = gizmo.place(drag.handle).or_else(|| {
                let pivot = self.pivot(drag.instance)?;
                self.project(pivot.map(|v| v as f32))
            })
        {
            write(painter, rect, at, &self.readout(&drag));
        }
    }

    /// The box around an instance.
    fn paint_box(&self, painter: &Painter, instance: u32) {
        let (low, high) = self.data.instance_box(instance);
        if low[0] > high[0] {
            return;
        }
        let place = self.data.instance_transform(instance);
        let lines = box_lines(|p| place.point(p), low.map(f64::from), high.map(f64::from));
        for line in lines {
            if let [Some(a), Some(b)] = line.map(|p| self.project(p.map(|v| v as f32))) {
                painter.line_segment([a, b], Stroke::new(1.0, SELECTED.gamma_multiply(0.8)));
            }
        }
    }

    /// How far a drag has gone, for a person: `X +2.54 mm`, `Rz -15°`.
    fn readout(&self, drag: &DragState) -> String {
        let sign = if drag.travel > 0.0 { "+" } else { "" };
        let number = match drag.handle {
            Handle::Move(_) => self.assembly.unit.text(drag.travel),
            Handle::Turn(_) => format!("{}°", trimmed(drag.travel, 2)),
        };
        format!("{} {sign}{number}", drag.handle.label())
    }
}

/// Text on a dark ground beside a point, within the view.
fn write(painter: &Painter, rect: Rect, at: Pos2, text: &str) {
    let text = painter.layout_no_wrap(text.to_owned(), FontId::proportional(14.0), Color32::WHITE);
    let room = text.size() + vec2(12.0, 8.0);
    let place = Align2::LEFT_BOTTOM.anchor_size(at + vec2(16.0, -12.0), room);
    let most = (rect.max - room).max(rect.min);
    let place = Rect::from_min_size(place.min.clamp(rect.min, most), room);
    painter.rect_filled(place, 4.0, DARK);
    painter.galley(place.min + vec2(6.0, 4.0), text, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::Scene3dData;
    use ecad_model::Board;
    use pcb_scene3d::loaders::NoModels;
    use pcb_scene3d::mesh::{Mesh as Body, circle};
    use pcb_scene3d::{Material, Scene};

    /// PV-ASM-7.2
    #[test]
    fn a_pointer_over_many_holes_looks_at_the_edges_near_it_only() {
        let mut body = Body::new("drilled", 0);
        let side = 50.0;
        let mut rings = vec![vec![
            [-side, -side],
            [side, -side],
            [side, side],
            [-side, side],
        ]];
        for i in 0..400 {
            let at = [i % 20, i / 20].map(|k| f64::from(k) * 5.0 - 47.5);
            rings.push(circle(at, 1.25, 24));
        }
        body.prism(&rings, -0.8, 0.8);
        let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.75, 1.0], 0.9, 0.3);
        let scene = Scene {
            materials: vec![metal],
            meshes: vec![body],
            ..Scene::default()
        };
        let part = Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels);
        let mut data = Scene3dData::default();
        (data.append(&part, &Transform::IDENTITY, 1, 0)).unwrap();
        let mut view = Scene3dView::new(Arc::new(data));
        let ctx = egui::Context::default();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                view.show(ui, &BTreeSet::new());
            });
            out.textures_delta.clear();
        }
        let data = Arc::clone(&view.data);
        let topology = view.finder.features.topology(&data, &data.meshes[0]);
        let all: usize = topology.edges.iter().map(|e| e.points.len()).sum();
        assert!(all > 2 * 400 * 24);
        let rect = view.last.0;
        for (x, y) in [(2.5, 1.2), (-22.5, 13.7), (48.0, -50.0)] {
            let at = view.seen([x, y, 0.8]).unwrap();
            SEEN.set(0);
            let found = view.feature_under(rect, &view.filter(), at, FeatureFilter::All);
            assert!(SEEN.get() < all / 10, "{} of {all} points", SEEN.get());
            // The nearest of them all is among those that were looked at.
            let near = |points: &[V3]| {
                let near = view.nearest_on(points, &Transform::IDENTITY, at);
                near.map_or(f32::INFINITY, |(off, _)| off)
            };
            let least = topology
                .edges
                .iter()
                .map(|e| near(&e.points))
                .fold(f32::INFINITY, f32::min);
            let is_edge = found.unwrap().unwrap().kind == FeatureKind::Edge;
            assert_eq!(is_edge, least <= EDGE_REACH[0], "{least} at {x}, {y}");
        }
    }
}
