//! A scene as the edges of their triangles.

use std::collections::{HashMap, HashSet};

/// Index pairs of the edges of `indices`' triangles. An edge that two triangles share by its
/// vertices is there once.
pub(super) fn edges(indices: &[u32]) -> Vec<u32> {
    let mut pairs: Vec<[u32; 2]> = Vec::with_capacity(indices.len());
    for &[a, b, c] in indices.as_chunks::<3>().0 {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            pairs.push([from.min(to), from.max(to)]);
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs.into_flattened()
}

/// Each edge of each triangle with the number of the triangle, those of one edge one after the other.
pub(crate) fn shared_edges(indices: &[u32]) -> Vec<([u32; 2], u32)> {
    let mut edges = Vec::with_capacity(indices.len());
    for (t, &[a, b, c]) in indices.as_chunks::<3>().0.iter().enumerate() {
        for (from, to) in [(a, b), (b, c), (c, a)] {
            edges.push(([from.min(to), from.max(to)], t as u32));
        }
    }
    edges.sort_unstable();
    edges
}

/// How far a wall leans at most from the axis of the board, as the height of its normal.
const UPRIGHT: f32 = 0.5;
/// The cosine of the turn from which on a corner of the outline has a line down the side: 30°.
const TURN: f32 = 0.866;

/// Index pairs of the edges of a plate that lies in the plane of X and Y: its outline above and below,
/// and lines down the sides where the outline turns. Holes and cut-outs are left out. `vertices` is `x y z nx
/// ny nz` for each.
pub(super) fn outline(vertices: &[f32], indices: &[u32]) -> Vec<u32> {
    let corners = vertices.as_chunks::<6>().0;
    let corner = |i: u32| corners.get(i as usize);
    let walls = indices.as_chunks::<3>().0.iter().filter(|triangle| {
        let mut normals = triangle.iter().map(|&i| corner(i).map(|c| c[5].abs()));
        normals.all(|z| z.is_some_and(|z| z < UPRIGHT))
    });
    let walls: Vec<u32> = walls.flatten().copied().collect();
    let heights = walls.iter().filter_map(|&i| corner(i)).map(|c| c[2]);
    let (low, high) = heights.fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), z| {
        (low.min(z), high.max(z))
    });
    let middle = f32::midpoint(low, high);
    let is_end = |z: f32| z <= low || z >= high;

    // Each wall has its own corners, so those at one place get one number.
    let mut places = HashMap::new();
    let mut place = |[x, y, ..]: [f32; 6]| {
        let next = places.len();
        // Adding zero makes one of the two zeros.
        *places
            .entry([x + 0.0, y + 0.0].map(f32::to_bits))
            .or_insert(next)
    };
    let (mut around, mut down) = (Vec::new(), Vec::new());
    for pair in edges(&walls).as_chunks::<2>().0 {
        let (Some(&a), Some(&b)) = (corner(pair[0]), corner(pair[1])) else {
            continue;
        };
        let ends = [place(a), place(b)];
        if ends[0] == ends[1] {
            down.push((*pair, ends[0]));
        } else if a[2].to_bits() == b[2].to_bits() && is_end(a[2]) {
            around.push((*pair, ends, [a, b]));
        }
    }

    // The walls that hang together are one contour. One inside another is a hole.
    let mut contours = Groups::new(places.len());
    for (_, [a, b], _) in &around {
        contours.join(*a, *b);
    }
    let mut boxes: HashMap<usize, [f32; 4]> = HashMap::new();
    for (_, [place, _], ends) in &around {
        let of = boxes.entry(contours.of(*place)).or_insert([
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ]);
        for [x, y, ..] in ends {
            *of = [of[0].min(*x), of[1].min(*y), of[2].max(*x), of[3].max(*y)];
        }
    }
    let is_inside = |[x0, y0, x1, y1]: [f32; 4], [ax, ay, bx, by]: [f32; 4]| {
        x0 > ax && y0 > ay && x1 < bx && y1 < by
    };
    let outer: HashSet<usize> = boxes
        .iter()
        .filter(|(_, b)| !boxes.values().any(|other| is_inside(**b, *other)))
        .map(|(contour, _)| *contour)
        .collect();

    // The directions in which the upper outline leaves each corner.
    let mut ways: HashMap<usize, Vec<[f32; 2]>> = HashMap::new();
    let mut out = Vec::new();
    for (pair, [from, to], [a, b]) in &around {
        if !outer.contains(&contours.of(*from)) {
            continue;
        }
        out.extend(pair);
        if a[2] > middle {
            let (x, y) = (b[0] - a[0], b[1] - a[1]);
            let length = x.hypot(y);
            let way = [x / length, y / length];
            ways.entry(*from).or_default().push(way);
            ways.entry(*to).or_default().push(way.map(|v| -v));
        }
    }
    let turns = |place: &usize| {
        let ways = ways.get(place).map_or(&[][..], Vec::as_slice);
        // Straight on, the two ways are opposite.
        ways.iter().enumerate().any(|(i, a)| {
            ways[i + 1..]
                .iter()
                .any(|b| a[0] * b[0] + a[1] * b[1] > -TURN)
        })
    };
    let mut seen = HashSet::new();
    for (pair, place) in down {
        if turns(&place) && seen.insert((place, pair.map(|i| corner(i).map(|c| c[2].to_bits())))) {
            out.extend(pair);
        }
    }
    out
}

