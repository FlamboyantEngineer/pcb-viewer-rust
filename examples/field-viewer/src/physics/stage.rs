//! Shows a [`Case`]: its scene, what it says and both sides of its law.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::field::color_legend;
use ecad_egui::review::frame_controls;
use ecad_egui::scene3d::{Projection, Scene3dData, Scene3dView};
use ecad_field::{FrameId, Playback, Reading};
use eframe::egui::{self, Align2, Color32, FontId, RichText, Sense, Stroke, Ui, vec2};

use super::Case;
use super::cases::lesson;
use super::lesson::{Lesson, Moment, Row};
use crate::state::{Orbit, State};

/// Moments for each second.
const RATE: f64 = 12.0;
/// How near a case is seen, as a part of the distance that surely fits the corners of its box.
/// A view taller than wide has less room at its sides.
const CLOSER: [f32; 2] = [0.78, 0.95];
/// Width of the text beside a wide view, points.
const TEXT: f32 = 330.0;

/// The view of the cases. It computes one when it is first shown.
#[derive(Debug)]
pub struct Stage {
    view: Scene3dView,
    made: Option<(Case, Result<Arc<Lesson>, String>)>,
    playback: Option<Playback>,
    /// When time last passed, on the clock of egui.
    last: Option<f64>,
    /// The instant shown, made once however long it stands still.
    now: Option<(FrameId, Moment)>,
    /// Whether the camera of the state is yet to be taken.
    place: bool,
    /// What the colours say under the pointer.
    read: Option<String>,
}

impl Default for Stage {
    fn default() -> Self {
        let mut view = Scene3dView::new(Arc::new(Scene3dData::default()));
        view.background = Color32::from_rgb(24, 27, 33);
        Self {
            view,
            made: None,
            playback: None,
            last: None,
            now: None,
            place: true,
            read: None,
        }
    }
}

/// The list of all cases, with the board at its top.
pub fn picker(ui: &mut Ui, state: &mut State) -> bool {
    let mut chosen = state.case;
    let name = |case: Option<Case>| case.map_or("Board", |c| c.text().title);
    egui::ComboBox::from_id_salt("case")
        .selected_text(RichText::new(name(chosen)).strong())
        .width(230.0)
        .height(400.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut chosen, None, name(None));
            for (heading, cases) in [
                ("Currents and capacitors", &Case::THINGS[..]),
                ("Maxwell's equations", &Case::MAXWELL[..]),
            ] {
                ui.separator();
                ui.label(RichText::new(heading).small().weak());
                for case in cases {
                    ui.selectable_value(&mut chosen, Some(*case), name(Some(*case)));
                }
            }
        });
    let changed = chosen != state.case;
    if changed {
        state.open(chosen);
    }
    changed
}

/// Four digits, in the same width whatever the number is.
fn figure(value: f64) -> String {
    // No minus before a zero.
    let value = if value.abs() < 5e-4 { 0.0 } else { value };
    let digits = match value.abs() {
        v if v < 10.0 => 3,
        v if v < 100.0 => 2,
        v if v < 1000.0 => 1,
        _ => 0,
    };
    format!("{value:.digits$}").replace('-', "−")
}

impl Stage {
    /// Takes the camera of the state with the next picture.
    pub fn place(&mut self) {
        self.place = true;
    }

    /// Whether the last picture showed the case of the state from its camera.
    pub fn settled(&self, state: &State) -> bool {
        !self.place && self.made.as_ref().map(|(case, _)| *case) == state.case
    }

    /// The arrows and lines of the last picture.
    #[cfg(test)]
    pub fn vectors(&self) -> &[super::lesson::Vectors] {
        self.view.vectors()
    }

