//! Assembly editing: which instance is selected, the drag of a handle and the steps of an alignment.
//!
//! A drag and an alignment are both a gesture: they begin, show poses and end once, as committed or as
//! cancelled. The scene of the view always has the pose that is shown, so all that draws or picks it
//! agrees.

use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::V3;
use egui::{
    Align2, Color32, FontId, Key, Modifiers, Painter, Pos2, Rect, Response, Stroke, Ui, vec2,
};

use super::clicks::PickClicks;
use super::gizmo::{box_lines, spot};
use super::hold::Hold;
use super::press::{Grip, Press};
use super::{Filter, Handle, Scene3dView};
use crate::assembly::{AssemblyError, AssemblyEvent, DragState, Feature, Pose, Session, trimmed};

const SELECTED: Color32 = Color32::from_rgb(0x4d, 0xc3, 0xff);
const SOURCE: Color32 = Color32::from_rgb(0x36, 0xd6, 0xe7);
const TARGET: Color32 = Color32::from_rgb(0xff, 0x9f, 0x43);
const HOVER: Color32 = Color32::from_rgb(0xff, 0xf0, 0x8a);
pub(super) const DARK: Color32 = Color32::from_black_alpha(190);

/// An instance in the hand.
#[derive(Debug, Clone, Copy)]
pub(super) struct Drag {
    pub(super) instance: u32,
    pub(super) handle: Handle,
    pub(super) start: (Transform, Pose),
    pivot: V3,
    hold: Hold,
    travel: f64,
    /// Where the instance is shown.
    shown: Pose,
    /// Which geometry it has.
    revision: Option<u64>,
}

/// The state of assembly editing while it is on.
#[derive(Default)]
pub(super) struct Editing {
    pub(super) selected: Option<u32>,
    pub(super) align: Option<Session>,
    clicks: PickClicks,
    pub(super) hovered: Option<Feature>,
    /// Whether a text field had the focus in the frame before. Escape takes it away before the view is
    /// shown, and is meant for that field.
    was_typing: bool,
}

impl Scene3dView {
    /// Turns assembly editing on or off. It is off at first, and the view then behaves as if there were
    /// none. While it is on, a click selects the instance it hits, and the selected one has handles.
    /// Turning it off cancels its gesture, ends align mode and forgets the selection.
    pub fn set_assembly_editing(&mut self, on: bool) {
        if !on {
            if self.is_busy() {
                self.cancel_gesture();
            }
            self.end_aligning();
            self.editing = None;
        } else if self.editing.is_none() {
            self.editing = Some(Box::default());
        }
    }

    /// Whether assembly editing is on.
    pub fn is_assembly_editing(&self) -> bool {
        self.editing.is_some()
    }

    pub(super) fn edit(&mut self) -> Result<&mut Editing, AssemblyError> {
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
    pub(super) fn free(&self, instance: u32) -> Result<Pose, AssemblyError> {
        let pose = self.data.movable(instance)?;
        if self.assembly.locked.contains(&instance) {
            return Err(AssemblyError::Locked);
        }
        Ok(pose)
    }

    /// Moves an instance to a pose that a person typed or chose, exactly as given and in no step. A lock
    /// holds against it; [`Self::restore_instance_pose`] is for poses of the document. The geometry and the handles follow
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
        self.restore_instance_pose(instance, pose)
    }

    /// Moves an instance to where the document of the host has it, as undo, a loaded file or a program
    /// does. A lock keeps the hands of the user off and does not count here. In all else this is
    /// [`Self::set_instance_pose`].
    ///
    /// # Errors
    /// [`AssemblyError::Busy`] for the instance that a gesture moves, and those of
    /// [`Scene3dData::set_instance_pose`](super::Scene3dData::set_instance_pose).
    pub fn restore_instance_pose(
        &mut self,
        instance: u32,
        pose: Pose,
    ) -> Result<(), AssemblyError> {
        if self.data.movable(instance)? == pose {
            return Ok(());
        }
        if self.moving() == Some(instance) {
            return Err(AssemblyError::Busy);
        }
        Arc::make_mut(&mut self.data).set_instance_pose(instance, pose)?;
        self.instances_moved();
        // What it is aligned with may just have moved.
        self.align_again_after_change();
        Ok(())
    }

