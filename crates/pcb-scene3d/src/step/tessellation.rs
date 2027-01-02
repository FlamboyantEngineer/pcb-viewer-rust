//! Resource bounds for STEP trimming. Keep the CAD kernel's analytic surfaces
//! and trim topology, but sample splines with finite budgets in each direction.

use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;
use std::ops::Bound;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::cone;
use super::ends::{Part, active};
use super::geometry::{Cone, Conic, Curve, ElementarySurface, StepSurface, SweptCurve};
use super::poles::{self, Ring};
use super::shell::Repeats;
use super::{MAX_TRIANGLES, normalize_spline_domain};
use crate::jobs;
use crate::loaders::ModelError;
use truck_geometry::prelude::{BSplineSurface, KnotVec, Processor, RevolutedCurve};
use truck_meshalgo::prelude::*;
use truck_topology::compress::{
    CompressedEdge, CompressedEdgeIndex, CompressedFace, CompressedShell,
};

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
/// Most places of a grid times chords of the outline around it. A face that would have more, as one whose edges lie far
/// off its surface can, gets a coarser grid.
const MAX_COMPARISONS: usize = 200_000_000;
/// Most rows that are added to the grid of a straight surface.
const MAX_ROWS: usize = 64;

/// A shell that is safe to mesh.
pub(super) type Prepared = CompressedShell<Point3, Curve, Surface>;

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
    shell: CompressedShell<Point3, Part, StepSurface>,
    tol: f64,
    mm_per_unit: f64,
    repeats: &mut Repeats,
) -> Result<(Prepared, Vec<Kept>), ModelError> {
    let CompressedShell {
        vertices,
        edges,
        faces,
    } = shell;
    let edge = |edge: CompressedEdge<Part>| {
        let (a, b) = edge.vertices;
        let curve = chords_of(edge.curve, [vertices[a], vertices[b]], tol, repeats);
        curve.map(|curve| CompressedEdge {
            vertices: edge.vertices,
            curve,
        })
    };
    let edges: Vec<_> = edges.into_iter().map(edge).collect::<Result<_, _>>()?;
    let limit = MAX_COORDINATE_MM / mm_per_unit;
    let near = |p: &Point3| [p.x, p.y, p.z].iter().all(|v| v.abs() <= limit);
    let edges_near: Vec<bool> = edges
        .iter()
        .map(|e| match &e.curve {
            Curve::Polyline(line) => line.iter().all(near),
            curve => near(&curve.front()) && near(&curve.back()),
        })
        .collect();
    let mut kept = Vec::new();
    let faces = faces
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
                let edges = used().map(|e| &edges[e].curve);
                tip = cone::start_at_tip(cone, edges, is_joined);
            }
            poles::prepare(&mut f.surface, &mut f.boundaries, &edges);
            let outline = f
                .boundaries
                .iter()
                .flatten()
                .map(|e| chords(&edges[e.index].curve))
                .sum();
            // A surface with no finite frame (a plane with a degenerate reference
            // direction) never finishes meshing (S4-2); leave the face out.
            if !has_size(&f.surface) || !evaluates(&f.surface) || !spline_near(&f.surface, near) {
                return None;
            }
            kept.push(Kept { place: i, tip });
            let surface = Surface::new(f.surface, tol, outline).within(limit);
            surface.turn_backward_outline(&mut f.boundaries, &edges);
            Some(CompressedFace {
                boundaries: f.boundaries,
                orientation: f.orientation,
                surface,
            })
        })
        .collect();
    let shell = CompressedShell {
        vertices,
        edges,
        faces,
    };
    Ok((shell, kept))
}

/// The chords of an edge between its vertices, or the straight edge that it is.
fn chords_of(
    part: Part,
    ends: [Point3; 2],
    tol: f64,
    repeats: &mut Repeats,
) -> Result<Curve, ModelError> {
    let curve = &part.curve;
    if matches!(curve, Curve::Line(_)) {
        return Ok(part.curve);
    }
    let mut points: Vec<Point3> = Vec::new();
    for range in part.pieces() {
        let samples = profile(curve, range, tol);
        // The second piece starts at the seam, where the first one ends.
        let known = usize::from(!points.is_empty());
        points.extend(samples.into_iter().skip(known).map(|t| curve.subs(t)));
    }
    // The points of a polyline are those of the file.
    if !matches!(curve, Curve::Polyline(_)) {
        repeats.more_chords(points.len().saturating_sub(USUAL_CHORDS))?;
    }
    // Never feed a non-finite spline into recursive subdivision. If a
    // corrupt edge has no valid representation, join its STEP vertices.
    if points.len() < 2 || !points.iter().all(|p| p.to_vec().is_finite()) {
        return Ok(Curve::Polyline(ends.to_vec().into()));
    }
    // The next edge starts at the vertex. Where this one goes a hair past it, the outline would turn
    // back on itself, and the mesher would join a corner to one far away.
    let last = points.len() - 1;
    for (place, end) in [(0, ends[0]), (last, ends[1])] {
        if points[place].distance(end) <= tol {
            points[place] = end;
        }
    }
    Ok(Curve::Polyline(points.into()))
}

/// Triangles that the faces meshed at once may come to. Larger shells are meshed in parts, so that one with too many is
/// given up before all of it is held.
const BATCH: usize = 1_000_000;

