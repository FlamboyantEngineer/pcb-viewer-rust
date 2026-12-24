//! The faces a plane leaves in the bodies of a scene.
//!
//! Models and added bodies are closed, so their inside is what their cut lines enclose. The parts
//! of a board are not: foil and coatings come as their outer faces, and hole walls as one wall. Such
//! a sheet is taken as thick as the scene says it is, on the side its normals point away from.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use ecad_field::geometry::{V3, dot, sub};
use ecad_field::{CutLine, Plane, Transform, cut_faces, cut_lines, join_lines};

use super::{Clip, CpuMesh, MeshId, Scene3dData, m32};
use crate::field::pick::padded;

/// Planes whose cuts are kept, so that going back to one costs nothing.
const PLANES: usize = 8;

/// Triangles one frame cuts before it leaves the rest to the next: a few milliseconds.
const TRIANGLES_PER_CALL: usize = 300_000;

/// What the parts of a board measure when the scene does not tell, in millimetres
/// (PV-SCN-2.2 and 2.3).
const FOIL: f64 = 0.035;
const FINISH: f64 = 0.006;
const COVER: f64 = 0.01;
const PASTE: f64 = 0.04;
/// The usual plating of a hole. The scene has its inner wall only.
const PLATING: f64 = 0.025;

/// A corner this near to the plane lies on it, as `ecad_field::cut_lines` has it.
const ON_PLANE: f64 = 1e-5;

/// Which of the faces in one plane is seen: the lowest. Where the mask covers copper both have
/// one, and the copper and the plating lie in the laminate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Rank {
    Body,
    Laminate,
    Coating,
}

/// What a plane leaves of one mesh, or of a few that make one body.
#[derive(Debug)]
pub(crate) struct BodyCut {
    /// Where it cuts the surface, in coordinates of the plane.
    pub lines: Vec<CutLine>,
    /// The inside, as a mesh in the scene with the name, the place in the board and the colour of
    /// the body. `None` for a surface that encloses nothing.
    pub cap: Option<CpuMesh>,
    pub rank: Rank,
}

/// A [`BodyCut`] with the index of the mesh it belongs to.
pub(crate) type Placed = (usize, Arc<BodyCut>);

/// How a group of meshes makes a body.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// Its surface is closed, in one mesh or in all of them together.
    Closed,
    /// One face of a layer this thick.
    Sheet(f64),
}

#[derive(Debug, Clone, PartialEq)]
struct Body {
    /// Indices in the scene, one after the other.
    meshes: std::ops::Range<usize>,
    kind: Kind,
    rank: Rank,
}

/// A mesh as it was when it was cut.
type Source = (Weak<[f32]>, [f32; 16]);

struct Entry {
    kind: Kind,
    sources: Vec<Source>,
    /// By the place of the mesh in the body.
    cuts: Vec<(usize, Arc<BodyCut>)>,
}

/// A cut face that a view draws.
#[derive(Debug, Clone)]
pub(crate) struct Cap {
    cut: Arc<BodyCut>,
    /// The index of the mesh it belongs to, in the scene or in the overlay.
    pub of: usize,
    /// Whether that is the copper of a highlighted net.
    pub on_net: bool,
}

impl Cap {
    pub fn mesh(&self) -> Option<&CpuMesh> {
        self.cut.cap.as_ref()
    }

    /// How far it is pushed back, as factor and units of `glPolygonOffset`, so that a surface of
    /// the scene in the same plane is seen before it, and of the cut faces the right one. The
    /// factors are small because they count in steps of a pixel: a face seen nearly edge-on would
    /// otherwise go far behind things that are behind it.
    pub fn offset(&self) -> (f32, f32) {
        match self.cut.rank {
            Rank::Body if self.on_net => (0.06, 2.0),
            Rank::Body => (0.12, 4.0),
            Rank::Laminate => (0.18, 6.0),
            Rank::Coating => (0.24, 8.0),
        }
    }
}

/// How the scene is cut in one frame, for drawing and for picking.
#[derive(Debug, Clone, Default)]
pub(crate) struct CutFrame {
    pub clip: Option<Clip>,
    pub caps: Arc<Vec<Cap>>,
}

impl CutFrame {
    /// The planes that cut a mesh.
    pub fn of(&self, mesh: &CpuMesh) -> Option<&Clip> {
        self.clip.as_ref().filter(|c| c.cuts(mesh.id))
    }
}

