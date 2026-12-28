//! A model of triangles as flat faces, for formats that have no exact surfaces.

use std::collections::{BTreeMap, HashMap};

use super::prism::Shapes;
use crate::iges::curve::Curve;
use crate::iges::sew::{Edge, SewnFace, Shell};
use crate::iges::surface::{Surface, frame};
use crate::iges::write::{Body, Part};
use crate::loaders::{LoadedModel, ModelError};
use crate::math::{Mat4, apply, cross, length, sub};
use crate::mesh::Mesh;
use crate::union::{join, root};

/// The most triangles of a model that become faces. Each takes about 1 kB of the file, and CAD programs stop
/// answering long before a model for pictures ends.
const MOST: usize = 50_000;
/// Corners nearer than this are one, millimetres.
const SAME: f64 = 1e-4;
/// The least area of a triangle with a direction, twice, mm².
const LEAST: f64 = 1e-9;

/// The edge between two vertices, and the triangles that run along it each way.
#[derive(Default)]
struct Shared {
    edge: usize,
    along: u32,
    against: u32,
    first: usize,
}

/// A model moved by a matrix, as shells of triangles. What hangs together is one body, a solid where
/// it is closed.
pub(super) fn shapes(name: &str, model: &LoadedModel, by: &Mat4) -> Result<Shapes, ModelError> {
    let count: usize = model.meshes.iter().map(Mesh::triangle_count).sum();
    if count > MOST {
        return Err(ModelError::TooLarge("triangles"));
    }
    let mut out = Shapes::default();
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut known: HashMap<[i64; 3], usize> = HashMap::new();
    let mut edges: Vec<Edge> = Vec::new();
    let mut shared: HashMap<[usize; 2], Shared> = HashMap::new();
    let mut faces: Vec<SewnFace> = Vec::new();
    let mut group: Vec<usize> = Vec::new();
    // Mirrored triangles would look inward.
    let is_mirrored = {
        let axis = |k: usize| [by[k], by[k + 1], by[k + 2]];
        crate::math::dot(cross(axis(0), axis(4)), axis(8)) < 0.0
    };
    for mesh in &model.meshes {
        let color = model.materials.get(mesh.material).map(|m| {
            let [r, g, b, _] = m.color;
            [r, g, b].map(crate::linear_to_srgb)
        });
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let mut ids = [0; 3];
            for (id, index) in ids.iter_mut().zip(triangle) {
                let Some(p) = mesh.positions.get(*index as usize) else {
                    return Err(ModelError::Damaged);
                };
                let p = apply(by, p.map(f64::from));
                if !p.iter().all(|v| v.is_finite()) {
                    return Err(ModelError::Damaged);
                }
                let key = p.map(|v| (v / SAME).round() as i64);
                *id = *known.entry(key).or_insert_with(|| {
                    vertices.push(key.map(|v| v as f64 * SAME));
                    vertices.len() - 1
                });
            }
            if is_mirrored {
                ids.swap(1, 2);
            }
            let [a, b, c] = ids.map(|i| vertices[i]);
            let normal = cross(sub(b, a), sub(c, a));
            if length(normal) < LEAST {
                continue;
            }
            let own = faces.len();
            group.push(own);
            let sides = [[ids[0], ids[1]], [ids[1], ids[2]], [ids[2], ids[0]]].map(|[a, b]| {
                let ends = [a.min(b), a.max(b)];
                let is_along = a < b;
                let side = shared.entry(ends).or_insert_with(|| {
                    let curve = Curve::Line(ends.map(|v| vertices[v]));
                    edges.push(Edge { curve, ends });
                    Shared {
                        edge: edges.len() - 1,
                        first: own,
                        ..Shared::default()
                    }
                });
                if is_along {
                    side.along += 1;
                } else {
                    side.against += 1;
                }
                join(&mut group, own, side.first);
                (side.edge, is_along)
            });
            let surface = Surface::Plane(frame(a, normal));
            faces.push(out.face(surface, color, vec![sides.to_vec()], false));
        }
    }
    if faces.is_empty() {
        return Err(ModelError::Empty);
    }
    let mut open = vec![false; faces.len()];
    for side in shared.values() {
        let at = root(&mut group, side.first);
        open[at] |= (side.along, side.against) != (1, 1);
    }
    let mut bodies: BTreeMap<usize, Shell> = BTreeMap::new();
    for (i, face) in faces.into_iter().enumerate() {
        let at = root(&mut group, i);
        bodies.entry(at).or_default().faces.push(face);
    }
    for (at, mut shell) in bodies {
        shell.is_closed = !open[at];
        own_edges(&mut shell, &vertices, &edges);
        out.bodies.push(Body {
            name: name.to_owned(),
            outer: Part {
                shell,
                is_inside_out: false,
            },
            voids: Vec::new(),
        });
    }
    Ok(out)
}

/// Gives a shell the edges and vertices that its faces use, with places of its own.
fn own_edges(shell: &mut Shell, vertices: &[[f64; 3]], edges: &[Edge]) {
    let mut edge_of: HashMap<usize, usize> = HashMap::new();
    let mut vertex_of: HashMap<usize, usize> = HashMap::new();
    for (edge, _) in shell.faces.iter_mut().flat_map(|f| &mut f.loops).flatten() {
        *edge = *edge_of.entry(*edge).or_insert_with(|| {
            let old = &edges[*edge];
            let ends = old.ends.map(|v| {
                *vertex_of.entry(v).or_insert_with(|| {
                    shell.vertices.push(vertices[v]);
                    shell.vertices.len() - 1
                })
            });
            let curve = old.curve.clone();
            shell.edges.push(Edge { curve, ends });
            shell.edges.len() - 1
        });
    }
}
