//! Spheres and turned surfaces where they meet their axis. All angles are one point there, so that an
//! outline through it does not say by itself which way around the axis it goes on.

use std::f64::consts::TAU;

use truck_geometry::prelude::*;
use truck_geotrait::SPHint2D;
use truck_topology::compress::{CompressedEdge, CompressedEdgeIndex};

use super::convert::placed;
use super::geometry::{Conic, Curve, ElementarySurface, Sphere, StepSurface, SweptCurve};

/// An outline of a face.
type Wire = Vec<CompressedEdgeIndex>;
/// A curve turned about an axis. Its matrix is that of no change: the axis is in its place.
type Turned = Processor<RevolutedCurve<Curve>, Matrix4>;

/// Least sine of the angle between an outline and the poles of a sphere. Nearer to one, short edges turn far
/// around the axis.
const CLEAR: f64 = 0.01;
/// How far an outline may be off a turned circle, in its radii, to be on that side of the axis.
const ASTRAY: f64 = 0.01;
/// What an angle turns in a pole, for the mesher to go on the right way from it. It takes the shorter one, and
/// both are half a turn where a face takes half of what is around the pole. Small enough to move nothing.
const NUDGE: f64 = 1e-5;

/// Puts the surface and the outlines of a face into a form in which the mesher can follow the outlines
/// over its parameters. `edges` are those of the shell, as chords.
pub(super) fn prepare(
    surface: &mut StepSurface,
    wires: &mut Vec<Wire>,
    edges: &[CompressedEdge<Curve>],
) {
    let points = |wires: &[Wire]| -> Vec<Point3> {
        let used = wires.iter().flatten().filter_map(|e| edges.get(e.index));
        used.flat_map(|e| corners(&e.curve)).collect()
    };
    match surface {
        StepSurface::ElementarySurface(e) => {
            if let ElementarySurface::Sphere(sphere) = e.as_mut() {
                // Without any outline the face is all of the sphere.
                *wires = wires.iter().map(|w| without_slits(w)).collect();
                wires.retain(|w| !w.is_empty());
                turn_poles_away(sphere, &points(wires));
            }
        }
        StepSurface::SweptCurve(s) => {
            if let SweptCurve::Revolved(turned) = s.as_mut() {
                for wire in wires.iter_mut() {
                    let left = without_slits(wire);
                    if !left.is_empty() {
                        *wire = left;
                    }
                }
                end_at_axis(turned, &points(wires));
            }
        }
        StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => {}
    }
}

fn corners(curve: &Curve) -> Vec<Point3> {
    match curve {
        Curve::Polyline(line) => line.to_vec(),
        curve => vec![curve.front(), curve.back()],
    }
}

/// An outline without the edges that it runs along and straight back, such as the seam of a cap from its rim to
/// the pole. They bound nothing.
fn without_slits(wire: &[CompressedEdgeIndex]) -> Wire {
    let is_back = |a: &CompressedEdgeIndex, b: &CompressedEdgeIndex| {
        a.index == b.index && a.orientation != b.orientation
    };
    let mut out: Wire = Vec::with_capacity(wire.len());
    for edge in wire {
        if out.last().is_some_and(|last| is_back(last, edge)) {
            out.pop();
        } else {
            out.push(*edge);
        }
    }
    // The outline is closed: its end runs on to its start.
    let ends = out.iter().zip(out.iter().rev()).take(out.len() / 2);
    let around = ends.take_while(|(a, b)| is_back(a, b)).count();
    out.truncate(out.len() - around);
    out.drain(..around);
    out
}

/// Gives a sphere other poles where an outline runs through or next to one of them.
fn turn_poles_away(sphere: &mut Processor<Sphere, Matrix4>, points: &[Point3]) {
    let Some(back) = sphere.transform().inverse_transform() else {
        return;
    };
    let away = |p: &Point3| (back.transform_point(*p) - sphere.entity().0.center()).normalize();
    let out: Vec<Vector3> = points.iter().map(away).collect();
    let clear = |axis: Vector3| {
        let sines = out.iter().map(|v| v.cross(axis).magnitude());
        sines.fold(1.0, f64::min)
    };
    if clear(Vector3::unit_z()) >= CLEAR {
        return;
    }
    let (x, y, z) = (Vector3::unit_x(), Vector3::unit_y(), Vector3::unit_z());
    let axes = [x, y, x + y, x - y, x + z, x - z, y + z, y - z]
        .into_iter()
        .chain([x + y + z, x + y - z, x - y + z, x - y - z])
        .map(InnerSpace::normalize);
    let best = axes.max_by(|a, b| clear(*a).total_cmp(&clear(*b)));
    let Some(axis) = best.filter(|axis| clear(*axis) >= CLEAR) else {
        return;
    };
    // None of them is along Z.
    let side = axis.cross(z).normalize();
    let turn = Matrix4::from_cols(
        side.extend(0.0),
        axis.cross(side).extend(0.0),
        axis.extend(0.0),
        Vector4::unit_w(),
    );
    let mut turned = Processor::new(*sphere.entity()).transformed(sphere.transform() * turn);
    if !sphere.orientation() {
        turned.invert();
    }
    *sphere = turned;
}

