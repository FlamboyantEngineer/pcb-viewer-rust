//! Surfaces: what the faces lie on, with the parameters and normals that STEP gives them.

use std::f64::consts::TAU;

use super::curve::{Curve, SAME_MM};
use super::spline::{SplineSurface, plain};
use super::{Vec3, distance};
use crate::math::{add, cross, dot, length, normalize, scaled, sub};
use crate::step::source::Frame;

/// Two parameters of a surface.
pub(super) type Uv = [f64; 2];

#[derive(Debug, Clone)]
pub(super) enum Surface {
    Plane(Frame),
    Cylinder {
        frame: Frame,
        radius: f64,
    },
    /// Its radius at the origin grows along the axis.
    Cone {
        frame: Frame,
        radius: f64,
        half_angle: f64,
    },
    Sphere {
        frame: Frame,
        radius: f64,
    },
    Torus {
        frame: Frame,
        major: f64,
        minor: f64,
    },
    /// A curve turned about an axis; the first parameter is the angle.
    Revolved {
        frame: Frame,
        curve: Curve,
    },
    Spline(Box<SplineSurface>),
}

/// A surface, and whether its normal is opposite to the one that the loops of the file go by.
#[derive(Debug, Clone)]
pub(super) struct Oriented {
    pub surface: Surface,
    pub is_opposed: bool,
}

/// A frame with any reference direction.
pub(super) fn frame(origin: Vec3, axis: Vec3) -> Frame {
    let axis = normalize(axis);
    let least = (0..3).min_by(|a, b| axis[*a].abs().total_cmp(&axis[*b].abs()));
    let mut aside = [0.0; 3];
    aside[least.unwrap_or(0)] = 1.0;
    let reference = normalize(cross(aside, axis));
    Frame {
        origin,
        axis,
        reference,
    }
}

/// `p` along the reference direction, the one at right angles to it, and the axis.
fn local(f: &Frame, p: Vec3) -> Vec3 {
    let d = sub(p, f.origin);
    [
        dot(d, f.reference),
        dot(d, cross(f.axis, f.reference)),
        dot(d, f.axis),
    ]
}

fn global(f: &Frame, [x, y, z]: Vec3) -> Vec3 {
    let side = cross(f.axis, f.reference);
    std::array::from_fn(|k| f.origin[k] + x * f.reference[k] + y * side[k] + z * f.axis[k])
}

/// The distance from the axis and the height above the origin.
fn profile(f: &Frame, p: Vec3) -> [f64; 2] {
    let [x, y, z] = local(f, p);
    [x.hypot(y), z]
}

/// Turns `p` about the axis of a frame.
pub(super) fn turned(f: &Frame, p: Vec3, angle: f64) -> Vec3 {
    let [x, y, z] = local(f, p);
    let (s, c) = angle.sin_cos();
    global(f, [x * c - y * s, x * s + y * c, z])
}

impl Oriented {
    /// `normal` is the one that the file means, at the point `at` of the surface.
    pub(super) fn new(surface: Surface, at: Vec3, normal: Vec3) -> Self {
        let own = surface.normal(Finder::new(&surface).find(at, None));
        Self {
            is_opposed: dot(own, normal) < 0.0,
            surface,
        }
    }

    /// A spline surface as the plane, cylinder or cone that it is, if it is one.
    pub(super) fn of_spline(spline: SplineSurface) -> Self {
        let found = plane(&spline).or_else(|| ruled_round(&spline));
        let Some(surface) = found else {
            return Self {
                surface: Surface::Spline(Box::new(spline)),
                is_opposed: false,
            };
        };
        let (at, normal) = spline.somewhere();
        Self::new(surface, at, normal)
    }

    /// The surface that `curve` makes when it turns about the axis of `frame` to the left. The
    /// normal in the file is that of the curve's direction, then the angle.
    pub(super) fn revolved(curve: &Curve, frame: Frame) -> Self {
        let surface = round(curve, &frame).unwrap_or_else(|| Surface::Revolved {
            frame,
            curve: curve.clone(),
        });
        let (from, to) = curve.range();
        // Not in the middle, which can be on the axis.
        let t = from + 0.37 * (to - from);
        let at = curve.at(t);
        let around = cross(frame.axis, sub(at, frame.origin));
        Self::new(surface, at, cross(curve.slope(t), around))
    }
}

