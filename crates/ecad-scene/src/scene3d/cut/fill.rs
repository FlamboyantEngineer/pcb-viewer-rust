//! From the triangles that a plane crosses to the faces it leaves.

use std::collections::HashMap;

use ecad_field::geometry::{V3, dot, sub};
use ecad_field::{CutLine, Plane, Transform, cut_faces, cut_lines, join_lines};
use pcb_scene3d::math::IDENTITY;

use super::runs::Runs;
use super::{BodyCut, Rank};
use crate::scene3d::instance::corners as box_corners;
use crate::scene3d::{CpuMesh, EMPTY_BOX, grow, m32};

/// A corner this near to the plane lies on it, as `ecad_field::cut_lines` has it.
const ON_PLANE: f64 = 1e-5;

/// A plane in the frame of a mesh: how far a point of the mesh lies in front of it, in the scene.
#[derive(Debug, Clone, Copy)]
pub(super) struct Level {
    across: V3,
    height: f64,
}

impl Level {
    pub fn new(place: &Transform, plane: &Plane) -> Self {
        let n = plane.normal();
        let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        Self {
            across: axes.map(|e| dot(n, place.direction(e))),
            height: dot(n, sub(place.point([0.0; 3]), plane.origin())),
        }
    }

    fn distance(&self, p: V3) -> f64 {
        dot(self.across, p) + self.height
    }

    /// Whether a box has a point within `reach` of the plane. One without an end does.
    pub fn comes_near(&self, (low, high): &([f32; 3], [f32; 3]), reach: f64) -> bool {
        let mut ends = [self.height; 2];
        for (k, across) in self.across.iter().enumerate() {
            let sides = [low[k], high[k]].map(|v| across * f64::from(v));
            ends[0] += sides[0].min(sides[1]);
            ends[1] += sides[0].max(sides[1]);
        }
        !(ends[0] > reach || ends[1] < -reach)
    }
}

/// The lines in which a plane cuts one mesh of a closed body, and how many triangles were read.
pub(super) fn lines(mesh: &CpuMesh, runs: &Runs, plane: &Plane) -> (Vec<CutLine>, usize) {
    let Ok(place) = Transform::new(mesh.transform.map(f64::from)) else {
        return (Vec::new(), 0);
    };
    let near = runs.near(mesh, &Level::new(&place, plane), 2.0 * ON_PLANE);
    let vertices = mesh.vertices.as_chunks::<6>().0;
    let lines = cut_lines(vertices, &near, &place, plane, &|| true);
    (lines.ok().flatten().unwrap_or_default(), near.len() / 3)
}

/// The cut of a layer of the board, and how many triangles were read.
pub(super) fn sheet(
    mesh: &CpuMesh,
    runs: &Runs,
    thick: f64,
    plane: &Plane,
    rank: Rank,
) -> (Option<BodyCut>, usize) {
    let Ok(place) = Transform::new(mesh.transform.map(f64::from)) else {
        return (None, 0);
    };
    let level = Level::new(&place, plane);
    // A layer is as much thicker in the scene as its mesh is larger there.
    let reach = thick * dot(level.across, level.across).sqrt() + 2.0 * ON_PLANE;
    let near = runs.near(mesh, &level, reach);
    let vertices = mesh.vertices.as_chunks::<6>().0;
    let lines = cut_lines(vertices, &near, &place, plane, &|| true);
    let lines = lines.ok().flatten().unwrap_or_default();
    let cap = cap(mesh, plane, &sheet_faces(mesh, &near, thick, &place, plane));
    let cut = (cap.is_some() || !lines.is_empty()).then_some(BodyCut {
        lines,
        outline: Vec::new(),
        cap,
        rank,
    });
    (cut, near.len() / 3)
}

/// A line with what is asked of it often.
#[derive(Debug, Clone)]
struct Ring {
    line: CutLine,
    low: [f64; 2],
    high: [f64; 2],
    /// Twice what it encloses, below 0 when it runs clockwise as around a hole. 0 for an open line.
    area: f64,
}

impl Ring {
    fn new(line: CutLine) -> Self {
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &line.points {
            low = [0, 1].map(|k| low[k].min(p[k]));
            high = [0, 1].map(|k| high[k].max(p[k]));
        }
        let turn = |(p, q): (&[f64; 2], &[f64; 2])| {
            (p[0] - low[0]) * (q[1] - low[1]) - (p[1] - low[1]) * (q[0] - low[0])
        };
        let next = line.points.iter().cycle().skip(1);
        let area = if line.closed {
            line.points.iter().zip(next).map(turn).sum()
        } else {
            0.0
        };
        Self {
            line,
            low,
            high,
            area,
        }
    }

