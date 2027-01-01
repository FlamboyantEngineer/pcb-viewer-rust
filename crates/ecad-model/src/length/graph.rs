//! The copper graph of one net and the shortest-path search over it.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

use super::delay::DelayModel;
use super::near::{Near, half};
use super::{LayerLength, MAX_STUB_PADS, NetLengths, PadToPad, Sets, Stub, pad_ref};
use crate::board::{Board, FlatRegion, Track};
use crate::geometry::{BBox, Coord, Point, Shape, arc_point};
use crate::layer::{Layer, LayerSpan};
use crate::plane2d::{Xy, between, length, less};

/// End points within one micrometre on a layer share a node.
const SNAP_NM: Coord = 1_000;
pub(super) const SNAP: f64 = SNAP_NM as f64;
type EndCells = HashMap<(Layer, Coord, Coord), Vec<usize>>;

/// Tracks (or vias) of one size that are joined to a track end or a via on them. Only copper
/// drawn in pieces far shorter than they are wide has more, and joining all of them would take
/// the square of their number. The nearest ones are kept, see [`NetLengths::joints_limited`].
pub(super) const MAX_JOINTS: usize = 32;

/// Stretches of a track inside a pad's copper that are looked at, nearest to the pad's centre
/// first, when the track passes the centre outside the copper.
const MAX_CROSSINGS: usize = 64;

/// Search cost per nanometre, relative to a track, of a leg that tracks may lead around: the
/// route follows the tracks' centre lines where it can.
const LEG_COST: f64 = 1.5;

/// Width assumed for a leg that starts at no track (a via inside a pad).
const REFERENCE_WIDTH: Coord = 200_000;

#[derive(Debug, Clone, Copy, PartialEq)]
enum EdgeKind {
    /// A piece of a track.
    Track(usize),
    /// A straight leg from a track end into the copper it joins.
    Leg,
    /// Vertical travel through a via barrel.
    ViaBarrel(usize),
    /// Vertical travel through a through-hole pad.
    PadBarrel(usize),
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    a: usize,
    b: usize,
    w: f64,
    /// Length as the search counts it.
    cost: f64,
    /// Estimated delay, picoseconds.
    ps: f64,
    kind: EdgeKind,
    /// The part of the track this piece covers, as fractions of its length.
    span: (f64, f64),
}

#[derive(Debug, Clone, Copy)]
struct Node {
    layer: Layer,
    point: Point,
    /// The pad this node is the centre of.
    pad: Option<usize>,
    /// How far copper reaches around the point: half a track's width or a via's radius.
    half: f64,
}

pub(super) struct Graph {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    adj: Vec<Vec<usize>>,
    /// Layer nodes of every pad of the net, by pad index.
    pad_nodes: HashMap<usize, Vec<usize>>,
    /// Stack position of every copper layer.
    order: HashMap<Layer, usize>,
    /// Copper outline of each pad layer node, flattened.
    faces: HashMap<usize, Vec<FlatRegion>>,
    /// Every track of the net with the node at its start.
    tracks: Vec<(usize, usize)>,
    /// Some point met more than [`MAX_JOINTS`] tracks or vias of one size.
    limited: bool,
}

/// A feature that can split a track on its layer.
#[derive(Clone, Copy)]
enum Anchor<'a> {
    End,
    Pad(&'a [FlatRegion]),
    Via(Coord),
}

/// A track end, or a point where a track is split.
struct Split {
    t: f64,
    node: usize,
}

/// A via's centre on one layer.
#[derive(Clone, Copy)]
struct Landing {
    node: usize,
    /// Diameter of the land, or of the hole where there is none.
    reach: Coord,
    /// Diameter of the land, zero where there is none.
    land: Coord,
}

