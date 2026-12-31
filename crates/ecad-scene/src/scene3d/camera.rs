//! The camera of the 3D view: what it sees, the ways to turn, move and frame it, and the way from one
//! angle to another.

use pcb_scene3d::math::{cross, dot, mul, normalize};

/// How a camera projects the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum Projection {
    /// Farther things look smaller.
    #[default]
    Perspective,
    /// Parallel edges stay parallel and sizes do not depend on the distance, as in an
    /// isometric drawing. What lies at the target has the same size as in perspective.
    Parallel,
}

/// How far behind the target a parallel view's rays start and its light is seen from: outside
/// any board, millimetres.
pub const PARALLEL_BACK: f32 = 2_000.0;

/// An orbiting camera looking at a target, Z up.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct OrbitCamera {
    /// Point looked at.
    pub target: [f32; 3],
    /// Angle around Z, degrees.
    pub yaw: f32,
    /// Elevation above the board plane, degrees (negative looks from below).
    pub pitch: f32,
    /// Turn of the camera about its line of sight, degrees: the picture turns clockwise.
    pub roll: f32,
    /// Distance from the target.
    pub distance: f32,
    /// Vertical field of view, degrees.
    pub fov: f32,
    /// Perspective or parallel.
    pub projection: Projection,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: [0.0; 3],
            yaw: -60.0,
            pitch: 45.0,
            roll: 0.0,
            distance: 100.0,
            fov: 35.0,
            projection: Projection::Perspective,
        }
    }
}

/// Named camera directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ViewPreset {
    /// Looking down at the top.
    Top,
    /// Looking up at the bottom.
    Bottom,
    /// From the front edge.
    Front,
    /// Three-quarter view.
    Iso,
}

impl OrbitCamera {
    /// The least [`Self::distance`] that zooming goes to, millimetres.
    pub const NEAREST: f32 = 0.5;
    /// The greatest one.
    pub const FARTHEST: f32 = 1e5;

