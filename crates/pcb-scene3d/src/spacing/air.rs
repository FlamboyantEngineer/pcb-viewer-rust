//! The shortest way through air between two sets of triangles, around the bodies that are in between.
//!
//! A taut line bends at edges only. The search begins with the straight line, and takes in the edges of a body
//! once that has stopped a line. Whether a line is free is asked of all bodies, and only when the line would
//! be part of the best way so far.

use std::cmp::Ordering;
use std::collections::{BTreeSet, BinaryHeap, HashSet};
use std::ops::ControlFlow;

use crate::math::{add, cross, distance, lerp, normalize, scaled, sub};
use crate::nearest::{Soup, V3, apart, around};

use super::Halt;
use super::over::on_line;
use super::skin::Skin;

/// Where a corner is moved no further, millimetres.
const FINEST: f64 = 1e-5;
/// What a round of moving corners has to gain of the length to be followed by one as large.
const WORTH: f64 = 2e-6;
/// How much shorter a way has to be to be another one, millimetres.
const GAIN: f64 = 1e-9;
/// The most corners of a way that are moved at once.
const MOST_AT_ONCE: usize = 24;
/// Target number of bends. Corners stay even when they alone exceed it.
const MOST: usize = 6_000;

/// What two ends and the bodies between them are.
pub(super) struct Air<'a> {
    pub solids: Vec<&'a Skin>,
    pub ends: [&'a Soup; 2],
    pub halt: Halt<'a>,
}

/// A place where a way can bend: on an edge of a solid.
#[derive(Debug, Clone, Copy)]
struct Bend {
    at: V3,
    solid: usize,
    edge: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Stop {
    /// The point of an end that is nearest to the other stop of the line.
    Nearest(usize),
    /// One of the sampled places of an end.
    Sample(usize, u32),
    Bend(u32),
}

struct Line {
    /// The least cost of a way with this line.
    least: f64,
    /// The cost up to its end.
    cost: f64,
    from: Stop,
    to: Stop,
}

impl PartialEq for Line {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Line {}

impl Ord for Line {
    fn cmp(&self, other: &Self) -> Ordering {
        other.least.total_cmp(&self.least)
    }
}

impl PartialOrd for Line {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// One search with the edges of some of the solids.
struct Look<'a> {
    air: &'a Air<'a>,
    bends: Vec<Bend>,
    /// The least from each bend to either end.
    least: Vec<[f64; 2]>,
    samples: [Vec<V3>; 2],
    stopped_by: BTreeSet<usize>,
}

impl Air<'_> {
    /// The first body that a line goes through.
    fn stop(&self, from: V3, to: V3) -> Option<usize> {
        self.solids.iter().position(|s| s.stops(from, to))
    }

    pub fn all_free(&self, points: &[V3]) -> bool {
        points.array_windows().all(|[a, b]| self.is_free(*a, *b))
    }

    fn is_free(&self, from: V3, to: V3) -> bool {
        self.stop(from, to).is_none()
    }

    fn near(&self, end: usize, p: V3) -> Option<V3> {
        Some(self.ends[end].nearest_to(p, f64::INFINITY)?.b)
    }

    /// The corners of the shortest way of less than `limit`, with its length.
    pub fn shortest(&self, limit: f64) -> Option<(f64, Vec<V3>)> {
        let straight = self.ends[0].nearest_in(self.ends[1], limit)?;
        if self.is_free(straight.a, straight.b) {
            return (straight.distance < limit)
                .then(|| (straight.distance, vec![straight.a, straight.b]));
        }
        let mut best: Option<(f64, Vec<V3>)> = None;
        let mut most = limit;
        let mut blockers: BTreeSet<usize> = self.stop(straight.a, straight.b).into_iter().collect();
        for parts in [16.0, 48.0] {
            let size = if most.is_finite() {
                most
            } else {
                2.0 * straight.distance.max(0.5)
            };
            let step = (size / parts).max(2e-3);
            loop {
                let mut look = self.look(&blockers, step, most);
                let found = look.search(most);
                if self.halt.is_set() {
                    return None;
                }
                let is_complete = look.stopped_by.is_subset(&blockers);
                if let Some(way) = found {
                    let way = self.tighten(way, step);
                    let way = self.settle(way, step);
                    let cost = long(&way);
                    if cost < most {
                        most = cost;
                        best = Some((cost, way));
                    }
                }
                if is_complete {
                    break;
                }
                blockers.append(&mut look.stopped_by);
            }
        }
        best
    }