/// The cuts of a view, kept until its clip or its scene changes.
#[derive(Default)]
pub(crate) struct Cuts {
    pub frame: CutFrame,
    /// Rises with every change of `frame`.
    pub serial: u64,
    scene: Cutter,
    net: Cutter,
    /// The generations of the scene and the overlay that `frame` was made for, once it has all
    /// of their bodies.
    done: Option<(u64, u64)>,
}

impl Cuts {
    /// The scene or the overlay is another one.
    pub fn scene_changed(&mut self) {
        self.done = None;
    }

    /// Brings the cut up to date, and tells whether there is more to do in the next frame.
    pub fn update(
        &mut self,
        clip: Option<&Clip>,
        scene: &Scene3dData,
        net: Option<&Scene3dData>,
    ) -> bool {
        let made_for = (scene.generation, net.map_or(0, |n| n.generation));
        if self.done == Some(made_for) && self.frame.clip.as_ref() == clip {
            return false;
        }
        let mut caps = Vec::new();
        let mut complete = true;
        for plane in clip.into_iter().flat_map(Clip::planes) {
            let mut add = |(cuts, all): (Vec<Placed>, bool), on_net: bool| {
                complete &= all;
                let faces = cuts.into_iter().filter(|(_, cut)| cut.cap.is_some());
                caps.extend(faces.map(|(of, cut)| Cap { cut, of, on_net }));
            };
            let is_cut = |m: &CpuMesh| clip.is_some_and(|c| c.cuts(m.id));
            add(self.scene.cut(scene, plane, &is_cut), false);
            if let Some(net) = net {
                let is_cut = |m: &CpuMesh| clip.is_some_and(|c| c.cuts_overlay(m, scene));
                add(self.net.cut(net, plane, &is_cut), true);
            }
        }
        if !(caps.is_empty() && self.frame.caps.is_empty()) || self.frame.clip.as_ref() != clip {
            self.serial += 1;
        }
        self.frame = CutFrame {
            clip: clip.cloned(),
            caps: Arc::new(caps),
        };
        self.done = complete.then_some(made_for);
        !complete
    }
}

/// Cuts scenes in steps between frames, and keeps what it has cut.
#[derive(Default)]
pub(crate) struct Cutter {
    /// The plane used last comes last.
    planes: Vec<(Plane, HashMap<MeshId, Entry>)>,
    revision: u64,
}

fn is_flat(mesh: &CpuMesh) -> bool {
    mesh.vertices.get(5).is_some_and(|nz| nz.abs() > 0.5)
}

/// How high the walls of a mesh are, in its own frame.
fn height(mesh: &CpuMesh) -> f64 {
    let none = (f32::INFINITY, f32::NEG_INFINITY);
    let (low, high) =
        (mesh.positions()).fold(none, |(low, high), [_, _, z]| (low.min(z), high.max(z)));
    f64::from(high) - f64::from(low)
}

/// The height of the outer face of a mesh of the board, and 1 when it faces up or -1.
fn outer(mesh: &CpuMesh) -> (f64, f64) {
    let vertices = mesh.vertices.as_chunks::<6>().0.iter();
    let flat = vertices.copied().find(|v| v[5].abs() > 0.5);
    flat.map_or((0.0, 1.0), |v| (v[2].into(), f64::from(v[5]).signum()))
}

/// The layer and the outer height of each foil of the scene's own board, once each.
pub(crate) fn copper_heights(scene: &Scene3dData) -> Vec<(&str, f64)> {
    let mut out: Vec<(&str, f64)> = Vec::new();
    let own = scene.meshes.iter().filter(|m| m.id.instance == 0);
    for mesh in own.filter(|m| m.name.contains("copper_") && is_flat(m)) {
        let Some(layer) = mesh.layer_id().filter(|l| l.contains("copper")) else {
            continue;
        };
        if out.iter().all(|(l, _)| *l != layer) {
            out.push((layer, outer(mesh).0));
        }
    }
    out
}

