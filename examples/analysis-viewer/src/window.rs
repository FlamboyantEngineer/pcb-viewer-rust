//! The window: the 3D view, a list of the solids and a list of the findings.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::{Scene3dData, Scene3dView};
use ecad_field::Transform;
use ecad_model::Board;
use eframe::egui::{self, Ui};
use pcb_scene3d::analysis::{Analysis, AnalysisOptions, AnalysisView, Role, Solid, SolidId, build};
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
    /// What the controls ask for, which `analysis` was made with once `built` is the same.
    options: AnalysisOptions,
    built: AnalysisOptions,
    analysis: Analysis,
    state: State,
    /// What the 3D view was last given.
    drawn: Option<State>,
    /// Whether the solids changed since then.
    is_rebuilt: bool,
    pub view: Scene3dView,
}

impl Window {
    pub fn new(board: Board, options: AnalysisOptions, analysis: Analysis) -> Self {
        Self {
            board,
            options,
            built: options,
            analysis,
            state: State {
                shown: Shown::Solids(AnalysisView::Roles),
                has_dielectric: true,
                is_placed_twice: false,
                selected: None,
            },
            drawn: None,
            is_rebuilt: false,
            view: Scene3dView::new(Arc::new(Scene3dData::default())),
        }
    }

    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }

    pub fn set_state(&mut self, state: State) {
        self.state = state;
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
        let before = self.drawn.replace(state);
        let is_new = std::mem::take(&mut self.is_rebuilt) || before.is_none();
        let board = |s: State| State {
            selected: None,
            ..s
        };
        if is_new || before.map(board) != Some(board(state)) {
            self.view
                .set_data(Arc::new(self.placed(&self.board_scene())));
        }
        let selection = |s: State| (s.selected, s.is_placed_twice);
        if is_new || before.map(selection) != Some(selection(state)) {
            let solid = state.selected.and_then(|id| self.analysis.solid_scene(id));
            let overlay = solid.map(|scene| Arc::new(self.placed(&scene)));
            self.view.set_net_overlay(overlay);
        }
        // Another selection or tolerance leaves the board where it is.
        if before.is_none_or(|b| b.is_placed_twice != state.is_placed_twice) {
            self.view.fit();
        }
    }

    fn board_scene(&self) -> Scene {
        let Shown::Solids(view) = self.state.shown else {
            return build_scene(&self.board, &SceneOptions::default());
        };
        let mut scene = self.analysis.scene(view);
        if !self.state.has_dielectric {
            let mut solids = self.analysis.solids.iter();
            let is_shown = |s: &Solid| s.role != Role::Dielectric;
            scene.meshes.retain(|_| solids.next().is_some_and(is_shown));
        }
        scene
    }

    /// Makes the solids again when the options are not those they were made with.
    fn rebuild(&mut self) {
        if self.options != self.built {
            self.analysis = build(&self.board, &self.options);
            self.built = self.options;
            self.is_rebuilt = true;
        }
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
            // A large board takes seconds, so not at every step of a drag.
            let tolerance = ui.add(tolerance);
            if tolerance.drag_stopped() || tolerance.lost_focus() {
                self.rebuild();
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
        let index = self.analysis.solids.iter().position(|s| s.id == solid.id);
        let conductor = index
            .and_then(|i| self.analysis.conductor_of(i))
            .and_then(|i| self.analysis.conductors.get(i));
        ui.label(format!(
            "{}: {}, {:.4} mm thick ({}), {:.6} mm³, z {:.4} to {:.4} mm. From {:?}.{}",
            solid.id,
            report::role_name(solid.role),
            solid.thickness,
            report::source_name(solid),
            solid.volume(),
            solid.bottom,
            solid.top,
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

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_egui::OrbitCamera;

    fn window() -> Window {
        let design: ecad_model::Design = serde_json::from_str(crate::DEMO).unwrap();
        let board = design.board.unwrap();
        let options = AnalysisOptions::default();
        let analysis = build(&board, &options);
        Window::new(board, options, analysis)
    }

    fn frame(ctx: &egui::Context, window: &mut Window) {
        let size = egui::vec2(1280.0, 800.0);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| window.show(ui));
        output.textures_delta.clear();
    }

    /// PV-SOLID-7.3
    #[test]
    fn a_selection_is_shown_over_the_board_without_making_it_again() {
        let ctx = egui::Context::default();
        let mut window = window();
        frame(&ctx, &mut window);
        let before = window.view.data().clone();
        assert!(window.view.net_overlay().is_none());
        let id = window.analysis.solids[0].id;
        window.state.selected = Some(id);
        frame(&ctx, &mut window);
        assert!(Arc::ptr_eq(&before, window.view.data()));
        let overlay = window.view.net_overlay().unwrap();
        assert_eq!(overlay.meshes.len(), 1);
        window.state.has_dielectric = false;
        frame(&ctx, &mut window);
        assert!(window.view.data().meshes.len() < before.meshes.len());
    }

    #[test]
    fn another_tolerance_keeps_the_camera() {
        let ctx = egui::Context::default();
        let mut window = window();
        frame(&ctx, &mut window);
        let camera = OrbitCamera {
            distance: 6.0,
            yaw: 12.0,
            ..OrbitCamera::default()
        };
        window.view.restore_camera(camera);
        let before = (window.view.data().clone(), window.analysis.revision);
        window.options.tolerance = 0.05;
        frame(&ctx, &mut window);
        assert_eq!(
            window.analysis.revision, before.1,
            "not before the drag ends"
        );
        window.rebuild();
        frame(&ctx, &mut window);
        assert!(!Arc::ptr_eq(&before.0, window.view.data()));
        assert_ne!(window.analysis.revision, before.1);
        assert_eq!(window.view.camera, camera);
    }
}
