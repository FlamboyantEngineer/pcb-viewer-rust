//! From the shells of a STEP file to the form the mesher takes, face by face.
//!
//! A face is taken with all its edges or not at all, and keeps its id.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
// The geometry library has a `Result` of its own.
use std::result::Result;

use truck_geometry::prelude::*;
use truck_topology::compress::{
    CompressedEdge, CompressedEdgeIndex, CompressedFace, CompressedShell,
};

use super::convert::{edge_curve, flag, list, surface, vertex};
use super::exchange::{self, Parameter};
use super::geometry::{Curve, StepSurface};
use super::source::{Coedge, Loop};
use super::{Index, args, as_ref};
use crate::loaders::ModelError;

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

/// What may be converted again. The first uses are in proportion to the file and are not counted: only files that use
/// things again and again come near this.
const MAX_REPEATS: usize = 10_000_000;
/// Uses of an entity that do not count. Bodies that touch can share their faces.
const FREE_USES: usize = 4;
/// What a chord takes: cutting a face along it is slow.
const CHORD: usize = 4;
/// What a face takes beside its edges.
const FACE: usize = 8;
/// Parameters of a curve or surface that do not count: planes and circles are shared by many faces.
const SMALL: usize = 16;

/// The edges, points and chords that a file may still repeat, and the chords of very large circles.
pub(super) struct Repeats {
    /// How often each entity was converted.
    uses: HashMap<u64, usize>,
    /// How often each edge bounds a face.
    edges: HashMap<u64, usize>,
    left: usize,
}

impl Repeats {
    pub(super) fn new() -> Self {
        Self {
            uses: HashMap::new(),
            edges: HashMap::new(),
            left: MAX_REPEATS,
        }
    }

    fn spend(&mut self, cost: usize) -> Result<(), ModelError> {
        let left = self.left.checked_sub(cost);
        self.left = left.ok_or(ModelError::TooLarge("repeated shapes"))?;
        Ok(())
    }

    /// Counts a use of an entity. `cost` is what it takes.
    fn take(&mut self, id: u64, cost: impl FnOnce() -> usize) -> Result<(), ModelError> {
        let uses = self.uses.entry(id).or_default();
        *uses += 1;
        if *uses > FREE_USES {
            self.spend(cost())
        } else {
            Ok(())
        }
    }

    /// Counts a curve or surface, and the curve that a surface is swept from.
    fn geometry(&mut self, index: &Index, id: u64) -> Result<(), ModelError> {
        let mut next = Some(id);
        // A swept curve is not swept itself.
        for _ in 0..2 {
            let Some(id) = next.take() else { break };
            let records = index.records.get(&id).copied().unwrap_or_default();
            self.take(id, || {
                let sizes = records.iter().map(|r| exchange::size(args(r)));
                sizes.sum::<usize>().saturating_sub(SMALL)
            })?;
            let swept = ["SURFACE_OF_LINEAR_EXTRUSION", "SURFACE_OF_REVOLUTION"];
            let swept = records.iter().find(|r| swept.contains(&r.name.as_str()));
            next = swept.and_then(|r| args(r).get(1)).and_then(as_ref);
        }
        Ok(())
    }

    /// Counts the chords of an edge of a face. Two faces of a body share an edge.
    pub(super) fn chords(&mut self, edge: u64, chords: usize) -> Result<(), ModelError> {
        let uses = self.edges.entry(edge).or_default();
        *uses += 1;
        if *uses > 2 * FREE_USES {
            self.more_chords(chords)
        } else {
            Ok(())
        }
    }

    /// Counts chords in any case.
    pub(super) fn more_chords(&mut self, chords: usize) -> Result<(), ModelError> {
        self.spend(chords.saturating_mul(CHORD))
    }
}

