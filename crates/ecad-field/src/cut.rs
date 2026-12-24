//! Where a plane cuts a mesh, and the faces the cut leaves in a solid body.

use crate::chain::{join_equal, join_near, walk};
use crate::geometry::{V3, dot, sub};
use crate::{FieldError, Plane, Transform};

/// A corner this near to the plane, in millimetres, lies on it. It is what is lost of a place
/// 100 mm from the origin in an `f32`.
const ON_PLANE: f64 = 1e-5;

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
    pub closed: bool,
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
    // The plane in the frame of the mesh, so that most corners need no transform.
    let n = plane.normal();
    let moved = placement.point([0.0; 3]);
    let across: V3 =
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| dot(n, placement.direction(e)));
    let height = dot(n, sub(moved, plane.origin()));
    let distance = |p: [f32; 3]| dot(across, p.map(f64::from)) + height;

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
            let far = corners.map(distance);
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
        points.dedup();
        if closed && points.len() > 1 && points.first() == points.last() {
            points.pop();
        }
        (points.len() > 1).then_some(CutLine {
            closed: closed && points.len() > 2,
            points,
        })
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
        points.dedup();
        if closed && points.len() > 1 && points.first() == points.last() {
            points.pop();
        }
        joined.push(CutLine {
            closed: closed && points.len() > 2,
            points,
        });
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

/// The faces inside the closed ones of `lines`, as triangles in coordinates of the plane that
/// turn counter-clockwise. What lies inside an even number of loops is a hole. Open lines bound
/// nothing and are left out. Give the lines of one body at a time: where two bodies overlap there
/// would be a hole. `keep_going` is asked for each height with a corner or a crossing. When it
/// says no, the answer is `None`.
#[must_use]
pub fn cut_faces(lines: &[CutLine], keep_going: &dyn Fn() -> bool) -> Option<Vec<[[f64; 2]; 3]>> {
    let mut edges = loop_edges(lines);
    edges.sort_by(|a, b| a.low[1].total_cmp(&b.low[1]));
    let mut heights: Vec<f64> = edges.iter().flat_map(|e| [e.low[1], e.high[1]]).collect();
    heights.sort_by(f64::total_cmp);
    heights.dedup();

    let mut faces = Vec::new();
    // Open areas between a left and a right edge. They grow while the two stay neighbours, so
    // their number follows the corners and not the heights.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut right_of = vec![NONE; edges.len()];
    let mut since = vec![0.0; edges.len()];
    let mut active: Vec<(f64, f64, usize)> = Vec::new();
    let mut entering = 0;
    for band in heights.windows(2) {
        let (mut y, top) = (band[0], band[1]);
        active.retain(|(_, _, e)| edges[*e].high[1] > y);
        while edges.get(entering).is_some_and(|e| e.low[1] <= y) {
            active.push((0.0, 0.0, entering));
            entering += 1;
        }
        while y < top {
            if !keep_going() {
                return None;
            }
            for (low, high, e) in &mut active {
                (*low, *high) = (edges[*e].at(y), edges[*e].at(top));
            }
            active.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            // The first crossing is always one of neighbours.
            let crossing = active
                .windows(2)
                .filter(|w| w[0].1 - w[1].1 > GRAIN / 1e3)
                .map(|w| {
                    let (before, after) = (w[1].0 - w[0].0, w[0].1 - w[1].1);
                    y + (top - y) * before / (before + after)
                })
                .fold(top, f64::min);

            for &(left, _) in &open {
                right_of[left] = NONE;
            }
            let next: Vec<(usize, usize)> = active
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| (pair[0].2, pair[1].2))
                .collect();
            for &(left, right) in &next {
                right_of[left] = right;
            }
            let mut kept = Vec::new();
            for &(left, right) in &open {
                if right_of[left] == right {
                    kept.push((left, since[left]));
                } else {
                    face(&edges[left], &edges[right], since[left], y, &mut faces);
                }
            }
            for &(left, _) in &next {
                since[left] = y;
            }
            for (left, start) in kept {
                since[left] = start;
            }
            open = next;
            // Past the crossing by a little, so that rounding cannot find it again.
            y = crossing.max(y + GRAIN / 1e3).min(top);
        }
    }
    if let Some(&end) = heights.last() {
        for (left, right) in open {
            face(&edges[left], &edges[right], since[left], end, &mut faces);
        }
    }
    Some(faces)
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

    use super::*;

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
