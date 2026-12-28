//! The window's contents, without the window: the controls, the two views and the readout.

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::{Drawing, Owner};
use ecad_egui::canvas::{DrawingView, Highlight, Overlay, OverlayKind};
use ecad_egui::field::vectors::{TraceWork, VectorItem, VectorLayer, VectorProbe, vector_legend};
use ecad_egui::field::{
    FieldLayer, Footprint, Pin, Probe, ScaleSettings, Surroundings, color_legend,
};
use ecad_egui::review::{CameraLink, ReviewState, same_place};
use ecad_egui::scene3d::{Scene3dData, Scene3dView, ViewPreset};
use ecad_egui::section::{
    Facing, Section, SectionPlane, SectionView, layer_heights, section_controls,
};
use ecad_egui::{FieldPlane, PlaneEvent, PlaneHandle};
use ecad_field::{FieldInfo, FrameId, Grid2, Reading, Volume};
use ecad_model::layer::Side;
use eframe::egui::{self, Color32, RichText, Ui};

use crate::board::{BoardError, BoardScene, LAYERS};
use crate::diagnostics::{self, Checked, Data};
use crate::fields::{FRAMES, Field, NOTICE};
use crate::heatmap::heatmap;
use crate::physics::stage::{self, Stage};
use crate::planes;
use crate::review::{self, Frames, Loaded};
use crate::state::{Compare, Covered, Cuts, Orbit, Panes, Sampled, Source, State};
use crate::vectors::{self, Length, Seeds, VectorField};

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

/// What arrows were last made from.
type ArrowsFrom = (Option<VectorField>, Side, Length, f32, bool, f32);

/// What lines were last made from. The phase is left out while they are not traced again.
type LinesFrom = (
    VectorField,
    Side,
    Seeds,
    Option<[f64; 3]>,
    bool,
    Option<f32>,
);

/// Layers of the last phases, so that a phase that comes round again is neither made nor uploaded
/// again: the view keeps what it uploaded while the layer is there.
#[derive(Debug)]
struct Recent<K>(VecDeque<(K, Arc<VectorLayer>)>);

impl<K: PartialEq> Recent<K> {
    /// More than the phases of a turn.
    const MOST: usize = 2 * FRAMES;

    fn get(&self, from: &K) -> Option<Arc<VectorLayer>> {
        let (_, layer) = self.0.iter().find(|(k, _)| k == from)?;
        Some(Arc::clone(layer))
    }

    fn put(&mut self, from: K, layer: &Arc<VectorLayer>) {
        self.0.truncate(Self::MOST - 1);
        self.0.push_front((from, Arc::clone(layer)));
    }
}

/// The arrows and lines of the window, and the lines on their way.
#[derive(Debug)]
struct Vectors {
    /// Of the top and the bottom.
    copper: [Footprint; 2],
    arrows: Option<Arc<VectorLayer>>,
    arrows_from: Option<ArrowsFrom>,
    arrows_before: Recent<ArrowsFrom>,
    lines: Option<Arc<VectorLayer>>,
    lines_from: Option<LinesFrom>,
    lines_before: Recent<LinesFrom>,
    work: TraceWork,
    /// What the lines on their way are made from, and the state then.
    tracing: Option<(LinesFrom, State)>,
    /// What the pointer reads, and what a click has left.
    hovered: Option<VectorProbe>,
    clicked: Option<VectorProbe>,
}

