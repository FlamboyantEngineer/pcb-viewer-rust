//! The tools of the 3D view: which one is on, why there are no handles, and who gets the pointer.
//!
//! In each frame the parts of the view have their turns in one order. With [`Scene3dView::input`] they
//! take what belongs to them: the cube, then a handle, then the tool by its keys, and the camera gets
//! what is left. With [`Scene3dView::pointer`] they look at what is under the pointer, once the camera is
//! where it stays. With [`Scene3dView::paint`] they draw, what is painted last on top.

use egui::{Key, Modifiers, Response, Ui};

use super::press::Hand;
use super::view::Pass;
use super::{Scene3dView, cube, edit, handle, hover, measure, turn};
use crate::assembly::{AlignSession, AssemblyError, AssemblyEvent};
use crate::measure::{MeasureEvent, MeasureSession};

/// What the clicks do. There is always one.
#[derive(Default)]
pub(super) enum Tool {
    /// They select, and what is selected has handles.
    #[default]
    Select,
    Align(AlignSession),
    Measure(MeasureSession),
}

/// The tools with what each of them keeps between the frames.
#[derive(Default)]
pub(super) struct Tools {
    pub on: Tool,
    pub hand: Hand,
    pub plane_state: handle::PlaneState,
    pub cube: cube::Pointing,
    pub turn: turn::Turn,
    pub editor: edit::Editor,
    pub measuring: measure::Measuring,
    pub finder: hover::Finder,
    /// Whether a text field had the focus in the frame before. Escape takes it away before the view is
    /// shown, and is meant for that field.
    was_typing: bool,
}

/// What the handles of a [`Scene3dView`] move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HandlesOf {
    /// The selected instance, in assembly editing.
    Instance,
    /// The plane of [`Scene3dView::plane_handle`].
    Plane,
}

/// Why something has no handles now ([`Scene3dView::why_no_handles`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoHandles {
    /// Assembly editing is off, or there is no plane.
    Off,
    /// Align mode is on: the clicks choose faces and edges.
    Aligning,
    /// Measure mode is on: the clicks choose what is measured.
    Measuring,
    /// Placement is active, so the picked body stays put.
    Placing,
    /// The handles that turn a plane are there. They look alike and lie in the middle of the picture too.
    PlaneTurns,
    /// Nothing is selected.
    NothingSelected,
    /// The selected instance cannot be moved, such as a locked one.
    Fixed(AssemblyError),
    /// The selected instance is not shown.
    Hidden,
}

impl std::fmt::Display for NoHandles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Off => "there is nothing to move",
            Self::Aligning => "faces and edges are chosen for an alignment",
            Self::Measuring => "clicks choose what is measured",
            Self::Placing => "a marker is being placed",
            Self::PlaneTurns => "the handles of the plane are shown",
            Self::NothingSelected => "nothing is selected",
            Self::Fixed(problem) => return problem.fmt(f),
            Self::Hidden => "it is hidden",
        })
    }
}

impl Scene3dView {
    /// Why the selected instance or the plane has no handles, or `None` when it has. They can still be
    /// out of the picture: [`Self::handle_position`] and [`Self::plane_handle_position`] tell that.
    pub fn why_no_handles(&self, of: HandlesOf) -> Option<NoHandles> {
        let turns = match (of, self.plane_handle) {
            (HandlesOf::Instance, _) if !self.is_assembly_editing() => return Some(NoHandles::Off),
            (HandlesOf::Plane, None) => return Some(NoHandles::Off),
            (_, plane) => plane.is_some_and(|plane| plane.turns),
        };
        match self.tools.on {
            Tool::Select => {}
            Tool::Align(_) => return Some(NoHandles::Aligning),
            Tool::Measure(_) => return Some(NoHandles::Measuring),
        }
        if self.placement.is_some() {
            return Some(NoHandles::Placing);
        }
        if of == HandlesOf::Plane {
            return None;
        }
        if turns {
            return Some(NoHandles::PlaneTurns);
        }
        let Some(instance) = self.selected_instance() else {
            return Some(NoHandles::NothingSelected);
        };
        match self.free(instance) {
            Err(problem) => Some(NoHandles::Fixed(problem)),
            Ok(_) => (!self.shows_instance(instance)).then_some(NoHandles::Hidden),
        }
    }

    /// Whether clicks choose faces and edges, and no components.
    pub(super) fn is_choosing(&self) -> bool {
        !matches!(self.tools.on, Tool::Select)
    }

    /// Puts a tool in place of the one that is on. That one ends first: what is under way goes back to
    /// where it began, and the host is told.
    pub(super) fn switch_to(&mut self, next: Tool) {
        self.end_press(false);
        if self.is_aligning() {
            self.cancel_alignment();
            let events = &mut self.tools.editor.events;
            events.push(AssemblyEvent::AlignEnded);
        }
        if self.is_measuring() {
            let has_picks = self.cancel_measuring();
            let events = &mut self.tools.measuring.dimensions.events;
            events.extend(has_picks.then_some(MeasureEvent::Cancelled));
            events.push(MeasureEvent::Ended);
        }
        self.tools.on = next;
    }

    /// Each part takes what belongs to it. Returns the response of the view without what the cube has, and
    /// whether a handle has the pointer.
    pub(super) fn input(&mut self, ui: &Ui, whole: &Response) -> (Response, bool) {
        let rect = whole.rect;
        let mut response = self.click_cube(rect, whole);
        if !self.picture.fitted {
            self.frame(rect.aspect_ratio());
        }
        // Before the turn goes on: the handles are taken where the last picture had them.
        let is_captured = self.hand_input(ui, rect, &response);
        self.tool_input(ui);
        self.follow_turn(ui);
        if self.is_turning() {
            // What passes under the pointer is not meant.
            cube::leave(&mut response);
        }
        if response.clicked() {
            response.request_focus();
        }
        if !is_captured {
            // The wheel and a drag move the view also over the cube.
            self.navigate(rect, whole);
        }
        (response, is_captured)
    }

    /// Escape, for the tool that is on. While a handle is in the hand the key belongs to that. A key
    /// without a use is left to the host.
    fn tool_input(&mut self, ui: &Ui) {
        let is_typing = ui.ctx().text_edit_focused();
        let was_typing = std::mem::replace(&mut self.tools.was_typing, is_typing);
        self.release_locked();
        let has_use = match &self.tools.on {
            Tool::Select => self.placement.is_some(),
            Tool::Align(_) => true,
            Tool::Measure(session) => session.has_picks(),
        };
        if has_use
            && !is_typing
            && !was_typing
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            if !self.is_choosing() {
                self.placement = None;
            } else if self.is_aligning() {
                if !self.cancel_alignment() {
                    self.switch_to(Tool::Select);
                }
            } else if self.cancel_measuring() {
                let events = &mut self.tools.measuring.dimensions.events;
                events.push(MeasureEvent::Cancelled);
            }
        }
    }

    /// The tool that is on gets the pointer, unless a handle has it.
    pub(super) fn tool_pointer(&mut self, pass: &Pass<'_>, taken: bool) {
        if !pass.is_captured && !taken {
            match self.tools.on {
                Tool::Select => self.select_pointer(pass),
                Tool::Align(_) => self.align_pointer(pass),
                Tool::Measure(_) => {}
            }
        }
        // Also while a part is dragged, so that its dimensions follow it.
        self.sort_out();
        if !pass.is_captured && self.is_measuring() {
            self.measure_pointer(pass);
        }
    }
}
