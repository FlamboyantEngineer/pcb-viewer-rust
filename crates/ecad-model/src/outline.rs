//! Turns loose board-edge drawings into closed outlines and cut-outs.
//!
//! Both KiCad (`Edge.Cuts`) and Altium (mechanical outline layers) let users draw the board edge
//! as separate lines and arcs. [`assemble`] chains them end to end into closed [`Contour`]s and
//! sorts them into outer outlines and internal cut-outs by nesting depth.
//!
//! Nesting rule: a contour inside an even number of other contours (0, 2, …) is an outline,
//! inside an odd number a cut-out. So a board drawn inside a cut-out of a panel frame (depth 2)
//! is an outline again: solid board inside the hole. [`board_regions`] pairs each outline with
//! the cut-outs directly inside it and names the cut-out an island sits in, so a consumer can
//! build the board area as the union over outlines of `outline − its own cut-outs`.
//!
//! A contour is inside a larger one when any of its vertices is, further than
//! [`DEFAULT_TOLERANCE`] from the larger one's edge. So a notch drawn flush with an edge or
//! over it is a cut-out whichever vertex it starts at, and boards that only share an edge are
//! separate outlines. Two boards that overlap by more than the tolerance read as a board and a
//! cut-out: such a drawing cannot be told from a notch.
//!
//! Loops may share edges and corners. A drawing given twice belongs to the loops on both of its
//! sides (boards of a panel without gaps, each drawn as its own loop); a corner where several
//! loops meet, or a line that joins two of them, costs none of them.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use crate::geometry::{
    BBox, Contour, Coord, MAX_ARC_STEPS, PathSegment, Point, Polygon, Shape, bezier_point,
    finite_angle, flatten_arc_into, span,
};

/// The chaining tolerance readers use for board-edge drawings: 10 µm, measured as a Euclidean
/// distance between end points (KiCad's own default epsilon).
pub const DEFAULT_TOLERANCE: Coord = 10_000;

/// Closed outlines and cut-outs built from edge drawings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outlines {
    /// Outer board edges (even nesting depth, including islands inside cut-outs).
    pub outlines: Vec<Contour>,
    /// Holes in the board (odd nesting depth).
    pub cutouts: Vec<Contour>,
    /// Number of drawings (edges) that could not be joined into a closed loop, including the
    /// edges of loops dropped because they enclose no area. Zero when everything closed.
    pub open_segments: usize,
    /// Number of separate open chains those drawings form. A reader reports one diagnostic
    /// when `open_segments > 0`, quoting both counts.
    pub open_chains: usize,
    /// The two ends of each open chain, which is where the outline has its gaps. Both ends are the same point for
    /// a loop dropped because it encloses no area.
    pub open: Vec<[Point; 2]>,
}

#[derive(Clone, Copy, PartialEq)]
struct Edge {
    start: Point,
    end: Point,
    /// `Some((center, sweep))` for arcs drawn from `start` to `end`.
    arc: Option<(Point, f64)>,
}

impl Edge {
    fn line(start: Point, end: Point) -> Edge {
        Edge {
            start,
            end,
            arc: None,
        }
    }

    fn reversed(self) -> Edge {
        Edge {
            start: self.end,
            end: self.start,
            arc: self.arc.map(|(c, s)| (c, -s)),
        }
    }

    fn segment(self) -> PathSegment {
        match self.arc {
            Some((center, sweep)) => PathSegment::Arc {
                center,
                to: self.end,
                sweep,
            },
            None => PathSegment::Line { to: self.end },
        }
    }

    /// The same for two edges when they are the same drawing, regardless of direction.
    fn key(&self) -> EdgeKey {
        let e = if self.start <= self.end {
            *self
        } else {
            self.reversed()
        };
        // Reversing an arc that ends where it starts only turns its sweep around.
        let turn = |s: f64| if e.start == e.end { s.abs() } else { s };
        let arc = e.arc.map(|(c, s)| (c, turn(s).to_bits()));
        (e.start, e.end, arc)
    }

    /// Whether the edge leaves the neighbourhood of its start: its ends are further apart than
    /// the tolerance, or it is an arc that goes round and comes back.
    fn leaves(&self, tolerance: f64) -> bool {
        self.start.distance(self.end) > tolerance
            || self.arc.is_some_and(|(center, sweep)| {
                sweep.abs() >= 180.0 && 2.0 * self.start.distance(center) > tolerance
            })
    }

    /// Direction, in radians, from the start of the edge to its point at distance `reach`.
    fn direction(&self, reach: f64) -> f64 {
        let Some((center, sweep)) = self.arc else {
            return span(self.start.y, self.end.y).atan2(span(self.start.x, self.end.x));
        };
        let out = span(center.y, self.start.y).atan2(span(center.x, self.start.x));
        let radius = self.start.distance(center).max(1.0);
        let bend = std::f64::consts::FRAC_PI_2 + (reach / (2.0 * radius)).min(1.0).asin();
        out + bend.copysign(sweep)
    }
}

/// Lower end, upper end, and the centre and sweep bits of an arc.
type EdgeKey = (Point, Point, Option<(Point, u64)>);

fn arc_end_points(center: Point, radius: Coord, start_angle: f64, sweep: f64) -> (Point, Point) {
    let at = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        Point::from_f64(
            center.x as f64 + radius as f64 * c,
            center.y as f64 + radius as f64 * s,
        )
    };
    (at(start_angle), at(start_angle + sweep))
}

/// The edges that still have to be chained, by end point. Equal end points form one node and the
/// nodes are bucketed on a grid of the tolerance, so a lookup only visits the 3 × 3 cells around
/// a point and an edge costs its share of one node, however many edges meet there.
struct EndIndex {
    cell: Coord,
    tolerance: f64,
    cells: HashMap<(Coord, Coord), Vec<usize>>,
    nodes: Vec<Node>,
    by_point: HashMap<Point, usize>,
}

struct Node {
    at: Point,
    /// `(edge, whether it ends here)`, last one first: the lowest edge is popped first.
    ends: Vec<(usize, bool)>,
    /// How many of `ends` belong to edges that leave the neighbourhood of the node.
    leaving: usize,
}

impl Node {
    /// The lowest edge here that is not used, dropping those that are.
    fn first_unused(&mut self, used: &[bool]) -> Option<(usize, bool)> {
        while self.ends.last().is_some_and(|&(i, _)| used[i]) {
            self.ends.pop();
        }
        self.ends.last().copied()
    }
}

