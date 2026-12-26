//! The way of the camera from one angle to another, as the view cube asks for it.

use egui::Ui;

use super::camera::Angles;
use super::{OrbitCamera, Scene3dView};

/// How long a turn takes, in seconds.
const SECONDS: f64 = 0.45;

/// A turn that is under way.
#[derive(Debug, Clone, Copy)]
pub(super) struct Turn {
    from: Angles,
    to: Angles,
    /// Where the last frame left the camera. Anything else means that somebody else turned it.
    shown: Angles,
    start: f64,
}

impl Scene3dView {
    /// Turns to the angles of `goal` within half a second, gently at both ends. The target and the
    /// distance stay free. Without animations in the style it is there at once.
    pub(super) fn glide_to(&mut self, ui: &Ui, goal: &OrbitCamera) {
        let (from, to) = (Angles::of(&self.camera), Angles::of(goal));
        self.turn = None;
        if ui.style().animation_time <= 0.0 {
            to.put(&mut self.camera);
        } else if from != to {
            self.turn = Some(Turn {
                from,
                to,
                shown: from,
                start: ui.input(|i| i.time),
            });
            ui.ctx().request_repaint();
        }
    }

    /// The camera as it will be after a turn that is under way.
    pub(super) fn settled_camera(&self) -> OrbitCamera {
        let mut camera = self.camera;
        if let Some(turn) = &self.turn {
            turn.to.put(&mut camera);
        }
        camera
    }

    /// Goes on with a turn. One that the user or the program interferes with is over.
    pub(super) fn follow_turn(&mut self, ui: &Ui) {
        let Some(mut turn) = self.turn.take() else {
            return;
        };
        if Angles::of(&self.camera) != turn.shown {
            return;
        }
        let part = ((ui.input(|i| i.time) - turn.start) / SECONDS).clamp(0.0, 1.0) as f32;
        if part >= 1.0 {
            turn.to.put(&mut self.camera);
            return;
        }
        turn.shown = turn.from.toward(turn.to, part * part * (3.0 - 2.0 * part));
        turn.shown.put(&mut self.camera);
        self.turn = Some(turn);
        ui.ctx().request_repaint();
    }
}
