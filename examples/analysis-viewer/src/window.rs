//! The window: the 3D view, a list of the solids and a list of the findings.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::{Scene3dData, Scene3dView};
use ecad_field::Transform;
use ecad_model::Board;
use eframe::egui::{self, Ui};
use pcb_scene3d::analysis::{Analysis, AnalysisOptions, AnalysisView, Role, SolidId, build};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{Scene, SceneOptions, build_scene};

use crate::report;

/// Space between the two placements, millimetres.
const GAP: f64 = 3.0;

/// What the 3D view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// The scene for pictures, with solder mask.
    Picture,
    /// The solids, coloured by what is asked.
    Solids(AnalysisView),
}

impl Shown {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Picture, "Picture"),
        (Self::Solids(AnalysisView::Roles), "Roles"),
        (Self::Solids(AnalysisView::Conductors), "Conductors"),
        (Self::Solids(AnalysisView::Quality), "Quality"),
    ];

    fn legend(self) -> &'static str {
        match self {
            Self::Picture => "The scene for pictures: faces without thickness, not for analysis.",
            Self::Solids(AnalysisView::Roles) => {
                "Foil copper, hole walls yellow, castellations orange, caps light blue, plated \
                 edges green, fills violet."
            }
            Self::Solids(AnalysisView::Conductors) => {
                "One colour for each group of conductors that touch."
            }
            Self::Solids(AnalysisView::Quality) => {
                "Thickness from the board grey, assumed amber, nets that touch red."
            }
        }
    }
}

/// What a picture is taken of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct State {
    pub shown: Shown,
    pub has_dielectric: bool,
    pub is_placed_twice: bool,
    pub selected: Option<SolidId>,
}

pub struct Window {
    board: Board,
    options: AnalysisOptions,
    analysis: Analysis,
    state: State,
    /// What the 3D view was last given.
    drawn: Option<State>,
    pub view: Scene3dView,
}