impl EndIndex {
    /// Indexes the edges that are not `used`.
    fn new(edges: &[Edge], used: &[bool], tolerance: Coord) -> Self {
        let mut index = EndIndex {
            cell: tolerance.max(1),
            tolerance: tolerance as f64,
            cells: HashMap::new(),
            nodes: Vec::new(),
            by_point: HashMap::new(),
        };
        for (i, e) in edges.iter().enumerate().filter(|(i, _)| !used[*i]).rev() {
            let leaving = usize::from(e.leaves(index.tolerance));
            for (at, end) in [(e.end, true), (e.start, false)] {
                let next = index.nodes.len();
                let id = *index.by_point.entry(at).or_insert(next);
                if id == next {
                    index.nodes.push(Node {
                        at,
                        ends: Vec::new(),
                        leaving: 0,
                    });
                    let cell = index.cell_of(at);
                    index.cells.entry(cell).or_default().push(id);
                }
                index.nodes[id].ends.push((i, end));
                index.nodes[id].leaving += leaving;
            }
        }
        index
    }

    fn cell_of(&self, p: Point) -> (Coord, Coord) {
        (p.x.div_euclid(self.cell), p.y.div_euclid(self.cell))
    }

    /// The unused edge with an end point nearest to `at` within the tolerance, oriented to start
    /// there. Ties go to the lower index, so the result does not depend on hashing.
    fn nearest(&mut self, edges: &[Edge], used: &[bool], at: Point) -> Option<(usize, Edge)> {
        let oriented = |i: usize, end: bool| (i, if end { edges[i].reversed() } else { edges[i] });
        // The usual case: an edge that starts at this very point.
        if let Some(&id) = self.by_point.get(&at)
            && let Some((i, end)) = self.nodes[id].first_unused(used)
        {
            return Some(oriented(i, end));
        }
        let mut best: Option<(f64, usize, bool)> = None;
        for cell in cells_around(self.cell_of(at)) {
            let Some(list) = self.cells.get_mut(&cell) else {
                continue;
            };
            let mut k = 0;
            while k < list.len() {
                let node = &mut self.nodes[list[k]];
                let Some((i, end)) = node.first_unused(used) else {
                    list.swap_remove(k);
                    continue;
                };
                k += 1;
                let d = node.at.distance(at);
                let better = best.is_none_or(|(bd, bi, be)| {
                    d.total_cmp(&bd).then(i.cmp(&bi)).then(end.cmp(&be)).is_lt()
                });
                if d <= self.tolerance && better {
                    best = Some((d, i, end));
                }
            }
        }
        best.map(|(_, i, end)| oriented(i, end))
    }

    /// The end points where loops can meet: three or more edges lead away from there. Among edges
    /// shorter than the tolerance every point has many neighbours, which means nothing.
    fn junctions(&self) -> HashSet<Point> {
        let mut leaving: HashMap<(Coord, Coord), Vec<&Node>> = HashMap::new();
        for node in self.nodes.iter().filter(|n| n.leaving > 0) {
            leaving.entry(self.cell_of(node.at)).or_default().push(node);
        }
        let meets = |at: Point| {
            let mut count = 0;
            cells_around(self.cell_of(at))
                .filter_map(|cell| leaving.get(&cell))
                .flatten()
                .filter(|node| node.at.distance(at) <= self.tolerance)
                .any(|node| {
                    count += node.leaving;
                    count >= 3
                })
        };
        self.nodes
            .iter()
            .map(|n| n.at)
            .filter(|&at| meets(at))
            .collect()
    }
}

/// The 3 × 3 grid cells around one.
fn cells_around((x, y): (Coord, Coord)) -> impl Iterator<Item = (Coord, Coord)> {
    // `EndIndex::cell` is at least 1, so cell numbers reach the ends of the range only for
    // coordinates that do; the repeated cell is harmless there.
    (-1..=1)
        .flat_map(move |dx| (-1..=1).map(move |dy| (x.saturating_add(dx), y.saturating_add(dy))))
}

/// One step of a walk along the edges.
struct Step {
    index: usize,
    edge: Edge,
    /// How many edges of the walk up to and including this one leave their neighbourhood.
    leaving: usize,
    /// Whether the walk has been further than the tolerance from its start.
    left: bool,
    /// Whether loops can meet at the end of this edge.
    junction: bool,
    /// Area between the walk up to here and the start of the walk, positive to the left.
    area: f64,
}

/// The area between the edge and the point `from`, positive when it turns to the left.
fn area_from(from: Point, edge: &Edge) -> f64 {
    let (ax, ay) = (span(from.x, edge.start.x), span(from.y, edge.start.y));
    let (bx, by) = (span(from.x, edge.end.x), span(from.y, edge.end.y));
    let bulge = edge.arc.map_or(0.0, |(center, sweep)| {
        let sweep = sweep.to_radians();
        edge.start.distance(center).powi(2) * (sweep - sweep.sin())
    });
    f64::midpoint(ax * by - ay * bx, bulge)
}

/// Whether the walk from after its first `n` steps back to there may enclose an area. From sums
/// kept along the walk, so that asking often costs nothing; [`is_degenerate`] decides.
fn may_enclose(chain: &[Step], n: usize, tolerance: Coord) -> bool {
    let (Some(first), Some(last), Some(entry)) = (chain.first(), chain.last(), chain.get(n)) else {
        return false;
    };
    let before = n.checked_sub(1).map_or(0.0, |k| chain[k].area);
    let back = Edge::line(last.edge.end, entry.edge.start);
    let area = last.area - before + area_from(first.edge.start, &back);
    area.abs() >= degenerate_area(tolerance) / 2.0
}

/// The closed contour of a run of steps, with its last vertex snapped onto its first.
fn loop_contour(steps: &[Step]) -> Contour {
    let start = steps.first().map_or(Point::ZERO, |s| s.edge.start);
    let mut segments: Vec<PathSegment> = steps.iter().map(|s| s.edge.segment()).collect();
    match segments.last_mut() {
        Some(PathSegment::Line { to } | PathSegment::Arc { to, .. }) => *to = start,
        None => {}
    }
    Contour { start, segments }
}

