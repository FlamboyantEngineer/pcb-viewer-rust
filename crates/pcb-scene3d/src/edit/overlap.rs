//! Whether triangles pass through one another, and whether one body is inside another.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;

use crate::math::{Mat4, apply, cross, dot, mul, normalize, rigid_inverse, sub};
use crate::nearest::Soup;
use crate::step::source::{Bounds, Vec3, bounds, distance};

pub(super) type Triangle = [Vec3; 3];

/// Points of a body that are tried for being inside another.
const SAMPLES: usize = 256;

fn box_of(t: &Triangle) -> Bounds {
    bounds(*t).unwrap_or_default()
}

fn meet(a: &Bounds, b: &Bounds) -> bool {
    (0..3).all(|k| a.0[k] <= b.1[k] && b.0[k] <= a.1[k])
}

/// A triangle, with what of it is on the outline of its face.
#[derive(Debug, Clone, Copy)]
struct Piece {
    face: u64,
    corners: Triangle,
    /// Whether each side, from its corner to the next one, ends the face.
    sides: [bool; 3],
    /// Whether each corner lies on the outline.
    ends: [bool; 3],
}

/// Which place a corner is at, for corners that were written from one point.
fn place(p: Vec3) -> [i64; 3] {
    p.map(|v| (v * 1e6).round() as i64)
}

/// A body as it is drawn, in its own coordinates, ready to be compared with others.
#[derive(Debug)]
pub(super) struct Skin {
    pieces: Vec<Piece>,
    soup: Soup,
    /// The places of its largest triangles.
    largest: Vec<usize>,
}

impl Skin {
    /// The triangles, each with its face.
    pub(super) fn new(triangles: &[(u64, Triangle)]) -> Self {
        let key = |face: u64, t: &Triangle, k: usize| {
            let (a, b) = (place(t[k]), place(t[(k + 1) % 3]));
            (face, a.min(b), a.max(b))
        };
        let mut count: HashMap<_, u32> = HashMap::new();
        for (face, t) in triangles {
            for k in 0..3 {
                *count.entry(key(*face, t, k)).or_default() += 1;
            }
        }
        let outline: HashSet<_> = count
            .iter()
            .filter(|(_, n)| **n == 1)
            .flat_map(|((face, a, b), _)| [(*face, *a), (*face, *b)])
            .collect();
        let pieces = triangles.iter().map(|(face, t)| Piece {
            face: *face,
            corners: *t,
            sides: std::array::from_fn(|k| count[&key(*face, t, k)] == 1),
            ends: std::array::from_fn(|k| outline.contains(&(*face, place(t[k])))),
        });
        let area = |i: &usize| {
            let t = triangles[*i].1;
            let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
            dot(n, n)
        };
        let mut largest: Vec<usize> = (0..triangles.len()).collect();
        largest.sort_by(|a, b| area(b).total_cmp(&area(a)));
        largest.truncate(SAMPLES);
        Self {
            pieces: pieces.collect(),
            soup: Soup::new(triangles.iter().map(|(_, t)| *t)),
            largest,
        }
    }

    /// The first piece whose box meets one, of those that `is_wanted` says yes to.
    fn find(&self, around: &Bounds, is_wanted: impl Fn(&Piece) -> bool) -> Option<&Piece> {
        let found = self.soup.search(
            |b| meet(b, around),
            |t, i| match self.pieces.get(i) {
                Some(piece) if meet(&box_of(t), around) && is_wanted(piece) => {
                    ControlFlow::Break(piece)
                }
                _ => ControlFlow::Continue(()),
            },
        );
        found.break_value()
    }

    fn of_faces<'a>(&'a self, faces: &'a BTreeSet<u64>) -> impl Iterator<Item = &'a Piece> {
        self.pieces.iter().filter(|p| faces.contains(&p.face))
    }

    /// Two faces that pass through each other by more than `depth`, the first of them one of
    /// `faces`.
    pub(super) fn crossing(&self, faces: &BTreeSet<u64>, depth: f64) -> Option<(u64, u64)> {
        self.of_faces(faces).find_map(|one| {
            let other = self.find(&box_of(&one.corners), |other| {
                one.face != other.face && cross_each_other(one, other, depth)
            })?;
            Some((one.face, other.face))
        })
    }

    /// Two faces that lie on each other back to back, closer than `near`, the first of them one of
    /// `faces`: between them a body has no thickness.
    pub(super) fn back_to_back(&self, faces: &BTreeSet<u64>, near: f64) -> Option<(u64, u64)> {
        let normal = |t: &Triangle| normalize(cross(sub(t[1], t[0]), sub(t[2], t[0])));
        self.of_faces(faces).find_map(|one| {
            let (lo, hi) = box_of(&one.corners);
            let around = (lo.map(|v| v - near), hi.map(|v| v + near));
            let up = normal(&one.corners);
            let other = self.find(&around, |other| {
                let (a, b) = (&one.corners, &other.corners);
                one.face != other.face
                    && dot(up, normal(b)) <= -0.999
                    && (covers_middle(a, b, near) || covers_middle(b, a, near))
            })?;
            Some((one.face, other.face))
        })
    }

    /// Whether this body, placed by `at`, shares more than `depth` of room with another one. A body
    /// that is not closed has no inside to share.
    pub(super) fn shares_room(
        &self,
        at: &Mat4,
        is_closed: bool,
        (other, there, other_closed): (&Self, &Mat4, bool),
        depth: f64,
    ) -> bool {
        // Each piece of the smaller one is looked up in the tree of the larger.
        let (small, large, by) = if self.pieces.len() <= other.pieces.len() {
            (self, other, mul(&rigid_inverse(there), at))
        } else {
            (other, self, mul(&rigid_inverse(at), there))
        };
        let crosses = small.pieces.iter().any(|piece| {
            let moved = Piece {
                corners: piece.corners.map(|p| apply(&by, p)),
                ..*piece
            };
            let is_through = |other: &Piece| cross_each_other(&moved, other, depth);
            large.find(&box_of(&moved.corners), is_through).is_some()
        });
        crosses
            || (other_closed && self.is_partly_inside(at, other, there, depth))
            || (is_closed && other.is_partly_inside(there, self, at, depth))
    }

