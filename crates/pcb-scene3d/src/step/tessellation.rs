//! Resource bounds for STEP trimming. Keep the CAD kernel's analytic surfaces
//! and trim topology, but sample splines with finite budgets in each direction.

use super::{StepSurface, normalize_spline_domain};
use truck_meshalgo::prelude::*;
use truck_stepio::r#in::alias::{Curve2D, Curve3D};
use truck_topology::compress::{CompressedFace, CompressedShell};

type Range = (f64, f64);

pub(super) struct Faces {
    pub total: usize,
    pub kept: Vec<usize>,
}

pub(super) fn prepare(
    mut shell: CompressedShell<Point3, Curve3D, StepSurface>,
    tol: f64,
) -> (CompressedShell<Point3, Curve3D, Surface>, Faces) {
    for edge in &mut shell.edges {
        if let Some(range) = spline_range(&edge.curve) {
            let evaluate = |t| [edge.curve.subs(t)];
            let samples = divide(range, tol, 8, evaluate);
            let points: Vec<_> = samples.into_iter().map(|t| edge.curve.subs(t)).collect();
            // Never feed a non-finite spline into recursive subdivision. If a
            // corrupt edge has no valid representation, join its STEP vertices.
            edge.curve = Curve3D::Polyline(if points.iter().all(|p| p.to_vec().is_finite()) {
                points.into()
            } else {
                let (a, b) = edge.vertices;
                vec![shell.vertices[a], shell.vertices[b]].into()
            });
        }
    }
    let mut original = Faces {
        total: shell.faces.len(),
        kept: Vec::new(),
    };
    let faces = shell
        .faces
        .into_iter()
        .enumerate()
        .filter_map(|(i, mut f)| {
            // A missing coedge can leave an empty wire. Never pass such a wire
            // through as an untrimmed face or shift the remaining colour indices.
            if f.boundaries
                .iter()
                .any(|wire| wire.is_empty() || wire.iter().any(|e| e.index >= shell.edges.len()))
            {
                return None;
            }
            normalize_spline_domain(&mut f.surface);
            // A surface with no finite frame (a plane with a degenerate reference
            // direction) never finishes meshing (S4-2); leave the face out.
            if !evaluates(&f.surface) {
                return None;
            }
            original.kept.push(i);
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
        original,
    )
}

/// Whether the surface has a finite point and normal at one of a few parameters.
fn evaluates(surface: &StepSurface) -> bool {
    [(0.5, 0.5), (0.25, 0.75), (0.75, 0.25)]
        .iter()
        .any(|&(u, v)| surface.subs(u, v).to_vec().is_finite() && surface.normal(u, v).is_finite())
}

/// Non-clamped spline knots extend past the drawable interval. Outside that
/// interval a rational basis can have zero weight and return a non-finite point.
fn spline_range(curve: &Curve3D) -> Option<Range> {
    let active = |k: &[f64], degree| (k[degree], k[k.len() - 1 - degree]);
    Some(match curve {
        Curve3D::BSplineCurve(c) => active(c.knot_vec(), c.degree()),
        Curve3D::NurbsCurve(c) => active(c.knot_vec(), c.degree()),
        Curve3D::PCurve(c) => match c.curve().as_ref() {
            Curve2D::BSplineCurve(s) => active(s.knot_vec(), s.degree()),
            Curve2D::NurbsCurve(s) => active(s.knot_vec(), s.degree()),
            _ => c.range_tuple(),
        },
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

#[derive(Clone)]
pub(super) struct Surface(StepSurface, f64);

impl Surface {
    fn spline(&self) -> bool {
        matches!(
            self.0,
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_)
        )
    }
}

impl ParameterDivision2D for Surface {
    fn parameter_division(&self, (u, v): (Range, Range), tol: f64) -> (Vec<f64>, Vec<f64>) {
        if !self.spline() {
            return self.0.parameter_division((u, v), tol);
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
    use truck_modeling::{BSplineCurve, BSplineSurface, KnotVec, NurbsCurve, Plane};
    use truck_stepio::r#in::alias::{ElementarySurface, PCurve};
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
            Vector3::new(1., 0., 1.),
            Vector3::new(0.5, y, 0.5),
            Vector3::new(-0.5, y, 1.),
            Vector3::new(-1., 0., 0.5),
            Vector3::new(-0.5, -y, 1.),
            Vector3::new(0.5, -y, 0.5),
            Vector3::new(1., 0., 1.),
        ];
        let circle = Curve2D::NurbsCurve(NurbsCurve::new(BSplineCurve::new(knots, control)));
        let curve = Curve3D::PCurve(PCurve::new(Box::new(circle), Box::new(plane())));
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
        let (safe, faces) = prepare(shell, 0.01);
        assert_eq!(faces.kept, [1]);
        let Curve3D::Polyline(line) = &safe.edges[0].curve else {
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