/// Walks the edges that are not `used`, starting only from those that are not `repeat`, and
/// moves every closed loop with an area into `closed`. Returns with `used` cleared again for the
/// edges that are in no such loop.
///
/// A walk that comes back to a junction it has passed cuts out the loop since then and goes on
/// from there; a walk that cannot go on steps back and sets its last edge aside. So a tail, a
/// line between two loops and a corner where loops meet cost no loop, and every edge is taken
/// and given back at most once.
fn walk_loops(
    edges: &[Edge],
    repeat: &[bool],
    used: &mut [bool],
    tolerance: Coord,
    closed: &mut Vec<Contour>,
) {
    let mut index = EndIndex::new(edges, used, tolerance);
    // Which end points are junctions before any edge is taken.
    let junctions = index.junctions();
    let tol = tolerance as f64;
    let mut open: Vec<usize> = Vec::new();
    // Keeps the loop after the first `n` steps when it encloses an area. If not, the walk came
    // back over its own tracks (two drawings of one side): it gives up the last edge only and
    // looks for another way.
    let mut keep = |chain: &[Step], n: usize| -> bool {
        if !may_enclose(chain, n, tolerance) {
            return false;
        }
        let contour = loop_contour(&chain[n..]);
        let kept = !is_degenerate(&contour, tolerance);
        if kept {
            closed.push(contour);
        }
        kept
    };
    for first in 0..edges.len() {
        if used[first] || repeat[first] {
            continue;
        }
        let start = edges[first].start;
        let mut chain: Vec<Step> = Vec::new();
        // Lengths of the chain at the junctions it has passed, by cell.
        let mut passed: HashMap<(Coord, Coord), Vec<usize>> = HashMap::new();
        let mut next = Some((first, edges[first]));
        loop {
            if let Some((i, edge)) = next.take() {
                used[i] = true;
                let (leaving, left) = chain.last().map_or((0, false), |s| (s.leaving, s.left));
                let leaves = edge.leaves(tol);
                let junction = junctions.contains(&edge.end);
                let area = chain.last().map_or(0.0, |s| s.area) + area_from(start, &edge);
                chain.push(Step {
                    index: i,
                    edge,
                    leaving: leaving + usize::from(leaves),
                    left: left || start.distance(edge.end) > tol || (chain.is_empty() && leaves),
                    junction,
                    area,
                });
                if junction {
                    let cell = index.cell_of(edge.end);
                    passed.entry(cell).or_default().push(chain.len());
                }
            }
            let Some(last) = chain.last() else {
                break;
            };
            let cursor = last.edge.end;
            let gap = cursor.distance(start);
            let found = index.nearest(edges, used, cursor);
            if gap <= tol && last.left {
                // Back at the start: only go on while that brings the end closer still.
                if found.is_some_and(|(_, e)| e.end.distance(start) < gap) {
                    next = found;
                    continue;
                }
                if keep(&chain, 0) {
                    // Edges left between here and the start, all within the tolerance, are the
                    // rest of this corner.
                    let mut at = cursor;
                    while let Some((i, e)) = index.nearest(edges, used, at)
                        && e.start.distance(start) <= tol
                        && e.end.distance(start) <= tol
                    {
                        used[i] = true;
                        at = e.end;
                    }
                    break;
                }
                open.push(last.index);
                step_back(&mut chain, &mut passed, &index);
                continue;
            }
            if last.junction {
                // The latest pass of this junction that the walk has left since.
                let leaving = last.leaving;
                let since = cells_around(index.cell_of(cursor))
                    .filter_map(|cell| passed.get(&cell))
                    .flatten()
                    .copied()
                    .filter(|&n| {
                        let s = &chain[n - 1];
                        s.leaving < leaving && s.edge.end.distance(cursor) <= tol
                    })
                    .max();
                if let Some(n) = since {
                    let n = if keep(&chain, n) {
                        n
                    } else {
                        open.push(last.index);
                        chain.len() - 1
                    };
                    while chain.len() > n {
                        step_back(&mut chain, &mut passed, &index);
                    }
                    continue;
                }
            }
            if found.is_some() {
                next = found;
                continue;
            }
            if gap <= tol && chain.len() > 1 && keep(&chain, 0) {
                break;
            }
            open.push(last.index);
            step_back(&mut chain, &mut passed, &index);
        }
    }
    for i in open {
        used[i] = false;
    }
}

/// Takes the last step off a walk.
fn step_back(
    chain: &mut Vec<Step>,
    passed: &mut HashMap<(Coord, Coord), Vec<usize>>,
    index: &EndIndex,
) {
    let len = chain.len();
    if let Some(step) = chain.pop()
        && step.junction
        && let Some(list) = passed.get_mut(&index.cell_of(step.edge.end))
    {
        list.retain(|&n| n != len);
    }
}

/// No half edge or face, in [`shared_loops`].
const NONE: usize = usize::MAX;

/// Loops that share drawings: the faces of the net of edges on both sides of an edge that is
/// given `twice`. The drawing order does not matter, which it would for a walk: around a panel it
/// may follow the border of several boards. A group of connected edges is left alone (for
/// [`walk_loops`]) when its faces need an edge more often than it was drawn. Counts in `uses` how
/// often each edge is used.
fn shared_loops(edges: &[Edge], twice: &[bool], uses: &mut [u8], tolerance: Coord) -> Vec<Contour> {
    if !twice.contains(&true) {
        return Vec::new();
    }
    // Every edge that has two ends goes both ways: `2 * i` forward, `2 * i + 1` backward.
    let half = |h: usize| {
        if h.is_multiple_of(2) {
            edges[h / 2]
        } else {
            edges[h / 2].reversed()
        }
    };
    let mut nodes: HashMap<Point, usize> = HashMap::new();
    let mut leaving: Vec<Vec<usize>> = Vec::new();
    let mut group: Vec<usize> = Vec::new();
    for (i, e) in edges.iter().enumerate().filter(|(_, e)| e.start != e.end) {
        let [a, b] = [(e.start, 2 * i), (e.end, 2 * i + 1)].map(|(at, h)| {
            let id = *nodes.entry(at).or_insert(leaving.len());
            if id == leaving.len() {
                leaving.push(Vec::new());
                group.push(id);
            }
            leaving[id].push(h);
            id
        });
        let (a, b) = (root(&mut group, a), root(&mut group, b));
        group[a] = b;
    }
    // The next edge of a face turns as far left as it can: at a node, the one clockwise of the
    // edge the face arrives by.
    let mut follow = vec![NONE; edges.len() * 2];
    for around in &leaving {
        // Edges tangent to each other are told apart a little way out, the same for all.
        let reach = around
            .iter()
            .map(|&h| half(h).start.distance(half(h).end))
            .fold(f64::INFINITY, f64::min)
            / 2.0;
        let mut sorted: Vec<(f64, usize)> = around
            .iter()
            .map(|&h| {
                (
                    half(h).direction(reach).rem_euclid(std::f64::consts::TAU),
                    h,
                )
            })
            .collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (k, &(_, h)) in sorted.iter().enumerate() {
            follow[h ^ 1] = sorted[(k + sorted.len() - 1) % sorted.len()].1;
        }
    }
    // Trace the faces. One that uses an edge on both sides or runs clockwise is no board.
    let mut face_of = vec![NONE; edges.len() * 2];
    let mut faces: Vec<Option<(Vec<usize>, Contour)>> = Vec::new();
    for first in 0..follow.len() {
        if follow[first] == NONE || face_of[first] != NONE {
            continue;
        }
        let mut around = Vec::new();
        let mut h = first;
        let mut simple = true;
        while face_of[h] == NONE {
            face_of[h] = faces.len();
            simple &= face_of[h ^ 1] != faces.len();
            around.push(h);
            h = follow[h];
        }
        let contour = Contour {
            start: half(first).start,
            segments: around.iter().map(|&h| half(h).segment()).collect(),
        };
        let board = simple && contour.signed_area() > 0.0 && !is_degenerate(&contour, tolerance);
        faces.push(board.then_some((around, contour)));
    }
    let is_board =
        |h: usize, faces: &[Option<_>]| faces.get(face_of[h]).is_some_and(Option::is_some);
    let shared = |h: usize| twice[h / 2] && is_board(h, &faces) && is_board(h ^ 1, &faces);
    let wanted: Vec<bool> = faces
        .iter()
        .map(|f| {
            f.as_ref()
                .is_some_and(|(around, _)| around.iter().any(|&h| shared(h)))
        })
        .collect();
    let takes = |h: usize| wanted.get(face_of[h]).copied().unwrap_or(false);
    let mut refused = vec![false; group.len()];
    for (i, e) in edges.iter().enumerate() {
        if !twice[i] && takes(2 * i) && takes(2 * i + 1) {
            refused[root(&mut group, nodes[&e.start])] = true;
        }
    }
    let mut out = Vec::new();
    for (face, wanted) in faces.into_iter().zip(&wanted) {
        if let Some((around, contour)) = face
            && *wanted
            && !refused[root(&mut group, nodes[&contour.start])]
        {
            for h in around {
                uses[h / 2] += 1;
            }
            out.push(contour);
        }
    }
    out
}

