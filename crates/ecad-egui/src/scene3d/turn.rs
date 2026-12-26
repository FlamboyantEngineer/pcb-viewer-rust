//! The way of the camera from one view to another, as the view cube and the host ask for it.

use egui::{Ui, Vec2};

use super::camera::Angles;
use super::{OrbitCamera, Scene3dView};

/// How long a turn takes at first, in seconds.
pub(super) const SECONDS: f32 = 0.45;

/// Where a camera looks and from how far.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Framing {
    target: [f32; 3],
    distance: f32,
}

impl Framing {
    const fn of(camera: &OrbitCamera) -> Self {
        Self {
            target: camera.target,
            distance: camera.distance,
        }
    }

    const fn put(self, camera: &mut OrbitCamera) {
        camera.target = self.target;
        camera.distance = self.distance;
    }

    /// A part of the way to `to`, from 0 to 1. Every step comes closer by the same factor.
    fn toward(self, to: Self, part: f32) -> Self {
        let target = [0, 1, 2].map(|i| self.target[i] + (to.target[i] - self.target[i]) * part);
        Self {
            target,
            distance: self.distance * (to.distance / self.distance).powf(part),
        }
    }
}

/// A way that is under way.
#[derive(Debug, Clone, Copy)]
struct Way<T> {
    from: T,
    to: T,
    /// Where the last frame left the camera. Anything else means that somebody else moved it.
    shown: T,
    /// The time of its first frame, once that was drawn.
    start: Option<f64>,
}

impl<T: Copy + PartialEq> Way<T> {
    fn new(from: T, to: T) -> Option<Self> {
        (from != to).then_some(Self {
            from,
            to,
            shown: from,
            start: None,
        })
    }

    /// Goes to where the camera is at `now`, gently at both ends. Returns whether that is the end.
    fn step(&mut self, now: f64, seconds: f32, toward: impl Fn(T, T, f32) -> T) -> bool {
        let gone = (now - *self.start.get_or_insert(now)) as f32;
        let is_over = seconds.is_nan() || gone >= seconds;
        self.shown = if is_over {
            self.to
        } else {
            let part = (gone / seconds).max(0.0);
            toward(self.from, self.to, part * part * (3.0 - 2.0 * part))
        };
        is_over
    }

    /// Stands still. The next step begins here.
    fn rest(&mut self) {
        (self.from, self.start) = (self.shown, None);
    }
}

/// The turn of the camera that is under way, if any is. How it is turned and where it looks end each by
/// themselves when somebody else changes them.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Turn {
    angles: Option<Way<Angles>>,
    framing: Option<Way<Framing>>,
}

impl Turn {
    /// What nobody has interfered with.
    fn left(self, camera: &OrbitCamera) -> Self {
        Self {
            angles: self.angles.filter(|w| w.shown == Angles::of(camera)),
            framing: self.framing.filter(|w| w.shown == Framing::of(camera)),
        }
    }
}

impl Scene3dView {
    /// Turns and moves the camera to `goal` within [`Self::turn_seconds`], gently at both ends and on the
    /// shortest way. It begins with the next frame, so ask for one. The projection and the field of view
    /// change at once. Whoever turns the camera meanwhile, the user or the host, takes its direction over,
    /// and whoever pans or zooms takes over where it looks and from how far. Before the scene is framed the camera is there at once, as with [`Self::restore_camera`].
    ///
    /// To change one thing of the view, start from where it is or is on its way to:
    ///
    /// ```
    /// # use ecad_egui::{Scene3dData, Scene3dView, ViewPreset};
    /// # let mut view = Scene3dView::new(Scene3dData::default().into());
    /// let mut goal = view.settled_camera();
    /// goal.preset(ViewPreset::Top);
    /// view.glide_to(goal);
    /// ```
    pub fn glide_to(&mut self, goal: OrbitCamera) {
        if self.picture.fitted {
            self.start_turn(goal);
        } else {
            self.restore_camera(goal);
        }
    }

    pub(super) fn start_turn(&mut self, goal: OrbitCamera) {
        self.tools.turn = Turn {
            angles: Way::new(Angles::of(&self.camera), Angles::of(&goal)),
            framing: Way::new(Framing::of(&self.camera), Framing::of(&goal)),
        };
        (self.camera.fov, self.camera.projection) = (goal.fov, goal.projection);
    }

    /// The camera as it will be after a turn that is under way ([`Self::glide_to`]), to save it or to give it to
    /// another view. Without a turn it is [`Self::camera`].
    pub fn settled_camera(&self) -> OrbitCamera {
        let mut camera = self.camera;
        let turn = self.tools.turn.left(&camera);
        if let Some(way) = turn.angles {
            way.to.put(&mut camera);
        }
        if let Some(way) = turn.framing {
            way.to.put(&mut camera);
        }
        camera
    }

    /// Whether the camera is on its way to another view ([`Self::glide_to`]).
    pub fn is_turning(&self) -> bool {
        let turn = self.tools.turn.left(&self.camera);
        turn.angles.is_some() || turn.framing.is_some()
    }

    /// Goes on with a turn. It waits while a plane or a part is in the hand, for that follows the pointer
    /// by the camera it was taken with.
    pub(super) fn follow_turn(&mut self, ui: &Ui) {
        let mut turn = self.tools.turn.left(&self.camera);
        if self.is_holding() {
            turn.angles.iter_mut().for_each(Way::rest);
            turn.framing.iter_mut().for_each(Way::rest);
            self.tools.turn = turn;
            return;
        }
        let now = ui.input(|i| i.time);
        let seconds = if ui.style().animation_time > 0.0 {
            self.turn_seconds
        } else {
            0.0
        };
        if let Some(way) = &mut turn.angles {
            let is_over = way.step(now, seconds, Angles::toward);
            way.shown.put(&mut self.camera);
            turn.angles = turn.angles.filter(|_| !is_over);
        }
        if let Some(way) = &mut turn.framing {
            let is_over = way.step(now, seconds, Framing::toward);
            way.shown.put(&mut self.camera);
            turn.framing = turn.framing.filter(|_| !is_over);
        }
        self.tools.turn = turn;
        if self.is_turning() {
            ui.ctx().request_repaint();
        }
    }

    /// Turns the camera by a drag of the user, who takes the direction over from a turn. A picture that was
    /// turning about the line of sight goes on to the end of that, or it would stay slanted.
    pub(super) fn orbit(&mut self, delta: Vec2) {
        if delta == Vec2::ZERO {
            return;
        }
        let angles = self.tools.turn.left(&self.camera).angles;
        self.camera.orbit(delta);
        self.tools.turn.angles = angles
            .filter(|w| (w.shown.roll - w.to.roll).abs() > 0.0)
            .map(|mut way| {
                if (way.from.yaw, way.from.pitch) != (way.to.yaw, way.to.pitch) {
                    way.rest();
                }
                for angles in [&mut way.from, &mut way.to, &mut way.shown] {
                    (angles.yaw, angles.pitch) = (self.camera.yaw, self.camera.pitch);
                }
                way
            });
    }
}
