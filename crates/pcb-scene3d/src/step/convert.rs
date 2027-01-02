//! From the records of curves and surfaces to their geometry.
//!
//! A record is read by what it needs: one without a point, a number or a direction it names gives
//! `None`, and so does a kind that is not read. Splines were checked before, see
//! [`super::exchange::geometry_is_sound`].
//!
//! # Source
//!
//! Stands in place of `truck-stepio` 0.3.0 (Apache-2.0, see THIRD-PARTY.md) and does the same
//! arithmetic, so that every model keeps its triangles. The comments name the lines of its
//! `src/in/mod.rs`. Three things differ: a parabola was read as a hyperbola there, the ends of an
//! open conic came from a search that could miss, and the parts of a rational spline had to stand
//! in alphabetical order.

use std::f64::consts::TAU;

use truck_geometry::prelude::*;

use super::exchange::{Parameter, Record};
use super::geometry::{self, Conic, Curve, ElementarySurface, Placed, StepSurface, SweptCurve};
use super::{Index, args, as_f64, as_ref};

/// The point of a `VERTEX_POINT`.
pub(super) fn vertex(index: &Index, id: u64) -> Option<Point3> {
    let vertex = args(index.record(id, "VERTEX_POINT")?);
    point(index, vertex.get(1))
}

/// The curve of an `EDGE_CURVE` in its direction. The points of its vertices cut a line or a conic; what
/// it takes of a spline or polyline is for [`super::ends`]. Lines 2210-2328 and 2380-2384.
pub(super) fn edge_curve(index: &Index, edge: &Record, [p, q]: [Point3; 2]) -> Option<Curve> {
    let a = args(edge);
    let id = a.get(3).and_then(as_ref)?;
    let same_sense = flag(a.get(4))?;
    let (p, q) = if same_sense { (p, q) } else { (q, p) };
    let mut curve = if index.record(id, "LINE").is_some() {
        Curve::Line(Line(p, q))
    } else if let Some(conic) = UnplacedConic::read(index, id) {
        Curve::Conic(conic.between(p, q)?)
    } else {
        whole_curve(index, id)?
    };
    if !same_sense {
        curve.invert();
    }
    Some(curve)
}

/// The curve that a surface is swept from. Lines 902-944 and 987-989.
fn swept_curve(index: &Index, id: u64) -> Option<Curve> {
    if let Some(line) = index.record(id, "LINE") {
        let a = args(line);
        let from = point(index, a.get(1))?;
        return Some(Curve::Line(Line(from, from + vector(index, a.get(2))?)));
    }
    if let Some(conic) = UnplacedConic::read(index, id) {
        return Some(Curve::Conic(conic.whole()));
    }
    whole_curve(index, id)
}

/// A polyline or spline.
fn whole_curve(index: &Index, id: u64) -> Option<Curve> {
    if let Some(line) = index.record(id, "POLYLINE") {
        let points = points(index, args(line).get(1))?;
        // One without a chord has no direction either.
        return (points.len() > 1).then(|| Curve::Polyline(points.into()));
    }
    let spline = Spline::read(index, id, 1)?;
    let points = points(index, spline.shape.get(1))?;
    let knots = spline.knots(0, points.len())?;
    let curve = BSplineCurve::try_new(knots, points).ok()?;
    Some(match spline.weights {
        None => Curve::BSplineCurve(curve),
        Some(weights) => {
            let weights = numbers(weights)?;
            Curve::NurbsCurve(NurbsCurve::try_from_bspline_and_weights(curve, weights).ok()?)
        }
    })
}

/// A conic by the matrix that puts a unit one in its place. Lines 1273-1423.
enum UnplacedConic {
    Ellipse(Matrix4),
    Hyperbola(Matrix4),
    Parabola(Matrix4),
}

