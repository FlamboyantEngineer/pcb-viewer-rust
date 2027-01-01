//! What a filled polygon covers: one rule for every renderer, whatever the rings do.

use ecad_model::plane2d::crosses_right_of;
use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::{simplify::SimplifyShape, single::SingleFloatOverlay},
};

use crate::{Prim, Pt};

pub(crate) type Ring = Vec<[f64; 2]>;

/// How far from the origin a mesh reaches, in millimetres. What goes beyond it is left out as a place that is not
/// finite is: one such thing would take the precision from all others of its layer, and the sums of the boolean
/// operations and of the triangulation overflow.
const FARTHEST: f32 = 1e6;

/// Whether a mesh can have a point with this coordinate.
pub(crate) fn is_near(v: f32) -> bool {
    v.abs() <= FARTHEST
}

/// Strip entries per segment [`plain`] may use before it gives up on a polygon.
const STRIP_WORK: usize = 32;
/// Comparisons per segment [`plain`] may use before it gives up on a polygon.
const PAIR_WORK: usize = 256;

/// The area of a fill as simple shapes, or `None` when the rings already are one: an outline
/// that does not cross itself with separate holes inside it, which every fill rule draws
/// alike.
///
/// The rule: the area is where the outline (the first ring) winds a non-zero number of
/// times, less every point inside a hole (any further ring, by the same rule). Holes that
/// overlap or repeat remove the area once, and a hole outside the outline removes nothing.
/// Each shape is a counter-clockwise outline with its clockwise holes, and the shapes do not
/// overlap. Rings that only touch themselves or each other (a hole joined to the outline by
/// a cut) count as plain and come back as `None`.
pub fn resolve_fill(rings: &[Vec<Pt>]) -> Option<Vec<Vec<Vec<Pt>>>> {
    resolved(rings).map(|shapes| shapes.into_iter().map(narrow).collect())
}

/// [`resolve_fill`] in double precision.
pub(crate) fn resolved(rings: &[Vec<Pt>]) -> Option<Vec<Vec<Ring>>> {
    let usable = |r: &&Vec<Pt>| r.len() >= 3 && r.iter().flatten().all(|v| is_near(*v));
    let (outline, holes) = rings.split_first()?;
    if !usable(&outline) {
        return None;
    }
    let mut rings = vec![wide_ring(outline)];
    rings.extend(holes.iter().filter(usable).map(|r| wide_ring(r)));
    if plain(&rings) {
        return None;
    }
    // Rounding to f32 can make edges that touch cross by a hair. A polygon whose areas agree
    // within that rounding is plain.
    let reach = rings
        .iter()
        .flatten()
        .flatten()
        .fold(0.0, |m: f64, v| m.max(v.abs()));
    let length: f64 = rings
        .iter()
        .flat_map(|r| r.iter().zip(r.iter().cycle().skip(1)))
        .map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]))
        .sum();
    let slack = length * reach * f64::from(f32::EPSILON);
    let same = |a: f64, b: f64| (a - b).abs() <= slack;

    let holes = rings.split_off(1);
    let mut left = signed_area(&rings[0]).abs();
    let mut shapes = rings.simplify_shape(FillRule::NonZero);
    let mut simple = same(shapes_area(&shapes), left);
    // Each hole on its own first: opposite windings must not cancel where two holes overlap.
    let mut cuts: Vec<Ring> = Vec::new();
    for hole in holes {
        let area = signed_area(&hole).abs();
        left -= area;
        let hole = vec![hole].simplify_shape(FillRule::NonZero);
        simple &= same(shapes_area(&hole), area);
        cuts.extend(hole.into_iter().flatten());
    }
    if !cuts.is_empty() {
        shapes = shapes.overlay(&cuts, OverlayRule::Difference, FillRule::NonZero);
    }
    if simple && same(shapes_area(&shapes), left) {
        return None;
    }
    Some(shapes)
}

/// A fill as primitives: the rings as they are, or the simple shapes of [`resolve_fill`].
pub fn fill_prims(rings: Vec<Vec<Pt>>) -> Vec<Prim> {
    match resolve_fill(&rings) {
        None => vec![Prim::Fill { rings }],
        Some(shapes) => shapes
            .into_iter()
            .map(|rings| Prim::Fill { rings })
            .collect(),
    }
}

/// The rings of a fill by the rule of [`resolve_fill`], outlines counter-clockwise and holes
/// clockwise, so that the winding number is 1 inside the area and 0 elsewhere.
pub(crate) fn fill_rings(rings: &[Vec<Pt>], out: &mut Vec<Ring>) {
    match resolve_fill(rings) {
        None => orient(rings, out),
        Some(shapes) => shapes.iter().for_each(|rings| orient(rings, out)),
    }
}

fn wide_ring(ring: &[Pt]) -> Ring {
    ring.iter().map(|p| p.map(f64::from)).collect()
}

/// The rings of a fill in double precision.
pub(crate) fn wide(rings: &[Vec<Pt>]) -> Vec<Ring> {
    rings.iter().map(|r| wide_ring(r)).collect()
}

/// A shape in display-list coordinates.
pub(crate) fn narrow(shape: Vec<Ring>) -> Vec<Vec<Pt>> {
    shape
        .into_iter()
        .map(|r| r.into_iter().map(|p| p.map(|v| v as f32)).collect())
        .collect()
}

fn orient(rings: &[Vec<Pt>], out: &mut Vec<Ring>) {
    for (index, ring) in rings.iter().enumerate() {
        // A non-finite coordinate would abort the boolean operations.
        if ring.len() < 3 || !ring.iter().flatten().all(|v| is_near(*v)) {
            if index == 0 {
                return;
            }
            continue;
        }
        let mut r = wide_ring(ring);
        if (signed_area(&r) < 0.0) == (index == 0) {
            r.reverse();
        }
        out.push(r);
    }
}

