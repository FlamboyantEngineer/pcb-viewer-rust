//! From the shells of a STEP file to the form the mesher takes, face by face.
//!
//! A face is taken with all its edges or not at all, and keeps its id.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};

use truck_geometry::prelude::*;
use truck_topology::compress::{
    CompressedEdge, CompressedEdgeIndex, CompressedFace, CompressedShell,
};

use super::convert::{edge_curve, flag, list, surface, vertex};
use super::exchange::Parameter;
use super::geometry::{Curve, StepSurface};
use super::source::{Coedge, Loop};
use super::{Index, args, as_ref};

/// A shell whose faces are all complete, and the `ADVANCED_FACE` of each.
pub(super) struct Converted {
    pub shell: CompressedShell<Point3, Curve, StepSurface>,
    pub faces: Vec<u64>,
    /// The `EDGE_CURVE` of each edge.
    pub edges: Vec<u64>,
}

/// The shells of a file, by id: every `CLOSED_SHELL` and `OPEN_SHELL` with a list of faces.
pub(super) fn all(index: &Index) -> Vec<u64> {
    let ids = index.records.keys().copied();
    ids.filter(|id| faces(index, *id).is_some()).collect()
}

/// What stands for the faces of a shell.
fn faces<'a>(index: &Index<'a>, id: u64) -> Option<&'a [Parameter]> {
    let shell = index
        .record(id, "CLOSED_SHELL")
        .or_else(|| index.record(id, "OPEN_SHELL"))?;
    list(args(shell).get(1))
}

/// Converts what can be converted of shell `id`. `trimmed` are the edges whose curve may go on
/// beyond their vertices.
pub(super) fn convert(index: &Index, trimmed: &HashSet<u64>, id: u64) -> Converted {
    let mut out = Shell {
        index,
        trimmed,
        vertices: HashMap::new(),
        edges: HashMap::new(),
        made: CompressedShell {
            vertices: Vec::new(),
            edges: Vec::new(),
            faces: Vec::new(),
        },
    };
    let mut ids = Vec::new();
    for face in faces(index, id).into_iter().flatten().filter_map(as_ref) {
        if let Some((id, face)) = out.face(face) {
            out.made.faces.push(face);
            ids.push(id);
        }
    }
    let mut edges = vec![0; out.made.edges.len()];
    for (id, place) in out.edges {
        if let Some(edge) = place.and_then(|place| edges.get_mut(place)) {
            *edge = id;
        }
    }
    Converted {
        shell: out.made,
        faces: ids,
        edges,
    }
}

/// The geometry library may panic on what a file says: where panics unwind, one costs only what is
/// converted.
fn guarded<T>(convert: impl FnOnce() -> Option<T>) -> Option<T> {
    catch_unwind(AssertUnwindSafe(convert)).ok().flatten()
}

struct Shell<'a> {
    index: &'a Index<'a>,
    trimmed: &'a HashSet<u64>,
    /// Places in `made` by entity; an edge that does not convert has none.
    vertices: HashMap<u64, usize>,
    edges: HashMap<u64, Option<usize>>,
    made: CompressedShell<Point3, Curve, StepSurface>,
}

