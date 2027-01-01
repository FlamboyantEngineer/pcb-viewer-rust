//! What the splits of other nets leave of the zones on a negative plane.
//!
//! A level line sweeps up over the edges of all zones. It knows the edges that it crosses from left to right and what is
//! between each two of them. Where edges start, end or cross, only what is beside them changes. So the work grows with the
//! corners and the crossings, and not with the edges that pass far from them.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap};

use super::copper::{GAP, at};
use crate::board::{Board, NetId, Zone};
use crate::geometry::Point;
use crate::plane::PlaneZones;
use crate::plane2d::{Xy, length, less};
use crate::sets::Sets;

/// The most steps for one plane, besides those for each edge: looks at the space beside an edge, each with the zones over
/// it. Two zones can cross as often as the product of their corners.
const MAX_STEPS: usize = 10_000_000;

/// The steps that each edge adds to the limit. Round splits take about 20.
const EDGE_STEPS: usize = 64;

/// Steps that a cell counts as, for the memory that it takes.
const CELL_STEPS: usize = 2;

/// Steps that a comparison of two zones counts as.
const COMPARE_STEPS: usize = 4;

/// Edges in the line that can be moved up by one in a step.
const SHIFT: usize = 1024;

/// An edge of a zone that is not level, from its lower end to its upper one.
struct Edge {
    low: Xy,
    high: Xy,
    /// The zone, by its place in [`PlaneZones`], and the ring of it.
    ring: (usize, usize),
    turn: i32,
}

impl Edge {
    fn x(&self, y: f64) -> f64 {
        let [dx, dy] = less(self.high, self.low);
        self.low[0] + dx * ((y - self.low[1]) / dy).clamp(0.0, 1.0)
    }

    /// The height of the edge over its length: near 0 for one that is almost level.
    fn steepness(&self) -> f64 {
        (self.high[1] - self.low[1]) / length(less(self.high, self.low))
    }

    /// How far another edge is to the right, at most, from a height up to where the first of the two ends. Of an edge that
    /// is almost level only the distance across it counts.
    fn room(&self, right: &Self, y: f64) -> f64 {
        let end = self.high[1].min(right.high[1]);
        let widest = (right.x(y) - self.x(y)).max(right.x(end) - self.x(end));
        widest * self.steepness().max(right.steepness())
    }
}

/// A corner of a zone's outline.
struct Corner {
    /// Its height among the [`levels`].
    y: f64,
    at: Point,
    /// The zone, by index into the board.
    zone: usize,
}

/// Copper of one net between two edges, as long as nothing starts, ends or crosses between them.
struct Cell {
    net: NetId,
    /// The zones of the net that no other net takes away here, by index into the board.
    zones: Vec<usize>,
    left: usize,
    right: usize,
}

/// Where two edges that are neighbours in the line change places. The lowest is the greatest, for a heap.
#[derive(PartialEq)]
struct Crossing {
    y: f64,
    left: usize,
    right: usize,
}

impl Eq for Crossing {}

