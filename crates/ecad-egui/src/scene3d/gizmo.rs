//! The handles that move and turn an instance: three arrows and three arcs around its pivot.

use ecad_field::geometry::{V3, add, dot, length, scaled, sub};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2, vec2};

use super::handle::{END_ON, nearest};
use super::{Projection, Scene3dView};

/// How long an arrow is on the screen when it is seen from the side, in points.
const ARROW: f32 = 92.0;
/// The part of the smaller side of the view that an arrow takes at most.
const SHARE: f32 = 0.32;
/// Where the arrows begin and where the arcs run, as parts of the length of an arrow.
const FOOT: f64 = 0.16;
const ARC: f64 = 0.70;
/// The arcs stop this many degrees before the arrows on their sides.
const TRIM: f64 = 12.0;
/// How far from a tip, an arc and a shaft the pointer still takes them, in points.
const TIP_TOUCH: f32 = 12.0;
const ARC_TOUCH: f32 = 8.0;
const SHAFT_TOUCH: f32 = 7.0;
/// Below this cosine between the axis and the line of sight an arc is seen from its edge.
const EDGE_ON: f64 = 0.17;
/// Points between the corners an arc is drawn with.
const PIECES: u32 = 24;

const DARK: Color32 = Color32::from_black_alpha(170);
const HOT: Color32 = Color32::from_rgb(0xff, 0xe0, 0x4d);

/// An axis of the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// To the right on a board seen from the top.
    X,
    /// Up on a board seen from the top.
    Y,
    /// Out of the top of a board.
    Z,
}

impl Axis {
    /// All three.
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    /// Its place in a list of three numbers.
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    /// Its name.
    #[must_use]
    pub fn label(self) -> &'static str {
        ["X", "Y", "Z"][self.index()]
    }

    /// Its direction in the scene.
    #[must_use]
    pub fn direction(self) -> V3 {
        let mut v = [0.0; 3];
        v[self.index()] = 1.0;
        v
    }

    /// The other two, in the order in which a turn goes from one to the other.
    fn others(self) -> [V3; 2] {
        [1, 2].map(|k| Self::ALL[(self.index() + k) % 3].direction())
    }

    fn color(self) -> Color32 {
        match self {
            Self::X => Color32::from_rgb(0xf2, 0x5c, 0x5c),
            Self::Y => Color32::from_rgb(0x6c, 0xd0, 0x5e),
            Self::Z => Color32::from_rgb(0x5b, 0x9d, 0xff),
        }
    }
}

/// One of the six handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Handle {
    /// The arrow that moves along an axis.
    Move(Axis),
    /// The arc that turns about an axis.
    Turn(Axis),
}

impl Handle {
    /// All six.
    pub const ALL: [Self; 6] = [
        Self::Move(Axis::X),
        Self::Move(Axis::Y),
        Self::Move(Axis::Z),
        Self::Turn(Axis::X),
        Self::Turn(Axis::Y),
        Self::Turn(Axis::Z),
    ];

    /// What it changes: `X` to `Z`, or `Rx` to `Rz`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Move(axis) => axis.label(),
            Self::Turn(axis) => ["Rx", "Ry", "Rz"][axis.index()],
        }
    }
}

/// The handles as they are in a frame.
#[derive(Debug, Clone)]
pub(super) struct Gizmo {
    pivot: V3,
    /// Millimetres that an arrow is long.
    reach: f64,
    /// Where each arrow begins and ends on the screen.
    arrows: [[Pos2; 2]; 3],
    arcs: [Vec<Pos2>; 3],
}

/// How the pointer moves what it holds. It is chosen when the drag begins and stays, so that nothing
/// jumps when the pointer leaves the place where one way works well.
#[derive(Debug, Clone, Copy)]
pub(super) enum Hold {
    /// Along the axis, by the place where the pointer is over it.
    Axis { start: f64 },
    /// By the angle of the pointer around the axis: at the start, now, and whole turns between.
    Around { start: f64, last: f64, turns: f64 },
    /// By the way of the pointer on the screen, where the axis or the arc has none.
    Screen { from: Pos2, way: Vec2, scale: f64 },
}

fn off_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    p.distance(along_segment(p, a, b).0)
}

/// The point of a line on the screen nearest to `p`, and which part of the way along it that is.
pub(super) fn along_segment(p: Pos2, a: Pos2, b: Pos2) -> (Pos2, f32) {
    let way = b - a;
    let t = if way.length_sq() > 0.0 {
        ((p - a).dot(way) / way.length_sq()).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + way * t, t)
}

fn off_line(p: Pos2, line: &[Pos2]) -> f32 {
    let pieces = line.windows(2).map(|s| off_segment(p, s[0], s[1]));
    pieces.fold(f32::INFINITY, f32::min)
}