impl Vectors {
    /// Shows the lines that the state asks for, or has them traced. While playing, a trace of a phase
    /// gone by is finished and kept for the next turn: where one takes longer than a frame is shown,
    /// no line would ever arrive otherwise.
    fn follow_lines(&mut self, ctx: &egui::Context, data: &Scene3dData, state: &State) {
        let Some(field) = state.lines else {
            self.work.cancel();
            (self.lines, self.lines_from) = (None, None);
            return;
        };
        let turning = field == VectorField::Rotating && state.retrace;
        let click = state.probe.filter(|_| state.seeds == Seeds::Click);
        let phase = turning.then_some(state.phase);
        let from = (field, state.side, state.seeds, click, state.on_top, phase);
        let copper = &self.copper[usize::from(state.side == Side::Bottom)];

        if let Some(made) = self.work.poll(ctx)
            && let Some((of, then)) = self.tracing.take()
        {
            // The side of the state is that of the trace, or it would have been given up.
            let made = vectors::lines(data, copper, &then, of.0, made);
            debug_assert!(made.is_ok(), "{made:?}");
            let made = made.ok().map(Arc::new);
            // Without a phase, what they are made from does not tell which phase they are of.
            if let Some(made) = made.as_ref().filter(|_| of.5.is_some()) {
                self.lines_before.put(of, made);
            }
            if of == from {
                self.lines = made;
            }
        }
        if self.lines_from == Some(from) {
            return;
        }
        // Lines of the same moment stay until the new ones are there.
        self.lines = self.lines.take().filter(|l| l.info().id == field.key());
        let passing = self.work.is_running()
            && state.play
            && (self.tracing.as_ref()).is_some_and(|(of, _)| {
                (of.0, of.1, of.2, of.3, of.4) == (from.0, from.1, from.2, from.3, from.4)
            });
        if !passing {
            self.work.cancel();
        }
        let before = phase.and_then(|_| self.lines_before.get(&from));
        if before.is_some() {
            self.lines = before;
        } else if field == VectorField::Path {
            let made = vectors::supplied(state)
                .and_then(|made| vectors::lines(data, copper, state, field, made));
            self.lines = made.ok().map(Arc::new);
        } else if passing {
            // Asked again in the next frame.
            self.lines_from = None;
            return;
        } else {
            let job = vectors::job(copper, state);
            debug_assert!(job.is_ok(), "{:?}", job.err());
            if let Ok(Some(job)) = job {
                self.tracing = Some((from, state.clone()));
                self.work.start(ctx, job);
            } else {
                self.lines = None;
            }
        }
        self.lines_from = Some(from);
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
    frame: usize,
}

impl Laid {
    fn of(state: &State) -> Self {
        Self {
            cut: state.cut,
            cuts: state.cuts,
            slab: state.slab,
            plane: state.plane,
            source: state.source,
            frame: state.frame,
        }
    }
}

/// Where a plane that swings lies, its field, and whether values were taken away.
type SwingOf = (Laid, Option<Field>, bool);

/// The view as it was kept, and on its way back.
#[derive(Debug, Default)]
struct Kept {
    text: Option<String>,
    /// To be applied when the layers it names are there.
    coming: Option<ReviewState>,
    /// What could not be restored.
    lost: Vec<String>,
    /// Whether `restore=on` was done.
    tried: bool,
}

/// The example without its window. Keep it between frames.
#[derive(Debug)]
pub struct Viewer {
    /// The board and its scene.
    pub board: BoardScene,
    stage: Stage,
    /// The 3D view.
    pub scene: Scene3dView,
    /// The 2D view.
    pub drawing: DrawingView,
    drawings: [Arc<Drawing>; 2],
    state: State,
    built: Option<Built>,
    heatmap: Option<Arc<FieldLayer>>,
    editor: Option<ScaleSettings>,
    /// The view of the section.
    pub section: SectionView,
    laid: Option<Laid>,
    /// The plane over a whole turn, with what it was made for. `None` in it where there is none.
    swing: Option<(SwingOf, Option<Grid2>)>,
    volume: Option<Arc<dyn Volume<f32>>>,
    plane: Option<Arc<FieldPlane>>,
    /// What the pointer reads, in whichever view it is.
    hovered: Option<Probe>,
    pinned: Option<Probe>,
    vectors: Vectors,
    checked: Checked,
    /// Where the 3D view is, and what lies over it: legends, and the names of a pair.
    area: egui::Rect,
    over: [egui::Rect; 5],
    frames: Frames,
    /// The frame given to the views.
    loaded: Option<Arc<Loaded>>,
    /// The second 3D view, which shows the echo.
    pub other: Scene3dView,
    /// Where it is.
    other_area: egui::Rect,
    link: CameraLink,
    kept: Kept,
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
        let mut other = Scene3dView::new(Arc::clone(&board.data));
        other.dim = 0.0;
        let mut drawing = DrawingView::new(Arc::clone(&drawings[0]));
        drawing.set_gpu(true);
        let copper = |side| vectors::copper(&board.data, side).map_err(BoardError::Copper);
        let copper = [copper(Side::Top)?, copper(Side::Bottom)?];
        Ok(Self {
            vectors: Vectors {
                copper,
                arrows: None,
                arrows_from: None,
                arrows_before: Recent(VecDeque::new()),
                lines: None,
                lines_from: None,
                lines_before: Recent(VecDeque::new()),
                work: TraceWork::default(),
                tracing: None,
                hovered: None,
                clicked: None,
            },
            stage: Stage::default(),
            scene,
            drawing,
            drawings,
            board,
            state,
            built: None,
            heatmap: None,
            editor: None,
            section: SectionView::default(),
            laid: None,
            swing: None,
            volume: None,
            plane: None,
            hovered: None,
            pinned: None,
            checked: Checked::default(),
            area: egui::Rect::NOTHING,
            over: [egui::Rect::NOTHING; 5],
            frames: Frames::default(),
            loaded: None,
            other,
            other_area: egui::Rect::NOTHING,
            link: CameraLink::default(),
            kept: Kept::default(),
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
        self.editor = None;
        self.place = [true; 3];
        self.stage.place();
        self.pinned = None;
        self.kept = Kept::default();
    }

    /// Whether the last frame showed the state with its cameras in every open view, and no lines are
    /// on their way.
    pub fn settled(&self) -> bool {
        if self.state.case.is_some() {
            return self.stage.settled(&self.state);
        }
        let [scene, drawing, section] = self.place;
        !self.vectors.work.is_running()
            && self.has_frame()
            && self.kept.coming.is_none()
            && self.kept.tried == self.state.restore
            && self.built.as_ref() == Some(&Built::of(&self.state))
            && !match self.state.panes {
                _ if self.state.compare == Compare::Pair => scene,
                Panes::Both => scene || drawing,
                Panes::Scene => scene,
                // A narrow window shows no scene beside it.
                Panes::Section => section,
                Panes::Drawing => drawing,
            }
    }

    /// Whether the layers of the frame in the state are there, if its field has frames.
    fn has_frame(&self) -> bool {
        let of = self.loaded.as_ref().map(|l| l.a.info().frame.index);
        of == review::has_frames(&self.state).then_some(self.state.frame)
    }

    /// Gives the views what changed. Neither the board nor its buffers are built again.
    fn build(&mut self) {
        let wanted = Built::of(&self.state);
        if self.built.as_ref() != Some(&wanted) {
            self.build_scene(wanted);
        }
        self.build_frame();
        self.inspect();
        let wanted = Laid::of(&self.state);
        if self.laid.as_ref() != Some(&wanted) {
            self.lay(wanted);
        }
        let data = Data {
            layer: self.heatmap.as_ref(),
            plane: self.plane.as_ref(),
            volume: self.volume.as_ref(),
        };
        self.checked.update(&mut self.scene, &self.state, &data);
    }

    /// Has the field show its data as the state asks for. No sample is computed again.
    fn inspect(&mut self) {
        let wanted = self.state.checks.inspect;
        let Some(layer) = &mut self.heatmap else {
            return;
        };
        if layer.inspect == wanted {
            return;
        }
        Arc::make_mut(layer).inspect = wanted;
        self.scene.set_fields(vec![Arc::clone(layer)]);
        let layers = vec![Arc::clone(layer)];
        self.drawing.set_fields(&self.board.data, layers);
        self.laid = None;
    }

    /// Gives the views the frame shown, or takes the last one away while this one is on its way.
    fn build_frame(&mut self) {
        let now = self.frames.loaded();
        if now.as_ref().map(Arc::as_ptr) == self.loaded.as_ref().map(Arc::as_ptr) {
            return;
        }
        let compare = self.state.compare;
        let first = now.as_ref().and_then(|l| l.first(compare));
        let second = now.as_ref().and_then(|l| l.b.clone());
        self.loaded = now;
        self.give(first);
        self.other.set_fields(second.into_iter().collect());
    }

    /// Shows a field on the surfaces in the first 3D view and the 2D view.
    fn give(&mut self, layer: Option<Arc<FieldLayer>>) {
        let layers: Vec<_> = layer.iter().map(Arc::clone).collect();
        self.heatmap = layer;
        self.scene.set_fields(layers.clone());
        self.drawing.set_fields(&self.board.data, layers);
        // The plane follows, and the pin is read again.
        self.laid = None;
    }

    /// Keeps the view as text.
    fn keep(&mut self) {
        self.kept.text = Some(review::save(&self.scene, &self.frames, &self.state));
        self.kept.lost.clear();
    }

    /// Makes the state that of the text kept. The view follows as soon as the layers are there.
    fn come_back(&mut self) {
        let Some(text) = &self.kept.text else {
            return;
        };
        let (saved, lost) = review::read(text, &mut self.state);
        self.kept.lost = lost;
        self.kept.coming = Some(saved);
        self.pinned = None;
    }

    /// Applies what was kept once the views have what it names.
    fn restore(&mut self, ctx: &egui::Context) {
        let ready = self.has_frame();
        let Some(saved) = self.kept.coming.take_if(|_| ready) else {
            return;
        };
        let lost = saved.apply(&mut self.scene);
        self.kept.lost.extend(review::told(&lost));
        self.pinned = self.scene.pins.first().map(|p| p.probe.clone());
        self.place[0] = false;
        self.state.orbit = camera_of(&self.scene);
        ctx.request_repaint();
    }

    /// `restore=on`: the view as text, then another view, then back.
    fn try_kept(&mut self, ctx: &egui::Context) {
        let done = std::mem::replace(&mut self.kept.tried, true);
        if done {
            return;
        }
        self.keep();
        self.scene.camera = ecad_egui::OrbitCamera::default();
        self.scene.pins.clear();
        self.state = State {
            field: None,
            frame: 0,
            around: Surroundings::Solid,
            cut: None,
            slab: None,
            plane: Sampled::Off,
            probe: None,
            seeds: Seeds::Line,
            orbit: camera_of(&self.scene),
            ..self.state.clone()
        };
        self.come_back();
        ctx.request_repaint();
    }

    /// Puts the cut and the plane with values where they belong.
    fn lay(&mut self, wanted: Laid) {
        let data = &self.board.data;
        let moment = self.moment();
        let clip = planes::clip(data, &self.state);
        debug_assert!(clip.is_ok(), "{clip:?}");
        self.scene.clip = clip.ok().flatten();
        let source = |l: &Laid| (l.source, l.plane != Sampled::Off, l.frame);
        if moment.is_some() {
            self.volume = None;
        } else if self.laid.as_ref().map(source) != Some(source(&wanted)) {
            let volume = planes::volume(data, &self.state);
            debug_assert!(volume.is_ok(), "{volume:?}");
            self.volume = volume.ok().flatten();
        }
        let made = match (&self.volume, &self.heatmap) {
            (_, Some(layer)) if let Some(moment) = moment => {
                let from = Laid { frame: 0, ..wanted };
                let of = (from, self.state.field, self.state.gaps);
                if self.swing.as_ref().is_none_or(|(made, _)| *made != of) {
                    let made = planes::swinging(data, &self.state, layer.scale());
                    debug_assert!(made.is_ok(), "{made:?}");
                    self.swing = made.ok().map(|made| (of, made));
                }
                let grid = self.swing.as_ref().and_then(|(_, grid)| grid.as_ref());
                grid.and_then(|g| g.turned(moment.phase?))
                    .map_or(Ok(None), |grid| {
                        let info = FieldInfo {
                            frame: moment,
                            ..layer.info().clone()
                        };
                        FieldPlane::grid(data, info, layer.scale().clone(), &Arc::new(grid))
                            .map(Some)
                    })
            }
            // The volume is of the field alone.
            (Some(volume), Some(layer)) if self.state.compare != Compare::Difference => {
                planes::plane(data, &self.state, volume, layer.scale())
            }
            _ => Ok(None),
        };
        debug_assert!(made.is_ok(), "{made:?}");
        let inspect = self.state.checks.inspect;
        let made = made.ok().flatten().map(|p| p.inspected(inspect));
        self.plane = made.map(Arc::new);
        self.scene
            .set_field_planes(self.plane.iter().map(Arc::clone).collect());
        if self.laid.replace(wanted).is_none() {
            // The same place, in the new field.
            self.pinned = self.pinned.take().and_then(|p| self.scene.read_again(&p));
        }
    }

    /// The instant shown, while it moves or lies between two frames. The plane then swings on the GPU,
    /// as the surfaces do. In a frame that stands still it is asked for its exact values.
    fn moment(&self) -> Option<FrameId> {
        if self.state.compare == Compare::Difference {
            return None;
        }
        let shown = self.loaded.as_ref()?.a.info().frame;
        let swings = matches!(self.state.field, Some(Field::Wave | Field::Echo));
        let moves = self.state.play || shown != crate::fields::frame(shown.index);
        (swings && moves).then_some(shown)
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
            self.editor = None;
            // What has frames is made beside the drawing.
            let made = if review::has_frames(&self.state) {
                Ok(None)
            } else {
                heatmap(&self.board.data, &self.state, &self.frames.sampler)
            };
            debug_assert!(made.is_ok(), "{made:?}");
            self.loaded = None;
            self.give(made.ok().flatten().map(Arc::new));
        }
        self.scene.surroundings = wanted.around;
        self.built = Some(wanted);
    }