    fn start(&self) -> [f64; 2] {
        self.line.points.first().copied().unwrap_or_default()
    }

    /// Whether a point is within the line.
    fn surrounds(&self, p: [f64; 2]) -> bool {
        if !self.line.closed || (0..2).any(|k| p[k] < self.low[k] || p[k] > self.high[k]) {
            return false;
        }
        let points = &self.line.points;
        let next = points.iter().cycle().skip(1);
        points.iter().zip(next).fold(false, |inside, (a, b)| {
            let crosses = (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]);
            inside ^ crosses
        })
    }
}

/// A part of the inside of a body: what lies around it and the holes in it.
#[derive(Debug, Clone)]
pub(super) struct Piece {
    /// The mesh of the body that gives it its colour.
    pub of: usize,
    rings: Vec<Ring>,
}

impl Piece {
    /// Whether a point is inside, and then the size of the smallest line around it.
    fn around(&self, p: [f64; 2]) -> Option<f64> {
        let around = self.rings.iter().filter(|r| r.surrounds(p));
        let (count, least) = around.fold((0, f64::INFINITY), |(count, least), r| {
            (count + 1, r.area.abs().min(least))
        });
        (count % 2 == 1).then_some(least)
    }
}

/// A stretch between two points, the same from both of its ends.
type Stretch = [[u64; 2]; 2];

fn stretches(line: &CutLine) -> impl Iterator<Item = (Stretch, f64)> {
    let next = line.points.iter().cycle().skip(1);
    let pairs = line.points.iter().zip(next);
    let count = line.points.len() - usize::from(!line.closed);
    pairs.take(count).map(|(p, q)| {
        let mut key = [p, q].map(|p| p.map(f64::to_bits));
        key.sort_unstable();
        (key, (p[0] - q[0]).hypot(p[1] - q[1]))
    })
}

/// Puts the lines of the meshes of one body together. Lines that stay open are joined with those of the
/// other meshes. A hole belongs to the piece around it, whichever mesh it is in. A piece has
/// the colour of the mesh with the longest part of its outline, and one that is closed in a mesh that of
/// the mesh.
pub(super) fn pieces(lines: Vec<(usize, Vec<CutLine>)>) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut open: Vec<(usize, CutLine)> = Vec::new();
    for (of, mut lines) in lines {
        open.extend(lines.extract_if(.., |l| !l.closed).map(|l| (of, l)));
        if !lines.is_empty() {
            let rings = lines.into_iter().map(Ring::new).collect();
            out.push(Piece { of, rings });
        }
    }
    out.extend(joined(&open));
    if out.len() > 1 {
        give_holes_away(&mut out);
    }
    out
}

/// Joins open lines of several meshes and makes a piece of each outline with its holes.
fn joined(open: &[(usize, CutLine)]) -> Vec<Piece> {
    let mut whose: HashMap<Stretch, usize> = HashMap::new();
    for (of, line) in open {
        whose.extend(stretches(line).map(|(key, _)| (key, *of)));
    }
    let colour = |line: &CutLine| {
        let mut long: Vec<(usize, f64)> = Vec::new();
        for (key, length) in stretches(line) {
            // The gaps that were closed are of no mesh.
            let Some(of) = whose.get(&key) else {
                continue;
            };
            match long.iter_mut().find(|(k, _)| k == of) {
                Some((_, sum)) => *sum += length,
                None => long.push((*of, length)),
            }
        }
        // Of equal ones the first mesh.
        let longest = long
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
        longest.map_or(0, |(of, _)| *of)
    };
    let lines = join_lines(open.iter().map(|(_, l)| l.clone()));
    let mut rings: Vec<Ring> = lines.into_iter().map(Ring::new).collect();
    // What is around another line comes before it.
    rings.sort_by(|a, b| b.area.abs().total_cmp(&a.area.abs()));
    let mut out: Vec<Piece> = Vec::new();
    for ring in rings {
        let mut nearest = out.iter_mut().rev();
        let around = nearest.find(|p| ring.line.closed && p.around(ring.start()).is_some());
        if let Some(piece) = around {
            piece.rings.push(ring);
        } else {
            out.push(Piece {
                of: colour(&ring.line),
                rings: vec![ring],
            });
        }
    }
    out
}