impl SplineSurface {
    /// A point with a normal.
    fn somewhere(&self) -> (Vec3, Vec3) {
        let (u, v) = (self.u.range(), self.v.range());
        let mut best = ([0.0; 3], [0.0; 3]);
        for [a, b] in [[0.5, 0.5], [0.3, 0.6], [0.7, 0.2]] {
            let [at, du, dv] = self.evaluate(u.0 + a * (u.1 - u.0), v.0 + b * (v.1 - v.0));
            let normal = cross(du, dv);
            if length(normal) > length(best.1) {
                best = (at, normal);
            }
        }
        best
    }

    /// Points all over the surface.
    fn spread(&self) -> impl Iterator<Item = Vec3> {
        let (u, v) = (self.u.range(), self.v.range());
        let at = move |i: u32, (from, to): (f64, f64)| from + (to - from) * f64::from(i) / 12.0;
        (0..=12).flat_map(move |i| (0..=12).map(move |j| self.evaluate(at(i, u), at(j, v))[0]))
    }
}

/// The plane that all control points are in.
fn plane(s: &SplineSurface) -> Option<Surface> {
    let points = || s.rows.iter().flatten().map(|p| plain(*p));
    let origin = points().next()?;
    let far = points().max_by(|a, b| distance(*a, origin).total_cmp(&distance(*b, origin)))?;
    let along = sub(far, origin);
    let normals = points().map(|p| cross(along, sub(p, origin)));
    let normal = normals.max_by(|a, b| length(*a).total_cmp(&length(*b)))?;
    if length(normal) <= SAME_MM * length(along) {
        return None;
    }
    let normal = normalize(normal);
    if points().any(|p| dot(sub(p, origin), normal).abs() > SAME_MM) {
        return None;
    }
    let (_, own) = s.somewhere();
    let is_opposed = dot(own, normal) < 0.0;
    let frame = Frame {
        origin,
        axis: normal.map(|v| if is_opposed { -v } else { v }),
        reference: normalize(along),
    };
    Some(Surface::Plane(frame))
}

/// The cylinder or cone between two circles that straight lines join.
fn ruled_round(s: &SplineSurface) -> Option<Surface> {
    let edges = if s.v.degree == 1 && s.rows.iter().all(|r| r.len() == 2) {
        [s.row_edge(false), s.row_edge(true)]
    } else if s.u.degree == 1 && s.rows.len() == 2 {
        [s.column_edge(false), s.column_edge(true)]
    } else {
        return None;
    };
    // A circle as its axis, centre and radius; the tip of a cone has no axis.
    let circle = |edge: &super::spline::Spline| {
        let points: Vec<Vec3> = edge.points.iter().map(|p| plain(*p)).collect();
        let first = *points.first()?;
        if points.iter().all(|p| distance(*p, first) <= SAME_MM) {
            return Some((None, first, 0.0));
        }
        match Curve::Spline(edge.clone()).simplified().as_slice() {
            [Curve::Arc(arc)] => Some((Some(arc.axis()), arc.center, arc.radius()?)),
            _ => None,
        }
    };
    let [a, b] = &edges;
    let (a, b) = (circle(a)?, circle(b)?);
    let (low, high) = if a.2 <= b.2 { (a, b) } else { (b, a) };
    let rise = sub(high.1, low.1);
    if length(rise) <= SAME_MM {
        return None;
    }
    let made = cone(frame(high.1, rise), high.2, high.2 - low.2, length(rise));
    s.spread().all(|p| made.away(p) <= SAME_MM).then_some(made)
}

/// The cone whose radius at the origin of `frame` has grown by `growth` over the last `height`, or a
/// cylinder.
fn cone(frame: Frame, radius: f64, growth: f64, height: f64) -> Surface {
    if growth <= SAME_MM {
        return Surface::Cylinder { frame, radius };
    }
    Surface::Cone {
        frame,
        radius,
        half_angle: (growth / height).atan(),
    }
}