    /// Makes the arrows again when what they follow from has changed, and has the lines traced beside
    /// the frames. A layer that is of another phase than the one shown is still given to the views:
    /// they leave it out.
    fn build_vectors(&mut self, ctx: &egui::Context) {
        let state = &self.state;
        let v = &mut self.vectors;
        let copper = &v.copper[usize::from(state.side == Side::Bottom)];
        let data = &self.board.data;
        let phase = |f: VectorField| (f == VectorField::Rotating).then_some(state.phase);
        let from = (
            state.arrows,
            state.side,
            state.length,
            state.spacing,
            state.on_top,
            state.arrows.and_then(phase).unwrap_or_default(),
        );
        if v.arrows_from != Some(from) {
            v.arrows = v.arrows_before.get(&from).or_else(|| {
                let made = vectors::arrows(data, copper, state);
                debug_assert!(made.is_ok(), "{made:?}");
                let made = Arc::new(made.ok().flatten()?);
                if state.phase.rem_euclid(360.0 / FRAMES as f32) == 0.0 {
                    // One between two frames does not come round again.
                    v.arrows_before.put(from, &made);
                }
                Some(made)
            });
            v.arrows_from = Some(from);
        }
        // Tracing takes longer than a picture, so lines go from frame to frame.
        let stepped = if state.play && state.retrace {
            let phase = crate::fields::frame(state.frame).phase;
            let phase = phase.map_or(state.phase, |v| v as f32);
            &State {
                phase,
                ..state.clone()
            }
        } else {
            state
        };
        v.follow_lines(ctx, data, stepped);
        let mut shown = Vec::new();
        for (layer, field, of) in [
            (&v.arrows, state.arrows, state),
            (&v.lines, state.lines, stepped),
        ] {
            if let (Some(layer), Some(field)) = (layer, field) {
                shown.push((Arc::clone(layer), field.now(of)));
            }
        }
        self.drawing.set_vectors(data, shown.clone(), 1.5);
        self.scene.set_vectors(shown);
    }

