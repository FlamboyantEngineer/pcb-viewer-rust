//! The shortest way over the surfaces of several bodies: along their faces, and from one to the other where
//! they touch or are no farther apart than what a way bridges.
//!
//! The way is searched among places on the edges of the triangles, with straight lines over each triangle
//! between them. Places are then added where the way is, closer and closer, until it gets no shorter.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ops::ControlFlow;

use crate::math::{IDENTITY, add, cross, distance, dot, lerp, normalize, scaled, sub};
use crate::nearest::{Box3, Soup, V3, apart, around, normal_of, on_triangle, pairs_within};

use super::Halt;
use super::air::{is_between, near_both, parts_of, sampled};
use super::skin::{Place, Skin};
use super::sleeve::{Sleeve, Spot};

/// Surfaces that are this near to each other touch, millimetres.
pub(super) const TOUCH: f64 = 0.05;
/// The same where copper lies exactly on its board and nothing else is there.
pub(super) const ON_SURFACE: f64 = 1e-4;
/// Where a place is moved no further, millimetres.
const FINEST: f64 = 1e-6;
/// Places that are this near to each other are one, millimetres.
const GRAIN: f64 = 1e-5;
/// What the sum of the parts of a line can differ from its length, millimetres.
const ROUNDING: f64 = 1e-10;
/// How much shorter a way has to be to be another one, millimetres.
const GAIN: f64 = 1e-9;
/// The most rounds in which the corners of a way are moved.
const ROUNDS: usize = 200;
/// What a round has to gain of the length to be followed by one as large.
const WORTH: f64 = 3e-7;
/// The most places of a first search. With more, they are set farther apart.
const MOST: usize = 300_000;
/// The most places that are each joined with all others of their flat part.
const MOST_WIDE: usize = 6000;
/// How much longer than the way that is known one may be before its places are moved, as a part of it.
const DETOUR: f64 = 2e-3;

/// A surface that a way can run over.
pub(super) struct Ground<'a> {
    pub skin: &'a Skin,
    /// Whether it is of a board. What covers a surface takes it away, but the face of a board stays: what stands
    /// on it is a joint that a way goes through.
    pub is_board: bool,
    /// How far over it lies what stands on it, millimetres: on the copper, the solder mask and the paste of a board.
    pub coat: f64,
}