/// A circle or ellipse that is turned about an axis in its plane. Its distance from the axis along `out` is
/// `middle + reach * cos(angle - first)`.
struct Crossing {
    out: Vector3,
    middle: f64,
    reach: f64,
    first: f64,
}

impl Crossing {
    fn of(place: &Matrix4, origin: Point3, axis: Vector3) -> Option<Self> {
        let [x, y, center] = [0, 1, 3].map(|k| place[k].truncate());
        let normal = x.cross(y).normalize();
        let center = center - origin.to_vec();
        let is_flat = normal.dot(axis).so_small()
            && center.dot(normal).abs() <= 1e-6 * x.magnitude().max(1.0);
        let out = axis.cross(normal).normalize();
        let (along_x, along_y) = (x.dot(out), y.dot(out));
        (is_flat && out.is_finite()).then(|| Self {
            out,
            middle: center.dot(out),
            reach: along_x.hypot(along_y),
            first: along_y.atan2(along_x),
        })
    }
}

/// The height of a point along an axis and its distance from it.
fn from_axis(p: Point3, origin: Point3, axis: Vector3) -> (f64, Vector3) {
    let from = p - origin;
    let height = from.dot(axis);
    (height, from - axis * height)
}

/// Cuts a circle or ellipse that crosses the axis it is turned about to the part on one side of it. Each side
/// makes a surface of its own, and the face is on the one that `points` of its outline are on.
fn end_at_axis(turned: &mut Turned, points: &[Point3]) {
    let Curve::Conic(Conic::Ellipse(ellipse)) = turned.entity().entity_curve() else {
        return;
    };
    let place = *ellipse.transform();
    let (origin, axis) = (turned.entity().origin(), turned.entity().axis());
    let (Some(back), Some(crossing)) = (
        place.inverse_transform(),
        Crossing::of(&place, origin, axis),
    ) else {
        return;
    };
    let Crossing {
        out,
        middle,
        reach,
        first,
    } = crossing;
    if middle.abs() >= reach - TOLERANCE {
        return;
    }
    let half = (-middle / reach).acos();
    // How far the outline is from one side, in radii.
    let error = |side: f64| {
        let off = |p: &Point3| {
            let (height, away) = from_axis(*p, origin, axis);
            let flat = origin + axis * height + out * (side * away.magnitude());
            (back.transform_point(flat).to_vec().magnitude() - 1.0).abs()
        };
        points.iter().map(off).fold(0.0, f64::max)
    };
    let (here, there) = (error(1.0), error(-1.0));
    // A bend that is tighter than its tube is thick has an outline that crosses the axis too.
    if here.min(there) > ASTRAY {
        return;
    }
    let range = if here <= there {
        (first - half, first + half)
    } else {
        (first + half, first - half + TAU)
    };
    let side = Curve::Conic(Conic::Ellipse(placed(UnitCircle::new(), range, place)));
    let mut cut = Processor::new(RevolutedCurve::by_revolution(side, origin, axis));
    if !turned.orientation() {
        cut.invert();
    }
    *turned = cut;
}

/// A circle that is turned about an axis in its plane and stays on one side of it. The parameters of a point are
/// worked out from it: the search of the geometry library starts up to a fiftieth of the circle away, and ends on
/// the other side of the axis where the circle is large and the face is not.
#[derive(Debug, Clone, Copy)]
pub(super) struct Ring {
    back: Matrix4,
    origin: Point3,
    axis: Vector3,
    /// From the axis to the circle.
    out: Vector3,
    /// The middle of its range.
    middle: f64,
    is_along: bool,
}

impl Ring {
    pub(super) fn of(surface: &StepSurface) -> Option<Self> {
        let StepSurface::SweptCurve(swept) = surface else {
            return None;
        };
        let SweptCurve::Revolved(turned) = swept.as_ref() else {
            return None;
        };
        let Curve::Conic(Conic::Ellipse(circle)) = turned.entity().entity_curve() else {
            return None;
        };
        let place = circle.transform();
        let radii = [0, 1].map(|k| place[k].truncate().magnitude());
        if (radii[0] - radii[1]).abs() > 1e-9 * radii[0] {
            return None;
        }
        let (origin, axis) = (turned.entity().origin(), turned.entity().axis());
        let Crossing {
            out,
            middle,
            reach,
            first,
        } = Crossing::of(place, origin, axis)?;
        let (start, end) = circle.range_tuple();
        let at_middle = start.midpoint(end);
        let side = middle + reach * (at_middle - first).cos();
        // All of a circle is on one side, or a part was cut to be.
        let is_beside = middle.abs() >= reach - TOLERANCE || end - start < TAU - TOLERANCE;
        is_beside.then_some(Self {
            back: place.inverse_transform()?,
            origin,
            axis,
            out: out * side.signum(),
            middle: at_middle,
            is_along: turned.orientation(),
        })
    }