    /// Draws everything into the space of `ui`.
    pub fn show(&mut self, ui: &mut Ui) {
        // The same picture whatever theme the system or the browser has.
        ui.ctx().set_theme(if self.state.light {
            egui::Theme::Light
        } else {
            egui::Theme::Dark
        });
        let narrow = ui.available_width() < NARROW;
        if let Some(case) = self.state.case {
            self.stage.show(ui, case, &mut self.state, narrow);
            if self.state.case.is_none() {
                // Back to the board, seen as at the start.
                self.place[0] = true;
            }
            return;
        }
        // Before the controls, so that they name the frame that the views show.
        let data = Arc::clone(&self.board.data);
        self.frames.update(ui.ctx(), &data, &mut self.state);
        if !self.state.checks.figure {
            let before = self.state.clone();
            egui::Panel::top("controls").show(ui, |ui| self.controls(ui, narrow));
            if self.state.case.is_some() {
                return ui.ctx().request_repaint();
            }
            if self.state != before {
                self.frames.update(ui.ctx(), &data, &mut self.state);
            }
            egui::Panel::bottom("readout").show(ui, |ui| self.readout(ui));
        }
        if self.checked.has_plot() {
            let layer = self.heatmap.as_ref();
            egui::Panel::bottom("profile").show(ui, |ui| {
                let width = ui.available_width();
                self.checked.plot(ui, layer, width);
            });
        }
        self.build();
        if (self.state.editor || self.editor.is_some()) && !self.state.checks.figure {
            self.scale_controls(ui);
        }
        self.build_vectors(ui.ctx());
        self.restore(ui.ctx());
        let in_place = !self.place[0];
        let before = (self.hovered.take(), self.vectors.hovered.take());
        self.other_area = egui::Rect::NOTHING;
        self.over[2..].fill(egui::Rect::NOTHING);
        let views = ui.available_rect_before_wrap();
        match self.state.panes {
            _ if self.state.compare == Compare::Pair => self.show_pair(ui, narrow),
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
        if let Some(sequence) = &mut self.frames.sequence {
            let corner = egui::Align2::RIGHT_TOP;
            let said = sequence.paint_loading(ui, views, corner, Color32::WHITE);
            self.over[4] = said.unwrap_or(egui::Rect::NOTHING);
        }
        if (&self.hovered, &self.vectors.hovered) != (&before.0, &before.1) {
            // The line below the views was laid out before them.
            ui.ctx().request_repaint();
        }
        // The pin of the state is kept too, if its place was seen from the camera in place.
        let pinned = self.pinned.is_some() != self.scene.pins.is_empty();
        let there = in_place && pinned && self.has_frame();
        if self.state.restore && there && self.kept.coming.is_none() {
            self.try_kept(ui.ctx());
        }
    }

    /// The field and its echo side by side, or one over the other in a narrow window.
    fn show_pair(&mut self, ui: &mut Ui, narrow: bool) {
        let panel = |size: f32| {
            let panel = if narrow {
                egui::Panel::top("a")
            } else {
                egui::Panel::left("a")
            };
            (panel.exact_size(size).resizable(false)).frame(egui::Frame::NONE)
        };
        let space = ui.available_size();
        panel(if narrow { space.y } else { space.x } / 2.0).show(ui, |ui| self.show_scene(ui));
        let camera = self.scene.camera;
        // The second view is drawn with the camera that the first has now.
        self.link.follow(&mut self.scene, &mut self.other);
        self.show_other(ui);
        self.link.follow(&mut self.scene, &mut self.other);
        if self.scene.camera != camera {
            // The second one led, after the first was drawn.
            self.state.orbit = camera_of(&self.scene);
            ui.ctx().request_repaint();
        }
        let field = self.state.field.map_or("no field", Field::label);
        for (i, area, name) in [
            (2, self.area, format!("A: {field}")),
            (3, self.other_area, format!("B: {}", Field::Echo.label())),
        ] {
            let at = area.left_top() + egui::vec2(10.0, 8.0);
            let font = egui::FontId::proportional(14.0);
            let painter = ui.painter();
            self.over[i] = painter.text(at, egui::Align2::LEFT_TOP, name, font, Color32::WHITE);
        }
    }

    fn show_other(&mut self, ui: &mut Ui) {
        self.other_area = ui.available_rect_before_wrap();
        let (a, b) = (&self.scene, &mut self.other);
        if !Arc::ptr_eq(a.data(), b.data()) {
            b.set_data(Arc::clone(a.data()));
        }
        b.set_net_overlay(a.net_overlay().map(Arc::clone));
        b.clip.clone_from(&a.clip);
        b.surroundings = a.surroundings;
        b.pins = a.pins.clone();
        for i in 0..b.pins.len() {
            // The same place, with the value it has here.
            if let Some(probe) = same_place(&a.pins[i].probe, a, b) {
                b.pins[i].probe = probe;
            }
        }
        let events = self.other.show(ui, &BTreeSet::new());
        let here = |probe: Probe, scene: &mut Scene3dView| same_place(&probe, &self.other, scene);
        self.hovered =
            (events.probe.and_then(|p| here(p, &mut self.scene))).or(self.hovered.take());
        if let Some(probe) = events.probe_clicked.and_then(|p| here(p, &mut self.scene)) {
            self.pin(probe, ui);
        }
    }

    fn pin(&mut self, probe: Probe, ui: &Ui) {
        self.state.probe = Some(probe.world);
        self.pinned = Some(probe);
        ui.ctx().request_repaint();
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
    fn drag(&mut self, event: &PlaneEvent) {
        let heights = layer_heights(&self.board.data);
        let heights: Vec<f64> = heights.iter().map(|height| height.z).collect();
        let moved = match &mut self.state.plane {
            Sampled::Own(own) => Some(own),
            Sampled::Linked | Sampled::Off => self.state.cut.as_mut(),
        };
        if let Some(section) = moved {
            section.follow(event, &heights);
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
            .and_then(|section| section.plane().ok())
            .map(PlaneHandle::turning);
        let events = self.scene.show(ui, &BTreeSet::new());
        for event in &events.plane {
            self.drag(event);
            ui.ctx().request_repaint();
        }
        if events.probe.is_some() {
            self.hovered = events.probe;
        }
        self.vectors.hovered = events.vector.or(self.vectors.hovered.take());
        if events.clicked.is_some() {
            self.vectors.clicked = events.vector_clicked;
        }
        let clicked = (events.clicked.is_some())
            .then(|| ui.input(|i| i.pointer.interact_pos()))
            .flatten();
        let at = clicked.and_then(|at| self.scene.surface_at(at));
        if clicked.is_some() && self.checked.click(at.map(|p| p.world), &mut self.state) {
            ui.ctx().request_repaint();
            return self.finish_scene(ui, place, orbit);
        }
        // Lines can start at a surface without a field too.
        let start = (events.clicked.is_some() && self.state.seeds == Seeds::Click)
            .then(|| ui.input(|i| i.pointer.interact_pos()))
            .flatten()
            .and_then(|at| self.scene.surface_at(at));
        if let Some(probe) = events.probe_clicked.or(start) {
            self.pin(probe, ui);
        } else if events.clicked.is_some() {
            self.state.probe = None;
            self.pinned = None;
        }
        self.finish_scene(ui, place, orbit);
    }

    /// What lies over the 3D view, and its camera.
    fn finish_scene(&mut self, ui: &Ui, place: bool, orbit: Orbit) {
        self.legend(ui);
        self.vector_legends(ui);
        if let Some(at) = self.checked.list(ui, self.area) {
            self.scene.camera.target = at.map(|v| v as f32);
            ui.ctx().request_repaint();
        }
        if self.state.checks.figure {
            diagnostics::caption(ui, self.area, &self.state);
        }
        // The view fits as it is shown, so what the state says itself comes after.
        if place && (orbit.distance, orbit.target) != (None, None) {
            let camera = &mut self.scene.camera;
            camera.distance = orbit.distance.unwrap_or(camera.distance);
            camera.target = orbit.target.unwrap_or(camera.target);
            ui.ctx().request_repaint();
        }
        self.pin_probe(ui);
        self.state.orbit = camera_of(&self.scene);
    }

    /// Puts the second 3D view in the place of the first, for a check of its picture. The same again
    /// puts them back.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn swap(&mut self) {
        std::mem::swap(&mut self.scene, &mut self.other);
        std::mem::swap(&mut self.area, &mut self.other_area);
    }

    /// Pins the probe of the state while frames or fields are compared, once the camera is in place and
    /// the surface there is seen.
    fn pin_probe(&mut self, ui: &Ui) {
        let compares = self.loaded.is_some() && self.kept.coming.is_none();
        let Some(at) = self
            .state
            .probe
            .filter(|_| compares && self.pinned.is_none())
        else {
            return;
        };
        let on_screen = self.scene.project(at.map(|v| v as f32));
        let found = on_screen.and_then(|at| self.scene.probe_at(at));
        let near = |p: &Probe| (0..3).all(|k| (p.world[k] - at[k]).abs() < 0.1);
        if let Some(probe) = found.filter(near) {
            self.pinned = Some(probe);
            ui.ctx().request_repaint();
        }
    }

    /// Whether something lies over the 3D view at a point, or the view is not there.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn covered(&self, at: egui::Pos2) -> bool {
        !self.area.contains(at) || self.over.iter().any(|r| r.contains(at))
    }

    /// The colours of the field over the lower left corner of the 3D view.
    fn legend(&mut self, ui: &Ui) {
        self.over[0] = egui::Rect::NOTHING;
        if let Some(why) = self.missing() {
            let at = self.area.left_bottom() + egui::vec2(14.0, -14.0);
            let font = egui::FontId::proportional(14.0);
            (ui.painter()).text(at, egui::Align2::LEFT_BOTTOM, why, font, Color32::ORANGE);
        }
        let Some(layer) = &self.heatmap else {
            return;
        };
        let frame = (self.frames.sequence.as_ref())
            .filter(|s| s.frames().len() > 1)
            .map(|s| s.playback().moment_label(s.frames()));
        let height = (self.area.height() * 0.5).min(260.0);
        let shown = egui::Area::new(ui.scope_id().with("legend"))
            .fixed_pos(self.area.left_bottom() + egui::vec2(10.0, -10.0))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let title = match self.state.compare {
                        Compare::Off => self.state.field.map_or("", Field::key),
                        Compare::Pair => "A and B",
                        Compare::Difference => "A − B",
                    };
                    if let Some(frame) = frame {
                        ui.add(egui::Label::new(RichText::new(frame).monospace()).extend());
                    }
                    let on_plane = self.plane.as_ref().map(|p| p.stats());
                    let stats = on_plane.filter(|_| self.state.on == Covered::Nothing);
                    let stats = stats.unwrap_or_else(|| layer.stats());
                    // Short keys have room beside the board without obscuring its left edge.
                    if !self.state.gaps
                        && self.state.range.is_none()
                        && self.frames.sequence.is_none()
                    {
                        ui.set_max_width(76.0);
                    }
                    color_legend(ui, title, layer.scale(), Some(&stats), height);
                });
            });
        // Its shadow too.
        self.over[0] = shown.response.rect.expand(24.0);
    }

    /// Why the first view has no field although one was chosen.
    fn missing(&mut self) -> Option<String> {
        let made = self.loaded.as_ref()?.difference.as_ref()?;
        let why = made.as_ref().err()?;
        (self.state.compare == Compare::Difference).then(|| format!("No difference: {why}"))
    }

    /// What the arrows and lines are, over the lower right corner of the 3D view.
    fn vector_legends(&mut self, ui: &Ui) {
        self.over[1] = egui::Rect::NOTHING;
        let outdated: Vec<usize> = self.scene.outdated_vectors().collect();
        let layers = self.scene.vectors();
        if layers.is_empty() {
            return;
        }
        let height = (self.area.height() * 0.22).min(150.0);
        let shown = egui::Area::new(ui.scope_id().with("vectors"))
            .fixed_pos(self.area.right_bottom() - egui::vec2(10.0, 10.0))
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .interactable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    let (old, current): (Vec<_>, Vec<_>) =
                        (layers.iter().enumerate()).partition(|(i, _)| outdated.contains(i));
                    let current: Vec<&VectorLayer> = current.iter().map(|(_, l)| &*l.0).collect();
                    vector_legend(ui, &current, height);
                    for (_, (layer, now)) in old {
                        let of = layer.snapshot().frame.label();
                        let (kind, now) = (layer.kind().label(), now.frame.label());
                        let text = format!("{kind} of {of} not shown at {now}");
                        ui.label(RichText::new(text).color(Color32::ORANGE));
                    }
                });
            });
        self.over[1] = shown.response.rect.expand(24.0);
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
        self.vectors.hovered = events.vector.or(self.vectors.hovered.take());
        if events.clicked.is_some() {
            self.vectors.clicked = events.vector_clicked;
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

    fn scale_controls(&mut self, ui: &mut Ui) {
        let Some(field) = self.state.field else {
            return;
        };
        if self.state.compare != Compare::Off || self.state.on == Covered::Nothing {
            return;
        }
        let Some(layer) = self.heatmap.as_ref() else {
            return;
        };
        let stats = layer.stats();
        let editor = self
            .editor
            .get_or_insert_with(|| ScaleSettings::from_scale(layer.scale()));
        let unit = layer.scale().unit();
        if self.state.editor {
            egui::Panel::right("scale")
                .default_size(290.0)
                .show(ui, |ui| {
                    ui.heading("Display");
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.push_id(field.key(), |ui| {
                            editor.show(ui, field.key(), unit, &stats, "Current frame")
                        });
                    });
                });
        }
        if let Ok(Some(scale)) = editor.scale(&stats, unit)
            && &scale != layer.scale()
        {
            let recolored = (**layer).clone().with_scale(scale);
            self.give(Some(Arc::new(recolored)));
            ui.ctx().request_repaint();
        }
    }

    fn controls(&mut self, ui: &mut Ui, narrow: bool) {
        let state = &mut self.state;
        let (mut keep, mut back) = (false, false);
        ui.horizontal_wrapped(|ui| {
            if stage::picker(ui, state) {
                self.stage.place();
                ui.ctx().request_repaint();
            }
            ui.separator();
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
            if state.field.is_some()
                && state.on != Covered::Nothing
                && state.compare == Compare::Off
            {
                ui.checkbox(&mut state.editor, "Scale");
            }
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
            ui.menu_button("Vectors", |ui| vector_menu(ui, state));
            if [state.arrows, state.lines].contains(&Some(VectorField::Rotating)) {
                let slider = egui::Slider::new(&mut state.phase, 0.0..=359.0);
                ui.add(slider.integer().suffix("°").text("phase"));
            }
            section_menu(ui, state);
            self.checked.menu(ui, state);
            ui.menu_button("Compare", |ui| {
                for (compare, name) in [
                    (Compare::Off, "One field"),
                    (Compare::Pair, "Beside the echo"),
                    (Compare::Difference, "Less the echo"),
                ] {
                    ui.radio_value(&mut state.compare, compare, name);
                }
            });
            ui.menu_button("Keep", |ui| {
                if ui.button("Copy state").clicked() {
                    ui.ctx().copy_text(state.to_string());
                }
                keep = ui.button("Save 3D view").clicked();
                let kept = egui::Button::new("Restore 3D view");
                back = ui.add_enabled(self.kept.text.is_some(), kept).clicked();
            });
        });
        if review::has_frames(state) || state.compare != Compare::Off {
            // The row is there without a field too, so that pictures can be compared.
            match &mut self.frames.sequence {
                Some(sequence) if review::has_frames(state) => {
                    // Otherwise the state leads: it can be of another field by now.
                    if sequence.controls(ui) {
                        state.frame = sequence.current().index;
                        state.play = sequence.playback().is_playing();
                    }
                }
                _ => {
                    let first = [FrameId::default()];
                    if let Ok(mut none) = ecad_field::Playback::new(1, 1.0) {
                        ecad_egui::review::frame_controls(ui, &mut none, &first);
                    }
                }
            }
        }
        let scene = &self.board.data;
        if let Some(cut) = &mut state.cut {
            ui.horizontal_wrapped(|ui| {
                ui.label("Cut");
                section_controls(ui, cut, scene, self.scene.unit);
            });
        }
        if let Sampled::Own(own) = &mut state.plane {
            ui.horizontal_wrapped(|ui| {
                ui.label("Values");
                section_controls(ui, own, scene, self.scene.unit);
            });
        }
        if keep && (self.loaded.is_some() || !review::has_frames(&self.state)) {
            self.keep();
            if let Some(text) = &self.kept.text {
                ui.ctx().copy_text(text.clone());
            }
        }
        if back {
            self.come_back();
        }
    }

    /// The line below the views. It has the same height whatever it says, because it changes with the
    /// pointer and would move the views: what does not fit is cut off and shown on pointing at it.
    fn readout(&self, ui: &mut Ui) {
        let row = |ui: &mut Ui, says: &dyn Fn(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.set_height(ui.spacing().interact_size.y);
                says(ui);
            });
        };
        if ui.available_width() < ONE_LINE {
            row(ui, &|ui| self.about(ui));
            row(ui, &|ui| short(ui, self.reading()));
        } else {
            row(ui, &|ui| {
                self.about(ui);
                short(ui, self.reading());
            });
        }
    }

    /// What the values are, each followed by a line.
    fn about(&self, ui: &mut Ui) {
        if self.state.field.is_some() || !self.scene.vectors().is_empty() {
            short(ui, RichText::new(NOTICE).strong().color(Color32::ORANGE));
            ui.separator();
        }
        for lost in &self.kept.lost {
            let lost = format!("Not restored: {lost}");
            short(ui, RichText::new(lost).color(Color32::ORANGE));
            ui.separator();
        }
        if let Some(note) = self.checked.note() {
            short(ui, note.into());
            ui.separator();
        }
        if let Some(field) = self.state.field {
            short(ui, field.label().into());
            ui.separator();
        }
    }

    /// What is read at the pointer or the pin, or how to read something.
    fn reading(&self) -> RichText {
        let v = &self.vectors;
        if let Some(probe) = v.hovered.as_ref().or(v.clicked.as_ref()) {
            return RichText::new(vector_text(probe)).monospace();
        }
        if v.work.is_running() {
            return "Tracing lines".into();
        }
        let Some(field) = self.state.field else {
            return match self.state.seeds {
                Seeds::Click if self.state.lines.is_some() => {
                    "Click the board to start lines there."
                }
                _ if !self.scene.vectors().is_empty() => "Point at an arrow or a line to read it.",
                _ => "Click the 2D view to place the probe.",
            }
            .into();
        };
        let Some(probe) = self.hovered.as_ref().or(self.pinned.as_ref()) else {
            return "Point at a value to read it, click to pin.".into();
        };
        let [x, y, z] = probe.world;
        // As wide with a sign as without, as it changes while frames play.
        let number = |r: Reading| match r {
            Reading::Value(v) => format!("{v:>7.4}"),
            Reading::None(why) => format!("{why:?}"),
        };
        let value = match probe.reading {
            Reading::Value(_) => {
                let unit = field.unit().map_or(String::new(), |u| format!(" {u}"));
                number(probe.reading) + &unit
            }
            Reading::None(_) if probe.field.is_some() => number(probe.reading),
            Reading::None(_) if probe.cut_face => "cut face, no field".into(),
            Reading::None(_) => "no field here".into(),
        };
        let on = probe.layer.as_deref().unwrap_or(&probe.name);
        let how = if probe.interpolated {
            "interpolated"
        } else {
            "sample"
        };
        let scene = &self.board.data;
        let both = (self.loaded.as_ref())
            .and_then(|l| l.difference.as_ref()?.as_ref().ok()?.read(scene, probe))
            .map_or(String::new(), |both| {
                let [a, b, less] = [both.a, both.b, both.difference].map(number);
                format!("a {a}, b {b}, a − b {less} | ")
            });
        RichText::new(format!(
            "{both}{value} on {on} at x {x:.3}, y {y:.3}, z {z:.3} mm ({how})"
        ))
        .monospace()
    }
}