    /// Computes the case unless it is there, and lets its time pass.
    fn update(&mut self, ctx: &egui::Context, case: Case, state: &mut State) {
        if self.made.as_ref().is_none_or(|(made, _)| *made != case) {
            let made = lesson(case).map(Arc::new).map_err(|e| e.to_string());
            if let Ok(made) = &made {
                self.view.set_data(Arc::clone(&made.scene));
                self.playback = Playback::new(made.frames.len(), RATE).ok();
            }
            if let Some(playback) = &mut self.playback {
                playback.smooth = true;
            }
            (self.last, self.now) = (None, None);
            self.made = Some((case, made));
            self.place = true;
        }
        let Some(playback) = &mut self.playback else {
            return;
        };
        state.frame = state.frame.min(playback.frames() - 1);
        if state.frame != playback.current() {
            let there = playback.select(state.frame);
            debug_assert!(there.is_ok(), "{there:?}");
        }
        state.play &= playback.frames() > 1;
        let now = ctx.input(|i| i.time);
        let last = self.last.take();
        if state.play {
            playback.play();
            // By the clock, whose time also passes when the window is painted seldom.
            playback.advance(now - last.unwrap_or(now));
            self.last = Some(now);
        } else {
            playback.pause();
        }
        if let Some(wait) = playback.until_next() {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait));
        }
        state.frame = playback.current();
        if let Some((_, Ok(lesson))) = &self.made {
            let frame = playback.moment(&lesson.frames);
            if self.now.as_ref().is_none_or(|(made, _)| *made != frame) {
                let made = lesson.moments.at(&frame);
                debug_assert!(made.is_ok(), "{made:?}");
                self.now = made.ok().map(|made| (frame, made));
            }
        }
    }

    /// Shows the case of the state in the whole of `ui`.
    pub fn show(&mut self, ui: &mut Ui, case: Case, state: &mut State, narrow: bool) {
        self.update(ui.ctx(), case, state);
        let lesson = match &self.made {
            Some((_, Ok(lesson))) => Arc::clone(lesson),
            Some((_, Err(why))) => {
                ui.label(RichText::new(why).color(Color32::ORANGE));
                return;
            }
            None => return,
        };
        let moment = self.now.as_ref().map(|(_, m)| m.clone());
        let moment = moment.unwrap_or_default();
        if !state.checks.figure {
            egui::Panel::top("case controls")
                .show(ui, |ui| self.controls(ui, &lesson, &moment, state));
            if state.case != Some(case) {
                // The picture would write the camera of the old case over that of the chosen one.
                return ui.ctx().request_repaint();
            }
        }
        let rows = moment.rows.as_slice();
        if narrow {
            let height = ui.available_height() * 0.4;
            egui::Panel::bottom("case words")
                .exact_size(height)
                .resizable(false)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| text(ui, case, &lesson, rows));
                });
        } else {
            egui::Panel::right("case text")
                .exact_size(TEXT)
                .resizable(false)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| text(ui, case, &lesson, rows));
                });
        }
        self.picture(ui, &lesson, &moment, state);
    }

    fn controls(&mut self, ui: &mut Ui, lesson: &Lesson, moment: &Moment, state: &mut State) {
        ui.horizontal_wrapped(|ui| {
            picker(ui, state);
            ui.separator();
            ui.checkbox(&mut state.parts.colors, "Colours");
            if !lesson.lines.is_empty() {
                ui.checkbox(&mut state.parts.lines, "Lines");
            }
            if !moment.arrows.is_empty() {
                ui.checkbox(&mut state.parts.arrows, "Arrows");
            }
            if ui.button("Reset view").clicked() {
                if let Some([yaw, pitch]) = state.case.map(Case::seen_from) {
                    state.orbit = Orbit {
                        yaw,
                        pitch,
                        distance: None,
                        target: None,
                        projection: Projection::Perspective,
                    };
                }
                self.place = true;
            }
        });
        if let Some(playback) = self.playback.as_mut().filter(|p| p.frames() > 1)
            && frame_controls(ui, playback, &lesson.frames)
        {
            state.frame = playback.current();
            state.play = playback.is_playing();
        }
    }

    fn picture(&mut self, ui: &mut Ui, lesson: &Lesson, moment: &Moment, state: &mut State) {
        let area = ui.available_rect_before_wrap();
        let place = std::mem::take(&mut self.place);
        let orbit = state.orbit;
        let closer = CLOSER[usize::from(area.width() < area.height())];
        let view = &mut self.view;
        if place {
            view.fit();
            view.camera.yaw = orbit.yaw;
            view.camera.pitch = orbit.pitch;
            view.camera.projection = orbit.projection;
        }
        let (mut planes, mut surfaces, mut vectors) = (Vec::new(), Vec::new(), Vec::new());
        if state.parts.colors {
            planes.clone_from(&moment.planes);
            surfaces.clone_from(&moment.surfaces);
        }
        if state.parts.lines {
            vectors.extend(lesson.lines.iter().cloned());
        }
        if state.parts.arrows {
            vectors.extend(moment.arrows.iter().cloned());
        }
        view.set_field_planes(planes);
        view.set_fields(surfaces);
        view.set_vectors(vectors);
        let events = view.show(ui, &BTreeSet::new());
        // The view fits as it is shown, so what the state says itself comes after.
        if place {
            view.camera.distance = orbit.distance.unwrap_or(view.camera.distance * closer);
            view.camera.target = orbit.target.unwrap_or(view.camera.target);
            ui.ctx().request_repaint();
        }
        let camera = view.camera;
        state.orbit = Orbit {
            yaw: camera.yaw,
            pitch: camera.pitch,
            distance: Some(camera.distance),
            target: Some(camera.target),
            projection: camera.projection,
        };
        self.read = events.probe.and_then(|probe| {
            let field = probe.field?;
            let value = match probe.reading {
                Reading::Value(v) => f64::from(v),
                Reading::None(_) => return None,
            };
            Some(format!("{} {} {}", field.name, figure(value), field.unit))
        });
        let painter = ui.painter_at(area);
        for (at, word, [r, g, b]) in &lesson.labels {
            if let Some(at) = view.project(at.map(|v| v as f32)) {
                let font = FontId::proportional(17.0);
                for apart in [
                    vec2(1.0, 1.0),
                    vec2(-1.0, 1.0),
                    vec2(1.0, -1.0),
                    vec2(-1.0, -1.0),
                ] {
                    let ink = Color32::from_black_alpha(200);
                    painter.text(at + apart, Align2::CENTER_CENTER, word, font.clone(), ink);
                }
                let ink = Color32::from_rgb(*r, *g, *b);
                painter.text(at, Align2::CENTER_CENTER, word, font, ink);
            }
        }
        if view.unavailable() {
            let font = FontId::proportional(14.0);
            let text = "3D needs OpenGL 3 or WebGL 2";
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                text,
                font,
                Color32::WHITE,
            );
        }
        if let Some(read) = &self.read {
            let at = area.left_top() + vec2(12.0, 10.0);
            painter.text(
                at,
                Align2::LEFT_TOP,
                read,
                FontId::proportional(14.0),
                Color32::WHITE,
            );
        }
        if state.parts.colors {
            legends(ui, area, lesson);
        }
    }
}

