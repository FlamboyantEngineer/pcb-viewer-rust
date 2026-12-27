//! Resource bounds for STEP trimming. Keep the CAD kernel's analytic surfaces
//! and trim topology, but sample splines with finite budgets in each direction.

use std::collections::HashSet;
use std::f64::consts::TAU;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::cone;
use super::geometry::{Cone, Conic, Curve, ElementarySurface, StepSurface, SweptCurve};
use super::normalize_spline_domain;
use truck_geometry::prelude::{Processor, RevolutedCurve};
use truck_meshalgo::prelude::*;
use truck_topology::compress::{CompressedFace, CompressedShell};

type Range = (f64, f64);

/// Coordinates further out than this do not belong to a component (a kilometre), but would keep
/// the mesher busy without end.
const MAX_COORDINATE_MM: f64 = 1e6;

/// Most chords of a full circle, and the finest tolerance of a sphere or torus in radii: either
/// only matters for radii of metres.
const MAX_CHORDS: f64 = 4096.0;
const MIN_RELATIVE_TOLERANCE: f64 = 1e-5;

/// The mesh of a shell before its faces are placed.
pub(super) type Meshed = CompressedShell<Point3, PolylineCurve<Point3>, Option<PolygonMesh>>;

/// A face that remains of a shell.
#[derive(Debug, Clone, Copy)]
pub(super) struct Kept {
    /// Its place among the faces the shell had.
    pub place: usize,
    /// The tip of its cone, where it can reach that.
    pub tip: Option<Point3>,
}

/// Makes a shell safe to mesh, and gives its remaining faces. `mm_per_unit` is
/// the largest scale it is drawn at.
pub(super) fn prepare(
    mut shell: CompressedShell<Point3, Curve, StepSurface>,
    tol: f64,
    mm_per_unit: f64,
) -> (CompressedShell<Point3, Curve, Surface>, Vec<Kept>) {
    for edge in &mut shell.edges {
        let range = match &edge.curve {
            Curve::Conic(_) => Some(edge.curve.range_tuple()),
            curve => spline_range(curve),
        };
        if let Some(range) = range {
            let samples = profile(&edge.curve, range, tol);
            let points: Vec<_> = samples.into_iter().map(|t| edge.curve.subs(t)).collect();
            // Never feed a non-finite spline into recursive subdivision. If a
            // corrupt edge has no valid representation, join its STEP vertices.
            edge.curve = Curve::Polyline(if points.iter().all(|p| p.to_vec().is_finite()) {
                points.into()
            } else {
                let (a, b) = edge.vertices;
                vec![shell.vertices[a], shell.vertices[b]].into()
            });
        }
    }
    let limit = MAX_COORDINATE_MM / mm_per_unit;
    let near = |p: &Point3| [p.x, p.y, p.z].iter().all(|v| v.abs() <= limit);
    let edges_near: Vec<bool> = shell
        .edges
        .iter()
        .map(|e| match &e.curve {
            Curve::Polyline(line) => line.iter().all(near),
            curve => near(&curve.front()) && near(&curve.back()),
        })
        .collect();
    let mut kept = Vec::new();
    let faces = shell
        .faces
        .into_iter()
        .enumerate()
        .filter_map(|(i, mut f)| {
            // A missing coedge can leave an empty wire. Never pass such a wire
            // through as an untrimmed face or shift the remaining colour indices.
            if f.boundaries.iter().any(|wire| {
                wire.is_empty()
                    || !wire
                        .iter()
                        .all(|e| e.index < edges_near.len() && edges_near[e.index])
            }) {
                return None;
            }
            normalize_spline_domain(&mut f.surface);
            let mut tip = None;
            if let StepSurface::ElementarySurface(e) = &mut f.surface
                && let ElementarySurface::Cone(cone) = e.as_mut()
            {
                let used = || f.boundaries.iter().flatten().map(|e| e.index);
                let is_joined = used().collect::<HashSet<_>>().len() < used().count();
                let edges = used().map(|e| &shell.edges[e].curve);
                tip = cone::start_at_tip(cone, edges, is_joined);
            }
            // A surface with no finite frame (a plane with a degenerate reference
            // direction) never finishes meshing (S4-2); leave the face out.
            if !has_size(&f.surface) || !evaluates(&f.surface) || !spline_near(&f.surface, near) {
                return None;
            }
            kept.push(Kept { place: i, tip });
            Some(CompressedFace {
                boundaries: f.boundaries,
                orientation: f.orientation,
                surface: Surface(f.surface, tol),
            })
        })
        .collect();
    (
        CompressedShell {
            vertices: shell.vertices,
            edges: shell.edges,
            faces,
        },
        kept,
    )
}