    fn look(&self, blockers: &BTreeSet<usize>, step: f64, limit: f64) -> Look<'_> {
        let mut step = step;
        loop {
            if let Some(look) = self.look_by(blockers, step, limit) {
                return look;
            }
            step *= 2.0;
        }
    }

    /// The least from a place to both ends, when a way of less than `limit` can come by it.
    fn least(&self, p: V3, limit: f64) -> Option<[f64; 2]> {
        let ahead = self.ends[1].nearest_to(p, limit)?.distance;
        let behind = self.ends[0].nearest_to(p, limit - ahead)?.distance;
        Some([behind, ahead])
    }

    /// `None` asks for a wider step, which can only remove bends inside edges.
    fn look_by(&self, blockers: &BTreeSet<usize>, step: f64, limit: f64) -> Option<Look<'_>> {
        let mut bends = Vec::new();
        let mut least = Vec::new();
        let mut has_interior = false;
        for &solid in blockers {
            let skin = self.solids[solid];
            let mut is_kept = vec![false; skin.corners.len()];
            for edge in (0..skin.edges.len() as u32).filter(|e| skin.is_bend(*e)) {
                if self.halt.is_set() {
                    break;
                }
                let line = skin.ends(edge);
                let parts = parts_of(line, step);
                let ends = skin.edges[edge as usize].ends;
                near_both(self.ends, line, parts, limit, &mut |i, at| {
                    let corner = (i == 0).then_some(ends[0]);
                    let corner = corner.or((i == parts).then_some(ends[1]));
                    if corner.is_some_and(|c| std::mem::replace(&mut is_kept[c as usize], true)) {
                        return;
                    }
                    if let Some(l) = self.least(at, limit) {
                        has_interior |= corner.is_none();
                        bends.push(Bend { at, solid, edge });
                        least.push(l);
                    }
                });
                if has_interior && bends.len() > MOST {
                    return None;
                }
            }
        }
        let samples = [0, 1].map(|end| {
            if self.halt.is_set() {
                return Vec::new();
            }
            sampled(self.ends[end], self.ends[1 - end], step, limit)
        });
        Some(Look {
            air: self,
            bends,
            least,
            samples,
            stopped_by: BTreeSet::new(),
        })
    }

    /// Moves the corners of a way until it gets no shorter, and leaves out those that it does not need.
    fn tighten(&self, bends: Vec<(V3, Option<Bend>)>, step: f64) -> Vec<(V3, Option<Bend>)> {
        let mut way = bends;
        let mut step = step / 2.0;
        while step > FINEST && !self.halt.is_set() {
            let before = length_of(&way);
            let worth = (step / 16.0).max(before * WORTH);
            let mut i = 1;
            while i + 1 < way.len() {
                if self.is_free(way[i - 1].0, way[i + 1].0) {
                    way.remove(i);
                } else {
                    i += 1;
                }
            }
            for i in 0..way.len() {
                for (p, bend) in self.beside(&way, i, step) {
                    let next = [i.checked_sub(1), Some(i + 1)];
                    let next = next.map(|k| k.and_then(|k| way.get(k)).map(|w| w.0));
                    let cost = |p: V3| next.iter().flatten().map(|q| distance(p, *q)).sum::<f64>();
                    if cost(p) < cost(way[i].0) - GAIN
                        && next.iter().flatten().all(|q| self.is_free(p, *q))
                    {
                        way[i] = (p, bend);
                    }
                }
            }
            if before - length_of(&way) < worth {
                step /= 2.0;
            }
        }
        way
    }

    /// Moves all corners of a way at once, for where each alone is held by the next one.
    fn settle(&self, mut way: Vec<(V3, Option<Bend>)>, step: f64) -> Vec<V3> {
        let mut step = step / 2.0;
        // A way around something round has many corners, which hold each other less.
        let is_short = way.len() <= MOST_AT_ONCE;
        while is_short && step > FINEST && !self.halt.is_set() {
            let mut look = Look {
                air: self,
                bends: Vec::new(),
                least: Vec::new(),
                samples: [Vec::new(), Vec::new()],
                stopped_by: BTreeSet::new(),
            };
            let before = length_of(&way);
            for i in 0..way.len() {
                let own = [1.0, 2.0]
                    .into_iter()
                    .flat_map(|by| self.beside(&way, i, by * step));
                for (p, bend) in own.chain([way[i]]) {
                    match (bend, self.least(p, before + step)) {
                        (Some(bend), Some(least)) => {
                            look.bends.push(Bend { at: p, ..bend });
                            look.least.push(least);
                        }
                        (None, Some(_)) => look.samples[usize::from(i > 0)].push(p),
                        (_, None) => {}
                    }
                }
            }
            let found = look.search(before - GAIN);
            let after = found.as_ref().map_or(before, |f| length_of(f));
            way = found.unwrap_or(way);
            if before - after < step / 1000.0 {
                step /= 2.0;
            }
        }
        way.into_iter().map(|w| w.0).collect()
    }

    /// Where a corner of a way can move to.
    fn beside(&self, way: &[(V3, Option<Bend>)], i: usize, step: f64) -> Vec<(V3, Option<Bend>)> {
        let (at, bend) = way[i];
        let Some(bend) = bend else {
            let end = usize::from(i > 0);
            let next = if i > 0 { i - 1 } else { i + 1 };
            let Some((next, _)) = way.get(next) else {
                return Vec::new();
            };
            let ahead = normalize(sub(*next, at));
            let some = if ahead[2].abs() < 0.9 {
                [0.0, 0.0, 1.0]
            } else {
                [1.0, 0.0, 0.0]
            };
            let u = normalize(cross(ahead, some));
            let v = cross(ahead, u);
            let ways = [ahead, u, v, scaled(u, -1.0), scaled(v, -1.0)];
            let moved = ways.map(|w| self.near(end, add(at, scaled(w, step))));
            let places = std::iter::once(self.near(end, *next)).chain(moved);
            return places.flatten().map(|p| (p, None)).collect();
        };
        let skin = self.solids[bend.solid];
        let [a, b] = skin.ends(bend.edge);
        let long = distance(a, b);
        let mut edges = vec![(bend.edge, on_line(at, a, b))];
        for (c, p) in skin.edges[bend.edge as usize].ends.into_iter().zip([a, b]) {
            if distance(p, at) <= step.min(long) {
                let fan = skin.around[c as usize].iter();
                let fan = fan.flat_map(|t| skin.edges_of[*t as usize]);
                let own = fan.filter(|e| skin.edges[*e as usize].ends.contains(&c));
                edges.extend(own.filter(|e| skin.is_bend(*e)).map(|e| (e, p)));
            }
        }
        let mut found = Vec::new();
        for (edge, from) in edges {
            let [a, b] = skin.ends(edge);
            let long = distance(a, b);
            for by in [-step, step] {
                let to = ((distance(a, from) + by) / long).clamp(0.0, 1.0);
                let at = lerp(a, b, to);
                let bend = Bend { at, edge, ..bend };
                found.push((at, Some(bend)));
            }
        }
        found
    }
}

