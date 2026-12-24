//! Where two bodies touch: over an area, along a line or at a point.

use std::collections::BTreeMap;

use crate::math::{Mat4, apply, cross, dot, sub};
use crate::nearest::Soup;

use super::geometry::{Geometry, bounds_of, is_within};
use super::{BodyId, Contact, ContactShape, Surface, SurfaceRef, V3};

/// Facets of two flat surfaces face each other when their planes are within this angle, radians
/// (half a degree). Two round surfaces add half the angle between their facets; a round one on a flat
/// one touches along a line.
const PARALLEL: f64 = 0.0088;
/// Something shorter than this many times the touching distance is a point, and a strip narrower
/// than the distance itself is a line: with bodies this close, the ends are not known better.
const POINT: f64 = 20.0;
/// Pieces of lines joined into whole ones. A contact with more is given in pieces.
const JOINED: usize = 4000;

pub(super) fn add(a: V3, b: V3) -> V3 {
    std::array::from_fn(|i| a[i] + b[i])
}

pub(super) fn scaled(a: V3, k: f64) -> V3 {
    a.map(|v| v * k)
}

pub(super) fn length(v: V3) -> f64 {
    dot(v, v).sqrt()
}

pub(super) fn between(a: V3, b: V3, t: f64) -> V3 {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// A direction turned by a rigid matrix.
fn turned(m: &Mat4, v: V3) -> V3 {
    std::array::from_fn(|i| m[i] * v[0] + m[4 + i] * v[1] + m[8 + i] * v[2])
}

/// A body at its place.
#[derive(Clone, Copy)]
pub(super) struct Placed<'a> {
    pub id: BodyId,
    pub revision: u64,
    pub geometry: &'a Geometry,
    pub pose: &'a Mat4,
    pub inverse: &'a Mat4,
}

impl Placed<'_> {
    /// Names the surface that a triangle belongs to.
    pub fn surface(&self, triangle: usize) -> SurfaceRef {
        SurfaceRef {
            body: self.id,
            revision: self.revision,
            surface: (self.geometry.surface_of(triangle)).unwrap_or(Surface::Inferred(0)),
            triangle,
        }
    }

    pub fn triangle(&self, t: usize) -> [V3; 3] {
        let corners = self.geometry.triangle(t).unwrap_or_default();
        corners.map(|p| apply(self.pose, p))
    }

    pub fn normal(&self, t: usize) -> V3 {
        turned(self.pose, self.geometry.normal(t))
    }

    pub fn contains(&self, p: V3) -> bool {
        self.geometry.contains(apply(self.inverse, p))
    }

    pub fn clearance(&self, p: V3) -> f64 {
        self.geometry.clearance(apply(self.inverse, p))
    }
}

/// Keeps the part of a convex polygon where `side` is not negative.
fn clip(polygon: &[V3], side: impl Fn(V3) -> f64) -> Vec<V3> {
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    for (i, &p) in polygon.iter().enumerate() {
        let q = polygon[(i + 1) % polygon.len()];
        let (at_p, at_q) = (side(p), side(q));
        if at_p >= 0.0 {
            kept.push(p);
        }
        if (at_p > 0.0 && at_q < 0.0) || (at_p < 0.0 && at_q > 0.0) {
            kept.push(between(p, q, at_p / (at_p - at_q)));
        }
    }
    kept
}

/// Area of a flat polygon.
pub(super) fn area(polygon: &[V3]) -> f64 {
    let Some((&first, rest)) = polygon.split_first() else {
        return 0.0;
    };
    let sum = rest.windows(2).fold([0.0; 3], |sum, pair| {
        add(sum, cross(sub(pair[0], first), sub(pair[1], first)))
    });
    length(sum) / 2.0
}

/// How two facets lie to each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Facing {
    /// Face to face.
    Opposed,
    /// Back to face: flush, or one body within the other.
    Same,
    /// At an angle.
    Across,
}

pub(super) fn facing(a: Placed<'_>, s: usize, b: Placed<'_>, t: usize) -> Facing {
    let (n, m) = (a.normal(s), b.normal(t));
    let (bend_a, bend_b) = (a.geometry.bend_of(s), b.geometry.bend_of(t));
    let bends = if bend_a > 0.0 && bend_b > 0.0 {
        f64::midpoint(bend_a, bend_b)
    } else {
        0.0
    };
    let turn = dot(n, m);
    if length(cross(n, m)) > (PARALLEL + bends).min(1.0).sin() || turn == 0.0 {
        Facing::Across
    } else if turn < 0.0 {
        Facing::Opposed
    } else {
        Facing::Same
    }
}