    /// Where the eye is, and the directions ahead, to the right and up in the picture, each of length 1. A
    /// parallel view has its eye there too, though it also sees what is behind it.
    pub fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        let dir = [p.cos() * y.cos(), p.cos() * y.sin(), p.sin()];
        let eye = [
            self.target[0] + dir[0] * self.distance,
            self.target[1] + dir[1] * self.distance,
            self.target[2] + dir[2] * self.distance,
        ];
        let fwd = normalize([-dir[0], -dir[1], -dir[2]]);
        let world_up = if p.cos().abs() < 1e-3 {
            // Where the up direction tends to as the pitch nears the pole: opposite ways above
            // and below the board.
            let s = p.sin().signum();
            [-s * y.cos(), -s * y.sin(), 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let right = normalize(cross(fwd, world_up));
        let up = cross(right, fwd);
        if self.roll == 0.0 {
            return (eye, fwd, right, up);
        }
        let (sin, cos) = self.roll.to_radians().sin_cos();
        let turned = [0, 1, 2].map(|i| right[i] * cos + up[i] * sin);
        (eye, fwd, turned, cross(turned, fwd))
    }

    /// Where the eye is. For a parallel view see [`Self::basis`].
    pub fn eye(&self) -> [f32; 3] {
        self.basis().0
    }

    /// The way the camera looks, of length 1. What faces the other way faces the camera.
    pub fn direction(&self) -> [f32; 3] {
        self.basis().1
    }

    /// Near and far depths that hold a scene of `size` around the target. A parallel view has
    /// no eye to stay in front of, so nothing is cut off however far it zooms in.
    #[doc(hidden)]
    pub fn depths(&self, size: f32) -> (f32, f32) {
        let far = self.distance + size * 4.0;
        match self.projection {
            Projection::Perspective => ((self.distance * 0.01).max(0.05), far),
            Projection::Parallel => (self.distance - size * 4.0, far),
        }
    }

    /// The point the scene is lit and seen from: far away for a parallel view.
    #[doc(hidden)]
    pub fn viewpoint(&self) -> [f32; 3] {
        let (eye, f, _, _) = self.basis();
        match self.projection {
            Projection::Perspective => eye,
            Projection::Parallel => [0, 1, 2].map(|i| self.target[i] - f[i] * PARALLEL_BACK * 50.0),
        }
    }

    /// View-projection matrix for an aspect ratio.
    pub fn view_proj(&self, aspect: f32, near: f32, far: f32) -> [f32; 16] {
        let (eye, f, r, u) = self.basis();
        let view = [
            r[0],
            u[0],
            -f[0],
            0.0, //
            r[1],
            u[1],
            -f[1],
            0.0, //
            r[2],
            u[2],
            -f[2],
            0.0, //
            -dot(r, eye),
            -dot(u, eye),
            dot(f, eye),
            1.0,
        ];
        let t = 1.0 / (self.fov.to_radians() / 2.0).tan();
        if self.projection == Projection::Parallel {
            let s = t / self.distance;
            let depth = near - far;
            #[rustfmt::skip]
            let proj = [
                s / aspect, 0.0, 0.0, 0.0,
                0.0, s, 0.0, 0.0,
                0.0, 0.0, 2.0 / depth, 0.0,
                0.0, 0.0, (far + near) / depth, 1.0,
            ];
            return mul(&proj, &view);
        }
        let proj = [
            t / aspect,
            0.0,
            0.0,
            0.0, //
            0.0,
            t,
            0.0,
            0.0, //
            0.0,
            0.0,
            (far + near) / (near - far),
            -1.0, //
            0.0,
            0.0,
            2.0 * far * near / (near - far),
            0.0,
        ];
        mul(&proj, &view)
    }

    /// Ray through a point in normalised device coordinates: from the eye, or from well
    /// behind the scene in a parallel view.
    pub fn ray(&self, ndc: [f32; 2], aspect: f32) -> ([f32; 3], [f32; 3]) {
        let (eye, f, r, u) = self.basis();
        let t = (self.fov.to_radians() / 2.0).tan();
        if self.projection == Projection::Parallel {
            let (x, y) = (
                ndc[0] * t * aspect * self.distance,
                ndc[1] * t * self.distance,
            );
            let from =
                [0, 1, 2].map(|i| self.target[i] + r[i] * x + u[i] * y - f[i] * PARALLEL_BACK);
            return (from, f);
        }
        let d = [
            f[0] + r[0] * ndc[0] * t * aspect + u[0] * ndc[1] * t,
            f[1] + r[1] * ndc[0] * t * aspect + u[1] * ndc[1] * t,
            f[2] + r[2] * ndc[0] * t * aspect + u[2] * ndc[1] * t,
        ];
        (eye, normalize(d))
    }

    /// Frames a box in a square or landscape viewport.
    pub fn fit(&mut self, b: ([f32; 3], [f32; 3])) {
        self.fit_aspect(b, 1.0);
    }

    /// Frames a box in a viewport with this ratio of its width to its height. An empty box changes nothing.
    pub fn fit_aspect(&mut self, b: ([f32; 3], [f32; 3]), aspect: f32) {
        if b.0[0] > b.1[0] {
            return;
        }
        self.target = [
            f32::midpoint(b.0[0], b.1[0]),
            f32::midpoint(b.0[1], b.1[1]),
            f32::midpoint(b.0[2], b.1[2]),
        ];
        let r = ((b.1[0] - b.0[0]).powi(2) + (b.1[1] - b.0[1]).powi(2) + (b.1[2] - b.0[2]).powi(2))
            .sqrt()
            / 2.0;
        // In a portrait viewport the horizontal field of view is the limiting one.
        let vertical = self.fov.to_radians() / 2.0;
        let half_angle = if aspect < 1.0 {
            (vertical.tan() * aspect).atan()
        } else {
            vertical
        };
        self.distance = (r / half_angle.sin()).max(1.0) * 1.05;
    }

    /// Frames points as near as they allow, as seen from the present angles, in a viewport with this ratio
    /// of its width to its height: closer than the sphere around a box that [`Self::fit_aspect`] frames.
    /// A twentieth is left free around them. Without a finite point it changes nothing.
    pub fn fit_points(&mut self, points: impl IntoIterator<Item = [f32; 3]>, aspect: f32) {
        let (_, ahead, right, up) = self.basis();
        let vertical = (self.fov.to_radians() / 2.0).tan() / 1.05;
        let half = [vertical * aspect.max(1e-3), vertical];
        // On each side of the picture the point that reaches farthest out touches the frustum. `flat` has
        // the same without the depth, for a parallel view.
        let [mut low, mut high] = [[f32::INFINITY; 3], [f32::NEG_INFINITY; 3]];
        let [mut left, mut far] = [[f32::INFINITY; 2], [f32::NEG_INFINITY; 2]];
        for p in points {
            let at = [right, up, ahead].map(|way| dot(way, p));
            if !at.iter().all(|v| v.is_finite()) {
                continue;
            }
            for k in 0..3 {
                (low[k], high[k]) = (low[k].min(at[k]), high[k].max(at[k]));
            }
            for k in 0..2 {
                left[k] = left[k].min(at[k] + at[2] * half[k]);
                far[k] = far[k].max(at[k] - at[2] * half[k]);
            }
        }
        if low[0] > high[0] {
            return;
        }
        // The target lies in the middle of the depth, so that turning goes about the things seen.
        let depth = f32::midpoint(low[2], high[2]);
        let (middle, distance) = match self.projection {
            Projection::Parallel => {
                let middle = [0, 1].map(|k| f32::midpoint(low[k], high[k]));
                let away = [0, 1].map(|k| (high[k] - low[k]) / 2.0 / half[k]);
                (middle, away[0].max(away[1]))
            }
            Projection::Perspective => {
                let middle = [0, 1].map(|k| f32::midpoint(left[k], far[k]));
                let away = [0, 1].map(|k| depth + (far[k] - left[k]) / 2.0 / half[k]);
                (middle, away[0].max(away[1]))
            }
        };
        self.target =
            [0, 1, 2].map(|i| right[i] * middle[0] + up[i] * middle[1] + ahead[i] * depth);
        self.distance = distance.clamp(Self::NEAREST, Self::FARTHEST);
    }

    /// Applies a preset direction, upright.
    pub fn preset(&mut self, p: ViewPreset) {
        self.roll = 0.0;
        (self.yaw, self.pitch) = match p {
            ViewPreset::Top => (-90.0, 89.9),
            ViewPreset::Bottom => (-90.0, -89.9),
            ViewPreset::Front => (-90.0, 8.0),
            ViewPreset::Iso => (-60.0, 45.0),
        };
    }

    /// Looks at the target from a place of the cube: straight at a side, at 45 degrees over an edge and
    /// along the diagonal at a corner, upright. The target and the distance stay.
    pub fn look_from(&mut self, place: CubePlace) {
        let [x, y, z] = place.0.map(f32::from);
        let level = x.hypot(y);
        if level > 0.0 {
            self.yaw = y.atan2(x).to_degrees();
            self.pitch = z.atan2(level).to_degrees();
            self.roll = 0.0;
        } else if z > 0.0 {
            self.preset(ViewPreset::Top);
        } else {
            self.preset(ViewPreset::Bottom);
        }
    }

    /// Looks straight at the side `out` of the cube with the way `up` to the top.
    fn look_at_side(&mut self, out: Direction, up: Direction) {
        self.look_from(CubePlace(out));
        let up = up.map(f32::from);
        if out[2] == 0 {
            let (_, _, to_right, to_top) = self.basis();
            let roll = (-dot(up, to_right)).atan2(dot(up, to_top)).to_degrees();
            // A quarter turn is a whole number, and upright is 0.
            self.roll = roll.round() + 0.0;
        } else {
            // From above and below, the angle about Z turns the picture.
            let way = -f32::from(out[2]);
            self.yaw = (up[1] * way).atan2(up[0] * way).to_degrees();
        }
    }

    /// Turns by a quarter from the side of the view cube that is nearest, as its arrows do. The target
    /// and the distance stay.
    pub fn turn_quarter(&mut self, arrow: CubeArrow) {
        let (_, forward, _, up) = self.basis();
        let out = nearest(forward.map(|v| -v));
        // The way up lies in the side also when the view is a little off.
        let up = nearest([0, 1, 2].map(|k| if out[k] == 0 { up[k] } else { 0.0 }));
        let right = nearest(cross(up.map(f32::from), out.map(f32::from)));
        let back = |way: Direction| way.map(|v| -v);
        let (out, up) = match arrow {
            CubeArrow::Up => (up, back(out)),
            CubeArrow::Down => (back(up), out),
            CubeArrow::Left => (back(right), up),
            CubeArrow::Right => (right, up),
            CubeArrow::CounterClockwise => (out, right),
            CubeArrow::Clockwise => (out, back(right)),
        };
        self.look_at_side(out, up);
    }

    /// Turns about the target by a drag of `delta` points. The pitch stays within ±89.9°.
    pub fn orbit(&mut self, delta: impl Into<[f32; 2]>) {
        let [dx, dy] = delta.into();
        let (sin, cos) = self.roll.to_radians().sin_cos();
        // The drag as an upright camera would see it.
        let (x, y) = (dx * cos + dy * sin, dy * cos - dx * sin);
        self.yaw -= x * 0.4;
        self.pitch = (self.pitch + y * 0.4).clamp(-89.9, 89.9);
    }

    /// Millimetres that a point of the screen covers at the target, in a view `height` points high.
    #[doc(hidden)]
    pub fn mm_per_point(&self, height: f32) -> f32 {
        self.distance * (self.fov.to_radians() / 2.0).tan() * 2.0 / height.max(1.0)
    }

    /// Moves the target so that the picture follows a drag of `delta` points in a view
    /// `height` points high.
    pub fn pan(&mut self, delta: impl Into<[f32; 2]>, height: f32) {
        let [dx, dy] = delta.into();
        let (_, _, right, up) = self.basis();
        let k = self.mm_per_point(height);
        for i in 0..3 {
            self.target[i] += (-right[i] * dx + up[i] * dy) * k;
        }
    }

    /// Comes closer by `factor`, or goes away when it is below 1. One that is not a positive
    /// number does nothing.
    pub fn zoom_by(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.distance = (self.distance / factor).clamp(Self::NEAREST, Self::FARTHEST);
        }
    }
}

