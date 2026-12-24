//! The window's contents, without the window: the controls, the two views and the readout.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::{Drawing, Owner};
use ecad_egui::canvas::{DrawingView, Highlight, Overlay, OverlayKind};
use ecad_egui::field::{FieldLayer, Pin, Probe, Surroundings, color_legend};
use ecad_egui::scene3d::{Scene3dView, ViewPreset};
use ecad_egui::section::{
    Facing, Section, SectionPlane, SectionView, layer_heights, section_controls,
};
use ecad_egui::{FieldPlane, PlaneDrag};
use ecad_field::{Reading, Stats, Volume};
use ecad_model::layer::Side;
use eframe::egui::{self, Color32, RichText, Ui};

use crate::board::{BoardError, BoardScene, LAYERS};
use crate::fields::{Field, NOTICE};
use crate::heatmap::heatmap;
use crate::planes;
use crate::state::{Covered, Cuts, Panes, Sampled, Source, State};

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
    around: Surroundings,
    /// What the values of the field follow from.
    field: (Option<Field>, Covered, bool),
    colours: (bool, Option<[f32; 2]>),
}

impl Built {
    fn of(state: &State) -> Self {
        Self {
            side: state.side,
            hidden: state.hidden.clone(),
            lid: state.lid,
            components: state.components,
            pad: state.pad.clone(),
            around: state.around,
            field: (state.field, state.on, state.gaps),
            colours: (state.isolines, state.range),
        }
    }
}

/// What the planes were last made for. They are made again as they move, and nothing else is.
#[derive(Debug, Clone, PartialEq)]
struct Laid {
    cut: Option<SectionPlane>,
    cuts: Cuts,
    slab: Option<f64>,
    plane: Sampled,
    source: Source,
}