/// What two ends and the ground between them are.
pub(super) struct Land<'a> {
    pub grounds: Vec<Ground<'a>>,
    /// The bodies that hide what is inside them and stop a jump.
    pub solids: Vec<&'a Skin>,
    pub ends: [&'a Soup; 2],
    /// The same without the copper on faces of boards.
    pub off_faces: [&'a Soup; 2],
    /// How near to each other surfaces touch, millimetres.
    pub touch: f64,
    /// The widest gap that a way crosses, at least `touch`.
    pub reach: f64,
    pub halt: Halt<'a>,
}

/// A corner of a way, and what it runs over from there: the index of a ground, or `None` over a gap.
pub(super) type Stop = (V3, Option<usize>);

struct Node {
    at: V3,
    ground: usize,
    place: Place,
    /// The cost to come from the first end, and to go to the second, over a gap or none.
    ends: [f64; 2],
    /// The least to the second end.
    ahead: f64,
}

/// A way that was found.
struct Way {
    cost: f64,
    stops: Vec<Stop>,
    corners: Vec<(usize, Place, V3)>,
}

/// A place on a wall.
#[derive(Clone, Copy)]
struct Roll {
    node: u32,
    spot: Spot,
}

#[derive(Default)]
struct Graph {
    nodes: Vec<Node>,
    /// The places on each triangle, or on each flat part when it is [`Self::is_wide`].
    on: HashMap<(usize, u32), Vec<u32>>,
    /// Whether all places of a flat part are joined with each other, and not only those of a triangle. That is for
    /// a few places.
    is_wide: bool,
    /// Over gaps and joints.
    links: HashMap<u32, Vec<(u32, f64)>>,
    /// The places on each wall, by ground and index in [`Skin::sleeves`]. A way between two of them goes around the
    /// bends of the wall, in a straight line when that is unrolled. There are too many pairs to keep.
    rolls: HashMap<(usize, usize), Vec<Roll>>,
    /// The walls that a place is on.
    spots: HashMap<u32, Vec<(usize, Spot)>>,
    /// The number of each place, or the limit up to which no way comes by it.
    known: HashMap<(usize, Place, [i64; 3]), Result<u32, f64>>,
    /// Places that are this near to each other are one, millimetres.
    grain: f64,
    /// How many places ways go by when it is [`Self::is_wide`].
    count: usize,
}

/// A place of a way, with the wall that it is reached around.
type Step = (u32, Option<usize>);

#[derive(PartialEq)]
struct Open(f64, u32);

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

impl Land<'_> {
    /// The widest gap that a way crosses from a surface to an end.
    fn reach_of(&self, ground: usize) -> f64 {
        self.reach.max(self.touch + self.grounds[ground].coat)
    }

    /// The same between two surfaces.
    fn reach_between(&self, a: usize, b: usize) -> f64 {
        let coats = self.grounds[a].coat + self.grounds[b].coat;
        self.reach.max(self.touch + coats)
    }

    /// Whether nothing is in the way of a jump over a gap.
    fn is_free(&self, from: V3, to: V3) -> bool {
        distance(from, to) <= self.touch || !self.solids.iter().any(|s| s.stops(from, to))
    }

    /// The place of an end that is within reach of `p` on a surface, with the distance.
    fn end_at(&self, end: usize, ground: usize, p: V3) -> Option<(f64, V3)> {
        let near = self.ends[end].nearest_to(p, self.reach_of(ground))?;
        self.is_free(p, near.b).then_some((near.distance, near.b))
    }

    fn is_hidden(&self, ground: usize, p: V3) -> bool {
        !self.grounds[ground].is_board && self.solids.iter().any(|s| s.hides(p, self.touch))
    }

    /// A place on the edge or the corner that it is within `grain` of.
    fn settled(&self, (ground, place, at): (usize, Place, V3), grain: f64) -> (Place, V3) {
        let skin = self.grounds[ground].skin;
        let (edge, at) = match place {
            Place::Face(t) => {
                let near = skin.edges_of[t as usize].into_iter().find_map(|e| {
                    let [a, b] = skin.ends(e);
                    let p = on_line(at, a, b);
                    (distance(p, at) <= grain).then_some((e, p))
                });
                let Some(near) = near else {
                    return (place, at);
                };
                near
            }
            Place::Edge(e) => (e, at),
            Place::Corner(_) => return (place, at),
        };
        let ends = skin.edges[edge as usize].ends.into_iter();
        let mut ends = ends.zip(skin.ends(edge));
        let near = ends.find(|(_, p)| distance(*p, at) <= grain);
        near.map_or((Place::Edge(edge), at), |(c, p)| (Place::Corner(c), p))
    }

    /// Adds a place when a way of less than `limit` can come by it.
    fn put(
        &self,
        graph: &mut Graph,
        (ground, place, at): (usize, Place, V3),
        limit: f64,
    ) -> Option<u32> {
        let (place, at) = self.settled((ground, place, at), graph.grain);
        let key = (ground, place, at.map(|v| (v / graph.grain).round() as i64));
        match graph.known.get(&key) {
            Some(Ok(number)) => return Some(*number),
            Some(Err(least)) if limit <= *least => return None,
            Some(Err(_)) | None => {}
        }
        let Some((ends, ahead)) = self.least(ground, at, limit) else {
            graph.known.insert(key, Err(limit));
            return None;
        };
        let number = graph.nodes.len() as u32;
        graph.known.insert(key, Ok(number));
        let node = Node {
            at,
            ground,
            place,
            ends,
            ahead,
        };
        for part in self.parts_at(&node, graph.is_wide) {
            graph.on.entry((ground, part)).or_default().push(number);
        }
        graph.nodes.push(node);
        Some(number)
    }

    /// The cost from a place to each end over a gap or none, and the least to the second end. `None` when no way of less
    /// than `limit` comes there.
    fn least(&self, ground: usize, at: V3, limit: f64) -> Option<([f64; 2], f64)> {
        let second = self.ends[1].nearest_to(at, limit)?;
        let first = self.ends[0].nearest_to(at, limit - second.distance)?;
        if self.is_hidden(ground, at) {
            return None;
        }
        let reach = self.reach_of(ground);
        let ends = [&first, &second].map(|near| {
            let is_end = near.distance <= reach && self.is_free(at, near.b);
            if is_end { near.distance } else { f64::INFINITY }
        });
        Some((ends, second.distance))
    }

    /// The triangles that a place is on.
    fn triangles_at<'s>(&'s self, node: &'s Node) -> &'s [u32] {
        self.grounds[node.ground].skin.triangles_at(&node.place)
    }

    /// The triangles that a place is on, or the flat parts of the surface.
    fn parts_at(&self, node: &Node, is_flat: bool) -> Vec<u32> {
        let triangles = self.triangles_at(node);
        if !is_flat {
            return triangles.to_vec();
        }
        let flat_of = &self.grounds[node.ground].skin.flat_of;
        let mut parts: Vec<u32> = triangles.iter().map(|t| flat_of[*t as usize]).collect();
        parts.sort_unstable();
        parts.dedup();
        parts
    }

    /// Whether two places are on one flat part.
    fn is_level(&self, a: &Node, b: &Node) -> bool {
        let flat_of = &self.grounds[a.ground].skin.flat_of;
        let theirs = self.triangles_at(b);
        let is_part = |t: &u32| {
            let part = flat_of[*t as usize];
            theirs.iter().any(|t| flat_of[*t as usize] == part)
        };
        a.ground == b.ground && self.triangles_at(a).iter().any(is_part)
    }

    /// Whether the straight line between two places of one flat part is a way.
    fn is_straight(&self, a: &Node, b: &Node) -> bool {
        let ground = &self.grounds[a.ground];
        ground.skin.is_flat_between(a.at, b.at) && !self.is_covered(ground, a.at, b.at)
    }

    /// Whether a line over a surface goes through another body.
    fn is_covered(&self, ground: &Ground<'_>, a: V3, b: V3) -> bool {
        !ground.is_board
            && (self.solids.iter()).any(|s| !std::ptr::eq(*s, ground.skin) && s.stops(a, b))
    }

    /// Whether an edge has a triangle on one side only, as where two parts of a face meet in different corners.
    fn is_loose(&self, node: &Node) -> bool {
        let skin = self.grounds[node.ground].skin;
        let loose = |e: &u32| skin.edges[*e as usize].triangles.len() == 1;
        match node.place {
            Place::Corner(c) => skin.around[c as usize]
                .iter()
                .any(|t| skin.edges_of[*t as usize].iter().any(loose)),
            Place::Edge(e) => loose(&e),
            Place::Face(_) => false,
        }
    }

    /// Joins a place with those of other surfaces next to it.
    fn link(&self, graph: &mut Graph, from: u32, limit: f64) {
        let node = &graph.nodes[from as usize];
        let (at, own) = (node.at, node.ground);
        let is_loose = self.is_loose(node);
        for (other, ground) in self.grounds.iter().enumerate() {
            let skin = ground.skin;
            if other == own {
                if is_loose {
                    self.join_seam(graph, from, limit);
                }
                continue;
            }
            let reach = self.reach_between(own, other);
            if apart(&skin.bounds(), &(at, at)) > reach * reach {
                continue;
            }
            let Some(near) = skin.soup.nearest_to(at, reach) else {
                continue;
            };
            if self.is_free(at, near.b) {
                let place = Place::Face(near.triangle_b as u32);
                if let Some(to) = self.put(graph, (other, place, near.b), limit) {
                    graph.join(from, to);
                }
            }
        }
    }

    /// Joins a place on a loose edge with the triangles of the same surface that it touches.
    fn join_seam(&self, graph: &mut Graph, from: u32, limit: f64) {
        let node = &graph.nodes[from as usize];
        let (at, own) = (node.at, node.ground);
        let skin = self.grounds[own].skin;
        let mine = self.triangles_at(node).to_vec();
        let mut met = Vec::new();
        let end: ControlFlow<()> = skin.soup.search(
            |b| apart(b, &(at, at)) <= self.touch * self.touch,
            |t, i| {
                let q = on_triangle(at, t);
                if !mine.contains(&(i as u32)) && distance(at, q) <= self.touch {
                    met.push((i as u32, q));
                }
                ControlFlow::Continue(())
            },
        );
        debug_assert!(end.is_continue(), "nothing above ends the search");
        for (t, q) in met {
            if let Some(to) = self.put(graph, (own, Place::Face(t), q), limit) {
                graph.join(from, to);
            }
        }
    }

    /// Places on all edges that a way of less than `limit` can cross, `step` apart, and where surfaces meet. `None` when
    /// more than `most` count. `is_wide` leaves out those where no way bends and that are neither on an end nor a joint.
    fn first(&self, step: f64, limit: f64, is_wide: bool, most: usize) -> Option<Graph> {
        let mut graph = Graph::new(step, is_wide);
        let is_near = |b: &Box3| {
            let [a, c] = self.ends.map(|e| e.bounds().map_or(0.0, |e| apart(b, &e)));
            a.sqrt() + c.sqrt() < limit
        };
        for (g, ground) in self.grounds.iter().enumerate() {
            let skin = ground.skin;
            if !is_near(&skin.bounds()) {
                continue;
            }
            let mut is_met = vec![false; skin.edges.len()];
            let end: ControlFlow<()> = skin.soup.search(
                |b| is_between(self.ends, b, limit),
                |_, t| {
                    for e in skin.edges_of[t] {
                        is_met[e as usize] = true;
                    }
                    ControlFlow::Continue(())
                },
            );
            debug_assert!(end.is_continue(), "nothing above ends the search");
            let mut kept = vec![false; skin.corners.len()];
            for (e, edge) in skin.edges.iter().enumerate().filter(|(e, _)| is_met[*e]) {
                if graph.nodes.len() > MOST || self.halt.is_set() {
                    return None;
                }
                let line = skin.ends(e as u32);
                if is_wide && !self.can_bend(g, e as u32) && !self.is_joint(g, line) {
                    continue;
                }
                let parts = parts_of(line, step);
                near_both(self.ends, line, parts, limit, &mut |i, p| {
                    let corner = match i {
                        0 => Some(edge.ends[0]),
                        i if i == parts => Some(edge.ends[1]),
                        _ => None,
                    };
                    let place = match corner {
                        Some(c) if std::mem::replace(&mut kept[c as usize], true) => return,
                        Some(c) => Place::Corner(c),
                        None => Place::Edge(e as u32),
                    };
                    self.put(&mut graph, (g, place, p), limit);
                });
            }
        }
        // What follows takes long and only adds to them.
        if is_wide && graph.nodes.iter().filter(|n| self.is_kept(n)).count() > most {
            return None;
        }
        for from in 0..graph.nodes.len() as u32 {
            if self.halt.is_set() {
                return None;
            }
            self.link(&mut graph, from, limit);
        }
        self.land_on(&mut graph, step, limit);
        self.meet(&mut graph, step, limit);
        if self.halt.is_set() {
            return None;
        }
        if is_wide {
            self.thin_out(&mut graph);
        }
        self.roll_out(&mut graph);
        (graph.nodes.len() <= MOST && graph.count() <= most).then_some(graph)
    }

    /// Whether ways bend at a place or begin there.
    fn is_kept(&self, node: &Node) -> bool {
        let skin = self.grounds[node.ground].skin;
        let is_bend = !skin.is_level(node.place) && !skin.is_upright(node.place);
        is_bend || node.is_end()
    }

    /// Whether a way can bend at places inside an edge. Around the upright edges of a wall the places at its top and its
    /// bottom are joined directly.
    fn can_bend(&self, ground: usize, edge: u32) -> bool {
        let skin = self.grounds[ground].skin;
        let place = Place::Edge(edge);
        !skin.is_level(place) && !skin.is_upright(place)
    }

    /// Whether a line on a surface comes near to an end or to another surface.
    fn is_joint(&self, ground: usize, [a, b]: [V3; 2]) -> bool {
        let (middle, half) = (lerp(a, b, 0.5), distance(a, b) / 2.0);
        let reach = half + self.reach_of(ground);
        let around = around([a, b]);
        self.ends.iter().any(|end| end.is_within(middle, reach))
            || self.grounds.iter().enumerate().any(|(other, of)| {
                let reach = self.reach_between(ground, other);
                other != ground && apart(&of.skin.bounds(), &around) <= reach * reach
            })
    }

    /// Leaves out the places where no way bends and that are neither on an end nor a joint.
    fn thin_out(&self, graph: &mut Graph) {
        let is_kept: Vec<bool> = (graph.nodes.iter().zip(0..))
            .map(|(node, n)| self.is_kept(node) || graph.links.contains_key(&n))
            .collect();
        for places in graph.on.values_mut() {
            places.retain(|n| is_kept[*n as usize]);
        }
        graph.count = is_kept.iter().filter(|k| **k).count();
    }

    /// Finds the places on each wall that ways around its bends can go between.
    fn roll_out(&self, graph: &mut Graph) {
        for (node, number) in graph.nodes.iter().zip(0..) {
            let skin = self.grounds[node.ground].skin;
            if skin.is_level(node.place) && !node.is_end() {
                continue;
            }
            for (sleeve, spot) in skin.spots(node.at) {
                let roll = Roll { node: number, spot };
                let rolls = graph.rolls.entry((node.ground, sleeve)).or_default();
                rolls.push(roll);
                graph.spots.entry(number).or_default().push((sleeve, spot));
            }
        }
    }

    /// Adds the places where the edges of an end lie on a surface: a way begins there and not in the middle.
    fn land_on(&self, graph: &mut Graph, step: f64, limit: f64) {
        let places =
            |of: [&Soup; 2], other: usize| sampled(of[1 - other], self.ends[other], step, limit);
        let all = [places(self.ends, 0), places(self.ends, 1)].concat();
        let off_faces = self.off_faces;
        let off_faces = [places(off_faces, 0), places(off_faces, 1)].concat();
        for (g, ground) in self.grounds.iter().enumerate() {
            if self.halt.is_set() {
                return;
            }
            // The copper of a board has its outline among the edges of the face already.
            for &p in if ground.is_board { &off_faces } else { &all } {
                if let Some(near) = ground.skin.soup.nearest_to(p, self.reach_of(g)) {
                    let place = Place::Face(near.triangle_b as u32);
                    self.put(graph, (g, place, near.b), limit);
                }
            }
        }
    }

    /// Adds the places where the triangles of two surfaces, or of one and an end, touch, and places along the
    /// lines where they cross, which need not be an edge of either.
    fn meet(&self, graph: &mut Graph, step: f64, limit: f64) {
        let off_faces = self.off_faces.map(|s| (s, s.places()));
        let all = self.ends.map(|s| (s, s.places()));
        for (g, ground) in self.grounds.iter().enumerate() {
            let own = &ground.skin.soup;
            for (end, places) in if ground.is_board { &off_faces } else { &all } {
                if self.halt.is_set() {
                    return;
                }
                let mut met = Vec::new();
                let done: ControlFlow<()> = pairs_within(
                    own,
                    &IDENTITY,
                    end,
                    &IDENTITY,
                    self.touch + ground.coat,
                    |n| {
                        let t = n.triangle_a as u32;
                        met.push((t, n.a));
                        if let Some(line) = crossing(
                            &ground.skin.triangle(n.triangle_a as u32),
                            &end.at(places[n.triangle_b]),
                        ) {
                            near_both(self.ends, line, parts_of(line, step), limit, &mut |_, p| {
                                met.push((t, p));
                            });
                        }
                        ControlFlow::Continue(())
                    },
                );
                debug_assert!(done.is_continue(), "nothing above ends the search");
                let mut taken = HashSet::new();
                for (t, p) in met {
                    if taken.insert((ground.skin.flat_of[t as usize], cell_of(p, step))) {
                        self.put(graph, (g, Place::Face(t), p), limit);
                    }
                }
            }
            for (h, other) in self.grounds.iter().enumerate().skip(g + 1) {
                if self.halt.is_set() {
                    return;
                }
                let mut met = Vec::new();
                let theirs = &other.skin.soup;
                let touch = self.touch + ground.coat + other.coat;
                let done: ControlFlow<()> =
                    pairs_within(own, &IDENTITY, theirs, &IDENTITY, touch, |n| {
                        let on = (n.triangle_a as u32, n.triangle_b as u32);
                        met.push((on, n.a, n.b));
                        if let Some(line) = crossing(
                            &ground.skin.triangle(n.triangle_a as u32),
                            &other.skin.triangle(n.triangle_b as u32),
                        ) {
                            near_both(self.ends, line, parts_of(line, step), limit, &mut |_, p| {
                                met.push((on, p, p));
                            });
                        }
                        ControlFlow::Continue(())
                    });
                debug_assert!(done.is_continue(), "nothing above ends the search");
                let mut taken = HashSet::new();
                for ((t, u), p, q) in met {
                    let parts = [(ground, t), (other, u)].map(|(g, t)| g.skin.flat_of[t as usize]);
                    if !taken.insert((parts, cell_of(p, step))) {
                        continue;
                    }
                    let a = self.put(graph, (g, Place::Face(t), p), limit);
                    let b = self.put(graph, (h, Place::Face(u), q), limit);
                    if let Some((a, b)) = a.zip(b) {
                        graph.join(a, b);
                    }
                }
            }
        }
    }

    /// The shortest way of less than `limit` over the surfaces, with its length. `is_known` tells that there is one of
    /// the length `limit`, so that one that is only a little shorter counts too.
    pub fn shortest(&self, limit: f64, is_known: bool) -> Option<(f64, Vec<Stop>)> {
        let mut best: Option<Way> = None;
        let mut most = limit;
        let mut size = most;
        for parts in [8.0, 24.0, 48.0] {
            let step = (size / parts).max(2e-3);
            let Some((graph, step)) = self.at_most(MOST, [step, size], most, false) else {
                break;
            };
            let found = graph.shortest(self, most);
            let found = found.map(|(cost, way)| self.way(&graph, cost, &way));
            let Some(way) = found else {
                if best.is_some() {
                    break;
                }
                continue;
            };
            let way = self.tighten(way, step, step / 4.0);
            let before = best.as_ref().map(|b| b.cost);
            if before.is_none_or(|b| way.cost < b) {
                most = way.cost;
                size = most;
                best = Some(way);
            }
        }
        // The steps of this search can hide a way that is only a little shorter than `limit` or than the best. What
        // they add to a way goes down with their square.
        for ([finest, widest], detour) in [([48.0, 4.0], DETOUR), ([192.0, 96.0], DETOUR / 4.0)] {
            let known = best.as_ref().map_or(limit, |b| b.cost);
            let steps = [finest, widest].map(|parts| (known / parts).max(2e-3));
            if (is_known || best.is_some())
                && known.is_finite()
                && let Some(way) = self.around_corners(known, steps, known * (1.0 + detour))
            {
                best = Some(way);
            }
        }
        let best = best?;
        let step = (best.cost / 48.0).max(2e-3);
        let best = self.tighten(best, step, FINEST);
        Some((best.cost, best.stops))
    }

    /// Looks for a way shorter than one of the length `known`, on another side of a corner. In a flat part, a way has
    /// bends only where that ends, so all places inside are left out and each of the others is joined with all that it
    /// can be seen from. Only so little is as near to both ends as the way that is known that this can be done. `limit`
    /// is for a way whose places are still to be moved.
    fn around_corners(&self, known: f64, steps: [f64; 2], limit: f64) -> Option<Way> {
        let (near, step) = self.at_most(MOST_WIDE, steps, limit, true)?;
        let (cost, way) = near.shortest(self, limit)?;
        let way = self.tighten(self.way(&near, cost, &way), step, step / 4.0);
        (way.cost < known).then_some(way)
    }

    /// The places of [`Self::first`] with the first of the steps, or a wider one up to the second when they are more than
    /// `most`, and that step. `None` when they are too many even so.
    fn at_most(
        &self,
        most: usize,
        [mut step, widest]: [f64; 2],
        limit: f64,
        is_wide: bool,
    ) -> Option<(Graph, f64)> {
        loop {
            if let Some(graph) = self.first(step, limit, is_wide, most) {
                return Some((graph, step));
            }
            step *= 2.0;
            if step > widest || self.halt.is_set() {
                return None;
            }
        }
    }

    fn way(&self, graph: &Graph, cost: f64, way: &[Step]) -> Way {
        let nodes = way.iter().map(|(n, _)| &graph.nodes[*n as usize]);
        Way {
            cost,
            stops: self.stops(graph, way),
            corners: nodes.map(|n| (n.ground, n.place, n.at)).collect(),
        }
    }

    /// Moves the corners of a way by less and less, down to `finest`, until it gets no shorter.
    fn tighten(&self, mut best: Way, step: f64, finest: f64) -> Way {
        let mut step = step / 2.0;
        for _ in 0..ROUNDS {
            if step < finest || self.halt.is_set() {
                break;
            }
            let mut near = Graph::new(step, true);
            for corner in &best.corners {
                self.scatter(&mut near, corner, step, best.cost);
            }
            for from in 0..near.nodes.len() as u32 {
                self.link(&mut near, from, best.cost + step);
            }
            self.roll_out(&mut near);
            let found = near.shortest(self, best.cost - GAIN);
            let found = found.map(|(cost, way)| self.way(&near, cost, &way));
            let Some(way) = found else {
                step /= 2.0;
                continue;
            };
            let gain = best.cost - way.cost;
            best = way;
            if gain < (step / 1000.0).max(WORTH * best.cost) {
                step /= 2.0;
            }
        }
        best
    }

    /// Adds a corner of a way and places around it.
    fn scatter(&self, graph: &mut Graph, corner: &(usize, Place, V3), step: f64, limit: f64) {
        let &(ground, place, at) = corner;
        let limit = limit + 4.0 * step;
        let skin = self.grounds[ground].skin;
        self.put(graph, *corner, limit);
        let along = |edge: u32, at: V3| {
            let [a, b] = skin.ends(edge);
            let long = distance(a, b);
            let here = distance(a, at);
            let moved = [-2.0, -1.0, 1.0, 2.0].map(|by| here + by * step);
            let moved = moved.into_iter().filter(move |to| *to > 0.0 && *to < long);
            let moved = moved.map(move |to| (Place::Edge(edge), lerp(a, b, to / long)));
            let ends = skin.edges[edge as usize].ends.into_iter().zip([a, b]);
            let ends = ends.filter(move |(_, p)| distance(*p, at) <= 2.0 * step);
            moved.chain(ends.map(|(c, p)| (Place::Corner(c), p)))
        };
        let beside = |edge: u32| {
            let [a, b] = skin.ends(edge);
            on_line(at, a, b)
        };
        let mut places: Vec<(Place, V3)> = Vec::new();
        match place {
            Place::Edge(e) => places.extend(along(e, at)),
            Place::Corner(c) => {
                let fan = skin.around[c as usize].iter();
                let mut edges: Vec<u32> = fan.flat_map(|t| skin.edges_of[*t as usize]).collect();
                edges.sort_unstable();
                edges.dedup();
                for e in edges {
                    places.extend(along(e, beside(e)));
                }
            }
            Place::Face(t) => {
                for e in skin.edges_of[t as usize] {
                    let q = beside(e);
                    if distance(q, at) <= 2.0 * step {
                        places.push((Place::Edge(e), q));
                        places.extend(along(e, q));
                    }
                }
            }
        }
        self.around_joint(graph, corner, step, limit);
        for (place, p) in places {
            self.put(graph, (ground, place, p), limit);
        }
    }

    /// Adds places beside one where a way goes to another surface: on the triangles, and on the line where the
    /// two surfaces meet.
    fn around_joint(&self, graph: &mut Graph, corner: &(usize, Place, V3), step: f64, limit: f64) {
        let &(ground, place, at) = corner;
        let skin = self.grounds[ground].skin;
        let others = (self.grounds.iter().enumerate())
            .filter(|(i, _)| *i != ground)
            .map(|(i, g)| (&g.skin.soup, self.reach_between(ground, i)));
        let others: Vec<(&Soup, f64)> = others
            .chain(self.ends.map(|e| (e, self.reach_of(ground))))
            .filter(|(s, reach)| s.is_within(at, reach + step))
            .collect();
        if others.is_empty() {
            return;
        }
        for &t in skin.triangles_at(&place) {
            let corners = skin.triangle(t);
            let u = normalize(sub(corners[1], corners[0]));
            let normal = normalize(cross(u, sub(corners[2], corners[0])));
            let v = cross(normal, u);
            for i in 0..8 {
                let (sin, cos) = (f64::from(i) * std::f64::consts::FRAC_PI_4).sin_cos();
                let p = add(at, add(scaled(u, cos * step), scaled(v, sin * step)));
                self.put(
                    graph,
                    (ground, Place::Face(t), on_triangle(p, &corners)),
                    limit,
                );
                for (other, reach) in &others {
                    let reach = reach + 2.0 * step;
                    if let Some((t, p)) = on_both(&skin.soup, other, p, reach) {
                        self.put(graph, (ground, Place::Face(t), p), limit);
                    }
                }
            }
        }
    }

    /// The corners of a way with what it runs over after each.
    fn stops(&self, graph: &Graph, way: &[Step]) -> Vec<Stop> {
        let mut stops: Vec<Stop> = Vec::new();
        let node = |n: u32| &graph.nodes[n as usize];
        if let Some(&(first, _)) = way.first()
            && let Some((gap, p)) = self.end_at(0, node(first).ground, node(first).at)
            && gap > 0.0
        {
            stops.push((p, None));
        }
        for (i, &(n, _)) in way.iter().enumerate() {
            let (at, ground) = (node(n).at, node(n).ground);
            let Some(&(next, sleeve)) = way.get(i + 1) else {
                stops.push((at, None));
                break;
            };
            let Some(sleeve) = sleeve else {
                let is_jump = graph.is_link(n, next);
                stops.push((at, (!is_jump).then_some(ground)));
                continue;
            };
            stops.push((at, Some(ground)));
            let wall = &self.grounds[ground].skin.sleeves[sleeve];
            if let Some((a, b)) = wall.spot(at).zip(wall.spot(node(next).at)) {
                let bends = wall.bends(a, b).into_iter();
                stops.extend(bends.map(|p| (p, Some(ground))));
            }
        }
        if let Some(&(last, _)) = way.last()
            && let Some((gap, p)) = self.end_at(1, node(last).ground, node(last).at)
            && gap > 0.0
        {
            stops.push((p, None));
        }
        stops
    }
}

