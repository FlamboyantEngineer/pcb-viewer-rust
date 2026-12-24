//! From the shells of a STEP file to the geometry kernel's, face by face.
//!
//! The kernel has a conversion of whole shells, but it numbers an edge before it knows whether
//! its curve converts, so that one such edge shifts all later ones, and it leaves faces out
//! without saying which. Here a face is taken with all its edges or not at all, and keeps its id.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};

use truck_meshalgo::prelude::*;
use truck_stepio::r#in::alias::{Curve3D, Cut};
use truck_stepio::r#in::ruststep::ast::Name;
use truck_stepio::r#in::ruststep::tables::{IntoOwned, PlaceHolder};
use truck_stepio::r#in::{EdgeCurveHolder, FaceSurfaceHolder, Table};
use truck_topology::compress::{
    CompressedEdge, CompressedEdgeIndex, CompressedFace, CompressedShell,
};

use super::{Index, StepSurface};

/// A shell whose faces are all complete, and the `ADVANCED_FACE` of each.
pub(super) struct Converted {
    pub shell: CompressedShell<Point3, Curve3D, StepSurface>,
    pub faces: Vec<u64>,
    /// The `EDGE_CURVE` of each edge.
    pub edges: Vec<u64>,
}

/// Converts what the kernel can of shell `id`. `trimmed` are the edges whose curve may go on
/// beyond their vertices.
pub(super) fn convert(table: &Table, index: &Index, trimmed: &HashSet<u64>, id: u64) -> Converted {
    let mut out = Shell {
        table,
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
    let mut faces = Vec::new();
    for face in table.shell.get(&id).into_iter().flat_map(|s| &s.cfs_faces) {
        if let Some((id, face)) = out.face(face) {
            out.made.faces.push(face);
            faces.push(id);
        }
    }
    let mut edges = vec![0; out.made.edges.len()];
    for (id, place) in out.edges {
        if let Some(place) = place {
            edges[place] = id;
        }
    }
    Converted {
        shell: out.made,
        faces,
        edges,
    }
}

/// The kernel unwraps what it reads: where panics unwind, one costs only what is converted.
fn guarded<T>(convert: impl FnOnce() -> Option<T>) -> Option<T> {
    catch_unwind(AssertUnwindSafe(convert)).ok().flatten()
}

fn reference<T>(p: &PlaceHolder<T>) -> Option<u64> {
    match p {
        PlaceHolder::Ref(Name::Entity(id)) => Some(*id),
        _ => None,
    }
}

struct Shell<'a> {
    table: &'a Table,
    index: &'a Index<'a>,
    trimmed: &'a HashSet<u64>,
    /// Places in `made` by entity; an edge that does not convert has none.
    vertices: HashMap<u64, usize>,
    edges: HashMap<u64, Option<usize>>,
    made: CompressedShell<Point3, Curve3D, StepSurface>,
}

impl Shell<'_> {
    fn face<T>(&mut self, face: &PlaceHolder<T>) -> Option<(u64, CompressedFace<StepSurface>)> {
        let id = reference(face)?;
        let (id, orientation) = match self.table.oriented_face.get(&id) {
            Some(f) => (reference(&f.face_element)?, f.orientation),
            None => (id, true),
        };
        let face = self.table.face_surface.get(&id)?;
        let surface = guarded(|| surface(self.table, face))?;
        let boundaries = self.boundaries(face)?;
        let face = CompressedFace {
            boundaries,
            orientation,
            surface,
        };
        Some((id, face))
    }

    fn boundaries(&mut self, face: &FaceSurfaceHolder) -> Option<Vec<Vec<CompressedEdgeIndex>>> {
        let mut out = Vec::new();
        for bound in &face.bounds {
            let bound = self.table.face_bound.get(&reference(bound)?)?;
            let id = reference(&bound.bound)?;
            let Some(edges) = self.table.edge_loop.get(&id) else {
                // A loop of another kind, such as the vertex at the tip of a cone, trims
                // nothing.
                let records = self.index.records.get(&id)?;
                if records.iter().any(|r| r.name == "EDGE_LOOP") {
                    return None;
                }
                continue;
            };
            let mut wire = Vec::new();
            for edge in &edges.edge_list {
                let id = reference(edge)?;
                let (id, forward) = match self.table.oriented_edge.get(&id) {
                    Some(e) => (reference(&e.edge_element)?, e.orientation),
                    None => (id, true),
                };
                wire.push(CompressedEdgeIndex {
                    index: self.edge(id)?,
                    orientation: forward == bound.orientation,
                });
            }
            if !bound.orientation {
                wire.reverse();
            }
            out.push(wire);
        }
        Some(out)
    }

    fn edge(&mut self, id: u64) -> Option<usize> {
        if let Some(&known) = self.edges.get(&id) {
            return known;
        }
        let edge = self.table.edge_curve.get(&id).and_then(|e| {
            let cut = self.trimmed.contains(&id);
            let (curve, ends) = guarded(|| edge_curve(self.table, e, cut))?;
            let vertices = [reference(&e.edge_start)?, reference(&e.edge_end)?];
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

fn surface(table: &Table, face: &FaceSurfaceHolder) -> Option<StepSurface> {
    let surface = face.face_geometry.clone().into_owned(table).ok()?;
    let mut surface = StepSurface::try_from(&surface).ok()?;
    if !face.same_sense {
        surface.invert();
    }
    Some(surface)
}

/// The curve of an edge from its start to its end, and these.
fn edge_curve(table: &Table, edge: &EdgeCurveHolder, cut: bool) -> Option<(Curve3D, [Point3; 2])> {
    let edge = edge.clone().into_owned(table).ok()?;
    let ends = [&edge.edge_start, &edge.edge_end].map(|v| Point3::from(&v.vertex_geometry));
    let curve = edge.parse_curve3d().ok()?;
    let curve = if cut { between(curve, ends)? } else { curve };
    Some((curve, ends))
}

/// The part of a spline between two of its points. The kernel cuts lines and conics at the
/// vertices of an edge itself, but takes a spline whole.
fn between(mut curve: Curve3D, [from, to]: [Point3; 2]) -> Option<Curve3D> {
    if !matches!(
        curve,
        Curve3D::BSplineCurve(_) | Curve3D::NurbsCurve(_) | Curve3D::Polyline(_)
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