/// The part of triangle `s` that lies within `reach` of triangle `t`, seen along the normal of `t`.
pub(super) fn shared(a: Placed<'_>, s: usize, b: Placed<'_>, t: usize, reach: f64) -> Vec<V3> {
    let (other, n) = (b.triangle(t), b.normal(t));
    let mut polygon = a.triangle(s).to_vec();
    let middle = scaled(
        other.iter().fold([0.0; 3], |sum, p| add(sum, *p)),
        1.0 / 3.0,
    );
    for i in 0..3 {
        let (from, to) = (other[i], other[(i + 1) % 3]);
        let across = cross(n, sub(to, from));
        // The normal may not follow the winding.
        let sign = dot(across, sub(middle, from)).signum();
        polygon = clip(&polygon, |p| sign * dot(across, sub(p, from)));
    }
    polygon = clip(&polygon, |p| reach - dot(n, sub(p, other[0])));
    clip(&polygon, |p| reach + dot(n, sub(p, other[0])))
}

/// The part of a line from `p` to `q` within `reach` of a triangle.
fn along(p: V3, q: V3, corners: [V3; 3], n: V3, reach: f64) -> Option<[V3; 2]> {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    let mut keep = |at_p: f64, at_q: f64| {
        if at_p < 0.0 && at_q < 0.0 {
            to = -1.0;
        } else if at_p < 0.0 {
            from = from.max(at_p / (at_p - at_q));
        } else if at_q < 0.0 {
            to = to.min(at_p / (at_p - at_q));
        }
    };
    let height = |v: V3| dot(n, sub(v, corners[0]));
    keep(reach - height(p), reach - height(q));
    keep(reach + height(p), reach + height(q));
    let middle = scaled(
        corners.iter().fold([0.0; 3], |sum, c| add(sum, *c)),
        1.0 / 3.0,
    );
    for i in 0..3 {
        let edge = sub(corners[(i + 1) % 3], corners[i]);
        let across = cross(n, edge);
        let size = length(across);
        if size == 0.0 {
            return None;
        }
        let across = scaled(across, dot(across, sub(middle, corners[i])).signum() / size);
        let inside = |v: V3| dot(across, sub(v, corners[i])) + reach;
        keep(inside(p), inside(q));
        // Two sides moved out by `reach` meet far beyond a sharp corner.
        let back = sub(corners[(i + 2) % 3], corners[i]);
        let out = add(
            scaled(edge, 1.0 / length(edge)),
            scaled(back, 1.0 / length(back)),
        );
        let size = length(out);
        let before = |v: V3| dot(out, sub(v, corners[i])) + reach * size;
        keep(before(p), before(q));
    }
    (from <= to).then(|| [between(p, q, from), between(p, q, to)])
}

/// Triangles of two bodies that lie within `reach` of each other.
pub(super) struct Near {
    pub a: usize,
    pub b: usize,
    /// How close counts for these two, millimetres.
    pub reach: f64,
}

/// A line under way: where it starts, its direction and the parts of it in contact.
struct Line {
    at: V3,
    dir: V3,
    parts: Vec<(f64, f64)>,
    triangles: (usize, usize),
}

/// A straight way in contact with the triangles that touch there.
type Piece = ([V3; 2], (usize, usize));

/// Joins pieces that lie on one line. Triangles share edges, so most pieces come more than once.
/// Pieces beside a longer one by no more than `least` are part of it, such as the ends of the seams
/// of a rod that lies on a plane. Pieces shorter than that and on no line are left in the second list.
fn join_lines(mut pieces: Vec<Piece>, least: f64) -> (Vec<Line>, Vec<Piece>) {
    let size = |[p, q]: &[V3; 2]| length(sub(*q, *p));
    pieces.sort_by(|a, b| size(&b.0).total_cmp(&size(&a.0)));
    pieces.truncate(JOINED);
    let (mut lines, mut short): (Vec<Line>, _) = (Vec::new(), Vec::new());
    for ([p, q], triangles) in pieces {
        let on = |line: &Line, v: V3| {
            let from = sub(v, line.at);
            let t = dot(from, line.dir);
            (length(sub(from, scaled(line.dir, t))) <= least).then_some(t)
        };
        let known = lines
            .iter_mut()
            .find_map(|line| Some((on(line, p)?, on(line, q)?, line)));
        if let Some((s, t, line)) = known {
            line.parts.push((s.min(t), s.max(t)));
        } else if length(sub(q, p)) < least {
            short.push(([p, q], triangles));
        } else {
            let l = length(sub(q, p));
            lines.push(Line {
                at: p,
                dir: scaled(sub(q, p), 1.0 / l),
                parts: vec![(0.0, l)],
                triangles,
            });
        }
    }
    for line in &mut lines {
        line.parts.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut whole: Vec<(f64, f64)> = Vec::new();
        for &(from, to) in &line.parts {
            match whole.last_mut() {
                Some(last) if from <= last.1 + least => last.1 = last.1.max(to),
                _ => whole.push((from, to)),
            }
        }
        line.parts = whole;
    }
    (lines, short)
}

