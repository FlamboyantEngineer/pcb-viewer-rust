//! The window: the 3D view with a panel beside it.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::Projection;
use ecad_egui::assembly::{Features, LengthUnit, Pose};
use ecad_egui::measure::{Direction, MeasureEvent, Measurer, PickFilter, Quantity};
use ecad_egui::scene3d::{Scene3dData, Scene3dView, ViewPreset};
use eframe::egui::{self, Ui};

use crate::parts::{BLOCKS, SIDE, bench, name};

const QUANTITIES: [(&str, Quantity); 6] = [
    ("Distance", Quantity::Distance),
    ("Along axis", Quantity::Along(Direction::X)),
    ("Clearance", Quantity::Clearance),
    ("Angle", Quantity::Angle),
    ("Radius", Quantity::Radius),
    ("Area", Quantity::Area),
];
const FILTERS: [(&str, PickFilter); 6] = [
    ("Auto", PickFilter::Auto),
    ("Points", PickFilter::Points),
    ("Edges", PickFilter::Edges),
    ("Faces", PickFilter::Faces),
    ("Axes", PickFilter::Axes),
    ("Bodies", PickFilter::Bodies),
];
const AXES: [(&str, Direction); 3] = [
    ("X", Direction::X),
    ("Y", Direction::Y),
    ("Z", Direction::Z),
];

/// The example's state. A host with a document would keep the queries of the dimensions there.
pub struct Viewer {
    /// The 3D view.
    pub scene: Scene3dView,
    /// All parts. The view has the ones that are not hidden.
    all: Scene3dData,
    hidden: BTreeSet<u32>,
    /// How far block B was moved.
    shift: f64,
    /// Measures without the view, to compare.
    calls: (Measurer, Features),
    /// What happened last.
    pub said: String,
}

impl Viewer {
    /// The bench in Measure mode.
    ///
    /// # Errors
    /// None with the parts of this example.
    pub fn new() -> Result<Self, String> {
        let all = bench().map_err(|e| e.to_string())?;
        let mut scene = Scene3dView::new(Arc::new(all.clone()));
        scene.set_measuring(true);
        scene.camera.preset(ViewPreset::Iso);
        Ok(Self {
            scene,
            all,
            hidden: BTreeSet::new(),
            shift: 0.0,
            calls: (Measurer::default(), Features::default()),
            said: String::new(),
        })
    }

    fn refresh(&mut self) {
        // Gone from the scene of the view, so its dimensions there have no value until it is back.
        // A call with the whole scene still gives one.
        let shown = self.all.filtered(|m| !self.hidden.contains(&m.id.instance));
        self.scene.set_data(Arc::new(shown));
    }

    /// Shows or hides a part.
    pub fn hide(&mut self, instance: u32, hidden: bool) {
        let changed = if hidden {
            self.hidden.insert(instance)
        } else {
            self.hidden.remove(&instance)
        };
        if changed {
            self.refresh();
        }
    }

    /// Moves block B along X from where it was made.
    pub fn shift(&mut self, by: f64) {
        self.shift = by;
        if let Err(e) = (self.all).set_instance_pose(BLOCKS[1], Pose::at([by, 0.0, 0.0])) {
            self.said = e.to_string();
        }
        self.refresh();
    }

    /// Loads all parts again, as a host does after a model was repaired. Dimensions of the old
    /// geometry then say that they are stale.
    pub fn replace(&mut self) {
        match bench() {
            Ok(all) => self.all = all,
            Err(e) => self.said = e.to_string(),
        }
        self.shift(self.shift);
    }