impl PartialOrd for Crossing {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Crossing {
    fn cmp(&self, other: &Self) -> Ordering {
        let heights = other.y.total_cmp(&self.y);
        heights.then((other.left, other.right).cmp(&(self.left, self.right)))
    }
}

/// How often each ring winds around a place, for those that do, in the order of the rings.
type Turns = Vec<((usize, usize), i32)>;

/// The line, and what is known of the plane below it.
struct Sweep<'a, 'z> {
    board: &'a Board,
    zones: &'z mut PlaneZones<'a>,
    edges: Vec<Edge>,
    /// The edges that the line crosses, from left to right.
    line: Vec<usize>,
    is_on_line: Vec<bool>,
    /// What winds around the space to the right of each edge.
    turns: Vec<Turns>,
    /// The cell to the right of each edge, when there is copper.
    beside: Vec<Option<usize>>,
    crossings: BinaryHeap<Crossing>,
    cells: Vec<Cell>,
    /// Pairs of cells that hang together.
    joined: Vec<(usize, usize)>,
    /// Edges with something new to their right at the height of the line.
    changed: Vec<usize>,
    /// The cells that end at the height of the line.
    ended: Vec<usize>,
    /// The cells that start there.
    started: Vec<usize>,
    steps: usize,
    limit: usize,
}

impl<'a, 'z> Sweep<'a, 'z> {
    fn new(
        board: &'a Board,
        zones: &'z mut PlaneZones<'a>,
        edges: Vec<Edge>,
        limit: usize,
    ) -> Self {
        let count = edges.len();
        Self {
            board,
            zones,
            edges,
            line: Vec::new(),
            is_on_line: vec![false; count],
            turns: vec![Turns::new(); count],
            beside: vec![None; count],
            crossings: BinaryHeap::new(),
            cells: Vec::new(),
            joined: Vec::new(),
            changed: Vec::new(),
            ended: Vec::new(),
            started: Vec::new(),
            steps: 0,
            limit,
        }
    }

    fn is_over(&self) -> bool {
        self.steps > self.limit
    }

    /// The place of an edge in the line. Beyond the limit none is looked for.
    fn place(&mut self, edge: usize, y: f64) -> Option<usize> {
        if !self.is_on_line[edge] || self.is_over() {
            return None;
        }
        let x = self.edges[edge].x(y);
        let near = self.line.partition_point(|&e| self.edges[e].x(y) < x);
        // Where edges meet, their order is not that of their rounded places.
        for away in 0..=self.line.len() {
            self.steps += away.min(1);
            for place in [near.checked_add(away), near.checked_sub(away)] {
                if place.and_then(|i| self.line.get(i)) == Some(&edge) {
                    return place;
                }
            }
        }
        None
    }

    /// Files the crossing of the edge at a place and the next one, when the next one ends up on its left.
    fn meet(&mut self, place: usize, y: f64) {
        let pair = (self.line.get(place), self.line.get(place + 1));
        let (Some(&left), Some(&right)) = pair else {
            return;
        };
        let (a, b) = (&self.edges[left], &self.edges[right]);
        let end = a.high[1].min(b.high[1]);
        let [now, then] = [y, end].map(|y| b.x(y) - a.x(y));
        if then < 0.0 {
            let way = (now / (now - then)).clamp(0.0, 1.0);
            let y = (y + (end - y) * way).clamp(y, end.max(y));
            self.crossings.push(Crossing { y, left, right });
        }
    }

    /// Something is new on both sides of a place: to the right of the edge there and of the one before it.
    fn change(&mut self, place: usize, y: f64) {
        let edges = [place.checked_sub(1), Some(place)].into_iter().flatten();
        for place in edges {
            self.changed.extend(self.line.get(place));
            self.meet(place, y);
        }
    }

    /// Lets the edges that cross up to a height change places.
    fn cross(&mut self, y: f64) {
        while !self.is_over() && self.crossings.peek().is_some_and(|c| c.y <= y) {
            self.steps += 1;
            let Some(Crossing { left, right, .. }) = self.crossings.pop() else {
                return;
            };
            // Edges that another one has come between are filed again once it is gone.
            let place = self.place(left, y);
            if let Some(place) = place.filter(|i| self.line.get(i + 1) == Some(&right)) {
                self.line.swap(place, place + 1);
                self.change(place, y);
                self.change(place + 1, y);
            }
        }
    }

    fn remove(&mut self, edge: usize, y: f64) {
        if let Some(place) = self.place(edge, y) {
            self.steps += 1 + self.line.len() / SHIFT;
            self.line.remove(place);
            self.is_on_line[edge] = false;
            self.ended.extend(self.beside[edge].take());
            self.changed.extend(self.line.get(place));
            if let Some(before) = place.checked_sub(1) {
                self.changed.push(self.line[before]);
                self.meet(before, y);
            }
            self.cross(y);
        }
    }