/// Numbers that belong together, found by joining two at a time.
struct Groups(Vec<usize>);

impl Groups {
    fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    /// The number that stands for the group of `i`.
    fn of(&self, mut i: usize) -> usize {
        while let Some(&up) = self.0.get(i).filter(|up| **up != i) {
            i = up;
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.of(a), self.of(b));
        if let Some(up) = self.0.get_mut(a.max(b)) {
            *up = a.min(b);
        }
    }
}

/// The sRGB colour of the lines of a material: its own, moved half way to white, or to black on a
/// light background. Most bodies are black, and would not show on a dark one.
pub(super) fn ink([r, g, b, _]: [f32; 4], background: [f32; 3]) -> [f32; 3] {
    let [red, green, blue] = background;
    let light = 0.2126 * red + 0.7152 * green + 0.0722 * blue > 0.5;
    let toward = if light { 0.0 } else { 1.0 };
    [r, g, b].map(|v| f32::midpoint(v, toward))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_edge_is_drawn_once() {
        // A square of two triangles has four sides and a diagonal.
        assert_eq!(edges(&[0, 1, 2, 2, 3, 0]), [0, 1, 0, 2, 0, 3, 1, 2, 2, 3],);
        assert_eq!(edges(&[]), [0; 0]);
    }

    /// The walls and the upper face of a plate 2 thick, one contour after the other.
    fn plate(contours: &[&[[f32; 2]]]) -> (Vec<f32>, Vec<u32>) {
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        for contour in contours {
            for (i, a) in contour.iter().enumerate() {
                let b = contour[(i + 1) % contour.len()];
                let first = (vertices.len() / 6) as u32;
                for ([x, y], z) in [(*a, 1.0), (b, 1.0), (b, -1.0), (*a, -1.0)] {
                    vertices.extend([x, y, z, 1.0, 0.0, 0.0]);
                }
                indices.extend([0, 1, 2, 2, 3, 0].map(|k| first + k));
            }
            let first = (vertices.len() / 6) as u32;
            for [x, y] in &contour[..3] {
                vertices.extend([*x, *y, 1.0, 0.0, 0.0, 1.0]);
            }
            indices.extend([first, first + 1, first + 2]);
        }
        (vertices, indices)
    }

    /// PV-V3D-4.5
    #[test]
    fn a_board_is_the_edges_of_its_outline() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = square.map(|[x, y]| [4.0 + x / 10.0, 4.0 + y / 10.0]);
        let count = |contours: &[&[[f32; 2]]]| {
            let (vertices, indices) = plate(contours);
            let lines = outline(&vertices, &indices);
            for pair in lines.as_chunks::<2>().0 {
                let on_hole = pair.iter().any(|i| {
                    let x = vertices[*i as usize * 6];
                    (3.0..7.0).contains(&x) && contours.len() > 1
                });
                assert!(!on_hole, "{pair:?}");
            }
            lines.len() / 2
        };
        // A box has twelve edges, also when it has a hole.
        assert_eq!(count(&[&square]), 12);
        assert_eq!(count(&[&square, &hole]), 12);
        // A corner on a straight side adds to the outline, but has no line down the side.
        let split = [
            [0.0, 0.0],
            [5.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        assert_eq!(count(&[&split]), 14);
        // Two boards side by side.
        let beside = square.map(|[x, y]| [x + 20.0, y]);
        assert_eq!(count(&[&square, &beside]), 24);
        assert_eq!(outline(&[], &[]), [0; 0]);
    }

    #[test]
    fn lines_stand_out_from_the_background() {
        let sum = |c: [f32; 3]| c.iter().sum::<f32>();
        let (black, white) = ([0.05, 0.05, 0.05, 1.0], [0.95, 0.95, 0.95, 1.0]);
        for body in [black, white] {
            assert!(sum(ink(body, [0.1; 3])) > 1.5, "on a dark background");
            assert!(sum(ink(body, [0.95; 3])) < 1.5, "on a light background");
        }
    }
}
