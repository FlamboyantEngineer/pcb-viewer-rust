//! Finds the wires through a point without a scan of the sheet.

use std::cell::Cell;
use std::collections::HashMap;

use ecad_model::Point;
use ecad_model::schematic::Wire;
use ecad_model::sets::Sets;

/// Most slopes that get an index of their own. Sheets are drawn with a few (45 degrees); the
/// wires of any other slope are found by their X range.
const MAX_SLOPES: usize = 16;

/// Lines with no more segments than this are scanned.
const SCAN: usize = 8;

/// Whether a wire lies wholly inside compile masks and is left out.
pub(super) fn wholly_masked(wire: &Wire, masked: impl Fn(Point) -> bool) -> bool {
    wire.points.iter().all(|p| masked(*p))
}

/// The nodes of the wires, buses or harnesses of one sheet. The caller keeps the [`Sets`] that joins them, and
/// passes the same one each time.
pub(super) struct Lines {
    nodes: HashMap<Point, usize>,
    segments: Segments,
}

impl Lines {
    /// Makes a node of every vertex, and joins those of one line and of lines that end on another.
    pub(super) fn new<'w>(lines: impl Iterator<Item = &'w Wire> + Clone, sets: &mut Sets) -> Self {
        let mut out = Self {
            nodes: HashMap::new(),
            segments: Segments::new(lines.clone()),
        };
        for line in lines.clone() {
            let mut before = None;
            for p in &line.points {
                let node = out.node(*p, sets);
                if let Some(before) = before.replace(node) {
                    sets.join(before, node);
                }
            }
        }
        for line in lines {
            let ends = [line.points.first(), line.points.last()];
            for p in ends.into_iter().flatten() {
                out.anchor(*p, sets);
            }
        }
        out
    }

    /// The node at a point, a new one when there is none.
    pub(super) fn node(&mut self, p: Point, sets: &mut Sets) -> usize {
        *self.nodes.entry(p).or_insert_with(|| sets.add())
    }

    /// [`Lines::node`], joined with the segments that pass through the point.
    pub(super) fn anchor(&mut self, p: Point, sets: &mut Sets) -> usize {
        let node = self.node(p, sets);
        self.segments.join_through(p, |start| {
            if let Some(&other) = self.nodes.get(&start) {
                sets.join(node, other);
            }
        });
        node
    }

    /// Whether a segment passes through `p` between its ends.
    pub(super) fn pass(&self, p: Point) -> bool {
        !self.segments.one_per_line(p).is_empty()
    }

    /// The node at `p`, then one for each line that passes through it.
    pub(super) fn nodes_at(&self, p: Point) -> Vec<usize> {
        let through = self.segments.one_per_line(p);
        let places = std::iter::once(&p).chain(&through);
        places.filter_map(|p| self.nodes.get(p).copied()).collect()
    }
}

/// Wire segments of one sheet, indexed by the line they lie on: horizontal ones by their Y,
/// vertical ones by their X, the others by slope and offset.
struct Segments {
    all: Vec<(Point, Point)>,
    horizontal: HashMap<i64, Spans>,
    vertical: HashMap<i64, Spans>,
    slopes: Vec<(Slope, HashMap<i128, Spans>)>,
    /// Segments of rare slopes, by their X range alone.
    other: Spans,
}