/// The surface of revolution of a line or circle as the simpler one that it is.
fn round(curve: &Curve, f: &Frame) -> Option<Surface> {
    let made = match curve {
        Curve::Line([a, b]) => {
            let ([ra, za], [rb, zb]) = (profile(f, *a), profile(f, *b));
            let on_axis = |z: f64| add(f.origin, scaled(f.axis, z));
            if (za - zb).abs() <= SAME_MM {
                Surface::Plane(Frame {
                    origin: on_axis(za),
                    ..*f
                })
            } else {
                let ((low, bottom), (high, top)) = if ra <= rb {
                    ((ra, za), (rb, zb))
                } else {
                    ((rb, zb), (ra, za))
                };
                let up = scaled(f.axis, (top - bottom).signum());
                let frame = Frame {
                    origin: on_axis(top),
                    axis: up,
                    reference: f.reference,
                };
                cone(frame, high, high - low, (top - bottom).abs())
            }
        }
        Curve::Arc(arc) => {
            let minor = arc.radius()?;
            let [major, z] = profile(f, arc.center);
            let frame = Frame {
                origin: add(f.origin, scaled(f.axis, z)),
                ..*f
            };
            if major <= SAME_MM {
                Surface::Sphere {
                    frame,
                    radius: minor,
                }
            } else if major > minor {
                Surface::Torus {
                    frame,
                    major,
                    minor,
                }
            } else {
                // Such a torus crosses itself.
                return None;
            }
        }
        Curve::Spline(_) => return None,
    };
    // A line askew to the axis, or a circle beside its plane, makes another surface.
    let steps = curve.steps();
    (steps.iter().all(|t| made.away(curve.at(*t)) <= SAME_MM)).then_some(made)
}

impl Surface {
    /// How far a point is from it. Of a swept or spline surface that is not known here.
    fn away(&self, p: Vec3) -> f64 {
        match self {
            Self::Plane(f) => local(f, p)[2].abs(),
            Self::Cylinder { frame, radius } => (profile(frame, p)[0] - radius).abs(),
            Self::Cone {
                frame,
                radius,
                half_angle,
            } => {
                let [r, z] = profile(frame, p);
                ((r - radius) * half_angle.cos() - z * half_angle.sin()).abs()
            }
            Self::Sphere { frame, radius } => (distance(p, frame.origin) - radius).abs(),
            Self::Torus {
                frame,
                major,
                minor,
            } => {
                let [r, z] = profile(frame, p);
                ((r - major).hypot(z) - minor).abs()
            }
            Self::Revolved { .. } | Self::Spline(_) => f64::INFINITY,
        }
    }

    /// After how much each parameter comes back to the same point.
    pub(super) fn periods(&self) -> [Option<f64>; 2] {
        let closed = |same: bool, (from, to): (f64, f64)| same.then_some(to - from);
        match self {
            Self::Plane(_) => [None, None],
            Self::Cylinder { .. } | Self::Cone { .. } | Self::Sphere { .. } => [Some(TAU), None],
            Self::Torus { .. } => [Some(TAU), Some(TAU)],
            Self::Revolved { curve, .. } => {
                let [a, b] = curve.ends();
                [Some(TAU), closed(distance(a, b) <= SAME_MM, curve.range())]
            }
            Self::Spline(s) => {
                let same = |a: super::spline::Spline, b: super::spline::Spline| {
                    let pairs = || {
                        a.points
                            .iter()
                            .zip(&b.points)
                            .map(|(a, b)| (plain(*a), plain(*b)))
                    };
                    let size = |of: &[super::spline::Weighted]| {
                        of.first().map_or(0.0, |f| {
                            of.iter()
                                .map(|p| distance(plain(*p), plain(*f)))
                                .fold(0.0, f64::max)
                        })
                    };
                    // Two ends that are one point are poles and not a seam.
                    size(&a.points) > SAME_MM && pairs().all(|(a, b)| distance(a, b) <= SAME_MM)
                };
                [
                    closed(same(s.column_edge(false), s.column_edge(true)), s.u.range()),
                    closed(same(s.row_edge(false), s.row_edge(true)), s.v.range()),
                ]
            }
        }
    }

    /// The normal at two parameters, of any length.
    pub(super) fn normal(&self, [u, v]: Uv) -> Vec3 {
        let (s, c) = u.sin_cos();
        let out = |f: &Frame, along: f64, up: f64| {
            let base = Frame {
                origin: [0.0; 3],
                ..*f
            };
            global(&base, [c * along, s * along, up])
        };
        match self {
            Self::Plane(f) => f.axis,
            Self::Cylinder { frame, .. } => out(frame, 1.0, 0.0),
            Self::Cone {
                frame, half_angle, ..
            } => out(frame, half_angle.cos(), -half_angle.sin()),
            Self::Sphere { frame, .. } | Self::Torus { frame, .. } => out(frame, v.cos(), v.sin()),
            Self::Revolved { frame, curve } => {
                let at = curve.at(v);
                let around = cross(frame.axis, sub(at, frame.origin));
                let base = Frame {
                    origin: [0.0; 3],
                    ..*frame
                };
                turned(&base, cross(around, curve.slope(v)), u)
            }
            Self::Spline(spline) => {
                let [_, du, dv] = spline.evaluate(u, v);
                cross(du, dv)
            }
        }
    }

