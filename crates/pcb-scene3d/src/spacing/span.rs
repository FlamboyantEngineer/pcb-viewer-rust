//! Ways along the wall of an opening that go straight across its narrow parts.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::edges::SAME_LINE;
use crate::mesh::Xy;
use ecad_model::plane2d::distance;

use super::plan::Space;
use super::rim::{Rim, Stretch};

/// How many places keep what is known of the ways from them.
const KEPT: usize = 4096;

/// A narrow part of an opening beside a rim, which counts as filled.
struct Filling {
    space: Arc<Space>,
    /// Where it is beside the rim.
    stretches: Vec<Stretch>,
    /// The posts that it touches.
    posts: Vec<usize>,
}

/// What is filled beside a rim.
pub(super) struct Spans {
    fillings: Vec<Filling>,
    posts: Vec<Post>,
    /// The posts that are on the rim, with how far along it, in this order.
    gates: Vec<(f64, usize)>,
    /// The places that ways were asked from, by the bits of how far along the rim they are.
    starts: Mutex<HashMap<u64, Arc<Start>>>,
}

/// Where a way can turn: where a filling begins or ends along the rim, or at a corner of it.
struct Post {
    at: Xy,
    along: Option<f64>,
    beside: Vec<usize>,
    hops: OnceLock<Vec<Hop>>,
}

/// A way to a post without another one between.
#[derive(Clone, Copy)]
struct Hop {
    to: usize,
    cost: f64,
    /// Whether it goes along the rim, and not straight over a filling.
    is_along: bool,
}

/// A place on the rim with the shortest ways to all posts.
struct Start {
    along: f64,
    at: Xy,
    beside: Vec<usize>,
    hops: Vec<Hop>,
    /// What each post costs, and the hop to it with the post before.
    costs: Vec<f64>,
    from: Vec<Option<(Option<usize>, Hop)>>,
}

/// How a shortest way between two places ends.
enum Last {
    Along,
    Straight,
    /// From a post.
    Post(Hop),
}

struct Open(f64, usize);

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(self.1.cmp(&other.1))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The stretches put together where one begins at the end of another.
fn merged(mut stretches: Vec<Stretch>, whole: f64) -> Vec<Stretch> {
    stretches.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut found: Vec<Stretch> = Vec::new();
    for (from, to) in stretches {
        match found.last_mut() {
            Some(last) if from <= last.1 + SAME_LINE => last.1 = last.1.max(to),
            Some(_) | None => found.push((from, to)),
        }
    }
    // The ring has no beginning.
    if let [first, .., last] = &mut found[..]
        && first.0 <= SAME_LINE
        && last.1 >= whole - SAME_LINE
    {
        first.0 = last.0 - whole;
        found.pop();
    }
    found
}

impl Spans {
    pub fn new(rim: &Rim, filled: &[Arc<Space>]) -> Self {
        let whole = rim.length();
        let mut fillings = Vec::new();
        for space in filled {
            let is_near = space.walls.first().is_some_and(|w| rim.is_near(w.bounds()));
            let edges = is_near.then(|| super::plan::edges(space.walls.iter().map(|w| &w.ring)));
            let stretches = edges.and_then(|edges| rim.stretches(&edges));
            let stretches = merged(stretches.unwrap_or_default(), whole);
            if stretches.iter().any(|(from, to)| to - from > SAME_LINE) {
                fillings.push(Filling {
                    space: Arc::clone(space),
                    stretches,
                    posts: Vec::new(),
                });
            }
        }
        let mut spans = Self {
            fillings,
            posts: Vec::new(),
            gates: Vec::new(),
            starts: Mutex::default(),
        };
        let ends = spans.fillings.iter().flat_map(|f| &f.stretches);
        let ends = ends.filter(|(from, to)| to - from < whole - SAME_LINE);
        let ends = ends.flat_map(|(from, to)| [*from, *to]);
        let mut ends: Vec<f64> = ends.map(|along| along.rem_euclid(whole)).collect();
        ends.sort_unstable_by(f64::total_cmp);
        ends.dedup();
        for along in ends {
            spans.gates.push((along, spans.posts.len()));
            let beside = spans.beside(rim, along);
            spans.add(rim.at(along), Some(along), beside);
        }
        for i in 0..spans.fillings.len() {
            let bends: Vec<Xy> = spans.fillings[i].space.bends().collect();
            for at in bends {
                spans.add(at, None, vec![i]);
            }
        }
        spans
    }

