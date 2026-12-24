//! The window: the 3D view beside a small property panel.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{
    AlignState, AlignStep, Alignment, AssemblyError, AssemblyEvent, Certainty, Feature,
    FeatureFilter, FeatureKind, LengthStep, LengthUnit, Pose, Shape,
};
use ecad_egui::scene3d::{Projection, Scene3dView};
use eframe::egui::{self, Key, RichText, TextEdit, Ui};

use crate::document::{Document, Step};
use crate::parts::{STANDOFF, SceneError, scene, standoff_features};

/// Below this width the panel is under the view.
const NARROW: f32 = 640.0;

/// A field with a number. Its text is the person's own while it has the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Position(usize),
    Rotation(usize),
    Step,
    Turn,
    Offset,
}

/// The example.
pub struct Viewer {
    pub(crate) view: Scene3dView,
    pub(crate) document: Document,
    typed: Option<(Field, String)>,
    /// Why something was not done.
    message: Option<String>,
}

fn describe(feature: &Feature) -> String {
    let what = match (feature.shape, feature.kind) {
        (Shape::Plane { .. }, _) => "flat face".to_owned(),
        (Shape::Line { .. }, _) => "straight edge".to_owned(),
        (Shape::Cylinder { radius, .. }, _) => format!("round wall, radius {radius:.3} mm"),
        (Shape::Circle { radius, .. }, _) => format!("rim, radius {radius:.3} mm"),
        (Shape::Freeform | Shape::Ambiguous, FeatureKind::Face) => "face".to_owned(),
        (Shape::Freeform | Shape::Ambiguous, FeatureKind::Edge) => "edge".to_owned(),
    };
    let how = match feature.certainty {
        Certainty::Exact => "exact",
        Certainty::Inferred => "from triangles",
    };
    format!("{what} ({how})")
}

impl Viewer {
    /// The scene as it is at first.
    ///
    /// # Errors
    /// [`SceneError`] when the scene cannot be made.
    pub fn new() -> Result<Self, SceneError> {
        let (data, parts) = scene()?;
        let mut view = Scene3dView::new(Arc::new(data));
        view.set_assembly_editing(true);
        let supplied = view.supply_features(STANDOFF, standoff_features());
        Ok(Self {
            view,
            document: Document::new(parts),
            typed: None,
            message: supplied.err().map(|e| e.to_string()),
        })
    }

    pub(crate) fn tell(&mut self, done: Result<(), AssemblyError>) {
        self.message = done.err().map(|e| e.to_string());
    }

    /// Moves an instance as one step of the history, with the pose exactly as given.
    pub(crate) fn set_pose(&mut self, instance: u32, to: Pose) {
        let Some(from) = self.document.part(instance).map(|p| p.pose) else {
            return;
        };
        let done = self.view.set_instance_pose(instance, to);
        if done.is_ok() && from != to {
            self.document.record(Step { instance, from, to });
        }
        self.tell(done);
    }

    pub(crate) fn undo(&mut self) {
        if let Some(step) = self.document.last() {
            let done = self.view.set_instance_pose(step.instance, step.from);
            if done.is_ok() {
                self.document.undo();
            }
            self.tell(done);
        }
    }

    pub(crate) fn redo(&mut self) {
        if let Some(step) = self.document.next() {
            let done = self.view.set_instance_pose(step.instance, step.to);
            if done.is_ok() {
                self.document.redo();
            }
            self.tell(done);
        }
    }

    pub(crate) fn lock(&mut self, instance: u32, locked: bool) {
        if let Some(part) = (self.document.parts.iter_mut()).find(|p| p.instance == instance) {
            part.locked = locked;
        }
        let all = self.document.parts.iter().filter(|p| p.locked);
        self.view.assembly.locked = all.map(|p| p.instance).collect();
    }

    /// What the view tells. Previews need no work here: the panel reads the pose from the view.
    fn take(&mut self, events: Vec<AssemblyEvent>) {
        for event in events {
            match event {
                AssemblyEvent::Committed { instance, from, to } => {
                    self.document.record(Step { instance, from, to });
                    self.message = None;
                }
                AssemblyEvent::Refused(why) => self.tell(Err(why)),
                AssemblyEvent::Selected(_)
                | AssemblyEvent::Began { .. }
                | AssemblyEvent::Cancelled { .. } => self.message = None,
                AssemblyEvent::Previewed { .. } => {}
            }
        }
    }