/// The representative of `i` in a union-find forest, shortening the path to it.
fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// How far the chords of a curve on a board edge may be from it: 1 µm, as in the area tests.
const CURVE_TOLERANCE: f64 = 1000.0;

pub(crate) fn ellipse_contour(
    center: Point,
    rx: Coord,
    ry: Coord,
    rotation: f64,
    tolerance: f64,
) -> Contour {
    let steps = crate::geometry::arc_steps(rx.max(ry) as f64, 360.0, tolerance).max(8);
    let (rs, rc) = finite_angle(rotation).to_radians().sin_cos();
    let points: Vec<Point> = (0..steps)
        .map(|i| {
            let t = std::f64::consts::TAU * i as f64 / steps as f64;
            let (x, y) = (rx as f64 * t.cos(), ry as f64 * t.sin());
            Point::from_f64(
                center.x as f64 + x * rc - y * rs,
                center.y as f64 + x * rs + y * rc,
            )
        })
        .collect();
    Contour::from_points(&points)
}

/// Chains `shapes` into closed contours and sorts them into outlines and cut-outs.
///
/// End points closer than `tolerance` (Euclidean distance; readers pass
/// [`DEFAULT_TOLERANCE`]) are joined; at a junction the nearest end point wins. A chain closes
/// once it has left its start by more than `tolerance` and comes back within it, so edges
/// shorter than the tolerance (finely tessellated curves) chain normally. Where loops meet at a
/// point or are joined by a line, each closes on its own, whatever the drawing order. A drawing
/// given twice serves the loop on either side of it and otherwise counts once. Closed shapes
/// (circles, rectangles, polygons with their holes, ellipses) are taken as they are; those that
/// enclose no area are left out ([`assemble_counted`] tells how many). Chained loops that
/// enclose no area are dropped and their edges counted in [`Outlines::open_segments`]. Bézier
/// curves become chords within 1 µm. Angles that are not finite count as 0. Runs in time close
/// to linear in the number of edges, apart from the final nesting test, which is quadratic in
/// the number of closed contours only.
pub fn assemble(shapes: &[Shape], tolerance: Coord) -> Outlines {
    assemble_counted(shapes, tolerance).0
}

/// [`assemble`], with the number of closed contours left out because they enclose no area: a
/// flat rectangle, a circle without a radius, a polygon with fewer than three corners. They are
/// not part of [`Outlines::open_segments`], which counts what could not be chained.
pub fn assemble_counted(shapes: &[Shape], tolerance: Coord) -> (Outlines, usize) {
    let tolerance = tolerance.max(0);
    let mut closed: Vec<Contour> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let push_line = |edges: &mut Vec<Edge>, a: Point, b: Point| {
        if a != b {
            edges.push(Edge::line(a, b));
        }
    };
    for shape in shapes {
        match shape {
            Shape::Line { start, end } => push_line(&mut edges, *start, *end),
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                let (start_angle, sweep) = (finite_angle(*start_angle), finite_angle(*sweep));
                if sweep.abs() >= 359.999 {
                    closed.push(Contour::circle(*center, *radius));
                } else if *radius > 0 && sweep != 0.0 {
                    let (s, e) = arc_end_points(*center, *radius, start_angle, sweep);
                    edges.push(Edge {
                        start: s,
                        end: e,
                        arc: Some((*center, sweep)),
                    });
                }
            }
            Shape::Circle { center, radius } => closed.push(Contour::circle(*center, *radius)),
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => {
                let lo = Point::new(min.x.min(max.x), min.y.min(max.y));
                let hi = Point::new(min.x.max(max.x), min.y.max(max.y));
                closed.push(Contour::rounded_rect(lo, hi, *corner_radius));
            }
            Shape::Polygon(p) => {
                closed.push(p.outline.clone());
                closed.extend(p.holes.iter().cloned());
            }
            Shape::Polyline { points } => {
                for w in points.windows(2) {
                    push_line(&mut edges, w[0], w[1]);
                }
            }
            Shape::Bezier { points } => {
                let pts = flatten_bezier(points, bezier_steps(points, CURVE_TOLERANCE));
                for w in pts.windows(2) {
                    push_line(&mut edges, w[0], w[1]);
                }
            }
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation,
            } => {
                let (rx, ry) = (*radius_x, *radius_y);
                let around = ellipse_contour(*center, rx, ry, *rotation, CURVE_TOLERANCE);
                closed.push(around);
            }
        }
    }
    let shapes_given = closed.len();
    closed.retain(|c| !is_degenerate(c, tolerance));
    let flat = shapes_given - closed.len();

    // A drawing repeated exactly (same ends, same arc) is kept once more, as a repeat: it may
    // close a second loop but starts none and is never reported. Further copies are dropped.
    let mut seen: HashMap<EdgeKey, (usize, bool)> = HashMap::with_capacity(edges.len());
    let mut repeat = vec![false; edges.len()];
    let mut second = vec![None; edges.len()];
    let mut used = vec![false; edges.len()];
    for (i, e) in edges.iter().enumerate() {
        match seen.entry(e.key()).or_insert((i, false)) {
            (first, _) if *first == i => {}
            (first, again) => {
                if !*again {
                    second[*first] = Some(i);
                }
                repeat[i] = !*again;
                used[i] = *again;
                *again = true;
            }
        }
    }
    let (open_segments, open) = chain_edges(&edges, &repeat, &second, used, tolerance, &mut closed);
    dedup_closed(&mut closed, tolerance);
    let mut out = classify(closed);
    out.open_segments = open_segments;
    out.open_chains = open.len();
    out.open = open;
    (out, flat)
}