    /// Whether a part of this body that is deeper than `depth` under its surface lies inside the
    /// closed body `other`.
    fn is_partly_inside(&self, at: &Mat4, other: &Self, there: &Mat4, depth: f64) -> bool {
        let Some(around) = other.soup.bounds() else {
            return false;
        };
        let by = mul(&rigid_inverse(there), at);
        self.largest.iter().any(|i| {
            let [a, b, c] = self.pieces[*i].corners;
            let normal = normalize(cross(sub(b, a), sub(c, a)));
            let p = std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0 - depth * normal[k]);
            let p = apply(&by, p);
            (0..3).all(|k| (around.0[k]..=around.1[k]).contains(&p[k])) && other.turns(p) > 0.9
        })
    }

    /// How often a closed body goes around a point: 1 inside, 0 outside.
    fn turns(&self, p: Vec3) -> f64 {
        let angles = self.pieces.iter().map(|piece| {
            let [a, b, c] = piece.corners.map(|v| sub(v, p));
            let [x, y, z] = [a, b, c].map(|v| dot(v, v).sqrt());
            let volume = dot(a, cross(b, c));
            let below = x * y * z + dot(a, b) * z + dot(b, c) * x + dot(c, a) * y;
            2.0 * volume.atan2(below)
        });
        angles.sum::<f64>() / (4.0 * std::f64::consts::PI)
    }
}

fn cross_each_other(one: &Piece, other: &Piece, depth: f64) -> bool {
    pierces(one, other, depth) || pierces(other, one, depth)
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
fn pierces(one: &Piece, other: &Piece, depth: f64) -> bool {
    let [a, b, c] = other.corners;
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
    use crate::math::{IDENTITY, translate};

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

    /// A cube has two triangles for each face.
    fn skin(triangles: &[Triangle]) -> Skin {
        let faces = triangles.iter().enumerate();
        Skin::new(&faces.map(|(i, t)| (i as u64 / 2, *t)).collect::<Vec<_>>())
    }

    /// PV-REPAIR-4.5
    #[test]
    fn bodies_that_touch_do_not_overlap_and_ones_that_share_room_do() {
        let cube_skin = |at, size| skin(&cube(at, size));
        let one = cube_skin(0.0, 2.0);
        assert_eq!(open_sides(cube(0.0, 2.0).into_iter(), 1e-6), 0);
        assert!((one.turns([1.0, 1.5, 0.5]) - 1.0).abs() < 1e-9);
        assert!(one.turns([1.0, 1.5, 2.5]).abs() < 1e-9);
        let shares = |other: &Skin, there: &Mat4| {
            let answers = [
                one.shares_room(&IDENTITY, true, (other, there, true), 0.02),
                other.shares_room(there, true, (&one, &IDENTITY, true), 0.02),
            ];
            assert_eq!(answers[0], answers[1]);
            answers[0]
        };
        // Side by side, with a common face.
        assert!(!shares(&one, &translate(2.0, 0.0, 0.0)));
        assert!(!shares(&one, &translate(1.99, 0.0, 0.0)));
        // One corner in the other; its side meets the face between the two triangles of it.
        assert!(shares(&cube_skin(1.3, 2.0), &IDENTITY));
        assert!(shares(&one, &translate(1.3, 1.3, 1.3)));
        // Wholly inside, and the same body twice: no side goes through a triangle.
        assert!(shares(&cube_skin(0.5, 0.5), &IDENTITY));
        assert!(shares(&one, &IDENTITY));
        // An open one has no inside.
        let within = cube_skin(0.5, 0.5);
        let is_shared = one.shares_room(&IDENTITY, false, (&within, &IDENTITY, false), 0.02);
        assert!(!is_shared);
    }

    /// PV-REPAIR-4.4: no body has too many triangles to look at.
    #[test]
    fn a_body_of_many_triangles_is_compared_with_itself() {
        // Two long strips, one of which lies on, under or through the other. All of their triangles
        // reach over the same range of x.
        let sheet = |z: fn(f64) -> f64, face: u64, up: bool| {
            (0..6000).flat_map(move |i| {
                let at = |x: f64, y: i32| [x, f64::from(y), z(f64::from(y))];
                let [a, b, c, d] = [at(0.0, i), at(1.0, i), at(1.0, i + 1), at(0.0, i + 1)];
                let two = [[a, b, c], [a, c, d]];
                two.map(|[a, b, c]| (face, if up { [a, b, c] } else { [a, c, b] }))
            })
        };
        let flat = || sheet(|_| 0.0, 1, true);
        let with =
            |other: Vec<(u64, Triangle)>| Skin::new(&flat().chain(other).collect::<Vec<_>>());
        let new = BTreeSet::from([2]);
        let apart = with(sheet(|_| -1.0, 2, false).collect());
        assert_eq!(apart.crossing(&new, 0.02), None);
        assert_eq!(apart.back_to_back(&new, 1e-4), None);
        let on = with(sheet(|_| 0.0, 2, false).collect());
        assert_eq!(on.crossing(&new, 0.02), None);
        assert_eq!(on.back_to_back(&new, 1e-4), Some((2, 1)));
        let through = with(sheet(|y| y - 100.5, 2, false).collect());
        assert_eq!(through.crossing(&new, 0.02), Some((2, 1)));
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