    fn add(&mut self, at: Xy, along: Option<f64>, beside: Vec<usize>) {
        for filling in &beside {
            self.fillings[*filling].posts.push(self.posts.len());
        }
        self.posts.push(Post {
            at,
            along,
            beside,
            hops: OnceLock::new(),
        });
    }

    /// The fillings that a place is beside.
    fn beside(&self, rim: &Rim, along: f64) -> Vec<usize> {
        let whole = rim.length();
        let is_beside = |f: &Filling| {
            f.stretches.iter().any(|(from, to)| {
                let ahead = (along - from + SAME_LINE).rem_euclid(whole);
                ahead <= to - from + 2.0 * SAME_LINE
            })
        };
        let all = self.fillings.iter().enumerate();
        all.filter(|(_, f)| is_beside(f)).map(|(i, _)| i).collect()
    }

    /// The ways from a place to the posts next to it.
    fn hops(&self, rim: &Rim, at: Xy, along: Option<f64>, beside: &[usize]) -> Vec<Hop> {
        let mut found = Vec::new();
        for filling in beside.iter().map(|i| &self.fillings[*i]) {
            for &to in &filling.posts {
                let post = self.posts[to].at;
                if filling.space.bar(at, post).is_none() {
                    found.push(Hop {
                        to,
                        cost: distance(at, post),
                        is_along: false,
                    });
                }
            }
        }
        if let Some(along) = along {
            let n = self.gates.len();
            let [before, after] = [
                self.gates.partition_point(|(gate, _)| *gate < along),
                self.gates.partition_point(|(gate, _)| *gate <= along),
            ];
            let next = [(before + n).checked_sub(1), Some(after)];
            for i in next.into_iter().flatten() {
                let gate = i.checked_rem(n).and_then(|i| self.gates.get(i));
                found.extend(gate.map(|&(gate, to)| Hop {
                    to,
                    cost: rim.between(along, gate).abs(),
                    is_along: true,
                }));
            }
        }
        found
    }

    pub fn is_empty(&self) -> bool {
        self.fillings.is_empty()
    }

    /// The ways from a place. Many are asked from the same one.
    fn start(&self, rim: &Rim, along: f64) -> Arc<Start> {
        let lock = || self.starts.lock().unwrap_or_else(PoisonError::into_inner);
        let key = along.to_bits();
        if let Some(start) = lock().get(&key) {
            return Arc::clone(start);
        }
        let start = Arc::new(self.search(rim, along));
        let mut starts = lock();
        if starts.len() >= KEPT {
            starts.clear();
        }
        starts.insert(key, Arc::clone(&start));
        start
    }

    fn search(&self, rim: &Rim, along: f64) -> Start {
        let at = rim.at(along);
        let beside = self.beside(rim, along);
        let hops = self.hops(rim, at, Some(along), &beside);
        let mut costs = vec![f64::INFINITY; self.posts.len()];
        let mut from = vec![None; self.posts.len()];
        let mut open = BinaryHeap::new();
        let mut next = Some((0.0, None, &hops));
        while let Some((cost, before, hops)) = next {
            for hop in hops {
                let whole = cost + hop.cost;
                if whole < costs[hop.to] {
                    costs[hop.to] = whole;
                    from[hop.to] = Some((before, *hop));
                    open.push(Open(whole, hop.to));
                }
            }
            next = loop {
                let Some(Open(cost, i)) = open.pop() else {
                    break None;
                };
                if cost <= costs[i] {
                    let post = &self.posts[i];
                    let hops = || self.hops(rim, post.at, post.along, &post.beside);
                    break Some((cost, Some(i), post.hops.get_or_init(hops)));
                }
            };
        }
        Start {
            along,
            at,
            beside,
            hops,
            costs,
            from,
        }
    }

    /// The length of the shortest way between two places of the rim. `None` when it is not less than `limit`.
    pub fn run(&self, rim: &Rim, [from, to]: [f64; 2], limit: f64) -> Option<f64> {
        let around = rim.between(from, to).abs();
        if self.fillings.is_empty() {
            return (around < limit).then_some(around);
        }
        let straight = distance(rim.at(from), rim.at(to));
        if straight >= limit {
            return None;
        }
        if around <= straight + SAME_LINE / 10.0 {
            return Some(around);
        }
        let [a, b] = [from, to].map(|along| self.start(rim, along));
        let (long, _) = self.route(rim, &a, &b);
        (long < limit).then_some(long)
    }