/// Chains the edges that are not `used` into `closed`; returns the number of edges left open and the
/// two ends of each chain that they form. `repeat` marks the second copies of drawings and `second` finds them.
fn chain_edges(
    edges: &[Edge],
    repeat: &[bool],
    second: &[Option<usize>],
    mut used: Vec<bool>,
    tolerance: Coord,
    closed: &mut Vec<Contour>,
) -> (usize, Vec<[Point; 2]>) {
    // A repeat is held back until the loops drawn once are found.
    let mut hidden = used.clone();
    for (h, r) in hidden.iter_mut().zip(repeat) {
        *h |= r;
    }
    let shown: Vec<usize> = (0..edges.len()).filter(|&i| !hidden[i]).collect();
    let unique: Vec<Edge> = shown.iter().map(|&i| edges[i]).collect();
    let twice: Vec<bool> = shown.iter().map(|&i| second[i].is_some()).collect();
    let mut uses = vec![0u8; unique.len()];
    closed.extend(shared_loops(&unique, &twice, &mut uses, tolerance));
    let mut taken: Vec<bool> = uses.iter().map(|&n| n > 0).collect();
    walk_loops(
        &unique,
        &vec![false; unique.len()],
        &mut taken,
        tolerance,
        closed,
    );
    for ((&i, &t), &n) in shown.iter().zip(&taken).zip(&uses) {
        used[i] = t;
        if let Some(copy) = second[i].filter(|_| n > 1) {
            used[copy] = true;
        }
    }
    // What is left may close with a drawing that a finished loop shares.
    if repeat.contains(&true) && taken.contains(&false) {
        walk_loops(edges, repeat, &mut used, tolerance, closed);
    }
    for (u, r) in used.iter_mut().zip(repeat) {
        *u |= r;
    }
    // The rest is open. A chain is followed both ways from the edge that comes first.
    let mut index = EndIndex::new(edges, &used, tolerance);
    let (mut segments, mut chains) = (0, Vec::new());
    for first in 0..edges.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        segments += 1;
        let mut ends = [edges[first].start, edges[first].end];
        for at in ends.iter_mut().rev() {
            while let Some((i, e)) = index.nearest(edges, &used, *at) {
                used[i] = true;
                segments += 1;
                *at = e.end;
            }
        }
        chains.push(ends);
    }
    (segments, chains)
}

/// Drops a closed contour that repeats an earlier one (a shape pasted in place, or a rectangle
/// also drawn as four lines): the same bounds within `tolerance`, the same area within the band
/// `tolerance` wide along its bounds, and every vertex of either near the other's edge.
fn dedup_closed(closed: &mut Vec<Contour>, tolerance: Coord) {
    let tol = tolerance.max(1);
    // Either contour is flattened within 1 µm of its curves.
    let near_edge = tol as f64 + 2.0 * CURVE_TOLERANCE;
    let mut kept: Vec<Loop> = Vec::with_capacity(closed.len());
    closed.retain(|c| {
        let new = Loop::new(c);
        let b = new.bbox;
        let slack = 2.0 * tol as f64 * (b.width() as f64 + b.height() as f64);
        let near = |a: Coord, b: Coord| a.abs_diff(b) <= tol.unsigned_abs();
        let along = |a: &Loop, b: &Loop| a.points.iter().all(|&p| b.near_edge(p, near_edge));
        let repeat = kept.iter().any(|k| {
            near(k.bbox.min.x, b.min.x)
                && near(k.bbox.min.y, b.min.y)
                && near(k.bbox.max.x, b.max.x)
                && near(k.bbox.max.y, b.max.y)
                && (k.area - new.area).abs() <= slack
                && along(&new, k)
                && along(k, &new)
        });
        if !repeat {
            kept.push(new);
        }
        !repeat
    });
}

/// A loop that encloses no area worth a board edge (less than a tolerance square).
fn is_degenerate(contour: &Contour, tolerance: Coord) -> bool {
    contour.signed_area().abs() < degenerate_area(tolerance)
}

/// A tolerance square, in square nanometres.
fn degenerate_area(tolerance: Coord) -> f64 {
    (tolerance as f64).powi(2).max(1.0)
}

/// A flattened contour for the tests between contours.
struct Loop {
    points: Vec<Point>,
    bbox: BBox,
    area: f64,
    /// Edges, as the index of their first point, by horizontal band of the box: a test at one
    /// point then looks at one band. Built at the first test.
    bands: OnceCell<Vec<Vec<usize>>>,
}

/// Bands of a [`Loop`] with many points; more would cost more memory than they save time.
const BANDS: usize = 64;

impl Loop {
    fn new(contour: &Contour) -> Loop {
        let points = contour.flatten(CURVE_TOLERANCE);
        let mut bbox = BBox::EMPTY;
        for p in &points {
            bbox.include(*p);
        }
        let area = crate::geometry::signed_area(&points).abs();
        Loop {
            points,
            bbox,
            area,
            bands: OnceCell::new(),
        }
    }

    fn edge(&self, i: usize) -> (Point, Point) {
        (self.points[i], self.points[(i + 1) % self.points.len()])
    }

