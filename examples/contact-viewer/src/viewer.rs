//! The window: the assembly, the list of what was found and the pair picked in it.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::contact::{ContactPanel, PairLook};
use ecad_egui::scene3d::{Scene3dData, Scene3dView};
use ecad_field::Transform;
use eframe::egui::{self, Panel, Slider, Ui};
use pcb_scene3d::contact::{Assembly, BodyId, Report, Settings};
use pcb_scene3d::math::{mul, translate};

use crate::model::{CONNECTOR, LID, Part, parts};

/// The body whose model could not be had.
const MISSING: BodyId = 22;
/// How often a check may ask whether to go on in one frame. This keeps the window answering.
const ASKS: u32 = 2_000;

/// What the scene is made of; another one is made when this changes.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    hidden: BTreeSet<BodyId>,
    shift: f64,
}

/// The example.
#[derive(Debug)]
pub struct Viewer {
    parts: Vec<Part>,
    assembly: Assembly,
    report: Report,
    /// The list and its filters.
    pub panel: ContactPanel,
    /// The scene.
    pub view: Scene3dView,
    /// Bodies that are not drawn. They are checked all the same.
    pub hidden: BTreeSet<BodyId>,
    /// How far the connector is moved along X, millimetres.
    pub shift: f64,
    look: PairLook,
    shown: Option<Shown>,
    /// Bring the picked pair into view with the next frame.
    pub focus: bool,
}

impl Viewer {
    /// The assembly with its lid off the picture, not yet checked.
    ///
    /// # Errors
    /// When a body of the assembly cannot be used.
    pub fn new() -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let parts = parts()?;
        let mut assembly = Assembly::new(Settings::default())?;
        for part in &parts {
            assembly.insert(part.id, 1, Arc::clone(&part.geometry), part.pose)?;
        }
        assembly.insert_unavailable(MISSING, 1, "it has no 3D model")?;
        let report = assembly.check(&|_| false);
        let mut view = Scene3dView::new(Arc::new(Scene3dData::default()));
        view.camera.yaw = -60.0;
        view.camera.pitch = 32.0;
        Ok(Self {
            parts,
            assembly,
            report,
            panel: ContactPanel::default(),
            view,
            hidden: BTreeSet::from([LID]),
            shift: 0.0,
            look: PairLook::default(),
            shown: None,
            focus: false,
        })
    }

    /// What is known so far.
    pub fn report(&self) -> &Report {
        &self.report
    }

    fn name(parts: &[Part], id: BodyId) -> String {
        let Some(part) = parts.iter().find(|p| p.id == id) else {
            return "Antenna".to_owned();
        };
        let copies: Vec<BodyId> = (parts.iter())
            .filter(|p| p.name == part.name)
            .map(|p| p.id)
            .collect();
        match copies.iter().position(|c| *c == id) {
            Some(place) if copies.len() > 1 => format!("{} {}", part.name, place + 1),
            _ => part.name.to_owned(),
        }
    }

    /// Puts the scene together: the geometry of a part is uploaded once however often it is placed.
    fn scene(&self) -> Result<Scene3dData, ecad_field::FieldError> {
        let mut scene = Scene3dData::default();
        for part in &self.parts {
            if self.hidden.contains(&part.id) {
                continue;
            }
            let pose = self.assembly.pose(part.id).unwrap_or(&part.pose);
            let first = scene.meshes.len();
            scene.append(&part.scene, &Transform::new(*pose)?, part.id as u32, 0)?;
            // So that a click tells which body it hit.
            for mesh in &mut scene.meshes[first..] {
                mesh.component = Some(part.id as usize);
            }
        }
        Ok(scene)
    }

    /// Shows the picked pair in its colours. The scene stays as it is.
    fn highlight(&mut self) {
        let highlight = self.panel.selected.map(|pair| {
            self.look.highlight(self.view.data(), |mesh| {
                pair.iter().position(|b| *b == BodyId::from(mesh.instance))
            })
        });
        self.view.set_highlight(highlight.map(Arc::new));
    }

    fn settle(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let now = Shown {
            hidden: self.hidden.clone(),
            shift: self.shift,
        };
        if self.shown.as_ref() != Some(&now) {
            if let Some(part) = self.parts.iter().find(|p| p.id == CONNECTOR) {
                let moved = mul(&translate(self.shift, 0.0, 0.0), &part.pose);
                self.assembly.set_pose(CONNECTOR, moved)?;
            }
            self.view.set_data(Arc::new(self.scene()?));
            self.shown = Some(now);
            self.report = self.assembly.check_some(ASKS);
            self.highlight();
        } else if !self.report.is_finished() {
            self.report = self.assembly.check_some(ASKS);
        }
        Ok(())
    }

    /// Shows everything in `ui`.
    pub fn show(&mut self, ui: &mut Ui) {
        if let Err(error) = self.settle() {
            ui.label(error.to_string());
            return;
        }
        Panel::left("contacts").default_size(330.0).show(ui, |ui| {
            ui.heading("Contacts and clashes");
            ui.weak("Candidates from geometry. Touching does not mean connected.");
            let slider = Slider::new(&mut self.shift, -2.0..=1.0)
                .step_by(0.05)
                .suffix(" mm");
            ui.add(slider.text("Move the connector"));
            ui.horizontal(|ui| {
                let mut is_open = self.hidden.contains(&LID);
                if ui.checkbox(&mut is_open, "Hide the lid").changed() {
                    self.hide(LID, is_open);
                }
                let kept = self.report.pairs.len() - self.report.computed;
                ui.weak(format!("{} computed, {kept} kept", self.report.computed));
            });
            ui.separator();
            let parts = &self.parts;
            let name = |id| Self::name(parts, id);
            let events = self.panel.show(ui, &self.report, name);
            self.focus |= events.focus.is_some();
            if events.changed {
                self.highlight();
            }
        });
        egui::CentralPanel::no_frame().show(ui, |ui| {
            let events = self.view.show(ui, &BTreeSet::new());
            if let Some(hit) = events.clicked {
                self.panel.filter.body = hit.map(|c| c as BodyId);
            }
            if let (Some(pair), Some(response)) = (self.panel.result(&self.report), events.response)
            {
                let painter = ui.painter_at(response.rect);
                self.look.paint(&painter, &self.view, pair);
                if std::mem::take(&mut self.focus) {
                    self.look.focus(&mut self.view, pair);
                    ui.ctx().request_repaint();
                }
            }
        });
        let now = (&self.hidden, self.shift.to_bits());
        let is_same = self
            .shown
            .as_ref()
            .is_some_and(|s| (&s.hidden, s.shift.to_bits()) == now && self.report.is_finished());
        if !is_same {
            ui.ctx().request_repaint();
        }
    }

    /// Draws a body or leaves it out. What is checked stays the same.
    pub fn hide(&mut self, body: BodyId, is_hidden: bool) {
        if is_hidden {
            self.hidden.insert(body);
        } else {
            self.hidden.remove(&body);
        }
    }

    /// Picks the first pair of bodies with these names.
    pub fn pick(&mut self, a: &str, b: &str) {
        let named = |id, name: &str| self.parts.iter().any(|p| p.id == id && p.name == name);
        let found = self.report.pairs.iter().find(|p| {
            let [s, t] = p.bodies;
            (named(s, a) && named(t, b)) || (named(s, b) && named(t, a))
        });
        self.panel.selected = found.map(|p| p.bodies);
        self.highlight();
    }
}