impl Gizmo {
    /// The handle at a point of the screen. A tip comes before an arc and an arc before a shaft, which
    /// lie over each other when an axis points at the eye.
    pub fn at(&self, p: Pos2) -> Option<Handle> {
        let nearest = |reach: f32, off: &dyn Fn(usize) -> f32| {
            let all = Axis::ALL.into_iter().map(|a| (a, off(a.index())));
            all.filter(|(_, d)| *d <= reach)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(axis, _)| axis)
        };
        let tip = nearest(TIP_TOUCH, &|i| p.distance(self.arrows[i][1]));
        tip.map(Handle::Move)
            .or_else(|| nearest(ARC_TOUCH, &|i| off_line(p, &self.arcs[i])).map(Handle::Turn))
            .or_else(|| {
                let shaft = |i: usize| off_segment(p, self.arrows[i][0], self.arrows[i][1]);
                nearest(SHAFT_TOUCH, &shaft).map(Handle::Move)
            })
    }

    /// A point of the screen at which a handle is taken hold of.
    pub fn place(&self, handle: Handle) -> Option<Pos2> {
        let on = match handle {
            Handle::Move(axis) => vec![self.arrows[axis.index()][1]],
            Handle::Turn(axis) => {
                // The middle, or beside it where another handle lies over that.
                let arc = &self.arcs[axis.index()];
                let mut on = arc.clone();
                let middle = arc.get(arc.len() / 2).copied().unwrap_or_default();
                on.sort_by(|a, b| a.distance(middle).total_cmp(&b.distance(middle)));
                on
            }
        };
        on.into_iter().find(|p| self.at(*p) == Some(handle))
    }

    pub fn paint(&self, painter: &Painter, hot: Option<Handle>) {
        let ink = |handle: Handle, axis: Axis| {
            if hot == Some(handle) {
                (HOT, 3.5)
            } else {
                (axis.color(), 2.0)
            }
        };
        for axis in Axis::ALL {
            let (color, width) = ink(Handle::Turn(axis), axis);
            let arc = &self.arcs[axis.index()];
            painter.line(arc.clone(), Stroke::new(width + 2.0, DARK));
            painter.line(arc.clone(), Stroke::new(width, color));
        }
        for axis in Axis::ALL {
            let (color, width) = ink(Handle::Move(axis), axis);
            let [foot, tip] = self.arrows[axis.index()];
            painter.line_segment([foot, tip], Stroke::new(width + 2.0, DARK));
            painter.line_segment([foot, tip], Stroke::new(width, color));
            painter.circle(tip, 9.0, color, Stroke::new(1.5, DARK));
            painter.text(
                tip,
                Align2::CENTER_CENTER,
                axis.label(),
                FontId::proportional(11.0),
                Color32::BLACK,
            );
        }
    }
}

impl Scene3dView {
    /// Millimetres that a point of the screen covers at a place, and the direction in which it is
    /// seen. `None` behind the eye.
    pub(super) fn grain_at(&self, rect: Rect, p: V3) -> Option<(f64, V3)> {
        let (eye, forward, _, _) = self.camera.basis();
        let forward = forward.map(f64::from);
        let to = sub(p, eye.map(f64::from));
        let (depth, sight) = match self.camera.projection {
            Projection::Parallel => (f64::from(self.camera.distance), forward),
            Projection::Perspective => (dot(to, forward), scaled(to, 1.0 / length(to).max(1e-9))),
        };
        let half = (f64::from(self.camera.fov).to_radians() / 2.0).tan();
        (depth > 1e-6).then(|| (depth * half * 2.0 / f64::from(rect.height()), sight))
    }

    /// The handles around a point of the scene, always of the same size on the screen.
    pub(super) fn gizmo(&self, rect: Rect, pivot: V3) -> Option<Gizmo> {
        let (grain, sight) = self.grain_at(rect, pivot)?;
        let size = ARROW.min(rect.size().min_elem() * SHARE);
        let reach = grain * f64::from(size);
        let seen = |p: V3| self.project(p.map(|v| v as f32));
        let middle = seen(pivot)?;
        let mut arrows = [[middle; 2]; 3];
        let mut arcs: [Vec<Pos2>; 3] = Default::default();
        for axis in Axis::ALL {
            let way = axis.direction();
            let slant = dot(way, sight);
            arrows[axis.index()] = if 1.0 - slant * slant < END_ON {
                // It points at the eye, so it is drawn beside the others.
                let aside = vec2(-0.6, 0.6) * size;
                [middle + aside * FOOT as f32, middle + aside]
            } else {
                let on = |part: f64| seen(add(pivot, scaled(way, reach * part)));
                [on(FOOT)?, on(1.0)?]
            };
            let [u, v] = axis.others();
            // In the quarter nearest to the eye. There the three arcs lie side by side, and elsewhere over
            // each other.
            let first = match (dot(u, sight) <= 0.0, dot(v, sight) <= 0.0) {
                (true, true) => 0.0,
                (false, true) => 90.0,
                (false, false) => 180.0,
                (true, false) => 270.0,
            };
            let corner = |i: u32| {
                let part = f64::from(i) / f64::from(PIECES);
                let angle = (first + TRIM + (90.0 - 2.0 * TRIM) * part).to_radians();
                let out = add(scaled(u, angle.cos()), scaled(v, angle.sin()));
                seen(add(pivot, scaled(out, reach * ARC)))
            };
            arcs[axis.index()] = (0..=PIECES).map(corner).collect::<Option<_>>()?;
        }
        Some(Gizmo {
            pivot,
            reach,
            arrows,
            arcs,
        })
    }