pub(crate) fn signed_area(ring: &Ring) -> f64 {
    // From the first point, so that a small ring far from the origin keeps its digits.
    let Some(&[x, y]) = ring.first() else {
        return 0.0;
    };
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(a, b)| (a[0] - x) * (b[1] - y) - (b[0] - x) * (a[1] - y))
        .sum::<f64>()
        / 2.0
}

fn shapes_area(shapes: &[Vec<Ring>]) -> f64 {
    shapes.iter().flatten().map(signed_area).sum()
}

struct Segment {
    a: [f64; 2],
    b: [f64; 2],
    ring: usize,
    /// Place in its ring, and the number of segments of that ring.
    at: usize,
    of: usize,
}

impl Segment {
    fn x(&self) -> (f64, f64) {
        (self.a[0].min(self.b[0]), self.a[0].max(self.b[0]))
    }

    fn y(&self) -> (f64, f64) {
        (self.a[1].min(self.b[1]), self.a[1].max(self.b[1]))
    }

    /// Whether the two follow each other in one ring, so that they share an end.
    fn joins(&self, o: &Self) -> bool {
        self.ring == o.ring && ((self.at + 1) % self.of == o.at || (o.at + 1) % o.of == self.at)
    }

    /// Which side of the segment `p` is on; 0 on its line as far as `f64` can tell.
    fn side(&self, p: [f64; 2]) -> i8 {
        let l = (self.b[0] - self.a[0]) * (p[1] - self.a[1]);
        let r = (self.b[1] - self.a[1]) * (p[0] - self.a[0]);
        let d = l - r;
        if d.abs() <= 1e-15 * (l.abs() + r.abs()) {
            0
        } else if d > 0.0 {
            1
        } else {
            -1
        }
    }

    /// Whether the closed segments share a point, given that their boxes do.
    fn meets(&self, o: &Self) -> bool {
        self.side(o.a) * self.side(o.b) <= 0 && o.side(self.a) * o.side(self.b) <= 0
    }

    /// Whether a ray from `p` towards positive x crosses the segment.
    fn right_of(&self, p: [f64; 2]) -> bool {
        crosses_right_of([self.a, self.b], p)
    }
}

/// Whether the rings certainly are an outline that does not meet itself, with holes inside it
/// that do not meet it, themselves or each other. The work is bounded by a multiple of the
/// number of points: when it runs out the answer is `false`, and the caller's boolean
/// operation decides. Ordinary pours are settled here without one.
fn plain(rings: &[Ring]) -> bool {
    let mut segments = Vec::with_capacity(rings.iter().map(Vec::len).sum());
    for (ring, points) in rings.iter().enumerate() {
        let first = segments.len();
        for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
            if (a[0] - b[0]).abs() + (a[1] - b[1]).abs() > 0.0 {
                let at = segments.len() - first;
                segments.push(Segment {
                    a: *a,
                    b: *b,
                    ring,
                    at,
                    of: 0,
                });
            }
        }
        let of = segments.len() - first;
        segments[first..].iter_mut().for_each(|s| s.of = of);
    }
    // Horizontal strips, each with the segments that reach into it.
    let (low, high) = segments
        .iter()
        .map(Segment::y)
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), (a, b)| {
            (l.min(a), h.max(b))
        });
    let count = segments.len().isqrt().max(1);
    let strip = |y: f64| (((y - low) / (high - low) * count as f64) as usize).min(count - 1);
    let mut strips: Vec<Vec<u32>> = vec![Vec::new(); count];
    let mut room = STRIP_WORK * segments.len();
    for (i, s) in segments.iter().enumerate() {
        let (y0, y1) = s.y();
        let reached = strip(y0)..=strip(y1);
        let Some(rest) = room.checked_sub(reached.end() - reached.start() + 1) else {
            return false;
        };
        room = rest;
        for k in reached {
            strips[k].push(i as u32);
        }
    }
    let mut room = PAIR_WORK * segments.len();
    for ids in &mut strips {
        ids.sort_by(|a, b| {
            let left = |i: &u32| segments[*i as usize].x().0;
            left(a).total_cmp(&left(b))
        });
        for (n, &i) in ids.iter().enumerate() {
            let s = &segments[i as usize];
            let (right, (y0, y1)) = (s.x().1, s.y());
            for &j in &ids[n + 1..] {
                let o = &segments[j as usize];
                if o.x().0 > right {
                    break;
                }
                let Some(rest) = room.checked_sub(1) else {
                    return false;
                };
                room = rest;
                let (o0, o1) = o.y();
                if o0 <= y1 && y0 <= o1 && !s.joins(o) && s.meets(o) {
                    return false;
                }
            }
        }
    }
    // Nothing meets, so one point of a hole tells where all of it lies: inside the outline
    // and in no other hole (the outer of two nested holes is in none, the inner in one).
    let mut room = PAIR_WORK * segments.len();
    rings.iter().enumerate().skip(1).all(|(ring, points)| {
        let p = points[0];
        let ids = &strips[strip(p[1])];
        let Some(rest) = room.checked_sub(ids.len()) else {
            return false;
        };
        room = rest;
        let (mut inside, mut nested) = (false, false);
        for s in ids.iter().map(|&i| &segments[i as usize]) {
            if s.ring != ring && s.right_of(p) {
                if s.ring == 0 {
                    inside = !inside;
                } else {
                    nested = !nested;
                }
            }
        }
        inside && !nested
    })
}