impl Graph {
    fn new(heights: &[(Layer, f64)]) -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            adj: Vec::new(),
            pad_nodes: HashMap::new(),
            faces: HashMap::new(),
            tracks: Vec::new(),
            limited: false,
            order: heights
                .iter()
                .enumerate()
                .map(|(i, (l, _))| (*l, i))
                .collect(),
        }
    }

    fn node(&mut self, layer: Layer, point: Point, pad: Option<usize>) -> usize {
        self.nodes.push(Node {
            layer,
            point,
            pad,
            half: 0.0,
        });
        self.adj.push(Vec::new());
        self.nodes.len() - 1
    }

    /// The track-end node at `point` on `layer`, shared with any end within [`SNAP`].
    fn end_node(
        &mut self,
        cells: Option<&mut EndCells>,
        first: usize,
        layer: Layer,
        point: Point,
    ) -> usize {
        let Some(cells) = cells else {
            // Small nets need only a few comparisons, with no hash table.
            return (first..self.nodes.len())
                .find(|&n| {
                    self.nodes[n].layer == layer && self.nodes[n].point.distance(point) <= SNAP
                })
                .unwrap_or_else(|| self.node(layer, point, None));
        };
        // Only the containing cell and its neighbours can be in range.
        // Retain the first inserted node if multiple candidates qualify.
        let x = point.x.div_euclid(SNAP_NM);
        let y = point.y.div_euclid(SNAP_NM);
        let mut best: Option<usize> = None;
        for i in x - 1..=x + 1 {
            for j in y - 1..=y + 1 {
                if let Some(cell) = cells.get(&(layer, i, j)) {
                    for &n in cell {
                        if best.is_none_or(|earlier| n < earlier)
                            && self.nodes[n].point.distance(point) <= SNAP
                        {
                            best = Some(n);
                        }
                    }
                }
            }
        }
        if let Some(n) = best {
            return n;
        }
        let n = self.node(layer, point, None);
        cells.entry((layer, x, y)).or_default().push(n);
        n
    }

    fn edge(&mut self, a: usize, b: usize, w: f64, ps: f64, kind: EdgeKind) {
        if a == b {
            return;
        }
        self.edges.push(Edge {
            a,
            b,
            w,
            cost: w,
            ps,
            kind,
            span: (0.0, 1.0),
        });
        let e = self.edges.len() - 1;
        self.adj[a].push(e);
        self.adj[b].push(e);
    }

    /// Joins `a` and `b` with a straight leg, `direct` where no track leads around it.
    fn leg(&mut self, a: usize, b: usize, w: f64, ps: f64, direct: bool) {
        let first = self.edges.len();
        self.edge(a, b, w, ps, EdgeKind::Leg);
        if let Some(edge) = self.edges.get_mut(first).filter(|_| !direct) {
            edge.cost = w * LEG_COST;
        }
    }

    pub(super) fn build(
        board: &Board,
        heights: &[(Layer, f64)],
        model: &DelayModel,
        pads: &[usize],
        tracks: &[usize],
        vias: &[usize],
    ) -> Self {
        let mut g = Graph::new(heights);
        let z: HashMap<Layer, f64> = heights.iter().copied().collect();
        let via_ps = model.via_ps_per_nm();
        let layers_in = |span: LayerSpan| -> Vec<Layer> {
            heights
                .iter()
                .map(|(l, _)| *l)
                .filter(|l| span.contains(*l))
                .collect()
        };

        // Pads: a node at the centre on every copper layer, barrels between them.
        let mut pad_faces: Vec<(usize, Vec<FlatRegion>)> = Vec::new();
        for &pi in pads {
            let pad = &board.pads[pi];
            let Some(span) = pad.copper else { continue };
            let plated = pad.has_plated_hole();
            let mut column = Vec::new();
            for layer in layers_in(span) {
                let copper = pad.copper_on(layer);
                if copper.is_none() && !plated {
                    continue;
                }
                let n = g.node(layer, pad.position, Some(pi));
                if let Some(copper) = copper {
                    let rings = pad
                        .placed_polygons(&copper, 0)
                        .iter()
                        .map(|p| FlatRegion::new(p, SNAP))
                        .collect();
                    pad_faces.push((n, rings));
                }
                column.push(n);
            }
            // An unplated hole can have lands on both faces without joining them.
            if plated {
                for w in column.windows(2) {
                    let h = (z[&g.nodes[w[1]].layer] - z[&g.nodes[w[0]].layer]).abs();
                    g.edge(w[0], w[1], h, h * via_ps, EdgeKind::PadBarrel(pi));
                }
            }
            g.pad_nodes.insert(pi, column);
        }

        // Vias: a node on every spanned layer, barrels between them.
        let mut landings: Vec<Landing> = Vec::new();
        // Stacked microvias meet at a shared landing, even when no track
        // terminates there. Keep each barrel's identity and vertical length.
        let mut places = HashMap::new();
        for &vi in vias {
            let v = &board.vias[vi];
            let mut column = Vec::new();
            for layer in layers_in(v.span) {
                let index = *places.entry((layer, v.position)).or_insert_with(|| {
                    landings.push(Landing {
                        node: g.node(layer, v.position, None),
                        reach: 0,
                        land: 0,
                    });
                    landings.len() - 1
                });
                let at = &mut landings[index];
                let diameter = v.diameter_on(layer).unwrap_or(0);
                at.reach = at.reach.max(diameter).max(v.drill);
                if diameter > v.drill {
                    at.land = at.land.max(diameter);
                }
                g.nodes[at.node].half = half(at.reach);
                column.push(at.node);
            }
            for w in column.windows(2) {
                let h = (z[&g.nodes[w[1]].layer] - z[&g.nodes[w[0]].layer]).abs();
                g.edge(w[0], w[1], h, h * via_ps, EdgeKind::ViaBarrel(vi));
            }
        }

        // Both ends of each track, joined where they meet.
        let mut cells = (tracks.len() >= 32).then(EndCells::new);
        let first_end = g.nodes.len();
        let mut track_ends = Vec::with_capacity(tracks.len());
        // The tracks at every end node, by position in the net's list.
        let mut at_end: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut end_width: HashMap<usize, Coord> = HashMap::new();
        for (k, &ti) in tracks.iter().enumerate() {
            let t = &board.tracks[ti];
            let (s, e) = endpoints(&t.shape);
            let a = g.end_node(cells.as_mut(), first_end, t.layer, s);
            let b = g.end_node(cells.as_mut(), first_end, t.layer, e);
            track_ends.push((a, b));
            g.tracks.push((ti, a));
            for n in [a, b] {
                at_end.entry(n).or_default().push(k);
                // The widest round cap determines how far this junction
                // reaches, independently of the track order in the file.
                let width = end_width.entry(n).or_default();
                *width = (*width).max(t.width);
                g.nodes[n].half = half(*width);
            }
        }
        drop(cells);
        let ends = first_end..g.nodes.len();
        // Delay of a straight leg of length `w` from node `n` on `layer`.
        let leg = |end_width: &HashMap<usize, Coord>, n: usize, layer: Layer, w: f64| {
            let width = end_width.get(&n).copied().unwrap_or(REFERENCE_WIDTH);
            w * model.track_ps_per_nm(layer, width)
        };

        // Points that split a track: track ends that land on its copper (T-junctions), and
        // pad or via centres it runs across (a part placed on the line, a via on the way).
        let mut splits: Vec<Vec<Split>> = track_ends
            .iter()
            .map(|&(a, b)| vec![Split { t: 0.0, node: a }, Split { t: 1.0, node: b }])
            .collect();
        let crossers = ends
            .clone()
            .map(|n| (n, Anchor::End))
            .chain(pad_faces.iter().map(|(n, faces)| (*n, Anchor::Pad(faces))))
            .chain(landings.iter().map(|at| (at.node, Anchor::Via(at.reach))));
        let mut near_tracks = Near::new(tracks.iter().map(|&ti| {
            let t = &board.tracks[ti];
            (t.layer, t.shape.bbox(), half(t.width))
        }));
        // Ends that need no leg to each other: a straight track or an earlier leg joins them.
        let mut joined: HashSet<(usize, usize)> = tracks
            .iter()
            .zip(&track_ends)
            .filter(|(ti, _)| matches!(board.tracks[**ti].shape, Shape::Line { .. }))
            .map(|(_, &(a, b))| (a.min(b), a.max(b)))
            .collect();
        for (n, anchor) in crossers {
            let (layer, p) = (g.nodes[n].layer, g.nodes[n].point);
            // How far from `p` the copper that the anchor brings reaches, and how many tracks
            // it joins.
            let (reach, limit) = match anchor {
                Anchor::End => (0.0, MAX_JOINTS),
                Anchor::Pad(faces) => (reach_of(faces, p), usize::MAX),
                Anchor::Via(reach) => (half(reach), MAX_JOINTS),
            };
            let (hits, limited) = near_tracks.find(layer, p, reach, limit, |k| {
                let t = &board.tracks[tracks[k]];
                let (a, b) = track_ends[k];
                if a == n || b == n {
                    return None;
                }
                let (param, on, dist) = project(&t.shape, p)?;
                let joins = match anchor {
                    // A track end: inside the other track's copper.
                    Anchor::End => dist <= t.width as f64 / 2.0 + SNAP,
                    // Decided below, against the pad's outline.
                    Anchor::Pad(_) => true,
                    // A via land can meet the side of a trace. Use the same
                    // copper overlap test as for an end cap below.
                    Anchor::Via(reach) => dist <= f64::midpoint(reach as f64, t.width as f64),
                };
                joins.then_some((param, on, dist))
            });
            g.limited |= limited;
            for (k, (param, on, dist)) in hits {
                let t = &board.tracks[tracks[k]];
                let (a, b) = track_ends[k];
                let (pa, pb) = (g.nodes[a].point, g.nodes[b].point);
                let at_an_end = |on: Point| on.distance(pa) <= SNAP || on.distance(pb) <= SNAP;
                let mut joints = vec![(param, on, dist)];
                match anchor {
                    Anchor::End if at_an_end(on) => {
                        let end = if p.distance(pa) <= p.distance(pb) {
                            a
                        } else {
                            b
                        };
                        if joined.insert((n.min(end), n.max(end))) {
                            let w = p.distance(g.nodes[end].point);
                            let ps = leg(&end_width, n, layer, w);
                            g.leg(n, end, w, ps, false);
                        }
                        continue;
                    }
                    // A pad centre: the centre line passes through the pad's copper, here or
                    // further from the centre.
                    Anchor::Pad(faces) if !touches(faces, on, half(t.width)) => {
                        let (found, limited) = crossings(&t.shape, faces, p);
                        g.limited |= limited;
                        joints = found;
                    }
                    _ => {}
                }
                // An end in the copper of a pad or via gets its leg below.
                joints.retain(|(_, on, _)| !at_an_end(*on));
                for (t_on, on, dist) in joints {
                    let node = if dist <= SNAP {
                        n
                    } else {
                        let m = g.node(layer, on, None);
                        g.nodes[m].half = half(t.width);
                        end_width.insert(m, t.width);
                        let ps = leg(&end_width, m, layer, dist);
                        g.leg(n, m, dist, ps, false);
                        m
                    };
                    splits[k].push(Split { t: t_on, node });
                }
            }
        }
        for (k, &ti) in tracks.iter().enumerate() {
            let t = &board.tracks[ti];
            let total = track_length(t);
            let per_nm = model.track_ps_per_nm(t.layer, t.width);
            let list = &mut splits[k];
            list.sort_by(|x, y| x.t.total_cmp(&y.t));
            for w in list.windows(2) {
                let len = (w[1].t - w[0].t) * total;
                let first = g.edges.len();
                g.edge(w[0].node, w[1].node, len, len * per_nm, EdgeKind::Track(ti));
                if let Some(edge) = g.edges.get_mut(first) {
                    edge.span = (w[0].t, w[1].t);
                }
            }
        }

        // Legs: track ends inside (or within half their width of) pad or via copper, vias
        // whose lands overlap a pad or another via.
        let mut near_pads = Near::new(pad_faces.iter().map(|(n, faces)| {
            let points = faces.iter().flat_map(FlatRegion::rings).flatten();
            (g.nodes[*n].layer, points.copied().collect(), 0.0)
        }));
        let mut near_vias = Near::new(landings.iter().map(|at| {
            let node = g.nodes[at.node];
            (node.layer, BBox::from_iter([node.point]), node.half)
        }));
        for n in ends {
            let Node {
                layer,
                point: p,
                half,
                ..
            } = g.nodes[n];
            let (pads, _) = near_pads.find(layer, p, half, usize::MAX, |k| {
                touches(&pad_faces[k].1, p, half).then_some(pad_faces[k].0)
            });
            let (vias, limited) = near_vias.find(layer, p, half, MAX_JOINTS, |k| {
                let c = g.nodes[landings[k].node];
                (p.distance(c.point) <= c.half + half).then_some(landings[k].node)
            });
            g.limited |= limited;
            for (_, c) in pads.into_iter().chain(vias) {
                let centre = g.nodes[c].point;
                let w = p.distance(centre);
                // No track at this end comes closer to the centre, so none leads there.
                let direct = at_end[&n].iter().all(|&k| {
                    project(&board.tracks[tracks[k]].shape, centre)
                        .is_none_or(|(_, _, d)| d >= w - SNAP)
                });
                let ps = leg(&end_width, n, layer, w);
                g.leg(n, c, w, ps, direct);
            }
        }
        for (i, at) in landings.iter().enumerate() {
            let Node {
                layer, point: p, ..
            } = g.nodes[at.node];
            let margin = half(at.land);
            let (pads, _) = near_pads.find(layer, p, margin, usize::MAX, |k| {
                touches(&pad_faces[k].1, p, margin).then_some(pad_faces[k].0)
            });
            // The lands of two vias overlap, or they are one stack with rounded positions.
            let (vias, limited) = near_vias.find(layer, p, margin, MAX_JOINTS, |k| {
                let other = landings[k];
                (k != i
                    && p.distance(g.nodes[other.node].point)
                        <= (margin + half(other.land)).max(SNAP))
                .then_some(other.node)
            });
            g.limited |= limited;
            for (_, c) in pads.into_iter().chain(vias) {
                if joined.insert((at.node.min(c), at.node.max(c))) {
                    let w = p.distance(g.nodes[c].point);
                    let ps = leg(&end_width, at.node, layer, w);
                    g.leg(at.node, c, w, ps, false);
                }
            }
        }
        // Pads whose copper overlaps, such as a land that is drawn in two parts.
        for (i, (n, faces)) in pad_faces.iter().enumerate() {
            let Node {
                layer, point: p, ..
            } = g.nodes[*n];
            let (others, _) = near_pads.find(layer, p, reach_of(faces, p), usize::MAX, |k| {
                let (other, own) = &pad_faces[k];
                (k > i && overlap(faces, own)).then_some(*other)
            });
            for (_, other) in others {
                let w = p.distance(g.nodes[other].point);
                let ps = leg(&end_width, *n, layer, w);
                g.leg(*n, other, w, ps, false);
            }
        }
        g.faces = pad_faces.into_iter().collect();
        g
    }

    /// Whether `node` lies inside the copper of one of `pads`' layer nodes on its layer.
    fn inside_pads(&self, node: usize, pads: &[usize]) -> bool {
        self.in_pads(self.nodes[node].layer, self.nodes[node].point, pads)
    }

    /// Whether `p` lies inside the copper of one of `pads`' layer nodes on `layer`.
    fn in_pads(&self, layer: Layer, p: Point, pads: &[usize]) -> bool {
        pads.iter().any(|&c| {
            self.nodes[c].layer == layer
                && self
                    .faces
                    .get(&c)
                    .is_some_and(|faces| faces.iter().any(|f| f.contains_point(p)))
        })
    }

    /// Shortest distances from every node of `sources` (all at 0).
    fn dijkstra(&self, sources: &[usize]) -> (Vec<f64>, Vec<Option<usize>>) {
        #[derive(PartialEq)]
        struct Item(f64, usize);
        impl Eq for Item {}
        impl PartialOrd for Item {
            fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Item {
            fn cmp(&self, o: &Self) -> Ordering {
                o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
            }
        }
        let mut dist = vec![f64::INFINITY; self.nodes.len()];
        let mut prev = vec![None; self.nodes.len()];
        let mut heap = BinaryHeap::new();
        for &s in sources {
            dist[s] = 0.0;
            heap.push(Item(0.0, s));
        }
        while let Some(Item(d, n)) = heap.pop() {
            if d > dist[n] {
                continue;
            }
            for &e in &self.adj[n] {
                let edge = self.edges[e];
                let m = if edge.a == n { edge.b } else { edge.a };
                let nd = d + edge.cost;
                if nd < dist[m] {
                    dist[m] = nd;
                    prev[m] = Some(e);
                    heap.push(Item(nd, m));
                }
            }
        }
        (dist, prev)
    }

    pub(super) fn measure(
        &self,
        board: &Board,
        model: &DelayModel,
        pads: &[usize],
        entry: &mut NetLengths,
    ) {
        // Which edges reach a pad at all.
        let mut reached = vec![false; self.nodes.len()];
        // Floating copper only needs reachability, not distances or paths.
        let mut pending: Vec<usize> = self.pad_nodes.values().flatten().copied().collect();
        while let Some(node) = pending.pop() {
            if std::mem::replace(&mut reached[node], true) {
                continue;
            }
            for &index in &self.adj[node] {
                let edge = self.edges[index];
                let other = if node == edge.a { edge.b } else { edge.a };
                if !reached[other] {
                    pending.push(other);
                }
            }
        }
        // By the track's own node: a closed ring or a dot has no piece between two nodes.
        let mut floating: Vec<usize> = self
            .tracks
            .iter()
            .filter(|(_, node)| !reached[*node])
            .map(|(track, _)| *track)
            .collect();
        floating.sort_unstable();
        entry.joints_limited = self.limited;
        entry.floating_tracks = floating;

        let none = Vec::new();
        let with_stubs = pads.len() <= MAX_STUB_PADS;
        for (i, &a) in pads.iter().take(pads.len().saturating_sub(1)).enumerate() {
            let a_nodes = self.pad_nodes.get(&a).unwrap_or(&none);
            let (dist, prev) = self.dijkstra(a_nodes);
            for &b in &pads[i + 1..] {
                let b_nodes = self.pad_nodes.get(&b).unwrap_or(&none);
                let Some(&end) = b_nodes
                    .iter()
                    .filter(|&&n| dist[n].is_finite())
                    .min_by(|&&x, &&y| dist[x].total_cmp(&dist[y]))
                else {
                    entry.unrouted.push([pad_ref(board, a), pad_ref(board, b)]);
                    continue;
                };
                entry.pairs.push(self.pair(
                    board,
                    model,
                    (a, b),
                    (end, &prev),
                    (a_nodes, b_nodes),
                    with_stubs,
                ));
            }
        }
    }

    fn pair(
        &self,
        board: &Board,
        model: &DelayModel,
        (a, b): (usize, usize),
        // The node of B the search reached, and the search's tree.
        (end, prev): (usize, &[Option<usize>]),
        (a_nodes, b_nodes): (&[usize], &[usize]),
        with_stubs: bool,
    ) -> PadToPad {
        // Walk back from B.
        let mut path_edges = Vec::new();
        let mut n = end;
        while let Some(e) = prev[n] {
            path_edges.push(e);
            let edge = self.edges[e];
            n = if edge.a == n { edge.b } else { edge.a };
        }
        path_edges.reverse();
        // Real distance from A along the path (the search's costs weight legs).
        let mut at: HashMap<usize, f64> = HashMap::from([(n, 0.0)]);
        let mut cur = (n, 0.0);
        for &e in &path_edges {
            let edge = self.edges[e];
            let next = if edge.a == cur.0 { edge.b } else { edge.a };
            cur = (next, cur.1 + edge.w);
            at.insert(next, cur.1);
        }
        let total = cur.1;

        let mut per_layer: BTreeMap<usize, (Layer, f64, f64)> = BTreeMap::new();
        let (mut planar, mut vertical) = (0.0, 0.0);
        let (mut planar_ps, mut vertical_ps) = (0.0, 0.0);
        let (mut vias, mut tracks) = (Vec::new(), Vec::new());
        for &e in &path_edges {
            let edge = self.edges[e];
            match edge.kind {
                EdgeKind::Track(_) | EdgeKind::Leg => {
                    planar += edge.w;
                    planar_ps += edge.ps;
                    let layer = self.nodes[edge.a].layer;
                    let slot = per_layer
                        .entry(self.order.get(&layer).copied().unwrap_or(usize::MAX))
                        .or_insert((layer, 0.0, 0.0));
                    slot.1 += edge.w;
                    slot.2 += edge.ps;
                    if let EdgeKind::Track(t) = edge.kind
                        && tracks.last() != Some(&t)
                    {
                        tracks.push(t);
                    }
                }
                EdgeKind::ViaBarrel(v) => {
                    vertical += edge.w;
                    vertical_ps += edge.ps;
                    if vias.last() != Some(&v) {
                        vias.push(v);
                    }
                }
                EdgeKind::PadBarrel(_) => {
                    vertical += edge.w;
                    vertical_ps += edge.ps;
                }
            }
        }
        let stubs = if with_stubs {
            self.pair_stubs(board, (a, b), (a_nodes, b_nodes), &path_edges, &at, total)
        } else {
            Vec::new()
        };
        let (die_a, ps_a) = model.die(&board.pads[a]);
        let (die_b, ps_b) = model.die(&board.pads[b]);
        let (die, die_ps) = (die_a.saturating_add(die_b), ps_a + ps_b);
        let (track_length, via_length) = (round(planar), round(vertical));
        PadToPad {
            from: pad_ref(board, a),
            to: pad_ref(board, b),
            length: track_length.saturating_add(via_length).saturating_add(die),
            track_length,
            via_length,
            die_length: die,
            delay_ps: planar_ps + vertical_ps + die_ps,
            track_delay_ps: planar_ps,
            via_delay_ps: vertical_ps,
            die_delay_ps: die_ps,
            layers: per_layer
                .into_values()
                .map(|(layer, l, ps)| LayerLength {
                    layer,
                    length: round(l),
                    delay_ps: ps,
                })
                .collect(),
            vias,
            tracks,
            stubs,
        }
    }

    /// The branches off the path from A to B, given its edges and each path node's distance
    /// from A.
    fn pair_stubs(
        &self,
        board: &Board,
        (a, b): (usize, usize),
        (a_nodes, b_nodes): (&[usize], &[usize]),
        path_edges: &[usize],
        at: &HashMap<usize, f64>,
        total: f64,
    ) -> Vec<Stub> {
        let mut on_path = vec![false; self.edges.len()];
        for &e in path_edges {
            on_path[e] = true;
        }
        // Pad barrels of A and B are never path or stub.
        for (i, edge) in self.edges.iter().enumerate() {
            if let EdgeKind::PadBarrel(p) = edge.kind
                && (p == a || p == b)
            {
                on_path[i] = true;
            }
        }

        // Distance from A of every node on the path; A's and B's other layers count as their
        // ends.
        let mut along: HashMap<usize, f64> = HashMap::new();
        let mut tracks: HashMap<usize, Vec<usize>> = HashMap::new();
        for &n in a_nodes {
            along.insert(n, 0.0);
        }
        for &e in path_edges {
            let edge = self.edges[e];
            along.insert(edge.a, at[&edge.a]);
            along.insert(edge.b, at[&edge.b]);
            if let EdgeKind::Track(t) = edge.kind {
                for n in [edge.a, edge.b] {
                    tracks.entry(n).or_default().push(t);
                }
            }
        }
        for &n in b_nodes {
            along.insert(n, total);
        }

        let ends: Vec<usize> = a_nodes.iter().chain(b_nodes).copied().collect();
        let path = Path {
            along,
            tracks,
            ends: &ends,
        };
        self.stubs(board, &on_path, &path, total, (a, b))
    }

    /// Whether the piece of a track that `edge` stands for stays in copper that `within`
    /// accepts, judged at its middle and, for an arc, at its quarter points.
    fn runs_within(
        board: &Board,
        edge: &Edge,
        track: usize,
        within: impl Fn(Point) -> bool,
    ) -> bool {
        let shape = &board.tracks[track].shape;
        let at = |f: f64| along(shape, edge.span.0 + f * (edge.span.1 - edge.span.0));
        within(at(0.5))
            && (matches!(shape, Shape::Line { .. }) || within(at(0.25)) && within(at(0.75)))
    }

    /// Whether `node` touches the path at once: it is on it, or a leg joins it to it.
    fn meets(&self, path: &Path, node: usize) -> bool {
        path.along.contains_key(&node) || self.contacts(path, node).next().is_some()
    }

    /// The path's nodes that a leg joins to `node`.
    fn contacts(&self, path: &Path, node: usize) -> impl Iterator<Item = usize> {
        self.adj[node].iter().filter_map(move |&e| {
            let edge = self.edges[e];
            let other = if edge.a == node { edge.b } else { edge.a };
            (edge.kind == EdgeKind::Leg && path.along.contains_key(&other)).then_some(other)
        })
    }

    /// Whether a track piece between two nodes that touch the path stays on the path's tracks
    /// there, `margin` beyond half their width at most.
    fn on_path_copper(&self, board: &Board, path: &Path, edge: &Edge, margin: f64) -> bool {
        let EdgeKind::Track(track) = edge.kind else {
            return true;
        };
        let mut tracks: Vec<usize> = [edge.a, edge.b]
            .into_iter()
            .flat_map(|n| std::iter::once(n).chain(self.contacts(path, n)))
            .filter_map(|n| path.tracks.get(&n))
            .flatten()
            .copied()
            .collect();
        tracks.sort_unstable();
        tracks.dedup();
        Self::runs_within(board, edge, track, |p| {
            tracks.iter().any(|&t| {
                let t = &board.tracks[t];
                t.layer == board.tracks[track].layer
                    && project(&t.shape, p)
                        .is_some_and(|(_, _, d)| d <= half(t.width).max(margin) + SNAP)
            })
        })
    }

    /// Whether `edge` is part of pad A or B, or repeats a track of the path between them.
    fn inside(&self, board: &Board, path: &Path, edge: &Edge) -> bool {
        [edge.a, edge.b]
            .iter()
            .all(|n| path.ends.contains(n) || self.inside_pads(*n, path.ends))
            && match edge.kind {
                EdgeKind::Track(track) => {
                    let layer = board.tracks[track].layer;
                    Self::runs_within(board, edge, track, |p| self.in_pads(layer, p, path.ends))
                        || self.on_path_copper(board, path, edge, 0.0)
                }
                _ => true,
            }
    }

    /// Whether a branch leaves the path's copper and comes back to it elsewhere. A branch that
    /// starts in pieces shorter than the path is wide touches the path at each of them, which
    /// is still one place: the pieces between are on the path's copper too.
    fn rejoins(&self, board: &Board, path: &Path, branch: &[usize], sets: &mut Sets) -> bool {
        // Pieces off the path, with the ends of each that touch it.
        let mut off: Vec<(Edge, [bool; 2])> = Vec::new();
        let mut meets: HashMap<usize, bool> = HashMap::new();
        for &e in branch {
            let edge = self.edges[e];
            let ends =
                [edge.a, edge.b].map(|n| *meets.entry(n).or_insert_with(|| self.meets(path, n)));
            let on = ends == [true; 2]
                && match edge.kind {
                    EdgeKind::Leg => true,
                    EdgeKind::Track(t) => {
                        self.on_path_copper(board, path, &edge, half(board.tracks[t].width))
                    }
                    EdgeKind::ViaBarrel(_) | EdgeKind::PadBarrel(_) => false,
                };
            if on || ends == [false; 2] {
                sets.join(edge.a, edge.b);
            }
            if !on {
                off.push((edge, ends));
            }
        }
        // Where each connected part off the path touches it.
        let mut places: HashMap<usize, usize> = HashMap::new();
        let mut twice = false;
        for (edge, ends) in off {
            let (a, b) = (sets.find(edge.a), sets.find(edge.b));
            twice |= match ends {
                [true, true] => a != b,
                [true, false] => *places.entry(b).or_insert(a) != a,
                [false, true] => *places.entry(a).or_insert(b) != b,
                [false, false] => false,
            };
        }
        sets.part(meets.into_keys());
        twice
    }

    /// Groups the edges reachable from the path but not on it into branches.
    fn stubs(
        &self,
        board: &Board,
        on_path: &[bool],
        path: &Path,
        total: f64,
        (a, b): (usize, usize),
    ) -> Vec<Stub> {
        let mut seen = vec![false; self.edges.len()];
        let mut out = Vec::new();
        let mut roots: Vec<(usize, f64)> = path.along.iter().map(|(&n, &d)| (n, d)).collect();
        roots.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
        // Nodes joined by the copper counted so far, the path's from the start.
        let mut copper = Sets::new(self.nodes.len());
        for pair in roots.windows(2) {
            copper.join(pair[0].0, pair[1].0);
        }
        let mut contact = Sets::new(self.nodes.len());
        for (root, from_start) in roots {
            for &first in &self.adj[root] {
                if on_path[first] || seen[first] {
                    continue;
                }
                // Flood the branch without crossing path nodes.
                let mut stack = vec![first];
                seen[first] = true;
                let mut branch = Vec::new();
                while let Some(e) = stack.pop() {
                    branch.push(e);
                    for n in [self.edges[e].a, self.edges[e].b] {
                        if path.along.contains_key(&n) {
                            continue;
                        }
                        for &next in &self.adj[n] {
                            if !on_path[next] && !seen[next] {
                                seen[next] = true;
                                stack.push(next);
                            }
                        }
                    }
                }
                let (mut planar, mut vertical) = (0.0, 0.0);
                let (mut tracks, mut vias, mut pads) = (Vec::new(), Vec::new(), Vec::new());
                let mut legs = Vec::new();
                for &e in &branch {
                    let edge = self.edges[e];
                    match edge.kind {
                        EdgeKind::Track(t) => {
                            planar += edge.w;
                            tracks.push(t);
                        }
                        EdgeKind::Leg => legs.push(edge),
                        EdgeKind::ViaBarrel(v) => {
                            vertical += edge.w;
                            vias.push(v);
                        }
                        EdgeKind::PadBarrel(_) => vertical += edge.w,
                    }
                    if edge.kind != EdgeKind::Leg {
                        copper.join(edge.a, edge.b);
                    }
                    let ends = [edge.a, edge.b].map(|n| self.nodes[n].pad);
                    // Pads that overlap are one land, not a branch from one to the other.
                    if edge.kind != EdgeKind::Leg || ends.contains(&None) {
                        let ends = ends.into_iter().flatten();
                        pads.extend(ends.filter(|p| *p != a && *p != b));
                    }
                }
                // A leg adds length only where nothing shorter joins its ends already: pieces
                // that overlap each other or the path are not longer for it.
                legs.sort_by(|x, y| x.w.total_cmp(&y.w));
                for leg in legs {
                    if copper.join(leg.a, leg.b) {
                        planar += leg.w;
                    }
                }
                for v in [&mut tracks, &mut vias, &mut pads] {
                    v.sort_unstable();
                    v.dedup();
                }
                // Legs alone are no copper: a shortcut across a pad the path does not take,
                // unless they lead to another pad (a part placed on the line). Copper lying
                // wholly inside pad A or B (a track drawn across its own pad) is part of the
                // pad, not a stub.
                if vertical == 0.0
                    && (tracks.is_empty() && pads.is_empty()
                        || branch
                            .iter()
                            .all(|&e| self.inside(board, path, &self.edges[e])))
                {
                    continue;
                }
                let (track_length, via_length) = (round(planar), round(vertical));
                out.push(Stub {
                    length: track_length.saturating_add(via_length),
                    track_length,
                    via_length,
                    from_start: round(from_start),
                    from_end: round(total - from_start),
                    layer: self.nodes[root].layer,
                    tracks,
                    vias,
                    pads: pads.into_iter().map(|p| pad_ref(board, p)).collect(),
                    rejoins: self.rejoins(board, path, &branch, &mut contact),
                });
            }
        }
        out
    }
}