/// How many parts a line has that are no longer than `step`.
pub(super) fn parts_of([a, b]: [V3; 2], step: f64) -> u32 {
    (distance(a, b) / step).ceil().clamp(1.0, 1e6) as u32
}

/// Whether a way of less than `limit` between two sets of triangles may come into a box, given by two opposite
/// corners.
pub(super) fn is_between(ends: [&Soup; 2], (p, q): &(V3, V3), limit: f64) -> bool {
    let own = around([*p, *q]);
    let [a, b] = ends.map(|e| e.bounds().map_or(f64::INFINITY, |e| apart(&e, &own)).sqrt());
    if a + b > limit {
        return false;
    }
    let most = limit + distance(*p, *q);
    let middle = lerp(*p, *q, 0.5);
    (ends[0].nearest_to(middle, most))
        .is_some_and(|n| ends[1].nearest_to(middle, most - n.distance).is_some())
}

/// Gives the places that divide a line into parts, both ends among them, and that a way of less than `limit` between
/// two sets of triangles can come by. Whole pieces of the line are left out at once.
pub(super) fn near_both(
    ends: [&Soup; 2],
    [a, b]: [V3; 2],
    parts: u32,
    limit: f64,
    visit: &mut dyn FnMut(u32, V3),
) {
    let at = |i: u32| lerp(a, b, f64::from(i) / f64::from(parts));
    let mut open = vec![(0, parts)];
    while let Some((first, last)) = open.pop() {
        let [p, q] = [at(first), at(last)];
        if !is_between(ends, &(p, q), limit) {
            continue;
        }
        if last - first < 4 {
            for i in first..=last {
                visit(i, at(i));
            }
        } else {
            let half = first.midpoint(last);
            open.extend([(first, half), (half + 1, last)]);
        }
    }
}