    /// The parameters of the point next to `point`. `None` on the axis and in the middle of the circle.
    pub(super) fn parameters(&self, point: Point3) -> Option<(f64, f64)> {
        let (height, away) = from_axis(point, self.origin, self.axis);
        let angle = (self.axis.dot(self.out.cross(away))).atan2(self.out.dot(away));
        let flat = self.origin + self.axis * height + self.out * away.magnitude();
        let on = self.back.transform_point(flat);
        let along = on.y.atan2(on.x);
        let along = along - ((along - self.middle) / TAU).round() * TAU;
        if away.so_small() || on.to_vec().so_small() || !(along + angle).is_finite() {
            return None;
        }
        let angle = angle.rem_euclid(TAU);
        Some(if self.is_along {
            (along, angle)
        } else {
            (angle, along)
        })
    }
}

/// An end of the curve that is turned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum End {
    Front,
    Back,
}

/// The parameters of a turned surface in the point where `end` of its curve, at `along`, meets the axis.
/// `is_along` is the orientation of the surface: whether the curve has its first parameter. An outline has its face
/// on the left.
pub(super) fn parameters(end: End, along: f64, is_along: bool, hint: SPHint2D) -> (f64, f64) {
    let turn = match (end, is_along) {
        (End::Front, true) | (End::Back, false) => -NUDGE,
        (End::Front, false) | (End::Back, true) => NUDGE,
    };
    match hint {
        SPHint2D::Parameter(_, angle) if is_along => (along, angle + turn),
        SPHint2D::Parameter(angle, _) => (angle + turn, along),
        _ if is_along => (along, 0.0),
        _ => (0.0, along),
    }
}

/// [`parameters`] of a point, where it is such a place.
pub(super) fn at_pole(turned: &Turned, point: Point3, hint: SPHint2D) -> Option<(f64, f64)> {
    let point = turned
        .transform()
        .inverse_transform()?
        .transform_point(point);
    let body = turned.entity();
    let curve = body.entity_curve();
    let (start, end) = curve.range_tuple();
    let (end, along) = if curve.subs(start).near(&point) && body.is_front_fixed() {
        (End::Front, start)
    } else if curve.subs(end).near(&point) && body.is_back_fixed() {
        (End::Back, end)
    } else {
        return None;
    };
    Some(parameters(end, along, turned.orientation(), hint))
}

/// The parameters of the point of a torus next to `point`. The search of the geometry library takes the small angle
/// from its sine, which tells little at the top and the bottom.
pub(super) fn on_torus(
    torus: &Processor<Torus, Matrix4>,
    point: Point3,
    hint: SPHint2D,
) -> Option<(f64, f64)> {
    let body = torus.entity();
    let at = torus
        .transform()
        .inverse_transform()?
        .transform_point(point)
        - body.center();
    let from_axis = at.x.hypot(at.y);
    let small = at.z.atan2(from_axis - body.large_radius()).rem_euclid(TAU);
    let large = match hint {
        SPHint2D::Parameter(u, v) if from_axis.so_small() => {
            if torus.orientation() {
                u
            } else {
                v
            }
        }
        _ => at.y.atan2(at.x).rem_euclid(TAU),
    };
    let found = if torus.orientation() {
        (large, small)
    } else {
        (small, large)
    };
    (small + large).is_finite().then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-MOD-3.9: an edge that is run along and straight back is no outline.
    #[test]
    fn slits_are_taken_out_of_an_outline() {
        let wire = |edges: &[i32]| -> Wire {
            let edge = |e: &i32| (e.unsigned_abs() as usize, *e > 0).into();
            edges.iter().map(edge).collect()
        };
        for (given, left) in [
            (&[1, 2, -2][..], &[1][..]),
            (&[2, 1, -2], &[1]),
            (&[-3, 1, 2, 4, -4, -2, 3], &[1]),
            (&[2, 3, -3, -2], &[]),
            (&[1, 2, 3, -2], &[1, 2, 3, -2]),
            (&[1, 1], &[1, 1]),
            (&[1], &[1]),
        ] {
            assert_eq!(without_slits(&wire(given)), wire(left), "{given:?}");
        }
    }
}