/// What [`Graph::stubs`] needs to know about the path from pad A to pad B.
struct Path<'a> {
    /// Distance from A of every node on the path. A's and B's other layers count as their ends.
    along: HashMap<usize, f64>,
    /// The path's tracks at each of its nodes.
    tracks: HashMap<usize, Vec<usize>>,
    /// The layer nodes of A and B.
    ends: &'a [usize],
}

fn round(v: f64) -> Coord {
    v.round() as Coord
}

/// A track end in a custom pad's void only touches copper if its width reaches the rim.
fn touches(faces: &[FlatRegion], p: Point, margin: f64) -> bool {
    faces.iter().any(|face| {
        face.contains_point(p)
            || margin > 0.0
                && face.rings().any(|r| {
                    r.iter()
                        .zip(r.iter().cycle().skip(1))
                        .any(|(a, b)| segment_distance(p, *a, *b) <= margin + SNAP)
                })
    })
}

/// How far from `p` the copper of a pad reaches.
fn reach_of(faces: &[FlatRegion], p: Point) -> f64 {
    let points = faces.iter().flat_map(FlatRegion::rings).flatten();
    points.map(|v| v.distance(p)).fold(0.0, f64::max) + SNAP
}

/// Whether the copper of two pads overlaps or touches.
fn overlap(a: &[FlatRegion], b: &[FlatRegion]) -> bool {
    let edges = |faces: &[FlatRegion]| -> Vec<[Xy; 2]> {
        let rings = faces.iter().flat_map(FlatRegion::rings);
        let edges = rings.flat_map(|r| r.iter().zip(r.iter().cycle().skip(1)));
        let at = |p: &Point| [p.x as f64, p.y as f64];
        edges.map(|(from, to)| [at(from), at(to)]).collect()
    };
    let starts_in = |a: &[FlatRegion], b: &[FlatRegion]| {
        let mut starts = a.iter().filter_map(|face| face.rings().next()?.first());
        starts.any(|p| touches(b, *p, 0.0))
    };
    let meet = || {
        let theirs = edges(b);
        edges(a).into_iter().any(|own| {
            let mut theirs = theirs.iter();
            theirs.any(|other| {
                let [from, to] = between(own, *other);
                length(less(from, to)) <= SNAP
            })
        })
    };
    starts_in(a, b) || starts_in(b, a) || meet()
}