impl Laid {
    fn of(state: &State) -> Self {
        Self {
            cut: state.cut,
            cuts: state.cuts,
            slab: state.slab,
            plane: state.plane,
            source: state.source,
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
    heatmap: Option<(Arc<FieldLayer>, Stats)>,
    /// The view of the section.
    pub section: SectionView,
    laid: Option<Laid>,
    volume: Option<Arc<dyn Volume<f32>>>,
    plane: Option<Arc<FieldPlane>>,
    /// What the pointer reads, in whichever view it is.
    hovered: Option<Probe>,
    pinned: Option<Probe>,
    /// Where the 3D view is, and the legend over it.
    area: egui::Rect,
    over: egui::Rect,
    /// The cameras of the state are still to be given to the 3D view, the 2D view and the section.
    place: [bool; 3],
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
            heatmap: None,
            section: SectionView::default(),
            laid: None,
            volume: None,
            plane: None,
            hovered: None,
            pinned: None,
            area: egui::Rect::NOTHING,
            over: egui::Rect::NOTHING,
            place: [true; 3],
        })
    }

    /// What is shown. The cameras in it follow the views.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Shows something else, with the cameras of `state`.
    pub fn set_state(&mut self, state: State) {
        self.state = state;
        self.place = [true; 3];
        self.pinned = None;
    }

    /// Whether the last frame showed the state with its cameras in every open view.
    pub fn settled(&self) -> bool {
        let [scene, drawing, section] = self.place;
        self.built.as_ref() == Some(&Built::of(&self.state))
            && !match self.state.panes {
                Panes::Both => scene || drawing,
                Panes::Scene => scene,
                // A narrow window shows no scene beside it.
                Panes::Section => section,
                Panes::Drawing => drawing,
            }
    }

    /// Gives the views what changed. Neither the board nor its buffers are built again.
    fn build(&mut self) {
        let wanted = Built::of(&self.state);
        if self.built.as_ref() != Some(&wanted) {
            self.build_scene(wanted);
        }
        let wanted = Laid::of(&self.state);
        if self.laid.as_ref() != Some(&wanted) {
            self.lay(wanted);
        }
    }

    /// Puts the cut and the plane with values where they belong.
    fn lay(&mut self, wanted: Laid) {
        let data = &self.board.data;
        let clip = planes::clip(data, &self.state);
        debug_assert!(clip.is_ok(), "{clip:?}");
        self.scene.clip = clip.ok().flatten();
        let source = |l: &Laid| (l.source, l.plane != Sampled::Off);
        if self.laid.as_ref().map(source) != Some(source(&wanted)) {
            let volume = planes::volume(data, &self.state);
            debug_assert!(volume.is_ok(), "{volume:?}");
            self.volume = volume.ok().flatten();
        }
        let made = match (&self.volume, &self.heatmap) {
            (Some(volume), Some((layer, _))) => {
                planes::plane(data, &self.state, volume, layer.scale())
            }
            _ => Ok(None),
        };
        debug_assert!(made.is_ok(), "{made:?}");
        self.plane = made.ok().flatten().map(Arc::new);
        self.scene
            .set_field_planes(self.plane.iter().map(Arc::clone).collect());
        if self.laid.replace(wanted).is_none() {
            // The same place, in the new field.
            self.pinned = self.pinned.take().and_then(|p| self.scene.read_again(&p));
        }
    }

    fn build_scene(&mut self, wanted: Built) {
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
        let before = self.built.as_ref();
        if before.is_none_or(|b| (b.field, b.colours) != (wanted.field, wanted.colours)) {
            let made = heatmap(&self.board.data, &self.state);
            debug_assert!(made.is_ok(), "{made:?}");
            self.heatmap = made.ok().flatten().map(|layer| {
                let stats = layer.stats();
                (Arc::new(layer), stats)
            });
            let layers: Vec<_> = self.heatmap.iter().map(|(l, _)| Arc::clone(l)).collect();
            self.scene.set_fields(layers.clone());
            self.drawing.set_fields(&self.board.data, layers);
            self.laid = None;
        }
        self.scene.surroundings = wanted.around;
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
        let before = self.hovered.take();
        match self.state.panes {
            Panes::Both if !narrow => {
                self.beside(ui);
                self.show_drawing(ui);
            }
            Panes::Both | Panes::Scene => {
                self.show_scene(ui);
                // The 2D view gets its camera when it is opened.
                self.place[1] &= self.state.panes != Panes::Both;
            }
            Panes::Drawing => self.show_drawing(ui),
            Panes::Section if !narrow => {
                self.beside(ui);
                self.show_section(ui);
            }
            Panes::Section => {
                self.area = egui::Rect::NOTHING;
                self.show_section(ui);
            }
        }
        if self.hovered != before {
            // The line below the views was laid out before them.
            ui.ctx().request_repaint();
        }
    }

    /// The 3D view in the left half.
    fn beside(&mut self, ui: &mut Ui) {
        let half = ui.available_width() / 2.0;
        egui::Panel::left("scene")
            .exact_size(half)
            .resizable(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.show_scene(ui));
    }

    fn pins(&self) -> Vec<Pin> {
        let label = self.state.pad.clone().unwrap_or_default();
        let pin = |probe: &Probe| Pin {
            probe: probe.clone(),
            label: label.clone(),
        };
        self.pinned.iter().map(pin).collect()
    }

    /// Takes the plane in the hand to where it is dragged.
    fn drag(&mut self, drag: &PlaneDrag) {
        let heights = layer_heights(&self.board.data);
        let moved = match &mut self.state.plane {
            Sampled::Own(own) => Some(own),
            Sampled::Linked | Sampled::Off => self.state.cut.as_mut(),
        };
        if let Some(section) = moved {
            section.follow(drag, &heights);
        }
    }

    fn show_section(&mut self, ui: &mut Ui) {
        let plane = self.state.section().and_then(|s| s.plane().ok());
        let Some(plane) = plane else {
            self.place[2] = false;
            ui.centered_and_justified(|ui| ui.label("Switch a cut or a plane on in \"Section\"."));
            return;
        };
        let scene = Arc::clone(self.scene.data());
        let pins = self.pins();
        let content = Section {
            scene: &scene,
            plane: &plane,
            field: self.plane.as_ref(),
            pins: &pins,
        };
        let place = std::mem::take(&mut self.place[2]);
        if place {
            self.section.fit();
        }
        let events = self.section.show(ui, &content);
        if place && (self.state.sec_center, self.state.sec_scale) != (None, None) {
            let mut camera = self.section.camera;
            camera.center = self.state.sec_center.unwrap_or(camera.center);
            camera.scale = self.state.sec_scale.unwrap_or(camera.scale);
            self.section.restore_camera(camera, &plane);
            ui.ctx().request_repaint();
        }
        if let Some(at) = self.state.probe.filter(|_| place && self.pinned.is_none())
            && plane.distance(at).abs() < 1e-3
        {
            self.pinned = self.section.probe_at(&content, plane.project(at));
            ui.ctx().request_repaint();
        }
        self.state.sec_center = Some(self.section.camera.center);
        self.state.sec_scale = Some(self.section.camera.scale);
        if events.probe.is_some() {
            self.hovered = events.probe;
        }
        if events.clicked {
            self.state.probe = events.probe_clicked.as_ref().map(|p| p.world);
            self.pinned = events.probe_clicked;
            ui.ctx().request_repaint();
        }
    }

    fn show_scene(&mut self, ui: &mut Ui) {
        self.area = ui.available_rect_before_wrap();
        let orbit = self.state.orbit;
        let place = std::mem::take(&mut self.place[0]);
        if place {
            self.scene.fit();
            self.scene.camera.yaw = orbit.yaw;
            self.scene.camera.pitch = orbit.pitch;
            self.scene.camera.projection = orbit.projection;
        }
        self.scene.pins = self.pins();
        self.scene.plane_handle = (self.state.section().filter(|_| self.state.handle))
            .and_then(|section| section.plane().ok());
        let events = self.scene.show(ui, &BTreeSet::new());
        if let Some(drag) = events.plane_dragged {
            self.drag(&drag);
            ui.ctx().request_repaint();
        }
        if events.probe.is_some() {
            self.hovered = events.probe;
        }
        if let Some(probe) = events.probe_clicked {
            self.state.probe = Some(probe.world);
            self.pinned = Some(probe);
            ui.ctx().request_repaint();
        } else if events.clicked.is_some() {
            self.state.probe = None;
            self.pinned = None;
        }
        self.legend(ui);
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

    /// Whether something lies over the 3D view at a point, or the view is not there.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn covered(&self, at: egui::Pos2) -> bool {
        !self.area.contains(at) || self.over.contains(at)
    }

    /// The colours of the field over the lower left corner of the 3D view.
    fn legend(&mut self, ui: &Ui) {
        self.over = egui::Rect::NOTHING;
        let Some((layer, all)) = &self.heatmap else {
            return;
        };
        let height = (self.area.height() * 0.5).min(260.0);
        let shown = egui::Area::new(ui.scope_id().with("legend"))
            .fixed_pos(self.area.left_bottom() + egui::vec2(10.0, -10.0))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let title = self.state.field.map_or("", Field::key);
                    let on_plane = self.plane.as_ref().map(|p| p.stats());
                    let stats = on_plane.filter(|_| self.state.on == Covered::Nothing);
                    let stats = stats.as_ref().unwrap_or(all);
                    color_legend(ui, title, layer.scale(), Some(stats), height);
                });
            });
        // Its shadow too.
        self.over = shown.response.rect.expand(24.0);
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
            label: (self.pinned.as_ref()).and_then(|p| Some(format!("{:.4}", p.reading.value()?))),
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
        if events.probe.is_some() {
            self.hovered = events.probe;
        }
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
        self.pinned = events.probe_clicked;
        if let Some(probe) = &self.pinned {
            self.state.probe = Some(probe.world);
        }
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
                ui.selectable_value(&mut panes, Panes::Section, "3D and section");
            }
            ui.selectable_value(&mut panes, Panes::Scene, "3D");
            ui.selectable_value(&mut panes, Panes::Drawing, "2D");
            if narrow {
                ui.selectable_value(&mut panes, Panes::Section, "Section");
            }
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
            ui.menu_button("Show", |ui| {
                for (on, name) in [
                    (Covered::Copper, "On all copper"),
                    (Covered::Top, "On top copper"),
                    (Covered::All, "On every surface"),
                    (Covered::Nothing, "On no surface"),
                ] {
                    ui.radio_value(&mut state.on, on, name);
                }
                ui.separator();
                for (around, name) in [
                    (Surroundings::Solid, "Rest solid"),
                    (Surroundings::Ghost(0.15), "Rest see-through"),
                    (Surroundings::Hidden, "Rest hidden"),
                    (Surroundings::Through, "Through the board"),
                ] {
                    ui.radio_value(&mut state.around, around, name);
                }
                ui.separator();
                ui.checkbox(&mut state.isolines, "Isolines");
                ui.checkbox(&mut state.gaps, "Take values away");
            });
            section_menu(ui, state);
            if ui.button("Copy state").clicked() {
                ui.ctx().copy_text(state.to_string());
            }
        });
        let scene = &self.board.data;
        if let Some(cut) = &mut state.cut {
            ui.push_id("cut", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Cut");
                    section_controls(ui, cut, scene);
                });
            });
        }
        if let Sampled::Own(own) = &mut state.plane {
            ui.push_id("plane", |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Values");
                    section_controls(ui, own, scene);
                });
            });
        }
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
            match self.hovered.as_ref().or(self.pinned.as_ref()) {
                Some(probe) => {
                    let [x, y, z] = probe.world;
                    let value = match probe.reading {
                        Reading::Value(v) => format!("{v:.4} {}", field.unit().unwrap_or_default()),
                        Reading::None(why) if probe.field.is_some() => format!("{why:?}"),
                        Reading::None(_) if probe.cut_face => "cut face, no field".into(),
                        Reading::None(_) => "no field here".into(),
                    };
                    let on = probe.layer.as_deref().unwrap_or(&probe.name);
                    let how = if probe.interpolated {
                        "interpolated"
                    } else {
                        "sample"
                    };
                    ui.monospace(format!(
                        "{value} on {on} at x {x:.3}, y {y:.3}, z {z:.3} mm ({how})"
                    ));
                }
                None => {
                    ui.label("Point at a value to read it, click to pin.");
                }
            }
        });
    }
}