    /// Draws the panel and the view.
    pub fn show(&mut self, ui: &mut Ui) {
        egui::Panel::right("measure")
            .exact_size(290.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.panel(ui));
            });
        let events = self.scene.show(ui, &BTreeSet::new());
        for event in events.measure {
            self.said = match event {
                MeasureEvent::Picked(_) => "Picked".to_owned(),
                MeasureEvent::Refused(why) => format!("Refused: {why}"),
                MeasureEvent::Measured { measurement, .. } => {
                    format!("Measured {}", measurement.text(self.scene.measure.unit))
                }
                MeasureEvent::Cancelled => "Cancelled".to_owned(),
                _ => continue,
            };
        }
    }

    fn panel(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        let mut on = self.scene.is_measuring();
        ui.checkbox(&mut on, "Measure mode");
        self.scene.set_measuring(on);
        let settings = &mut self.scene.measure;
        ui.horizontal_wrapped(|ui| {
            for (label, quantity) in QUANTITIES {
                let same =
                    std::mem::discriminant(&settings.quantity) == std::mem::discriminant(&quantity);
                if ui.selectable_label(same, label).clicked() && !same {
                    settings.quantity = quantity;
                }
            }
        });
        if let Quantity::Along(along) = &mut settings.quantity {
            ui.horizontal(|ui| {
                ui.label("Axis");
                for (label, direction) in AXES {
                    ui.selectable_value(along, direction, label);
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("Pick");
            for (label, filter) in FILTERS {
                ui.selectable_value(&mut settings.filter, filter, label);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Unit");
            for unit in LengthUnit::ALL {
                ui.selectable_value(&mut settings.unit, unit, unit.symbol());
            }
        });
        ui.horizontal(|ui| {
            let projection = &mut self.scene.camera.projection;
            ui.selectable_value(projection, Projection::Perspective, "Perspective");
            ui.selectable_value(projection, Projection::Parallel, "Orthographic");
        });
        ui.separator();
        self.under_way(ui);
        ui.separator();
        self.dimensions(ui);
        ui.separator();
        self.parts(ui);
    }

    fn under_way(&mut self, ui: &mut Ui) {
        let Some(state) = self.scene.measure_state() else {
            ui.label("Clicks select as without Measure mode.");
            return;
        };
        ui.strong(state.prompt);
        let unit = self.scene.measure.unit;
        let value = (state.preview).map_or_else(|| "-".to_owned(), |m| m.text(unit));
        ui.label(format!("{} picked, value {value}", state.picks.len()));
        let problem = state.problem.map(|p| p.to_string()).unwrap_or_default();
        ui.colored_label(ui.visuals().warn_fg_color, problem);
        ui.horizontal(|ui| {
            let is_area = self.scene.measure.quantity == Quantity::Area;
            let ready = !state.picks.is_empty();
            if ui
                .add_enabled(ready && is_area, egui::Button::new("Finish"))
                .clicked()
                && let Err(e) = self.scene.finish_measuring()
            {
                self.said = e.to_string();
            }
            if ui
                .add_enabled(ready, egui::Button::new("Cancel (Esc)"))
                .clicked()
            {
                self.scene.cancel_measuring();
            }
        });
        ui.label(self.said.as_str());
    }

    fn dimensions(&mut self, ui: &mut Ui) {
        ui.strong("Dimensions, and the same by a call");
        let unit = self.scene.measure.unit;
        let mut gone = None;
        for annotation in self.scene.annotations() {
            // As a program without a window would ask.
            let (measurer, features) = &mut self.calls;
            let call = measurer.measure(&self.all, features, &annotation.query);
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("x").clicked() {
                    gone = Some(annotation.id);
                }
                match &annotation.result {
                    Ok(m) => ui.label(format!("{} {}", m.text(unit), m.tolerance_text(unit))),
                    Err(e) => ui.colored_label(ui.visuals().warn_fg_color, e.to_string()),
                };
                ui.weak(match call {
                    call if call == annotation.result => "same".to_owned(),
                    Ok(m) => format!("by a call {}", m.text(unit)),
                    Err(e) => format!("by a call: {e}"),
                });
            });
        }
        if let Some(id) = gone {
            self.scene.remove_annotation(id);
        }
        if ui.button("Clear").clicked() {
            self.scene.clear_annotations();
        }
    }

    fn parts(&mut self, ui: &mut Ui) {
        ui.strong("Parts");
        for instance in self.all.instances() {
            let mut shown = !self.hidden.contains(&instance);
            if ui.checkbox(&mut shown, name(instance)).changed() {
                self.hide(instance, !shown);
            }
        }
        let mut shift = self.shift;
        let slider = egui::Slider::new(&mut shift, -SIDE..=SIDE).text("move block B, mm");
        if ui.add(slider).changed() {
            self.shift(shift);
        }
        if ui.button("Replace all models").clicked() {
            self.replace();
        }
    }
}

impl eframe::App for Viewer {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}