    /// The edges that pass within `margin` of the height `y`, and perhaps others.
    fn edges_at(&self, y: Coord, margin: f64) -> impl Iterator<Item = (Point, Point)> + '_ {
        let count = if self.points.len() > BANDS { BANDS } else { 1 };
        let height = span(self.bbox.min.y, self.bbox.max.y).max(1.0);
        let band = move |y: f64| {
            let from_low = (y - self.bbox.min.y as f64) / height * count as f64;
            (from_low.max(0.0) as usize).min(count - 1)
        };
        let bands = self.bands.get_or_init(|| {
            let mut bands = vec![Vec::new(); count];
            for i in 0..self.points.len() {
                let (a, b) = self.edge(i);
                for list in &mut bands[band(a.y.min(b.y) as f64)..=band(a.y.max(b.y) as f64)] {
                    list.push(i);
                }
            }
            bands
        });
        let y = y as f64;
        let (low, high) = (band(y - margin), band(y + margin));
        // An edge in several of the bands comes once for each.
        bands[low..=high].iter().flatten().map(|&i| self.edge(i))
    }

    /// Whether `p` is within `distance` of an edge.
    fn near_edge(&self, p: Point, distance: f64) -> bool {
        self.edges_at(p.y, distance).any(|(a, b)| {
            let (dx, dy) = (span(a.x, b.x), span(a.y, b.y));
            let (px, py) = (span(a.x, p.x), span(a.y, p.y));
            let len = dx * dx + dy * dy;
            let t = if len > 0.0 {
                ((px * dx + py * dy) / len).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (px - t * dx).hypot(py - t * dy) <= distance
        })
    }

    /// Whether `p` is inside, by the even-odd rule.
    fn encloses(&self, p: Point) -> bool {
        self.points.len() >= 3
            && p.x >= self.bbox.min.x
            && p.x <= self.bbox.max.x
            && p.y >= self.bbox.min.y
            && p.y <= self.bbox.max.y
            && self
                .edges_at(p.y, 0.0)
                .filter(|&(a, b)| crosses_right_of(p, a, b))
                .count()
                % 2
                == 1
    }

    /// Whether this contour contains the smaller `other`: any vertex of `other` is inside, or
    /// all of them are on the edge and so is a point inside `other`.
    fn contains(&self, other: &Loop) -> bool {
        if self.area <= other.area || !boxes_meet(&self.bbox, &other.bbox) {
            return false;
        }
        let margin = DEFAULT_TOLERANCE as f64;
        let mut on_edge = true;
        for &p in &other.points {
            let inside = self.encloses(p);
            // The distance only matters where it can change the answer.
            if (inside || on_edge) && !self.near_edge(p, margin) {
                if inside {
                    return true;
                }
                on_edge = false;
            }
        }
        on_edge && other.inner_point().is_some_and(|p| self.encloses(p))
    }

    /// Whether all of the smaller `other` lies inside this contour or on its edge.
    fn surrounds(&self, other: &Loop) -> bool {
        self.contains(other)
            && other
                .points
                .iter()
                .all(|&p| self.encloses(p) || self.near_edge(p, DEFAULT_TOLERANCE as f64))
    }

    /// A point inside the contour, well away from its edge where there is room: the middle of
    /// the widest stretch at the middle of its tallest gap between vertices.
    fn inner_point(&self) -> Option<Point> {
        let mut ys: Vec<Coord> = self.points.iter().map(|p| p.y).collect();
        ys.sort_unstable();
        let (low, high) = ys
            .windows(2)
            .map(|w| (w[0], w[1]))
            .max_by(|a, b| span(a.0, a.1).total_cmp(&span(b.0, b.1)))?;
        let y = low.midpoint(high);
        let mut xs: Vec<f64> = self
            .points
            .iter()
            .zip(self.points.iter().cycle().skip(1))
            .filter(|(a, b)| (a.y > y) != (b.y > y))
            .map(|(a, b)| a.x as f64 + span(a.x, b.x) * span(a.y, y) / span(a.y, b.y))
            .collect();
        xs.sort_by(f64::total_cmp);
        xs.as_chunks::<2>()
            .0
            .iter()
            .max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])))
            .map(|w| Point::from_f64(f64::midpoint(w[0], w[1]), y as f64))
    }
}

fn boxes_meet(a: &BBox, b: &BBox) -> bool {
    a.min.x <= b.max.x && b.min.x <= a.max.x && a.min.y <= b.max.y && b.min.y <= a.max.y
}

/// Where a contour lies among others.
struct Nest {
    /// Depth: 0 for a contour inside no other, else one more than its parents'.
    depth: usize,
    /// The deepest contours that contain it. One, except for a cut-out that crosses the edge
    /// between contours beside each other.
    parents: Vec<usize>,
}

/// Nesting of a set of contours. Only a contour of larger area can contain another, so two
/// coincident contours (a shape drawn twice) do not count as nested in each other.
fn nesting(loops: &[Loop]) -> Vec<Nest> {
    let mut order: Vec<usize> = (0..loops.len()).collect();
    order.sort_by(|&a, &b| loops[b].area.total_cmp(&loops[a].area));
    let mut nest: Vec<Nest> = (0..loops.len())
        .map(|_| Nest {
            depth: 0,
            parents: Vec::new(),
        })
        .collect();
    for (k, &i) in order.iter().enumerate() {
        let mut found = Nest {
            depth: 0,
            parents: Vec::new(),
        };
        for &j in &order[..k] {
            if nest[j].depth + 1 < found.depth || !loops[j].contains(&loops[i]) {
                continue;
            }
            if nest[j].depth + 1 > found.depth {
                found.depth = nest[j].depth + 1;
                found.parents.clear();
            }
            found.parents.push(j);
        }
        found.parents.sort_unstable();
        nest[i] = found;
    }
    nest
}

fn classify(contours: Vec<Contour>) -> Outlines {
    let loops: Vec<Loop> = contours.iter().map(Loop::new).collect();
    let nest = nesting(&loops);
    let mut out = Outlines::default();
    for (contour, n) in contours.into_iter().zip(nest) {
        if n.depth % 2 == 0 {
            out.outlines.push(contour);
        } else {
            out.cutouts.push(contour);
        }
    }
    out
}

/// One piece of solid board: an outline and the cut-outs directly inside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoardRegion {
    /// Index into the outlines.
    pub outline: usize,
    /// Indices into the cut-outs that lie directly inside this outline (not inside a deeper
    /// island). A cut-out across the edge between two outlines is in the list of both.
    pub cutouts: Vec<usize>,
    /// For an island (an outline inside a cut-out, such as a board in a panel frame), the
    /// index of the cut-out it sits in; `None` for a top-level outline.
    pub inside_cutout: Option<usize>,
    /// Indices of the cut-outs in no outline's `cutouts` whose box meets this outline's. Each
    /// may notch the edge, so it is taken out as well; what lies outside removes nothing. A
    /// cut-out around the whole outline is not one: the outline is an island in it.
    pub notches: Vec<usize>,
}

/// Pairs every outline with the cut-outs directly inside it, following the nesting rule of
/// this module (even depth outline, odd depth cut-out), for outlines and cut-outs as stored in
/// a [`crate::Board`]. The board area is the union over the returned regions of
/// `outline − its cut-outs − its notches`; islands inside cut-outs are separate regions, so they
/// stay solid.
/// One region per outline, in outline order.
pub fn board_regions(outlines: &[Contour], cutouts: &[Contour]) -> Vec<BoardRegion> {
    let loops: Vec<Loop> = outlines.iter().chain(cutouts).map(Loop::new).collect();
    let nest = nesting(&loops);
    let n = outlines.len();
    let mut regions: Vec<BoardRegion> = (0..n)
        .map(|i| BoardRegion {
            outline: i,
            cutouts: Vec::new(),
            inside_cutout: nest[i].parents.iter().find(|&&p| p >= n).map(|p| p - n),
            notches: Vec::new(),
        })
        .collect();
    for (k, nest) in nest.iter().enumerate().skip(n) {
        let mut assigned = false;
        for &p in nest.parents.iter().filter(|&&p| p < n) {
            regions[p].cutouts.push(k - n);
            assigned = true;
        }
        if assigned {
            continue;
        }
        for r in &mut regions {
            let outline = &loops[r.outline];
            if boxes_meet(&outline.bbox, &loops[k].bbox) && !loops[k].surrounds(outline) {
                r.notches.push(k - n);
            }
        }
    }
    regions
}