    /// Where the handles of an instance are and what an arc turns it about, in the frame of the instance.
    /// It is part of the scene shown, as [`Scene3dData::set_instance_pivot`](super::Scene3dData::set_instance_pivot)
    /// is, and works with assembly editing on and off.
    ///
    /// # Errors
    /// [`AssemblyError::Busy`] for the instance that a gesture moves, and those of
    /// [`Scene3dData::set_instance_pivot`](super::Scene3dData::set_instance_pivot).
    pub fn set_pivot(&mut self, instance: u32, pivot: V3) -> Result<(), AssemblyError> {
        if self.moving() == Some(instance) {
            return Err(AssemblyError::Busy);
        }
        if self.data.instance_pivot(instance) == Some(pivot) {
            return Ok(());
        }
        Arc::make_mut(&mut self.data).set_instance_pivot(instance, pivot)
    }

    /// The pivot of an instance in the scene.
    pub fn pivot(&self, instance: u32) -> Option<V3> {
        let own = self.data.instance_pivot(instance)?;
        Some(self.data.instance_transform(instance).point(own))
    }

    fn dragged(&self) -> Option<&Drag> {
        match &self.hand.press {
            Press::Instance(drag) => Some(drag),
            Press::Free | Press::Plane(_) | Press::Over => None,
        }
    }

    /// The instance that a gesture moves.
    fn moving(&self) -> Option<u32> {
        let drag = self.dragged().map(|d| d.instance);
        let align = || self.editing.as_ref()?.align.as_ref()?.moving();
        drag.or_else(|| align().map(|m| m.instance))
    }

    pub(super) fn is_busy(&self) -> bool {
        self.moving().is_some()
    }

    /// The instance to tint. In align mode the faces are to be seen in their own colours.
    pub(super) fn tinted_instance(&self) -> Option<u32> {
        let editing = self.editing.as_ref().filter(|e| e.align.is_none());
        editing.and_then(|e| e.selected)
    }

    /// The drag of an instance under way.
    pub fn drag_state(&self) -> Option<DragState> {
        let drag = self.dragged()?;
        Some(DragState {
            instance: drag.instance,
            handle: drag.handle,
            travel: drag.travel,
        })
    }

    /// A point of the screen where a handle of the selected instance can be taken hold of, as in the last
    /// frame. `None` when there are no handles or others lie over this one.
    pub fn handle_position(&self, handle: Handle) -> Option<Pos2> {
        let place = self.gizmo_of_selected(self.last.0)?.place(handle)?;
        self.last.0.contains(place).then_some(place)
    }

    /// The handles of the selected instance, while there are any: none for what cannot be moved, and none
    /// beside those that turn a plane, which look alike and lie in the middle of the picture too.
    pub(super) fn gizmo_of_selected(&self, rect: Rect) -> Option<super::gizmo::Gizmo> {
        if !self.has_handles() || self.plane_handle.is_some_and(|h| h.turns) {
            return None;
        }
        let instance = self.selected_instance()?;
        self.free(instance).ok()?;
        if !self.shows_instance(instance) {
            return None;
        }
        self.gizmo(rect, self.pivot(instance)?)
    }