/// What the meshes of a scene that `which` picks are bodies of.
fn bodies(scene: &Scene3dData, which: &dyn Fn(&CpuMesh) -> bool) -> Vec<Body> {
    let meshes = &scene.meshes;
    let mut out: Vec<Body> = Vec::new();
    // The height of the last foil's outer face and how thick it is. The coatings of a side follow
    // its foil.
    let mut foil: Option<(f64, f64)> = None;
    let mut i = 0;
    while let Some(mesh) = meshes.get(i) {
        let start = i;
        i += 1;
        if mesh.id.component.is_some() {
            while meshes.get(i).is_some_and(|m| {
                (m.id.component, m.id.instance) == (mesh.id.component, mesh.id.instance)
            }) {
                i += 1;
            }
            if meshes[start..i].iter().any(which) {
                out.push(Body {
                    meshes: start..i,
                    kind: Kind::Closed,
                    rank: Rank::Body,
                });
            }
            continue;
        }
        let next = meshes.get(i).filter(|m| m.id.instance == mesh.id.instance);
        let above_foil = |otherwise: f64| {
            let gap = foil.map_or(otherwise, |(top, _)| (outer(mesh).0 - top).abs());
            Kind::Sheet(if gap > 1e-6 { gap } else { otherwise })
        };
        let (kind, rank) = match &*mesh.name {
            "board_faces" => {
                if next.is_some_and(|m| &*m.name == "board_edges") {
                    i += 1;
                }
                (Kind::Closed, Rank::Laminate)
            }
            "board_edges" => (Kind::Closed, Rank::Laminate),
            "hole_plating" | "via_barrels" => (Kind::Sheet(PLATING), Rank::Body),
            "copper_edges_top" | "copper_edges_bottom" => continue,
            name if name == "copper_top"
                || name == "copper_bottom"
                || name.starts_with("inner_copper_") =>
            {
                // The edge of an inner foil has the name of the foil.
                if !is_flat(mesh) {
                    continue;
                }
                let edges = next.filter(|m| m.name.contains("copper_") && !is_flat(m));
                let thick = edges.map_or(FOIL, height);
                foil = Some((outer(mesh).0, thick));
                (Kind::Sheet(thick), Rank::Body)
            }
            "finish_top" | "finish_bottom" => (above_foil(FINISH), Rank::Body),
            "mask_top" | "mask_bottom" => {
                // It lies on the laminate, and over the foil.
                let (z, up) = outer(mesh);
                let thick = foil.map_or(FOIL, |(top, thick)| (z - (top - thick * up)).abs());
                (Kind::Sheet(thick), Rank::Coating)
            }
            "mask_relief_top" | "mask_relief_bottom" => (above_foil(COVER), Rank::Coating),
            "paste_top" | "paste_bottom" => (above_foil(PASTE), Rank::Coating),
            "silkscreen_top" | "silkscreen_bottom" => (Kind::Sheet(FINISH), Rank::Coating),
            _ => (Kind::Closed, Rank::Body),
        };
        if which(mesh) {
            out.push(Body {
                meshes: start..i,
                kind,
                rank,
            });
        }
    }
    out
}

/// Whether a plane passes through a box.
fn crosses(plane: &Plane, bounds: &([f32; 3], [f32; 3])) -> bool {
    let (low, high) = padded(bounds);
    let n = plane.normal();
    let reach = |far: bool| {
        (0..3).fold(-dot(n, plane.origin()), |sum, k| {
            let v = if (n[k] > 0.0) == far { high[k] } else { low[k] };
            sum + n[k] * f64::from(v)
        })
    };
    reach(false) <= 0.0 && reach(true) >= 0.0
}

impl Cutter {
    /// Forgets every cut.
    pub fn clear(&mut self) {
        self.planes.clear();
    }

    /// The bodies of `scene` that `which` picks, cut by `plane`, and whether they are all there. A
    /// large scene takes several calls.
    pub fn cut(
        &mut self,
        scene: &Scene3dData,
        plane: &Plane,
        which: &dyn Fn(&CpuMesh) -> bool,
    ) -> (Vec<Placed>, bool) {
        if self.revision != scene.revision() {
            self.revision = scene.revision();
            self.clear();
        }
        let known = self.planes.iter().position(|(p, _)| p == plane);
        let mut kept = known.map_or_else(|| (*plane, HashMap::new()), |i| self.planes.remove(i));
        let mut left = TRIANGLES_PER_CALL;
        let mut out = Vec::new();
        let mut complete = true;
        for body in bodies(scene, which) {
            let meshes = &scene.meshes[body.meshes.clone()];
            // The cut face of a sheet lies inside its own thickness.
            if !meshes
                .iter()
                .any(|m| crosses(plane, &thickened(m, body.kind)))
            {
                continue;
            }
            let id = meshes[0].id;
            let same = |entry: &&Entry| {
                entry.kind == body.kind
                    && entry.sources.len() == meshes.len()
                    && (entry.sources.iter().zip(meshes)).all(|((vertices, place), m)| {
                        std::ptr::addr_eq(vertices.as_ptr(), Arc::as_ptr(&m.vertices))
                            && place.map(f32::to_bits) == m.transform.map(f32::to_bits)
                    })
            };
            let entry = kept.1.get(&id).filter(same);
            if entry.is_none() {
                if left == 0 {
                    complete = false;
                    continue;
                }
                let triangles: usize = meshes.iter().map(|m| m.indices.len() / 3).sum();
                left = left.saturating_sub(triangles);
                kept.1.insert(
                    id,
                    Entry {
                        kind: body.kind,
                        sources: (meshes.iter())
                            .map(|m| (Arc::downgrade(&m.vertices), m.transform))
                            .collect(),
                        cuts: cut_body(meshes, &body, plane),
                    },
                );
            }
            let cuts = kept.1.get(&id).into_iter().flat_map(|e| &e.cuts);
            out.extend(cuts.map(|(k, cut)| (body.meshes.start + k, Arc::clone(cut))));
        }
        self.planes.push(kept);
        if self.planes.len() > PLANES {
            self.planes.remove(0);
        }
        // What lies under the others comes first.
        out.sort_by_key(|(_, cut)| std::cmp::Reverse(cut.rank));
        (out, complete)
    }
}