/// Upright through pad U1.9, where the lid has its slot.
const FIRST_CUT: SectionPlane = SectionPlane {
    facing: Facing::Xz,
    offset: -0.75,
    reversed: false,
};

/// What is cut and where values are shown between the surfaces.
fn section_menu(ui: &mut Ui, state: &mut State) {
    ui.menu_button("Section", |ui| {
        let mut cut = state.cut.is_some();
        if ui.checkbox(&mut cut, "Cut open").changed() {
            state.cut = cut.then_some(FIRST_CUT);
        }
        ui.add_enabled_ui(cut, |ui| {
            ui.radio_value(&mut state.cuts, Cuts::All, "Through everything");
            ui.radio_value(&mut state.cuts, Cuts::Lid, "Through the lid");
            let mut slab = state.slab.is_some();
            if ui.checkbox(&mut slab, "Keep 2 mm only").changed() {
                state.slab = slab.then_some(2.0);
            }
        });
        ui.separator();
        ui.radio_value(&mut state.plane, Sampled::Off, "No plane with values");
        ui.radio_value(&mut state.plane, Sampled::Linked, "Values in the cut");
        let own = matches!(state.plane, Sampled::Own(_));
        if ui.radio(own, "Values in a plane of their own").clicked() && !own {
            state.plane = Sampled::Own(state.cut.unwrap_or(FIRST_CUT));
        }
        ui.separator();
        ui.radio_value(&mut state.source, Source::Formula, "From the formula");
        ui.radio_value(&mut state.source, Source::Layers, "From six level layers");
        ui.separator();
        ui.checkbox(&mut state.handle, "Handle in 3D");
    });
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

    #[test]
    fn a_pin_in_the_plane_is_read_again_in_another_field() {
        let mut v = viewer(
            "view=section lid=on cut=xz cutat=-0.75 plane=linked on=none field=linear \
             probe=7.8,-0.75,1.4",
        );
        frame(&mut v, 1000.0);
        let read = |v: &Viewer| v.pinned.as_ref().and_then(|p| p.reading.value()).unwrap();
        assert!((read(&v) - 2.1).abs() < 1e-4);
        v.state.field = Some(Field::Bump);
        frame(&mut v, 1000.0);
        let expected = crate::fields::bump([7.8, -0.75, 1.4]) as f32;
        assert!((read(&v) - expected).abs() < 1e-5);
        // A plane that moves on leaves it where it is.
        v.state.cut.as_mut().unwrap().offset = 1.0;
        let scene = Arc::clone(v.scene.data());
        frame(&mut v, 1000.0);
        assert!((read(&v) - expected).abs() < 1e-5);
        assert!(
            Arc::ptr_eq(v.scene.data(), &scene),
            "the scene is not built again"
        );
        v.set_state(State::default());
        assert!(v.pinned.is_none());
    }

    #[test]
    fn a_cut_of_the_lid_leaves_the_board_whole() {
        let mut v = viewer("lid=on cut=xy cutat=0 cuts=lid slab=0.5");
        frame(&mut v, 1000.0);
        let clip = v.scene.clip.clone().unwrap();
        assert_eq!(clip.planes().count(), 2);
        for mesh in &v.scene.data().meshes {
            assert_eq!(clip.cuts(mesh.id), &*mesh.name == "lid", "{}", mesh.name);
        }
        v.state.cut = None;
        frame(&mut v, 1000.0);
        assert!(v.scene.clip.is_none());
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