/// The board area as polygons: one [`Polygon`] per outline with its direct cut-outs and its
/// notches as holes (see [`board_regions`]). Islands inside cut-outs come out as polygons of
/// their own. A notch can reach outside its outline and removes only what is inside.
pub fn board_polygons(outlines: &[Contour], cutouts: &[Contour]) -> Vec<Polygon> {
    board_regions(outlines, cutouts)
        .into_iter()
        .map(|mut r| {
            r.cutouts.append(&mut r.notches);
            r.cutouts.sort_unstable();
            Polygon {
                outline: outlines[r.outline].clone(),
                holes: r.cutouts.iter().map(|&c| cutouts[c].clone()).collect(),
            }
        })
        .collect()
}

/// Even-odd point in polygon test on a vertex loop.
pub fn point_in_polygon(p: Point, poly: &[Point]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        inside ^= crosses_right_of(p, poly[i], poly[j]);
        j = i;
    }
    inside
}

/// Whether the edge from `a` to `b` crosses the ray that runs east from `p`.
fn crosses_right_of(p: Point, a: Point, b: Point) -> bool {
    let (px, py) = (p.x as f64, p.y as f64);
    let (ax, ay) = (a.x as f64, a.y as f64);
    let (bx, by) = (b.x as f64, b.y as f64);
    (ay > py) != (by > py) && px < (bx - ax) * (py - ay) / (by - ay) + ax
}

/// Samples a cubic Bézier into `steps + 1` points.
pub fn flatten_bezier(points: &[Point; 4], steps: usize) -> Vec<Point> {
    let steps = steps.max(1);
    (0..=steps)
        .map(|i| bezier_point(points, i as f64 / steps as f64))
        .collect()
}

/// How many steps [`flatten_bezier`] needs to stay within `tolerance` nanometres of the curve:
/// at least 1 and at most 720. A tolerance that is zero, negative or not a number counts as 1 nm.
pub fn bezier_steps(points: &[Point; 4], tolerance: f64) -> usize {
    let tolerance = if tolerance > 0.0 { tolerance } else { 1.0 };
    // A chord over 1/n of the curve is at most |B''| / (8·n²) away from it, and |B''| is at most
    // 6 times the larger second difference of the control points.
    let bend = points
        .windows(3)
        .map(|w| {
            let d = |a: Coord, b: Coord, c: Coord| span(b, a) + span(b, c);
            d(w[0].x, w[1].x, w[2].x).hypot(d(w[0].y, w[1].y, w[2].y))
        })
        .fold(0.0, f64::max);
    ((0.75 * bend / tolerance).sqrt().ceil() as usize).clamp(1, MAX_ARC_STEPS)
}