/// Places in one cell are so near to each other that one of them does for a first search with places `step` apart.
fn cell_of(p: V3, step: f64) -> [i64; 3] {
    p.map(|v| (v / step * 16.0).round() as i64)
}

/// The place of a surface near `p` that is also as near as can be to another one.
fn on_both(own: &Soup, other: &Soup, p: V3, reach: f64) -> Option<(u32, V3)> {
    let mut p = p;
    let mut triangle = None;
    for _ in 0..6 {
        let there = other.nearest_to(p, reach)?.b;
        let here = own.nearest_to(there, reach)?;
        triangle = Some(here.triangle_b as u32);
        let is_settled = distance(p, here.b) < FINEST;
        p = here.b;
        if is_settled {
            break;
        }
    }
    Some((triangle?, p))
}

/// The point of a line between two points nearest to another one.
pub(super) fn on_line(p: V3, a: V3, b: V3) -> V3 {
    let way = sub(b, a);
    let whole = dot(way, way);
    if whole <= 0.0 {
        return a;
    }
    lerp(a, b, (dot(sub(p, a), way) / whole).clamp(0.0, 1.0))
}

/// The line that two triangles have in common when they cross.
fn crossing(a: &[V3; 3], b: &[V3; 3]) -> Option<[V3; 2]> {
    let mut ends: Vec<V3> = Vec::new();
    for (of, through) in [(a, b), (b, a)] {
        let normal = normal_of(through)?;
        for i in 0..3 {
            let (p, q) = (of[i], of[(i + 1) % 3]);
            let [up, down] = [p, q].map(|p| dot(sub(p, through[0]), normal));
            if (up > 0.0) == (down > 0.0) {
                continue;
            }
            let at = lerp(p, q, up / (up - down));
            if distance(at, on_triangle(at, through)) <= FINEST {
                ends.push(at);
            }
        }
    }
    let first = *ends.first()?;
    let far = |p: &V3, q: &V3| distance(first, *p).total_cmp(&distance(first, *q));
    let last = ends.into_iter().max_by(far)?;
    (distance(first, last) > FINEST).then_some([first, last])
}