/// Gives lines that run around a hole, and have nothing of their own mesh around them, to the piece they
/// are a hole in: a painted bore is a mesh of its own.
fn give_holes_away(pieces: &mut Vec<Piece>) {
    let mut moves = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        for (k, ring) in piece.rings.iter().enumerate() {
            if ring.area >= 0.0 {
                continue;
            }
            let start = ring.start();
            let others = pieces.iter().enumerate().filter(|(j, _)| *j != i);
            let around = others.filter_map(|(j, other)| Some((j, other.around(start)?)));
            let Some((to, _)) = around.min_by(|a, b| a.1.total_cmp(&b.1)) else {
                continue;
            };
            let own = piece.rings.iter().enumerate();
            let own = own.filter(|(l, other)| *l != k && other.surrounds(start));
            if own.count() % 2 == 0 {
                moves.push((i, k, to));
            }
        }
    }
    for (from, k, to) in moves.into_iter().rev() {
        let ring = pieces[from].rings.remove(k);
        pieces[to].rings.push(ring);
    }
    pieces.retain(|p| !p.rings.is_empty());
}

/// Fills a piece, and tells how many corners that took. `before` are the cuts that another plane left of
/// the body: where the inside was the same nothing is filled and nothing uploaded.
pub(super) fn fill<'a>(
    piece: Piece,
    mesh: &CpuMesh,
    plane: &Plane,
    before: impl Iterator<Item = &'a BodyCut>,
    rank: Rank,
) -> (BodyCut, usize) {
    let lines: Vec<CutLine> = piece.rings.into_iter().map(|r| r.line).collect();
    let outline = outline(&lines);
    let mut same = before.filter(|cut| is_same(&cut.outline, &outline));
    let (cap, corners) = if let Some(cap) = same.find_map(|cut| cut.cap.as_ref()) {
        let corners = outline.iter().flat_map(|l| &l.points);
        (Some(in_plane(mesh, plane, cap.clone(), corners)), 0)
    } else {
        let faces = cut_faces(&outline, &|| true).unwrap_or_default();
        let corners = outline.iter().map(|l| l.points.len()).sum();
        (cap(mesh, plane, &faces), corners)
    };
    let cut = BodyCut {
        lines,
        outline,
        cap,
        rank,
    };
    (cut, corners)
}

/// The face that a body had in the plane `from`, laid onto `to` while its own is not made yet. The body
/// went along with `moved` since. `None` where the planes stand too steeply on each other.
pub(super) fn carried(
    cut: &BodyCut,
    from: &Plane,
    moved: &Transform,
    to: &Plane,
) -> Option<BodyCut> {
    let n = to.normal();
    let flat = |v: V3| {
        let off = dot(v, n);
        [0, 1, 2].map(|k| v[k] - n[k] * off)
    };
    let onto = |p: V3| {
        let off = to.distance(p);
        [0, 1, 2].map(|k| p[k] - n[k] * off)
    };
    let steep = dot(moved.direction(from.normal()), n).abs();
    let old = cut.cap.as_ref().filter(|_| steep > 0.5)?;
    let mut bounds = EMPTY_BOX;
    for corner in box_corners(old.bounds.0, old.bounds.1) {
        let there = onto(moved.point(corner.map(f64::from)));
        grow(&mut bounds, there.map(|v| v as f32));
    }
    let [u, v] = [from.u(), from.v()].map(|axis| flat(moved.direction(axis)));
    let cap = CpuMesh {
        transform: columns([u, v, n, onto(moved.point(from.origin()))]),
        bounds,
        ..old.clone()
    };
    Some(BodyCut {
        cap: Some(cap),
        ..cut.clone()
    })
}

/// How far a corner may be beside a straight line and still lie on it, and two outlines apart and be
/// the same, in millimetres: what is lost in reckoning.
const STRAIGHT: f64 = 1e-7;

/// The closed ones of `lines` without the points on their straight stretches. A plane crosses the
/// diagonals of an upright wall at another place at each height, and its corners at the same.
fn outline(lines: &[CutLine]) -> Vec<CutLine> {
    let closed = lines.iter().filter(|l| l.closed);
    let without = closed.map(|line| {
        let next = line.points.iter().cycle().skip(1);
        let mut last = line.points.last().copied().unwrap_or_default();
        let mut points = Vec::with_capacity(line.points.len());
        for (&p, &q) in line.points.iter().zip(next) {
            let (to, on) = ([p[0] - last[0], p[1] - last[1]], [q[0] - p[0], q[1] - p[1]]);
            let aside = (to[0] * on[1] - to[1] * on[0]).abs();
            let is_ahead = to[0] * on[0] + to[1] * on[1] > 0.0;
            let long = (to[0] + on[0]).hypot(to[1] + on[1]);
            if !is_ahead || aside > STRAIGHT * long {
                points.push(p);
                last = p;
            }
        }
        CutLine {
            closed: true,
            points,
        }
    });
    without.collect()
}