/// The box of a mesh with the layer it is the face of.
fn thickened(mesh: &CpuMesh, kind: Kind) -> ([f32; 3], [f32; 3]) {
    let more = match kind {
        Kind::Closed => 0.0,
        Kind::Sheet(thick) => thick as f32,
    };
    let (low, high) = mesh.bounds;
    (low.map(|v| v - more), high.map(|v| v + more))
}

fn cut_body(meshes: &[CpuMesh], body: &Body, plane: &Plane) -> Vec<(usize, Arc<BodyCut>)> {
    let mut out = Vec::new();
    let mut open = Vec::new();
    // The laminate is one body in two meshes, a model may be a body for each of its meshes.
    let together = body.rank == Rank::Laminate;
    let mut keep = |k: usize, mesh: &CpuMesh, lines: Vec<CutLine>, faces: &[[[f64; 2]; 3]]| {
        if !lines.is_empty() || !faces.is_empty() {
            let cut = BodyCut {
                cap: cap(mesh, plane, faces),
                lines,
                rank: body.rank,
            };
            out.push((k, Arc::new(cut)));
        }
    };
    let faces_of = |lines: &[CutLine]| cut_faces(lines, &|| true).unwrap_or_default();
    for (k, mesh) in meshes.iter().enumerate() {
        // A model without a pixel has no cut face either.
        if mesh.color[3] <= 0.0 {
            continue;
        }
        let Ok(place) = Transform::new(mesh.transform.map(f64::from)) else {
            continue;
        };
        let vertices = mesh.vertices.as_chunks::<6>().0;
        let lines = cut_lines(vertices, &mesh.indices, &place, plane, &|| true);
        let mut lines = lines.ok().flatten().unwrap_or_default();
        if let Kind::Sheet(thick) = body.kind {
            keep(k, mesh, lines, &sheet_faces(mesh, thick, &place, plane));
            continue;
        }
        let ends = if together {
            std::mem::take(&mut lines)
        } else {
            lines.extract_if(.., |l| !l.closed).collect()
        };
        open.extend(ends.into_iter().map(|l| (k, l)));
        let faces = faces_of(&lines);
        keep(k, mesh, lines, &faces);
    }
    let first = open.first().map(|(k, _)| *k);
    if let Some((k, mesh)) = first.and_then(|k| Some((k, meshes.get(k)?))) {
        let lines = join_lines(open.into_iter().map(|(_, l)| l));
        let faces = faces_of(&lines);
        keep(k, mesh, lines, &faces);
    }
    out
}

/// Triangles in the plane as a mesh of the scene that goes by the name of `of`.
fn cap(of: &CpuMesh, plane: &Plane, faces: &[[[f64; 2]; 3]]) -> Option<CpuMesh> {
    if faces.is_empty() {
        return None;
    }
    let corners: Vec<[f32; 3]> = (faces.iter().flatten())
        .map(|p| plane.point(*p).map(|v| v as f32))
        .collect();
    let indices: Vec<u32> = (0..corners.len() as u32).collect();
    let identity = m32(Transform::IDENTITY.matrix());
    Some(CpuMesh {
        color: of.color,
        surface: of.surface,
        component: of.component,
        layer: of.layer,
        requires: of.requires,
        ..CpuMesh::plain(of.id, &of.name, &corners, &indices, identity)
    })
}