/// The distances at which a ray enters and leaves a box given by its least and greatest corner, in lengths
/// of its direction. `None` when it misses the box or the box lies behind it. 0 is the first when the ray
/// begins inside.
pub fn ray_box(o: [f32; 3], d: [f32; 3], b: &([f32; 3], [f32; 3])) -> Option<(f32, f32)> {
    let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
    for i in 0..3 {
        // On a face, multiplying its zero offset by the reciprocal of -0
        // would lose the interval in this axis.
        if d[i] == 0.0 {
            if !(b.0[i]..=b.1[i]).contains(&o[i]) {
                return None;
            }
            continue;
        }
        let inv = 1.0 / d[i];
        let (mut a, mut c) = ((b.0[i] - o[i]) * inv, (b.1[i] - o[i]) * inv);
        if a > c {
            std::mem::swap(&mut a, &mut c);
        }
        t0 = t0.max(a);
        t1 = t1.min(c);
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// A way along the axes of the scene, each -1, 0 or 1.
pub type Direction = [i8; 3];

/// One of the 26 places of the cube and the view from there: a side, an edge or a corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CubePlace(Direction);

impl CubePlace {
    /// The side that looks along Z.
    pub const TOP: Self = Self([0, 0, 1]);
    /// The side that looks against Z.
    pub const BOTTOM: Self = Self([0, 0, -1]);
    /// The side that looks against Y.
    pub const FRONT: Self = Self([0, -1, 0]);
    /// The side that looks along Y.
    pub const BACK: Self = Self([0, 1, 0]);
    /// The side that looks along X.
    pub const RIGHT: Self = Self([1, 0, 0]);
    /// The side that looks against X.
    pub const LEFT: Self = Self([-1, 0, 0]);

    /// The place that lies on this way from the middle of the cube, each part -1, 0 or 1: one that is not 0
    /// is a side, two are an edge and three a corner. `(1, -1, 1)` is the corner above the right end of the
    /// front. `None` for the middle and for other numbers.
    #[must_use]
    pub const fn new(x: i8, y: i8, z: i8) -> Option<Self> {
        let is_way = x.unsigned_abs() <= 1 && y.unsigned_abs() <= 1 && z.unsigned_abs() <= 1;
        if is_way && (x != 0 || y != 0 || z != 0) {
            Some(Self([x, y, z]))
        } else {
            None
        }
    }

    /// The way from the middle of the cube, as [`Self::new`] takes it.
    #[doc(hidden)]
    pub const fn way(self) -> Direction {
        self.0
    }
}

/// An arrow beside the view cube while the view is straight at a side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CubeArrow {
    /// Shows the side that lies above the one in view, a quarter turn away.
    Up,
    /// The one below.
    Down,
    /// The one to the left.
    Left,
    /// The one to the right.
    Right,
    /// Turns the picture a quarter counter-clockwise.
    CounterClockwise,
    /// Turns the picture a quarter clockwise.
    Clockwise,
}

impl CubeArrow {
    /// All of them.
    pub const ALL: [Self; 6] = [
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::CounterClockwise,
        Self::Clockwise,
    ];
}

/// The way along an axis that is nearest to a direction.
fn nearest(way: [f32; 3]) -> Direction {
    let most = way.iter().fold(0.0, |most: f32, v| most.max(v.abs()));
    let mut found = false;
    way.map(|v| {
        if found || v.abs() < most {
            return 0;
        }
        found = true;
        if v < 0.0 { -1 } else { 1 }
    })
}

/// How a camera is turned, without where it looks and from how far.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Angles {
    pub yaw: f32,
    pub pitch: f32,
    pub roll: f32,
}