fn is_same(a: &[CutLine], b: &[CutLine]) -> bool {
    let near = |(p, q): (&[f64; 2], &[f64; 2])| {
        (p[0] - q[0]).abs() <= STRAIGHT && (p[1] - q[1]).abs() <= STRAIGHT
    };
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.points.len() == b.points.len() && a.points.iter().zip(&b.points).all(near)
        })
}

/// Triangles in the plane as a mesh of the scene that goes by the name of `of`.
fn cap(of: &CpuMesh, plane: &Plane, faces: &[[[f64; 2]; 3]]) -> Option<CpuMesh> {
    if faces.is_empty() {
        return None;
    }
    let corners = faces.iter().flatten();
    let flat: Vec<[f32; 3]> = corners
        .clone()
        .map(|p| [p[0] as f32, p[1] as f32, 0.0])
        .collect();
    let indices: Vec<u32> = (0..flat.len() as u32).collect();
    let face = CpuMesh::plain(of.id, &of.name, &flat, &indices, m32(&IDENTITY));
    Some(in_plane(of, plane, face, corners))
}

/// A mesh in coordinates of the plane put into the scene, with the looks of `of`. `corners` are those
/// that reach farthest.
fn in_plane<'a>(
    of: &CpuMesh,
    plane: &Plane,
    face: CpuMesh,
    corners: impl Iterator<Item = &'a [f64; 2]>,
) -> CpuMesh {
    let mut bounds = EMPTY_BOX;
    for corner in corners {
        grow(&mut bounds, plane.point(*corner).map(|v| v as f32));
    }
    let face = CpuMesh {
        transform: columns([plane.u(), plane.v(), plane.normal(), plane.origin()]),
        bounds,
        ..face
    };
    with_looks(face, of)
}

/// The transform with these axes and this origin.
fn columns([u, v, n, o]: [V3; 4]) -> [f32; 16] {
    #[rustfmt::skip]
    let matrix = [
        u[0], u[1], u[2], 0.0,
        v[0], v[1], v[2], 0.0,
        n[0], n[1], n[2], 0.0,
        o[0], o[1], o[2], 1.0,
    ];
    m32(&matrix)
}

/// `face` with the looks of `of`, shown and hidden with it.
fn with_looks(face: CpuMesh, of: &CpuMesh) -> CpuMesh {
    CpuMesh {
        pin: of.pin.clone(),
        color: of.color,
        surface: of.surface,
        component: of.component,
        layer: of.layer,
        requires: of.requires,
        ..face
    }
}

/// Gives a cut face that was kept the looks that its mesh has now. Its buffers stay.
pub(super) fn recolor(cut: &mut std::sync::Arc<BodyCut>, of: &CpuMesh) {
    let looks = |m: &CpuMesh| {
        let color = m.color.map(f32::to_bits);
        (color, m.surface, m.component, m.layer, m.requires)
    };
    if let Some(cap) = &cut.cap
        && looks(cap) != looks(of)
    {
        let cap = Some(with_looks(cap.clone(), of));
        let was = BodyCut::clone(cut);
        *cut = std::sync::Arc::new(BodyCut { cap, ..was });
    }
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
fn sheet_faces(
    mesh: &CpuMesh,
    indices: &[u32],
    thick: f64,
    place: &Transform,
    plane: &Plane,
) -> Vec<[[f64; 2]; 3]> {
    let mut out = Vec::new();
    let vertices = mesh.vertices.as_chunks::<6>().0;
    // Raised mask has a wall around it, which is the side of its layer and not the face of one.
    let walls = !mesh.name.starts_with("mask_relief");
    let level = Level::new(place, plane);
    for triangle in indices.as_chunks::<3>().0 {
        let Some(corners) = corners(vertices, *triangle) else {
            continue;
        };
        if !walls && corners[0].1[2].abs() < 0.5 {
            continue;
        }
        // The outer corners, then those on the other side of the layer.
        let mut far = [0.0; 6];
        for (k, (p, normal)) in corners.iter().enumerate() {
            far[k] = level.distance(*p);
            far[k + 3] = far[k] - thick * dot(level.across, *normal);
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
