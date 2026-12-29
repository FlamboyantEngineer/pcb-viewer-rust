//! Where a plane cuts a mesh, and the faces the cut leaves in a solid body.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::ops::Range;

use crate::chain::{join_equal, join_near, tidy, walk};
use crate::geometry::{V3, dot, sub};
use crate::{FieldError, Plane, Transform};

/// A corner this near to the plane, in millimetres, lies on it. It is what is lost of a place
/// 100 mm from the origin in an `f32`.
pub const ON_PLANE: f64 = 1e-5;

/// Loose ends this near to each other, in millimetres, are joined: neighbouring faces of a model
/// are often divided differently along their common edge.
const JOIN: f64 = 1e-3;

/// The filled faces are true to this, in millimetres: the nanometre of the board model.
const GRAIN: f64 = 1e-6;

/// Triangles between two questions whether to go on.
const BATCH: usize = 1 << 16;

/// A line in which a plane cuts a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct CutLine {
    /// The line in coordinates of the plane.
    pub points: Vec<[f64; 2]>,
    /// Whether the last point joins the first, which is not repeated. The surface of a solid
    /// body gives closed lines, a sheet open ones.
    ///
    /// Where the triangles run counter-clockwise seen from outside, the inside of the body is to the
    /// left of the line: it runs counter-clockwise around a body and clockwise around a hole.
    pub closed: bool,
}

impl CutLine {
    /// The line through joined pieces. Two points alone go there and back, and close nothing.
    fn of(mut points: Vec<[f64; 2]>, closed: bool) -> Self {
        tidy(&mut points, closed);
        Self {
            closed: closed && points.len() > 2,
            points,
        }
    }
}

/// A plane in the frame of a mesh: how far a point of the mesh lies in front of it, in the scene.
/// [`cut_lines`] goes by it. What leaves triangles out before has to keep all that come within
/// [`ON_PLANE`].
#[derive(Debug, Clone, Copy)]
pub struct Level {
    /// What a millimetre along each axis of the mesh adds to the distance.
    pub across: V3,
    /// The distance of the origin of the mesh.
    height: f64,
}

impl Level {
    /// `plane` as the mesh that `placement` puts into the scene has it.
    #[must_use]
    pub fn new(placement: &Transform, plane: &Plane) -> Self {
        let n = plane.normal();
        Self {
            across: placement.axes().map(|axis| dot(n, axis)),
            height: dot(n, sub(placement.point([0.0; 3]), plane.origin())),
        }
    }

    /// How far a point of the mesh lies in front of the plane, negative behind it.
    #[must_use]
    pub fn distance(&self, p: V3) -> f64 {
        dot(self.across, p) + self.height
    }

