//! The switch of a section: where a view is cut open, while a hand moves the plane too.

use super::{AxisSection, PlaneEvent};
use crate::assembly::Axis;
use crate::scene3d::{Clip, OrbitCamera, Scene3dData};

/// Where a view is cut open, if it is. A host keeps one for each scene that it shows, turns it on and off with a
/// button and changes [`Self::section`] by its own fields. `Scene3dView::set_section` cuts the view by it.
///
/// ```
/// use ecad_scene::section::{PlaneEvent, SectionTool};
/// # use ecad_scene::{OrbitCamera, Scene3dData};
/// # fn frame(scene: &Scene3dData, camera: &OrbitCamera, events: &[PlaneEvent]) {
/// let mut tool = SectionTool::default();
/// tool.toggle(scene, camera);
/// // In every frame, with what the handles of the plane did:
/// if tool.follow(events) {
///     println!("to be saved: {:?}", tool.section());
/// }
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SectionTool {
    section: Option<AxisSection>,
    /// Where the hand has it in the middle of a drag.
    dragged: Option<AxisSection>,
    /// Whether the plane has handles.
    has_handles: bool,
    /// Where the view was cut before all was shown again.
    last: Option<AxisSection>,
}

impl SectionTool {
    /// Where the scene is cut. While the plane is dragged this is where it was before, so that a drag is one
    /// change of what a host saves.
    #[must_use]
    pub fn section(&self) -> Option<AxisSection> {
        self.section
    }

    /// Where the scene is cut on the screen, in the middle of a drag too.
    #[must_use]
    pub fn shown(&self) -> Option<AxisSection> {
        self.dragged.or(self.section)
    }

    /// Cuts elsewhere, or shows all again with `None`, as after a field was typed in or an undo. A drag ends
    /// without a change then. The section that it has already changes nothing, so a host can give the saved one
    /// in every frame.
    pub fn set(&mut self, section: Option<AxisSection>) {
        if section == self.section {
            return;
        }
        if section.is_none() {
            self.last = self.section;
        }
        self.section = section;
        self.dragged = None;
    }

    /// Shows all again, or cuts where it was cut last. The first time it cuts through the middle, upright and
    /// across the axis that the camera looks along more, and takes the near half away. The plane has handles then.
    pub fn toggle(&mut self, scene: &Scene3dData, camera: &OrbitCamera) {
        if self.section.is_some() {
            self.set(None);
            return;
        }
        let first = || {
            let [x, y, _] = camera.direction();
            let axis = if y.abs() >= x.abs() { Axis::Y } else { Axis::X };
            AxisSection::through_middle(axis, scene, camera)
        };
        self.section = Some(self.last.unwrap_or_else(first));
        self.has_handles = true;
    }

    /// Whether the scene is cut and the plane has handles.
    #[must_use]
    pub fn has_handles(&self) -> bool {
        self.section.is_some() && self.has_handles
    }

    /// Gives the plane handles, or takes them away. The scene stays cut without them.
    pub fn set_handles(&mut self, has_handles: bool) {
        self.has_handles = has_handles;
        if !has_handles {
            self.dragged = None;
        }
    }

    /// What cuts the scene. `None` while all of it is shown.
    #[must_use]
    pub fn clip(&self) -> Option<Clip> {
        self.shown()?.plane().ok().map(Clip::new)
    }

    /// Goes along with the handles of the plane. A drag is one change, when it ends, and one that is cancelled is
    /// none. Tells whether [`Self::section`] is another one now.
    pub fn follow(&mut self, events: &[PlaneEvent]) -> bool {
        let before = self.section;
        for event in events {
            match event {
                PlaneEvent::Began => {}
                PlaneEvent::Previewed { .. } => {
                    if let Some(mut section) = self.shown() {
                        section.follow(event);
                        self.dragged = Some(section);
                    }
                }
                PlaneEvent::Committed { .. } => self.section = self.dragged.take().or(self.section),
                PlaneEvent::Cancelled { .. } => self.dragged = None,
            }
        }
        self.section != before
    }
}
