//! The copper graph of one net and the shortest-path search over it.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, HashMap};

use super::delay::{DelayModel, heights_map};
use super::{LayerLength, MAX_STUB_PADS, NetLengths, PadToPad, Stub, pad_ref};
use crate::board::{Board, FlatRegion, Track};
use crate::geometry::{Coord, Point, Shape};
use crate::layer::{Layer, LayerSpan};

/// End points within one micrometre on a layer share a node.
const SNAP_NM: Coord = 1_000;
const SNAP: f64 = SNAP_NM as f64;
type EndCells = HashMap<(Layer, Coord, Coord), Vec<usize>>;

/// Nets with at least this many tracks look up the tracks near a point in a grid.
const GRID_TRACKS: usize = 32;

/// Grid cells one track may cover before it is tested against every point instead (a long
/// track among short ones).
const MAX_TRACK_CELLS: i128 = 64;

/// Grid cells one lookup may scan before it tests every track instead (a large pad).
const MAX_QUERY_CELLS: i128 = 4_096;

/// Margin around a track's box beyond its half width: the snap distance of the end test, the
/// flattening tolerance of an arc's box and rounding, with room to spare.
const CELL_SLACK: f64 = 4.0 * SNAP;

#[cfg(test)]
thread_local! {
    /// Centre-line projections made on this thread, to test how the graph build scales.
    pub(super) static PROJECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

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
    faces: HashMap<usize, Vec<FlatRegion>>,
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

/// The net's tracks by grid cell and layer, so that a point is only projected onto the tracks
/// whose copper can be near it. Every track a point can touch is found: a track is filed under
/// every cell its box, grown by half its width and [`CELL_SLACK`], overlaps.
struct TrackCells {
    cell: f64,
    cells: HashMap<(Layer, i64, i64), Vec<usize>>,
    /// Tracks, by position in the net's list, that are tested against every point.
    always: Vec<usize>,
}

impl TrackCells {
    fn new(board: &Board, tracks: &[usize]) -> Option<Self> {
        if tracks.len() < GRID_TRACKS {
            return None;
        }
        // About one track per cell: the mean extent of a track and its width.
        let sum: f64 = tracks
            .iter()
            .map(|&ti| {
                let t = &board.tracks[ti];
                let b = t.shape.bbox();
                b.width().max(b.height()) as f64 + t.width.max(0) as f64
            })
            .sum();
        let cell = (sum / tracks.len() as f64).max(10.0 * SNAP);
        if !cell.is_finite() {
            return None;
        }
        let mut grid = Self {
            cell,
            cells: HashMap::new(),
            always: Vec::new(),
        };
        for (k, &ti) in tracks.iter().enumerate() {
            let t = &board.tracks[ti];
            let b = t.shape.bbox();
            let grow = t.width.max(0) as f64 / 2.0 + CELL_SLACK;
            let range = (!b.is_empty())
                .then(|| {
                    grid.range(
                        (b.min.x as f64 - grow, b.min.y as f64 - grow),
                        (b.max.x as f64 + grow, b.max.y as f64 + grow),
                        MAX_TRACK_CELLS,
                    )
                })
                .flatten();
            let Some((xs, ys)) = range else {
                grid.always.push(k);
                continue;
            };
            for i in xs {
                for j in ys.clone() {
                    grid.cells.entry((t.layer, i, j)).or_default().push(k);
                }
            }
        }
        Some(grid)
    }

    /// The cells covering a box, unless there are more than `limit`.
    fn range(
        &self,
        min: (f64, f64),
        max: (f64, f64),
        limit: i128,
    ) -> Option<(std::ops::RangeInclusive<i64>, std::ops::RangeInclusive<i64>)> {
        let index = |v: f64| (v / self.cell).floor() as i64;
        let (x0, y0, x1, y1) = (index(min.0), index(min.1), index(max.0), index(max.1));
        let count = (i128::from(x1) - i128::from(x0) + 1) * (i128::from(y1) - i128::from(y0) + 1);
        (count > 0 && count <= limit).then_some((x0..=x1, y0..=y1))
    }

    /// Positions of the tracks that can come within `reach` of `p` on `layer`, in order, or
    /// `None` when every track must be tested.
    fn near(&self, layer: Layer, p: Point, reach: f64) -> Option<Vec<usize>> {
        let (x, y) = (p.x as f64, p.y as f64);
        let (xs, ys) = self.range(
            (x - reach, y - reach),
            (x + reach, y + reach),
            MAX_QUERY_CELLS,
        )?;
        let mut out = self.always.clone();
        for i in xs {
            for j in ys.clone() {
                if let Some(cell) = self.cells.get(&(layer, i, j)) {
                    out.extend_from_slice(cell);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Some(out)
    }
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
        let mut via_faces: Vec<(usize, Coord)> = Vec::new();
        // Stacked microvias meet at a shared landing, even when no track
        // terminates there. Keep each barrel's identity and vertical length.
        let mut landings = HashMap::new();
        for &vi in vias {
            let v = &board.vias[vi];
            let mut column = Vec::new();
            for layer in layers_in(v.span) {
                let index = *landings.entry((layer, v.position)).or_insert_with(|| {
                    via_faces.push((g.node(layer, v.position, None), 0));
                    via_faces.len() - 1
                });
                let reach = v.diameter_on(layer).unwrap_or(0).max(v.drill);
                via_faces[index].1 = via_faces[index].1.max(reach);
                column.push(via_faces[index].0);
            }
            for w in column.windows(2) {
                let h = (z[&g.nodes[w[1]].layer] - z[&g.nodes[w[0]].layer]).abs();
                g.edge(w[0], w[1], h, h * via_ps, EdgeKind::ViaBarrel(vi));
            }
        }

        // Track ends.
        let mut cells = (tracks.len() >= 32).then(EndCells::new);
        let first_end = g.nodes.len();
        let mut track_ends = Vec::with_capacity(tracks.len());
        let mut end_width: HashMap<usize, Coord> = HashMap::new();
        for &ti in tracks {
            let t = &board.tracks[ti];
            let (s, e) = endpoints(&t.shape);
            let a = g.end_node(cells.as_mut(), first_end, t.layer, s);
            let b = g.end_node(cells.as_mut(), first_end, t.layer, e);
            track_ends.push((a, b));
            for n in [a, b] {
                // The widest round cap determines how far this junction
                // reaches, independently of the track order in the file.
                let width = end_width.entry(n).or_default();
                *width = (*width).max(t.width);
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
            .chain(via_faces.iter().map(|&(n, reach)| (n, Anchor::Via(reach))));
        let grid = TrackCells::new(board, tracks);
        let every: Vec<usize> = (0..tracks.len()).collect();
        for (n, anchor) in crossers {
            let (layer, p) = (g.nodes[n].layer, g.nodes[n].point);
            // How far from `p` the copper that the anchor brings reaches.
            let reach = match anchor {
                Anchor::End => 0.0,
                Anchor::Pad(faces) => {
                    faces
                        .iter()
                        .flat_map(FlatRegion::rings)
                        .flatten()
                        .map(|v| v.distance(p))
                        .fold(0.0, f64::max)
                        + SNAP
                }
                Anchor::Via(reach) => reach.max(0) as f64 / 2.0,
            };
            let near = grid.as_ref().and_then(|grid| grid.near(layer, p, reach));
            for &k in near.as_deref().unwrap_or(&every) {
                let ti = tracks[k];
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
                    Anchor::End => {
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
                    Anchor::Pad(faces) => {
                        if near_end || !touches(faces, on, t.width as f64 / 2.0) {
                            continue;
                        }
                    }
                    // A via land can meet the side of a trace. Use the same
                    // copper overlap test as for an end cap below.
                    Anchor::Via(reach) => {
                        if near_end || dist > f64::midpoint(reach as f64, t.width as f64) {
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
        for n in ends {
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

    /// Whether `node` lies inside the copper of one of `pads`' layer nodes on its layer.
    fn inside_pads(&self, node: usize, pads: &[usize]) -> bool {
        let (layer, p) = (self.nodes[node].layer, self.nodes[node].point);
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
        for &n in a_nodes {
            along.insert(n, 0.0);
        }
        for &e in path_edges {
            let edge = self.edges[e];
            along.insert(edge.a, at[&edge.a]);
            along.insert(edge.b, at[&edge.b]);
        }
        for &n in b_nodes {
            along.insert(n, total);
        }

        let ends: Vec<usize> = a_nodes.iter().chain(b_nodes).copied().collect();
        self.stubs(board, &on_path, &along, total, (a, b), &ends)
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
                    length: track_length.saturating_add(via_length),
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
    #[cfg(test)]
    PROJECTIONS.with(|n| n.set(n.get() + 1));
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
