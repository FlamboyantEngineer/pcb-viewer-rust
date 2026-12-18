//! The copper graph of one net and the shortest-path search over it.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use super::delay::{DelayModel, heights_map};
use super::{LayerLength, NetLengths, PadToPad, Stub, pad_ref};
use crate::board::{Board, Track};
use crate::geometry::{Coord, Point, Shape};
use crate::layer::{Layer, LayerSpan};
use crate::outline::point_in_polygon;

/// Points closer than this (1 µm) are the same point.
const SNAP: f64 = 1_000.0;

/// Search cost of a leg per nanometre, relative to a track.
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
    /// Estimated delay, picoseconds.
    ps: f64,
    kind: EdgeKind,
}

#[derive(Debug, Clone, Copy)]
struct Node {
    layer: Layer,
    point: Point,
    /// The pad this node is the centre of.
    pad: Option<usize>,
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
    faces: HashMap<usize, Vec<Vec<Point>>>,
}

/// A track end, or a point where a track is split.
struct Split {
    t: f64,
    node: usize,
}

impl Graph {
    fn new(heights: &[(Layer, f64)]) -> Self {
        Self {
            nodes: Vec::new(),
            edges: Vec::new(),
            adj: Vec::new(),
            pad_nodes: HashMap::new(),
            faces: HashMap::new(),
            order: heights
                .iter()
                .enumerate()
                .map(|(i, (l, _))| (*l, i))
                .collect(),
        }
    }

    fn node(&mut self, layer: Layer, point: Point, pad: Option<usize>) -> usize {
        self.nodes.push(Node { layer, point, pad });
        self.adj.push(Vec::new());
        self.nodes.len() - 1
    }

    /// The track-end node at `point` on `layer`, shared with any end within [`SNAP`].
    fn end_node(&mut self, ends: &mut Vec<usize>, layer: Layer, point: Point) -> usize {
        if let Some(&n) = ends
            .iter()
            .find(|&&n| self.nodes[n].layer == layer && self.nodes[n].point.distance(point) <= SNAP)
        {
            return n;
        }
        let n = self.node(layer, point, None);
        ends.push(n);
        n
    }