    /// A number that is taken when Enter is pressed or the field is left, and only if the person
    /// changed its text: what is shown is rounded.
    fn number(&mut self, ui: &mut Ui, field: Field, label: &str, shown: &str) -> Option<f64> {
        let own = self.typed.as_ref().filter(|(f, _)| *f == field);
        let mut text = own.map_or(shown, |(_, t)| t).to_owned();
        let name = ui.label(label);
        let edit = TextEdit::singleline(&mut text);
        let response = ui.add_sized([76.0, 20.0], edit).labelled_by(name.id);
        if response.has_focus() {
            self.typed = Some((field, text));
            return None;
        }
        if !response.lost_focus() {
            return None;
        }
        self.typed = None;
        if text == shown || ui.input(|i| i.key_pressed(Key::Escape)) {
            return None;
        }
        let number = text.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        if number.is_none() {
            self.message = Some(format!("{text:?} is no number"));
        }
        number
    }

    fn parts(&mut self, ui: &mut Ui) {
        ui.strong("Parts");
        for part in self.document.parts.clone() {
            ui.horizontal(|ui| {
                let is_selected = self.view.selected_instance() == Some(part.instance);
                if ui.selectable_label(is_selected, part.name).clicked() {
                    let done = self.view.select_instance(Some(part.instance));
                    self.tell(done);
                }
                let mut locked = part.locked;
                if ui.checkbox(&mut locked, "Lock").changed() {
                    self.lock(part.instance, locked);
                }
            });
        }
    }

    fn settings(&mut self, ui: &mut Ui) {
        ui.strong("Units and steps");
        ui.horizontal(|ui| {
            for unit in LengthUnit::ALL {
                ui.selectable_value(&mut self.view.assembly.unit, unit, unit.symbol());
            }
        });
        let unit = self.view.assembly.unit;
        let snap = self.view.assembly.snap;
        ui.horizontal(|ui| {
            let step = &mut self.view.assembly.snap.length;
            let is_own = matches!(step, LengthStep::Mm(_));
            if (ui.selectable_label(snap.length == LengthStep::Unit, "Default")).clicked() {
                *step = LengthStep::Unit;
            }
            if ui.selectable_label(is_own, "Own").clicked() && !is_own {
                *step = LengthStep::Mm(unit.drag_step() / 2.0);
            }
            if (ui.selectable_label(snap.length == LengthStep::Off, "Off")).clicked() {
                *step = LengthStep::Off;
            }
        });
        if let LengthStep::Mm(mm) = snap.length {
            ui.horizontal(|ui| {
                let label = format!("Step, {}", unit.symbol());
                if let Some(v) = self.number(ui, Field::Step, &label, &unit.number(mm)) {
                    self.view.assembly.snap.length = LengthStep::Mm(unit.to_mm(v));
                }
            });
        }
        ui.horizontal(|ui| {
            let shown = snap.angle.unwrap_or_default().to_string();
            if let Some(v) = self.number(ui, Field::Turn, "Turn step, °", &shown) {
                self.view.assembly.snap.angle = Some(v).filter(|v| *v > 0.0);
            }
        });
        ui.horizontal(|ui| {
            let projection = &mut self.view.camera.projection;
            ui.selectable_value(projection, Projection::Perspective, "Perspective");
            ui.selectable_value(projection, Projection::Parallel, "Orthographic");
        });
    }

    fn pose(&mut self, ui: &mut Ui, instance: u32, pose: Pose) {
        let name = self.document.part(instance).map_or("", |p| p.name);
        ui.strong(format!("Place of {name}"));
        let unit = self.view.assembly.unit;
        egui::Grid::new("pose").num_columns(4).show(ui, |ui| {
            for (i, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                let label = format!("{axis}, {}", unit.symbol());
                let shown = unit.number(pose.position[i]);
                if let Some(v) = self.number(ui, Field::Position(i), &label, &shown) {
                    let mut to = pose;
                    to.position[i] = unit.to_mm(v);
                    self.set_pose(instance, to);
                }
                // Rounded for reading; a person's own text is taken as it is.
                let shown = ((pose.rotation[i] * 1e4).round() / 1e4 + 0.0).to_string();
                let label = format!("R{}, °", axis.to_lowercase());
                if let Some(v) = self.number(ui, Field::Rotation(i), &label, &shown) {
                    let mut to = pose;
                    to.rotation[i] = v;
                    self.set_pose(instance, to);
                }
                ui.end_row();
            }
        });
    }