impl eframe::App for Viewer {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::contact::Class;

    fn checked() -> Viewer {
        let mut viewer = Viewer::new().unwrap();
        for _ in 0..200 {
            viewer.settle().unwrap();
            if viewer.report.is_finished() {
                return viewer;
            }
        }
        panic!("the check does not end");
    }

    #[test]
    fn a_check_in_steps_finds_what_one_without_a_stop_finds() {
        let first = Viewer::new().unwrap();
        assert!(!first.report.is_finished());
        let viewer = checked();
        let mut whole = Viewer::new().unwrap();
        let report = whole.assembly.check(&|_| true);
        assert_eq!(viewer.report.pairs, report.pairs);
    }

    #[test]
    fn hiding_a_body_changes_the_picture_and_not_the_result() {
        let mut viewer = checked();
        let before = viewer.report.pairs.clone();
        let bodies = |v: &Viewer| {
            let drawn = v.view.data().meshes.iter().map(|m| m.id.instance);
            drawn.collect::<BTreeSet<_>>().len()
        };
        let drawn = bodies(&viewer);
        viewer.hide(LID, false);
        viewer.settle().unwrap();
        assert_eq!(bodies(&viewer), drawn + 1);
        assert_eq!((viewer.report.computed, &viewer.report.pairs), (0, &before));
        viewer.hide(CONNECTOR, true);
        viewer.settle().unwrap();
        assert_eq!(viewer.report.pairs, before);
    }

    #[test]
    fn moving_the_connector_changes_its_pairs_only() {
        let mut viewer = checked();
        let class = |v: &Viewer| v.report.pair(1, CONNECTOR).unwrap().class;
        assert_eq!(class(&viewer), Class::Overlapping);
        let others = |v: &Viewer| {
            let pairs = v.report.pairs.iter();
            let apart = pairs.filter(|p| !p.bodies.contains(&CONNECTOR));
            apart.cloned().collect::<Vec<_>>()
        };
        let before = others(&viewer);
        for (shift, expected) in [
            (-0.4, Class::Touching),
            (-0.45, Class::WithinTolerance),
            (0.0, Class::Overlapping),
        ] {
            viewer.shift = shift;
            viewer.settle().unwrap();
            assert!(viewer.report.is_finished());
            assert_eq!(class(&viewer), expected, "{shift}");
            assert!(viewer.report.computed <= 5, "{}", viewer.report.computed);
        }
        assert_eq!(others(&viewer), before);
    }
}