/// Converts what can be converted of shell `id`. `trimmed` are the edges whose curve may go on
/// beyond their vertices.
///
/// # Errors
///
/// [`ModelError::TooLarge`] for a file that repeats its faces, curves or surfaces too often.
pub(super) fn convert(
    index: &Index,
    trimmed: &HashSet<u64>,
    repeats: &mut Repeats,
    id: u64,
) -> Result<Converted, ModelError> {
    let mut out = Shell {
        index,
        trimmed,
        repeats,
        vertices: HashMap::new(),
        edges: HashMap::new(),
        made: CompressedShell {
            vertices: Vec::new(),
            edges: Vec::new(),
            faces: Vec::new(),
        },
    };
    let mut ids = Vec::new();
    let mut taken = HashSet::new();
    for face in faces(index, id).into_iter().flatten().filter_map(as_ref) {
        let Some(face) = index.oriented(face, "ORIENTED_FACE", 2) else {
            continue;
        };
        // A face that is named twice is there once.
        if !taken.insert(face) {
            continue;
        }
        out.count(face.0)?;
        if let Some((id, face)) = out.face(face)? {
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
    Ok(Converted {
        shell: out.made,
        faces: ids,
        edges,
    })
}

/// The geometry library may panic on what a file says: where panics unwind, one costs only what is
/// converted.
fn guarded<T>(convert: impl FnOnce() -> Option<T>) -> Option<T> {
    catch_unwind(AssertUnwindSafe(convert)).ok().flatten()
}

struct Shell<'a> {
    index: &'a Index<'a>,
    trimmed: &'a HashSet<u64>,
    repeats: &'a mut Repeats,
    /// Places in `made` by entity; an edge that does not convert has none.
    vertices: HashMap<u64, usize>,
    edges: HashMap<u64, Option<usize>>,
    made: CompressedShell<Point3, Curve, StepSurface>,
}

impl Shell<'_> {
    /// Counts a face, its outlines and its surface before they are converted.
    fn count(&mut self, id: u64) -> Result<(), ModelError> {
        let Some(a) = self.index.face(id).map(args) else {
            return Ok(());
        };
        let bounds = list(a.get(1)).unwrap_or_default();
        self.repeats.take(id, || FACE + bounds.len())?;
        for bound in bounds.iter().filter_map(as_ref) {
            let bound = self.index.records.get(&bound).copied().unwrap_or_default();
            for outline in bound
                .iter()
                .filter_map(|r| args(r).get(1))
                .filter_map(as_ref)
            {
                let edges = self.index.record(outline, "EDGE_LOOP").map(args);
                let edges = edges.and_then(|a| list(a.get(1))).unwrap_or_default();
                self.repeats.take(outline, || 1 + edges.len())?;
            }
        }
        match a.get(2).and_then(as_ref) {
            Some(surface) => self.repeats.geometry(self.index, surface),
            None => Ok(()),
        }
    }

    /// The face with its edges. `None` where one of them does not convert.
    fn face(
        &mut self,
        (id, orientation): (u64, bool),
    ) -> Result<Option<(u64, CompressedFace<StepSurface>)>, ModelError> {
        let Some((surface, outlines)) = self.parts_of(id) else {
            return Ok(None);
        };
        let mut boundaries = Vec::new();
        for outline in outlines {
            let mut wire = Vec::with_capacity(outline.edges.len());
            for coedge in outline.edges {
                let Some(index) = self.edge(coedge.edge)? else {
                    return Ok(None);
                };
                wire.push(CompressedEdgeIndex {
                    index,
                    orientation: coedge.forward,
                });
            }
            boundaries.push(wire);
        }
        let face = CompressedFace {
            boundaries,
            orientation,
            surface,
        };
        Ok(Some((id, face)))
    }

    /// The surface and the outlines of a face.
    fn parts_of(&self, id: u64) -> Option<(StepSurface, Vec<Loop>)> {
        let a = args(self.index.face(id)?);
        let mut surface = guarded(|| surface(self.index, a.get(2).and_then(as_ref)?))?;
        if !flag(a.get(3))? {
            surface.invert();
        }
        Some((surface, self.index.loops(id)?))
    }

    fn edge(&mut self, id: u64) -> Result<Option<usize>, ModelError> {
        if let Some(&known) = self.edges.get(&id) {
            return Ok(known);
        }
        let record = self.index.record(id, "EDGE_CURVE");
        if let Some(curve) = record.and_then(|edge| args(edge).get(3)).and_then(as_ref) {
            self.repeats.geometry(self.index, curve)?;
        }
        let edge = record.and_then(|edge| {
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
        Ok(place)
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