impl UnplacedConic {
    fn read(index: &Index, id: u64) -> Option<Self> {
        let record = |kind| index.record(id, kind).map(args);
        let place = |a: &[Parameter]| placement(index, a.get(1));
        let length = |a: &[Parameter], i: usize| a.get(i).and_then(as_f64);
        // The third axis is flat; any size but 0 lets the matrix be turned over.
        let axes = |a: &[Parameter]| {
            let (r0, r1) = (length(a, 2)?, length(a, 3)?);
            Some(place(a)? * Matrix4::from_nonuniform_scale(r0, r1, f64::min(r0, r1)))
        };
        let even = |a: &[Parameter]| Some(place(a)? * Matrix4::from_scale(length(a, 2)?));
        if let Some(a) = record("CIRCLE") {
            even(a).map(Self::Ellipse)
        } else if let Some(a) = record("ELLIPSE") {
            axes(a).map(Self::Ellipse)
        } else if let Some(a) = record("HYPERBOLA") {
            axes(a).map(Self::Hyperbola)
        } else {
            even(record("PARABOLA")?).map(Self::Parabola)
        }
    }

    /// The part from `p` to `q`, a full turn where these are one point of an ellipse.
    fn between(self, p: Point3, q: Point3) -> Option<Conic> {
        let (Self::Ellipse(place) | Self::Hyperbola(place) | Self::Parabola(place)) = self;
        let back = place.invert()?;
        let ends = [back.transform_point(p), back.transform_point(q)];
        // On an open conic the second coordinate alone tells the parameter.
        let open = |parameter: fn(f64) -> f64| {
            let [u, v] = ends.map(|p| parameter(p.y));
            (u < v).then_some((u, v))
        };
        Some(match self {
            Self::Ellipse(_) => {
                let unit = UnitCircle::<Point3>::new();
                let [u, v] = ends.map(|p| unit.search_nearest_parameter(p, None, 0));
                let (u, mut v) = (u?, v?);
                if v <= u + TOLERANCE {
                    v += TAU;
                }
                Conic::Ellipse(placed(unit, (u, v), place))
            }
            Self::Hyperbola(_) => {
                Conic::Hyperbola(placed(UnitHyperbola::new(), open(f64::asinh)?, place))
            }
            Self::Parabola(_) => {
                Conic::Parabola(placed(UnitParabola::new(), open(|y| y / 2.0)?, place))
            }
        })
    }

    /// An ellipse, or the middle of an open conic.
    fn whole(self) -> Conic {
        match self {
            Self::Ellipse(place) => Conic::Ellipse(placed(UnitCircle::new(), (0.0, TAU), place)),
            Self::Hyperbola(place) => {
                Conic::Hyperbola(placed(UnitHyperbola::new(), (-1.0, 1.0), place))
            }
            Self::Parabola(place) => {
                Conic::Parabola(placed(UnitParabola::new(), (-1.0, 1.0), place))
            }
        }
    }
}

pub(super) fn placed<C>(unit: C, range: (f64, f64), place: Matrix4) -> Placed<C>
where
    Placed<C>: Transformed<Matrix4>,
    TrimmedCurve<C>: Clone,
{
    Processor::new(TrimmedCurve::new(unit, range)).transformed(place)
}