impl Segments {
    fn new<'w>(wires: impl IntoIterator<Item = &'w Wire>) -> Self {
        let mut out = Self {
            all: Vec::new(),
            horizontal: HashMap::new(),
            vertical: HashMap::new(),
            slopes: Vec::new(),
            other: Spans::default(),
        };
        let mut diagonal: HashMap<Slope, Vec<usize>> = HashMap::new();
        for w in wires {
            for s in w.points.windows(2) {
                let (a, b) = (s[0], s[1]);
                let id = out.all.len();
                out.all.push((a, b));
                if a.y == b.y {
                    out.horizontal.entry(a.y).or_default().add(a.x, b.x, id);
                } else if a.x == b.x {
                    out.vertical.entry(a.x).or_default().add(a.y, b.y, id);
                } else {
                    diagonal.entry(Slope::of(a, b)).or_default().push(id);
                }
            }
        }
        let mut diagonal: Vec<_> = diagonal.into_iter().collect();
        diagonal.sort_by_key(|(_, ids)| (std::cmp::Reverse(ids.len()), ids.first().copied()));
        for (i, (slope, ids)) in diagonal.into_iter().enumerate() {
            let mut lines: HashMap<i128, Spans> = HashMap::new();
            for id in ids {
                let (a, b) = out.all[id];
                let spans = if i < MAX_SLOPES {
                    lines.entry(slope.offset(a)).or_default()
                } else {
                    &mut out.other
                };
                spans.add(a.x, b.x, id);
            }
            if i < MAX_SLOPES {
                out.slopes.push((slope, lines));
            }
        }
        for spans in out
            .horizontal
            .values_mut()
            .chain(out.vertical.values_mut())
            .chain(out.slopes.iter_mut().flat_map(|(_, l)| l.values_mut()))
        {
            spans.index();
        }
        out.other.index();
        out
    }

    /// The indexed lines through `p`, each with the coordinate of `p` along it.
    fn lines(&self, p: Point) -> impl Iterator<Item = (&Spans, i64)> {
        let horizontal = self.horizontal.get(&p.y).map(|s| (s, p.x));
        let vertical = self.vertical.get(&p.x).map(|s| (s, p.y));
        let slopes = self
            .slopes
            .iter()
            .filter_map(move |(slope, lines)| Some((lines.get(&slope.offset(p))?, p.x)));
        horizontal.into_iter().chain(vertical).chain(slopes)
    }

    /// Calls `join` with the start of the segments that pass through `p` strictly between
    /// their ends. The caller must join all of them to one net: segments that an earlier call
    /// has reported together are later reported by one of them. That keeps the work near
    /// linear when many wires lie over each other.
    fn join_through(&self, p: Point, mut join: impl FnMut(Point)) {
        for (spans, at) in self.lines(p) {
            spans.visit(at, true, &mut |id| {
                join(self.all[id].0);
                true
            });
        }
        self.other.visit(p.x, false, &mut |id| {
            let (a, b) = self.all[id];
            if on_segment(p, a, b) {
                join(a);
            }
            true
        });
    }

    /// The start of one segment through `p` for each line that passes there.
    fn one_per_line(&self, p: Point) -> Vec<Point> {
        let mut out = Vec::new();
        for (spans, at) in self.lines(p) {
            spans.visit(at, false, &mut |id| {
                out.push(self.all[id].0);
                false
            });
        }
        self.other.visit(p.x, false, &mut |id| {
            let (a, b) = self.all[id];
            let hit = on_segment(p, a, b);
            if hit {
                out.push(a);
            }
            !hit
        });
        out
    }
}

/// The direction of a diagonal in lowest terms, pointing right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Slope {
    dx: i128,
    dy: i128,
}

impl Slope {
    fn of(a: Point, b: Point) -> Self {
        let (dx, dy) = (
            i128::from(b.x) - i128::from(a.x),
            i128::from(b.y) - i128::from(a.y),
        );
        let (mut g, mut r) = (dx.abs(), dy.abs());
        while r != 0 {
            (g, r) = (r, g % r);
        }
        let g = g.max(1) * dx.signum();
        Self {
            dx: dx / g,
            dy: dy / g,
        }
    }

    /// The same number for all points of one line of this slope. Wraps only for coordinates
    /// far beyond any sheet.
    fn offset(self, p: Point) -> i128 {
        self.dx
            .wrapping_mul(i128::from(p.y))
            .wrapping_sub(self.dy.wrapping_mul(i128::from(p.x)))
    }
}

/// Segments on one line as open ranges of a coordinate.
#[derive(Default)]
struct Spans {
    spans: Vec<(i64, i64, usize)>,
    tree: Option<Tree>,
}

/// A segment tree over the range ends and the gaps between them. A range is kept at the few
/// nodes that cover it, so all ranges of one node hold the same points.
struct Tree {
    ends: Vec<i64>,
    leaves: usize,
    nodes: Vec<Node>,
}

#[derive(Default)]
struct Node {
    ids: Vec<usize>,
    /// The ranges here were reported together, so one stands for all.
    joined: Cell<bool>,
}

impl Spans {
    fn add(&mut self, a: i64, b: i64, id: usize) {
        if a != b {
            self.spans.push((a.min(b), a.max(b), id));
        }
    }