fn delta(end: Coord, start: Coord) -> f64 {
    (i128::from(end) - i128::from(start)) as f64
}

fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = (delta(b.x, a.x), delta(b.y, a.y));
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = ((delta(p.x, a.x) * dx + delta(p.y, a.y) * dy) / len2).clamp(0.0, 1.0);
    let (x, y) = (a.x as f64 + t * dx, a.y as f64 + t * dy);
    ((p.x as f64 - x).powi(2) + (p.y as f64 - y).powi(2)).sqrt()
}

/// Start and end of a track's centre line.
pub(crate) fn endpoints(shape: &Shape) -> (Point, Point) {
    match *shape {
        Shape::Line { start, end } => (start, end),
        Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => (
            arc_point(center, radius, start_angle),
            arc_point(center, radius, start_angle + sweep),
        ),
        _ => {
            let c = shape.bbox().center();
            (c, c)
        }
    }
}

/// The point of the centre line at the fraction `t` of its length.
fn along(shape: &Shape, t: f64) -> Point {
    if let Shape::Arc {
        center,
        radius,
        start_angle,
        sweep,
    } = *shape
    {
        return arc_point(center, radius, start_angle + t * sweep);
    }
    let (a, b) = endpoints(shape);
    Point::from_f64(
        a.x as f64 + t * delta(b.x, a.x),
        a.y as f64 + t * delta(b.y, a.y),
    )
}

