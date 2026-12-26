//! Who has a press of the primary button in the 3D view.
//!
//! It is decided once, when the button goes down, in the order in which things lie over each other: what
//! the host or the view cube has on top, a handle of the plane, a handle of the selected instance, and else
//! the camera and the clicks. A handle keeps it until the button is let go. The wheel and the other
//! buttons are always the camera's.
//!
//! A gesture ends once. It is committed where the button is let go, and cancelled by Escape, by the host,
//! when the window loses the focus, when the view was not shown for a frame, and when what it moves is
//! gone, locked or without handles. What the pointer does then until the button is up belongs to nobody.

use egui::{
    CursorIcon, Event, InputState, Key, Modifiers, PointerButton, PointerState, Pos2, Rect,
    Response, Ui,
};

use super::edit::Drag;
use super::handle::Grab;
use super::{Handle, PlaneGrip, Scene3dView};

/// A handle of any kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Grip {
    Plane(PlaneGrip),
    Instance(Handle),
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) enum Press {
    /// No handle has it. The camera and the clicks do, if there is one.
    #[default]
    Free,
    Plane(Grab),
    Instance(Drag),
    /// Its gesture has ended and the button is still down.
    Over,
}

/// The pointer as the handles see it.
#[derive(Debug, Default)]
pub(super) struct Hand {
    pub(super) press: Press,
    /// The handle under the pointer or in the hand.
    pub(super) hot: Option<Grip>,
    /// The frame in which the view was shown last.
    frame: u64,
    had_focus: bool,
}

/// Where a button went down, in the frame in which one did. The pointer can be elsewhere at the end of it, and
/// the button up again.
pub(super) fn pressed_at(pointer: &PointerState) -> Option<Pos2> {
    pointer.press_origin().or(pointer.interact_pos())
}

/// Where a button was let go in this frame, each time that it was. The pointer can be elsewhere at the end of
/// it: in a slow frame the hand is on its way to the next thing.
pub(super) fn releases(input: &InputState, of: PointerButton) -> impl Iterator<Item = Pos2> {
    input.events.iter().filter_map(move |event| match event {
        Event::PointerButton {
            pos,
            button,
            pressed: false,
            ..
        } if *button == of => Some(*pos),
        _ => None,
    })
}

/// The primary button in this frame.
struct Button {
    is_pressed: bool,
    is_down: bool,
    is_released: bool,
    /// Where the pointer is, or where the button was let go last.
    at: Option<Pos2>,
    /// Where it was let go first.
    released_at: Option<Pos2>,
    /// Where it went down, when it did in this frame and while no other button is down.
    pressed_at: Option<Pos2>,
}

impl Button {
    fn of(ui: &Ui) -> Self {
        ui.input(|i| {
            let p = &i.pointer;
            let others = [PointerButton::Secondary, PointerButton::Middle];
            let is_alone = !others.into_iter().any(|b| p.button_down(b));
            let pressed_at = pressed_at(p);
            let released_at = releases(i, PointerButton::Primary).last();
            Self {
                is_pressed: p.primary_pressed(),
                is_down: p.primary_down(),
                is_released: p.primary_released(),
                at: (released_at.filter(|_| !p.primary_down())).or(p.interact_pos()),
                released_at: releases(i, PointerButton::Primary).next(),
                pressed_at: pressed_at.filter(|_| is_alone && p.primary_pressed()),
            }
        })
    }
}

impl Scene3dView {
    /// Whether a handle is in the hand.
    pub(super) fn is_holding(&self) -> bool {
        matches!(self.tools.hand.press, Press::Plane(_) | Press::Instance(_))
    }

    fn grip_at(&self, rect: Rect, at: Pos2) -> Option<Grip> {
        let plane = self.plane_grip_at(rect, at).map(Grip::Plane);
        plane.or_else(|| Some(Grip::Instance(self.gizmo_of_selected(rect)?.at(at)?)))
    }

    /// Ends the gesture of the handle in the hand, if there is one.
    pub(super) fn end_press(&mut self, is_committed: bool) -> bool {
        match std::mem::replace(&mut self.tools.hand.press, Press::Over) {
            Press::Plane(grab) => self.end_plane(&grab, is_committed),
            Press::Instance(drag) if is_committed => self.commit(drag.instance, drag.start),
            Press::Instance(drag) => self.revert(drag.instance, drag.start),
            Press::Free => {
                self.tools.hand.press = Press::Free;
                return false;
            }
            Press::Over => return false,
        }
        true
    }