/// Any surface a face can lie on. Lines 1546-1721 and 1988-2046.
pub(super) fn surface(index: &Index, id: u64) -> Option<StepSurface> {
    let records = index.records.get(id)?;
    let kinds = records.iter().map(|r| (&*r.name, args(r)));
    for (kind, a) in kinds {
        let place = || placement(index, a.get(1));
        let length = |i: usize| a.get(i).and_then(as_f64);
        let elementary = match kind {
            "PLANE" => {
                let m = place()?;
                let origin = Point3::from_homogeneous(m[3]);
                ElementarySurface::Plane(Plane::new(
                    origin,
                    origin + m[0].truncate(),
                    origin + m[1].truncate(),
                ))
            }
            "SPHERICAL_SURFACE" => {
                let unit = Sphere::new(Point3::origin(), length(2)?);
                ElementarySurface::Sphere(
                    Processor::new(geometry::Sphere(unit)).transformed(place()?),
                )
            }
            "CYLINDRICAL_SURFACE" => {
                let m = place()?;
                let (x, z) = (m[0].truncate(), m[2].truncate());
                let center = Point3::from_homogeneous(m[3]);
                let from = center + x * length(2)?;
                let side = Line(from, from + z);
                ElementarySurface::Cylinder(turned(side, center, z))
            }
            "TOROIDAL_SURFACE" => {
                // The geometry library panics for other radii.
                let radius = |i| length(i).filter(|r| r.is_finite() && *r > 0.0);
                let torus = Torus::new(Point3::origin(), radius(2)?, radius(3)?);
                ElementarySurface::Torus(Processor::new(torus).transformed(place()?))
            }
            "CONICAL_SURFACE" => {
                let from = Point3::new(length(2)?, 0.0, 0.0);
                let side = Line(from, from + Vector3::new(length(3)?.tan(), 0.0, 1.0));
                let axis = RevolutedCurve::by_revolution(side, Point3::origin(), Vector3::unit_z());
                let mut cone = Processor::new(axis).transformed(place()?);
                cone.invert();
                ElementarySurface::Cone(cone)
            }
            "SURFACE_OF_LINEAR_EXTRUSION" => {
                let curve = swept_curve(index, a.get(1).and_then(as_ref)?)?;
                let swept = ExtrudedCurve::by_extrusion(curve, vector(index, a.get(2))?);
                return Some(StepSurface::SweptCurve(Box::new(SweptCurve::Extruded(
                    swept,
                ))));
            }
            "SURFACE_OF_REVOLUTION" => {
                let curve = swept_curve(index, a.get(1).and_then(as_ref)?)?;
                let axis = args(index.record(a.get(2).and_then(as_ref)?, "AXIS1_PLACEMENT")?);
                let origin = point(index, axis.get(1))?;
                let along = direction(index, axis.get(2), Vector3::unit_z())?;
                let along = along.normalize();
                if let Curve::Line(side) = curve
                    && let Some(known) = turned_line(side, origin, along)
                {
                    return Some(StepSurface::ElementarySurface(Box::new(known)));
                }
                let swept = turned(curve, origin, along);
                return Some(StepSurface::SweptCurve(Box::new(SweptCurve::Revolved(
                    swept,
                ))));
            }
            _ => continue,
        };
        return Some(StepSurface::ElementarySurface(Box::new(elementary)));
    }
    spline_surface(index, id)
}

/// A curve turned about an axis. Its first parameter is the angle, as in STEP.
fn turned<C: Clone>(
    curve: C,
    origin: Point3,
    axis: Vector3,
) -> Processor<RevolutedCurve<C>, Matrix4> {
    let mut surface = Processor::new(RevolutedCurve::by_revolution(curve, origin, axis));
    surface.invert();
    surface
}

/// The cone of a line that meets the axis it is turned about at a slant, and the plane of one that is square to it. A
/// face on it can reach the axis, which the range of a turned line tells nothing of.
fn turned_line(side: Line<Point3>, origin: Point3, axis: Vector3) -> Option<ElementarySurface> {
    let along = (side.1 - side.0).normalize();
    // A cone opens along its own axis, so that a line that goes down has one that points down.
    let is_up = along.dot(axis) >= 0.0;
    let up = if is_up { axis } else { -axis };
    let center = origin + up * (side.0 - origin).dot(up);
    let (from, rise) = (side.0 - center, along.dot(up));
    let slant = along - up * rise;
    let out = if from.so_small() { slant } else { from }.normalize();
    let beside = up.cross(out);
    let meets = !slant.so_small() && slant.dot(beside).so_small();
    if !meets {
        return None;
    }
    if rise.so_small() {
        // Where the line starts, the surface looks along the axis if the line goes in, and against it if it goes out.
        // Past the axis it would look the other way. A face is on the side of the start.
        let beside = if (slant.dot(out) > 0.0) == is_up {
            -beside
        } else {
            beside
        };
        return Some(ElementarySurface::Plane(Plane::new(
            center,
            center + out,
            center + beside,
        )));
    }
    let length = (side.1 - side.0).magnitude();
    let from = Point3::new(from.dot(out), 0.0, 0.0);
    let side = Line(
        from,
        from + Vector3::new(slant.dot(out), 0.0, rise) * length,
    );
    let place = Matrix4::from_cols(
        out.extend(0.0),
        beside.extend(0.0),
        up.extend(0.0),
        center.to_homogeneous(),
    );
    let turned = RevolutedCurve::by_revolution(side, Point3::origin(), Vector3::unit_z());
    let mut cone = Processor::new(turned).transformed(place);
    // Turned the other way round, the surface looks to its other side.
    if is_up {
        cone.invert();
    }
    Some(ElementarySurface::Cone(cone))
}

