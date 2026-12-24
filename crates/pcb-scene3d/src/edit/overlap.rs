//! Whether triangles pass through one another, and whether one body is inside another.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::math::{cross, dot, normalize, sub};
use crate::step::source::{Bounds, Vec3, bounds, distance};

pub(super) type Triangle = [Vec3; 3];

/// Pairs of triangles whose boxes are compared before giving up.
const MAX_PAIRS: usize = 50_000_000;

/// Points of a body that are tried for being inside another.
const SAMPLES: usize = 256;

fn box_of(t: &Triangle) -> Bounds {
    bounds(*t).unwrap_or_default()
}

fn meet(a: &Bounds, b: &Bounds) -> bool {
    (0..3).all(|k| a.0[k] <= b.1[k] && b.0[k] <= a.1[k])
}

/// A triangle, with what of it is on the outline of its face.
struct Piece<'a, T> {
    around: Bounds,
    tag: T,
    corners: &'a Triangle,
    /// Whether each side, from its corner to the next one, ends the face.
    sides: [bool; 3],
    /// Whether each corner lies on the outline.
    ends: [bool; 3],
}

/// Which place a corner is at, for corners that were written from one point.
fn place(p: Vec3) -> [i64; 3] {
    p.map(|v| (v * 1e6).round() as i64)
}

/// The triangles with the outlines of the faces, which their tags tell apart.
fn pieces<T: Copy + Eq + Hash>(triangles: &[(T, Triangle)]) -> Vec<Piece<'_, T>> {
    let key = |tag: T, t: &Triangle, k: usize| {
        let (a, b) = (place(t[k]), place(t[(k + 1) % 3]));
        (tag, a.min(b), a.max(b))
    };
    let mut count: HashMap<_, u32> = HashMap::new();
    for (tag, t) in triangles {
        for k in 0..3 {
            *count.entry(key(*tag, t, k)).or_default() += 1;
        }
    }
    let outline: HashSet<_> = count
        .iter()
        .filter(|(_, n)| **n == 1)
        .flat_map(|((tag, a, b), _)| [(*tag, *a), (*tag, *b)])
        .collect();
    triangles
        .iter()
        .map(|(tag, t)| Piece {
            around: box_of(t),
            tag: *tag,
            corners: t,
            sides: std::array::from_fn(|k| count[&key(*tag, t, k)] == 1),
            ends: std::array::from_fn(|k| outline.contains(&(*tag, place(t[k])))),
        })
        .collect()
}

/// The first pair that passes through each other by more than `depth`, of those that `asks` wants
/// to know about. The tag of a triangle names its face. `Err` when there are too many to compare.
pub(super) fn crossing<T: Copy + Eq + Hash>(
    triangles: &[(T, Triangle)],
    depth: f64,
    asks: impl Fn(T, T) -> bool,
) -> Result<Option<(T, T)>, ()> {
    let mut sorted = pieces(triangles);
    sorted.sort_by(|a, b| a.around.0[0].total_cmp(&b.around.0[0]));
    let mut pairs = 0usize;
    for (i, one) in sorted.iter().enumerate() {
        for other in &sorted[i + 1..] {
            if other.around.0[0] > one.around.1[0] {
                break;
            }
            pairs += 1;
            if pairs > MAX_PAIRS {
                return Err(());
            }
            if meet(&one.around, &other.around)
                && asks(one.tag, other.tag)
                && (pierces(one, other, depth) || pierces(other, one, depth))
            {
                return Ok(Some((one.tag, other.tag)));
            }
        }
    }
    Ok(None)
}