/// Flattens a [`Shape::Arc`] into points, start to end. Only the centre for an arc whose
/// start angle or sweep is not finite.
pub fn arc_points(
    center: Point,
    radius: Coord,
    start_angle: f64,
    sweep: f64,
    tolerance: f64,
) -> Vec<Point> {
    if !start_angle.is_finite() || !sweep.is_finite() {
        return vec![center];
    }
    let (from, _) = arc_end_points(center, radius, start_angle, sweep);
    let mut pts = vec![from];
    flatten_arc_into(&mut pts, center, from, sweep, tolerance);
    pts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::mm;

    fn line(ax: f64, ay: f64, bx: f64, by: f64) -> Shape {
        Shape::Line {
            start: Point::from_mm(ax, ay),
            end: Point::from_mm(bx, by),
        }
    }

    #[test]
    fn chains_shuffled_and_reversed_lines() {
        let shapes = vec![
            line(10.0, 0.0, 10.0, 10.0),
            line(0.0, 0.0, 10.0, 0.0),
            line(0.0, 10.0, 0.0, 0.0),
            line(0.0, 10.0, 10.0, 10.0), // reversed
            Shape::Circle {
                center: Point::from_mm(5.0, 5.0),
                radius: mm(1.0),
            },
        ];
        let o = assemble(&shapes, 1000);
        assert_eq!(o.outlines.len(), 1);
        assert_eq!(o.cutouts.len(), 1);
        assert_eq!(o.open_segments, 0);
        assert!((o.outlines[0].signed_area().abs() - 100.0e12).abs() < 1.0e9);
    }

    #[test]
    fn rounded_corner_with_arc() {
        let shapes = vec![
            line(0.0, 0.0, 9.0, 0.0),
            Shape::arc_from_points(
                Point::from_mm(9.0, 1.0),
                Point::from_mm(9.0, 0.0),
                Point::from_mm(10.0, 1.0),
                true,
            ),
            line(10.0, 1.0, 10.0, 10.0),
            line(10.0, 10.0, 0.0, 10.0),
            line(0.0, 10.0, 0.0, 0.0),
        ];
        let o = assemble(&shapes, 1000);
        assert_eq!(o.outlines.len(), 1, "{o:?}");
        assert_eq!(o.open_segments, 0);
    }

    #[test]
    fn open_chain_is_reported() {
        let o = assemble(&[line(0.0, 0.0, 1.0, 0.0), line(1.0, 0.0, 1.0, 1.0)], 1000);
        assert_eq!(o.outlines.len(), 0);
        assert_eq!(o.open_segments, 2);
        assert_eq!(o.open_chains, 1);
    }

    #[test]
    fn three_sides_in_any_order_are_one_open_chain() {
        let o = assemble(
            &[
                line(10.0, 0.0, 10.0, 10.0),
                line(0.0, 0.0, 10.0, 0.0),
                line(10.0, 10.0, 0.0, 10.0),
            ],
            DEFAULT_TOLERANCE,
        );
        assert_eq!(
            (o.outlines.len(), o.open_segments, o.open_chains),
            (0, 3, 1)
        );
    }

    #[test]
    fn tolerance_is_euclidean() {
        // The last corner misses by 8 µm on both axes: 11.3 µm apart.
        let shapes = |gap: f64| {
            vec![
                line(0.0, 0.0, 10.0, 0.0),
                line(10.0, 0.0, 10.0, 10.0),
                line(10.0, 10.0, 0.0, 10.0),
                line(0.0, 10.0, gap, gap),
            ]
        };
        let o = assemble(&shapes(0.008), DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.open_segments), (0, 4));
        let o = assemble(&shapes(0.006), DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.open_segments), (1, 0));
    }

    fn ring(n: usize, radius_mm: f64) -> Vec<Shape> {
        let at = |i: usize| {
            let a = std::f64::consts::TAU * (i % n) as f64 / n as f64;
            Point::from_mm(radius_mm * a.cos(), radius_mm * a.sin())
        };
        // Shuffle deterministically so chaining cannot rely on input order.
        (0..n)
            .map(|i| (i * 7919) % n)
            .map(|i| Shape::Line {
                start: at(i),
                end: at(i + 1),
            })
            .collect()
    }

    #[test]
    fn edges_shorter_than_the_tolerance_still_close() {
        // 80 000 strokes of 3.9 µm (GB29) around a 50 mm circle.
        let o = assemble(&ring(80_000, 50.0), DEFAULT_TOLERANCE);
        assert_eq!(
            o.outlines.len(),
            1,
            "{:?}",
            (o.open_segments, o.open_chains)
        );
        assert_eq!(o.open_segments, 0);
    }

    #[test]
    fn chaining_is_not_quadratic() {
        let started = std::time::Instant::now();
        let o = assemble(&ring(32_000, 500.0), DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.open_segments), (1, 0));
        // The quadratic version took 15 s for this in a debug build.
        assert!(
            started.elapsed().as_secs_f64() < 5.0,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn duplicate_and_zero_area_loops_are_not_outlines() {
        // A segment drawn twice is one open drawing, not a closed loop of area 0.
        let o = assemble(
            &[line(0.0, 0.0, 5.0, 0.0), line(5.0, 0.0, 0.0, 0.0)],
            DEFAULT_TOLERANCE,
        );
        assert_eq!(
            (o.outlines.len(), o.open_segments, o.open_chains),
            (0, 1, 1)
        );
        // There and back along two different drawings encloses nothing either.
        let o = assemble(
            &[
                line(0.0, 0.0, 5.0, 0.0),
                line(5.0, 0.0, 9.0, 0.0),
                line(9.0, 0.0, 0.0, 0.0),
            ],
            DEFAULT_TOLERANCE,
        );
        assert_eq!((o.outlines.len(), o.open_segments), (0, 3));
    }

    #[test]
    fn polygon_holes_and_ellipses_are_kept() {
        let poly = Shape::Polygon(Polygon {
            outline: Contour::rect(Point::ZERO, Point::from_mm(20.0, 20.0)),
            holes: vec![Contour::rect(
                Point::from_mm(5.0, 5.0),
                Point::from_mm(8.0, 8.0),
            )],
        });
        let ellipse = Shape::Ellipse {
            center: Point::from_mm(14.0, 14.0),
            radius_x: mm(3.0),
            radius_y: mm(1.0),
            rotation: 30.0,
        };
        let o = assemble(&[poly, ellipse], DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.cutouts.len()), (1, 2));
        let area = o.cutouts[1].signed_area().abs();
        let want = std::f64::consts::PI * 3.0e12;
        assert!((area - want).abs() / want < 0.01, "{area}");
    }

    #[test]
    fn islands_in_cutouts_stay_board() {
        // Panel frame 0..100, slot 10..90, board 20..80 with its own hole 40..60 (S3-6).
        let rect = |a: f64, b: f64| Shape::Rect {
            min: Point::from_mm(a, a),
            max: Point::from_mm(b, b),
            corner_radius: 0,
        };
        let o = assemble(
            &[
                rect(20.0, 80.0),
                rect(0.0, 100.0),
                rect(40.0, 60.0),
                rect(10.0, 90.0),
            ],
            DEFAULT_TOLERANCE,
        );
        assert_eq!((o.outlines.len(), o.cutouts.len()), (2, 2));
        let regions = board_regions(&o.outlines, &o.cutouts);
        let frame = o
            .outlines
            .iter()
            .position(|c| c.bbox().width() == mm(100.0))
            .unwrap();
        let board = 1 - frame;
        let slot = o
            .cutouts
            .iter()
            .position(|c| c.bbox().width() == mm(80.0))
            .unwrap();
        let hole = 1 - slot;
        assert_eq!(regions[frame].cutouts, [slot]);
        assert_eq!(regions[frame].inside_cutout, None);
        assert_eq!(regions[board].cutouts, [hole]);
        assert_eq!(regions[board].inside_cutout, Some(slot));
        let polys = board_polygons(&o.outlines, &o.cutouts);
        assert_eq!(polys.len(), 2);
        assert_eq!(polys[board].holes.len(), 1);
    }

    /// M4-4: a closed outline drawn twice (pasted in place, or as a shape and as lines) is one
    /// outline, not two cut-outs of each other.
    #[test]
    fn a_closed_outline_drawn_twice_is_one_outline() {
        let rect = Shape::Rect {
            min: Point::ZERO,
            max: Point::from_mm(10.0, 10.0),
            corner_radius: 0,
        };
        let rounded = Shape::Rect {
            min: Point::ZERO,
            max: Point::from_mm(10.0, 10.0),
            corner_radius: mm(1.0),
        };
        let poly = Shape::Polygon(Polygon::simple(Contour::rect(
            Point::ZERO,
            Point::from_mm(10.0, 10.0),
        )));
        let lines = [
            line(0.0, 0.0, 10.0, 0.0),
            line(10.0, 0.0, 10.0, 10.0),
            line(10.0, 10.0, 0.0, 10.0),
            line(0.0, 10.0, 0.0, 0.0),
        ];
        let circle = Shape::Circle {
            center: Point::from_mm(5.0, 5.0),
            radius: mm(5.0),
        };
        let mut rect_and_lines = vec![rect.clone()];
        rect_and_lines.extend(lines);
        for shapes in [
            vec![rect.clone(), rect],
            vec![poly.clone(), poly],
            vec![rounded.clone(), rounded],
            rect_and_lines,
            vec![circle.clone(), circle],
        ] {
            let o = assemble(&shapes, DEFAULT_TOLERANCE);
            assert_eq!((o.outlines.len(), o.cutouts.len()), (1, 0), "{shapes:?}");
        }
        // Coincident contours are not nested in each other even when both are kept.
        let c = Contour::rect(Point::ZERO, Point::from_mm(10.0, 10.0));
        let regions = board_regions(&[c.clone(), c], &[]);
        assert!(
            regions.iter().all(|r| r.inside_cutout.is_none()),
            "{regions:?}"
        );
    }

    /// M4-6: a stray segment leaving a corner of the outline does not cost the outline,
    /// wherever it comes in the drawing order.
    #[test]
    fn a_tail_at_a_corner_keeps_the_outline_in_any_order() {
        let square = [
            line(0.0, 0.0, 10.0, 0.0),
            line(10.0, 0.0, 10.0, 10.0),
            line(10.0, 10.0, 0.0, 10.0),
            line(0.0, 10.0, 0.0, 0.0),
        ];
        let tail = line(0.0, 0.0, -5.0, -3.0);
        for at in 0..=square.len() {
            let mut shapes = square.to_vec();
            shapes.insert(at, tail.clone());
            let o = assemble(&shapes, DEFAULT_TOLERANCE);
            assert_eq!(
                (o.outlines.len(), o.open_segments, o.open_chains),
                (1, 1, 1),
                "tail at {at}"
            );
        }
        // A two-edge tail is one open chain of two segments.
        let mut shapes = vec![line(-5.0, -3.0, -8.0, -3.0), tail];
        shapes.extend(square);
        let o = assemble(&shapes, DEFAULT_TOLERANCE);
        assert_eq!(
            (o.outlines.len(), o.open_segments, o.open_chains),
            (1, 2, 1)
        );
    }
}