/// The stretches of the centre line in a pad's copper, for a track that passes the centre `p`
/// outside the copper. Of each, the point closest to `p`: (fraction along the track, point,
/// distance). The flag tells that there were more than [`MAX_CROSSINGS`] places to look at.
fn crossings(shape: &Shape, faces: &[FlatRegion], p: Point) -> (Vec<(f64, Point, f64)>, bool) {
    let mut cuts = vec![0.0, 1.0];
    for ring in faces.iter().flat_map(FlatRegion::rings) {
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            intersections(shape, *a, *b, &mut cuts);
        }
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup();
    let nearest = project(shape, p).map_or(0.0, |(t, ..)| t);
    // Between two cuts the line is wholly inside or wholly outside.
    let mut parts: Vec<(f64, Point, f64, f64)> = cuts
        .windows(2)
        .map(|w| {
            [nearest.clamp(w[0], w[1]), w[0], w[1]]
                .map(|t| {
                    let on = along(shape, t);
                    (t, on, p.distance(on), f64::midpoint(w[0], w[1]))
                })
                .into_iter()
                .fold((0.0, p, f64::INFINITY, 0.0), |best, next| {
                    if next.2 < best.2 { next } else { best }
                })
        })
        .collect();
    parts.sort_by(|x, y| x.2.total_cmp(&y.2).then(x.0.total_cmp(&y.0)));
    let limited = parts.len() > MAX_CROSSINGS;
    parts.truncate(MAX_CROSSINGS);
    parts.retain(|(.., middle)| {
        let middle = along(shape, *middle);
        faces.iter().any(|f| f.contains_point(middle))
    });
    let found = parts.into_iter().map(|(t, on, d, _)| (t, on, d)).collect();
    (found, limited)
}