/// The first two faces that lie on each other back to back, closer than `near`, of those that `asks`
/// wants to know about: between them a body has no thickness. `Err` when there are too many to
/// compare.
pub(super) fn back_to_back<T: Copy + Eq>(
    triangles: &[(T, Triangle)],
    near: f64,
    asks: impl Fn(T, T) -> bool,
) -> Result<Option<(T, T)>, ()> {
    let mut sorted: Vec<(Bounds, T, &Triangle)> = triangles
        .iter()
        .map(|(tag, t)| (box_of(t), *tag, t))
        .collect();
    sorted.sort_by(|a, b| a.0.0[0].total_cmp(&b.0.0[0]));
    let normal = |t: &Triangle| normalize(cross(sub(t[1], t[0]), sub(t[2], t[0])));
    let mut pairs = 0usize;
    for (i, (around, tag, one)) in sorted.iter().enumerate() {
        for (beside, other_tag, other) in &sorted[i + 1..] {
            if beside.0[0] > around.1[0] + near {
                break;
            }
            pairs += 1;
            if pairs > MAX_PAIRS {
                return Err(());
            }
            let apart = (0..3)
                .any(|k| beside.0[k] > around.1[k] + near || around.0[k] > beside.1[k] + near);
            if apart || !asks(*tag, *other_tag) || dot(normal(one), normal(other)) > -0.999 {
                continue;
            }
            if covers_middle(one, other, near) || covers_middle(other, one, near) {
                return Ok(Some((*tag, *other_tag)));
            }
        }
    }
    Ok(None)
}

/// Whether the middle of `one` lies on `other`.
fn covers_middle(one: &Triangle, other: &Triangle, near: f64) -> bool {
    let p: Vec3 = std::array::from_fn(|k| (one[0][k] + one[1][k] + one[2][k]) / 3.0);
    let normal = normalize(cross(sub(other[1], other[0]), sub(other[2], other[0])));
    dot(sub(p, other[0]), normal).abs() <= near
        && (0..3).all(|j| {
            let (from, to) = (other[j], other[(j + 1) % 3]);
            dot(sub(p, from), normalize(cross(normal, sub(to, from)))) > -near
        })
}

/// Whether a side of `one` goes through the face of `other`, with more than `depth` on both sides
/// and to the outline of the face.
fn pierces<T>(one: &Piece<T>, other: &Piece<T>, depth: f64) -> bool {
    let [a, b, c] = *other.corners;
    let normal = normalize(cross(sub(b, a), sub(c, a)));
    let height = one.corners.map(|p| dot(sub(p, a), normal));
    (0..3).any(|k| {
        let (h, g) = (height[k], height[(k + 1) % 3]);
        if h.abs() <= depth || g.abs() <= depth || (h > 0.0) == (g > 0.0) {
            return false;
        }
        let (p, q) = (one.corners[k], one.corners[(k + 1) % 3]);
        let t = h / (h - g);
        let at: Vec3 = std::array::from_fn(|i| p[i] + t * (q[i] - p[i]));
        (0..3).all(|j| {
            let (from, to) = (other.corners[j], other.corners[(j + 1) % 3]);
            let inward = normalize(cross(normal, sub(to, from)));
            // A side between two triangles of one face belongs to both.
            let needed = if other.sides[j] { depth } else { -1e-9 };
            dot(sub(at, from), inward) > needed && (!other.ends[j] || distance(at, from) > depth)
        })
    })
}

/// Whether a part of `one` that is deeper than `depth` under its surface lies inside the closed body
/// `other`.
pub(super) fn is_partly_inside(one: &[Triangle], other: &[Triangle], depth: f64) -> bool {
    let Some(around) = bounds(other.iter().flatten().copied()) else {
        return false;
    };
    let area = |t: &Triangle| {
        let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
        dot(n, n)
    };
    let mut largest: Vec<&Triangle> = one.iter().collect();
    largest.sort_by(|a, b| area(b).total_cmp(&area(a)));
    largest.iter().take(SAMPLES).any(|t| {
        let [a, b, c] = **t;
        let normal = normalize(cross(sub(b, a), sub(c, a)));
        let p: Vec3 = std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0 - depth * normal[k]);
        (0..3).all(|k| (around.0[k]..=around.1[k]).contains(&p[k])) && turns(p, other) > 0.9
    })
}

/// How often a closed body goes around a point: 1 inside, 0 outside.
fn turns(p: Vec3, body: &[Triangle]) -> f64 {
    let angle: f64 = body
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|v| sub(v, p));
            let [x, y, z] = [a, b, c].map(|v| dot(v, v).sqrt());
            let volume = dot(a, cross(b, c));
            let below = x * y * z + dot(a, b) * z + dot(b, c) * x + dot(c, a) * y;
            2.0 * volume.atan2(below)
        })
        .sum();
    angle / (4.0 * std::f64::consts::PI)
}