/// The contacts of two bodies, those over an area first. `near` are their triangles that may touch
/// and `witness` a place where they do.
pub(super) fn contacts(
    a: Placed<'_>,
    b: Placed<'_>,
    near: &[Near],
    witness: (V3, usize, usize),
    has_sides: bool,
) -> Vec<Contact> {
    let reach = near.iter().map(|n| n.reach).fold(0.0, f64::max);
    let mut patches = BTreeMap::new();
    for pair in near {
        let facing = facing(a, pair.a, b, pair.b);
        // Without an inside a sheet has no side that faces the other.
        if facing == Facing::Across || (facing == Facing::Same && has_sides) {
            continue;
        }
        let polygon = shared(a, pair.a, b, pair.b, pair.reach);
        let size = area(&polygon);
        if size <= 0.0 {
            continue;
        }
        let key = (a.geometry.surface_of(pair.a), b.geometry.surface_of(pair.b));
        let (_, polygons, total) = patches
            .entry(key)
            .or_insert_with(|| ((pair.a, pair.b), Vec::new(), 0.0));
        polygons.push(polygon);
        *total += size;
    }
    let mut found = Vec::new();
    for (triangles, polygons, area) in patches.into_values() {
        let (low, high) = bounds_of(polygons.iter().flatten().copied());
        // Faces that only share an edge overlap by the rounding of their corners.
        if area > reach * length(sub(high, low)) {
            found.push(Contact::new(
                a,
                b,
                triangles,
                ContactShape::Face { area, polygons },
            ));
        }
    }

    // A line or a point at the border of an area is part of it.
    let areas = found.iter().flat_map(|c| match &c.shape {
        ContactShape::Face { polygons, .. } => polygons.as_slice(),
        _ => &[],
    });
    let fans = areas.flat_map(|p| {
        let first = p.first().copied().unwrap_or_default();
        p.windows(2)
            .skip(1)
            .map(move |pair| [first, pair[0], pair[1]])
    });
    let covered = Soup::new(fans);
    let least = POINT * reach;
    let is_covered = |p: V3| is_within(&covered, p, least / 2.0);

    let mut pieces = Vec::new();
    for pair in near {
        let (s, t) = (a.triangle(pair.a), b.triangle(pair.b));
        let (n, m) = (a.normal(pair.a), b.normal(pair.b));
        for i in 0..3 {
            let of_a = along(s[i], s[(i + 1) % 3], t, m, pair.reach);
            let of_b = along(t[i], t[(i + 1) % 3], s, n, pair.reach);
            for [p, q] in [of_a, of_b].into_iter().flatten() {
                if !(is_covered(p) && is_covered(q) && is_covered(between(p, q, 0.5))) {
                    pieces.push(([p, q], (pair.a, pair.b)));
                }
            }
        }
    }
    let mut spots: Vec<[V3; 2]> = Vec::new();
    let (lines, short) = join_lines(pieces, least);
    for line in lines {
        let parts = line.parts.iter();
        let segments: Vec<[V3; 2]> = parts
            .map(|&(from, to)| [from, to].map(|t| add(line.at, scaled(line.dir, t))))
            .collect();
        let length = line.parts.iter().map(|(from, to)| to - from).sum();
        spots.extend(&segments);
        let shape = ContactShape::Line { length, segments };
        found.push(Contact::new(a, b, line.triangles, shape));
    }
    let middles = short
        .into_iter()
        .map(|([p, q], triangles)| (between(p, q, 0.5), triangles));
    for (p, triangles) in std::iter::once((witness.0, (witness.1, witness.2))).chain(middles) {
        let on_line = spots.iter().any(|&[from, to]| {
            let way = sub(to, from);
            let l = dot(way, way);
            let t = if l > 0.0 {
                (dot(sub(p, from), way) / l).clamp(0.0, 1.0)
            } else {
                0.0
            };
            length(sub(p, between(from, to, t))) <= least
        });
        if !on_line && !is_covered(p) {
            spots.push([p, p]);
            found.push(Contact::new(a, b, triangles, ContactShape::Point { at: p }));
        }
    }
    found
}