/// Triangles that the shells meshed at once may come to. That is enough to keep the threads busy, and little to hold.
const WAITING: usize = 200_000;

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
    let inside = match &face.surface.shape {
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

/// A shell from [`prepare`] with what meshing it takes.
pub(super) struct Measured {
    shell: Prepared,
    tol: f64,
    /// [`most_triangles`] of each face.
    sizes: Vec<usize>,
}

impl Measured {
    pub(super) fn new(shell: Prepared, tol: f64) -> Self {
        let size = |f| {
            let size = || most_triangles(f, &shell.edges, tol);
            catch_unwind(AssertUnwindSafe(size)).unwrap_or(BATCH)
        };
        let sizes = shell.faces.iter().map(size).collect();
        Self { shell, tol, sizes }
    }

    fn size(&self) -> usize {
        self.sizes.iter().fold(0, |sum, n| sum.saturating_add(*n))
    }
}

/// Shells that wait to be meshed at once. The kernel shares the faces of a shell between threads; to hand over each of
/// thousands of small ones would take longer than to mesh them.
#[derive(Default)]
pub(super) struct Batch {
    shells: Vec<Measured>,
    size: usize,
}

impl Batch {
    /// Whether the batch must be meshed before it can take `next`.
    pub(super) fn is_full_for(&self, next: &Measured) -> bool {
        self.shells.last().is_some_and(|last| {
            last.tol.to_bits() != next.tol.to_bits()
                || self.size.saturating_add(next.size()) > WAITING
        })
    }

    pub(super) fn push(&mut self, next: Measured) {
        self.size = self.size.saturating_add(next.size());
        self.shells.push(next);
    }

    /// Meshes the shells that wait, in their order. The kernel panics on some faces; where panics unwind such a
    /// face gets no mesh and the others keep theirs.
    ///
    /// # Errors
    ///
    /// [`ModelError::TooLarge`] for more triangles than a file may have.
    pub(super) fn mesh(&mut self) -> Result<Vec<Option<Meshed>>, ModelError> {
        self.size = 0;
        let mut shells = std::mem::take(&mut self.shells);
        if shells.len() > 1 {
            let counts: Vec<_> = shells.iter().map(|s| Counts::of(&s.shell)).collect();
            let tol = shells[0].tol;
            let whole = joined(shells.into_iter().map(|s| (s.shell, s.sizes)));
            let meshed = guarded(&whole.0, tol);
            if let Some(mut meshed) = meshed {
                finish(&whole.0, tol, &mut meshed);
                return Ok(parted(meshed, &counts).map(Some).collect());
            }
            // Which shell it was is not known: mesh each alone.
            let (whole, mut sizes) = whole;
            shells = parted(whole, &counts)
                .map(|shell| {
                    let rest = sizes.split_off(shell.faces.len());
                    let sizes = std::mem::replace(&mut sizes, rest);
                    Measured { shell, tol, sizes }
                })
                .collect();
        }
        let meshed = shells
            .into_iter()
            .map(|shell| mesh_within(shell, BATCH, MAX_TRIANGLES));
        meshed.collect()
    }
}

/// How many vertices, edges and faces a shell has.
struct Counts([usize; 3]);

impl Counts {
    fn of<C, S>(shell: &CompressedShell<Point3, C, S>) -> Self {
        Self([shell.vertices.len(), shell.edges.len(), shell.faces.len()])
    }
}

/// Shells as one, each with its own vertices and edges.
fn joined(shells: impl Iterator<Item = (Prepared, Vec<usize>)>) -> (Prepared, Vec<usize>) {
    let mut out = Prepared {
        vertices: Vec::new(),
        edges: Vec::new(),
        faces: Vec::new(),
    };
    let mut all_sizes = Vec::new();
    for (shell, sizes) in shells {
        let Counts([vertices, edges, _]) = Counts::of(&out);
        out.vertices.extend(shell.vertices);
        out.edges.extend(shell.edges.into_iter().map(|mut edge| {
            edge.vertices = (edge.vertices.0 + vertices, edge.vertices.1 + vertices);
            edge
        }));
        out.faces.extend(shell.faces.into_iter().map(|mut face| {
            for edge in face.boundaries.iter_mut().flatten() {
                edge.index += edges;
            }
            face
        }));
        all_sizes.extend(sizes);
    }
    (out, all_sizes)
}

/// The shells that [`joined`] made one of.
fn parted<C, S>(
    whole: CompressedShell<Point3, C, S>,
    counts: &[Counts],
) -> impl Iterator<Item = CompressedShell<Point3, C, S>> {
    let CompressedShell {
        vertices,
        edges,
        faces,
    } = whole;
    let (mut vertices, mut edges) = (vertices.into_iter(), edges.into_iter());
    let mut faces = faces.into_iter();
    let (mut first_vertex, mut first_edge) = (0, 0);
    counts.iter().map(move |Counts([v, e, f])| {
        let edges = edges.by_ref().take(*e).map(|mut edge| {
            let (a, b) = edge.vertices;
            edge.vertices = (a - first_vertex, b - first_vertex);
            edge
        });
        let faces = faces.by_ref().take(*f).map(|mut face| {
            for edge in face.boundaries.iter_mut().flatten() {
                edge.index -= first_edge;
            }
            face
        });
        let shell = CompressedShell {
            vertices: vertices.by_ref().take(*v).collect(),
            edges: edges.collect(),
            faces: faces.collect(),
        };
        first_vertex += v;
        first_edge += e;
        shell
    })
}

/// Gives the faces of a whole shell the rows that they lack.
fn finish(shell: &Prepared, tol: f64, meshed: &mut Meshed) {
    let made = meshed.faces.iter_mut().map(|face| &mut face.surface);
    add_rows(&shell.faces, &shell.edges, tol, made);
}

/// Meshes a shell in parts of `batch` triangles, `most` in all.
fn mesh_within(shell: Measured, batch: usize, most: usize) -> Result<Option<Meshed>, ModelError> {
    let size = shell.size();
    let Measured {
        shell,
        tol,
        mut sizes,
    } = shell;
    if size <= batch {
        if let Some(mut meshed) = guarded(&shell, tol) {
            finish(&shell, tol, &mut meshed);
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
    let meshed = |faces: &[CompressedFace<Surface>]| surfaces_of(faces, &edges, tol);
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
        let mut made = meshed(part).unwrap_or_else(|| {
            let alone = |f| {
                meshed(std::slice::from_ref(f))
                    .and_then(|mut m| m.pop())
                    .flatten()
            };
            part.iter().map(alone).collect()
        });
        add_rows(part, &edges, tol, made.iter_mut());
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
    let edges = CompressedShell {
        vertices,
        edges,
        faces: Vec::new(),
    };
    let edges = guarded(&edges, tol);
    Ok(edges.map(|edges| CompressedShell { faces, ..edges }))
}

fn guarded(shell: &Prepared, tol: f64) -> Option<Meshed> {
    catch_unwind(AssertUnwindSafe(|| shell.robust_triangulation(tol))).ok()
}

/// The meshes of some faces, each with its own edges. `None` where the kernel panics on one of them.
fn surfaces_of(
    faces: &[CompressedFace<Surface>],
    edges: &[CompressedEdge<Curve>],
    tol: f64,
) -> Option<Vec<Option<PolygonMesh>>> {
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
    let meshed = guarded(&part, tol)?;
    Some(meshed.faces.into_iter().map(|f| f.surface).collect())
}

/// Meshes those faces again with more rows where a triangle cuts through the body, see [`Surface::with_rows`].
fn add_rows<'a>(
    faces: &[CompressedFace<Surface>],
    edges: &[CompressedEdge<Curve>],
    tol: f64,
    made: impl Iterator<Item = &'a mut Option<PolygonMesh>>,
) {
    let mut cut: Vec<_> = faces
        .iter()
        .zip(made)
        .filter_map(|(face, made)| {
            let axis = face.surface.straight()?;
            let is_cut = face.surface.is_cut_through(made.as_ref()?);
            is_cut.then_some((face, axis, made))
        })
        .collect();
    let denser = |i: usize| {
        let (face, axis, _) = &cut[i];
        // A face on which the kernel panics stays as it is.
        let work = || with_more_rows(face, *axis, edges, tol);
        catch_unwind(AssertUnwindSafe(work)).ok().flatten()
    };
    let denser = jobs::run(cut.len(), denser);
    for ((_, _, made), denser) in cut.iter_mut().zip(denser) {
        if denser.is_some() {
            **made = denser;
        }
    }
}

/// The mesh of a face with as many rows as it takes for no triangle to cut through the body, or with the most there can
/// be.
fn with_more_rows(
    face: &CompressedFace<Surface>,
    axis: Axis,
    edges: &[CompressedEdge<Curve>],
    tol: f64,
) -> Option<PolygonMesh> {
    /// Times that the rows are halved. Few faces need more than one.
    const ROUNDS: usize = 4;
    let outline = face.boundaries.iter().flatten();
    let curves = outline.map(|e| &edges[e.index].curve);
    let corners = curves.flat_map(|c| [c.front(), c.back()]);
    let mut rows = face.surface.heights(axis, corners);
    let mut made = None;
    for _ in 0..ROUNDS {
        let between = rows.windows(2).map(|r| r[0].midpoint(r[1]));
        rows.extend(between.collect::<Vec<_>>());
        rows.sort_by(f64::total_cmp);
        if rows.len() > MAX_ROWS {
            break;
        }
        let denser = CompressedFace {
            surface: face.surface.with_rows(rows.clone()),
            ..face.clone()
        };
        let again = surfaces_of(&[denser], edges, tol).and_then(|mut m| m.pop());
        if let Some(again) = again.flatten() {
            let is_done = !face.surface.is_cut_through(&again);
            made = Some(again);
            if is_done {
                break;
            }
        }
    }
    made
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
pub(super) struct Surface {
    shape: StepSurface,
    tol: f64,
    ring: Option<Ring>,
    /// The range of each parameter along which a spline surface is closed, as a tube is.
    closed: [Option<Range>; 2],
    /// The points of the outline of its face, with those that the mesher can add along the ends of the surface.
    chords: usize,
    /// Whether it has ends along which the mesher may close an open outline.
    has_ends: bool,
    /// Parameters along the straight lines of the surface at which the grid has a row.
    rows: Vec<f64>,
}

impl Surface {
    fn new(shape: StepSurface, tol: f64, chords: usize) -> Self {
        Self {
            ring: Ring::of(&shape),
            closed: closed(&shape),
            shape,
            tol,
            chords,
            has_ends: true,
            rows: Vec::new(),
        }
    }

    /// Turns an outline over that runs around its face the wrong way, as some programs write it. Only one that
    /// cannot be meant is turned: around all but a strip of a closed surface, when it has an edge along which it goes there
    /// and back. That edge is the cut through the face, and would be outside it.
    fn turn_backward_outline(
        &self,
        outlines: &mut [Vec<CompressedEdgeIndex>],
        edges: &[CompressedEdge<Curve>],
    ) {
        let [outline] = outlines else {
            return;
        };
        let mut ways = HashMap::new();
        let mut is_cut = |edge: &CompressedEdgeIndex| {
            let way = *ways.entry(edge.index).or_insert(edge.orientation);
            way != edge.orientation
        };
        // Across a surface that is not closed the mesher would find nothing.
        if self.spline() || !outline.iter().any(&mut is_cut) {
            return;
        }
        if self.encloses(outline, edges).is_some_and(|area| area < 0.0) {
            outline.reverse();
            for edge in outline {
                edge.orientation = !edge.orientation;
            }
        }
    }

    /// The area of the parameters that an outline runs around, below zero when it has them on its right. `None` when it
    /// goes around the surface, or a point is not on that.
    fn encloses(
        &self,
        outline: &[CompressedEdgeIndex],
        edges: &[CompressedEdge<Curve>],
    ) -> Option<f64> {
        let near = |at: f64, before: f64, period: Option<f64>| match period {
            Some(period) => at - period * ((at - before) / period).round(),
            None => at,
        };
        let mut places: Vec<(f64, f64)> = Vec::new();
        for edge in outline {
            let mut points = match &edges.get(edge.index)?.curve {
                Curve::Polyline(line) => line.to_vec(),
                curve => vec![curve.front(), curve.back()],
            };
            if !edge.orientation {
                points.reverse();
            }
            // The next edge starts where this one ends, but the last one has to come back to the start.
            for point in points {
                let before = places.last().copied();
                let (u, v) = self.search_parameter(point, before, 100)?;
                places.push(before.map_or((u, v), |(bu, bv)| {
                    (near(u, bu, self.u_period()), near(v, bv, self.v_period()))
                }));
            }
        }
        let (first, last) = (places.first()?, places.last()?);
        if (first.0 - last.0).hypot(first.1 - last.1) > 1e-3 {
            return None;
        }
        let sides = places.iter().zip(places.iter().cycle().skip(1));
        Some(sides.map(|(p, q)| p.0 * q.1 - q.0 * p.1).sum::<f64>() / 2.0)
    }

    /// The surface for a mesher that closes an open outline along the ends of the surface, by chords. Around a radius
    /// above `limit`, or where a rational spline goes off to infinity, these would be without end.
    fn within(mut self, limit: f64) -> Self {
        let reach = reach(&self.shape);
        self.has_ends = reach <= limit && has_one_sign(&self.shape);
        if reach > 0.0 && self.has_ends {
            let chord = 2.0 * (1.0 - (self.tol / reach).min(0.5)).acos();
            self.chords += (4.0 * TAU / chord) as usize;
        }
        self
    }

    /// Whether the surface is made of straight lines along its first or its second parameter. A plane needs no grid.
    fn straight(&self) -> Option<Axis> {
        let of = |is_along: bool| Some(if is_along { Axis::First } else { Axis::Second });
        match &self.shape {
            StepSurface::ElementarySurface(e) => match e.as_ref() {
                ElementarySurface::Cylinder(s) | ElementarySurface::Cone(s) => of(s.orientation()),
                ElementarySurface::Plane(_)
                | ElementarySurface::Sphere(_)
                | ElementarySurface::Torus(_) => None,
            },
            StepSurface::SweptCurve(s) => match s.as_ref() {
                SweptCurve::Extruded(_) => of(false),
                SweptCurve::Revolved(s) => match s.entity().entity_curve() {
                    Curve::Line(_) => of(s.orientation()),
                    Curve::Polyline(_)
                    | Curve::Conic(_)
                    | Curve::BSplineCurve(_)
                    | Curve::NurbsCurve(_) => None,
                },
            },
            StepSurface::BSplineSurface(s) => lines_between(s),
            StepSurface::NurbsSurface(s) => lines_between(s.non_rationalized()),
        }
    }

    /// Whether a side of a triangle is further off the surface than chords may be.
    fn is_cut_through(&self, mesh: &PolygonMesh) -> bool {
        let (places, points) = (mesh.uv_coords(), mesh.positions());
        let is_off = |a: usize, b: usize| {
            let (Some(p), Some(q)) = (places.get(a), places.get(b)) else {
                return false;
            };
            let middle = (p + q) / 2.0;
            let chord = points[a].midpoint(points[b]);
            self.subs(middle.x, middle.y).distance(chord) > 3.0 * self.tol
        };
        let mut triangles = mesh.faces().triangle_iter();
        triangles.any(|t| (0..3).any(|i| is_off(t[i].pos, t[(i + 1) % 3].pos)))
    }

    /// The surface with more rows in its grid. The grid of a straight surface has no point between its ends, so that
    /// without them a triangle can reach from one side of a cylinder to the other.
    fn with_rows(&self, rows: Vec<f64>) -> Self {
        Self {
            rows,
            ..self.clone()
        }
    }

    /// The parameters of some points along the straight lines of the surface, each once.
    fn heights(&self, axis: Axis, points: impl Iterator<Item = Point3>) -> Vec<f64> {
        let height = |p: Point3| {
            let found = self.search_parameter(p, SPHint2D::None, 100);
            let (u, v) = found.or_else(|| self.search_nearest_parameter(p, SPHint2D::None, 100))?;
            Some(if axis == Axis::First { u } else { v })
        };
        let mut out: Vec<f64> = points.filter_map(height).collect();
        out.sort_by(f64::total_cmp);
        out.dedup_by(|b, a| (*b - *a).so_small());
        out
    }

    /// The surface, when it is a cone up to its tip.
    fn cone(&self) -> Option<&Cone> {
        match &self.shape {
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
            self.shape,
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_)
        )
    }

    /// The parameters of the point next to `point`, where they are worked out without a search.
    fn known(&self, point: Point3, hint: SPHint2D) -> Option<(f64, f64)> {
        match &self.shape {
            StepSurface::SweptCurve(s) => match s.as_ref() {
                SweptCurve::Revolved(turned) => poles::at_pole(turned, point, hint)
                    .or_else(|| self.ring.as_ref()?.parameters(point)),
                SweptCurve::Extruded(_) => None,
            },
            StepSurface::ElementarySurface(e) => match e.as_ref() {
                ElementarySurface::Torus(torus) => poles::on_torus(torus, point, hint),
                ElementarySurface::Plane(_)
                | ElementarySurface::Sphere(_)
                | ElementarySurface::Cylinder(_)
                | ElementarySurface::Cone(_) => None,
            },
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => None,
        }
    }

    /// Parameters on a closed surface brought to the one turn that it is there for.
    fn turned_back(&self, (u, v): (f64, f64)) -> (f64, f64) {
        let back = |at: f64, closed: Option<Range>| match closed {
            Some((from, to)) if at < from || at > to => from + (at - from).rem_euclid(to - from),
            _ => at,
        };
        (back(u, self.closed[0]), back(v, self.closed[1]))
    }

    /// The ranges of the parameters along which the surface has an end or comes back to its start. A straight line, a
    /// parabola and a hyperbola go on past the range that their curve has for a start of a search.
    fn bounds(&self) -> [Option<Range>; 2] {
        let has_bounds = |curve: &Curve| match curve {
            Curve::Line(_) | Curve::Conic(Conic::Hyperbola(_) | Conic::Parabola(_)) => false,
            Curve::Polyline(_)
            | Curve::Conic(Conic::Ellipse(_))
            | Curve::BSplineCurve(_)
            | Curve::NurbsCurve(_) => true,
        };
        // The profile has the first parameter, and a surface that is turned over has them swapped.
        let turned = |profile: bool, is_along: bool| {
            if is_along {
                [profile, true]
            } else {
                [true, profile]
            }
        };
        let [has_us, has_vs] = match &self.shape {
            StepSurface::ElementarySurface(e) => match e.as_ref() {
                ElementarySurface::Plane(_) => [false; 2],
                ElementarySurface::Cylinder(s) | ElementarySurface::Cone(s) => {
                    turned(false, s.orientation())
                }
                ElementarySurface::Sphere(_) | ElementarySurface::Torus(_) => [true; 2],
            },
            StepSurface::SweptCurve(s) => match s.as_ref() {
                SweptCurve::Extruded(s) => [has_bounds(s.entity_curve()), false],
                SweptCurve::Revolved(s) => {
                    turned(has_bounds(s.entity().entity_curve()), s.orientation())
                }
            },
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => [true; 2],
        };
        let (us, vs) = self.shape.try_range_tuple();
        [us.filter(|_| has_us), vs.filter(|_| has_vs)]
    }

    /// Whether the mesher can take these parameters. It compares them, which panics for one that is not a number. Where
    /// an edge is not on the surface the search can end any number of turns away, and the mesher would follow each.
    fn is_usable(&self, &(u, v): &(f64, f64)) -> bool {
        let is_near = |at: f64, range: Option<Range>| match range {
            Some((from, to)) => (at - from.midpoint(to)).abs() <= MAX_LENGTHS_OUTSIDE * (to - from),
            None => at.is_finite(),
        };
        let [us, vs] = self.bounds();
        is_near(u, us) && is_near(v, vs)
    }

    /// Parameters moved into the knots of a spline surface, which has no shape of its own outside them.
    fn clamped(&self, (u, v): (f64, f64)) -> (f64, f64) {
        match knots(&self.shape) {
            Some((us, vs)) => (u.clamp(us.0, us.1), v.clamp(vs.0, vs.1)),
            None => (u, v),
        }
    }

    /// The place next to `point` within the knots, from one at their edge: along each direction in turn, since
    /// Newton's method leaves them again.
    fn beside(&self, point: Point3, mut at: (f64, f64)) -> (f64, f64) {
        /// A surface that is next to flat there needs one.
        const STEPS: usize = 8;
        let step = |off: Vector3, along: Vector3| {
            let square = along.magnitude2();
            if square.so_small() {
                0.0
            } else {
                off.dot(along) / square
            }
        };
        for _ in 0..STEPS {
            let before = at;
            at.1 += step(point - self.subs(at.0, at.1), self.vder(at.0, at.1));
            at = self.clamped(at);
            at.0 += step(point - self.subs(at.0, at.1), self.uder(at.0, at.1));
            at = self.clamped(at);
            if (at.0 - before.0).so_small() && (at.1 - before.1).so_small() {
                break;
            }
        }
        at
    }

    /// A hint in the order that the geometry library wants: it swaps what it finds on a surface that is turned
    /// over, and not the hint.
    fn own_hint(&self, hint: SPHint2D) -> SPHint2D {
        let is_over = match &self.shape {
            StepSurface::SweptCurve(s) => match s.as_ref() {
                SweptCurve::Revolved(s) => !s.orientation(),
                SweptCurve::Extruded(_) => false,
            },
            StepSurface::ElementarySurface(e) => match e.as_ref() {
                ElementarySurface::Sphere(s) => !s.orientation(),
                ElementarySurface::Torus(s) => !s.orientation(),
                ElementarySurface::Cylinder(s) | ElementarySurface::Cone(s) => !s.orientation(),
                ElementarySurface::Plane(_) => false,
            },
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => false,
        };
        match hint {
            SPHint2D::Parameter(u, v) if is_over => SPHint2D::Parameter(v, u),
            SPHint2D::Range(u, v) if is_over => SPHint2D::Range(v, u),
            hint => hint,
        }
    }
}

impl ParameterDivision2D for Surface {
    fn parameter_division(&self, range: (Range, Range), tol: f64) -> (Vec<f64>, Vec<f64>) {
        let (mut us, mut vs) = self.lines(range, tol);
        let along = match self.straight() {
            Some(Axis::First) => &mut us,
            _ => &mut vs,
        };
        let inside = |row: &&f64| {
            along.first().is_some_and(|a| a < *row) && along.last().is_some_and(|b| *row < b)
        };
        let rows: Vec<f64> = self.rows.iter().filter(inside).copied().collect();
        along.splice(1..1, rows);
        // The mesher compares each place of the grid with each chord of the outline.
        let most = MAX_COMPARISONS / self.chords.max(1);
        if us.len().saturating_mul(vs.len()) > most {
            let share = (most as f64 / (us.len() as f64 * vs.len() as f64)).sqrt();
            us = evenly(us.clone(), (us.len() as f64 * share) as usize);
            vs = evenly(vs, most / us.len());
        }
        (us, vs)
    }
}

/// The direction in which a spline surface is nothing but lines between two curves.
fn lines_between<P>(surface: &BSplineSurface<P>) -> Option<Axis> {
    let points = surface.control_points();
    // Two points make one line; along more of them the surface has corners.
    if points.len() == 2 {
        Some(Axis::First)
    } else if points.first().is_some_and(|row| row.len() == 2) {
        Some(Axis::Second)
    } else {
        None
    }
}

/// Whether the weights of a rational spline have one sign, so that it stays among its control points. True for others.
fn has_one_sign(shape: &StepSurface) -> bool {
    fn same<'a>(mut points: impl Iterator<Item = &'a Vector4> + Clone) -> bool {
        points.clone().all(|p| p.w > 0.0) || points.all(|p| p.w < 0.0)
    }
    let of_curve = |curve: &Curve| match curve {
        Curve::NurbsCurve(c) => same(c.control_points().iter()),
        Curve::Line(_) | Curve::Polyline(_) | Curve::Conic(_) | Curve::BSplineCurve(_) => true,
    };
    match shape {
        StepSurface::NurbsSurface(s) => same(s.control_points().iter().flatten()),
        StepSurface::SweptCurve(s) => match s.as_ref() {
            SweptCurve::Extruded(s) => of_curve(s.entity_curve()),
            SweptCurve::Revolved(s) => of_curve(s.entity().entity_curve()),
        },
        StepSurface::ElementarySurface(_) | StepSurface::BSplineSurface(_) => true,
    }
}

/// How far a round surface goes from its axis, or a sphere from its centre. 0 for other surfaces.
fn reach(shape: &StepSurface) -> f64 {
    fn turned<C: ParametricCurve3D + BoundedCurve>(
        surface: &Processor<RevolutedCurve<C>, Matrix4>,
    ) -> f64 {
        let (body, curve) = (surface.entity(), surface.entity().entity_curve());
        let (from, to) = curve.range_tuple();
        let away = |k: u32| {
            let t = from + (to - from) * f64::from(k) / 8.0;
            (curve.subs(t) - body.origin())
                .cross(body.axis())
                .magnitude()
        };
        (0..=8).map(away).fold(0.0, f64::max)
    }
    match shape {
        StepSurface::ElementarySurface(e) => match e.as_ref() {
            ElementarySurface::Plane(_) => 0.0,
            ElementarySurface::Sphere(s) => s.entity().0.radius(),
            ElementarySurface::Torus(t) => t.entity().large_radius() + t.entity().small_radius(),
            ElementarySurface::Cylinder(s) | ElementarySurface::Cone(s) => turned(s),
        },
        StepSurface::SweptCurve(s) => match s.as_ref() {
            SweptCurve::Revolved(s) => turned(s),
            SweptCurve::Extruded(_) => 0.0,
        },
        StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => 0.0,
    }
}

/// The ranges of the parameters along which a spline surface ends where it starts.
fn closed(shape: &StepSurface) -> [Option<Range>; 2] {
    let Some((us, vs)) = knots(shape) else {
        return [None; 2];
    };
    let at = |(from, to): Range, part: f64| from + (to - from) * part;
    let meets = |ends: &dyn Fn(f64) -> [Point3; 3]| {
        let [starts, middles, ends] = [0, 1, 2].map(|k| {
            let parts = [0.0, 0.3, 0.5, 0.8, 1.0];
            parts.map(|part| ends(part)[k])
        });
        let same = |a: [Point3; 5], b: [Point3; 5]| a.iter().zip(&b).all(|(a, b)| a.near(b));
        same(starts, ends) && !same(starts, middles)
    };
    let along_u = meets(&|part| [0.0, 0.5, 1.0].map(|u| shape.subs(at(us, u), at(vs, part))));
    let along_v = meets(&|part| [0.0, 0.5, 1.0].map(|v| shape.subs(at(us, part), at(vs, v))));
    [along_u.then_some(us), along_v.then_some(vs)]
}

/// The parameters for which a spline surface is there.
fn knots(shape: &StepSurface) -> Option<(Range, Range)> {
    let (us, vs) = match shape {
        StepSurface::BSplineSurface(s) => (
            active(s.uknot_vec(), s.udegree()),
            active(s.vknot_vec(), s.vdegree()),
        ),
        StepSurface::NurbsSurface(s) => (
            active(s.uknot_vec(), s.udegree()),
            active(s.vknot_vec(), s.vdegree()),
        ),
        StepSurface::ElementarySurface(_) | StepSurface::SweptCurve(_) => return None,
    };
    (us.0 < us.1 && vs.0 < vs.1).then_some((us, vs))
}

/// Some of the lines of a grid, at most `most` and always the first and the last one.
fn evenly(lines: Vec<f64>, most: usize) -> Vec<f64> {
    let (last, parts) = (lines.len().saturating_sub(1), most.max(2) - 1);
    if last <= parts {
        return lines;
    }
    (0..=parts).map(|i| lines[i * last / parts]).collect()
}

impl Surface {
    /// The lines of the grid before rows are added and before it is made coarser.
    fn lines(&self, (u, v): (Range, Range), tol: f64) -> (Vec<f64>, Vec<f64>) {
        match &self.shape {
            StepSurface::BSplineSurface(_) | StepSurface::NurbsSurface(_) => {}
            StepSurface::ElementarySurface(e) => {
                // Worked out here: the kernel panics for tolerances that are too large or small for a radius.
                let angle = |radius: f64| {
                    2.0 * (1.0 - (tol / radius).clamp(MIN_RELATIVE_TOLERANCE, 0.5)).acos()
                };
                let in_order = |is_along: bool, along: f64, around: f64| {
                    if is_along {
                        (even(u, along), even(v, around))
                    } else {
                        (even(u, around), even(v, along))
                    }
                };
                return match e.as_ref() {
                    ElementarySurface::Plane(_) => (vec![u.0, u.1], vec![v.0, v.1]),
                    ElementarySurface::Sphere(s) => {
                        let chord = angle(s.entity().0.radius());
                        in_order(true, chord, chord)
                    }
                    ElementarySurface::Torus(t) => {
                        let (torus, small) = (t.entity(), t.entity().small_radius());
                        let reach = torus.large_radius() + small;
                        in_order(t.orientation(), angle(reach), angle(small))
                    }
                    ElementarySurface::Cylinder(s) | ElementarySurface::Cone(s) => {
                        revolved(s, (u, v), tol, |_, (a, b)| vec![a, b])
                    }
                };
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

#[derive(Debug, Clone, Copy, PartialEq)]
enum Axis {
    First,
    Second,
}

impl SearchParameter<D2> for Surface {
    type Point = Point3;
    fn search_parameter<H: Into<SPHint2D>>(
        &self,
        point: Point3,
        hint: H,
        trials: usize,
    ) -> Option<(f64, f64)> {
        let hint = hint.into();
        if let Some(cone) = self.cone() {
            return cone::parameters(cone, point, hint);
        }
        if let Some(found) = self.known(point, hint) {
            return Some(found);
        }
        if !self.spline() {
            let found = self
                .shape
                .search_parameter(point, self.own_hint(hint), trials);
            return found.filter(|found| self.is_usable(found));
        }
        let is_led = matches!(hint, SPHint2D::Parameter(..));
        let hint = match (hint, &self.shape) {
            (SPHint2D::None, StepSurface::BSplineSurface(s)) => {
                nearest_of_grid(s, point, |p| p).into()
            }
            (SPHint2D::None, StepSurface::NurbsSurface(s)) => {
                nearest_of_grid(s.non_rationalized(), point, Homogeneous::to_point).into()
            }
            (SPHint2D::Parameter(u, v), _) => self.turned_back((u, v)).into(),
            (hint, _) => hint,
        };
        // A CAD edge can be within the requested tolerance without lying
        // exactly on its supporting surface. Reuse the preceding UV solution.
        let found = self
            .shape
            .search_nearest_parameter(point, hint, trials.min(16))?;
        let back = self.turned_back(found);
        let found = if back == found {
            found
        } else {
            // Past the seam the search left the surface.
            (self.shape)
                .search_nearest_parameter(point, back, trials.min(16))
                .unwrap_or(back)
        };
        // Where a side of the surface has next to no length, its parameter can come out anywhere.
        let is_near =
            |(u, v): &(f64, f64)| self.subs(*u, *v).distance2(point) <= self.tol * self.tol;
        let inside = self.clamped(found);
        let inside = if inside == found {
            found
        } else {
            self.beside(point, inside)
        };
        let found = Some(inside).filter(is_near).or(Some(found).filter(is_near));
        let found = found.filter(|found| self.is_usable(found));
        // The search does not get around a corner of the surface. Then look everywhere.
        found.or_else(|| {
            let anew = || self.search_parameter(point, SPHint2D::None, trials);
            is_led.then(anew).flatten()
        })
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
        let hint = hint.into();
        if let Some(found) = self.known(point, hint) {
            return Some(found);
        }
        let found = self
            .shape
            .search_nearest_parameter(point, self.own_hint(hint), trials);
        found.filter(|found| self.is_usable(found))
    }
}

/// How many lengths of its range a parameter along a curve may lie outside of it. Around an axis that is a few turns.
const MAX_LENGTHS_OUTSIDE: f64 = 4.0;

impl ParametricSurface for Surface {
    type Point = Point3;
    type Vector = Vector3;
    fn subs(&self, u: f64, v: f64) -> Point3 {
        let (u, v) = self.turned_back((u, v));
        self.shape.subs(u, v)
    }
    fn uder(&self, u: f64, v: f64) -> Vector3 {
        let (u, v) = self.turned_back((u, v));
        self.shape.uder(u, v)
    }
    fn vder(&self, u: f64, v: f64) -> Vector3 {
        let (u, v) = self.turned_back((u, v));
        self.shape.vder(u, v)
    }
    fn uuder(&self, u: f64, v: f64) -> Vector3 {
        let (u, v) = self.turned_back((u, v));
        self.shape.uuder(u, v)
    }
    fn uvder(&self, u: f64, v: f64) -> Vector3 {
        let (u, v) = self.turned_back((u, v));
        self.shape.uvder(u, v)
    }
    fn vvder(&self, u: f64, v: f64) -> Vector3 {
        let (u, v) = self.turned_back((u, v));
        self.shape.vvder(u, v)
    }
    fn parameter_range(&self) -> (ParameterRange, ParameterRange) {
        if !self.has_ends {
            return (
                (Bound::Unbounded, Bound::Unbounded),
                (Bound::Unbounded, Bound::Unbounded),
            );
        }
        self.shape.parameter_range()
    }
    fn u_period(&self) -> Option<f64> {
        self.shape
            .u_period()
            .or_else(|| self.closed[0].map(|(from, to)| to - from))
    }
    fn v_period(&self) -> Option<f64> {
        self.shape
            .v_period()
            .or_else(|| self.closed[1].map(|(from, to)| to - from))
    }
}
impl ParametricSurface3D for Surface {
    fn normal(&self, u: f64, v: f64) -> Vector3 {
        let (u, v) = self.turned_back((u, v));
        self.shape.normal(u, v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::step::geometry::Sphere;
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
        let part = Part::whole(curve);
        assert_eq!(part.pieces().collect::<Vec<_>>(), [(0., 3.)]);
        let shell = CompressedShell {
            vertices: vec![Point3::new(1., 0., 0.)],
            edges: vec![CompressedEdge {
                vertices: (0, 0),
                curve: part,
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

    /// A rectangle of two triangular faces.
    fn rectangle(width: f64) -> Prepared {
        let corners =
            [(0., 0.), (width, 0.), (width, 3.), (0., 3.)].map(|(x, y)| Point3::new(x, y, 0.));
        let edge = |a: usize, b: usize| CompressedEdge {
            vertices: (a, b),
            curve: Curve::Polyline(vec![corners[a], corners[b]].into()),
        };
        let face = |edges: [(usize, bool); 3]| CompressedFace {
            boundaries: vec![edges.map(Into::into).to_vec()],
            orientation: true,
            surface: Surface::new(plane(), 0.01, 3),
        };
        CompressedShell {
            vertices: corners.to_vec(),
            edges: vec![edge(0, 1), edge(1, 2), edge(2, 0), edge(2, 3), edge(3, 0)],
            faces: vec![
                face([(0, true), (1, true), (2, true)]),
                face([(2, false), (3, true), (4, true)]),
            ],
        }
    }

    /// The points and the number of triangles of each face, and the edges.
    fn points(meshed: &Meshed) -> (Vec<(Vec<Point3>, usize)>, usize) {
        let faces = meshed.faces.iter().map(|f| {
            let mesh = f.surface.as_ref().unwrap();
            (
                mesh.positions().clone(),
                mesh.faces().triangle_iter().count(),
            )
        });
        (faces.collect(), meshed.edges.len())
    }

    /// Shells that are meshed at once come out as each does alone, in their order.
    #[test]
    fn shells_meshed_at_once_stay_apart() {
        let widths = [4.0, 1.0, 2.5];
        let mut batch = Batch::default();
        assert_eq!(batch.mesh().unwrap().len(), 0);
        for width in widths {
            let next = Measured::new(rectangle(width), 0.01);
            assert!(!batch.is_full_for(&next));
            batch.push(next);
        }
        // One with another tolerance, or with too many triangles, waits for the next time.
        assert!(batch.is_full_for(&Measured::new(rectangle(1.0), 0.02)));
        let mut large = Measured::new(rectangle(1.0), 0.01);
        large.sizes[0] = WAITING;
        assert!(batch.is_full_for(&large));
        let together = batch.mesh().unwrap();
        assert_eq!(together.len(), widths.len());
        for (width, meshed) in widths.into_iter().zip(together) {
            let meshed = meshed.unwrap();
            let alone = mesh_within(Measured::new(rectangle(width), 0.01), 1000, 1000);
            let alone = alone.unwrap().unwrap();
            assert_eq!(points(&meshed), points(&alone), "{width}");
            assert_eq!(meshed.vertices, alone.vertices);
            for (a, b) in meshed.edges.iter().zip(&alone.edges) {
                assert_eq!(
                    (a.vertices, a.curve.to_vec()),
                    (b.vertices, b.curve.to_vec())
                );
            }
            let used = |shell: &Meshed| {
                let edges = shell.faces.iter().flat_map(|f| &f.boundaries).flatten();
                edges.map(|e| e.index).collect::<Vec<_>>()
            };
            assert_eq!(used(&meshed), used(&alone));
        }
        assert_eq!(batch.mesh().unwrap().len(), 0);
    }

    /// PV-MOD-6.1: a shell is meshed in parts, so that too many triangles are never there at once.
    #[test]
    fn a_shell_in_parts_has_the_same_triangles() {
        let shell = rectangle(4.0);
        let mesh = |batch, most| mesh_within(Measured::new(shell.clone(), 0.01), batch, most);
        let whole = points(&mesh(1000, 2).unwrap().unwrap());
        assert_eq!(whole.0.len(), 2);
        for batch in [1, 6, 7] {
            assert_eq!(points(&mesh(batch, 2).unwrap().unwrap()), whole);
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
        let surface = Surface::new(StepSurface::BSplineSurface(Box::new(surface)), 1e-6, 4);
        let (xs, ys) = surface.parameter_division(((0., 1.), (0., 1.)), 1e-6);
        assert_eq!(xs.len(), 65);
        assert_eq!(ys, [0., 1.]);
    }

    /// PV-MOD-3.9: the work for one face is bounded, whatever its surface and its outline are like.
    #[test]
    fn a_grid_gets_coarser_for_a_long_outline() {
        let ball = |radius: f64| {
            let ball = Sphere(truck_geometry::prelude::Sphere::new(
                Point3::origin(),
                radius,
            ));
            let ball = ElementarySurface::Sphere(Processor::new(ball));
            StepSurface::ElementarySurface(Box::new(ball))
        };
        let whole = ((0.0, TAU), (-TAU / 4.0, TAU / 4.0));
        let places = |radius: f64, chords: usize| {
            let surface = Surface::new(ball(radius), 0.01, chords).within(1e6);
            let (us, vs) = surface.parameter_division(whole, 0.01);
            assert_eq!((us[0], us[us.len() - 1]), whole.0);
            assert_eq!((vs[0], vs[vs.len() - 1]), whole.1);
            (us.len() * vs.len(), surface.chords)
        };
        let (fine, _) = places(20.0, 40);
        for (radius, chords) in [(20.0, 40), (20.0, 1_000_000), (9e5, 4), (1e9, 50_000)] {
            let (places, compared) = places(radius, chords);
            let most = MAX_COMPARISONS.max(4 * compared);
            assert!(places * compared <= most, "{radius} {chords}: {places}");
        }
        assert!(places(20.0, 1_000_000).0 < fine);
        // No chords without end around what is larger than a component can be.
        assert!(Surface::new(ball(9e5), 0.01, 4).within(1e6).has_ends);
        assert!(!Surface::new(ball(1e300), 0.01, 4).within(1e6).has_ends);
    }

    /// PV-MOD-3.9: an outline goes on across the seam of a closed spline surface, in either direction.
    #[test]
    fn a_search_goes_on_across_a_seam() {
        // A square tube: beyond the seam the first side would go on straight.
        let corners = [(0., 0.), (1., 0.), (1., 1.), (0., 1.), (0., 0.)];
        let rows = corners.map(|(x, y)| vec![Point3::new(x, y, 0.), Point3::new(x, y, 3.)]);
        let knots = KnotVec::from(vec![0., 0., 1., 2., 3., 4., 4.]);
        let tube = |is_open: bool| {
            let rows = rows[..if is_open { 4 } else { 5 }].to_vec();
            let knots = if is_open {
                KnotVec::from(vec![0., 0., 1., 2., 3., 3.])
            } else {
                knots.clone()
            };
            let tube = BSplineSurface::new((knots, KnotVec::bezier_knot(1)), rows);
            Surface::new(StepSurface::BSplineSurface(Box::new(tube)), 0.01, 4)
        };
        let surface = tube(false);
        assert_eq!((surface.u_period(), surface.v_period()), (Some(4.), None));
        assert_eq!(tube(true).u_period(), None);
        for (point, from, want) in [
            (Point3::new(0., 0.1, 1.), (0.05, 0.3), 3.9),
            (Point3::new(0.1, 0., 1.), (3.95, 0.3), 0.1),
        ] {
            let found = surface.search_parameter(point, from, 100);
            let (u, v) = found.expect("the point is on the tube");
            assert!(
                (u - want).abs() < 1e-6 && (v - 1. / 3.).abs() < 1e-6,
                "{u} {v}"
            );
            // The mesher takes the same place a turn away.
            assert!(surface.subs(u - 4., v).near(&point));
        }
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