impl Window {
    pub fn new(board: Board, options: AnalysisOptions, analysis: Analysis) -> Self {
        Self {
            board,
            options,
            analysis,
            state: State {
                shown: Shown::Solids(AnalysisView::Roles),
                has_dielectric: true,
                is_placed_twice: false,
                selected: None,
            },
            drawn: None,
            view: Scene3dView::new(Arc::new(Scene3dData::default())),
        }
    }

    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }

    pub fn set_state(&mut self, state: State) {
        self.state = state;
    }

    /// The meshes of the solids that `keep` takes.
    fn solids(&self, view: AnalysisView, keep: impl Fn(SolidId, Role) -> bool) -> Scene {
        let mut scene = self.analysis.scene(view);
        let mut solids = self.analysis.solids.iter();
        scene
            .meshes
            .retain(|_| solids.next().is_some_and(|s| keep(s.id, s.role)));
        scene
    }

    /// A scene once, or again beside itself turned by 90°.
    fn placed(&self, scene: &Scene) -> Scene3dData {
        let once = Scene3dData::from_scene(scene, &self.board, &mut NoModels);
        if !self.state.is_placed_twice {
            return once;
        }
        let bbox = self.board.bbox();
        let size = [bbox.width(), bbox.height()].map(ecad_model::geometry::to_mm);
        let x = f64::midpoint(size[0], size[1]) + GAP;
        let mut both = once.clone();
        #[rustfmt::skip]
        let turned = Transform::new([
            0.0, 1.0, 0.0, 0.0,
            -1.0, 0.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            x, 0.0, 0.0, 1.0,
        ]);
        let parts = self.board.components.len();
        let added = turned.and_then(|turned| both.append(&once, &turned, 1, parts));
        if added.is_ok() { both } else { once }
    }

    /// Gives the 3D view what the controls ask for, when that has changed.
    fn update(&mut self) {
        let state = self.state;
        let Some(before) = self.drawn.replace(state) else {
            self.draw();
            self.view.fit();
            return;
        };
        if before != state {
            self.draw();
        }
        if before.is_placed_twice != state.is_placed_twice {
            self.view.fit();
        }
    }

    fn draw(&mut self) {
        let state = self.state;
        let scene = match state.shown {
            Shown::Picture => build_scene(&self.board, &SceneOptions::default()),
            Shown::Solids(view) => self.solids(view, |_, role| {
                state.has_dielectric || role != Role::Dielectric
            }),
        };
        self.view.set_data(Arc::new(self.placed(&scene)));
        let overlay = state.selected.map(|id| {
            let solid = self.solids(AnalysisView::Roles, |other, _| other == id);
            Arc::new(self.placed(&solid))
        });
        self.view.set_net_overlay(overlay);
    }

    fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (shown, name) in Shown::ALL {
                ui.selectable_value(&mut self.state.shown, shown, name);
            }
            ui.separator();
            ui.checkbox(&mut self.state.has_dielectric, "Dielectric");
            ui.checkbox(&mut self.state.is_placed_twice, "Two placements");
            if ui.button("Fit").clicked() {
                self.view.fit();
            }
            ui.separator();
            ui.label("Chord tolerance");
            let tolerance = egui::DragValue::new(&mut self.options.tolerance)
                .range(0.0001..=0.1)
                .speed(0.0005)
                .suffix(" mm");
            if ui.add(tolerance).changed() {
                self.analysis = build(&self.board, &self.options);
                self.drawn = None;
            }
        });
        ui.label(self.state.shown.legend());
    }

    fn list(&mut self, ui: &mut Ui) {
        ui.heading(format!("{} solids", self.analysis.solids.len()));
        let height = ui.text_style_height(&egui::TextStyle::Body);
        let count = self.analysis.solids.len();
        let area = egui::ScrollArea::vertical().auto_shrink([false, false]);
        area.show_rows(ui, height, count, |ui, rows| {
            for solid in self.analysis.solids.get(rows).unwrap_or_default() {
                let is_selected = self.state.selected == Some(solid.id);
                let net = solid.net.map(|net| report::net_name(&self.board, net));
                let text = format!("{}  {}", solid.id, net.unwrap_or_default());
                if ui.selectable_label(is_selected, text).clicked() {
                    self.state.selected = (!is_selected).then_some(solid.id);
                }
            }
        });
    }

    fn details(&self, ui: &mut Ui) {
        let solid = self.state.selected.and_then(|id| self.analysis.solid(id));
        let Some(solid) = solid else {
            ui.label("Select a solid in the list to highlight it.");
            return;
        };
        let (bottom, top) = solid.depths();
        let index = self.analysis.solids.iter().position(|s| s.id == solid.id);
        let conductor = index
            .and_then(|i| self.analysis.conductor_of(i))
            .and_then(|i| self.analysis.conductors.get(i));
        ui.label(format!(
            "{}: {}, {:.4} mm thick ({}), {:.6} mm³, z {bottom:.4} to {top:.4} mm. From {:?}.{}",
            solid.id,
            report::role_name(solid.role),
            solid.thickness,
            report::source_name(solid),
            solid.volume(),
            solid.origins,
            conductor.map_or_else(String::new, |c| format!(
                " Joined with {} other solids of {}.",
                c.solids.len() - 1,
                report::nets(&self.board, &c.nets)
            ))
        ));
        if self.state.is_placed_twice {
            ui.label("Both placements have this solid under the same id.");
        }
    }

    fn findings(&self, ui: &mut Ui) {
        ui.heading(format!("{} findings", self.analysis.findings.len()));
        let area = egui::ScrollArea::vertical().auto_shrink([false, true]);
        area.max_height(140.0).show(ui, |ui| {
            for finding in &self.analysis.findings {
                let severity = report::severity_name(finding.severity());
                ui.label(format!("{severity}: {finding}"));
            }
        });
    }

    pub fn show(&mut self, ui: &mut Ui) {
        egui::Panel::top("controls").show(ui, |ui| self.controls(ui));
        egui::Panel::bottom("findings").show(ui, |ui| {
            self.details(ui);
            ui.separator();
            self.findings(ui);
        });
        egui::Panel::left("solids")
            .default_size(260.0)
            .show(ui, |ui| self.list(ui));
        self.update();
        egui::CentralPanel::no_frame().show(ui, |ui| {
            self.view.show(ui, &BTreeSet::new());
        });
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}