/// The edges of a prism between the triangles 0 1 2 and 3 4 5.
const EDGES: [(usize, usize); 9] = [
    (0, 1),
    (1, 2),
    (2, 0),
    (3, 4),
    (4, 5),
    (5, 3),
    (0, 3),
    (1, 4),
    (2, 5),
];

/// Where the plane cuts a layer whose outer face is `mesh`: for each triangle the part of the plane
/// in the prism below it.
fn sheet_faces(mesh: &CpuMesh, thick: f64, place: &Transform, plane: &Plane) -> Vec<[[f64; 2]; 3]> {
    let mut out = Vec::new();
    let vertices = mesh.vertices.as_chunks::<6>().0;
    // Raised mask has a wall around it, which is the side of its layer and not the face of one.
    let walls = !mesh.name.starts_with("mask_relief");
    let n = plane.normal();
    let across: V3 =
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| dot(n, place.direction(e)));
    let height = dot(n, sub(place.point([0.0; 3]), plane.origin()));
    for triangle in mesh.indices.as_chunks::<3>().0 {
        let Some(corners) = corners(vertices, *triangle) else {
            continue;
        };
        if !walls && corners[0].1[2].abs() < 0.5 {
            continue;
        }
        // The outer corners, then those on the other side of the layer.
        let mut far = [0.0; 6];
        for (k, (p, normal)) in corners.iter().enumerate() {
            far[k] = dot(across, *p) + height;
            far[k + 3] = far[k] - thick * dot(across, *normal);
        }
        let front = far.map(|d| d >= -ON_PLANE);
        if front.iter().all(|f| *f) || !front.iter().any(|f| *f) {
            continue;
        }
        let flat: [[f64; 2]; 6] = std::array::from_fn(|k| {
            let (p, normal) = corners[k % 3];
            let deep = if k < 3 { 0.0 } else { thick };
            let inside: V3 = std::array::from_fn(|i| p[i] - normal[i] * deep);
            plane.project(place.point(inside))
        });
        let mut points = [[0.0; 2]; 9];
        let mut count = 0;
        for (a, b) in EDGES.into_iter().filter(|(a, b)| front[*a] != front[*b]) {
            let t = (far[a] / (far[a] - far[b])).clamp(0.0, 1.0);
            points[count] = [0, 1].map(|i| flat[a][i] + (flat[b][i] - flat[a][i]) * t);
            count += 1;
        }
        fan(&mut points[..count], &mut out);
    }
    out
}

/// The corners of a triangle with their normals.
fn corners(vertices: &[[f32; 6]], triangle: [u32; 3]) -> Option<[(V3, V3); 3]> {
    let mut out = [([0.0; 3], [0.0; 3]); 3];
    for (corner, i) in out.iter_mut().zip(triangle) {
        let [x, y, z, a, b, c] = vertices.get(i as usize)?.map(f64::from);
        *corner = ([x, y, z], [a, b, c]);
    }
    Some(out)
}

/// The triangles of the convex shape with these corners, which come in any order.
fn fan(points: &mut [[f64; 2]], out: &mut Vec<[[f64; 2]; 3]>) {
    let count = points.len() as f64;
    let sum = (points.iter()).fold([0.0; 2], |s, p| [s[0] + p[0], s[1] + p[1]]);
    let middle = sum.map(|v| v / count);
    let angle = |p: &[f64; 2]| (p[1] - middle[1]).atan2(p[0] - middle[0]);
    points.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
    let Some((&first, rest)) = points.split_first() else {
        return;
    };
    for pair in rest.windows(2) {
        let (b, c) = (pair[0], pair[1]);
        let area = (b[0] - first[0]) * (c[1] - first[1]) - (b[1] - first[1]) * (c[0] - first[0]);
        if area > 1e-12 {
            out.push([first, b, c]);
        }
    }
}

/// `CUT` in `scene.frag`, beside the numbers of [`super::Surface`].
pub(crate) const SHADING: i32 = 11;

/// The distance between the lines of the hatch in a scene of this size, in millimetres. It is the same
/// on all faces of a cut.
pub(crate) fn hatch((low, high): ([f32; 3], [f32; 3])) -> f32 {
    let sides = low.iter().zip(&high).map(|(a, b)| (b - a).max(0.0));
    sides.map(|side| side * side).sum::<f32>().sqrt() / 100.0
}

/// The colour of a cut face: that of its body, half way to grey, so that it is not taken for the
/// surface of the body or for a value of a field.
pub(crate) fn muted([r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let gray = 0.25 + 0.4 * light;
    let [r, g, b] = [r, g, b].map(|v| f32::midpoint(v, gray));
    [r, g, b, a]
}