/// Adds the fractions along the centre line at which it meets the segment from `a` to `b`.
fn intersections(shape: &Shape, a: Point, b: Point, out: &mut Vec<f64>) {
    let (ex, ey) = (delta(b.x, a.x), delta(b.y, a.y));
    let unit = 0.0..=1.0;
    match *shape {
        Shape::Line { start, end } => {
            let (dx, dy) = (delta(end.x, start.x), delta(end.y, start.y));
            let (ax, ay) = (delta(a.x, start.x), delta(a.y, start.y));
            let cross = dx * ey - dy * ex;
            // Not a number for parallel lines, which is in no range.
            let (t, u) = ((ax * ey - ay * ex) / cross, (ax * dy - ay * dx) / cross);
            if unit.contains(&t) && unit.contains(&u) {
                out.push(t);
            }
        }
        Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => {
            // |a + u e| = radius, around the arc's centre.
            let (ax, ay) = (delta(a.x, center.x), delta(a.y, center.y));
            let (r, len2) = (radius as f64, ex * ex + ey * ey);
            let middle = -(ax * ex + ay * ey) / len2;
            let off = (r * r - (ax + middle * ex).powi(2) - (ay + middle * ey).powi(2)) / len2;
            for u in [middle - off.sqrt(), middle + off.sqrt()] {
                if !unit.contains(&u) {
                    continue;
                }
                let angle = (ay + u * ey).atan2(ax + u * ex).to_degrees();
                let travelled = ((angle - start_angle) * sweep.signum()).rem_euclid(360.0);
                let t = travelled / sweep.abs();
                if unit.contains(&t) {
                    out.push(t);
                }
            }
        }
        _ => {}
    }
}

