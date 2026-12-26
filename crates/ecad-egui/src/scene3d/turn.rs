//! The way of the camera from one angle to another, as the view cube asks for it.

use egui::Ui;

use super::{OrbitCamera, Scene3dView, cross, dot, normalize};

/// How long a turn takes, in seconds.
const SECONDS: f64 = 0.45;

/// How a camera is turned, without where it looks and from how far.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Angles {
    yaw: f32,
    pitch: f32,
    roll: f32,
}

impl Angles {
    const fn of(camera: &OrbitCamera) -> Self {
        Self {
            yaw: camera.yaw,
            pitch: camera.pitch,
            roll: camera.roll,
        }
    }

    const fn put(self, camera: &mut OrbitCamera) {
        camera.yaw = self.yaw;
        camera.pitch = self.pitch;
        camera.roll = self.roll;
    }

    /// The directions to the right, up and ahead.
    fn axes(self) -> [[f32; 3]; 3] {
        let mut camera = OrbitCamera::default();
        self.put(&mut camera);
        let (_, ahead, right, up) = camera.basis();
        [right, up, ahead]
    }

    /// The angles of a camera that looks `ahead` with `up` to the top.
    fn facing(ahead: [f32; 3], up: [f32; 3]) -> Self {
        let [x, y, z] = ahead.map(|v| -v);
        let level = x.hypot(y);
        // Straight from above or below, the way up tells the angle about Z.
        let yaw = if level > 1e-4 {
            y.atan2(x)
        } else {
            (-z * up[1]).atan2(-z * up[0])
        };
        let upright = Self {
            yaw: yaw.to_degrees(),
            pitch: z.atan2(level).to_degrees(),
            roll: 0.0,
        };
        let [right, top, _] = upright.axes();
        let roll = (-dot(up, right)).atan2(dot(up, top)).to_degrees();
        Self { roll, ..upright }
    }

    /// A part of the way to `to`, from 0 to 1: the shortest one, with the horizon level between two upright
    /// views.
    fn toward(self, to: Self, part: f32) -> Self {
        let is_upright = self.roll == 0.0 && to.roll == 0.0;
        if is_upright || (self.yaw, self.pitch) == (to.yaw, to.pitch) {
            let shortest = |from: f32, to: f32| (to - from + 180.0).rem_euclid(360.0) - 180.0;
            return Self {
                yaw: self.yaw + shortest(self.yaw, to.yaw) * part,
                pitch: self.pitch + (to.pitch - self.pitch) * part,
                roll: self.roll + shortest(self.roll, to.roll) * part,
            };
        }
        let (from, goal) = (self.axes(), to.axes());
        let (axis, angle) = rotation(from, goal);
        let [_, up, ahead] = from;
        let turned = |v| rotate(v, axis, angle * part);
        Self::facing(turned(ahead), turned(up))
    }
}

/// The turn that brings three directions onto three others: its axis and angle in radians.
fn rotation(from: [[f32; 3]; 3], to: [[f32; 3]; 3]) -> ([f32; 3], f32) {
    let sum = |f: &dyn Fn(usize) -> f32| [0, 1, 2].into_iter().map(f).sum::<f32>();
    let cos = (sum(&|k| dot(from[k], to[k])) - 1.0) / 2.0;
    let crossed = [0, 1, 2].map(|k| cross(from[k], to[k]));
    let axis = [0, 1, 2].map(|i| sum(&|k| crossed[k][i]) / 2.0);
    let sin = dot(axis, axis).sqrt();
    if sin > 1e-3 {
        return (normalize(axis), sin.atan2(cos));
    }
    // Half a turn, or none. What is half way between a direction and its goal lies along the axis.
    let middles = [0, 1, 2].map(|k| [0, 1, 2].map(|i| from[k][i] + to[k][i]));
    let longest =
        middles.into_iter().fold(
            [0.0; 3],
            |best, m| {
                if dot(m, m) > dot(best, best) { m } else { best }
            },
        );
    (normalize(longest), sin.atan2(cos))
}

fn rotate(v: [f32; 3], axis: [f32; 3], angle: f32) -> [f32; 3] {
    let (sin, cos) = angle.sin_cos();
    let (across, along) = (cross(axis, v), dot(axis, v) * (1.0 - cos));
    [0, 1, 2].map(|i| v[i] * cos + across[i] * sin + axis[i] * along)
}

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

#[cfg(test)]
mod tests {
    use super::super::CubeArrow;
    use super::*;

    fn views() -> Vec<OrbitCamera> {
        let mut views = vec![OrbitCamera::default()];
        for place in [
            [0, 0, 1],
            [0, 0, -1],
            [0, -1, 0],
            [0, 1, 0],
            [1, 0, 0],
            [1, -1, 1],
        ] {
            let mut camera = OrbitCamera::default();
            camera.look_from(place);
            views.push(camera);
            for arrow in CubeArrow::ALL {
                let mut turned = camera;
                turned.turn_quarter(arrow);
                views.push(turned);
            }
        }
        views
    }

    /// The angle between two views in degrees.
    fn between(a: Angles, b: Angles) -> f32 {
        let (_, angle) = rotation(a.axes(), b.axes());
        angle.to_degrees()
    }

    /// PV-V3D-3.11
    #[test]
    fn a_turn_goes_without_a_jump_from_any_view_to_any_other() {
        for from in views() {
            for to in views() {
                let (from, to) = (Angles::of(&from), Angles::of(&to));
                let steps: Vec<_> = (0..=60u8)
                    .map(|i| from.toward(to, f32::from(i) / 60.0))
                    .collect();
                assert!(between(steps[0], from) < 0.3, "{from:?} {to:?}");
                assert!(between(steps[60], to) < 0.3, "{from:?} {to:?}");
                for pair in steps.windows(2) {
                    // At most half a turn about Z and a quarter down, in 60 steps.
                    let step = between(pair[0], pair[1]);
                    assert!(step < 5.0, "{from:?} {to:?}: {step} at {pair:?}");
                }
            }
        }
    }

    /// PV-V3D-3.11
    #[test]
    fn an_arrow_turns_about_one_axis_by_no_more_than_a_quarter() {
        for from in views() {
            for arrow in CubeArrow::ALL {
                let mut to = from;
                to.turn_quarter(arrow);
                let (from, to) = (Angles::of(&from), Angles::of(&to));
                let all = between(from, to);
                let half = from.toward(to, 0.5);
                let way = between(from, half) + between(half, to);
                if from.roll != 0.0 || to.roll != 0.0 {
                    assert!((way - all).abs() < 0.5, "{arrow:?} {from:?}: {way} {all}");
                }
            }
        }
    }

    /// PV-V3D-3.11
    #[test]
    fn the_horizon_stays_level_between_upright_views() {
        let mut to = OrbitCamera::default();
        to.look_from([-1, 1, 1]);
        let from = Angles::of(&OrbitCamera::default());
        let half = from.toward(Angles::of(&to), 0.5);
        assert_eq!(half.roll, 0.0);
    }
}