    /// Whether a box of the mesh has a point within `reach` of the plane. One without an end does.
    #[must_use]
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

/// Where a corner is, by the bits of its coordinates. Meshes repeat a corner for each face.
type Corner = [u32; 3];

/// The lines in which `plane` cuts the mesh that `placement` puts into the scene. Three
/// `indices` make a triangle. `keep_going` is asked every 65 536 triangles. When it says no, the
/// answer is `None`.
///
/// A corner on the plane counts as in front of it. A face in the plane is thus not cut itself,
/// and its edge is a line only when the body lies behind the plane. Triangles with a corner that
/// is not a number are left out.
///
/// A position is the first three numbers of an entry, so vertices with a normal behind it can be
/// given as they are.
///
/// # Errors
/// [`FieldError::Length`] when `indices` do not come in threes, [`FieldError::Index`] when one
/// points past the positions.
pub fn cut_lines<const N: usize>(
    positions: &[[f32; N]],
    indices: &[u32],
    placement: &Transform,
    plane: &Plane,
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<Vec<CutLine>>, FieldError> {
    const { assert!(N >= 3, "a position has three coordinates") };
    let (triangles, rest) = indices.as_chunks::<3>();
    if !rest.is_empty() {
        return Err(FieldError::Length {
            expected: triangles.len() * 3,
            got: indices.len(),
        });
    }
    // In the frame of the mesh most corners need no transform.
    let level = Level::new(placement, plane);
    // A mirror turns the triangles round.
    let is_mirrored = placement.determinant() < 0.0;

    let mut keys: Vec<(Corner, Corner)> = Vec::new();
    let mut ends: Vec<[f64; 2]> = Vec::new();
    for batch in triangles.chunks(BATCH) {
        if !keep_going() {
            return Ok(None);
        }
        for triangle in batch {
            let mut corners = [[0.0; 3]; 3];
            for (corner, &i) in corners.iter_mut().zip(triangle) {
                let vertex = positions.get(i as usize).ok_or(FieldError::Index {
                    index: i as usize,
                    len: positions.len(),
                })?;
                *corner = [vertex[0], vertex[1], vertex[2]];
            }
            let far = corners.map(|p| level.distance(p.map(f64::from)));
            let front = far.map(|d| d >= -ON_PLANE);
            if front[0] == front[1] && front[1] == front[2] {
                continue;
            }
            if !far.iter().all(|d| d.is_finite()) {
                continue;
            }
            let mut piece = [((Corner::default(), Corner::default()), [0.0; 2]); 2];
            let crossed = (0..3).filter(|k| front[*k] != front[(k + 1) % 3]);
            for (end, k) in piece.iter_mut().zip(crossed) {
                let l = (k + 1) % 3;
                *end = crossing((corners[k], far[k]), (corners[l], far[l]), placement, plane);
            }
            // The inside is to the left of a piece that starts where the triangle goes behind the plane,
            // which it does first when its first corner is in front.
            if front[0] == is_mirrored {
                piece.swap(0, 1);
            }
            // Both ends on one edge: a triangle without an area.
            if piece[0].0 != piece[1].0 {
                keys.extend(piece.map(|(key, _)| key));
                ends.extend(piece.map(|(_, at)| at));
            }
        }
    }
    let mut mates = join_equal(&keys);
    join_near(&ends, JOIN, &mut mates);
    let lines = walk(&mates).into_iter().filter_map(|(line, closed)| {
        let mut points: Vec<[f64; 2]> = line.iter().map(|e| ends[*e]).collect();
        // An open line may have been followed from its far end.
        if line.first().is_some_and(|e| e % 2 == 1) {
            points.reverse();
        }
        let line = CutLine::of(points, closed);
        (line.points.len() > 1).then_some(line)
    });
    Ok(Some(lines.collect()))
}

/// Joins the open ones of `lines` where their ends meet, for a body whose surface comes in several
/// meshes. Closed lines stay as they are and come first.
#[must_use]
pub fn join_lines(lines: impl IntoIterator<Item = CutLine>) -> Vec<CutLine> {
    let (mut joined, open): (Vec<_>, Vec<_>) = lines.into_iter().partition(|l| l.closed);
    let ends: Vec<[f64; 2]> = (open.iter())
        .filter_map(|l| Some([*l.points.first()?, *l.points.last()?]))
        .flatten()
        .collect();
    if ends.len() != 2 * open.len() {
        // A line without a point has no end to join.
        joined.extend(open);
        return joined;
    }
    let mut mates = vec![None; ends.len()];
    join_near(&ends, JOIN, &mut mates);
    for (line, closed) in walk(&mates) {
        let mut points: Vec<[f64; 2]> = Vec::new();
        // An open line names its last end too, which belongs to the piece before.
        let pieces = line.len() - usize::from(!closed);
        for &end in line.iter().take(pieces) {
            let piece = &open[end / 2].points;
            if end % 2 == 0 {
                points.extend(piece);
            } else {
                points.extend(piece.iter().rev());
            }
        }
        joined.push(CutLine::of(points, closed));
    }
    joined
}

/// Where an edge meets the plane, and a key that is the same from both of its triangles. So is
/// the point, to the last bit.
fn crossing(
    a: ([f32; 3], f64),
    b: ([f32; 3], f64),
    placement: &Transform,
    plane: &Plane,
) -> ((Corner, Corner), [f64; 2]) {
    // Adding 0 makes one number of the two zeros.
    let key = |p: [f32; 3]| p.map(|v| (v + 0.0).to_bits());
    let (a, b) = if key(a.0) <= key(b.0) { (a, b) } else { (b, a) };
    let flat = |p: [f32; 3]| plane.project(placement.point(p.map(f64::from)));
    let at = if a.1.abs() <= ON_PLANE {
        flat(a.0)
    } else if b.1.abs() <= ON_PLANE {
        flat(b.0)
    } else {
        let t = a.1 / (a.1 - b.1);
        let (p, q) = (flat(a.0), flat(b.0));
        [0, 1].map(|k| p[k] + (q[k] - p[k]) * t)
    };
    ((key(a.0), key(b.0)), at)
}

/// An edge of a loop, from its lower to its upper end.
struct Edge {
    low: [f64; 2],
    high: [f64; 2],
}

impl Edge {
    fn at(&self, y: f64) -> f64 {
        #[cfg(test)]
        tests::ASKED.set(tests::ASKED.get() + 1);
        if y <= self.low[1] {
            self.low[0]
        } else if y >= self.high[1] {
            self.high[0]
        } else {
            let t = (y - self.low[1]) / (self.high[1] - self.low[1]);
            self.low[0] + (self.high[0] - self.low[0]) * t
        }
    }
}

/// No edge.
const NONE: usize = usize::MAX;

/// Two edges cross when one gets this far past the other, in millimetres. Heights this near to each
/// other are one.
const PAST: f64 = GRAIN / 1e3;

/// Where two neighbouring edges cross. The lowest comes first out of a heap.
struct Crossing {
    y: f64,
    left: usize,
    right: usize,
}

impl PartialEq for Crossing {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Crossing {}

impl PartialOrd for Crossing {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Crossing {
    fn cmp(&self, other: &Self) -> Ordering {
        let ends = |c: &Self| (c.left, c.right);
        (other.y.total_cmp(&self.y)).then_with(|| ends(other).cmp(&ends(self)))
    }
}

/// A level line that rises through the edges. It holds those it meets from left to right, and looks
/// only at the ones where something changes.
struct Sweep<'a> {
    edges: &'a [Edge],
    active: Vec<usize>,
    /// Where the last edge was found. The next one often lies just after it.
    last: usize,
    /// How many of `active` at the start and at the end are as they were when `areas` was made.
    same: [usize; 2],
    /// The left and the right edge of each filled area: `active` two by two.
    areas: Vec<(usize, usize)>,
    /// For the left edge of an area the height at which it starts.
    since: Vec<f64>,
    /// The right edge of an area by its left one, while two lists are compared.
    right_of: Vec<usize>,
    /// The right neighbour that an edge was last compared with.
    compared: Vec<usize>,
    crossings: BinaryHeap<Crossing>,
    faces: Vec<[[f64; 2]; 3]>,
}

impl<'a> Sweep<'a> {
    fn new(edges: &'a [Edge]) -> Self {
        Self {
            edges,
            active: Vec::new(),
            last: 0,
            same: [0; 2],
            areas: Vec::new(),
            since: vec![0.0; edges.len()],
            right_of: vec![NONE; edges.len()],
            compared: vec![NONE; edges.len()],
            crossings: BinaryHeap::new(),
            faces: Vec::new(),
        }
    }

    /// Notes that the edges of a range of `active` are about to change.
    fn touch(&mut self, range: Range<usize>) {
        let [start, end] = self.same;
        self.same = [
            start.min(range.start),
            end.min(self.active.len() - range.end),
        ];
    }

    fn place(&mut self, edge: usize) -> Option<usize> {
        let (before, after) = self.active.split_at(self.last.min(self.active.len()));
        let found = (after.iter().position(|e| *e == edge))
            .map(|i| before.len() + i)
            .or_else(|| before.iter().position(|e| *e == edge))?;
        self.last = found;
        Some(found)
    }

    fn remove(&mut self, edge: usize) {
        if let Some(i) = self.place(edge) {
            self.touch(i..i + 1);
            self.active.remove(i);
        }
    }

    /// Puts an edge where its lower end lies. Of edges through one point the one that runs farther to
    /// the left comes first.
    fn insert(&mut self, edge: usize) {
        let new = &self.edges[edge];
        let [x, y] = new.low;
        let i = self.active.partition_point(|e| {
            let old = &self.edges[*e];
            let there = old.at(y);
            let top = old.high[1].min(new.high[1]);
            there < x || there <= x && old.at(top) < new.at(top)
        });
        self.touch(i..i);
        self.active.insert(i, edge);
    }

    /// Finds where the edge at `i` crosses the next one above `y`.
    fn compare(&mut self, i: usize, y: f64) {
        let Some(&[left, right]) = self.active.get(i..).and_then(|rest| rest.first_chunk()) else {
            return;
        };
        if self.compared[left] == right {
            return;
        }
        self.compared[left] = right;
        let (a, b) = (&self.edges[left], &self.edges[right]);
        let top = a.high[1].min(b.high[1]);
        let after = a.at(top) - b.at(top);
        if after > PAST {
            let before = (b.at(y) - a.at(y)).max(0.0);
            let y = y + (top - y) * before / (before + after);
            self.crossings.push(Crossing { y, left, right });
        }
    }

    /// Exchanges all neighbours that cross up to `y`. Straight edges cross once, so it ends.
    fn cross(&mut self, y: f64) {
        while self.crossings.peek().is_some_and(|c| c.y <= y + PAST) {
            let Some(Crossing { left, right, .. }) = self.crossings.pop() else {
                return;
            };
            let place = (self.place(left)).filter(|i| self.active.get(i + 1) == Some(&right));
            let Some(i) = place else {
                // Something lies between them now. When it is gone they are compared again.
                if self.compared[left] == right {
                    self.compared[left] = NONE;
                }
                continue;
            };
            self.touch(i..i + 2);
            self.active.swap(i, i + 1);
            // The two do not cross a second time.
            self.compared[right] = left;
            if let Some(before) = i.checked_sub(1) {
                self.compare(before, y);
            }
            self.compare(i + 1, y);
        }
    }

    /// Compares the edges that have a new neighbour, and ends and starts the areas that changed.
    fn settle(&mut self, y: f64) {
        let [start, end] = self.same;
        if start + end > self.active.len() {
            return;
        }
        let mut checked = [usize::MAX; 2];
        // An exchange can reach past what was compared.
        while checked != self.same {
            checked = self.same;
            for i in self.same[0].saturating_sub(1)..self.active.len() - self.same[1] {
                self.compare(i, y);
            }
            self.cross(y);
        }
        let [start, end] = self.same;
        // Both numbers of edges are even, as loops are closed, so the areas at the end pair up as before.
        let changed = |count: usize| start / 2..(count - end).div_ceil(2);
        let old = changed(2 * self.areas.len());
        let new: Vec<(usize, usize)> = (self.active.as_chunks::<2>().0)[changed(self.active.len())]
            .iter()
            .map(|pair| (pair[0], pair[1]))
            .collect();
        for &(left, right) in &new {
            self.right_of[left] = right;
        }
        for &(left, right) in &self.areas[old.clone()] {
            if self.right_of[left] == right {
                // It goes on.
                self.right_of[left] = NONE;
            } else {
                let (a, b) = (&self.edges[left], &self.edges[right]);
                face(a, b, self.since[left], y, &mut self.faces);
            }
        }
        for &(left, _) in &new {
            if self.right_of[left] != NONE {
                self.since[left] = y;
                self.right_of[left] = NONE;
            }
        }
        self.areas.splice(old, new);
        self.same = [self.active.len(); 2];
    }
}

/// The faces inside the closed ones of `lines`, as triangles in coordinates of the plane that
/// turn counter-clockwise. What lies inside an even number of loops is a hole. Open lines bound
/// nothing and are left out. Give the lines of one body at a time: where two bodies overlap there
/// would be a hole. `keep_going` is asked for each height with a corner or a crossing. When it
/// says no, the answer is `None`.
#[must_use]
pub fn cut_faces(lines: &[CutLine], keep_going: &dyn Fn() -> bool) -> Option<Vec<[[f64; 2]; 3]>> {
    let mut edges = loop_edges(lines);
    edges.sort_by(|a, b| a.low[1].total_cmp(&b.low[1]));
    // Of those that end at one height from left to right, as they lie in the sweep.
    let ends = edges.iter().enumerate().map(|(i, e)| (e.high, i));
    let mut ending: Vec<([f64; 2], usize)> = ends.collect();
    ending.sort_by(|(a, _), (b, _)| a[1].total_cmp(&b[1]).then(a[0].total_cmp(&b[0])));

    let mut sweep = Sweep::new(&edges);
    let (mut entered, mut ended) = (0, 0);
    while let Some(([_, end], _)) = ending.get(ended) {
        let y = edges.get(entered).map_or(*end, |e| e.low[1].min(*end));
        while let Some(crossing) = sweep.crossings.peek().map(|c| c.y)
            && crossing < y - PAST
        {
            if !keep_going() {
                return None;
            }
            sweep.cross(crossing);
            sweep.settle(crossing);
        }
        if !keep_going() {
            return None;
        }
        while let Some((_, edge)) = ending.get(ended).filter(|(high, _)| high[1] <= y) {
            sweep.remove(*edge);
            ended += 1;
        }
        // The rest has to be in order before anything is put in between.
        sweep.cross(y);
        while edges.get(entered).is_some_and(|e| e.low[1] <= y) {
            sweep.insert(entered);
            entered += 1;
        }
        sweep.settle(y);
    }
    Some(sweep.faces)
}

/// The edges of the closed lines that are not level.
fn loop_edges(lines: &[CutLine]) -> Vec<Edge> {
    let mut edges = Vec::new();
    for line in lines.iter().filter(|l| l.closed) {
        if !line.points.iter().flatten().all(|v| v.is_finite()) {
            continue;
        }
        // Corners that differ in height by rounding alone would each need a pass of their own.
        let on_grain = |p: [f64; 2]| p.map(|v| (v / GRAIN).round() * GRAIN);
        let next = line.points.iter().cycle().skip(1);
        for (a, b) in line.points.iter().zip(next) {
            let (a, b) = (on_grain(*a), on_grain(*b));
            if a[1] < b[1] {
                edges.push(Edge { low: a, high: b });
            } else if b[1] < a[1] {
                edges.push(Edge { low: b, high: a });
            }
        }
    }
    edges
}

/// The area between two edges from one height to another.
fn face(left: &Edge, right: &Edge, low: f64, high: f64, out: &mut Vec<[[f64; 2]; 3]>) {
    let [a, b, c, d] =
        [(left, low), (right, low), (right, high), (left, high)].map(|(edge, y)| [edge.at(y), y]);
    if b[0] > a[0] {
        out.push([a, b, c]);
    }
    if c[0] > d[0] {
        out.push([a, c, d]);
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// How often the sweep asked where an edge is.
        pub(super) static ASKED: Cell<usize> = const { Cell::new(0) };
    }

    #[derive(Default)]
    struct Mesh {
        positions: Vec<[f32; 3]>,
        indices: Vec<u32>,
    }

    impl Mesh {
        /// A face with corners of its own, as meshes with flat shading have them.
        fn quad(&mut self, corners: [[f32; 3]; 4]) {
            let n = self.positions.len() as u32;
            self.positions.extend(corners);
            self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| n + i));
        }

        /// The walls and lids between two outlines, one inside the other when there are two.
        fn walls(&mut self, outline: &[[f32; 2]], low: f32, high: f32) {
            for (a, b) in outline.iter().zip(outline.iter().cycle().skip(1)) {
                self.quad([
                    [a[0], a[1], low],
                    [b[0], b[1], low],
                    [b[0], b[1], high],
                    [a[0], a[1], high],
                ]);
            }
        }

        fn ring(outer: [[f32; 2]; 4], inner: [[f32; 2]; 4], low: f32, high: f32) -> Self {
            let mut mesh = Self::default();
            mesh.walls(&outer, low, high);
            mesh.walls(&inner, low, high);
            for z in [low, high] {
                for k in 0..4 {
                    let l = (k + 1) % 4;
                    mesh.quad([outer[k], outer[l], inner[l], inner[k]].map(|p| [p[0], p[1], z]));
                }
            }
            mesh
        }

        fn cube(low: f32, high: f32) -> Self {
            let square = [[low, low], [high, low], [high, high], [low, high]];
            let mut mesh = Self::default();
            mesh.walls(&square, low, high);
            for z in [low, high] {
                mesh.quad(square.map(|p| [p[0], p[1], z]));
            }
            mesh
        }

        fn cut(&self, placement: &Transform, plane: &Plane) -> Vec<CutLine> {
            cut_lines(&self.positions, &self.indices, placement, plane, &|| true)
                .unwrap()
                .unwrap()
        }
    }

    fn plane(origin: V3, normal: V3) -> Plane {
        Plane::across(origin, normal).unwrap()
    }

    fn faces(lines: &[CutLine]) -> Vec<[[f64; 2]; 3]> {
        cut_faces(lines, &|| true).unwrap()
    }

    fn twice_area([a, b, c]: [[f64; 2]; 3]) -> f64 {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    }

    fn area(lines: &[CutLine]) -> f64 {
        let faces = faces(lines);
        assert!(faces.iter().all(|f| twice_area(*f) > 0.0));
        faces.iter().map(|f| twice_area(*f)).sum::<f64>() / 2.0
    }

    fn covers(faces: &[[[f64; 2]; 3]], p: [f64; 2]) -> bool {
        faces.iter().any(|&[a, b, c]| {
            [[a, b, p], [b, c, p], [c, a, p]]
                .iter()
                .all(|t| twice_area(*t) >= 0.0)
        })
    }

    #[test]
    fn a_cube_is_cut_in_a_square_and_a_hexagon() {
        let cube = Mesh::cube(0.0, 1.0);
        for normal in [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]] {
            let lines = cube.cut(&Transform::IDENTITY, &plane([0.4; 3], normal));
            assert_eq!(lines.len(), 1);
            assert!(lines[0].closed);
            assert!((area(&lines) - 1.0).abs() < 1e-5);
        }
        let slanted = plane([0.5; 3], [1.0; 3]);
        let lines = cube.cut(&Transform::IDENTITY, &slanted);
        assert_eq!(lines.len(), 1);
        assert!((area(&lines) - 0.75 * 3_f64.sqrt()).abs() < 1e-5);
        for p in &lines[0].points {
            let scene = slanted.point(*p);
            assert!((scene.iter().sum::<f64>() - 1.5).abs() < 1e-9);
        }
    }