    fn index(&mut self) {
        if self.spans.len() <= SCAN {
            return;
        }
        let mut ends: Vec<i64> = self.spans.iter().flat_map(|s| [s.0, s.1]).collect();
        ends.sort_unstable();
        ends.dedup();
        // Leaf 2i is end i and leaf 2i + 1 the gap behind it.
        let leaves = (2 * ends.len()).next_power_of_two();
        let mut nodes: Vec<Node> = Vec::new();
        nodes.resize_with(2 * leaves, Node::default);
        for &(lo, hi, id) in &self.spans {
            let mut from = leaves + 2 * ends.partition_point(|&e| e < lo) + 1;
            let mut to = leaves + 2 * ends.partition_point(|&e| e < hi);
            while from < to {
                if from % 2 == 1 {
                    nodes[from].ids.push(id);
                    from += 1;
                }
                if to % 2 == 1 {
                    to -= 1;
                    nodes[to].ids.push(id);
                }
                from /= 2;
                to /= 2;
            }
        }
        self.tree = Some(Tree {
            ends,
            leaves,
            nodes,
        });
    }

    /// Calls `f` for the ranges around `at` until it returns false. With `join` the ranges of
    /// a node are reported once and then by the first of them.
    fn visit(&self, at: i64, join: bool, f: &mut dyn FnMut(usize) -> bool) {
        let Some(tree) = &self.tree else {
            for &(lo, hi, id) in &self.spans {
                if lo < at && at < hi && !f(id) {
                    return;
                }
            }
            return;
        };
        let leaf = match tree.ends.binary_search(&at) {
            Ok(i) => 2 * i,
            Err(i) if i > 0 && i < tree.ends.len() => 2 * i - 1,
            Err(_) => return,
        };
        let mut i = tree.leaves + leaf;
        while i > 0 {
            let node = &tree.nodes[i];
            let shown = if node.joined.get() { 1 } else { node.ids.len() };
            for &id in node.ids.iter().take(shown) {
                if !f(id) {
                    return;
                }
            }
            if join {
                node.joined.set(true);
            }
            i /= 2;
        }
    }
}

/// Whether `p` lies on the segment strictly between its ends.
fn on_segment(p: Point, a: Point, b: Point) -> bool {
    if p == a || p == b {
        return false;
    }
    let d = |to: i64, from: i64| i128::from(to) - i128::from(from);
    let cross = d(b.x, a.x)
        .wrapping_mul(d(p.y, a.y))
        .wrapping_sub(d(b.y, a.y).wrapping_mul(d(p.x, a.x)));
    cross == 0
        && p.x >= a.x.min(b.x)
        && p.x <= a.x.max(b.x)
        && p.y >= a.y.min(b.y)
        && p.y <= a.y.max(b.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The index finds what a scan finds, for every point near a mix of overlapping wires.
    #[test]
    fn finds_the_same_segments_as_a_scan() {
        let mut seed = 7_u64;
        let mut next = |n: i64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            i64::try_from(seed >> 40).unwrap() % n
        };
        let mut wires = Vec::new();
        for i in 0..400 {
            let a = Point::new(next(12), next(12));
            let (dx, dy) = match i % 4 {
                0 => (next(12) - 6, 0),
                1 => (0, next(12) - 6),
                2 => (3, 3),
                _ => (next(12) - 6, next(12) - 6),
            };
            wires.push(Wire {
                points: vec![a, Point::new(a.x + dx, a.y + dy)],
                ..Wire::default()
            });
        }
        let index = Segments::new(&wires);
        // Every start stands for a set; joining at a point merges the sets through it.
        let mut group: HashMap<Point, usize> = HashMap::new();
        let mut plain: HashMap<Point, usize> = HashMap::new();
        for (i, w) in wires.iter().enumerate() {
            group.entry(w.points[0]).or_insert(i);
            plain.entry(w.points[0]).or_insert(i);
        }
        let merge = |set: &mut HashMap<Point, usize>, starts: &[Point]| {
            let ids: Vec<usize> = starts.iter().map(|a| set[a]).collect();
            if let Some(&to) = ids.iter().min() {
                for v in set.values_mut().filter(|v| ids.contains(v)) {
                    *v = to;
                }
            }
        };
        for x in -8..20 {
            for y in -8..20 {
                let p = Point::new(x, y);
                let scan: Vec<Point> = wires
                    .iter()
                    .filter(|w| on_segment(p, w.points[0], w.points[1]))
                    .map(|w| w.points[0])
                    .collect();
                assert_eq!(index.one_per_line(p).is_empty(), scan.is_empty(), "{p:?}");
                let mut found = Vec::new();
                index.join_through(p, |a| found.push(a));
                merge(&mut group, &found);
                merge(&mut plain, &scan);
                assert_eq!(group, plain, "{p:?}");
            }
        }
    }
}