/// Only defined centre lines can form edges. In particular a negative
/// radius must never give the undirected shortest-path search a negative cost.
pub(super) fn routable(track: &Track) -> bool {
    match track.shape {
        Shape::Line { .. } => true,
        Shape::Arc {
            radius,
            start_angle,
            sweep,
            ..
        } => {
            radius > 0
                && start_angle.is_finite()
                && (start_angle + sweep).is_finite()
                && (radius as f64 * sweep.to_radians()).is_finite()
        }
        _ => false,
    }
}

/// Centre-line length of a track: segment length, or radius × sweep for an arc.
/// Invalid centre lines have zero length.
pub fn track_length(track: &Track) -> f64 {
    if !routable(track) {
        return 0.0;
    }
    match track.shape {
        Shape::Line { start, end } => start.distance(end),
        Shape::Arc { radius, sweep, .. } => radius as f64 * sweep.abs().to_radians(),
        _ => 0.0,
    }
}

/// The closest point of the centre line to `p`: (fraction along the track, point, distance).
fn project(shape: &Shape, p: Point) -> Option<(f64, Point, f64)> {
    match *shape {
        Shape::Line { start, end } => {
            let (dx, dy) = (delta(end.x, start.x), delta(end.y, start.y));
            let len2 = dx * dx + dy * dy;
            if len2 == 0.0 {
                return Some((0.0, start, p.distance(start)));
            }
            let t = ((delta(p.x, start.x) * dx + delta(p.y, start.y) * dy) / len2).clamp(0.0, 1.0);
            let on = Point::from_f64(start.x as f64 + t * dx, start.y as f64 + t * dy);
            Some((t, on, p.distance(on)))
        }
        Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } => {
            if sweep == 0.0 {
                return None;
            }
            let ang = delta(p.y, center.y)
                .atan2(delta(p.x, center.x))
                .to_degrees();
            // Angle travelled from the start in the sweep's direction, in [0, 360).
            let rel = ((ang - start_angle) * sweep.signum()).rem_euclid(360.0);
            let span = sweep.abs();
            let t = if rel <= span {
                rel / span
            } else if rel - span < 360.0 - rel {
                1.0
            } else {
                0.0
            };
            let on = arc_point(center, radius, start_angle + t * sweep);
            Some((t, on, p.distance(on)))
        }
        _ => None,
    }
}
