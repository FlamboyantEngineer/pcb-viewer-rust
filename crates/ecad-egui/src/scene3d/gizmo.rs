//! The handles that move and turn an instance: three arrows and three arcs around its pivot.

use ecad_field::geometry::{V3, add, dot, scaled};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke};

use super::hold::{Hold, Lens, Spot};
use super::instance::corners;
use super::{Axis, Handle, Projection, Scene3dView};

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
/// Points between the corners an arc is drawn with.
const PIECES: u32 = 24;

const DARK: Color32 = Color32::from_black_alpha(170);
const HOT: Color32 = Color32::from_rgb(0xff, 0xe0, 0x4d);

impl Axis {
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

/// The handles as they are in a frame.
#[derive(Debug, Clone)]
pub(super) struct Gizmo {
    pivot: V3,
    /// Millimetres that an arrow is long.
    reach: f64,
    /// The arrow that points farthest away from the eye first.
    order: [Axis; 3],
    /// Where each arrow begins and ends on the screen.
    arrows: [[Pos2; 2]; 3],
    arcs: [Vec<Pos2>; 3],
}

/// A point of the screen as numbers.
pub(super) fn spot(at: Pos2) -> Spot {
    [f64::from(at.x), f64::from(at.y)]
}

pub(super) fn pos([x, y]: Spot) -> Pos2 {
    Pos2::new(x as f32, y as f32)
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
        for axis in self.order {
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
    /// The camera as the handles need it, for a view that lies in `rect`.
    pub(super) fn lens(&self, rect: Rect) -> Lens {
        let (eye, ahead, right, up) = self.camera.basis();
        let [eye, ahead, right, up] = [eye, ahead, right, up].map(|v| v.map(f64::from));
        let half = (f64::from(self.camera.fov).to_radians() / 2.0).tan();
        Lens {
            eye,
            ahead,
            right,
            up,
            middle: spot(rect.center()),
            focus: f64::from(rect.height()) / 2.0 / half,
            depth: match self.camera.projection {
                Projection::Parallel => Some(f64::from(self.camera.distance)),
                Projection::Perspective => None,
            },
        }
    }

    /// Millimetres that a point of the screen covers at a place, and the direction in which it is
    /// seen. `None` behind the eye.
    pub(super) fn grain_at(&self, rect: Rect, p: V3) -> Option<(f64, V3)> {
        let lens = self.lens(rect);
        Some((lens.grain(p)?, lens.sight(p)))
    }

    /// The handles around a point of the scene, always of the same size on the screen.
    pub(super) fn gizmo(&self, rect: Rect, pivot: V3) -> Option<Gizmo> {
        let lens = self.lens(rect);
        let (grain, sight) = (lens.grain(pivot)?, lens.sight(pivot));
        let size = ARROW.min(rect.size().min_elem() * SHARE);
        let reach = grain * f64::from(size);
        let seen = |p: V3| lens.seen(p).map(pos);
        let mut arrows = [[Pos2::ZERO; 2]; 3];
        let mut arcs: [Vec<Pos2>; 3] = Default::default();
        for axis in Axis::ALL {
            let way = axis.direction();
            // One that points at the eye is only its tip, over the pivot.
            let on = |part: f64| seen(add(pivot, scaled(way, reach * part)));
            arrows[axis.index()] = [on(FOOT)?, on(1.0)?];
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
        let mut order = Axis::ALL;
        let depth = |axis: &Axis| dot(axis.direction(), sight);
        order.sort_by(|a, b| depth(b).total_cmp(&depth(a)));
        Some(Gizmo {
            pivot,
            reach,
            order,
            arrows,
            arcs,
        })
    }

    /// Takes hold of a handle at a point of the screen.
    pub(super) fn hold(lens: &Lens, gizmo: &Gizmo, handle: Handle, at: Pos2) -> Option<Hold> {
        let (pivot, at) = (gizmo.pivot, spot(at));
        match handle {
            Handle::Move(axis) => Hold::along(lens, pivot, axis.direction(), at),
            Handle::Turn(axis) => {
                // The middle of the arc, which is in the quarter nearest to the eye.
                let sight = lens.sight(pivot);
                let near =
                    |v: V3| scaled(v, -dot(v, sight).signum() * std::f64::consts::FRAC_1_SQRT_2);
                let [u, v] = axis.others().map(near);
                let on = add(pivot, scaled(add(u, v), gizmo.reach * ARC));
                Hold::around(lens, pivot, axis.direction(), on, at)
            }
        }
    }
}

/// The corners of a box that a transform placed, and the lines between them.
pub(super) fn box_lines(corner: impl Fn(V3) -> V3, low: V3, high: V3) -> Vec<[V3; 2]> {
    let at = corners(low, high).map(corner);
    let mut lines = Vec::with_capacity(12);
    for i in 0..8_usize {
        for k in 0..3 {
            if i >> k & 1 == 0 {
                lines.push([at[i], at[i | 1 << k]]);
            }
        }
    }
    lines
}
