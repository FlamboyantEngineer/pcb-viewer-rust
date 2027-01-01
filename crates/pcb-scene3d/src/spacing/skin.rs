//! The surface of a body in one piece: its edges, what a straight line meets of it and what lies inside.

use std::ops::ControlFlow;

use crate::edges::SAME_LINE;
use crate::math::{add, cross, distance, dot, length, lerp, normalize, scaled, sub};
use crate::nearest::{Box3, Soup, V3, apart, normal_of};

use super::sleeve::{Sleeve, Spot};

/// Corners that are this near to each other are one, millimetres.
const WELD: f64 = 1e-5;
/// How deep a line has to be in a body to be stopped by it, millimetres. Less is along the surface.
pub(super) const DEPTH: f64 = 2e-3;
/// What the areas of a closed surface, taken as vectors, may leave of their sum.
const CLOSED: f64 = 0.01;
/// Corners that are this near to a plane are on it, and lines this near to each other touch, millimetres.
const FLAT: f64 = 1e-5;
/// The most flat parts with open edges that are compared with each other.
const MOST_OPEN: usize = 200;
/// Directions along no axis, so that they seldom meet an edge.
const WAYS: [V3; 3] = [
    [0.267_3, 0.534_9, 0.801_5],
    [-0.622_1, 0.313_7, 0.717_3],
    [0.431_9, -0.779_3, -0.454_1],
];
/// The least angle between two faces at an edge that a way through air can bend at, as a sine.
const BEND: f64 = 1e-3;

pub(super) struct Edge {
    pub ends: [u32; 2],
    pub triangles: Vec<u32>,
}

/// Where a point of a surface is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Place {
    Corner(u32),
    Edge(u32),
    /// On a triangle.
    Face(u32),
}

/// A surface in one piece.
pub(super) struct Skin {
    pub corners: Vec<V3>,
    pub triangles: Vec<[u32; 3]>,
    /// The edges of each triangle, by index in [`Self::edges`].
    pub edges_of: Vec<[u32; 3]>,
    pub edges: Vec<Edge>,
    /// The triangles at each corner.
    pub around: Vec<Vec<u32>>,
    /// Outward for a closed surface, of length 1.
    normals: Vec<V3>,
    pub soup: Soup,
    pub is_closed: bool,
    /// For each triangle, the flat part of the surface that it is in, by number.
    pub flat_of: Vec<u32>,
    /// The edges around the flat parts.
    folds: Soup,
    /// The walls of a board, for the ways around their bends.
    pub sleeves: Vec<Sleeve>,
    /// The diagonals of the boxes around them, to find those at a place.
    boxes: Soup,
    /// Whether each of them has a triangle on both sides, so that no flat part goes on behind it.
    is_firm: Vec<bool>,
}

fn key(p: V3) -> [i64; 3] {
    p.map(|v| (v / WELD).round() as i64)
}

/// The first corner of the piece that a corner is in.
fn find(root: &mut [u32], mut i: u32) -> u32 {
    while root[i as usize] != i {
        root[i as usize] = root[root[i as usize] as usize];
        i = root[i as usize];
    }
    i
}

/// Whether a line comes into a box.
fn meets(from: V3, to: V3, around: &Box3) -> bool {
    part_in(from, to, around).is_some()
}

/// The part of a line that is in a box, from 0 to 1.
fn part_in(from: V3, to: V3, (low, high): &Box3) -> Option<(f64, f64)> {
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for i in 0..3 {
        let way = to[i] - from[i];
        let (a, b) = (low[i] - WELD - from[i], high[i] + WELD - from[i]);
        if way.abs() < 1e-300 {
            if a > 0.0 || b < 0.0 {
                return None;
            }
        } else {
            let (a, b) = (a / way, b / way);
            enter = enter.max(a.min(b));
            leave = leave.min(a.max(b));
        }
    }
    (enter <= leave).then_some((enter, leave))
}