    /// Whether something has come between the hand and what it holds.
    fn is_interrupted(&self, rect: Rect) -> bool {
        match &self.tools.hand.press {
            Press::Free | Press::Over => false,
            Press::Plane(_) => self.plane_knobs(rect).is_empty(),
            Press::Instance(drag) => {
                let is_locked = self.assembly.locked.contains(&drag.instance);
                is_locked || self.is_choosing() || self.plane_handle.is_some_and(|p| p.turns)
            }
        }
    }

    /// Gives the handles what is theirs before the camera gets it. Tells whether the pointer is theirs in
    /// this frame.
    pub(super) fn hand_input(&mut self, ui: &Ui, rect: Rect, response: &Response) -> bool {
        let button = Button::of(ui);
        let frame = ui.ctx().cumulative_frame_nr();
        let (has_focus, has_lost_it) = ui.input(|i| {
            let lost = i.events.contains(&Event::WindowFocused(false));
            (i.focused, lost || self.tools.hand.had_focus && !i.focused)
        });
        let was_away = has_lost_it || frame > self.tools.hand.frame + 1;
        (self.tools.hand.frame, self.tools.hand.had_focus) = (frame, has_focus);
        if self.is_holding() {
            let is_lost = !button.is_down && !button.is_released;
            let is_escaped = || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if was_away || is_lost || self.is_interrupted(rect) || is_escaped() {
                self.end_press(false);
            }
        }
        if self.is_holding()
            && let Some(at) = button.released_at
        {
            // What the pointer does after it, also a further press, is something else.
            self.drag_to(rect, at);
            self.end_press(true);
        }
        if matches!(self.tools.hand.press, Press::Over)
            && (button.is_pressed || !button.is_down && !button.is_released)
        {
            // The press it was about has ended unseen.
            self.tools.hand.press = Press::Free;
        }
        self.tools.hand.hot = None;
        if matches!(self.tools.hand.press, Press::Free) {
            // Of a widget over the view egui gives the click to that and the drag to the view.
            let top = ui.ctx().viewport(|v| v.hits.click.map(|w| w.id));
            let is_covered = top.is_some_and(|id| id != response.id);
            if is_covered {
                return false;
            }
            let is_ours = response.is_pointer_button_down_on() || response.clicked();
            let taken = (button.pressed_at)
                .filter(|at| is_ours && !self.cube_has_pointer(rect, *at))
                .and_then(|at| Some((self.grip_at(rect, at)?, at)));
            if let Some((grip, at)) = taken {
                self.take(rect, grip, at);
                if self.is_holding() {
                    response.request_focus();
                }
            } else if response.hovered()
                && !self.is_turning()
                && !response.dragged()
                && !button.is_down
            {
                self.tools.hand.hot = button.at.and_then(|at| self.grip_at(rect, at));
            }
        }
        let is_captured = !matches!(self.tools.hand.press, Press::Free);
        if is_captured {
            if let Some(at) = button.at {
                self.drag_to(rect, at);
            }
            if !button.is_down {
                self.end_press(true);
                self.tools.hand.press = Press::Free;
            }
        }
        if let Some(grip) = self.held_grip() {
            self.tools.hand.hot = Some(grip);
        }
        if self.tools.hand.hot.is_some() {
            ui.set_cursor_icon(if is_captured {
                CursorIcon::Grabbing
            } else {
                CursorIcon::Grab
            });
        }
        is_captured
    }

    fn held_grip(&self) -> Option<Grip> {
        match &self.tools.hand.press {
            Press::Plane(grab) => Some(Grip::Plane(grab.grip)),
            Press::Instance(drag) => Some(Grip::Instance(drag.handle)),
            Press::Free | Press::Over => None,
        }
    }

    fn take(&mut self, rect: Rect, grip: Grip, at: Pos2) {
        match grip {
            Grip::Plane(grip) => self.take_plane(rect, grip, at),
            Grip::Instance(handle) => self.take_instance(rect, handle, at),
        }
    }

    fn drag_to(&mut self, rect: Rect, at: Pos2) {
        match self.tools.hand.press {
            Press::Plane(grab) => self.drag_plane(rect, grab, at),
            Press::Instance(drag) => self.drag_instance(rect, drag, at),
            Press::Free | Press::Over => {}
        }
    }
}