/// Whether a triangle has a point in a box.
pub(super) fn reaches(t: &Triangle, (lo, hi): Bounds) -> bool {
    if !meet(&box_of(t), &(lo, hi)) {
        return false;
    }
    let mut cut: Vec<Vec3> = t.to_vec();
    for k in 0..3 {
        for (limit, sign) in [(lo[k], 1.0), (hi[k], -1.0)] {
            let height = |p: Vec3| (p[k] - limit) * sign;
            let mut next = Vec::new();
            for i in 0..cut.len() {
                let (p, q) = (cut[i], cut[(i + 1) % cut.len()]);
                let (h, g) = (height(p), height(q));
                if h >= 0.0 {
                    next.push(p);
                }
                if (h > 0.0 && g < 0.0) || (h < 0.0 && g > 0.0) {
                    let s = h / (h - g);
                    next.push(std::array::from_fn(|i| p[i] + s * (q[i] - p[i])));
                }
            }
            cut = next;
        }
    }
    !cut.is_empty()
}

/// Sides of triangles that have no partner: gaps between the faces as they are drawn.
pub(super) fn open_sides(triangles: impl Iterator<Item = Triangle>, near: f64) -> usize {
    let key = |p: Vec3| p.map(|v| (v / near).round() as i64);
    let mut sides = HashMap::new();
    for t in triangles {
        for k in 0..3 {
            let (p, q) = (t[k], t[(k + 1) % 3]);
            if distance(p, q) > near && key(p) != key(q) {
                let (a, b) = (key(p), key(q));
                let count: &mut i32 = sides.entry((a.min(b), a.max(b))).or_default();
                *count += if a < b { 1 } else { -1 };
            }
        }
    }
    sides.values().filter(|c| **c != 0).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(at: f64, size: f64) -> Vec<Triangle> {
        let corner = |i: usize| -> Vec3 {
            std::array::from_fn(|k| at + if i >> k & 1 == 1 { size } else { 0.0 })
        };
        [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ]
        .iter()
        .flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]])
        .map(|t| t.map(corner))
        .collect()
    }

    /// Tagged by body and face; a cube has two triangles for each.
    fn both(a: &[Triangle], b: &[Triangle]) -> Vec<((u8, usize), Triangle)> {
        let tag = |body, i: usize, t: &Triangle| ((body, i / 2), *t);
        let a = a.iter().enumerate().map(|(i, t)| tag(0, i, t));
        a.chain(b.iter().enumerate().map(|(i, t)| tag(1, i, t)))
            .collect()
    }

    /// PV-REPAIR-4.5
    #[test]
    fn bodies_that_touch_do_not_overlap_and_ones_that_share_room_do() {
        let one = cube(0.0, 2.0);
        assert_eq!(open_sides(one.iter().copied(), 1e-6), 0);
        assert!((turns([1.0, 1.5, 0.5], &one) - 1.0).abs() < 1e-9);
        assert!(turns([1.0, 1.5, 2.5], &one).abs() < 1e-9);
        let through = |other: &[Triangle]| crossing(&both(&one, other), 0.02, |a, b| a.0 != b.0);
        // Side by side, with a common face.
        let beside: Vec<Triangle> = one
            .iter()
            .map(|t| t.map(|[x, y, z]| [x + 2.0, y, z]))
            .collect();
        assert_eq!(through(&beside), Ok(None));
        assert!(!is_partly_inside(&beside, &one, 0.02) && !is_partly_inside(&one, &beside, 0.02));
        // One corner in the other; its side meets the face between the two triangles of it.
        assert!(through(&cube(1.3, 2.0)).is_ok_and(|c| c.is_some()));
        // Wholly inside, and the same body twice: no side goes through a triangle.
        let inside = cube(0.5, 0.5);
        assert_eq!(through(&inside), Ok(None));
        assert!(is_partly_inside(&inside, &one, 0.02));
        assert!(is_partly_inside(&one, &one, 0.02));
    }

    /// PV-REPAIR-2.3
    #[test]
    fn a_triangle_reaches_into_a_box_only_with_its_surface() {
        let t = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
        assert!(reaches(&t, ([1.0, 1.0, -1.0], [2.0, 2.0, 1.0])));
        // In the box around the triangle, but beyond its long side.
        assert!(!reaches(&t, ([8.0, 8.0, -1.0], [9.0, 9.0, 1.0])));
        assert!(!reaches(&t, ([1.0, 1.0, 0.5], [2.0, 2.0, 1.0])));
    }
}