impl Skin {
    /// The pieces that some triangles are in: those that share corners belong together.
    pub fn pieces(triangles: &[[V3; 3]]) -> Vec<Self> {
        let (corners, welded) = Self::welded(triangles);
        let mut root: Vec<u32> = (0..corners.len() as u32).collect();
        for t in &welded {
            for other in [t[1], t[2]] {
                let (a, b) = (find(&mut root, t[0]), find(&mut root, other));
                root[a.max(b) as usize] = a.min(b);
            }
        }
        // By the first corner of each piece, and within it in the order given.
        let mut own: Vec<(u32, [u32; 3])> = Vec::with_capacity(welded.len());
        own.extend(welded.into_iter().map(|t| (find(&mut root, t[0]), t)));
        own.sort_by_key(|(piece, _)| *piece);
        let mut numbers = vec![u32::MAX; corners.len()];
        let pieces = own.chunk_by(|a, b| a.0 == b.0);
        let pieces = pieces.map(|piece| {
            let own = piece.iter().map(|(_, t)| *t).collect();
            Self::of(&corners, own, &mut numbers)
        });
        pieces.collect()
    }

    /// The closed surface of one solid whose triangles all look away from it, also where corners of triangles side by
    /// side are not the same. `None` without a triangle.
    pub fn solid(triangles: &[[V3; 3]]) -> Option<Self> {
        let (corners, welded) = Self::welded(triangles);
        if welded.is_empty() {
            return None;
        }
        let mut numbers = vec![u32::MAX; corners.len()];
        let mut skin = Self::of(&corners, welded, &mut numbers);
        skin.close();
        Some(skin)
    }

    pub fn with_sleeves(self, sleeves: Vec<Sleeve>) -> Self {
        let boxes = sleeves.iter().map(Sleeve::bounds);
        Self {
            boxes: Soup::new(boxes.map(|(low, high)| [low, high, high])),
            sleeves,
            ..self
        }
    }

    /// The walls that a point is on, by index, and where.
    pub fn spots(&self, p: V3) -> Vec<(usize, Spot)> {
        let mut found = Vec::new();
        let is_near = |around: &Box3| apart(around, &(p, p)) <= SAME_LINE * SAME_LINE;
        let end: ControlFlow<()> = self.boxes.search(is_near, |_, i| {
            found.extend(self.sleeves[i].spot(p).map(|spot| (i, spot)));
            ControlFlow::Continue(())
        });
        debug_assert!(end.is_continue(), "nothing above ends the search");
        found
    }