    /// Shows the moving instance somewhere. The smallest boxes are worked out at the end only.
    pub(super) fn show_at(
        &mut self,
        instance: u32,
        (place, pose): (Transform, Pose),
        is_last: bool,
    ) {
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

    pub(super) fn preview(&mut self, instance: u32, pose: Pose) {
        if let Ok(place) = pose.transform() {
            self.show_at(instance, (place, pose), false);
        }
    }

    /// Ends a gesture where the instance is shown.
    pub(super) fn commit(&mut self, instance: u32, start: (Transform, Pose)) {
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
    pub(super) fn revert(&mut self, instance: u32, start: (Transform, Pose)) {
        self.show_at(instance, start, true);
        self.assembly_events.push(AssemblyEvent::Cancelled {
            instance,
            pose: start.1,
        });
    }

    /// Ends a drag of an instance or of a plane, or else an alignment, and puts back what it moved, as
    /// Escape does. In align mode this drops what was picked and stays in the mode; with nothing picked
    /// it ends the mode. Without any of these it does nothing.
    pub fn cancel_gesture(&mut self) {
        if self.end_press(false) {
            return;
        }
        if self.is_aligning() && !self.cancel_alignment() {
            self.end_aligning();
        }
    }

    /// Goes on with a gesture in another scene: the instance began at `start` and is `shown` there still.
    pub(super) fn carry(
        &mut self,
        instance: u32,
        start: (Transform, Pose),
        (place, pose): (Transform, Pose),
    ) {
        let data = Arc::make_mut(&mut self.data);
        let done = (data.place_instance(instance, start.0, start.1, true))
            .and_then(|()| data.place_instance(instance, place, pose, false));
        if done.is_ok() {
            self.instances_moved();
        }
    }

    /// Another scene is shown. Its host has decided where its instances are.
    pub(super) fn scene_replaced(&mut self) {
        self.finder.features.retain(&self.data);
        self.finder.features_changed();
        let moving = self.moving();
        let resting = self.data.instances().into_iter();
        let resting = resting.filter(|i| Some(*i) != moving);
        let shown_elsewhere: Vec<_> = resting
            .filter_map(|i| Some((i, self.data.before_gesture(i)?)))
            .collect();
        // It was made during a gesture that has ended since.
        for (instance, place) in shown_elsewhere {
            self.show_at(instance, place, true);
        }
        let Some(editing) = self.editing.as_deref_mut() else {
            return;
        };
        editing.hovered = None;
        if let Press::Instance(drag) = self.hand.press {
            let (instance, start) = (drag.instance, drag.start);
            let now = self.data.instance_pose(instance);
            // A scene that was made from the one shown carries the preview along, this or an earlier one.
            let is_preview =
                self.data.before_gesture(instance).is_some() || now == Some(drag.shown);
            let is_same = self.data.instance_revision(instance) == drag.revision
                && (now == Some(drag.shown) || self.data.settled_pose(instance) == Some(start.1));
            if is_same {
                if let Ok(place) = drag.shown.transform() {
                    self.carry(instance, start, (place, drag.shown));
                }
            } else {
                self.hand.press = Press::Over;
                match now.filter(|_| !is_preview) {
                    Some(pose) => {
                        let event = AssemblyEvent::Cancelled { instance, pose };
                        self.assembly_events.push(event);
                    }
                    None => self.revert(instance, start),
                }
            }
        }
        self.align_in_other_scene();
        let data = &self.data;
        let Some(editing) = self.editing.as_deref_mut() else {
            return;
        };
        let is_gone = |i: &mut u32| data.instance_revision(*i).is_none();
        if let Some(gone) = editing.selected.take_if(is_gone) {
            self.assembly_events
                .push(AssemblyEvent::SelectionGone(gone));
        }
    }

    /// Takes the instance out of the hand of an alignment when it was locked, and ends one by its key.
    pub(super) fn align_input(&mut self, ui: &Ui) {
        let is_typing = ui.ctx().text_edit_focused();
        let Some(editing) = self.editing.as_deref_mut() else {
            return;
        };
        let was_typing = std::mem::replace(&mut editing.was_typing, is_typing);
        if editing.align.is_none() {
            return;
        }
        let is_held = (self.moving()).is_some_and(|i| self.assembly.locked.contains(&i));
        if is_held {
            self.align_again_after_change();
        }
        if !is_typing
            && !was_typing
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.cancel_gesture();
        }
    }

    pub(super) fn take_instance(&mut self, rect: Rect, handle: Handle, at: Pos2) {
        let (Some(instance), Some(gizmo)) =
            (self.selected_instance(), self.gizmo_of_selected(rect))
        else {
            return;
        };
        let hold = Self::hold(&self.lens(rect), &gizmo, handle, at);
        let (Ok(pose), Some(pivot), Some(hold)) = (self.free(instance), self.pivot(instance), hold)
        else {
            return;
        };
        self.hand.press = Press::Instance(Drag {
            instance,
            handle,
            start: (self.data.instance_transform(instance), pose),
            pivot,
            hold,
            travel: 0.0,
            shown: pose,
            revision: self.data.instance_revision(instance),
        });
        self.assembly_events
            .push(AssemblyEvent::Began { instance, pose });
    }

    pub(super) fn drag_instance(&mut self, rect: Rect, mut drag: Drag, at: Pos2) {
        let Some(raw) = drag.hold.travel(&self.lens(rect), spot(at)) else {
            return;
        };
        let (instance, start, snap) = (drag.instance, drag.start, self.assembly.snap);
        // Always from the start, so that nothing adds up over the steps of a drag.
        let (travel, pose) = match drag.handle {
            Handle::Move(axis) => {
                let mm = snap.travel(self.assembly.unit, raw);
                (mm, start.1.moved(axis.direction(), mm))
            }
            Handle::Turn(axis) => {
                let degrees = snap.turn(raw);
                let turned = start.1.turned(axis.direction(), degrees, drag.pivot);
                (degrees, turned)
            }
        };
        drag.travel = travel;
        drag.shown = if travel == 0.0 { start.1 } else { pose };
        self.hand.press = Press::Instance(drag);
        if travel == 0.0 {
            // Exactly where it was, whatever the angles are that say so.
            self.show_at(instance, start, false);
        } else {
            self.preview(instance, pose);
        }
    }

    /// What the pointer finds and clicks, once the camera is where it is in this frame.
    pub(super) fn edit_pointer(&mut self, rect: Rect, shown: &Filter, response: &Response) {
        if self.editing.is_none() {
            return;
        }
        if !self.is_aligning() {
            let clicked = response.interact_pointer_pos();
            if let Some(at) = clicked.filter(|_| response.clicked()) {
                let found = self.instance_at(rect, shown, at);
                if self.selected_instance() != found && self.select_instance(found).is_ok() {
                    self.assembly_events.push(AssemblyEvent::Selected(found));
                }
            }
            return;
        }
        let clicked = (self.editing.as_deref_mut()).and_then(|e| e.clicks.take(response));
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
                // What is pending is so for some frames only.
                if problem != AssemblyError::Pending
                    && let Ok(session) = self.session()
                {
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

    /// Draws the selection, the handles, the features and the numbers over the scene.
    pub(super) fn paint_editing(&mut self, painter: &Painter, rect: Rect) {
        // In align mode the box is around what moves, not around what happened to be selected before.
        let boxed = if self.is_aligning() {
            self.moving()
        } else {
            self.selected_instance()
        };
        if let Some(instance) = boxed.filter(|i| self.shows_instance(*i)) {
            self.paint_box(painter, instance);
        }
        if let Some(state) = self.align_state() {
            let source = state.moving().map(|m| m.source);
            let chosen = [(source, SOURCE), (state.target(), TARGET)];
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
        let Some(gizmo) = self.gizmo_of_selected(rect) else {
            return;
        };
        let drag = self.drag_state();
        let hot = match self.hand.hot {
            Some(Grip::Instance(handle)) => Some(handle),
            Some(Grip::Plane(_)) | None => None,
        };
        gizmo.paint(painter, hot);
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
pub(super) fn write(painter: &Painter, rect: Rect, at: Pos2, text: &str) {
    let text = painter.layout_no_wrap(text.to_owned(), FontId::proportional(14.0), Color32::WHITE);
    let room = text.size() + vec2(12.0, 8.0);
    let place = Align2::LEFT_BOTTOM.anchor_size(at + vec2(16.0, -12.0), room);
    let most = (rect.max - room).max(rect.min);
    let place = Rect::from_min_size(place.min.clamp(rect.min, most), room);
    painter.rect_filled(place, 4.0, DARK);
    painter.galley(place.min + vec2(6.0, 4.0), text, Color32::WHITE);
}