impl Shell<'_> {
    fn face(&mut self, id: u64) -> Option<(u64, CompressedFace<StepSurface>)> {
        let (id, orientation) = self.index.oriented(id, "ORIENTED_FACE", 2)?;
        let face = self.index.face(id)?;
        let a = args(face);
        let mut surface = guarded(|| surface(self.index, a.get(2).and_then(as_ref)?))?;
        if !flag(a.get(3))? {
            surface.invert();
        }
        let mut boundaries = Vec::new();
        for outline in self.index.loops(id)? {
            let wire = outline.edges.iter().map(|coedge| {
                Some(CompressedEdgeIndex {
                    index: self.edge(coedge.edge)?,
                    orientation: coedge.forward,
                })
            });
            boundaries.push(wire.collect::<Option<_>>()?);
        }
        let face = CompressedFace {
            boundaries,
            orientation,
            surface,
        };
        Some((id, face))
    }

    fn edge(&mut self, id: u64) -> Option<usize> {
        if let Some(&known) = self.edges.get(&id) {
            return known;
        }
        let edge = self.index.record(id, "EDGE_CURVE").and_then(|edge| {
            let a = args(edge);
            let vertices = [a.get(1).and_then(as_ref)?, a.get(2).and_then(as_ref)?];
            let ends = [
                vertex(self.index, vertices[0])?,
                vertex(self.index, vertices[1])?,
            ];
            let mut curve = guarded(|| edge_curve(self.index, edge, ends))?;
            if self.trimmed.contains(&id) {
                curve = guarded(|| between(curve, ends))?;
            }
            Some((curve, vertices, ends))
        });
        let place = edge.map(|(curve, [a, b], [p, q])| {
            let vertices = (self.vertex(a, p), self.vertex(b, q));
            self.made.edges.push(CompressedEdge { vertices, curve });
            self.made.edges.len() - 1
        });
        self.edges.insert(id, place);
        place
    }

    fn vertex(&mut self, id: u64, at: Point3) -> usize {
        *self.vertices.entry(id).or_insert_with(|| {
            self.made.vertices.push(at);
            self.made.vertices.len() - 1
        })
    }
}

/// The part of a spline between two of its points. Lines and conics are
/// cut at the vertices of an edge already, a spline is taken whole.
fn between(mut curve: Curve, [from, to]: [Point3; 2]) -> Option<Curve> {
    if !matches!(
        curve,
        Curve::BSplineCurve(_) | Curve::NurbsCurve(_) | Curve::Polyline(_)
    ) {
        return Some(curve);
    }
    let (start, end) = curve.range_tuple();
    let near = 1e-3 * from.distance(to) + TOLERANCE;
    let meets = |t: f64, p: Point3| curve.subs(t).distance(p) <= near;
    if meets(start, from) && meets(end, to) {
        return Some(curve);
    }
    let a = curve.search_nearest_parameter(from, None, 100)?;
    let b = curve.search_nearest_parameter(to, None, 100)?;
    if !(start <= a && a < b && b <= end && meets(a, from) && meets(b, to)) {
        return None;
    }
    // Not next to an end, where nothing would be left on one side.
    let step = 1e-9 * (end - start);
    if b < end - step {
        curve.cut(b);
    }
    Some(if a > start + step {
        curve.cut(a)
    } else {
        curve
    })
}

impl Index<'_> {
    /// The entity that `id` stands for and whether it keeps its direction, where `id` is of the
    /// oriented `kind` that names the entity at `place`; otherwise `id` itself.
    fn oriented(&self, id: u64, kind: &str, place: usize) -> Option<(u64, bool)> {
        match self.record(id, kind).map(args) {
            Some(a) => Some((a.get(place).and_then(as_ref)?, flag(a.get(place + 1))?)),
            None => Some((id, true)),
        }
    }

    /// The outlines of a face with their edges as they run around it. `None` where one of them does not say
    /// all of it.
    pub(super) fn loops(&self, face: u64) -> Option<Vec<Loop>> {
        let mut out = Vec::new();
        for bound in list(args(self.face(face)?).get(1))? {
            let bound = as_ref(bound)?;
            let outer = self.record(bound, "FACE_OUTER_BOUND");
            let a = args(outer.or_else(|| self.record(bound, "FACE_BOUND"))?);
            let (id, along) = (a.get(1).and_then(as_ref)?, flag(a.get(2))?);
            let Some(listed) = self.record(id, "EDGE_LOOP") else {
                // A loop of another kind, such as the vertex at the tip of a cone, trims
                // nothing. One that is missing does not count as that.
                self.records.get(&id)?;
                continue;
            };
            let edges = list(args(listed).get(1))?.iter().map(|edge| {
                let (edge, forward) = self.oriented(as_ref(edge)?, "ORIENTED_EDGE", 3)?;
                Some(Coedge {
                    edge,
                    forward: forward == along,
                })
            });
            let mut edges = edges.collect::<Option<Vec<_>>>()?;
            if !along {
                edges.reverse();
            }
            out.push(Loop {
                is_outer: outer.is_some(),
                edges,
            });
        }
        Some(out)
    }
}