/// Lines 1734-1973.
fn spline_surface(index: &Index, id: u64) -> Option<StepSurface> {
    let spline = Spline::read(index, id, 2)?;
    let rows = list(spline.shape.get(2))?.iter();
    let points = rows
        .map(|row| points(index, Some(row)))
        .collect::<Option<Vec<_>>>()?;
    let across = points.first()?.len();
    let u = spline.knots(0, points.len())?;
    let v = spline.knots(1, across)?;
    let surface = BSplineSurface::try_new((u, v), points).ok()?;
    Some(match spline.weights {
        None => StepSurface::BSplineSurface(Box::new(surface)),
        Some(weights) => {
            let rows = list(Some(weights))?.iter();
            let weights = rows.map(numbers).collect::<Option<Vec<_>>>()?;
            let surface = NurbsSurface::try_from_bspline_and_weights(surface, weights).ok()?;
            StepSurface::NurbsSurface(Box::new(surface))
        }
    })
}

/// The records of a B-spline curve or surface: one of its own, or the parts of a complex entity,
/// which may stand in any order.
struct Spline<'a> {
    /// The degree of each direction, then the control points.
    shape: &'a [Parameter<'a>],
    kind: Knots<'a>,
    weights: Option<&'a Parameter<'a>>,
}

enum Knots<'a> {
    Bezier,
    Uniform,
    QuasiUniform,
    /// How often each knot counts, and the knots, both for each direction.
    Given(&'a [Parameter<'a>], &'a [Parameter<'a>]),
}

impl<'a> Spline<'a> {
    /// A curve has one direction and a surface two.
    fn read(index: &Index<'a>, id: u64, directions: usize) -> Option<Self> {
        let is = if directions == 1 { "CURVE" } else { "SURFACE" };
        let record = |kind: String| index.record(id, &kind).map(args);
        let shared = record(format!("B_SPLINE_{is}"));
        let (own, kind) = if let Some(own) = record(format!("B_SPLINE_{is}_WITH_KNOTS")) {
            // An entity of its own has a name, the degrees, the points, the form, whether it is
            // closed in each direction and whether it crosses itself before its knots.
            let before = shared.map_or(2 * directions + 4, |_| 0);
            let (counts, knots) = own.get(before..)?.split_at_checked(directions)?;
            (own, Knots::Given(counts, knots))
        } else if let Some(own) = record(format!("BEZIER_{is}")) {
            (own, Knots::Bezier)
        } else if let Some(own) = record(format!("QUASI_UNIFORM_{is}")) {
            (own, Knots::QuasiUniform)
        } else {
            (record(format!("UNIFORM_{is}"))?, Knots::Uniform)
        };
        Some(Self {
            shape: shared.or_else(|| own.get(1..))?,
            kind,
            weights: record(format!("RATIONAL_B_SPLINE_{is}")).and_then(<[_]>::first),
        })
    }

    /// The knots of a direction that has `count` control points. Lines 1029-1131.
    fn knots(&self, direction: usize, count: usize) -> Option<KnotVec> {
        let degree = whole(self.shape.get(direction)?)?;
        match self.kind {
            Knots::Given(counts, knots) => {
                let counts = list(counts.get(direction))?.iter().map(whole);
                let knots = numbers(knots.get(direction)?)?;
                KnotVec::from_single_multi(knots, counts.collect::<Option<_>>()?).ok()
            }
            Knots::Bezier => Some(KnotVec::bezier_knot(degree)),
            Knots::QuasiUniform => {
                let parts = count.checked_sub(degree)?;
                let mut knots = KnotVec::uniform_knot(degree, parts);
                knots.transform(parts as f64, 0.0);
                Some(knots)
            }
            Knots::Uniform => {
                let knots = (0..=degree + count).map(|i| i as f64 - degree as f64);
                KnotVec::try_from(knots.collect::<Vec<_>>()).ok()
            }
        }
    }
}

/// The frame of an `AXIS2_PLACEMENT_3D`. Lines 847-868.
fn placement(index: &Index, p: Option<&Parameter>) -> Option<Matrix4> {
    let a = args(index.record(p.and_then(as_ref)?, "AXIS2_PLACEMENT_3D")?);
    let origin = point(index, a.get(1))?;
    let z = direction(index, a.get(2), Vector3::unit_z())?;
    let x = direction(index, a.get(3), Vector3::unit_x())?;
    let x = (x - x.dot(z) * z).normalize();
    Some(Matrix4::from_cols(
        x.extend(0.0),
        z.cross(x).extend(0.0),
        z.extend(0.0),
        origin.to_vec().extend(1.0),
    ))
}