/// Places on the edges of triangles, about `step` apart and less than `limit` from another set.
pub(super) fn sampled(soup: &Soup, other: &Soup, step: f64, limit: f64) -> Vec<V3> {
    let mut taken: HashSet<[i64; 3]> = HashSet::new();
    let mut found = Vec::new();
    let end: ControlFlow<()> = soup.search(
        |(low, high)| {
            let reach = limit + distance(*low, *high) / 2.0;
            other.nearest_to(lerp(*low, *high, 0.5), reach).is_some()
        },
        |t, _| {
            for line in [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]] {
                near_both(
                    [other; 2],
                    line,
                    parts_of(line, step),
                    2.0 * limit,
                    &mut |_, p| {
                        if taken.insert(p.map(|v| (v / step * 4.0).round() as i64)) {
                            found.push(p);
                        }
                    },
                );
            }
            ControlFlow::Continue(())
        },
    );
    debug_assert!(end.is_continue(), "nothing above ends the search");
    found
}

fn long(way: &[V3]) -> f64 {
    way.array_windows().map(|[a, b]| distance(*a, *b)).sum()
}

fn length_of(way: &[(V3, Option<Bend>)]) -> f64 {
    way.array_windows().map(|[a, b]| distance(a.0, b.0)).sum()
}

impl Look<'_> {
    /// Where the two ends of a line are.
    fn places(&self, from: Stop, to: Stop) -> Option<[V3; 2]> {
        let place = |stop: Stop| match stop {
            Stop::Nearest(_) => None,
            Stop::Sample(end, i) => self.samples[end].get(i as usize).copied(),
            Stop::Bend(i) => Some(self.bends[i as usize].at),
        };
        match (place(from), place(to)) {
            (Some(p), Some(q)) => Some([p, q]),
            (None, Some(q)) => Some([self.air.near(0, q)?, q]),
            (Some(p), None) => Some([p, self.air.near(1, p)?]),
            (None, None) => None,
        }
    }

    /// The corners of the best way of less than `limit` over the bends that are known.
    fn search(&mut self, limit: f64) -> Option<Vec<(V3, Option<Bend>)>> {
        let count = self.bends.len();
        let mut from: Vec<Option<Stop>> = vec![None; count];
        let mut open: BinaryHeap<Line> = BinaryHeap::new();
        let offer = |open: &mut BinaryHeap<Line>, from, to, cost: f64, ahead: f64| {
            let least = cost + ahead;
            if least < limit {
                open.push(Line {
                    least,
                    cost,
                    from,
                    to,
                });
            }
        };
        for (i, [behind, ahead]) in self.least.iter().enumerate() {
            offer(
                &mut open,
                Stop::Nearest(0),
                Stop::Bend(i as u32),
                *behind,
                *ahead,
            );
        }
        for end in [0, 1] {
            for (i, p) in self.samples[end].iter().enumerate() {
                let sample = Stop::Sample(end, i as u32);
                let (a, b) = if end == 0 {
                    (sample, Stop::Nearest(1))
                } else {
                    (Stop::Nearest(0), sample)
                };
                let other = self.air.near(1 - end, *p).map(|q| distance(*p, q));
                offer(&mut open, a, b, other.unwrap_or(limit), 0.0);
            }
        }
        while let Some(line) = open.pop() {
            if self.air.halt.is_set() {
                return None;
            }
            if let Stop::Bend(to) = line.to
                && from[to as usize].is_some()
            {
                continue;
            }
            let Some([p, q]) = self.places(line.from, line.to) else {
                continue;
            };
            if let Some(by) = self.air.stop(p, q) {
                self.stopped_by.insert(by);
                // Another place of an end can still see it.
                match (line.from, line.to) {
                    (Stop::Nearest(0), Stop::Bend(to)) => {
                        for (i, s) in self.samples[0].iter().enumerate() {
                            let ahead = self.least[to as usize][1];
                            let sample = Stop::Sample(0, i as u32);
                            offer(&mut open, sample, line.to, distance(*s, q), ahead);
                        }
                    }
                    (Stop::Bend(_), Stop::Nearest(1)) => {
                        let before = line.cost - distance(p, q);
                        for (i, s) in self.samples[1].iter().enumerate() {
                            let sample = Stop::Sample(1, i as u32);
                            offer(&mut open, line.from, sample, before + distance(p, *s), 0.0);
                        }
                    }
                    (Stop::Sample(0, _), Stop::Nearest(1)) => {
                        for (i, s) in self.samples[1].iter().enumerate() {
                            let sample = Stop::Sample(1, i as u32);
                            offer(&mut open, line.from, sample, distance(p, *s), 0.0);
                        }
                    }
                    _ => {}
                }
                continue;
            }
            let Stop::Bend(at) = line.to else {
                return Some(self.way(&line, [p, q], &from));
            };
            from[at as usize] = Some(line.from);
            offer(
                &mut open,
                line.to,
                Stop::Nearest(1),
                line.cost + self.least[at as usize][1],
                0.0,
            );
            for (i, bend) in self.bends.iter().enumerate() {
                if from[i].is_none() {
                    let cost = line.cost + distance(q, bend.at);
                    offer(
                        &mut open,
                        line.to,
                        Stop::Bend(i as u32),
                        cost,
                        self.least[i][1],
                    );
                }
            }
        }
        None
    }

    fn way(&self, last: &Line, [p, q]: [V3; 2], from: &[Option<Stop>]) -> Vec<(V3, Option<Bend>)> {
        let mut way = vec![(q, None)];
        let (mut at, mut stop) = (p, last.from);
        while let Stop::Bend(i) = stop {
            way.push((at, Some(self.bends[i as usize])));
            let Some(before) = from[i as usize] else {
                break;
            };
            let Some([p, _]) = self.places(before, stop) else {
                break;
            };
            (at, stop) = (p, before);
        }
        way.push((at, None));
        way.reverse();
        way
    }
}

#[test]
fn coarsening_stops_when_only_corners_remain() {
    let skins = Skin::pieces(&[[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]]);
    let triangle = &skins[0];
    let air = Air {
        solids: vec![triangle; MOST / 3 + 1],
        ends: [&triangle.soup; 2],
        halt: Halt::default(),
    };
    let blockers = (0..air.solids.len()).collect();
    assert!(air.look_by(&blockers, 0.5, 10.0).is_none());
    let look = air
        .look_by(&blockers, 2.0, 10.0)
        .expect("each edge is shorter than the step");
    assert_eq!(look.bends.len(), 3 * air.solids.len());
}