    fn insert(&mut self, edge: usize, y: f64) {
        let new = &self.edges[edge];
        let place = self.line.partition_point(|&other| {
            let other = &self.edges[other];
            let side = |y: f64| other.x(y).total_cmp(&new.x(y));
            // From one corner they go apart.
            side(y).then(side(new.high[1].min(other.high[1]))).is_lt()
        });
        self.steps += 1 + self.line.len() / SHIFT;
        self.line.insert(place, edge);
        self.is_on_line[edge] = true;
        self.change(place, y);
        self.cross(y);
    }

    /// What winds around the space to the right of a place, from what does before it.
    fn turns_at(&self, place: usize) -> Turns {
        let before = place.checked_sub(1).map(|i| self.line[i]);
        let mut turns = before.map_or_else(Turns::new, |e| self.turns[e].clone());
        let edge = &self.edges[self.line[place]];
        match turns.binary_search_by_key(&edge.ring, |t| t.0) {
            Ok(i) => {
                turns[i].1 += edge.turn;
                if turns[i].1 == 0 {
                    turns.remove(i);
                }
            }
            Err(i) => turns.insert(i, (edge.ring, edge.turn)),
        }
        turns
    }

    /// Finds the copper to the right of a place.
    fn look(&mut self, place: usize, y: f64) {
        let left = self.line[place];
        let turns = &self.turns[left];
        // In the outline, the first ring, and in none of the holes.
        let rings = turns.chunk_by(|a, b| a.0.0 == b.0.0);
        let inside = rings.filter_map(|rings| match rings {
            [((zone, 0), _)] => Some(*zone),
            _ => None,
        });
        let inside: Vec<usize> = inside.collect();
        let right = self.line.get(place + 1).copied();
        let right = right.filter(|&r| self.edges[left].room(&self.edges[r], y) > GAP);
        self.steps += 1 + turns.len();
        let mut compared = 0;
        let found = right.and_then(|right| {
            let (net, zones) = owners(self.board, self.zones, &inside, &mut compared)?;
            Some(Cell {
                net,
                zones,
                left,
                right,
            })
        });
        self.steps += COMPARE_STEPS * compared;
        let known = self.beside[left].map(|i| &self.cells[i]);
        let is_same =
            |(a, b): (&Cell, &Cell)| a.right == b.right && a.net == b.net && a.zones == b.zones;
        if known.zip(found.as_ref()).is_some_and(is_same) {
            return;
        }
        self.ended.extend(self.beside[left].take());
        if let Some(cell) = found {
            self.steps += CELL_STEPS + cell.zones.len();
            self.beside[left] = Some(self.cells.len());
            self.started.push(self.cells.len());
            self.cells.push(cell);
        }
    }

    /// Finds the cells that start at a height, once all edges there are in the line.
    fn settle(&mut self, y: f64) {
        let mut open = BTreeSet::new();
        for edge in std::mem::take(&mut self.changed) {
            open.extend(self.place(edge, y));
        }
        let mut looked_at = Vec::with_capacity(open.len());
        while let Some(place) = open.pop_first().filter(|_| !self.is_over()) {
            self.turns[self.line[place]] = self.turns_at(place);
            self.look(place, y);
            looked_at.push(place);
            // A turn to the left is made up for by one to the right of it.
            let next = self.line.get(place + 1);
            if next.is_some_and(|&e| self.turns[e] != self.turns_at(place + 1)) {
                open.insert(place + 1);
            }
        }
        for place in looked_at {
            self.join_over_hair(place, y);
        }
    }

    /// The first cell to the left of the edge at a place that no more than a hair parts from it.
    fn cell_before(&mut self, place: usize, y: f64) -> Option<usize> {
        let edge = self.line[place];
        for i in (0..place).rev() {
            self.steps += 1;
            if self.edges[self.line[i + 1]].room(&self.edges[edge], y) > GAP {
                return None;
            }
            if self.beside[self.line[i]].is_some() {
                return Some(i);
            }
        }
        None
    }