/// Meshes a shell from [`prepare`]. The kernel panics on some faces; where panics unwind such a
/// face gets no mesh and the others keep theirs.
pub(super) fn mesh(shell: CompressedShell<Point3, Curve, Surface>, tol: f64) -> Option<Meshed> {
    let guarded = |shell: &CompressedShell<Point3, Curve, Surface>| {
        catch_unwind(AssertUnwindSafe(|| shell.robust_triangulation(tol))).ok()
    };
    if let Some(meshed) = guarded(&shell) {
        return Some(meshed);
    }
    // Which face it was is not known: mesh each with its own edges.
    let faces = shell.faces.iter().map(|face| {
        let mut face = face.clone();
        let mut edges = Vec::new();
        for edge in face.boundaries.iter_mut().flatten() {
            edges.push(shell.edges[edge.index].clone());
            edge.index = edges.len() - 1;
        }
        let single = CompressedShell {
            vertices: Vec::new(),
            edges,
            faces: vec![face.clone()],
        };
        CompressedFace {
            boundaries: Vec::new(),
            orientation: face.orientation,
            surface: guarded(&single)
                .and_then(|mut m| m.faces.pop())
                .and_then(|f| f.surface),
        }
    });
    let faces = faces.collect();
    let edges = guarded(&CompressedShell {
        vertices: shell.vertices,
        edges: shell.edges,
        faces: Vec::new(),
    })?;
    Some(CompressedShell { faces, ..edges })
}

/// Whether a sphere or torus has a radius to mesh by.
fn has_size(surface: &StepSurface) -> bool {
    match surface {
        StepSurface::ElementarySurface(e) => match e.as_ref() {
            ElementarySurface::Sphere(s) => s.entity().0.radius() > 0.0,
            ElementarySurface::Torus(t) => {
                let t = t.entity();
                t.small_radius() > 0.0 && t.large_radius() + t.small_radius() > 0.0
            }
            _ => true,
        },
        _ => true,
    }
}

/// Whether the control points a surface is made of are all `near`.
fn spline_near(surface: &StepSurface, near: impl Fn(&Point3) -> bool) -> bool {
    // A weight of 0 gives a point that is not finite, which `near` refuses; such a control
    // point is a direction rather than a place.
    let rational = |p: &Vector4| p.w.so_small() || near(&Point3::from_homogeneous(*p));
    let curve = match surface {
        StepSurface::BSplineSurface(s) => {
            return s.control_points().iter().flatten().all(near);
        }
        StepSurface::NurbsSurface(s) => {
            return s.control_points().iter().flatten().all(rational);
        }
        StepSurface::SweptCurve(s) => match s.as_ref() {
            SweptCurve::Extruded(c) => c.entity_curve(),
            SweptCurve::Revolved(c) => c.entity().entity_curve(),
        },
        StepSurface::ElementarySurface(_) => return true,
    };
    match curve {
        Curve::BSplineCurve(c) => c.control_points().iter().all(near),
        Curve::NurbsCurve(c) => c.control_points().iter().all(rational),
        _ => true,
    }
}

/// Whether the surface has a finite point and normal at one of a few parameters.
fn evaluates(surface: &StepSurface) -> bool {
    [(0.5, 0.5), (0.25, 0.75), (0.75, 0.25)]
        .iter()
        .any(|&(u, v)| surface.subs(u, v).to_vec().is_finite() && surface.normal(u, v).is_finite())
}