/// A `CARTESIAN_POINT`. A coordinate that is not given is 0.
fn point(index: &Index, p: Option<&Parameter>) -> Option<Point3> {
    triple(index, p.and_then(as_ref)?, "CARTESIAN_POINT").map(Point3::from_vec)
}

fn points(index: &Index, p: Option<&Parameter>) -> Option<Vec<Point3>> {
    list(p)?.iter().map(|p| point(index, Some(p))).collect()
}

/// A `DIRECTION`, or `default` where none is named.
fn direction(index: &Index, p: Option<&Parameter>, default: Vector3) -> Option<Vector3> {
    match p.and_then(as_ref) {
        Some(id) => triple(index, id, "DIRECTION"),
        None => Some(default),
    }
}

/// A `VECTOR`: its direction times its length.
fn vector(index: &Index, p: Option<&Parameter>) -> Option<Vector3> {
    let a = args(index.record(p.and_then(as_ref)?, "VECTOR")?);
    let along = triple(index, a.get(1).and_then(as_ref)?, "DIRECTION")?;
    Some(along * a.get(2).and_then(as_f64)?)
}

fn triple(index: &Index, id: u64, kind: &str) -> Option<Vector3> {
    let v = numbers(args(index.record(id, kind)?).get(1)?)?;
    let at = |i: usize| v.get(i).copied().unwrap_or(0.0);
    Some(Vector3::new(at(0), at(1), at(2)))
}

pub(super) fn list<'a>(p: Option<&'a Parameter<'a>>) -> Option<&'a [Parameter<'a>]> {
    match p {
        Some(Parameter::List(list)) => Some(list),
        _ => None,
    }
}

fn numbers(p: &Parameter) -> Option<Vec<f64>> {
    list(Some(p))?.iter().map(as_f64).collect()
}

/// A degree or a multiplicity.
fn whole(p: &Parameter) -> Option<usize> {
    match p {
        Parameter::Integer(n) => usize::try_from(*n).ok(),
        _ => None,
    }
}

/// `.T.` or `.F.`.
pub(super) fn flag(p: Option<&Parameter>) -> Option<bool> {
    match p {
        Some(Parameter::Enumeration(v)) if v == "T" => Some(true),
        Some(Parameter::Enumeration(v)) if v == "F" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-MOD-3.10: the cone or disc of a turned line looks to the same side as the line turned about its axis.
    #[test]
    fn a_turned_line_looks_to_its_own_side() {
        let (origin, axis) = (Point3::new(1.0, 2.0, 3.0), Vector3::unit_y());
        for (radius, out, rise) in [
            (2.0, 0.5, 1.0),
            (2.0, 0.5, -1.0),
            (2.0, -0.5, 1.0),
            (2.0, -0.5, -1.0),
            (0.0, 0.5, 1.0),
            (0.0, 0.5, -1.0),
            (2.0, 0.5, 0.0),
            (2.0, -0.5, 0.0),
            (0.0, 0.5, 0.0),
        ] {
            let from = origin + Vector3::new(radius, 4.0, 0.0);
            let side = Line(from, from + Vector3::new(out, rise, 0.0));
            let what = format!("{radius} {out} {rise}");
            let before = turned(side, origin, axis);
            let after = turned_line(side, origin, axis).expect(&what);
            for (angle, along) in [(0.3, 0.5), (4.0, 1.5)] {
                let point = before.subs(angle, along);
                let (u, v) = after
                    .search_parameter(point, SPHint2D::None, 100)
                    .expect(&what);
                let (want, normal) = (before.normal(angle, along), after.normal(u, v));
                assert!(normal.near(&want), "{what}: {normal:?}, not {want:?}");
            }
        }
        let skew = Line(
            origin + Vector3::unit_x(),
            origin + Vector3::new(1.0, 1.0, 1.0),
        );
        assert!(turned_line(skew, origin, axis).is_none());
        let even = Line(
            origin + Vector3::unit_x(),
            origin + Vector3::new(1.0, 1.0, 0.0),
        );
        assert!(turned_line(even, origin, axis).is_none());
    }
}