    /// The first cell to the right of the edge at a place that no more than a hair parts from it.
    fn cell_after(&mut self, place: usize, y: f64) -> Option<usize> {
        let edge = self.line[place];
        for i in place..self.line.len() {
            self.steps += 1;
            if self.edges[edge].room(&self.edges[self.line[i]], y) > GAP {
                return None;
            }
            if self.beside[self.line[i]].is_some() {
                return Some(i);
            }
        }
        None
    }

    /// Joins the cells of one net that are beside each other at a place but for a hair.
    fn join_over_hair(&mut self, place: usize, y: f64) {
        let before = self.cell_before(place, y);
        let after = if place + 1 < self.line.len() {
            self.cell_after(place + 1, y)
        } else {
            None
        };
        let own = Some(place).filter(|&i| self.beside[self.line[i]].is_some());
        let pairs = if own.is_some() {
            [before.zip(own), own.zip(after)]
        } else {
            [before.zip(after), None]
        };
        for (a, b) in pairs.into_iter().flatten() {
            let [from, to] = [a + 1, b].map(|i| &self.edges[self.line[i]]);
            let cells = self.beside[self.line[a]].zip(self.beside[self.line[b]]);
            self.joined.extend(cells.filter(|(a, b)| {
                from.room(to, y) <= GAP && self.cells[*a].net == self.cells[*b].net
            }));
        }
    }

    /// The sides of a cell at a height.
    fn sides(&self, cell: usize, y: f64) -> [f64; 2] {
        let cell = &self.cells[cell];
        [cell.left, cell.right].map(|i| self.edges[i].x(y))
    }

    /// Joins the cells of one net that end at a height with those that start on them. `corners` are those at this height,
    /// and `found` gets each with the cells that it is on.
    fn stack(&mut self, y: f64, corners: &[Corner], found: &mut Vec<(usize, usize, Point)>) {
        let [below, above] = [&mut self.ended, &mut self.started].map(std::mem::take);
        let [below, above] = [below, above].map(|mut cells| {
            let middle = |cell: &usize| self.sides(*cell, y).iter().sum::<f64>();
            cells.sort_by(|a, b| middle(a).total_cmp(&middle(b)));
            cells
        });
        let (mut a, mut b) = (below.iter().peekable(), above.iter().peekable());
        while let (Some(&&i), Some(&&j)) = (a.peek(), b.peek()) {
            let [[from, to], [start, end]] = [i, j].map(|cell| self.sides(cell, y));
            if self.cells[i].net == self.cells[j].net && to.min(end) - from.max(start) > GAP {
                self.joined.push((i, j));
            }
            if to < end {
                a.next();
            } else {
                b.next();
            }
        }
        for corner in corners {
            let x = corner.at.x as f64;
            for cells in [&below, &above] {
                let near = cells.partition_point(|&cell| self.sides(cell, y)[0] <= x + GAP);
                let near = cells.iter().take(near).rev();
                let near = near.take_while(|&&cell| self.sides(cell, y)[1] >= x - GAP);
                let known = found.len();
                found.extend(near.map(|&cell| (cell, corner.zone, corner.at)));
                self.steps += found.len() - known;
            }
            if self.is_over() {
                return;
            }
        }
    }