    fn route(&self, rim: &Rim, a: &Start, b: &Start) -> (f64, Last) {
        let mut best = (rim.between(a.along, b.along).abs(), Last::Along);
        for hop in &b.hops {
            let whole = a.costs[hop.to] + hop.cost;
            if whole < best.0 {
                best = (whole, Last::Post(*hop));
            }
        }
        let straight = distance(a.at, b.at);
        let mut both = a.beside.iter().filter(|f| b.beside.contains(f));
        let is_over = |f: &usize| self.fillings[*f].space.bar(a.at, b.at).is_none();
        if straight < best.0 && both.any(is_over) {
            best = (straight, Last::Straight);
        }
        best
    }

    /// The corners of that way, each with the part of it that is behind.
    pub fn corners(&self, rim: &Rim, [from, to]: [f64; 2]) -> Vec<(Xy, f64)> {
        let [a, b] = [from, to].map(|along| self.start(rim, along));
        let (whole, last) = self.route(rim, &a, &b);
        // The places that it goes to, backwards, and whether it does along the rim.
        let (is_along, mut next) = match last {
            Last::Along => (true, None),
            Last::Straight => (false, None),
            Last::Post(hop) => (hop.is_along, Some(hop.to)),
        };
        let mut stops = vec![(b.at, Some(to), is_along)];
        while let Some(i) = next {
            let Some((before, hop)) = a.from[i] else {
                break;
            };
            let post = &self.posts[i];
            stops.push((post.at, post.along, hop.is_along));
            next = before;
        }
        let mut found: Vec<(Xy, f64)> = Vec::new();
        let (mut done, mut at, mut along) = (0.0, a.at, Some(from));
        for (to, to_along, is_along) in stops.into_iter().rev() {
            let ends = along.zip(to_along).filter(|_| is_along);
            let passed = ends.map_or_else(Vec::new, |(from, to)| rim.corners(from, to));
            for p in passed.into_iter().map(|(p, _)| p).chain([to]) {
                done += distance(at, p);
                at = p;
                found.push((p, done / whole));
            }
            along = to_along;
        }
        found.pop();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::rectangle;

    /// The edge of a board of 20 × 10 with a slit of 1 × 6 from below, at 9.
    fn slit() -> Rim {
        Rim::new(vec![
            [0.0, 0.0],
            [9.0, 0.0],
            [9.0, 6.0],
            [10.0, 6.0],
            [10.0, 0.0],
            [20.0, 0.0],
            [20.0, 10.0],
            [0.0, 10.0],
        ])
    }

    #[test]
    fn a_way_along_a_wall_goes_straight_over_what_is_filled() {
        let rim = slit();
        let slit = rectangle([9.0, 0.0], [10.0, 6.0]);
        let filled = [Arc::new(Space::over(&[slit]))];
        let spans = Spans::new(&rim, &filled);
        let along = |p: Xy| rim.along_at(p, 1e-9).unwrap();
        let run = |ends: [Xy; 2]| spans.run(&rim, ends.map(along), f64::INFINITY).unwrap();
        let far = [[7.0, 0.0], [12.0, 0.0]];
        assert!((run(far) - 5.0).abs() < 1e-9);
        // From one side of the slit to the other, and out of it.
        assert!((run([[9.0, 1.0], [10.0, 4.0]]) - 10.0_f64.sqrt()).abs() < 1e-9);
        let out = 1.0_f64.hypot(3.0) + 2.0;
        assert!((run([[9.0, 3.0], [12.0, 0.0]]) - out).abs() < 1e-9);
        let far = far.map(along);
        let corners = spans.corners(&rim, far);
        assert_eq!(corners, [([9.0, 0.0], 0.4), ([10.0, 0.0], 0.6)]);
        assert_eq!(spans.run(&rim, far, 4.9), None, "no less than the limit");
        let bare = Spans::new(&rim, &[]).run(&rim, far, 100.0);
        assert!((bare.unwrap() - 17.0).abs() < 1e-9);
    }
}