    #[test]
    fn a_placed_body_is_cut_where_it_lies() {
        // Twice as large, a quarter turn about X, then moved.
        let place = Transform::new([
            2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, -2.0, 0.0, 0.0, 10.0, 5.0, 1.0, 1.0,
        ])
        .unwrap();
        let level = plane([0.0, 0.0, 2.0], [0.0, 0.0, 1.0]);
        let lines = Mesh::cube(0.0, 1.0).cut(&place, &level);
        assert!((area(&lines) - 4.0).abs() < 1e-5);
        let faces = faces(&lines);
        assert!(covers(&faces, level.project([11.0, 4.0, 2.0])));
        assert!(!covers(&faces, level.project([11.0, 6.0, 2.0])));
    }

    /// PV-FIELD-22.1
    #[test]
    fn the_inside_is_to_the_left_of_a_line() {
        // A tube with every triangle counter-clockwise seen from outside.
        let ring = |r: f32| [[-r, -r], [r, -r], [r, r], [-r, r]];
        let inner = ring(1.0).map(|[x, y]| [y, x]);
        let mut tube = Mesh::default();
        tube.walls(&ring(2.0), 0.0, 1.0);
        tube.walls(&inner, 0.0, 1.0);
        let area = |line: &CutLine| {
            let next = line.points.iter().cycle().skip(1);
            let pairs = line.points.iter().zip(next);
            pairs.map(|(p, q)| p[0] * q[1] - p[1] * q[0]).sum::<f64>() / 2.0
        };
        let mirror = Transform::new([
            -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ]);
        for place in [Transform::IDENTITY, mirror.unwrap()] {
            for normal in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [0.05, 0.1, 1.0]] {
                let level = plane([0.0, 0.0, 0.5], normal);
                let mut areas: Vec<f64> = tube.cut(&place, &level).iter().map(area).collect();
                areas.sort_by(f64::total_cmp);
                let up = level.normal()[2].abs();
                assert!((areas[0] * up + 4.0).abs() < 1e-5, "{normal:?}: {areas:?}");
                assert!((areas[1] * up - 16.0).abs() < 1e-5, "{normal:?}: {areas:?}");
            }
        }
        // The front of an upright wall faces -Y: what it encloses is behind it.
        let mut wall = Mesh::default();
        for x in [1.0, 0.0, 2.0] {
            wall.quad([
                [x, 0.0, 0.0],
                [x + 1.0, 0.0, 0.0],
                [x + 1.0, 0.0, 1.0],
                [x, 0.0, 1.0],
            ]);
        }
        let level = plane([0.0, 0.0, 0.3], [0.0, 0.0, 1.0]);
        let lines = wall.cut(&Transform::IDENTITY, &level);
        assert_eq!(lines.len(), 1);
        let (first, last) = (lines[0].points.first(), lines[0].points.last());
        assert_eq!(first.map(|p| p[0].round()), Some(0.0));
        assert_eq!(last.map(|p| p[0].round()), Some(3.0));
    }

    #[test]
    fn a_through_slot_stays_open_in_every_cut() {
        let outer = [[-5.0, -4.0], [5.0, -4.0], [5.0, 4.0], [-5.0, 4.0]];
        let slot = [[-2.0, -0.5], [2.0, -0.5], [2.0, 0.5], [-2.0, 0.5]];
        let lid = Mesh::ring(outer, slot, 0.0, 1.5);
        let level = plane([0.0, 0.0, 0.7], [0.0, 0.0, 1.0]);
        let ring = lid.cut(&Transform::IDENTITY, &level);
        assert_eq!(ring.len(), 2);
        assert!((area(&ring) - 76.0).abs() < 1e-4);
        assert!(!covers(&faces(&ring), [0.0, 0.0]));
        assert!(covers(&faces(&ring), [3.0, 0.0]));

        let upright = lid.cut(&Transform::IDENTITY, &plane([0.0; 3], [1.0, 0.0, 0.0]));
        assert_eq!(upright.len(), 2);
        assert!(upright.iter().all(|l| l.closed));
        assert!((area(&upright) - 7.0 * 1.5).abs() < 1e-4);

        let steep = plane([0.0, 0.0, 0.7], [0.2, 0.0, 1.0]);
        let slanted = lid.cut(&Transform::IDENTITY, &steep);
        // Within x of -4 and 3.5 the plane is inside the lid: 7.5 by 8, less the slot.
        let expected = (7.5 * 8.0 - 4.0) / steep.normal()[2];
        assert!((area(&slanted) - expected).abs() < 1e-4);
    }

    #[test]
    fn a_plane_on_a_face_cuts_only_the_body_behind_it() {
        let cube = Mesh::cube(0.0, 1.0);
        let top = plane([0.0, 0.0, 1.0], [0.0, 0.0, 1.0]);
        let bottom = plane([0.0; 3], [0.0, 0.0, 1.0]);
        for shift in [0.0, 1e-9, -1e-9] {
            let on = |p: &Plane| cube.cut(&Transform::IDENTITY, &p.moved(shift));
            assert!((area(&on(&top)) - 1.0).abs() < 1e-5);
            assert_eq!(on(&bottom).len(), 0);
            assert_eq!(on(&top.reversed()).len(), 0);
            assert!((area(&on(&bottom.reversed())) - 1.0).abs() < 1e-5);
        }
        // Through two edges, with corners on the plane.
        let diagonal = plane([0.0; 3], [1.0, -1.0, 0.0]);
        for plane in [diagonal, diagonal.reversed()] {
            let lines = cube.cut(&Transform::IDENTITY, &plane);
            assert!((area(&lines) - 2_f64.sqrt()).abs() < 1e-5);
        }
    }

    #[test]
    fn a_sheet_gives_a_line_and_no_face() {
        let mut sheet = Mesh::default();
        for k in 0..4_u8 {
            let x = f32::from(k);
            sheet.quad([
                [x, 0.0, 0.0],
                [x + 1.0, 0.0, 0.0],
                [x + 1.0, 2.0, 0.0],
                [x, 2.0, 0.0],
            ]);
        }
        let upright = plane([0.0, 0.5, 0.0], [0.0, -1.0, 0.0]);
        let lines = sheet.cut(&Transform::IDENTITY, &upright);
        assert_eq!(lines.len(), 1);
        assert!(!lines[0].closed);
        let long: f64 = lines[0]
            .points
            .windows(2)
            .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
            .sum();
        assert!((long - 4.0).abs() < 1e-9);
        assert_eq!(faces(&lines).len(), 0);
    }

    #[test]
    fn faces_divided_differently_along_an_edge_still_close() {
        let mut body = Mesh::default();
        // An upright square tube of which one wall is divided in a corner the others lack.
        body.quad([
            [0.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [3.0, 0.0, 1.0],
            [0.0, 0.0, 1.0],
        ]);
        body.quad([
            [3.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 1.0],
            [3.0, 1.0, 1.0],
        ]);
        body.quad([
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
        ]);
        body.quad([
            [3.0, 0.0, 0.0],
            [3.0, 1.0, 0.0],
            [3.0, 1.0, 0.7],
            [3.0, 0.0, 0.7],
        ]);
        let lines = body.cut(
            &Transform::IDENTITY,
            &plane([0.0, 0.0, 0.5], [0.1, 0.0, 1.0]),
        );
        assert_eq!(lines.len(), 1);
        assert!(lines[0].closed);
    }

    #[test]
    fn loops_that_cross_are_filled_by_parity() {
        let closed = |points: Vec<[f64; 2]>| CutLine {
            points,
            closed: true,
        };
        // A bow tie of two triangles of area 1.
        let bow = closed(vec![[0.0, 0.0], [2.0, 2.0], [2.0, 0.0], [0.0, 2.0]]);
        assert!((area(&[bow]) - 2.0).abs() < 1e-5);
        // A star of five points, whose middle has an even count.
        let star: Vec<_> = (0..5)
            .map(|k| {
                let (s, c) = (PI * (0.5 + 0.8 * f64::from(k))).sin_cos();
                [c, s]
            })
            .collect();
        let star = [closed(star)];
        assert!(!covers(&faces(&star), [0.0, 0.0]));
        assert!(covers(&faces(&star), [0.0, 0.7]));
        // Two squares over each other, turned by 45°.
        let r = 2_f64.sqrt();
        let square = closed(vec![[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]]);
        let turned = closed(vec![[-r, 0.0], [0.0, -r], [r, 0.0], [0.0, r]]);
        let octagon = 8.0 * (r - 1.0);
        let expected = 2.0 * (4.0 - octagon);
        assert!((area(&[square.clone(), turned]) - expected).abs() < 1e-5);
        assert_eq!(area(&[square.clone(), square]), 0.0);
        let bad = closed(vec![[0.0, 0.0], [f64::NAN, 1.0], [1.0, 1.0]]);
        assert_eq!(faces(&[bad]).len(), 0);
    }

    #[test]
    fn many_holes_need_few_triangles() {
        let circle = |x: f64, y: f64, r: f64| CutLine {
            points: (0..24)
                .map(|k| {
                    let (s, c) = (f64::from(k) * PI / 12.0 + x * 0.01 + y * 0.03).sin_cos();
                    [x + r * c, y + r * s]
                })
                .collect(),
            closed: true,
        };
        let mut lines = vec![CutLine {
            points: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 80.0], [0.0, 80.0]],
            closed: true,
        }];
        for i in 1..20 {
            for j in 1..16 {
                lines.push(circle(f64::from(i) * 5.0, f64::from(j) * 5.0, 1.0));
            }
        }
        let hole = 12.0 * (PI / 12.0).sin();
        assert!((area(&lines) - (8000.0 - 285.0 * hole)).abs() < 1e-2);
        let corners: usize = lines.iter().map(|l| l.points.len()).sum();
        assert!(faces(&lines).len() < 4 * corners);
    }

    /// Numbers from 0 to 1 that are the same in each run.
    fn dice(mut state: u64) -> impl FnMut() -> f64 {
        move || {
            state = (state.wrapping_mul(0x5851_f42d_4c95_7f2d)).wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 40) as f64 / (1_u64 << 24) as f64
        }
    }

    #[test]
    fn only_edges_beside_a_change_are_looked_at() {
        let mut random = dice(5);
        let mut lines = vec![CutLine {
            points: vec![[-3.0, -3.0], [195.0, -3.0], [195.0, 195.0], [-3.0, 195.0]],
            closed: true,
        }];
        for (i, j) in (0..64).flat_map(|i| (0..64).map(move |j| (i, j))) {
            let [x, y] = [i, j].map(|k| f64::from(k) * 3.0 + 1.5 + random() * 0.9);
            let corner = |k: i32| {
                let (s, c) = (f64::from(k) * PI / 12.0).sin_cos();
                [x + c, y + s]
            };
            lines.push(CutLine {
                points: (0..24).map(corner).collect(),
                closed: true,
            });
        }
        let corners: usize = lines.iter().map(|l| l.points.len()).sum();
        ASKED.set(0);
        let faces = faces(&lines);
        assert!(ASKED.get() < 20 * corners, "{} each", ASKED.get() / corners);
        let hole = 12.0 * (PI / 12.0).sin();
        let area = faces.iter().map(|f| twice_area(*f)).sum::<f64>() / 2.0;
        assert!((area - (198.0 * 198.0 - 4096.0 * hole)).abs() < 1e-1);
    }

    /// PV-FIELD-22.3
    #[test]
    fn any_loops_are_filled_where_a_ray_crosses_them_an_odd_number_of_times() {
        let mut random = dice(11);
        for round in 0..150 {
            // On a coarse grid many corners, edges and crossings fall together.
            let grain = [0.0, 1.0, 0.5][round % 3];
            let mut corner = |_| {
                [(); 2].map(|()| {
                    let v = random() * 8.0;
                    if grain > 0.0 {
                        (v / grain).round() * grain
                    } else {
                        v
                    }
                })
            };
            let lines: Vec<CutLine> = (0..=round % 4)
                .map(|k| CutLine {
                    points: (0..3 + (round + k) % 9).map(&mut corner).collect(),
                    closed: true,
                })
                .collect();
            let faces = faces(&lines);
            for _ in 0..200 {
                let p = [random() * 8.0, random() * 8.0];
                let edges = lines.iter().flat_map(|l| {
                    let next = l.points.iter().cycle().skip(1);
                    l.points.iter().zip(next).map(|(a, b)| (*a, *b))
                });
                let (mut inside, mut nearest) = (false, f64::INFINITY);
                for (a, b) in edges {
                    let along = [b[0] - a[0], b[1] - a[1]];
                    let to = [p[0] - a[0], p[1] - a[1]];
                    let square = along[0].powi(2) + along[1].powi(2);
                    let t = (to[0] * along[0] + to[1] * along[1]) / square.max(1e-300);
                    let t = t.clamp(0.0, 1.0);
                    let off = (to[0] - t * along[0]).hypot(to[1] - t * along[1]);
                    nearest = nearest.min(off);
                    if (a[1] > p[1]) != (b[1] > p[1]) {
                        inside ^= p[0] < a[0] + along[0] * to[1] / along[1];
                    }
                }
                if nearest > 1e-5 {
                    let times = faces.iter().filter(|f| covers(&[**f], p)).count();
                    // On the border of two triangles both have it.
                    assert_eq!(times > 0, inside, "{round}: {p:?} in {lines:?}");
                    assert!(times < 3);
                }
            }
        }
    }

    #[test]
    fn a_cut_stops_when_told_to_and_refuses_broken_meshes() {
        let cube = Mesh::cube(0.0, 1.0);
        let level = plane([0.5; 3], [0.0, 0.0, 1.0]);
        let run = |indices: &[u32], go: bool| {
            cut_lines(
                &cube.positions,
                indices,
                &Transform::IDENTITY,
                &level,
                &|| go,
            )
        };
        assert_eq!(run(&cube.indices, false), Ok(None));
        let lines = run(&cube.indices, true).unwrap().unwrap();
        assert_eq!(cut_faces(&lines, &|| false), None);
        assert_eq!(
            run(&cube.indices[..4], true),
            Err(FieldError::Length {
                expected: 3,
                got: 4
            })
        );
        assert_eq!(
            run(&[0, 1, 99], true),
            Err(FieldError::Index { index: 99, len: 24 })
        );
        let broken = [[f32::NAN, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 1.0, 0.0]];
        let got = cut_lines(&broken, &[0, 1, 2], &Transform::IDENTITY, &level, &|| true);
        assert_eq!(got, Ok(Some(vec![])));
    }

    #[test]
    fn a_body_in_several_meshes_has_the_faces_of_one() {
        // A tube with its walls in one mesh and its lids in another, as a board comes.
        let square = |r: f32| [[-r, -r], [r, -r], [r, r], [-r, r]];
        let whole = Mesh::ring(square(2.0), square(1.0), 0.0, 1.0);
        let (mut walls, mut lids) = (Mesh::default(), Mesh::default());
        walls.walls(&square(2.0), 0.0, 1.0);
        walls.walls(&square(1.0), 0.0, 1.0);
        for z in [0.0, 1.0] {
            for k in 0..4 {
                let l = (k + 1) % 4;
                let (outer, inner) = (square(2.0), square(1.0));
                let corners = [outer[k], outer[l], inner[l], inner[k]];
                lids.quad(corners.map(|p| [p[0], p[1], z]));
            }
        }
        let area = |lines: &[CutLine]| -> f64 {
            let faces = cut_faces(lines, &|| true).unwrap();
            let size = |[a, b, c]: [[f64; 2]; 3]| {
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
            };
            faces.into_iter().map(size).sum()
        };
        for normal in [[0.0, 1.0, 0.0], [0.3, 1.0, 0.0], [0.1, 0.2, 1.0]] {
            let plane = Plane::across([0.0, 0.2, 0.5], normal).unwrap();
            let cut = |m: &Mesh| {
                let place = Transform::IDENTITY;
                let lines = cut_lines(&m.positions, &m.indices, &place, &plane, &|| true);
                lines.unwrap().unwrap()
            };
            let parts = join_lines([cut(&walls), cut(&lids)].concat());
            assert!(parts.iter().all(|l| l.closed), "{normal:?}: {parts:?}");
            let expected = area(&cut(&whole));
            assert!(expected > 1.0);
            assert!((area(&parts) - expected).abs() < 1e-5, "{normal:?}");
        }
        let loose = CutLine {
            points: vec![[0.0, 0.0], [1.0, 0.0]],
            closed: false,
        };
        assert_eq!(join_lines([loose.clone()]), [loose]);
        assert_eq!(join_lines([]), []);
    }
}