    /// The cells at a point, or beside it by no more than rounding. The one it is in comes first.
    fn cells_at(&mut self, [x, y]: Xy) -> Vec<usize> {
        let next = self.line.partition_point(|&e| self.edges[e].x(y) <= x);
        let mut found: Vec<usize> = Vec::new();
        for i in (0..next).rev() {
            self.steps += 1;
            found.extend(self.beside[self.line[i]]);
            if x - self.edges[self.line[i]].x(y) > GAP {
                break;
            }
        }
        for &edge in self.line.iter().skip(next) {
            self.steps += 1;
            if self.edges[edge].x(y) - x > GAP {
                break;
            }
            found.extend(self.beside[edge]);
        }
        found
    }
}

/// The copper of the zones on a negative plane, each net less the splits of the others, in connected pieces.
pub(super) struct Pieces {
    /// The pieces that each zone has copper in, by index into the board, with the corners of its outline on them.
    zones: BTreeMap<usize, BTreeMap<usize, BTreeSet<Point>>>,
    /// The nets with copper at the places that were asked for, each with its piece. `None` beyond the limit: then every
    /// zone is one piece with its own number.
    at: Option<HashMap<Point, Vec<(NetId, usize)>>>,
}

impl Pieces {
    /// The pieces of a plane. `places` are those that [`Pieces::at`] can be asked for.
    pub(super) fn of<'a>(
        board: &'a Board,
        zones: &mut PlaneZones<'a>,
        places: impl IntoIterator<Item = Point>,
    ) -> Self {
        let levels = levels(zones);
        let corners = corners(zones, &levels);
        let edges = edges(zones, &levels);
        let limit = MAX_STEPS + EDGE_STEPS * edges.len();
        let places = places.into_iter().collect();
        Self::cut(board, zones, places, &levels, edges, &corners, limit).unwrap_or_else(|| {
            let mut whole: BTreeMap<_, BTreeMap<_, BTreeSet<_>>> = BTreeMap::new();
            for Corner { at, zone, .. } in corners {
                let pieces = whole.entry(zone).or_default();
                pieces.entry(zone).or_default().insert(at);
            }
            Self {
                zones: whole,
                at: None,
            }
        })
    }

    /// Cuts the plane into cells and joins them. `None` when that takes too many steps.
    fn cut<'a>(
        board: &'a Board,
        zones: &mut PlaneZones<'a>,
        places: BTreeSet<Point>,
        levels: &[f64],
        edges: Vec<Edge>,
        mut corners: &[Corner],
        limit: usize,
    ) -> Option<Self> {
        let mut ends: Vec<usize> = (0..edges.len()).collect();
        ends.sort_by(|&a, &b| edges[a].high[1].total_cmp(&edges[b].high[1]));
        let (mut starts, mut ends) = ((0..edges.len()).peekable(), ends.into_iter().peekable());
        // A place on the edge of an area belongs to it. The best height comes first in `rank`.
        let asked = places.into_iter().flat_map(|place| {
            let [x, y] = at(place);
            let heights = [y, y - GAP, y + GAP].into_iter().enumerate();
            heights.map(move |(rank, y)| ([x, y], rank, place))
        });
        let mut asked: Vec<(Xy, usize, Point)> = asked.collect();
        asked.sort_by(|a, b| a.0[1].total_cmp(&b.0[1]));
        let mut asked = asked.into_iter().peekable();

        let (mut on_corners, mut on_places) = (Vec::new(), Vec::new());
        let mut levels = levels.iter().copied().peekable();
        let mut sweep = Sweep::new(board, zones, edges, limit);
        loop {
            let crossing = sweep.crossings.peek().map(|c| c.y);
            let level = levels.peek().copied();
            let heights = [crossing, level].into_iter().flatten();
            let Some(y) = heights.min_by(f64::total_cmp) else {
                break;
            };
            while let Some((place, rank, point)) = asked.next_if(|(place, ..)| place[1] < y) {
                let cells = sweep.cells_at(place).into_iter();
                on_places.extend(cells.map(|cell| (rank, point, cell)));
                if sweep.is_over() {
                    return None;
                }
            }
            levels.next_if(|level| *level <= y);
            sweep.cross(y);
            while let Some(edge) = ends.next_if(|&e| sweep.edges[e].high[1] <= y) {
                sweep.remove(edge, y);
            }
            while let Some(edge) = starts.next_if(|&e| sweep.edges[e].low[1] <= y) {
                sweep.insert(edge, y);
            }
            sweep.settle(y);
            let here = corners.partition_point(|c| c.y <= y);
            let (now, later) = corners.split_at(here);
            corners = later;
            sweep.stack(y, now, &mut on_corners);
            if sweep.is_over() {
                return None;
            }
        }

        let mut sets = Sets::new(sweep.cells.len());
        for &(a, b) in &sweep.joined {
            sets.join(a, b);
        }
        let mut zones: BTreeMap<usize, BTreeMap<usize, BTreeSet<Point>>> = BTreeMap::new();
        for (i, cell) in sweep.cells.iter().enumerate() {
            for &zone in &cell.zones {
                zones
                    .entry(zone)
                    .or_default()
                    .entry(sets.find(i))
                    .or_default();
            }
        }
        for (cell, zone, point) in on_corners {
            let pieces = zones.get_mut(&zone);
            if let Some(piece) = pieces.and_then(|p| p.get_mut(&sets.find(cell))) {
                piece.insert(point);
            }
        }
        let mut at: HashMap<Point, Vec<(NetId, usize)>> = HashMap::new();
        on_places.sort_by_key(|(rank, ..)| *rank);
        for (_, point, cell) in on_places {
            let found = (sweep.cells[cell].net, sets.find(cell));
            at.entry(point).or_default().push(found);
        }
        Some(Self {
            zones,
            at: Some(at),
        })
    }

    /// The pieces that a zone of the board has copper in, each with its corners there.
    pub(super) fn of_zone(&self, zone: usize) -> impl Iterator<Item = (usize, &BTreeSet<Point>)> {
        let pieces = self.zones.get(&zone).into_iter().flatten();
        pieces.map(|(piece, corners)| (*piece, corners))
    }

    /// The piece of a net at a place where a zone of it wins.
    pub(super) fn at(&self, place: Point, net: NetId, zone: usize) -> Option<usize> {
        let Some(at) = &self.at else {
            return Some(zone);
        };
        let found = at.get(&place)?.iter().find(|(of, _)| *of == net);
        found.map(|(_, piece)| *piece)
    }
}