    /// The corners of triangles, each once, and the triangles by the numbers of their corners.
    fn welded(triangles: &[[V3; 3]]) -> (Vec<V3>, Vec<[u32; 3]>) {
        let is_sound =
            |t: &&[V3; 3]| t.iter().flatten().all(|v| v.is_finite()) && normal_of(t).is_some();
        let sound: Vec<&[V3; 3]> = triangles.iter().filter(is_sound).collect();
        let given = sound.iter().flat_map(|t| t.iter());
        let mut places: Vec<([i64; 3], u32)> = given.zip(0..).map(|(p, i)| (key(*p), i)).collect();
        places.sort_unstable();
        let mut corners: Vec<V3> = Vec::new();
        let mut numbers = vec![0; places.len()];
        let mut last = None;
        for (at, i) in places {
            if last != Some(at) {
                corners.push(sound[i as usize / 3][i as usize % 3]);
                last = Some(at);
            }
            numbers[i as usize] = corners.len() as u32 - 1;
        }
        let welded = numbers.as_chunks::<3>().0.iter().copied();
        let welded = welded.filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]);
        let welded = welded.collect();
        (corners, welded)
    }

    /// One piece. `numbers` has the number of each corner in it and is for one piece after the other.
    fn of(all: &[V3], mut triangles: Vec<[u32; 3]>, numbers: &mut [u32]) -> Self {
        let mut corners = Vec::new();
        for corner in triangles.iter_mut().flatten() {
            let number = &mut numbers[*corner as usize];
            if *number == u32::MAX {
                *number = corners.len() as u32;
                corners.push(all[*corner as usize]);
            }
            *corner = *number;
        }
        let mut around = vec![Vec::new(); corners.len()];
        // Each side by its ends, with the triangle and the place in it.
        let mut sides: Vec<([u32; 2], u32, u8)> = Vec::with_capacity(3 * triangles.len());
        for (t, i) in triangles.iter().zip(0..) {
            for &corner in t {
                around[corner as usize].push(i);
            }
            let own = [(t[0], t[1], 0), (t[1], t[2], 1), (t[2], t[0], 2)];
            sides.extend(own.map(|(a, b, side)| ([a.min(b), a.max(b)], i, side)));
        }
        sides.sort_unstable();
        let mut edges: Vec<Edge> = Vec::new();
        let mut edges_of = vec![[0; 3]; triangles.len()];
        for same in sides.chunk_by(|a, b| a.0 == b.0) {
            for (_, triangle, side) in same {
                edges_of[*triangle as usize][usize::from(*side)] = edges.len() as u32;
            }
            edges.push(Edge {
                ends: same[0].0,
                triangles: same.iter().map(|s| s.1).collect(),
            });
        }
        let mut skin = Self {
            soup: Soup::new(triangles.iter().map(|t| t.map(|c| corners[c as usize]))),
            corners,
            triangles,
            edges_of,
            edges,
            around,
            normals: Vec::new(),
            is_closed: false,
            flat_of: Vec::new(),
            folds: Soup::default(),
            sleeves: Vec::new(),
            boxes: Soup::default(),
            is_firm: Vec::new(),
        };
        skin.turn_outward();
        skin.find_flats();
        skin
    }

    /// Finds the normals, all to one side, and whether that side is the outside of a volume.
    fn turn_outward(&mut self) {
        let count = self.triangles.len();
        let mut flipped: Vec<Option<bool>> = vec![None; count];
        for first in 0..count {
            if flipped[first].is_some() {
                continue;
            }
            flipped[first] = Some(false);
            let mut open = vec![first];
            while let Some(at) = open.pop() {
                let own = flipped[at] == Some(true);
                for &edge in &self.edges_of[at] {
                    let edge = &self.edges[edge as usize];
                    // Where more than two meet, the winding says which belong together.
                    let [a, b] = edge.triangles[..] else {
                        continue;
                    };
                    let other = if a as usize == at { b } else { a } as usize;
                    if flipped[other].is_none() {
                        let same = self.runs(at, edge.ends) == self.runs(other, edge.ends);
                        flipped[other] = Some(own != same);
                        open.push(other);
                    }
                }
            }
        }
        let middle = self.corners.first().copied().unwrap_or_default();
        let (mut sum, mut area, mut volume) = ([0.0; 3], 0.0, 0.0);
        let mut normals = Vec::with_capacity(count);
        for (i, flip) in flipped.iter().enumerate() {
            let [a, b, c] = self.triangle(i as u32);
            let normal = cross(sub(b, a), sub(c, a));
            let normal = scaled(normal, if *flip == Some(true) { -1.0 } else { 1.0 });
            sum = add(sum, normal);
            area += length(normal);
            volume += dot(sub(a, middle), normal);
            normals.push(normal);
        }
        self.is_closed = area > 0.0 && length(sum) < CLOSED * area && volume.abs() > 1e-9;
        let sign = if volume < 0.0 { -1.0 } else { 1.0 };
        self.normals = (normals.into_iter())
            .map(|n| scaled(n, sign / length(n)))
            .collect();
    }

    /// Puts together the triangles that are in one plane, from the largest on, as that says best where the plane is.
    fn find_flats(&mut self) {
        let area = |i: &u32| {
            let [a, b, c] = self.triangle(*i);
            length(cross(sub(b, a), sub(c, a)))
        };
        let mut order: Vec<(f64, u32)> = (0..self.triangles.len() as u32)
            .map(|i| (area(&i), i))
            .collect();
        order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let is_in = |(at, normal): &(V3, V3), t: u32| {
            let corners = self.triangle(t);
            corners
                .iter()
                .all(|p| dot(sub(*p, *at), *normal).abs() <= FLAT)
        };
        let mut flat_of = vec![u32::MAX; order.len()];
        // Those with an edge that has nothing on the other side. The rest of the plane may be there all the same.
        let mut open: Vec<((V3, V3), u32)> = Vec::new();
        let mut count = 0;
        for (_, first) in order {
            if flat_of[first as usize] != u32::MAX {
                continue;
            }
            let plane = (self.triangle(first)[0], self.normals[first as usize]);
            let known = open
                .iter()
                .find(|(other, _)| dot(plane.1, other.1).abs() > 0.5 && is_in(other, first));
            let known = known.map(|(_, number)| *number);
            let number = known.unwrap_or(count);
            count += u32::from(known.is_none());
            flat_of[first as usize] = number;
            let mut next = vec![first];
            let mut is_open = false;
            while let Some(at) = next.pop() {
                for &edge in &self.edges_of[at as usize] {
                    let both = &self.edges[edge as usize].triangles;
                    is_open |= both.len() == 1;
                    for &t in both {
                        let turn = dot(self.normals[t as usize], plane.1).abs();
                        if flat_of[t as usize] == u32::MAX && turn > 0.5 && is_in(&plane, t) {
                            flat_of[t as usize] = number;
                            next.push(t);
                        }
                    }
                }
            }
            if is_open && known.is_none() && open.len() < MOST_OPEN {
                open.push((plane, number));
            }
        }
        let is_fold = |e: &&Edge| match e.triangles[..] {
            [a, b] => flat_of[a as usize] != flat_of[b as usize],
            _ => true,
        };
        let folds = self.edges.iter().filter(is_fold);
        self.is_firm = folds.clone().map(|e| e.triangles.len() == 2).collect();
        let folds = folds.map(|e| {
            let [a, b] = e.ends.map(|c| self.corners[c as usize]);
            [a, b, b]
        });
        self.folds = Soup::new(folds);
        self.flat_of = flat_of;
    }

    /// Whether a place is inside a flat part, where no shortest way has a bend.
    pub fn is_level(&self, place: Place) -> bool {
        let is_level = |t: &[u32]| {
            let mut parts = t.iter().map(|t| self.flat_of[*t as usize]);
            parts.next().is_some_and(|first| parts.all(|p| p == first))
        };
        match place {
            Place::Face(_) => true,
            Place::Edge(e) => {
                self.edges[e as usize].triangles.len() == 2 && is_level(self.triangles_at(&place))
            }
            Place::Corner(c) => {
                let around = &self.around[c as usize];
                let mut edges = around.iter().flat_map(|t| self.edges_of[*t as usize]);
                is_level(around)
                    && edges.all(|e| {
                        let edge = &self.edges[e as usize];
                        edge.triangles.len() > 1 || !edge.ends.contains(&c)
                    })
            }
        }
    }

    /// Whether a place is inside an edge that goes straight up a wall of a board.
    pub fn is_upright(&self, place: Place) -> bool {
        let Place::Edge(edge) = place else {
            return false;
        };
        let wall = self.sleeves.first();
        wall.is_some_and(|wall| wall.is_upright(self.ends(edge)))
    }

    /// Whether the straight line between two places of one flat part stays on the surface.
    pub fn is_flat_between(&self, from: V3, to: V3) -> bool {
        let long = distance(from, to);
        if long <= FLAT {
            return true;
        }
        let way = scaled(sub(to, from), 1.0 / long);
        let mut stops = vec![0.0, long];
        let end = self.folds.search(
            |b| meets(from, to, b),
            |[a, b, _], i| {
                let ends = [a, b].map(|p| {
                    let along = dot(sub(*p, from), way);
                    (along, sub(sub(*p, from), scaled(way, along)))
                });
                let [(s, off_s), (t, off_t)] = ends;
                let before = stops.len();
                let on = ends.iter().filter(|(_, off)| length(*off) <= FLAT);
                stops.extend(on.map(|(s, _)| *s));
                if stops.len() == before && dot(off_s, off_t) < 0.0 {
                    let [long_s, long_t] = [off_s, off_t].map(length);
                    let part = long_s / (long_s + long_t);
                    let at = s + (t - s) * part;
                    if self.is_firm[i]
                        && (FLAT..=long - FLAT).contains(&at)
                        && length(lerp(off_s, off_t, part)) <= FLAT
                    {
                        return ControlFlow::Break(());
                    }
                    stops.push(at);
                }
                ControlFlow::Continue(())
            },
        );
        if end.is_break() {
            return false;
        }
        stops.retain(|s| (0.0..=long).contains(s));
        stops.sort_unstable_by(f64::total_cmp);
        stops.array_windows().all(|[a, b]| {
            let middle = add(from, scaled(way, f64::midpoint(*a, *b)));
            b - a <= 10.0 * FLAT || self.soup.is_within(middle, 2.0 * FLAT)
        })
    }

    /// Takes it for the surface of a volume that its triangles already look away from.
    fn close(&mut self) {
        self.is_closed = true;
        let all = 0..self.triangles.len() as u32;
        self.normals = all
            .map(|i| normal_of(&self.triangle(i)).map_or([0.0; 3], normalize))
            .collect();
    }

    /// Whether a triangle goes from the first end of one of its edges to the second.
    fn runs(&self, triangle: usize, [a, b]: [u32; 2]) -> bool {
        let t = self.triangles[triangle];
        [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].contains(&(a, b))
    }

    pub fn triangle(&self, i: u32) -> [V3; 3] {
        self.triangles[i as usize].map(|c| self.corners[c as usize])
    }

    /// The triangles that a place is on.
    pub fn triangles_at<'s>(&'s self, place: &'s Place) -> &'s [u32] {
        match place {
            Place::Corner(c) => &self.around[*c as usize],
            Place::Edge(e) => &self.edges[*e as usize].triangles,
            Place::Face(t) => std::slice::from_ref(t),
        }
    }

    pub fn ends(&self, edge: u32) -> [V3; 2] {
        self.edges[edge as usize]
            .ends
            .map(|c| self.corners[c as usize])
    }

    pub fn bounds(&self) -> Box3 {
        self.soup.bounds().unwrap_or_default()
    }

    /// Whether a taut line can bend around an edge: the material is on the inner side of it.
    pub fn is_bend(&self, edge: u32) -> bool {
        let edge = &self.edges[edge as usize];
        let [a, b] = edge.triangles[..] else {
            return true;
        };
        if !self.is_closed {
            return length(cross(self.normals[a as usize], self.normals[b as usize])) > BEND;
        }
        let far = self.triangles[b as usize];
        let far = far.iter().find(|c| !edge.ends.contains(c));
        far.is_some_and(|&c| {
            let from = self.corners[edge.ends[0] as usize];
            let way = sub(self.corners[c as usize], from);
            let turn = cross(self.normals[a as usize], self.normals[b as usize]);
            dot(way, self.normals[a as usize]) < 0.0 && length(turn) > BEND
        })
    }

    /// Where a line meets the surface, each with whether it goes out there. What it only runs along is not
    /// among them.
    fn met(&self, from: V3, to: V3) -> Vec<(f64, bool)> {
        let way = sub(to, from);
        let long = length(way);
        let mut found = Vec::new();
        let end: ControlFlow<()> = self.soup.search(
            |b| meets(from, to, b),
            |t, i| {
                let normal = self.normals[i];
                let slope = dot(normal, way);
                if slope.abs() <= 1e-9 * long {
                    return ControlFlow::Continue(());
                }
                let at = dot(normal, sub(t[0], from)) / slope;
                if !(-1e-9..=1.0 + 1e-9).contains(&at) {
                    return ControlFlow::Continue(());
                }
                let p = lerp(from, to, at);
                let side = |a: V3, b: V3| {
                    let edge = sub(b, a);
                    dot(
                        cross(edge, sub(p, a)),
                        cross(sub(t[1], t[0]), sub(t[2], t[0])),
                    ) >= -1e-9 * dot(edge, edge)
                };
                if side(t[0], t[1]) && side(t[1], t[2]) && side(t[2], t[0]) {
                    found.push((at, slope > 0.0));
                }
                ControlFlow::Continue(())
            },
        );
        debug_assert!(end.is_continue(), "nothing above ends the search");
        found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        found
    }

    /// Whether the straight line between two points goes through the body.
    pub fn stops(&self, from: V3, to: V3) -> bool {
        let bounds = self.bounds();
        if !meets(from, to, &bounds) {
            return false;
        }
        let long = distance(from, to);
        if !self.is_closed {
            let met = self.met(from, to);
            // A sheet has no inside: a line goes through it where it is off the sheet on both sides.
            return met.iter().any(|(at, _)| {
                at.min(1.0 - at) * long > DEPTH
                    && self.is_off(lerp(from, to, at / 2.0))
                    && self.is_off(lerp(from, to, f64::midpoint(*at, 1.0)))
            });
        }
        // No place as near as `DEPTH` to the box around the body is deep in it. That spares the many lines along an
        // outer face all that follows, and places outside of the box would say nothing.
        let deep = (bounds.0.map(|v| v + DEPTH), bounds.1.map(|v| v - DEPTH));
        let Some((enter, leave)) = part_in(from, to, &deep) else {
            return false;
        };
        // Crossings at
        // one place are an edge or a corner, where a line can go in and out at once, and at an end of the line
        // rounding can hide one of them. So only a clear crossing says that the part beside it is open, and all
        // other parts are looked at.
        let met = self.met(from, to);
        let at_one = |a: &(f64, bool), b: &(f64, bool)| (b.0 - a.0) * long <= DEPTH;
        let places = met.chunk_by(at_one).map(|place| {
            let (first, last) = (place[0], place[place.len() - 1]);
            let is_clear = place.iter().all(|m| m.1 == first.1)
                && first.0 * long > DEPTH
                && (1.0 - last.0) * long > DEPTH;
            ([first.0, last.0], is_clear.then_some(first.1))
        });
        let mut before = (enter, None);
        for ([at, next], goes_out) in places.chain([([leave; 2], None)]) {
            let is_open = (before.1 == Some(true) && goes_out != Some(true))
                || (goes_out == Some(false) && before.1 != Some(false));
            // Short parts count too, or many short lines could go where a long one may not.
            if !is_open && at > before.0 {
                let places = [0.5, 0.31, 0.71].map(|t| before.0 + (at - before.0) * t);
                let places = places.map(|t| lerp(from, to, t));
                let off = places.map(|p| self.is_off(p));
                if (places.iter().zip(off)).any(|(p, is_off)| is_off && self.holds(*p)) {
                    return true;
                }
                // Where it runs along the surface for a part, it can be inside before or after that.
                if off != [true; 3] && self.is_deep_beside(from, to, [before.0, at]) {
                    return true;
                }
            }
            before = (next, goes_out);
        }
        false
    }

    /// Whether a part of a line is deep in the body, for one that runs along the surface somewhere. It is looked at
    /// between all places where it comes to a triangle beside it or leaves one.
    fn is_deep_beside(&self, from: V3, to: V3, [first, last]: [f64; 2]) -> bool {
        let way = sub(to, from);
        let mut places = vec![first, last];
        let near = |(low, high): &Box3| (low.map(|v| v - DEPTH), high.map(|v| v + DEPTH));
        let end: ControlFlow<()> = self.soup.search(
            |b| meets(from, to, &near(b)),
            |t, i| {
                let normal = self.normals[i];
                let (off, slope) = (dot(normal, sub(from, t[0])), dot(normal, way));
                let up = cross(sub(t[1], t[0]), sub(t[2], t[0]));
                let inward = [0, 1, 2].map(|k| cross(up, sub(t[(k + 1) % 3], t[k])));
                // A line along the edge between two triangles can be beside both by its rounding, and it is as near to
                // the surface there as on one of them.
                for reach in [0.0, DEPTH] {
                    // Each holds where the first number and the second one for the whole line are more than 0.
                    let sides = [0, 1, 2].map(|k| {
                        let here = dot(inward[k], sub(from, t[k])) + reach * length(inward[k]);
                        (here, dot(inward[k], way))
                    });
                    let limits = [(DEPTH - off, -slope), (DEPTH + off, slope)];
                    let (mut enter, mut leave) = (first, last);
                    for (here, more) in limits.into_iter().chain(sides) {
                        if more > 0.0 {
                            enter = enter.max(-here / more);
                        } else if more < 0.0 {
                            leave = leave.min(-here / more);
                        } else if here < 0.0 {
                            leave = f64::NEG_INFINITY;
                        }
                    }
                    if enter < leave {
                        places.extend([enter, leave]);
                    }
                }
                ControlFlow::Continue(())
            },
        );
        debug_assert!(end.is_continue(), "nothing above ends the search");
        places.sort_unstable_by(f64::total_cmp);
        places.array_windows().any(|[a, b]| {
            let p = lerp(from, to, f64::midpoint(*a, *b));
            a < b && self.is_off(p) && self.holds(p)
        })
    }

    fn is_off(&self, p: V3) -> bool {
        !self.soup.is_within(p, DEPTH)
    }

    /// Whether a point is in the material of a closed surface.
    pub fn holds(&self, p: V3) -> bool {
        let (low, high) = self.bounds();
        if !self.is_closed || (0..3).any(|i| p[i] < low[i] || p[i] > high[i]) {
            return false;
        }
        let far = 2.0 * distance(low, high) + 1.0;
        let votes = WAYS.iter().filter(|way| {
            let met = self.met(p, add(p, scaled(**way, far)));
            met.first().is_some_and(|(_, out)| *out)
        });
        votes.count() > 1
    }

    /// Whether a point is deeper in the material than `depth`.
    pub fn hides(&self, p: V3, depth: f64) -> bool {
        self.holds(p) && !self.soup.is_within(p, depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spacing::{flat_triangles, panel};
    use crate::surface::Region;

    /// PV-SPACE-3.4
    #[test]
    fn a_line_down_a_bend_of_a_wall_is_stopped_by_the_material_above_it() {
        let ring = |c: [f64; 2], r: f64| -> Vec<[f64; 2]> {
            let corner = |i: u32| (f64::from(i) * std::f64::consts::TAU / 12.0 + 0.1).sin_cos();
            let corners = (0..12).map(corner);
            corners.map(|(s, k)| [c[0] + r * k, c[1] + r * s]).collect()
        };
        let square = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let pit = ring([5.0, 5.0], 0.15);
        let back: Vec<[f64; 2]> = pit.iter().rev().copied().collect();
        let open: Region = vec![vec![square.clone(), back.clone()]];
        // 1 mm of material with a round opening from below that ends 0.2 mm under the top.
        let mut triangles = Vec::new();
        flat_triangles(&mut triangles, &[vec![square.clone()]], 1.0, true);
        flat_triangles(&mut triangles, &[vec![pit.clone()]], 0.8, false);
        flat_triangles(&mut triangles, &open, 0.0, false);
        for (ring, low, high) in [(&square, 0.0, 1.0), (&back, 0.0, 0.8)] {
            let sides = crate::edges::segments(ring);
            triangles.extend(sides.flat_map(|[a, b]| panel(a, b, low, high)));
        }
        let skin = Skin::solid(&triangles).unwrap();
        assert!(skin.is_closed);
        for [x, y] in pit {
            let out = [x - 5.0, y - 5.0].map(|v| v / 0.15);
            for off in [-1e-6, -1e-9, 0.0, 1e-9, 1e-6, 1e-4, 1e-3] {
                let at = |z: f64| [x + off * out[0], y + off * out[1], z];
                assert!(skin.stops(at(1.0), at(0.35)), "{off} beside {x} {y}");
                assert!(skin.stops(at(0.35), at(1.0)), "{off} beside {x} {y}");
                assert!(!skin.stops(at(0.0), at(0.79)), "{off} beside {x} {y}");
            }
        }
    }
}