/// Non-clamped spline knots extend past the drawable interval. Outside that
/// interval a rational basis can have zero weight and return a non-finite point.
fn spline_range(curve: &Curve) -> Option<Range> {
    let active = |k: &[f64], degree| (k[degree], k[k.len() - 1 - degree]);
    Some(match curve {
        Curve::BSplineCurve(c) => active(c.knot_vec(), c.degree()),
        Curve::NurbsCurve(c) => active(c.knot_vec(), c.degree()),
        _ => return None,
    })
}

/// Refine a family of cross sections along a single axis. Splitting both
/// axes whenever either bends creates a quadratic grid for a fine rib on a
/// nearly straight extrusion. Sample quarter points too, to catch inflections.
fn divide<const N: usize>(
    (start, end): Range,
    tol: f64,
    depth: usize,
    sample: impl Fn(f64) -> [Point3; N],
) -> Vec<f64> {
    let mut out = vec![start];
    let mut pending = vec![(start, end, depth)];
    while let Some((a, b, remaining)) = pending.pop() {
        let mid = a.midpoint(b);
        if remaining > 0 && a < mid && mid < b {
            let p = sample(a);
            let q = sample(b);
            let split = [0.5, 0.25, 0.75].into_iter().any(|t| {
                let r = sample(a + (b - a) * t);
                (0..N).any(|i| {
                    let err = r[i].distance2(p[i] + (q[i] - p[i]) * t);
                    err.is_finite() && err > tol * tol
                })
            });
            if split {
                pending.push((mid, b, remaining - 1));
                pending.push((a, mid, remaining - 1));
                continue;
            }
        }
        out.push(b);
    }
    out
}

/// Parameters along a curve that keep its chords within `tol`, in bounded number.
fn profile(curve: &Curve, range: Range, tol: f64) -> Vec<f64> {
    match curve {
        Curve::Line(_) | Curve::Polyline(_) => curve.parameter_division(range, tol).0,
        Curve::Conic(Conic::Ellipse(e)) => {
            let m = e.transform();
            let radius = (m[0].truncate().magnitude()).max(m[1].truncate().magnitude());
            let chord = 2.0 * (1.0 - (tol / radius).min(0.8)).acos();
            even(range, chord)
        }
        _ => divide(range, tol, 8, |t| [curve.subs(t)]),
    }
}

/// Parameters that divide a range of angles into equal parts of at most `chord`, though never
/// into more than [`MAX_CHORDS`] for a full turn.
fn even((start, end): Range, chord: f64) -> Vec<f64> {
    let most = (MAX_CHORDS * (end - start).abs() / TAU).ceil().max(1.0);
    // A chord of 0 or one that is not a number gives `most`.
    let parts = (1.0 + ((end - start).abs() / chord).floor()).min(most);
    let parts = if parts.is_finite() { parts as usize } else { 1 };
    (0..=parts)
        .map(|i| {
            let t = i as f64 / parts as f64;
            start * (1.0 - t) + end * t
        })
        .collect()
}

/// The division of a surface of revolution: its profile, and the turn by its largest radius.
fn revolved<C: ParametricCurve3D>(
    surface: &Processor<RevolutedCurve<C>, Matrix4>,
    (u, v): (Range, Range),
    tol: f64,
    profile: impl Fn(&C, Range) -> Vec<f64>,
) -> (Vec<f64>, Vec<f64>) {
    // Turning a surface over swaps its parameters.
    let (along, angle) = if surface.orientation() {
        (u, v)
    } else {
        (v, u)
    };
    let body = surface.entity();
    let along = profile(body.entity_curve(), along);
    let radius = along
        .iter()
        .map(|&t| {
            let d = body.entity_curve().subs(t) - body.origin();
            (d - body.axis() * d.dot(body.axis())).magnitude()
        })
        .fold(0.0, f64::max);
    let around = even(angle, (1.0 - (tol / radius).min(0.5)).acos());
    if surface.orientation() {
        (along, around)
    } else {
        (around, along)
    }
}

#[derive(Clone)]
pub(super) struct Surface(StepSurface, f64);