/// The net of the zone that wins where those of `inside` lie, and the zones of this net that no other net takes away.
/// `compared` counts the pairs of zones that were needed for it.
fn owners(
    board: &Board,
    zones: &mut PlaneZones<'_>,
    inside: &[usize],
    compared: &mut usize,
) -> Option<(NetId, Vec<usize>)> {
    let all = inside.iter().map(|&i| zones.indices()[i]);
    let all: Vec<(usize, &Zone)> = all.filter_map(|i| Some((i, board.zones.get(i)?))).collect();
    // Only zones of one priority have to be compared.
    let highest = all.iter().map(|(_, zone)| zone.priority).max()?;
    let first = all.iter().filter(|(_, zone)| zone.priority == highest);
    let first: Vec<usize> = first.map(|(i, _)| *i).collect();
    *compared += first.len().saturating_sub(1);
    let net = board.zones.get(zones.winner(first)?)?.net?;
    let (mut own, others): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|(_, zone)| zone.net == Some(net));
    let highest = others.iter().map(|(_, zone)| zone.priority).max();
    own.retain(|(i, zone)| {
        let mut equal = others.iter().filter(|(_, o)| o.priority == zone.priority);
        Some(zone.priority) >= highest
            && equal.all(|(other, _)| {
                *compared += 1;
                zones.winner([*i.min(other), *i.max(other)]) == Some(*i)
            })
    });
    Some((net, own.into_iter().map(|(i, _)| i).collect()))
}

/// The heights of all corners, without those less than [`GAP`] above another: zones that end beside each other but for
/// rounding then end at one height.
fn levels(zones: &PlaneZones<'_>) -> Vec<f64> {
    let points = zones.rings().flat_map(|(_, rings)| rings.iter().flatten());
    let mut heights: Vec<f64> = points.map(|p| p.y as f64).collect();
    heights.sort_by(f64::total_cmp);
    heights.dedup_by(|next, kept| *next - *kept <= GAP);
    heights
}