    fn edge(&mut self, a: usize, b: usize, w: f64, ps: f64, kind: EdgeKind) {
        if a == b {
            return;
        }
        self.edges.push(Edge { a, b, w, ps, kind });
        let e = self.edges.len() - 1;
        self.adj[a].push(e);
        self.adj[b].push(e);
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
        let z = heights_map(heights);
        let via_ps = model.via_ps_per_nm();
        let layers_in = |span: LayerSpan| -> Vec<Layer> {
            heights
                .iter()
                .map(|(l, _)| *l)
                .filter(|l| span.contains(*l))
                .collect()
        };

        // Pads: a node at the centre on every copper layer, barrels between them.
        let mut pad_faces: Vec<(usize, Vec<Vec<Point>>)> = Vec::new();
        for &pi in pads {
            let pad = &board.pads[pi];
            let Some(span) = pad.copper else { continue };
            let plated = pad.drill.is_some_and(|d| d.plated);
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
                        .map(|p| p.outline.flatten(SNAP))
                        .collect();
                    pad_faces.push((n, rings));
                }
                column.push(n);
            }
            for w in column.windows(2) {
                let h = (z[&g.nodes[w[1]].layer] - z[&g.nodes[w[0]].layer]).abs();
                g.edge(w[0], w[1], h, h * via_ps, EdgeKind::PadBarrel(pi));
            }
            g.pad_nodes.insert(pi, column);
        }

        // Vias: a node on every spanned layer, barrels between them.
        let mut via_faces: Vec<(usize, Coord)> = Vec::new();
        for &vi in vias {
            let v = &board.vias[vi];
            let mut column = Vec::new();
            for layer in layers_in(v.span) {
                let n = g.node(layer, v.position, None);
                let reach = v.diameter_on(layer).unwrap_or(0).max(v.drill);
                via_faces.push((n, reach));
                column.push(n);
            }
            for w in column.windows(2) {
                let h = (z[&g.nodes[w[1]].layer] - z[&g.nodes[w[0]].layer]).abs();
                g.edge(w[0], w[1], h, h * via_ps, EdgeKind::ViaBarrel(vi));
            }
        }

        // Track ends.
        let mut ends = Vec::new();
        let mut track_ends = Vec::with_capacity(tracks.len());
        let mut end_width: HashMap<usize, Coord> = HashMap::new();
        for &ti in tracks {
            let t = &board.tracks[ti];
            let (s, e) = endpoints(&t.shape);
            let a = g.end_node(&mut ends, t.layer, s);
            let b = g.end_node(&mut ends, t.layer, e);
            track_ends.push((a, b));
            for n in [a, b] {
                end_width.entry(n).or_insert(t.width);
            }
        }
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
        let crossers: Vec<(usize, Option<Coord>)> = ends
            .iter()
            .map(|&n| (n, None))
            .chain(pad_faces.iter().map(|(n, _)| (*n, Some(0))))
            .chain(via_faces.iter().map(|&(n, reach)| (n, Some(reach))))
            .collect();
        for &(n, anchor) in &crossers {
            let (layer, p) = (g.nodes[n].layer, g.nodes[n].point);
            for (k, &ti) in tracks.iter().enumerate() {
                let t = &board.tracks[ti];
                let (a, b) = track_ends[k];
                if t.layer != layer || a == n || b == n {
                    continue;
                }
                let Some((param, on, dist)) = project(&t.shape, p) else {
                    continue;
                };
                let (pa, pb) = (g.nodes[a].point, g.nodes[b].point);
                let near_end = on.distance(pa) <= SNAP || on.distance(pb) <= SNAP;
                match anchor {
                    // A track end: inside the other track's copper.
                    None => {
                        if dist > t.width as f64 / 2.0 + SNAP {
                            continue;
                        }
                        if near_end {
                            let end = if p.distance(pa) <= p.distance(pb) {
                                a
                            } else {
                                b
                            };
                            let w = p.distance(g.nodes[end].point);
                            if !g.adj[n].iter().any(|&e| {
                                let e = g.edges[e];
                                (e.a == end || e.b == end) && e.kind == EdgeKind::Leg
                            }) {
                                let ps = leg(&end_width, n, layer, w);
                                g.edge(n, end, w, ps, EdgeKind::Leg);
                            }
                            continue;
                        }
                    }
                    // A pad centre: the centre line passes through the pad's copper.
                    Some(0) => {
                        let half = t.width as f64 / 2.0;
                        let inside = Self::faces_of(&pad_faces, n)
                            .is_some_and(|rings| touches(rings, on, half));
                        if !inside || near_end {
                            continue;
                        }
                    }
                    // A via centre: the centre line passes within its land.
                    Some(reach) => {
                        if near_end || dist > reach as f64 / 2.0 {
                            continue;
                        }
                    }
                }
                let node = if dist <= SNAP {
                    n
                } else {
                    let m = g.node(layer, on, None);
                    end_width.insert(m, t.width);
                    let ps = leg(&end_width, m, layer, dist);
                    g.edge(n, m, dist, ps, EdgeKind::Leg);
                    m
                };
                splits[k].push(Split { t: param, node });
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
                g.edge(w[0].node, w[1].node, len, len * per_nm, EdgeKind::Track(ti));
            }
        }

        // Legs: track ends inside (or within half their width of) pad or via copper, vias
        // inside pads.
        for &n in &ends {
            let (layer, p) = (g.nodes[n].layer, g.nodes[n].point);
            let half = end_width.get(&n).copied().unwrap_or(0) as f64 / 2.0;
            for (c, rings) in &pad_faces {
                if g.nodes[*c].layer == layer && touches(rings, p, half) {
                    let w = p.distance(g.nodes[*c].point);
                    let ps = leg(&end_width, n, layer, w);
                    g.edge(n, *c, w, ps, EdgeKind::Leg);
                }
            }
            for &(c, reach) in &via_faces {
                let d = p.distance(g.nodes[c].point);
                if g.nodes[c].layer == layer && d <= reach as f64 / 2.0 + half {
                    let ps = leg(&end_width, n, layer, d);
                    g.edge(n, c, d, ps, EdgeKind::Leg);
                }
            }
        }
        for &(c, _) in &via_faces {
            let (layer, p) = (g.nodes[c].layer, g.nodes[c].point);
            for (pc, rings) in &pad_faces {
                if g.nodes[*pc].layer == layer && touches(rings, p, 0.0) {
                    let w = p.distance(g.nodes[*pc].point);
                    let ps = leg(&end_width, c, layer, w);
                    g.edge(c, *pc, w, ps, EdgeKind::Leg);
                }
            }
        }
        g.faces = pad_faces.into_iter().collect();
        g
    }

    fn faces_of(faces: &[(usize, Vec<Vec<Point>>)], node: usize) -> Option<&Vec<Vec<Point>>> {
        faces.iter().find(|(n, _)| *n == node).map(|(_, r)| r)
    }

    /// Whether `node` lies inside the copper of one of `pads`' layer nodes on its layer.
    fn inside_pads(&self, node: usize, pads: &[usize]) -> bool {
        let (layer, p) = (self.nodes[node].layer, self.nodes[node].point);
        pads.iter().any(|&c| {
            self.nodes[c].layer == layer
                && self
                    .faces
                    .get(&c)
                    .is_some_and(|rings| rings.iter().any(|r| point_in_polygon(p, r)))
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
                // Legs cost more than copper so the search follows the tracks' centre lines
                // and only cuts across a pad where no track does.
                let nd = d + if edge.kind == EdgeKind::Leg {
                    edge.w * LEG_COST
                } else {
                    edge.w
                };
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
        let all_pad_nodes: Vec<usize> = self.pad_nodes.values().flatten().copied().collect();
        let (d, _) = self.dijkstra(&all_pad_nodes);
        for (i, v) in d.iter().enumerate() {
            reached[i] = v.is_finite();
        }
        let mut floating: Vec<usize> = self
            .edges
            .iter()
            .filter_map(|e| match e.kind {
                EdgeKind::Track(t) if !reached[e.a] => Some(t),
                _ => None,
            })
            .collect();
        floating.sort_unstable();
        floating.dedup();
        entry.floating_tracks = floating;

        let none = Vec::new();
        for (i, &a) in pads.iter().enumerate() {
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
                entry
                    .pairs
                    .push(self.pair(board, model, a, b, end, &prev, a_nodes, b_nodes));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pair(
        &self,
        board: &Board,
        model: &DelayModel,
        a: usize,
        b: usize,
        end: usize,
        prev: &[Option<usize>],
        a_nodes: &[usize],
        b_nodes: &[usize],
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

        let mut on_path = vec![false; self.edges.len()];
        let mut per_layer: BTreeMap<usize, (Layer, f64, f64)> = BTreeMap::new();
        let (mut planar, mut vertical) = (0.0, 0.0);
        let (mut planar_ps, mut vertical_ps) = (0.0, 0.0);
        let (mut vias, mut tracks) = (Vec::new(), Vec::new());
        for &e in &path_edges {
            on_path[e] = true;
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
        for &n in a_nodes {
            along.insert(n, 0.0);
        }
        for &e in &path_edges {
            let edge = self.edges[e];
            along.insert(edge.a, at[&edge.a]);
            along.insert(edge.b, at[&edge.b]);
        }
        for &n in b_nodes {
            along.insert(n, total);
        }

        let ends: Vec<usize> = a_nodes.iter().chain(b_nodes).copied().collect();
        let stubs = self.stubs(board, &on_path, &along, total, (a, b), &ends);
        let (die_a, ps_a) = model.die(&board.pads[a]);
        let (die_b, ps_b) = model.die(&board.pads[b]);
        let (die, die_ps) = (die_a + die_b, ps_a + ps_b);
        let (track_length, via_length) = (round(planar), round(vertical));
        PadToPad {
            from: pad_ref(board, a),
            to: pad_ref(board, b),
            length: track_length + via_length + die,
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

    /// Groups the edges reachable from the path but not on it into branches.
    fn stubs(
        &self,
        board: &Board,
        on_path: &[bool],
        along: &HashMap<usize, f64>,
        total: f64,
        (a, b): (usize, usize),
        ends: &[usize],
    ) -> Vec<Stub> {
        let mut seen = vec![false; self.edges.len()];
        let mut out = Vec::new();
        let mut roots: Vec<(usize, f64)> = along.iter().map(|(&n, &d)| (n, d)).collect();
        roots.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
        for (root, from_start) in roots {
            for &first in &self.adj[root] {
                if on_path[first] || seen[first] {
                    continue;
                }
                // Flood the branch without crossing path nodes.
                let mut stack = vec![first];
                seen[first] = true;
                let (mut planar, mut vertical) = (0.0, 0.0);
                let (mut tracks, mut vias, mut pads) = (Vec::new(), Vec::new(), Vec::new());
                let mut rejoins = false;
                // Copper lying wholly inside pad A or B (a track drawn across its own pad) is
                // part of the pad, not a stub.
                let mut inside = true;
                while let Some(e) = stack.pop() {
                    let edge = self.edges[e];
                    match edge.kind {
                        EdgeKind::Track(t) => {
                            planar += edge.w;
                            tracks.push(t);
                        }
                        EdgeKind::Leg => planar += edge.w,
                        EdgeKind::ViaBarrel(v) => {
                            vertical += edge.w;
                            vias.push(v);
                        }
                        EdgeKind::PadBarrel(_) => vertical += edge.w,
                    }
                    for n in [edge.a, edge.b] {
                        if inside && !ends.contains(&n) && !self.inside_pads(n, ends) {
                            inside = false;
                        }
                        if let Some(p) = self.nodes[n].pad
                            && p != a
                            && p != b
                        {
                            pads.push(p);
                        }
                        if along.contains_key(&n) {
                            if n != root {
                                rejoins = true;
                            }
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
                for v in [&mut tracks, &mut vias, &mut pads] {
                    v.sort_unstable();
                    v.dedup();
                }
                // Legs alone are no copper: a shortcut across a pad the path does not take,
                // unless they lead to another pad (a part placed on the line).
                if (inside || tracks.is_empty() && pads.is_empty()) && vertical == 0.0 {
                    continue;
                }
                let (track_length, via_length) = (round(planar), round(vertical));
                out.push(Stub {
                    length: track_length + via_length,
                    track_length,
                    via_length,
                    from_start: round(from_start),
                    from_end: round(total - from_start),
                    layer: self.nodes[root].layer,
                    tracks,
                    vias,
                    pads: pads.into_iter().map(|p| pad_ref(board, p)).collect(),
                    rejoins,
                });
            }
        }
        out
    }
}

fn round(v: f64) -> Coord {
    v.round() as Coord
}

/// Whether `p` lies inside one of `rings` or within `margin` of its edge.
fn touches(rings: &[Vec<Point>], p: Point, margin: f64) -> bool {
    rings.iter().any(|r| {
        point_in_polygon(p, r)
            || margin > 0.0
                && r.iter()
                    .zip(r.iter().cycle().skip(1))
                    .any(|(a, b)| segment_distance(p, *a, *b) <= margin + SNAP)
    })
}

fn segment_distance(p: Point, a: Point, b: Point) -> f64 {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = (((p.x - a.x) as f64 * dx + (p.y - a.y) as f64 * dy) / len2).clamp(0.0, 1.0);
    let (x, y) = (a.x as f64 + t * dx, a.y as f64 + t * dy);
    ((p.x as f64 - x).powi(2) + (p.y as f64 - y).powi(2)).sqrt()
}

/// Start and end of a track's centre line.
fn endpoints(shape: &Shape) -> (Point, Point) {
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

fn arc_point(center: Point, radius: Coord, degrees: f64) -> Point {
    let (s, c) = degrees.to_radians().sin_cos();
    Point::from_f64(
        center.x as f64 + radius as f64 * c,
        center.y as f64 + radius as f64 * s,
    )
}

/// Centre-line length of a track: segment length, or radius × sweep for an arc.
pub fn track_length(track: &Track) -> f64 {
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
            let (dx, dy) = ((end.x - start.x) as f64, (end.y - start.y) as f64);
            let len2 = dx * dx + dy * dy;
            if len2 == 0.0 {
                return Some((0.0, start, p.distance(start)));
            }
            let t = (((p.x - start.x) as f64 * dx + (p.y - start.y) as f64 * dy) / len2)
                .clamp(0.0, 1.0);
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
            let ang = ((p.y - center.y) as f64)
                .atan2((p.x - center.x) as f64)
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
