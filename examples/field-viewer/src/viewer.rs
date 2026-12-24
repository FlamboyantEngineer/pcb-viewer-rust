//! The window's contents, without the window: the controls, the two views and the readout.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::{Drawing, Owner};
use ecad_egui::canvas::{DrawingView, Highlight, Overlay, OverlayKind};
use ecad_egui::scene3d::{Scene3dView, ViewPreset};
use ecad_model::layer::Side;
use eframe::egui::{self, Color32, RichText, Ui};

use crate::board::{BoardError, BoardScene, LAYERS};
use crate::fields::{Field, NOTICE};
use crate::state::{Panes, State};

/// A window narrower than this, in points, shows one view at a time.
const NARROW: f32 = 760.0;

/// What the views were last built for. The cameras are not part of it.
#[derive(Debug, Clone, PartialEq)]
struct Built {
    side: Side,
    hidden: BTreeSet<&'static str>,
    lid: bool,
    components: bool,
    pad: Option<String>,
}

impl Built {
    fn of(state: &State) -> Self {
        Self {
            side: state.side,
            hidden: state.hidden.clone(),
            lid: state.lid,
            components: state.components,
            pad: state.pad.clone(),
        }
    }
}

/// The example without its window. Keep it between frames.
#[derive(Debug)]
pub struct Viewer {
    /// The board and its scene.
    pub board: BoardScene,
    /// The 3D view.
    pub scene: Scene3dView,
    /// The 2D view.
    pub drawing: DrawingView,
    drawings: [Arc<Drawing>; 2],
    state: State,
    built: Option<Built>,
    /// The cameras of the state are still to be given to the 3D and the 2D view.
    place: [bool; 2],
}

impl Viewer {
    /// The example showing `state`.
    ///
    /// # Errors
    /// [`BoardError`] when the board cannot be read.
    pub fn new(state: State) -> Result<Self, BoardError> {
        let board = BoardScene::load()?;
        let drawings = [Side::Top, Side::Bottom].map(|side| {
            let options = BoardOptions {
                side,
                ..BoardOptions::default()
            };
            Arc::new(board_drawing(&board.board, &options))
        });
        let mut scene = Scene3dView::new(Arc::clone(&board.data));
        // A highlighted pad is no reason to darken the colours of a field.
        scene.dim = 0.0;
        let mut drawing = DrawingView::new(Arc::clone(&drawings[0]));
        drawing.set_gpu(true);
        Ok(Self {
            scene,
            drawing,
            drawings,
            board,
            state,
            built: None,
            place: [true; 2],
        })
    }

    /// What is shown. The cameras in it follow the views.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Shows something else, with the cameras of `state`.
    pub fn set_state(&mut self, state: State) {
        self.state = state;
        self.place = [true; 2];
    }

    /// Whether the last frame showed the state with its cameras in every open view.
    pub fn settled(&self) -> bool {
        let [scene, drawing] = self.place;
        self.built.as_ref() == Some(&Built::of(&self.state))
            && !match self.state.panes {
                Panes::Both => scene || drawing,
                Panes::Scene => scene,
                Panes::Drawing => drawing,
            }
    }

    /// Gives the views what changed. Neither the board nor its buffers are built again.
    fn build(&mut self) {
        let wanted = Built::of(&self.state);
        if self.built.as_ref() == Some(&wanted) {
            return;
        }
        self.scene.set_data(self.board.visible(&self.state));
        self.scene
            .set_net_overlay(self.board.pad_overlay(&self.state));
        if self.built.as_ref().is_none_or(|b| b.side != wanted.side) {
            let [top, bottom] = &self.drawings;
            self.drawing.set_drawing(Arc::clone(match wanted.side {
                Side::Top => top,
                Side::Bottom => bottom,
            }));
        }
        // Layers the drawing leaves off by itself, such as the mask openings, stay off.
        let drawing = Arc::clone(self.drawing.drawing());
        for layer in &drawing.layers {
            let hidden = (LAYERS.iter())
                .any(|l| l.drawing == Some(layer.key.as_str()) && wanted.hidden.contains(l.id));
            (self.drawing.visible).insert(layer.key.clone(), layer.visible && !hidden);
        }
        self.built = Some(wanted);
    }