/// The level of a height.
fn level(levels: &[f64], y: f64) -> f64 {
    let level = levels.partition_point(|l| *l <= y).saturating_sub(1);
    levels.get(level).copied().unwrap_or(y)
}

/// The corners of the outlines of all zones in the order of their heights.
fn corners(zones: &PlaneZones<'_>, levels: &[f64]) -> Vec<Corner> {
    let outlines = zones.indices().iter().zip(zones.rings());
    let corners = outlines.flat_map(|(&zone, (_, rings))| {
        let outline = rings.first().into_iter().flatten();
        outline.map(move |&at| Corner {
            y: level(levels, at.y as f64),
            at,
            zone,
        })
    });
    let mut corners: Vec<Corner> = corners.collect();
    corners.sort_by(|a, b| a.y.total_cmp(&b.y));
    corners
}

/// The edges of all zones in the order of their lower ends.
fn edges(zones: &PlaneZones<'_>, levels: &[f64]) -> Vec<Edge> {
    let placed = |p: Point| [p.x as f64, level(levels, p.y as f64)];
    let mut edges = Vec::new();
    for (zone, rings) in zones.rings().map(|(_, rings)| rings).enumerate() {
        for (ring, points) in rings.iter().enumerate() {
            let next = points.iter().cycle().skip(1);
            for (from, to) in points.iter().zip(next) {
                let (from, to) = (placed(*from), placed(*to));
                let (low, high, turn) = if from[1] < to[1] {
                    (from, to, 1)
                } else {
                    (to, from, -1)
                };
                if low[1] < high[1] {
                    edges.push(Edge {
                        low,
                        high,
                        ring: (zone, ring),
                        turn,
                    });
                }
            }
        }
    }
    edges.sort_by(|a, b| a.low[1].total_cmp(&b.low[1]));
    edges
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Net;
    use crate::geometry::Contour;
    use crate::layer::Layer;

    const PLANE: Layer = Layer::Copper(1);

    fn board(zones: Vec<Zone>) -> Board {
        Board {
            nets: vec![Net::new("A"), Net::new("B")],
            zones,
            ..Board::default()
        }
    }

    fn zone(net: NetId, outline: Contour) -> Zone {
        Zone {
            net: Some(net),
            ..Zone::new(PLANE, outline)
        }
    }

    /// Whether a plane is cut in no more than some steps for each edge, and the edges.
    fn is_cut_within(board: &Board, steps: usize) -> (bool, usize) {
        let mut zones = PlaneZones::new(board, PLANE);
        let levels = levels(&zones);
        let (edges, corners) = (edges(&zones, &levels), corners(&zones, &levels));
        let count = edges.len();
        let limit = steps * count;
        let places = BTreeSet::new();
        let cut = Pieces::cut(board, &mut zones, places, &levels, edges, &corners, limit);
        (cut.is_some(), count)
    }

    /// PV-RAT-1.4, PV-LIMIT-1.2: the work for splits grows with their corners, and not with how many lie beside each other.
    #[test]
    fn round_splits_take_steps_by_their_corners() {
        for side in [5, 32] {
            let end = Point::from_mm(4.0 * f64::from(side), 4.0 * f64::from(side));
            let mut zones = vec![zone(0, Contour::rect(Point::default(), end))];
            let places = (0..side * side).map(|i| (i % side, i / side));
            zones.extend(places.map(|(i, k)| {
                // No two of them have a corner at one height.
                let x = 4.0 * f64::from(i) + 2.0;
                let y = 4.0 * f64::from(k) + 2.0 + 0.001 * f64::from(i);
                let radius = Point::from_mm(1.0, 0.0).x;
                zone(1, Contour::circle(Point::from_mm(x, y), radius))
            }));
            let board = board(zones);
            let (is_cut, edges) = is_cut_within(&board, EDGE_STEPS / 2);
            assert!(is_cut, "{side} times {side} splits with {edges} edges");
        }
    }
}
