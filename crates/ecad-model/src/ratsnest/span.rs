//! The shortest lines that join pieces of copper.

use crate::Owner;
use crate::geometry::Point;
use crate::length::Sets;

/// Where a line may end. The order is that of the point and then of the object, so that a result does not depend on how
/// pieces are numbered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Place {
    pub(super) at: Point,
    /// What is there.
    pub(super) owner: Owner,
    /// The number of the piece of copper it is on.
    pub(super) piece: usize,
}

/// Places in a leaf of the [`Tree`].
const LEAF: usize = 8;

/// A box of places, split in two at the median of its longer side.
struct Node {
    places: std::ops::Range<usize>,
    min: [f64; 2],
    max: [f64; 2],
    /// The node of the first half; that of the second follows from it. `None` in a leaf.
    halves: Option<[usize; 2]>,
    /// The piece that all its places belong to by now, when they do.
    piece: Option<usize>,
}

/// A k-d tree over places.
struct Tree {
    places: Vec<Place>,
    nodes: Vec<Node>,
}

/// A line that joins two pieces: its squared length and its ends as places of the tree, the lower
/// first. The order decides between lines of one length, so that the result does not depend on chance.
type Line = (f64, usize, usize);

fn at(p: Point) -> [f64; 2] {
    [p.x as f64, p.y as f64]
}

fn before(a: &Line, b: &Line) -> bool {
    a.0.total_cmp(&b.0)
        .then((a.1, a.2).cmp(&(b.1, b.2)))
        .is_lt()
}

impl Tree {
    fn new(mut places: Vec<Place>) -> Self {
        // One object is enough for each piece at a point.
        places.sort_unstable_by_key(|p| (p.at, p.piece, p.owner));
        places.dedup_by_key(|p| (p.at, p.piece));
        places.sort_unstable();
        let mut tree = Self {
            nodes: Vec::new(),
            places,
        };
        tree.split(0..tree.places.len());
        tree
    }

    fn split(&mut self, places: std::ops::Range<usize>) -> usize {
        let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &self.places[places.clone()] {
            for (axis, v) in at(p.at).into_iter().enumerate() {
                min[axis] = min[axis].min(v);
                max[axis] = max[axis].max(v);
            }
        }
        let index = self.nodes.len();
        self.nodes.push(Node {
            places: places.clone(),
            min,
            max,
            halves: None,
            piece: None,
        });
        if places.len() > LEAF {
            let middle = places.len() / 2;
            let part = &mut self.places[places.clone()];
            if max[0] - min[0] >= max[1] - min[1] {
                part.select_nth_unstable_by_key(middle, |p| *p);
            } else {
                part.select_nth_unstable_by_key(middle, |p| (p.at.y, *p));
            }
            let middle = places.start + middle;
            let first = self.split(places.start..middle);
            let second = self.split(middle..places.end);
            self.nodes[index].halves = Some([first, second]);
        }
        index
    }

    /// Notes which boxes lie in one piece, so that a search from that piece passes over them.
    fn mark(&mut self, pieces: &[usize]) {
        // Halves come after the box they are part of.
        for i in (0..self.nodes.len()).rev() {
            let node = &self.nodes[i];
            let piece = if let Some([a, b]) = node.halves {
                let piece = self.nodes[a].piece;
                piece.filter(|_| piece == self.nodes[b].piece)
            } else {
                let mut all = pieces[node.places.clone()].iter();
                let piece = all.next().copied();
                piece.filter(|p| all.all(|q| q == p))
            };
            self.nodes[i].piece = piece;
        }
    }

    /// The least squared distance from `p` to a place in a box.
    fn reach(&self, node: usize, p: [f64; 2]) -> f64 {
        let Node { min, max, .. } = &self.nodes[node];
        (0..2)
            .map(|k| (min[k] - p[k]).max(p[k] - max[k]).max(0.0).powi(2))
            .sum()
    }

    /// Shortens `best` to the shortest line from place `from` to another piece.
    fn search(&self, from: usize, pieces: &[usize], best: &mut Option<Line>) {
        let p = at(self.places[from].at);
        let mut open = vec![(self.reach(0, p), 0)];
        while let Some((reach, index)) = open.pop() {
            let node = &self.nodes[index];
            if node.piece == Some(pieces[from]) || best.is_some_and(|b| reach > b.0) {
                continue;
            }
            if let Some(halves) = node.halves {
                let mut halves = halves.map(|n| (self.reach(n, p), n));
                // The nearer one is looked at first.
                halves.sort_by(|a, b| b.0.total_cmp(&a.0));
                open.extend(halves);
                continue;
            }
            for to in node.places.clone().filter(|&to| pieces[to] != pieces[from]) {
                let q = at(self.places[to].at);
                let length = (p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2);
                let line = (length, from.min(to), from.max(to));
                if best.as_ref().is_none_or(|b| before(&line, b)) {
                    *best = Some(line);
                }
            }
        }
    }
}

/// The lines of least total length that join all pieces. Every round joins each piece but the largest to the one nearest to it (Borůvka).
pub(super) fn shortest(places: Vec<Place>) -> Vec<(Place, Place)> {
    let mut lines = Vec::new();
    let Some(first) = places.first() else {
        return lines;
    };
    if places.iter().all(|p| p.piece == first.piece) {
        return lines;
    }
    let mut tree = Tree::new(places);
    let count = tree.places.iter().map(|p| p.piece + 1).max().unwrap_or(0);
    let mut sets = Sets::new(count);
    loop {
        let pieces: Vec<usize> = tree.places.iter().map(|p| sets.find(p.piece)).collect();
        let mut sizes = vec![0_usize; count];
        for &k in &pieces {
            sizes[k] += 1;
        }
        let largest = (0..count).max_by_key(|&k| sizes[k]);
        tree.mark(&pieces);
        let mut best: Vec<Option<Line>> = vec![None; count];
        for (from, &piece) in pieces.iter().enumerate() {
            if Some(piece) != largest {
                tree.search(from, &pieces, &mut best[piece]);
            }
        }
        let before = lines.len();
        for (_, a, b) in best.into_iter().flatten() {
            if sets.join(pieces[a], pieces[b]) {
                lines.push((tree.places[a], tree.places[b]));
            }
        }
        if lines.len() == before {
            return lines;
        }
    }
}
