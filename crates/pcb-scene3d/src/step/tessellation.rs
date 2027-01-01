//! Resource bounds for STEP trimming. Keep the CAD kernel's analytic surfaces
//! and trim topology, but sample splines with finite budgets in each direction.

use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::cone;
use super::geometry::{Cone, Conic, Curve, ElementarySurface, StepSurface, SweptCurve};
use super::shell::Repeats;
use super::{MAX_TRIANGLES, normalize_spline_domain};
use crate::loaders::ModelError;
use truck_geometry::prelude::{BSplineSurface, KnotVec, Processor, RevolutedCurve};
use truck_meshalgo::prelude::*;
use truck_topology::compress::{CompressedEdge, CompressedFace, CompressedShell};

type Range = (f64, f64);

/// Coordinates further out than this do not belong to a component (a kilometre), but would keep
/// the mesher busy without end.
const MAX_COORDINATE_MM: f64 = 1e6;

/// Most chords of a full circle, and the finest tolerance of a sphere or torus in radii: either
/// only matters for radii of metres.
const MAX_CHORDS: f64 = 4096.0;
/// Points of an edge that do not count as repeated: no spline has more, and only circles of some decimetres do.
const USUAL_CHORDS: usize = 257;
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
///
/// # Errors
///
/// [`ModelError::TooLarge`] when the edges of the file have too many chords.
pub(super) fn prepare(
    mut shell: CompressedShell<Point3, Curve, StepSurface>,
    tol: f64,
    mm_per_unit: f64,
    repeats: &mut Repeats,
) -> Result<(CompressedShell<Point3, Curve, Surface>, Vec<Kept>), ModelError> {
    for edge in &mut shell.edges {
        let range = match &edge.curve {
            Curve::Conic(_) => Some(edge.curve.range_tuple()),
            curve => spline_range(curve),
        };
        if let Some(range) = range {
            let samples = profile(&edge.curve, range, tol);
            repeats.spend(samples.len().saturating_sub(USUAL_CHORDS))?;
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
    let shell = CompressedShell {
        vertices: shell.vertices,
        edges: shell.edges,
        faces,
    };
    Ok((shell, kept))
}

/// Triangles that the faces meshed at once may come to. Larger shells are meshed in parts, so that one with too many is
/// given up before all of it is held.
const BATCH: usize = 1_000_000;

/// How many points a curve of a shell from [`prepare`] has.
pub(super) fn chords(curve: &Curve) -> usize {
    match curve {
        Curve::Polyline(line) => line.len(),
        _ => 2,
    }
}

/// About the most triangles that a face from [`prepare`] can have.
fn most_triangles(
    face: &CompressedFace<Surface>,
    edges: &[CompressedEdge<Curve>],
    tol: f64,
) -> usize {
    let outline = face.boundaries.iter().flatten();
    let outline: usize = outline.map(|e| chords(&edges[e.index].curve)).sum();
    let inside = match &face.surface.0 {
        // No more than 64 parts each way.
        StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => 2 * 64 * 64,
        StepSurface::ElementarySurface(e) => match e.as_ref() {
            ElementarySurface::Sphere(_) | ElementarySurface::Torus(_) => face.surface.grid(tol),
            ElementarySurface::Plane(_)
            | ElementarySurface::Cylinder(_)
            | ElementarySurface::Cone(_) => 0,
        },
        StepSurface::SweptCurve(s) => match s.as_ref() {
            SweptCurve::Extruded(_) => 0,
            SweptCurve::Revolved(_) => face.surface.grid(tol),
        },
    };
    outline.saturating_add(inside)
}

/// Meshes a shell from [`prepare`]. The kernel panics on some faces; where panics unwind such a
/// face gets no mesh and the others keep theirs.
///
/// # Errors
///
/// [`ModelError::TooLarge`] for more triangles than a file may have.
pub(super) fn mesh(
    shell: CompressedShell<Point3, Curve, Surface>,
    tol: f64,
) -> Result<Option<Meshed>, ModelError> {
    mesh_within(shell, tol, BATCH, MAX_TRIANGLES)
}

/// [`mesh`] with other limits than [`BATCH`] and [`MAX_TRIANGLES`].
fn mesh_within(
    shell: CompressedShell<Point3, Curve, Surface>,
    tol: f64,
    batch: usize,
    most: usize,
) -> Result<Option<Meshed>, ModelError> {
    let guarded = |shell: &CompressedShell<Point3, Curve, Surface>| {
        catch_unwind(AssertUnwindSafe(|| shell.robust_triangulation(tol))).ok()
    };
    let size = |f| {
        let size = || most_triangles(f, &shell.edges, tol);
        catch_unwind(AssertUnwindSafe(size)).unwrap_or(batch)
    };
    let mut sizes: Vec<usize> = shell.faces.iter().map(size).collect();
    if sizes.iter().fold(0, |sum: usize, n| sum.saturating_add(*n)) <= batch {
        if let Some(meshed) = guarded(&shell) {
            return Ok(Some(meshed));
        }
        // Which face it was is not known: mesh each alone.
        sizes.fill(batch);
    }
    let CompressedShell {
        vertices,
        edges,
        faces,
    } = shell;
    // Some faces with their own edges. What follows needs only the surface of each.
    let meshed = |faces: &[CompressedFace<Surface>]| {
        let mut places = HashMap::new();
        let mut own = Vec::new();
        let mut faces = faces.to_vec();
        for edge in faces.iter_mut().flat_map(|f| &mut f.boundaries).flatten() {
            edge.index = *places.entry(edge.index).or_insert_with(|| {
                own.push(edges[edge.index].clone());
                own.len() - 1
            });
        }
        let part = CompressedShell {
            vertices: Vec::new(),
            edges: own,
            faces,
        };
        guarded(&part).map(|m| m.faces.into_iter().map(|f| f.surface).collect::<Vec<_>>())
    };
    let mut surfaces = Vec::with_capacity(faces.len());
    let mut triangles = 0;
    let (mut left, mut sizes) = (faces.as_slice(), sizes.as_slice());
    while !left.is_empty() {
        let mut sum = 0_usize;
        let fits = sizes.iter().take_while(|n| {
            sum = sum.saturating_add(**n);
            sum <= batch
        });
        let part;
        let taken = fits.count().max(1);
        (part, left) = left.split_at(taken);
        sizes = &sizes[taken..];
        let made = meshed(part).unwrap_or_else(|| {
            let alone = |f| {
                meshed(std::slice::from_ref(f))
                    .and_then(|mut m| m.pop())
                    .flatten()
            };
            part.iter().map(alone).collect()
        });
        let counts = made
            .iter()
            .flatten()
            .map(|m| m.faces().triangle_iter().count());
        triangles += counts.sum::<usize>();
        if triangles > most {
            return Err(ModelError::TooLarge("triangles"));
        }
        surfaces.extend(made);
    }
    let faces = faces
        .into_iter()
        .zip(surfaces)
        .map(|(face, surface)| CompressedFace {
            boundaries: Vec::new(),
            orientation: face.orientation,
            surface,
        });
    let faces = faces.collect();
    let edges = guarded(&CompressedShell {
        vertices,
        edges,
        faces: Vec::new(),
    });
    Ok(edges.map(|edges| CompressedShell { faces, ..edges }))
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

    /// Twice the places of the grid over all of the surface, which are its most triangles. 0 where it has no end.
    fn grid(&self, tol: f64) -> usize {
        let (Some(u), Some(v)) = self.try_range_tuple() else {
            return 0;
        };
        let (us, vs) = self.parameter_division((u, v), tol);
        us.len().saturating_mul(vs.len()).saturating_mul(2)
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

/// Where the search for `point` on a spline surface starts without a hint: the parameters of the nearest place among
/// those of a grid. The kernel finds the same ones, but works out the basis of both directions again for each of the
/// 2601 places. `place` gives the point that a sum of control points stands for.
fn nearest_of_grid<P: control_point::ControlPoint<f64>>(
    surface: &BSplineSurface<P>,
    point: Point3,
    place: impl Fn(P) -> Point3,
) -> (f64, f64) {
    /// As in the kernel.
    const DIVISION: usize = 50;
    // Each line of the grid in one direction, with the control points that count there.
    let lines = |knots: &KnotVec, degree: usize| -> Vec<(f64, Vec<(usize, f64)>)> {
        let (from, to) = (knots[0], knots[knots.len() - 1]);
        let line = |i: usize| {
            let part = i as f64 / DIVISION as f64;
            let at = from * (1.0 - part) + to * part;
            let basis = knots.bspline_basis_functions(degree, at).into_iter();
            (at, basis.enumerate().filter(|(_, b)| *b != 0.0).collect())
        };
        (0..=DIVISION).map(line).collect()
    };
    let us = lines(surface.uknot_vec(), surface.udegree());
    let vs = lines(surface.vknot_vec(), surface.vdegree());
    let points = surface.control_points();
    let mut nearest = (0.0, 0.0);
    let mut least = f64::INFINITY;
    for (u, rows) in &us {
        for (v, columns) in &vs {
            // Summed in the order of the kernel, for the same digits.
            let mut sum = P::origin();
            for (row, b0) in rows.iter().filter_map(|(i, b)| Some((points.get(*i)?, b))) {
                for (p, b1) in columns.iter().filter_map(|(i, b)| Some((row.get(*i)?, b))) {
                    sum += p.to_vec() * (b0 * b1);
                }
            }
            let away = place(sum).distance2(point);
            if away < least {
                least = away;
                nearest = (*u, *v);
            }
        }
    }
    nearest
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
        let hint = match (hint.into(), &self.0) {
            (SPHint2D::None, StepSurface::BSplineSurface(s)) => {
                nearest_of_grid(s, point, |p| p).into()
            }
            (SPHint2D::None, StepSurface::NurbsSurface(s)) => {
                nearest_of_grid(s.non_rationalized(), point, Homogeneous::to_point).into()
            }
            (hint, _) => hint,
        };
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
    use truck_geometry::prelude::{BSplineCurve, NurbsCurve, NurbsSurface, Plane};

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
        let (safe, kept) = prepare(shell, 0.01, 1.0, &mut Repeats::new()).unwrap();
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

    /// PV-MOD-6.1: a shell is meshed in parts, so that too many triangles are never there at once.
    #[test]
    fn a_shell_in_parts_has_the_same_triangles() {
        let corners = [(0., 0.), (4., 0.), (4., 3.), (0., 3.)].map(|(x, y)| Point3::new(x, y, 0.));
        let edge = |a: usize, b: usize| CompressedEdge {
            vertices: (a, b),
            curve: Curve::Polyline(vec![corners[a], corners[b]].into()),
        };
        let face = |edges: [(usize, bool); 3]| CompressedFace {
            boundaries: vec![edges.map(Into::into).to_vec()],
            orientation: true,
            surface: Surface(plane(), 0.01),
        };
        let shell = CompressedShell {
            vertices: corners.to_vec(),
            edges: vec![edge(0, 1), edge(1, 2), edge(2, 0), edge(2, 3), edge(3, 0)],
            faces: vec![
                face([(0, true), (1, true), (2, true)]),
                face([(2, false), (3, true), (4, true)]),
            ],
        };
        let mesh = |batch, most| mesh_within(shell.clone(), 0.01, batch, most);
        let points = |meshed: Meshed| {
            let faces = meshed.faces.iter().map(|f| {
                let mesh = f.surface.as_ref().unwrap();
                (
                    mesh.positions().clone(),
                    mesh.faces().triangle_iter().count(),
                )
            });
            (faces.collect::<Vec<_>>(), meshed.edges.len())
        };
        let whole = points(mesh(1000, 2).unwrap().unwrap());
        assert_eq!(whole.0.len(), 2);
        for batch in [1, 6, 7] {
            assert_eq!(points(mesh(batch, 2).unwrap().unwrap()), whole);
            let refused = mesh(batch, 1).unwrap_err();
            assert_eq!(refused, ModelError::TooLarge("triangles"));
        }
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
    fn a_search_starts_where_the_kernel_starts_it() {
        // Neither knot vector is even, and one has a corner within.
        let knots = || {
            let v = KnotVec::from(vec![0., 0., 0., 0.3, 0.3, 1., 1., 1.]);
            (KnotVec::from(vec![-1., -1., -1., 0.5, 2., 2., 2.]), v)
        };
        let height = |i: usize, k: usize| ((i * 7 + k * 5) % 6) as f64 * 0.31;
        let row = |i: usize| (0..5).map(move |k| Point3::new(i as f64, k as f64, height(i, k)));
        let plain = BSplineSurface::new(knots(), (0..4).map(|i| row(i).collect()).collect());
        let weighted = |i: usize| {
            let weight = move |k: usize| 0.5 + ((i + 2 * k) % 3) as f64;
            let points = row(i).enumerate();
            points.map(move |(k, p)| Vector4::from_point_weight(p, weight(k)))
        };
        let rational = (0..4).map(|i| weighted(i).collect()).collect();
        let rational = NurbsSurface::new(BSplineSurface::new(knots(), rational));
        let kernel = |s: &dyn Fn(f64, f64) -> Point3, p: Point3| {
            let mut best = (f64::INFINITY, (0., 0.));
            for (i, j) in (0..=50).flat_map(|i| (0..=50).map(move |j| (i, j))) {
                let (a, b) = (f64::from(i) / 50., f64::from(j) / 50.);
                let at = (-(1. - a) + 2. * a, 0. * (1. - b) + b);
                let away = s(at.0, at.1).distance2(p);
                if away < best.0 {
                    best = (away, at);
                }
            }
            best.1
        };
        for p in (0..40).map(|n| Point3::new(f64::from(n % 7) * 0.6, f64::from(n % 9) * 0.5, 0.4)) {
            let found = nearest_of_grid(&plain, p, |p| p);
            assert_eq!(found, kernel(&|u, v| plain.subs(u, v), p));
            let found = nearest_of_grid(rational.non_rationalized(), p, Homogeneous::to_point);
            assert_eq!(found, kernel(&|u, v| rational.subs(u, v), p));
        }
    }

    #[test]
    fn failed_samples_do_not_trigger_exponential_subdivision() {
        let data = divide((0., 1.), 0.01, 8, |x| [Point3::new(x, f64::NAN, 0.)]);
        assert_eq!(data, [0., 1.]);
    }
}