#[doc(hidden)]
impl Angles {
    pub const fn of(camera: &OrbitCamera) -> Self {
        Self {
            yaw: camera.yaw,
            pitch: camera.pitch,
            roll: camera.roll,
        }
    }

    pub const fn put(self, camera: &mut OrbitCamera) {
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
    #[must_use]
    pub fn toward(self, to: Self, part: f32) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_the_full_width_inside_a_portrait_viewport() {
        let mut cam = OrbitCamera::default();
        cam.preset(ViewPreset::Top);
        let aspect = 0.25;
        cam.fit_aspect(([-50.0, -10.0, -1.0], [50.0, 10.0, 1.0]), aspect);
        let m = cam.view_proj(aspect, 0.1, 2000.0);
        let x = 50.0 * m[0] + m[12];
        let w = 50.0 * m[3] + m[15];
        assert!(x > 0.7 * w && x < w);
    }

    #[test]
    fn top_view_projects_x_right_y_up() {
        let mut cam = OrbitCamera::default();
        cam.preset(ViewPreset::Top);
        cam.target = [0.0; 3];
        cam.distance = 50.0;
        let m = cam.view_proj(1.0, 0.1, 500.0);
        let proj = |p: [f32; 3]| {
            let x = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12];
            let y = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13];
            let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
            [x / w, y / w]
        };
        let o = proj([0.0, 0.0, 0.0]);
        assert!(proj([10.0, 0.0, 0.0])[0] > o[0] + 0.01);
        assert!(proj([0.0, 10.0, 0.0])[1] > o[1] + 0.01);
    }

    /// Where a scene point lands in normalised device coordinates.
    fn seen(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
        let at = |r: usize| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
        [0, 1, 2].map(|r| at(r) / at(3))
    }

    #[test]
    fn a_parallel_view_keeps_sizes_at_any_depth() {
        let perspective = OrbitCamera {
            target: [3.0, -2.0, 1.0],
            distance: 40.0,
            ..Default::default()
        };
        let parallel = OrbitCamera {
            projection: Projection::Parallel,
            ..perspective
        };
        let (aspect, size) = (1.6, 30.0);
        let matrix = |c: &OrbitCamera| {
            let (near, far) = c.depths(size);
            c.view_proj(aspect, near, far)
        };
        let (_, f, r, _) = parallel.basis();
        let point = |across: f32, along: f32| {
            [0, 1, 2].map(|i| parallel.target[i] + r[i] * across + f[i] * along)
        };
        let width = |c: &OrbitCamera, along: f32| {
            seen(&matrix(c), point(5.0, along))[0] - seen(&matrix(c), point(-5.0, along))[0]
        };
        assert!(width(&perspective, -10.0) > 1.2 * width(&perspective, 10.0));
        for along in [-20.0, 0.0, 20.0] {
            // The size at the target is the perspective one, so switching does not zoom.
            assert!((width(&parallel, along) - width(&perspective, 0.0)).abs() < 1e-5);
        }
        // Nearer points win the depth test, and nothing is cut off when zoomed in.
        let close = OrbitCamera {
            distance: 0.5,
            ..parallel
        };
        for c in [parallel, close] {
            let z = [-25.0, 0.0, 25.0].map(|a| seen(&matrix(&c), point(0.0, a))[2]);
            assert!(
                -1.0 < z[0] && z[0] < z[1] && z[1] < z[2] && z[2] < 1.0,
                "{z:?}"
            );
        }
    }

    #[test]
    fn a_parallel_ray_goes_through_what_is_seen_there() {
        for distance in [0.5, 60.0] {
            let c = OrbitCamera {
                target: [3.0, -2.0, 1.0],
                distance,
                projection: Projection::Parallel,
                ..Default::default()
            };
            let (near, far) = c.depths(30.0);
            let m = c.view_proj(1.6, near, far);
            for ndc in [[0.0, 0.0], [0.7, -0.4], [-0.9, 0.8]] {
                let (o, d) = c.ray(ndc, 1.6);
                let p = [0, 1, 2].map(|i| o[i] + d[i] * PARALLEL_BACK);
                let q = seen(&m, p);
                assert!(
                    (q[0] - ndc[0]).abs() < 2e-3 && (q[1] - ndc[1]).abs() < 2e-3,
                    "{q:?}"
                );
            }
            // Even zoomed in past a box, a click still finds it.
            let (o, d) = c.ray([0.0, 0.0], 1.6);
            assert!(ray_box(o, d, &([0.0, -5.0, -2.0], [6.0, 1.0, 4.0])).is_some());
        }
    }

    #[test]
    fn a_ray_on_either_face_of_the_box_accepts_both_signs_of_zero() {
        let bounds = ([-1.0; 3], [1.0; 3]);
        for zero in [0.0, -0.0] {
            let at = |x| ray_box([x, 0.0, 5.0], [zero, 0.0, -2.0], &bounds);
            for side in [-1.0, 1.0] {
                assert_eq!(at(side), Some((2.0, 3.0)));
                assert_eq!(at(side * 1.01), None);
            }
        }
    }

    #[test]
    fn ray_hits_box_in_front() {
        let mut cam = OrbitCamera::default();
        cam.preset(ViewPreset::Top);
        cam.distance = 50.0;
        let (o, d) = cam.ray([0.0, 0.0], 1.0);
        assert!(ray_box(o, d, &([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0])).is_some());
        assert!(ray_box(o, d, &([5.0, 5.0, -1.0], [6.0, 6.0, 1.0])).is_none());
    }

    /// PV-V3D-3.9
    #[test]
    fn four_arrows_the_same_way_come_back_and_a_side_is_upright_again() {
        for arrow in CubeArrow::ALL {
            let mut camera = OrbitCamera::default();
            camera.look_from(CubePlace::FRONT);
            let before = camera.basis();
            for _ in 0..4 {
                camera.turn_quarter(arrow);
            }
            assert!(dot(camera.basis().3, before.3) > 0.9999, "{arrow:?}");
            assert!(dot(camera.basis().1, before.1) > 0.9999, "{arrow:?}");
            camera.turn_quarter(CubeArrow::Clockwise);
            assert_eq!(camera.roll.abs(), 90.0);
            camera.look_from(CubePlace::FRONT);
            assert_eq!(camera.roll, 0.0);
        }
    }

    /// PV-V3D-3.9
    #[test]
    fn a_drag_takes_what_is_in_front_along_also_when_the_picture_is_turned() {
        for roll in [0.0, 90.0, 180.0, -90.0] {
            for drag in [[10.0, 0.0], [0.0, 10.0]] {
                let mut camera = OrbitCamera::default();
                camera.look_from(CubePlace::RIGHT);
                camera.roll = roll;
                let front = camera.basis().1.map(|v| -v);
                camera.orbit(drag);
                let (_, _, right, up) = camera.basis();
                let moved = [dot(front, right), -dot(front, up)];
                let along = (moved[0] * drag[0] + moved[1] * drag[1]) / 10.0;
                let length = moved[0].hypot(moved[1]);
                assert!(along / length > 0.999, "{roll} {moved:?}");
            }
        }
    }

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
            camera.look_from(CubePlace(place));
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
        to.look_from(CubePlace([-1, 1, 1]));
        let from = Angles::of(&OrbitCamera::default());
        let half = from.toward(Angles::of(&to), 0.5);
        assert_eq!(half.roll, 0.0);
    }
}