    /// Whether many parameters belong to a point: the tip of a cone, a pole of a sphere.
    pub(super) fn is_pole(&self, p: Vec3, [u, v]: Uv) -> bool {
        const NEAR: f64 = 1e-5;
        match self {
            Self::Plane(_) | Self::Cylinder { .. } | Self::Torus { .. } => false,
            Self::Cone { frame, .. }
            | Self::Sphere { frame, .. }
            | Self::Revolved { frame, .. } => profile(frame, p)[0] <= NEAR,
            Self::Spline(s) => {
                let [_, du, dv] = s.evaluate(u, v);
                let width = |(from, to): (f64, f64)| to - from;
                length(du) * width(s.u.range()) <= NEAR || length(dv) * width(s.v.range()) <= NEAR
            }
        }
    }
}

/// Finds the parameters of points on a surface.
pub(super) struct Finder<'a> {
    surface: &'a Surface,
    /// Points of a spline surface, or of the curve that is turned with 0 as the first parameter.
    samples: Vec<(Uv, Vec3)>,
}

impl<'a> Finder<'a> {
    pub(super) fn new(surface: &'a Surface) -> Self {
        let samples = match surface {
            Surface::Revolved { curve, .. } => {
                let steps = curve.steps().into_iter();
                steps.map(|v| ([0.0, v], curve.at(v))).collect()
            }
            Surface::Spline(s) => {
                let steps = |k: &super::spline::Knots| -> Vec<f64> {
                    let knots = k.distinct();
                    let each = if k.degree == 1 { 1 } else { 3 };
                    // Every knot, or an even choice of a great many.
                    let all: Vec<f64> = (knots.windows(2))
                        .flat_map(|w| {
                            let at =
                                move |i: u32| w[0] + (w[1] - w[0]) * f64::from(i) / f64::from(each);
                            (0..each).map(at)
                        })
                        .chain(knots.last().copied())
                        .collect();
                    let stride = all.len().div_ceil(64);
                    all.into_iter().step_by(stride).collect()
                };
                let across = steps(&s.v);
                let place = |u: f64, v: f64| ([u, v], s.evaluate(u, v)[0]);
                (steps(&s.u).into_iter())
                    .flat_map(|u| across.iter().map(move |v| place(u, *v)))
                    .collect()
            }
            _ => Vec::new(),
        };
        Self { surface, samples }
    }

    /// The parameters of the point of the surface nearest to `p`; of several the ones next to `near`
    /// on a spline surface.
    pub(super) fn find(&self, p: Vec3, near: Option<Uv>) -> Uv {
        let around = |f: &Frame| {
            let [x, y, z] = local(f, p);
            (y.atan2(x), x.hypot(y), z)
        };
        match self.surface {
            Surface::Plane(f) => {
                let [x, y, _] = local(f, p);
                [x, y]
            }
            Surface::Cylinder { frame, .. } | Surface::Cone { frame, .. } => {
                let (u, _, z) = around(frame);
                [u, z]
            }
            Surface::Sphere { frame, .. } => {
                let (u, r, z) = around(frame);
                [u, z.atan2(r)]
            }
            Surface::Torus { frame, major, .. } => {
                let (u, r, z) = around(frame);
                [u, z.atan2(r - major)]
            }
            Surface::Revolved { frame, curve } => {
                // The curve in the half plane of the point.
                let flat = |q: Vec3| {
                    let [r, z] = profile(frame, q);
                    [r, z, 0.0]
                };
                let own = flat(p);
                let v = least(&self.samples, |v| distance(flat(curve.at(v)), own));
                let angle = |q: Vec3| {
                    let [x, y, _] = local(frame, q);
                    y.atan2(x)
                };
                [angle(p) - angle(curve.at(v)), v]
            }
            Surface::Spline(s) => {
                if let Some(near) = near {
                    let (uv, off) = approach(s, p, near);
                    if off <= 1e-4 {
                        return uv;
                    }
                }
                let mut nearest: Vec<&(Uv, Vec3)> = self.samples.iter().collect();
                let by = |a: &&(Uv, Vec3), b: &&(Uv, Vec3)| {
                    distance(a.1, p).total_cmp(&distance(b.1, p))
                };
                let count = nearest.len().min(6);
                if count < nearest.len() {
                    nearest.select_nth_unstable_by(count, by);
                    nearest.truncate(count);
                }
                nearest.sort_by(by);
                let mut best = ([0.0; 2], f64::INFINITY);
                for (start, _) in nearest {
                    let found = approach(s, p, *start);
                    if found.1 < best.1 {
                        best = found;
                    }
                    if best.1 <= 1e-6 {
                        break;
                    }
                }
                best.0
            }
        }
    }
}