    /// Draws everything into the space of `ui`.
    pub fn show(&mut self, ui: &mut Ui) {
        // The same picture whatever theme the system or the browser has.
        ui.ctx().set_theme(egui::Theme::Dark);
        let narrow = ui.available_width() < NARROW;
        egui::Panel::top("controls").show(ui, |ui| self.controls(ui, narrow));
        egui::Panel::bottom("readout").show(ui, |ui| self.readout(ui));
        self.build();
        match self.state.panes {
            Panes::Both if !narrow => {
                let half = ui.available_width() / 2.0;
                egui::Panel::left("scene")
                    .exact_size(half)
                    .resizable(false)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| self.show_scene(ui));
                self.show_drawing(ui);
            }
            Panes::Both | Panes::Scene => {
                self.show_scene(ui);
                // The 2D view gets its camera when it is opened.
                self.place[1] &= self.state.panes != Panes::Both;
            }
            Panes::Drawing => self.show_drawing(ui),
        }
    }

    fn show_scene(&mut self, ui: &mut Ui) {
        let orbit = self.state.orbit;
        let place = std::mem::take(&mut self.place[0]);
        if place {
            self.scene.fit();
            self.scene.camera.yaw = orbit.yaw;
            self.scene.camera.pitch = orbit.pitch;
            self.scene.camera.projection = orbit.projection;
        }
        self.scene.show(ui, &BTreeSet::new());
        // The view fits as it is shown, so what the state says itself comes after.
        if place && (orbit.distance, orbit.target) != (None, None) {
            let camera = &mut self.scene.camera;
            camera.distance = orbit.distance.unwrap_or(camera.distance);
            camera.target = orbit.target.unwrap_or(camera.target);
            ui.ctx().request_repaint();
        }
        let camera = self.scene.camera;
        self.state.orbit.yaw = camera.yaw;
        self.state.orbit.pitch = camera.pitch;
        self.state.orbit.projection = camera.projection;
        self.state.orbit.distance = Some(camera.distance);
        self.state.orbit.target = Some(camera.target);
        if self.scene.unavailable() {
            let at = ui.max_rect().center();
            let text = "3D needs OpenGL 3 or WebGL 2";
            let font = egui::FontId::proportional(14.0);
            ui.painter()
                .text(at, egui::Align2::CENTER_CENTER, text, font, Color32::WHITE);
        }
    }

    fn show_drawing(&mut self, ui: &mut Ui) {
        let place = std::mem::take(&mut self.place[1]);
        if place {
            self.drawing.fit();
        }
        let highlight = Highlight {
            selected: (self.state.pad.iter())
                .flat_map(|name| self.board.pads(name))
                .map(Owner::Pad)
                .collect(),
            ..Highlight::default()
        };
        let origin = self.board.data.origin;
        let probe = self.state.probe.map(|p| Overlay {
            kind: OverlayKind::Point([p[0] as f32 + origin[0], p[1] as f32 + origin[1]]),
            color: Color32::YELLOW,
            label: None,
            active: true,
        });
        let events = self.drawing.show(ui, &highlight, probe.as_slice());
        if place && (self.state.center, self.state.scale) != (None, None) {
            let mut camera = self.drawing.camera;
            camera.center = self.state.center.unwrap_or(camera.center);
            camera.scale = self.state.scale.unwrap_or(camera.scale);
            self.drawing.restore_camera(camera);
            ui.ctx().request_repaint();
        }
        self.state.center = Some(self.drawing.camera.center);
        self.state.scale = Some(self.drawing.camera.scale);
        let (Some(owners), Some([x, y])) = (events.clicked, events.pointer) else {
            return;
        };
        self.state.pad = owners.iter().find_map(|owner| match owner {
            Owner::Pad(i) => self.board.pad_name(*i),
            _ => None,
        });
        // A click means the outer face of the side looked at.
        let half = self.board.scene.thickness / 2.0;
        let z = match self.state.side {
            Side::Top => half,
            Side::Bottom => -half,
        };
        let at = [x - origin[0], y - origin[1]].map(f64::from);
        self.state.probe = Some([at[0], at[1], z]);
        ui.ctx().request_repaint();
    }

    fn controls(&mut self, ui: &mut Ui, narrow: bool) {
        let state = &mut self.state;
        ui.horizontal_wrapped(|ui| {
            let mut panes = state.panes;
            if narrow {
                if panes == Panes::Both {
                    panes = Panes::Scene;
                }
            } else {
                ui.selectable_value(&mut panes, Panes::Both, "3D and 2D");
            }
            ui.selectable_value(&mut panes, Panes::Scene, "3D");
            ui.selectable_value(&mut panes, Panes::Drawing, "2D");
            // A narrow window leaves `view=both` as it is until a tab is pressed.
            if !(narrow && state.panes == Panes::Both && panes == Panes::Scene) {
                state.panes = panes;
            }
            ui.separator();
            ui.menu_button("Layers", |ui| {
                for layer in LAYERS {
                    let mut shown = !state.hidden.contains(layer.id);
                    if ui.checkbox(&mut shown, layer.label).changed() {
                        if shown {
                            state.hidden.remove(layer.id);
                        } else {
                            state.hidden.insert(layer.id);
                        }
                    }
                }
            });
            ui.menu_button("Camera", |ui| {
                for (name, preset) in [
                    ("Top", ViewPreset::Top),
                    ("Bottom", ViewPreset::Bottom),
                    ("Front", ViewPreset::Front),
                    ("Three-quarter", ViewPreset::Iso),
                ] {
                    if ui.button(name).clicked() {
                        self.scene.camera.preset(preset);
                        self.scene.fit();
                    }
                }
                ui.separator();
                ui.radio_value(&mut state.side, Side::Top, "2D from the top");
                ui.radio_value(&mut state.side, Side::Bottom, "2D from the bottom");
            });
            ui.checkbox(&mut state.lid, "Lid");
            ui.checkbox(&mut state.components, "Components");
            egui::ComboBox::from_id_salt("field")
                .selected_text(state.field.map_or("No field", Field::label))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.field, None, "No field");
                    for field in Field::ALL {
                        ui.selectable_value(&mut state.field, Some(field), field.label());
                    }
                });
            if ui.button("Copy state").clicked() {
                ui.ctx().copy_text(state.to_string());
            }
        });
    }

    fn readout(&self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            let Some(field) = self.state.field else {
                ui.label("Click the 2D view to place the probe.");
                return;
            };
            ui.label(RichText::new(NOTICE).strong().color(Color32::ORANGE));
            ui.separator();
            ui.label(field.label());
            ui.separator();
            match self.state.probe {
                Some(p) => {
                    let [x, y, z] = p;
                    ui.monospace(format!(
                        "{}{} at x {x:.3}, y {y:.3}, z {z:.3} mm (scene)",
                        field.at(p),
                        field
                            .unit()
                            .map(|unit| format!(" {unit}"))
                            .unwrap_or_default()
                    ));
                }
                None => {
                    ui.label("Click the 2D view to place the probe.");
                }
            }
        });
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

    fn frame(viewer: &mut Viewer, width: f32) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 600.0),
            )),
            ..egui::RawInput::default()
        };
        // The painted shapes need a GPU; the state after the frame does not.
        let mut output = ctx.run_ui(input, |ui| viewer.show(ui));
        output.textures_delta.clear();
    }

    fn viewer(words: &str) -> Viewer {
        let mut state = State::default();
        for word in words.split_whitespace() {
            state.set(word).unwrap();
        }
        Viewer::new(state).unwrap()
    }

    #[test]
    fn a_wide_window_shows_both_views_and_a_narrow_one_the_first() {
        let mut wide = viewer("");
        frame(&mut wide, 1000.0);
        assert!(wide.settled());
        assert!(wide.state().scale.is_some() && wide.state().orbit.distance.is_some());
        let mut narrow = viewer("");
        frame(&mut narrow, 400.0);
        assert!(narrow.settled());
        assert_eq!(narrow.state().panes, Panes::Both);
        assert_eq!(narrow.state().scale, None);
    }

    #[test]
    fn the_cameras_of_a_state_reach_the_views_and_stay_as_layers_change() {
        let mut v = viewer("yaw=20 distance=30 target=5,1,0 center=112,-91 scale=25 side=bottom");
        frame(&mut v, 1000.0);
        assert_eq!(v.scene.camera.distance, 30.0);
        assert_eq!(v.scene.camera.target, [5.0, 1.0, 0.0]);
        assert_eq!(v.drawing.camera.scale, 25.0);
        assert!(v.drawing.camera.mirrored);
        let before = v.state().to_string();
        v.state.lid = true;
        v.state.hidden.insert("top_silkscreen");
        frame(&mut v, 1000.0);
        assert!(!v.drawing.is_visible("top_silkscreen"));
        let words = v.state().to_string();
        assert_eq!(
            words
                .replace(" hide=top_silkscreen", "")
                .replace("lid=on", "lid=off"),
            before
        );
    }
}