    fn double_ray(&self, rect: Rect, at: Pos2) -> (V3, V3) {
        let (o, d) = self.ray_at(rect, at);
        (o.map(f64::from), d.map(f64::from))
    }

    /// The angle in radians of the point around an axis that a ray goes through.
    fn angle_around(pivot: V3, axis: Axis, (o, d): (V3, V3)) -> Option<f64> {
        let n = axis.direction();
        let distance = dot(sub(pivot, o), n) / dot(d, n);
        let out = sub(add(o, scaled(d, distance)), pivot);
        let [u, v] = axis.others();
        (distance.is_finite() && distance > 0.0).then(|| dot(out, v).atan2(dot(out, u)))
    }

    /// Takes hold of a handle at a point of the screen.
    pub(super) fn hold(&self, rect: Rect, gizmo: &Gizmo, handle: Handle, at: Pos2) -> Hold {
        let ray = self.double_ray(rect, at);
        let sight = self.grain_at(rect, gizmo.pivot);
        let (grain, sight) = sight.unwrap_or((1.0, ray.1));
        match handle {
            Handle::Move(axis) => {
                let way = axis.direction();
                match nearest(gizmo.pivot, way, ray.0, ray.1) {
                    Some((start, _)) if 1.0 - dot(way, sight).powi(2) >= END_ON => {
                        Hold::Axis { start }
                    }
                    // Up on the screen is toward the eye.
                    _ => Hold::Screen {
                        from: at,
                        way: vec2(0.0, -1.0),
                        scale: -grain * dot(way, sight).signum(),
                    },
                }
            }
            Handle::Turn(axis) => {
                let start = Self::angle_around(gizmo.pivot, axis, ray);
                if let Some(start) = start
                    && dot(axis.direction(), sight).abs() > EDGE_ON
                {
                    return Hold::Around {
                        start,
                        last: start,
                        turns: 0.0,
                    };
                }
                // Along the arc at the place that was taken hold of.
                let arc = &gizmo.arcs[axis.index()];
                let near = arc.windows(2).min_by(|a, b| {
                    let off = |s: &[Pos2]| off_segment(at, s[0], s[1]);
                    off(a).total_cmp(&off(b))
                });
                let way = near.map_or(Vec2::ZERO, |s| s[1] - s[0]);
                let way = if way.length() > 1e-3 {
                    way.normalized()
                } else {
                    vec2(1.0, 0.0)
                };
                Hold::Screen {
                    from: at,
                    way,
                    scale: (grain / (gizmo.reach * ARC)).to_degrees(),
                }
            }
        }
    }

    /// How far the pointer has moved or turned what it holds since it took hold of it, in millimetres
    /// or degrees. `None` where the pointer says nothing, such as past the horizon.
    pub(super) fn held(
        &self,
        rect: Rect,
        pivot: V3,
        handle: Handle,
        hold: &mut Hold,
        at: Pos2,
    ) -> Option<f64> {
        let ray = self.double_ray(rect, at);
        let travel = match (handle, hold) {
            (_, Hold::Screen { from, way, scale }) => f64::from((at - *from).dot(*way)) * *scale,
            (Handle::Move(axis), Hold::Axis { start }) => {
                let (along, away) = nearest(pivot, axis.direction(), ray.0, ray.1)?;
                if away <= 0.0 {
                    return None;
                }
                along - *start
            }
            (Handle::Turn(axis), Hold::Around { start, last, turns }) => {
                use std::f64::consts::{PI, TAU};
                let now = Self::angle_around(pivot, axis, ray)?;
                if now - *last > PI {
                    *turns -= 1.0;
                } else if now - *last < -PI {
                    *turns += 1.0;
                }
                *last = now;
                (now - *start + *turns * TAU).to_degrees()
            }
            (Handle::Move(_), Hold::Around { .. }) | (Handle::Turn(_), Hold::Axis { .. }) => {
                return None;
            }
        };
        travel.is_finite().then_some(travel)
    }
}

/// The corners of a box that a transform placed, and the lines between them.
pub(super) fn box_lines(corner: impl Fn(V3) -> V3, low: V3, high: V3) -> Vec<[V3; 2]> {
    let at = |i: usize| {
        corner(std::array::from_fn(|k| {
            if i >> k & 1 == 0 { low[k] } else { high[k] }
        }))
    };
    let mut lines = Vec::with_capacity(12);
    for i in 0..8_usize {
        for k in 0..3 {
            if i >> k & 1 == 0 {
                lines.push([at(i), at(i | 1 << k)]);
            }
        }
    }
    lines
}
