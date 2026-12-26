//! Assembly editing: which instance is selected, the drag of a handle and the steps of an alignment.
//!
//! A drag and an alignment are both a gesture: they begin, show poses and end once, as committed or as
//! cancelled. The scene of the view always has the pose that is shown, so all that draws or picks it
//! agrees.

use std::collections::BTreeMap;
use std::sync::Arc;

use ecad_field::Transform;
use ecad_field::geometry::V3;
use egui::{
    Align2, Color32, CursorIcon, FontId, Key, Modifiers, Painter, Pos2, Rect, Response, Stroke, Ui,
    vec2,
};

use super::align::Session;
use super::gizmo::{Hold, box_lines};
use super::{Filter, Handle, Scene3dView};
use crate::assembly::{AssemblyError, AssemblyEvent, DragState, Feature, Pose, trimmed};

const SELECTED: Color32 = Color32::from_rgb(0x4d, 0xc3, 0xff);
const SOURCE: Color32 = Color32::from_rgb(0x36, 0xd6, 0xe7);
const TARGET: Color32 = Color32::from_rgb(0xff, 0x9f, 0x43);
const HOVER: Color32 = Color32::from_rgb(0xff, 0xf0, 0x8a);
pub(super) const DARK: Color32 = Color32::from_black_alpha(190);

struct Drag {
    instance: u32,
    handle: Handle,
    start: (Transform, Pose),
    pivot: V3,
    hold: Hold,
    travel: f64,
    /// Where the instance is shown.
    shown: Pose,
    /// Which geometry it has.
    revision: Option<u64>,
    /// It has ended while the button is still down. The rest of the way belongs to nobody.
    over: bool,
}

/// The state of assembly editing while it is on.
#[derive(Default)]
pub(super) struct Editing {
    pub(super) selected: Option<u32>,
    /// In the frames of the instances.
    pivots: BTreeMap<u32, V3>,
    pub(super) hot: Option<Handle>,
    drag: Option<Drag>,
    pub(super) align: Option<Session>,
    pub(super) hovered: Option<Feature>,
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

    pub(super) fn own_pivot(&self, instance: u32) -> V3 {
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

    pub(super) fn is_busy(&self) -> bool {
        self.moving().is_some()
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
            let (instance, start, shown) = (drag.instance, drag.start, drag.shown);
            let now = self.data.instance_pose(instance);
            // A scene that was made from the one shown carries the preview along.
            let is_carried = now == Some(shown);
            if self.data.instance_revision(instance) == drag.revision
                && (is_carried || now == Some(start.1))
            {
                if !is_carried {
                    self.preview(instance, shown);
                }
            } else {
                drag.over = true;
                match now.filter(|_| !is_carried) {
                    Some(pose) => {
                        let event = AssemblyEvent::Cancelled { instance, pose };
                        self.assembly_events.push(event);
                    }
                    None => self.revert(instance, start),
                }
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
        let is_gone = |i: &mut u32| data.instance_revision(*i).is_none();
        if let Some(gone) = editing.selected.take_if(is_gone) {
            self.assembly_events
                .push(AssemblyEvent::SelectionGone(gone));
        }
        self.drop_gone();
        self.solve_again();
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
                revision: self.data.instance_revision(instance),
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