impl Surface {
    /// The surface, when it is a cone up to its tip.
    fn cone(&self) -> Option<&Cone> {
        match &self.0 {
            StepSurface::ElementarySurface(e) => match e.as_ref() {
                ElementarySurface::Cone(cone) => cone::has_tip(cone).then_some(cone),
                _ => None,
            },
            _ => None,
        }
    }

    fn spline(&self) -> bool {
        matches!(
            self.0,
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_)
        )
    }
}

impl ParameterDivision2D for Surface {
    fn parameter_division(&self, (u, v): (Range, Range), tol: f64) -> (Vec<f64>, Vec<f64>) {
        match &self.0 {
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => {}
            StepSurface::ElementarySurface(e) => {
                // The kernel refuses tolerances that are too large or small for a radius.
                let tol = match e.as_ref() {
                    ElementarySurface::Plane(_) => tol,
                    ElementarySurface::Sphere(s) => {
                        let r = s.entity().0.radius();
                        tol.min(0.5 * r).max(MIN_RELATIVE_TOLERANCE * r)
                    }
                    ElementarySurface::Torus(t) => {
                        let (r, reach) = (
                            t.entity().small_radius(),
                            t.entity().small_radius() + t.entity().large_radius(),
                        );
                        tol.min(0.5 * r).max(MIN_RELATIVE_TOLERANCE * reach)
                    }
                    ElementarySurface::Cylinder(s) | ElementarySurface::Cone(s) => {
                        return revolved(s, (u, v), tol, |_, (a, b)| vec![a, b]);
                    }
                };
                return self.0.parameter_division((u, v), tol);
            }
            StepSurface::SweptCurve(s) => {
                return match s.as_ref() {
                    SweptCurve::Extruded(c) => (profile(c.entity_curve(), u, tol), vec![v.0, v.1]),
                    SweptCurve::Revolved(c) => {
                        revolved(c, (u, v), tol, |curve, range| profile(curve, range, tol))
                    }
                };
            }
        }
        let sections = |(a, b): Range| [a, a.midpoint(b), b];
        let xs = divide(u, tol, 6, |x| sections(v).map(|y| self.subs(x, y)));
        let ys = divide(v, tol, 6, |y| sections(u).map(|x| self.subs(x, y)));
        (xs, ys)
    }
}

impl SearchParameter<D2> for Surface {
    type Point = Point3;
    fn search_parameter<H: Into<SPHint2D>>(
        &self,
        point: Point3,
        hint: H,
        trials: usize,
    ) -> Option<(f64, f64)> {
        if let Some(cone) = self.cone() {
            return cone::parameters(cone, point, hint.into());
        }
        if !self.spline() {
            return self.0.search_parameter(point, hint, trials);
        }
        // A CAD edge can be within the requested tolerance without lying
        // exactly on its supporting surface. Reuse the preceding UV solution.
        let (u, v) = self
            .0
            .search_nearest_parameter(point, hint, trials.min(16))?;
        (self.subs(u, v).distance2(point) <= self.1 * self.1).then_some((u, v))
    }
}

impl SearchNearestParameter<D2> for Surface {
    type Point = Point3;
    fn search_nearest_parameter<H: Into<SPHint2D>>(
        &self,
        point: Point3,
        hint: H,
        trials: usize,
    ) -> Option<(f64, f64)> {
        if self.spline() {
            return None;
        }
        self.0.search_nearest_parameter(point, hint, trials)
    }
}