impl Node {
    /// Whether a way can begin or end here.
    fn is_end(&self) -> bool {
        self.ends.iter().any(|e| e.is_finite())
    }
}

impl Graph {
    /// For places that are `step` apart.
    fn new(step: f64, is_wide: bool) -> Self {
        Self {
            is_wide,
            grain: (step / 16.0).clamp(1e-8, GRAIN),
            ..Self::default()
        }
    }

    fn count(&self) -> usize {
        if self.is_wide {
            self.count
        } else {
            self.nodes.len()
        }
    }

    fn join(&mut self, a: u32, b: u32) {
        if a == b {
            return;
        }
        // Each place may have been moved a little, so their distance is not that of the points they were made for.
        let cost = distance(self.nodes[a as usize].at, self.nodes[b as usize].at);
        self.links.entry(a).or_default().push((b, cost));
        self.links.entry(b).or_default().push((a, cost));
    }

    /// Whether the way between two places goes over a gap or a joint.
    fn is_link(&self, a: u32, b: u32) -> bool {
        self.nodes[a as usize].ground != self.nodes[b as usize].ground
            || self
                .links
                .get(&a)
                .is_some_and(|l| l.iter().any(|(to, _)| *to == b))
    }

    /// The shortest way from one end to the other that costs less than `limit`.
    fn shortest(&self, land: &Land<'_>, limit: f64) -> Option<(f64, Vec<Step>)> {
        let mut cost = vec![f64::INFINITY; self.nodes.len()];
        let mut from: Vec<Option<Step>> = vec![None; self.nodes.len()];
        let mut is_done = vec![false; self.nodes.len()];
        let mut open = BinaryHeap::new();
        for (n, node) in self.nodes.iter().enumerate() {
            if node.ends[0] + node.ahead < limit {
                cost[n] = node.ends[0];
                open.push(Open(cost[n] + node.ahead, n as u32));
            }
        }
        let mut best = (limit, None);
        while let Some(Open(least, n)) = open.pop() {
            if least >= best.0 || land.halt.is_set() {
                break;
            }
            if std::mem::replace(&mut is_done[n as usize], true) {
                continue;
            }
            let node = &self.nodes[n as usize];
            let here = cost[n as usize];
            if here + node.ends[1] < best.0 {
                best = (here + node.ends[1], Some(n));
            }
            // Straight on from the place before, where that is in the same plane: the edges on the way there are
            // no bends then.
            let before = from[n as usize].map(|(b, _)| b);
            let before = before.filter(|b| !self.is_wide && !self.is_link(*b, n));
            for part in land.parts_at(node, self.is_wide) {
                for &to in self.on.get(&(node.ground, part)).into_iter().flatten() {
                    let next = &self.nodes[to as usize];
                    // Places in line with each other are no corners, though their sum can be less by a rounding.
                    let is_worth = |whole: f64, cost: &[f64]| {
                        whole + ROUNDING < cost[to as usize] && whole + next.ahead < best.0
                    };
                    if to == n || is_done[to as usize] {
                        continue;
                    }
                    let through = here + distance(node.at, next.at);
                    let mut found = None;
                    if let Some(b) = before {
                        let start = &self.nodes[b as usize];
                        let whole = cost[b as usize] + distance(start.at, next.at);
                        if is_worth(whole, &cost)
                            && land.is_level(start, next)
                            && land.is_straight(start, next)
                        {
                            found = Some((whole, b));
                        }
                    }
                    if found.is_none()
                        && is_worth(through, &cost)
                        && if self.is_wide {
                            land.is_straight(node, next)
                        } else {
                            !land.is_covered(&land.grounds[node.ground], node.at, next.at)
                        }
                    {
                        found = Some((through, n));
                    }
                    if let Some((whole, by)) = found {
                        cost[to as usize] = whole;
                        from[to as usize] = Some((by, None));
                        open.push(Open(whole + next.ahead, to));
                    }
                }
            }
            let links = self.links.get(&n).into_iter().flatten();
            let mut further: Vec<(u32, f64, Option<usize>)> =
                links.map(|(to, way)| (*to, *way, None)).collect();
            for &(sleeve, spot) in self.spots.get(&n).into_iter().flatten() {
                let wall = &land.grounds[node.ground].skin.sleeves[sleeve];
                let rolls = self.rolls.get(&(node.ground, sleeve));
                for roll in rolls.into_iter().flatten().filter(|r| r.node != n) {
                    let to = &self.nodes[roll.node as usize];
                    // An end is no farther from a place on it than from another one and the way between the two.
                    let is_idle =
                        (0..2).any(|i| node.ends[i].is_finite() && to.ends[i].is_finite());
                    let is_along = !wall.is_spanned() && Sleeve::is_level(spot, roll.spot);
                    if is_idle || is_along && !self.is_wide {
                        continue;
                    }
                    let most = cost[roll.node as usize].min(best.0 - to.ahead) - here;
                    if let Some(long) = wall.length(spot, roll.spot, most) {
                        further.push((roll.node, long, Some(sleeve)));
                    }
                }
            }
            for (to, way, sleeve) in further {
                let t = to as usize;
                let whole = here + way;
                if whole + ROUNDING < cost[t] && whole + self.nodes[t].ahead < best.0 {
                    cost[t] = whole;
                    from[t] = Some((n, sleeve));
                    open.push(Open(whole + self.nodes[t].ahead, to));
                }
            }
        }
        let last = best.1?;
        let mut way = vec![(last, from[last as usize].and_then(|f| f.1))];
        while let Some((before, _)) = way.last().and_then(|n| from[n.0 as usize]) {
            way.push((before, from[before as usize].and_then(|f| f.1)));
        }
        way.reverse();
        Some((best.0, way))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;

    /// PV-SPACE-5.6
    #[test]
    fn each_place_is_there_once_and_their_number_is_limited() {
        let of = |mesh: &Mesh| -> Vec<[V3; 3]> {
            let corner = |i: &u32| mesh.positions[*i as usize].map(f64::from);
            let all = mesh.indices.as_chunks::<3>().0.iter();
            all.map(|t| t.each_ref().map(corner)).collect()
        };
        let skin = Skin::solid(&of(&Mesh::block("", [0.0; 3], [20.0, 10.0, 2.0]))).unwrap();
        // Posts through the block, with walls that lie on those of its faces many times over.
        let post = |x: f64| {
            let circle = (0..40).map(|i| {
                let (sin, cos) = (f64::from(i) * std::f64::consts::PI / 20.0).sin_cos();
                [x + 0.3 * cos, 5.0 + 0.3 * sin]
            });
            let mut mesh = Mesh::new("", 0);
            mesh.prism(&[circle.collect()], 0.0, 2.0);
            Soup::new(of(&mesh))
        };
        let ends = [post(5.0), post(15.0)];
        let ends = [&ends[0], &ends[1]];
        let land = Land {
            grounds: vec![Ground {
                skin: &skin,
                is_board: true,
                coat: 0.0,
            }],
            solids: vec![&skin],
            ends,
            off_faces: ends,
            touch: TOUCH,
            reach: TOUCH,
            halt: Halt::default(),
        };
        let limit = 12.0;
        let graph = land.first(0.2, limit, false, MOST).unwrap();
        for (i, a) in graph.nodes.iter().enumerate() {
            let is_same = |b: &Node| distance(a.at, b.at) < GRAIN / 2.0;
            assert!(!graph.nodes[..i].iter().any(is_same), "{:?} twice", a.at);
        }
        let (graph, step) = land.at_most(500, [0.1, 3.2], limit, true).unwrap();
        assert!(graph.count() <= 500 && step > 0.1, "{}", graph.count());
        assert!(land.at_most(10, [0.1, 0.2], limit, true).is_none());
    }
}