/// The second parameter among the samples, and between them, that makes `off` least.
fn least(samples: &[(Uv, Vec3)], off: impl Fn(f64) -> f64) -> f64 {
    let at = |i: usize| samples[i].0[1];
    let place = (0..samples.len()).min_by(|a, b| off(at(*a)).total_cmp(&off(at(*b))));
    let Some(place) = place else {
        return 0.0;
    };
    let mut low = at(place.saturating_sub(1));
    let mut high = at((place + 1).min(samples.len() - 1));
    for _ in 0..60 {
        let third = (high - low) / 3.0;
        if off(low + third) < off(high - third) {
            high -= third;
        } else {
            low += third;
        }
    }
    let t = f64::midpoint(low, high);
    if off(at(place)) <= off(t) {
        at(place)
    } else {
        t
    }
}

/// Goes from a point of a spline surface to the one nearest to `p` with Newton's method.
fn approach(s: &SplineSurface, p: Vec3, start: Uv) -> (Uv, f64) {
    let ranges = [s.u.range(), s.v.range()];
    let inside = |uv: Uv| [0, 1].map(|k| uv[k].clamp(ranges[k].0, ranges[k].1));
    let mut uv = inside(start);
    let mut here = s.evaluate(uv[0], uv[1]);
    let mut off = distance(here[0], p);
    for _ in 0..30 {
        let [at, du, dv] = here;
        let r = sub(p, at);
        let (a, b, c) = (dot(du, du), dot(du, dv), dot(dv, dv));
        let (x, y) = (dot(du, r), dot(dv, r));
        let det = a * c - b * b;
        // At a pole one direction has no length: only the other one is followed.
        let step = if det > 1e-14 * a * c {
            [(c * x - b * y) / det, (a * y - b * x) / det]
        } else if a >= c && a > 0.0 {
            [x / a, 0.0]
        } else if c > 0.0 {
            [0.0, y / c]
        } else {
            break;
        };
        let mut factor = 1.0;
        let mut moved = None;
        for _ in 0..8 {
            let next = inside([uv[0] + step[0] * factor, uv[1] + step[1] * factor]);
            let there = s.evaluate(next[0], next[1]);
            let away = distance(there[0], p);
            if away < off {
                moved = Some((next, there, away));
                break;
            }
            factor /= 4.0;
        }
        let Some((next, there, away)) = moved else {
            break;
        };
        let gain = off - away;
        (uv, here, off) = (next, there, away);
        if off <= 1e-9 || gain <= 1e-12 {
            break;
        }
    }
    (uv, off)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iges::curve::Arc;

    const UP: Frame = Frame {
        origin: [1.0, 2.0, 3.0],
        axis: [0.0, 0.0, 1.0],
        reference: [1.0, 0.0, 0.0],
    };

    fn line(a: Vec3, b: Vec3) -> Curve {
        Curve::Line([a, b].map(|p| add(p, UP.origin)))
    }

    /// PV-IGES-3.4: what a line and a circle make when they turn.
    #[test]
    fn surfaces_of_revolution_are_known() {
        let kind = |c: &Curve| Oriented::revolved(c, UP).surface;
        assert!(matches!(
            kind(&line([2.0, 0.0, 0.0], [2.0, 0.0, 5.0])),
            Surface::Cylinder { radius: 2.0, .. }
        ));
        assert!(matches!(
            kind(&line([2.0, 0.0, 1.0], [0.0, 5.0, 1.0])),
            Surface::Plane(_)
        ));
        let Surface::Cone {
            frame,
            radius,
            half_angle,
        } = kind(&line([3.0, 0.0, 0.0], [1.0, 0.0, 2.0]))
        else {
            panic!("a cone");
        };
        assert_eq!((radius, frame.axis), (3.0, [0.0, 0.0, -1.0]));
        assert!((half_angle.to_degrees() - 45.0).abs() < 1e-9);
        // A line askew to the axis makes a hyperboloid.
        assert!(matches!(
            kind(&line([2.0, 0.0, 0.0], [2.0, 2.0, 5.0])),
            Surface::Revolved { .. }
        ));
        let arc = |x: f64| {
            Curve::Arc(Arc {
                center: add([x, 0.0, 0.0], UP.origin),
                x: [1.0, 0.0, 0.0],
                y: [0.0, 0.0, 1.0],
                from: -1.0,
                to: 1.0,
            })
        };
        assert!(matches!(
            kind(&arc(0.0)),
            Surface::Sphere { radius: 1.0, .. }
        ));
        assert!(matches!(
            kind(&arc(4.0)),
            Surface::Torus {
                major: 4.0,
                minor: 1.0,
                ..
            }
        ));
        assert!(matches!(kind(&arc(0.5)), Surface::Revolved { .. }));
    }

    /// PV-IGES-3.4
    #[test]
    fn spline_surfaces_that_are_simple_become_so() {
        let of = |a: &Curve, b: &Curve| {
            let made = SplineSurface::ruled(&a.spline().unwrap(), &b.spline().unwrap());
            Oriented::of_spline(made)
        };
        let ring = |r: f64, z: f64| {
            Curve::Arc(Arc {
                center: [0.0, 0.0, z],
                x: [r, 0.0, 0.0],
                y: [0.0, r, 0.0],
                from: 0.0,
                to: 2.0,
            })
        };
        // Along the circle, then up: outward, as the normals of cylinders and cones are.
        let made = of(&ring(2.0, 0.0), &ring(2.0, 4.0));
        assert!(matches!(made.surface, Surface::Cylinder { .. }) && !made.is_opposed);
        let made = of(&ring(2.0, 4.0), &ring(2.0, 0.0));
        assert!(matches!(made.surface, Surface::Cylinder { .. }) && made.is_opposed);
        let made = of(&ring(2.0, 0.0), &ring(1.0, 4.0));
        assert!(matches!(made.surface, Surface::Cone { .. }) && !made.is_opposed);
        let made = of(&ring(2.0, 0.0), &ring(1.0, 0.0));
        let Surface::Plane(f) = made.surface else {
            panic!("a plane");
        };
        assert!(f.axis[2] > 0.999 && !made.is_opposed);
        let askew = of(&ring(2.0, 0.0), &ring(1.0, 4.0).reversed());
        assert!(matches!(askew.surface, Surface::Spline(_)));
    }

    #[test]
    fn parameters_of_points_are_found() {
        let bent = |z: f64| {
            Curve::Arc(Arc {
                center: [0.0, 0.0, z],
                x: [2.0, 0.0, 0.0],
                y: [0.0, 1.0 + z, 0.0],
                from: 0.0,
                to: 2.0,
            })
        };
        let spline =
            SplineSurface::ruled(&bent(0.0).spline().unwrap(), &bent(1.0).spline().unwrap());
        let surface = Surface::Spline(Box::new(spline.clone()));
        let finder = Finder::new(&surface);
        for [u, v] in [[0.1, 0.2], [0.5, 1.0], [0.93, 0.6]] {
            let p = spline.evaluate(u, v)[0];
            let found = finder.find(p, None);
            assert!(
                (found[0] - u).abs() < 1e-6 && (found[1] - v).abs() < 1e-6,
                "{found:?}"
            );
        }
        let hyperboloid = Oriented::revolved(&line([2.0, 0.0, 0.0], [2.0, 2.0, 5.0]), UP).surface;
        let Surface::Revolved { curve, .. } = &hyperboloid else {
            panic!("a swept surface");
        };
        let p = turned(&UP, curve.at(0.3), 1.1);
        let [u, v] = Finder::new(&hyperboloid).find(p, None);
        assert!((u - 1.1).abs() < 1e-6 && (v - 0.3).abs() < 1e-6);
    }
}