/// The scales of the colours, over the lower left corner of the picture.
fn legends(ui: &Ui, area: egui::Rect, lesson: &Lesson) {
    let height = (area.height() * 0.4).clamp(90.0, 200.0);
    egui::Area::new(ui.scope_id().with("case legend"))
        .fixed_pos(area.left_bottom() + vec2(10.0, -10.0))
        .pivot(Align2::LEFT_BOTTOM)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for legend in &lesson.legends {
                        color_legend(ui, legend.title, &legend.scale, None, height);
                    }
                });
            });
        });
}

/// What the case says, with its numbers at this moment.
fn text(ui: &mut Ui, case: Case, lesson: &Lesson, rows: &[Row]) {
    let says = case.text();
    ui.add_space(8.0);
    ui.label(RichText::new(says.title).size(18.0).strong());
    ui.add_space(6.0);
    formula(ui, says.law, 19.0, Color32::from_rgb(190, 220, 255));
    ui.add_space(8.0);
    let bright = ui.visuals().strong_text_color().gamma_multiply(0.85);
    ui.label(RichText::new(says.says).size(14.0).color(bright));
    ui.add_space(8.0);
    egui::Grid::new("case numbers")
        .num_columns(3)
        .striped(true)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            for row in rows {
                formula(ui, row.name, 13.0, bright);
                // As wide with a minus as without, so that nothing moves.
                let value = format!("{:>7}", figure(row.value));
                ui.label(RichText::new(value).monospace().color(bright));
                ui.label(row.unit);
                ui.end_row();
            }
        });
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        for (name, [r, g, b]) in &lesson.inks {
            let ink = Color32::from_rgb(*r, *g, *b);
            let (swatch, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
            ui.painter().rect_filled(swatch, 2.0, ink);
            formula(ui, name, 13.0, ui.visuals().text_color());
            ui.add_space(6.0);
        }
    });
    ui.add_space(8.0);
    ui.label(RichText::new(says.from).size(12.0));
    ui.add_space(8.0);
}

/// Text on one line in which an integral around a closed way has its ring. The fonts at hand have only
/// the plain integral sign.
fn formula(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let plain = text.replace('∮', "∫");
    let font = FontId::proportional(size);
    let galley = ui.painter().layout_no_wrap(plain, font, color);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    let glyphs = galley.rows.iter().flat_map(|row| {
        let at = row.pos.to_vec2();
        row.glyphs
            .iter()
            .map(move |g| g.logical_rect().translate(at))
    });
    for (glyph, _) in glyphs.zip(text.chars()).filter(|(_, c)| *c == '∮') {
        let at = rect.min + glyph.center().to_vec2();
        let line = Stroke::new((size / 14.0).max(1.0), color);
        ui.painter().circle_stroke(at, size * 0.17, line);
    }
    ui.painter().galley(rect.min, galley, color);
    let label = text.to_owned();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
}