    fn align(&mut self, ui: &mut Ui, state: &AlignState) {
        ui.strong("Align");
        ui.label(match state.step {
            AlignStep::Source => "Click a face or an edge of the part that moves.",
            AlignStep::Target => "Click a face or an edge of another part.",
            AlignStep::Ready => "Apply, or change the options below.",
        });
        ui.horizontal(|ui| {
            let filter = &mut self.view.assembly.filter;
            ui.selectable_value(filter, FeatureFilter::All, "Both");
            ui.selectable_value(filter, FeatureFilter::Faces, "Faces");
            ui.selectable_value(filter, FeatureFilter::Edges, "Edges");
        });
        for (label, feature, step) in [
            ("Source", state.source, AlignStep::Source),
            ("Target", state.target, AlignStep::Target),
        ] {
            if let Some(feature) = feature {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{label}: {}", describe(&feature)));
                    if ui.small_button("Change").clicked() {
                        let done = self.view.align_again(step);
                        self.tell(done);
                    }
                });
            }
        }
        let mut how = state.how;
        ui.checkbox(&mut how.reversed, "Reversed");
        let unit = self.view.assembly.unit;
        ui.horizontal(|ui| {
            let label = format!("Offset, {}", unit.symbol());
            if let Some(v) = self.number(ui, Field::Offset, &label, &unit.number(how.offset)) {
                how.offset = unit.to_mm(v);
            }
        });
        if how != state.how {
            self.set_alignment(how);
        }
        ui.horizontal(|ui| {
            let apply = egui::Button::new("Apply");
            if ui.add_enabled(state.proposal.is_some(), apply).clicked() {
                let done = self.view.apply_align().map(|_| ());
                self.tell(done);
            }
            if ui.button("Cancel").clicked() {
                self.view.cancel_gesture();
            }
        });
    }

    pub(crate) fn set_alignment(&mut self, how: Alignment) {
        let done = self.view.set_alignment(how);
        self.tell(done);
    }

    fn panel(&mut self, ui: &mut Ui) {
        self.parts(ui);
        ui.separator();
        self.settings(ui);
        ui.separator();
        let selected = self.view.selected_instance();
        // As the view shows it, also in the middle of a drag.
        let pose = selected.and_then(|i| Some((i, self.view.data().instance_pose(i)?)));
        if let Some((instance, pose)) = pose {
            self.pose(ui, instance, pose);
        } else {
            ui.label("Click a part to move it.");
        }
        ui.horizontal(|ui| {
            let undo = ui.add_enabled(self.document.last().is_some(), egui::Button::new("Undo"));
            if undo.clicked() {
                self.undo();
            }
            let redo = ui.add_enabled(self.document.next().is_some(), egui::Button::new("Redo"));
            if redo.clicked() {
                self.redo();
            }
        });
        ui.separator();
        if let Some(state) = self.view.align_state() {
            self.align(ui, &state);
        } else if ui
            .add_enabled(selected.is_some(), egui::Button::new("Align…"))
            .clicked()
        {
            let done = self.view.begin_align();
            self.tell(done);
        }
        if let Some(message) = &self.message {
            ui.label(RichText::new(message).color(ui.visuals().warn_fg_color));
        }
    }

    /// Draws one frame.
    pub fn show(&mut self, ui: &mut Ui) {
        // The same picture whatever theme the system or the browser has.
        ui.ctx().set_theme(egui::Theme::Dark);
        let panel = if ui.available_width() < NARROW {
            egui::Panel::bottom("panel").exact_size(ui.available_height() * 0.45)
        } else {
            egui::Panel::right("panel").exact_size(290.0)
        };
        panel.show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.panel(ui));
        });
        let events = self.view.show(ui, &BTreeSet::new());
        if !events.assembly.is_empty() {
            // The panel was laid out before the view.
            ui.ctx().request_repaint();
        }
        self.take(events.assembly);
    }
}

impl eframe::App for Viewer {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}