impl ParametricSurface for Surface {
    type Point = Point3;
    type Vector = Vector3;
    fn subs(&self, u: f64, v: f64) -> Point3 {
        self.0.subs(u, v)
    }
    fn uder(&self, u: f64, v: f64) -> Vector3 {
        self.0.uder(u, v)
    }
    fn vder(&self, u: f64, v: f64) -> Vector3 {
        self.0.vder(u, v)
    }
    fn uuder(&self, u: f64, v: f64) -> Vector3 {
        self.0.uuder(u, v)
    }
    fn uvder(&self, u: f64, v: f64) -> Vector3 {
        self.0.uvder(u, v)
    }
    fn vvder(&self, u: f64, v: f64) -> Vector3 {
        self.0.vvder(u, v)
    }
    fn parameter_range(&self) -> (ParameterRange, ParameterRange) {
        self.0.parameter_range()
    }
    fn u_period(&self) -> Option<f64> {
        self.0.u_period()
    }
    fn v_period(&self) -> Option<f64> {
        self.0.v_period()
    }
}
impl ParametricSurface3D for Surface {
    fn normal(&self, u: f64, v: f64) -> Vector3 {
        self.0.normal(u, v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truck_geometry::prelude::{BSplineCurve, BSplineSurface, KnotVec, NurbsCurve, Plane};
    use truck_topology::compress::CompressedEdge;

    fn plane() -> StepSurface {
        StepSurface::ElementarySurface(Box::new(ElementarySurface::Plane(Plane::new(
            Point3::origin(),
            Point3::new(1., 0., 0.),
            Point3::new(0., 1., 0.),
        ))))
    }

    #[test]
    fn periodic_rational_edge_on_a_plane_stays_in_its_active_interval() {
        // Three rational arcs. The two extension knots lie outside the circle.
        let knots = KnotVec::from(vec![-1., 0., 0., 1., 1., 2., 2., 3., 3., 4.]);
        let y = 3_f64.sqrt() * 0.5;
        let control = vec![
            Vector4::new(1., 0., 0., 1.),
            Vector4::new(0.5, y, 0., 0.5),
            Vector4::new(-0.5, y, 0., 1.),
            Vector4::new(-1., 0., 0., 0.5),
            Vector4::new(-0.5, -y, 0., 1.),
            Vector4::new(0.5, -y, 0., 0.5),
            Vector4::new(1., 0., 0., 1.),
        ];
        let curve = Curve::NurbsCurve(NurbsCurve::new(BSplineCurve::new(knots, control)));
        assert_eq!(spline_range(&curve), Some((0., 3.)));
        let shell = CompressedShell {
            vertices: vec![Point3::new(1., 0., 0.)],
            edges: vec![CompressedEdge {
                vertices: (0, 0),
                curve,
            }],
            faces: vec![
                CompressedFace {
                    boundaries: vec![vec![]],
                    orientation: true,
                    surface: plane(),
                },
                CompressedFace {
                    boundaries: vec![vec![(0, true).into()]],
                    orientation: true,
                    surface: plane(),
                },
            ],
        };
        let (safe, kept) = prepare(shell, 0.01, 1.0);
        assert!(matches!(
            kept[..],
            [Kept {
                place: 1,
                tip: None
            }]
        ));
        let Curve::Polyline(line) = &safe.edges[0].curve else {
            panic!()
        };
        assert!((16..=257).contains(&line.len()));
        assert!(
            line.iter()
                .all(|p| (p.to_vec().magnitude() - 1.).abs() < 1e-9)
        );
        let mesh = safe.robust_triangulation(0.01);
        assert!(
            mesh.faces[0]
                .surface
                .as_ref()
                .unwrap()
                .faces()
                .triangle_iter()
                .count()
                >= 14
        );
    }

    #[test]
    fn surface_refinement_only_splits_the_curved_axis_and_has_a_limit() {
        let surface = BSplineSurface::new(
            (KnotVec::bezier_knot(2), KnotVec::bezier_knot(1)),
            [0., 1., 2.]
                .map(|x| vec![Point3::new(x, 0., x * x), Point3::new(x, 7., x * x)])
                .to_vec(),
        );
        let surface = Surface(StepSurface::BSplineSurface(Box::new(surface)), 1e-6);
        let (xs, ys) = surface.parameter_division(((0., 1.), (0., 1.)), 1e-6);
        assert_eq!(xs.len(), 65);
        assert_eq!(ys, [0., 1.]);
    }

    #[test]
    fn failed_samples_do_not_trigger_exponential_subdivision() {
        let data = divide((0., 1.), 0.01, 8, |x| [Point3::new(x, f64::NAN, 0.)]);
        assert_eq!(data, [0., 1.]);
    }
}