/// Below this width the status takes two lines, always.
const ONE_LINE: f32 = 1100.0;

/// A text on one line, cut off where the space ends.
fn short(ui: &mut Ui, text: RichText) {
    ui.add(egui::Label::new(text).truncate());
}

/// The camera of a view as the state has it.
fn camera_of(scene: &Scene3dView) -> Orbit {
    let camera = scene.camera;
    Orbit {
        yaw: camera.yaw,
        pitch: camera.pitch,
        projection: camera.projection,
        distance: Some(camera.distance),
        target: Some(camera.target),
    }
}

/// What a probe of an arrow or a line says.
fn vector_text(probe: &VectorProbe) -> String {
    let [x, y, z] = probe.world;
    let unit = &probe.field.unit;
    let value = match (probe.vector, probe.magnitude) {
        (Some([a, b, c]), Reading::Value(v)) => {
            format!("({a:.3}, {b:.3}, {c:.3}) {unit}, magnitude {v:.4} {unit}")
        }
        (None, Reading::Value(v)) => format!("magnitude {v:.4} {unit}"),
        (_, Reading::None(_)) => "no magnitude".into(),
    };
    let which = match probe.item {
        VectorItem::Arrow { sample } => format!("sample {sample}"),
        VectorItem::Line { line, .. } => format!("line {line}"),
    };
    format!(
        "{} {which}: {value} at x {x:.3}, y {y:.3}, z {z:.3} mm, frame {}",
        probe.kind.label(),
        probe.field.frame.label()
    )
}

