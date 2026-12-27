//! Whether the renderer of the host draws what the view hands to it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::{Context, FontId, Painter, Rect, vec2};

use super::{Scene3dView, SceneWord};

/// The frame in which a callback of the first must have been drawn.
const DUE: u8 = 3;

/// What became of the paint callbacks of a view. A renderer that does not know them, as one with wgpu, leaves
/// them out and says nothing.
#[derive(Default)]
pub(super) struct Painting {
    /// Set by the first callback that is run.
    ran: Arc<AtomicBool>,
    /// How many frames have handed one over while the view was in sight, up to [`DUE`].
    frames: u8,
    /// The last of these frames: a frame may take several passes.
    last: Option<u64>,
}

impl Painting {
    /// Counts a frame in which the view is in sight, and asks for the next one until the answer is known.
    fn hand_over(&mut self, ctx: &Context) {
        let frame = ctx.cumulative_frame_nr();
        if self.ran() || self.frames >= DUE || self.last == Some(frame) || is_unpainted(ctx) {
            return;
        }
        (self.last, self.frames) = (Some(frame), self.frames + 1);
        ctx.request_repaint();
    }

    fn ran(&self) -> bool {
        self.ran.load(Ordering::Relaxed)
    }

    /// Whether what was handed over is never drawn.
    pub fn is_missing(&self) -> bool {
        self.frames >= DUE && !self.ran()
    }
}

fn unpainted_id() -> egui::Id {
    egui::Id::unique("ecad-egui unpainted")
}

fn is_unpainted(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(unpainted_id())).unwrap_or(false)
}

/// Says that nobody paints `ctx`, as in a test that runs the user interface of a host without a window. A
/// [`Scene3dView`] in it answers all questions, and is not [`unavailable`](Scene3dView::unavailable) because
/// nothing is drawn.
pub fn run_unpainted(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(unpainted_id(), true));
}

impl Scene3dView {
    /// Whether 3D cannot be drawn here. The shaders need GLSL 1.40 or ES 3.00 (desktop GL 3.1, WebGL 2), and
    /// the host the `glow` renderer of egui: another one, such as `wgpu`, leaves out what this view hands to it.
    /// The first is known after the first frame was painted, the second in the third frame in sight, and the
    /// view asks for these frames itself. It says so in its place ([`SceneWord::NotDrawn`]), so a host needs
    /// this only for a message of its own or to offer something else.
    pub fn unavailable(&self) -> bool {
        self.picture.painting.is_missing() || self.gpu.lock().is_ok_and(|g| g.is_refused())
    }

    /// Before the callback of a frame is added. Gives what the callback has to call when it is run.
    pub(super) fn hand_over(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
    ) -> impl Fn() + Send + Sync + 'static {
        let painting = &mut self.picture.painting;
        // egui leaves out what is wholly out of sight.
        if ui.clip_rect().intersect(rect).is_positive() {
            painting.hand_over(ui.ctx());
        }
        let (ran, was_missing) = (Arc::clone(&painting.ran), painting.is_missing());
        let ctx = ui.ctx().clone();
        move || {
            if !ran.swap(true, Ordering::Relaxed) && was_missing {
                ctx.request_repaint();
            }
        }
    }

    /// Says in the middle of the view that nothing is drawn.
    pub(super) fn paint_unavailable(&self, painter: &Painter, rect: Rect) {
        if !self.unavailable() {
            return;
        }
        let [ink, ground] = self.look.plate();
        let room = vec2(8.0, 5.0);
        let width = (rect.width() - 4.0 * room.x).max(1.0);
        let text = self.look.word(SceneWord::NotDrawn).into_owned();
        let text = painter.layout(text, FontId::proportional(14.0), ink, width);
        let at = Rect::from_center_size(rect.center(), text.size());
        painter.rect_filled(at.expand2(room), 4.0, ground);
        painter.galley(at.min, text, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::time::Duration;

    /// Runs a frame of a view that is this far down, without or with a renderer that runs its callbacks.
    fn frame(ctx: &Context, view: &mut Scene3dView, down: f32, paints: bool) -> (Duration, bool) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 300.0))),
            ..egui::RawInput::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let at = Rect::from_min_size(egui::pos2(0.0, down), vec2(400.0, 300.0));
            let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(at));
            view.show(&mut ui, &BTreeSet::new());
        });
        out.textures_delta.clear();
        let words = SceneWord::NotDrawn.to_string();
        let says = out.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Text(text) => text.galley.text() == words,
            _ => false,
        });
        if paints {
            let ran = &view.picture.painting.ran;
            ran.store(true, Ordering::Relaxed);
        }
        let delay = out.viewport_output.values().next().unwrap().repaint_delay;
        (delay, says)
    }

    /// PV-V3D-1.2
    #[test]
    fn a_view_that_the_renderer_leaves_out_says_so() {
        let ctx = Context::default();
        let mut view = Scene3dView::new(Arc::default());
        let hidden = 1000.0;
        for _ in 0..6 {
            frame(&ctx, &mut view, hidden, false);
            assert!(!view.unavailable(), "nothing is drawn out of sight");
        }
        for _ in 1..DUE {
            let (delay, says) = frame(&ctx, &mut view, 0.0, false);
            assert!(!view.unavailable() && !says);
            assert_eq!(delay, Duration::ZERO, "an idle screen finds out");
        }
        assert!(frame(&ctx, &mut view, 0.0, false).1);
        assert!(view.unavailable());
        for _ in 0..4 {
            frame(&ctx, &mut view, 0.0, false);
        }
        assert_eq!(frame(&ctx, &mut view, 0.0, true), (Duration::MAX, true));
        assert!(!view.unavailable(), "the first callback that runs ends it");
        assert!(!frame(&ctx, &mut view, 0.0, true).1);
    }

    /// PV-V3D-1.2
    #[test]
    fn a_view_that_is_drawn_or_that_nobody_paints_is_available() {
        for is_unpainted in [false, true] {
            let ctx = Context::default();
            if is_unpainted {
                run_unpainted(&ctx);
            }
            let mut view = Scene3dView::new(Arc::default());
            for _ in 0..6 {
                assert!(!frame(&ctx, &mut view, 0.0, !is_unpainted).1);
                assert!(!view.unavailable());
            }
        }
    }
}