fn vector_menu(ui: &mut Ui, state: &mut State) {
    ui.label("Arrows");
    ui.radio_value(&mut state.arrows, None, "None");
    for field in VectorField::ALL {
        if field != VectorField::Path {
            ui.radio_value(&mut state.arrows, Some(field), field.label());
        }
    }
    for (length, name) in [
        (Length::Direction, "All as long"),
        (Length::Proportional, "Long by magnitude"),
        (Length::Log, "Long by its logarithm"),
    ] {
        ui.radio_value(&mut state.length, length, name);
    }
    ui.add(egui::Slider::new(&mut state.spacing, 0.25..=4.0).text("mm apart"));
    ui.separator();
    ui.label("Lines");
    ui.radio_value(&mut state.lines, None, "None");
    for field in VectorField::ALL {
        ui.radio_value(&mut state.lines, Some(field), field.label());
    }
    for (seeds, name) in [
        (Seeds::Click, "From a click"),
        (Seeds::Line, "From a line"),
        (Seeds::Plane, "From a plane"),
        (Seeds::Copper, "From the copper"),
    ] {
        ui.radio_value(&mut state.seeds, seeds, name);
    }
    ui.checkbox(&mut state.retrace, "Trace again as the phase changes");
    ui.separator();
    ui.checkbox(&mut state.on_top, "Over everything");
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
    use crate::Case;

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

    /// Shows frames until everything is in place, waiting for what is made beside them.
    fn settle(viewer: &mut Viewer) {
        let begun = std::time::Instant::now();
        while !viewer.settled() {
            assert!(begun.elapsed().as_secs() < 100, "it never settles");
            frame(viewer, 1000.0);
            std::thread::yield_now();
        }
    }

    #[test]
    fn what_is_read_at_the_pointer_never_moves_the_views() {
        let mut v = viewer("view=3d field=wave compare=pair on=all");
        settle(&mut v);
        frame(&mut v, 1000.0);
        let at = v.area.center();
        let found = v.scene.probe_at(at).unwrap();
        for width in [500.0, 760.0, 1000.0, 1099.0, 1101.0, 1650.0, 2500.0] {
            v.hovered = None;
            frame(&mut v, width);
            let without = v.area;
            assert!(without.height() > 100.0);
            v.pinned = Some(found.clone());
            frame(&mut v, width);
            assert_eq!(v.area, without, "at a width of {width}");
            v.pinned = None;
        }
    }

    #[test]
    fn lines_that_take_longer_than_a_frame_are_there_the_next_time_round() {
        let mut v = viewer("view=3d arrows=rotating lines=rotating retrace=on play=on");
        let data = Arc::clone(&v.board.data);
        let mut state = v.state.clone();
        assert!(state.play);
        let ctx = egui::Context::default();
        let lines = &mut v.vectors;
        let phases = [0.0, 15.0, 30.0];
        // Every phase is gone before its lines can be there.
        let begun = std::time::Instant::now();
        while lines.lines_before.0.len() < phases.len() {
            assert!(begun.elapsed().as_secs() < 100, "no line is ever ready");
            for phase in phases {
                state.phase = phase;
                lines.follow_lines(&ctx, &data, &state);
            }
            std::thread::yield_now();
        }
        let mut turn = || {
            phases.map(|phase| {
                state.phase = phase;
                lines.follow_lines(&ctx, &data, &state);
                assert!(!lines.work.is_running(), "nothing is traced again");
                let shown = lines.lines.clone().unwrap();
                assert_eq!(shown.info().frame, VectorField::Rotating.now(&state).frame);
                shown
            })
        };
        let (first, second) = (turn(), turn());
        for (a, b) in first.iter().zip(&second) {
            assert!(Arc::ptr_eq(a, b), "the uploads of the first turn serve");
        }
    }

    /// A frame of a window with a clock, and when it wants the next.
    fn tick(v: &mut Viewer, ctx: &egui::Context, time: f64) -> std::time::Duration {
        let input = egui::RawInput {
            time: Some(time),
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| v.show(ui));
        output.textures_delta.clear();
        output
            .viewport_output
            .values()
            .next()
            .unwrap()
            .repaint_delay
    }

    #[test]
    fn a_wave_moves_with_every_picture_and_so_do_its_arrows_and_its_plane() {
        let mut v =
            viewer("view=3d field=wave on=all plane=xz probe=2,0,0.8 arrows=rotating play=on");
        let ctx = egui::Context::default();
        let begun = std::time::Instant::now();
        while v.frames.loaded().is_none() {
            assert!(begun.elapsed().as_secs() < 100, "it never loads");
            tick(&mut v, &ctx, 0.0);
            std::thread::yield_now();
        }
        let mut time = 0.0;
        let mut phases = BTreeSet::new();
        for _ in 0..40 {
            time += 1.0 / 60.0;
            let next = tick(&mut v, &ctx, time);
            assert_eq!(
                next,
                std::time::Duration::ZERO,
                "without a hand on the camera"
            );
            let now = v.scene.fields()[0].info().frame;
            let phase = now.phase.unwrap();
            phases.insert((phase * 1e3) as u64);
            assert_eq!(v.state.phase, phase as f32);
            assert_eq!(v.scene.outdated_vectors().count(), 0);
            assert_eq!(v.scene.vectors().len(), 1);
            let plane = v.scene.field_planes()[0].samples().unwrap();
            let [across, along] = plane.size();
            for (i, j) in [(across / 3, along / 2), (across / 2, along / 3)] {
                let want = crate::fields::wave(plane.position(i, j), phase) as f32;
                let got = plane.samples().get(j * across + i).value().unwrap();
                assert!((got - want).abs() < 1e-3, "{got}, {want}");
            }
        }
        assert_eq!(phases.len(), 40);
        // Paused between two frames it stays there, and asks for nothing.
        v.state.play = false;
        let stays = v.scene.fields()[0].info().frame;
        let last = (0..5)
            .map(|i| tick(&mut v, &ctx, time + f64::from(i)))
            .last();
        assert_eq!(last, Some(std::time::Duration::MAX));
        assert_eq!(v.scene.fields()[0].info().frame, stays);
    }

    #[test]
    fn a_case_moves_with_every_picture_at_the_speed_of_the_clock() {
        for case in ["induction", "displacement", "wave"] {
            let mut v = viewer(&format!("case={case}"));
            let ctx = egui::Context::default();
            tick(&mut v, &ctx, 0.0);
            let shown = |v: &Viewer| {
                let vectors = v.stage.vectors();
                vectors.last().unwrap().1.frame.phase.unwrap()
            };
            for i in 1..30 {
                let time = f64::from(i) / 60.0;
                let next = tick(&mut v, &ctx, time);
                assert_eq!(next, std::time::Duration::ZERO, "{case}");
                // 12 frames of 15 degrees each second.
                assert!((shown(&v) - time * 180.0).abs() < 1e-6, "{case}");
            }
            // One slow picture does not slow time down.
            tick(&mut v, &ctx, 1.51);
            assert!((shown(&v) - 271.8).abs() < 1e-6, "{case}");
        }
    }

    fn pin(v: &Viewer) -> (f64, [f64; 3]) {
        let pin = v.pinned.as_ref().unwrap();
        (f64::from(pin.reading.value().unwrap()), pin.world)
    }

    #[test]
    fn the_values_belong_to_the_frame_and_the_arrows_turn_with_it() {
        let mut v = viewer("view=3d field=wave frame=5 on=all probe=2,0,0.8 arrows=rotating");
        let scene = Arc::clone(&v.board.data);
        for index in [5, 6, 20, 0] {
            v.state.frame = index;
            settle(&mut v);
            let now = crate::fields::frame(index);
            assert_eq!(v.scene.fields()[0].info().frame, now);
            assert_eq!(f64::from(v.state.phase), now.phase.unwrap());
            assert_eq!(v.scene.outdated_vectors().count(), 0);
            frame(&mut v, 1000.0);
            let (value, at) = pin(&v);
            let want = crate::fields::wave(at, now.phase.unwrap());
            assert!((value - want).abs() < 2e-3, "{index}: {value}, {want}");
        }
        assert!(Arc::ptr_eq(&v.board.data, &scene));
        // Nothing is left of the frame before while the next is on its way.
        v.state.frame = 13;
        frame(&mut v, 1000.0);
        assert!(v.scene.fields().is_empty() || v.scene.fields()[0].info().frame.index == 13);
    }

    #[test]
    fn a_pair_has_one_camera_one_scale_and_one_place() {
        let mut v = viewer("compare=pair field=wave frame=7 on=all probe=2,0,0.8 distance=40");
        settle(&mut v);
        frame(&mut v, 1000.0);
        frame(&mut v, 1000.0);
        assert_eq!(v.scene.camera, v.other.camera);
        assert_eq!(v.other.camera.distance, 40.0);
        v.other.camera.preset(ViewPreset::Top);
        frame(&mut v, 1000.0);
        assert_eq!(v.scene.camera, v.other.camera);
        assert_eq!(v.state.orbit.pitch, 89.9);
        let scales = [&v.scene, &v.other].map(|s| s.fields()[0].scale().clone());
        assert_eq!(scales[0], scales[1]);
        assert_eq!(scales[0].range(), (-1.0, 1.0), "over all frames");
        let (a, at) = pin(&v);
        let b = &v.other.pins[0].probe;
        assert_eq!(b.world, at);
        let b = f64::from(b.reading.value().unwrap());
        assert!((b - crate::fields::echo(at, 105.0)).abs() < 2e-3);
        assert!((a - crate::fields::wave(at, 105.0)).abs() < 2e-3);
        v.state.compare = Compare::Difference;
        settle(&mut v);
        assert!((pin(&v).0 - (a - b)).abs() < 1e-5);
    }

    #[test]
    fn fields_of_two_quantities_have_no_difference_and_the_window_says_why() {
        let mut v = viewer("view=3d compare=difference field=linear");
        settle(&mut v);
        assert!(v.scene.fields().is_empty());
        let why = v.missing().unwrap();
        assert!(why.ends_with("not stated to be the same"), "{why}");
    }

    #[test]
    fn a_view_comes_back_from_its_text() {
        for more in ["compare=difference", "plane=xy planeat=1.5", "plane=linked"] {
            comes_back(more);
        }
    }

    fn comes_back(more: &str) {
        let words = "view=3d field=wave frame=9 on=all yaw=20 pitch=50 distance=30 target=1,2,0 \
                     projection=parallel around=0.5 cut=xz cutat=-3 slab=8 probe=2,0,0.8 \
                     lines=swirl seeds=plane";
        let mut v = viewer(&format!("{words} {more}"));
        settle(&mut v);
        let (before, camera) = (v.state().clone(), v.scene.camera);
        v.state.restore = true;
        settle(&mut v);
        assert_eq!(v.kept.lost, [""; 0]);
        let mut after = v.state().clone();
        after.restore = false;
        let away = |s: &State| s.slab.unwrap();
        assert!((away(&after) - away(&before)).abs() < 1e-9);
        after.slab = before.slab;
        after.probe = before.probe;
        assert_eq!(after, before);
        assert_eq!(v.scene.camera, camera);

        // What this window does not know is told, and the rest comes back.
        v.kept.text = Some("frame index=40\nlayer id=other\ncamera yaw=3".into());
        v.come_back();
        settle(&mut v);
        assert_eq!(v.kept.lost.len(), 3, "{:?}", v.kept.lost);
        assert_eq!(v.state.field, None);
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
    #[test]
    fn a_case_takes_the_window_and_gives_the_board_back() {
        let mut v = viewer("case=charge distance=33 show=lines");
        assert!(!v.settled());
        frame(&mut v, 1000.0);
        // The camera of a state is taken after the first picture.
        frame(&mut v, 1000.0);
        assert!(v.settled());
        assert_eq!(v.state().orbit.distance, Some(33.0));
        let mut wave = viewer("case=wave frame=5");
        frame(&mut wave, 400.0);
        assert!(wave.settled() && wave.state().play);
        assert_eq!(wave.state().frame, 5);
        wave.state.open(None);
        wave.place[0] = true;
        frame(&mut wave, 1000.0);
        assert!(wave.settled());
        assert_eq!((wave.state().case, wave.state().play), (None, false));
        assert!(wave.scene.camera.distance > 40.0, "the board fits again");
    }

    /// Shows one frame, clicks on what has this text, and shows two more for the click and what
    /// follows from it.
    fn click(ctx: &egui::Context, viewer: &mut Viewer, text: &str) {
        fn find(shape: &egui::Shape, text: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.visual_bounding_rect().center())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find(s, text)),
                _ => None,
            }
        }
        let mut show = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 600.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| viewer.show(ui));
            output.textures_delta.clear();
            output.shapes
        };
        let shapes = show(Vec::new());
        let pos = shapes.iter().find_map(|s| find(&s.shape, text));
        let pos = pos.unwrap_or_else(|| panic!("{text} is not shown"));
        show(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            show(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        show(Vec::new());
        show(Vec::new());
    }

    #[test]
    fn another_case_and_the_board_are_seen_as_at_their_start() {
        let (first, other) = (Case::THINGS[0], Case::MAXWELL[0]);
        let mut fresh = viewer(&format!("case={}", other.key()));
        frame(&mut fresh, 1000.0);
        frame(&mut fresh, 1000.0);
        let mut v = viewer(&format!(
            "case={} yaw=12 pitch=3 distance=333 target=50,40,30",
            first.key()
        ));
        let ctx = egui::Context::default();
        click(&ctx, &mut v, first.text().title);
        assert_eq!(v.state().orbit.distance, Some(333.0));
        click(&ctx, &mut v, other.text().title);
        assert_eq!(v.state().case, Some(other));
        let (got, want) = (v.state().orbit, fresh.state().orbit);
        assert_eq!([got.yaw, got.pitch], other.seen_from());
        assert_eq!((got.distance, got.target), (want.distance, want.target));

        click(&ctx, &mut v, other.text().title);
        click(&ctx, &mut v, "Board");
        assert_eq!(v.state().case, None);
        let start = State::default().orbit;
        let got = v.state().orbit;
        assert_eq!([got.yaw, got.pitch], [start.yaw, start.pitch]);
        let mut board = viewer("");
        frame(&mut board, 1000.0);
        frame(&mut board, 1000.0);
        assert_eq!(got.target, board.state().orbit.target);
    }
}
