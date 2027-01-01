//! What the splits of other nets leave of the zones on a negative plane.

use std::collections::{BTreeMap, BTreeSet};

use super::copper::{GAP, at};
use crate::board::{Board, NetId};
use crate::geometry::Point;
use crate::plane::PlaneZones;
use crate::plane2d::{Xy, bounds, cross, length, less};
use crate::sets::Sets;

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

    /// Where the insides of two edges cross.
    fn crossing(&self, other: &Self) -> Option<Xy> {
        let (d, e) = (less(self.high, self.low), less(other.high, other.low));
        let start = less(other.low, self.low);
        // Not a number or infinite for parallel edges, which is in no range.
        let [t, u] = [e, d].map(|way| cross(start, way) / cross(d, e));
        let is_inside = |t: f64| t > 0.0 && t < 1.0;
        (is_inside(t) && is_inside(u))
            .then(|| [self.low[0] + d[0] * t, self.low[1] + d[1] * t])
            .filter(|p| {
                self.low[1].max(other.low[1]) < p[1] && p[1] < self.high[1].min(other.high[1])
            })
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

/// Copper of one net between two edges in a level band.
struct Cell {
    net: NetId,
    /// The zones of the net that no other net takes away here, by index into the board.
    zones: Vec<usize>,
    left: usize,
    right: usize,
}

/// A level band that no edge starts, ends or crosses another in.
struct Band {
    low: f64,
    high: f64,
    /// Its cells from left to right, by their places in a common list.
    cells: std::ops::Range<usize>,
}

/// The copper of the zones on a negative plane, each net less the splits of the others, in connected pieces.
pub(super) struct Pieces {
    edges: Vec<Edge>,
    bands: Vec<Band>,
    cells: Vec<Cell>,
    /// The piece of each cell.
    piece_of: Vec<usize>,
    /// The zones of each piece, by index into the board, with the corners of their outlines on it.
    zones: BTreeMap<usize, BTreeMap<usize, BTreeSet<Point>>>,
}

impl Pieces {
    /// Cuts the plane at every height where an edge starts, ends or crosses another. Between two of these heights the
    /// edges keep their order, so that one zone wins from each to the next.
    pub(super) fn of(board: &Board, zones: &mut PlaneZones<'_>) -> Self {
        let level = levels(zones);
        let edges = edges(zones, &level);
        let mut heights: Vec<f64> = crossings(&edges).iter().map(|[_, y]| *y).collect();
        heights.extend(&level);
        heights.sort_by(f64::total_cmp);
        heights.dedup();

        let mut all = Self {
            edges,
            bands: Vec::new(),
            cells: Vec::new(),
            piece_of: Vec::new(),
            zones: BTreeMap::new(),
        };
        let mut joined = Vec::new();
        let mut next = 0;
        let mut active: Vec<usize> = Vec::new();
        for &[low, high] in heights.array_windows::<2>() {
            active.retain(|&i| all.edges[i].high[1] > low);
            while all.edges.get(next).is_some_and(|e| e.low[1] <= low) {
                active.push(next);
                next += 1;
            }
            let first = all.cells.len();
            all.fill(board, zones, &active, f64::midpoint(low, high), &mut joined);
            let band = Band {
                low,
                high,
                cells: first..all.cells.len(),
            };
            if let Some(below) = all.bands.last() {
                all.join(below, &band, &mut joined);
            }
            all.bands.push(band);
        }
        let mut sets = Sets::new(all.cells.len());
        for (a, b) in joined {
            sets.join(a, b);
        }
        all.piece_of = (0..all.cells.len()).map(|i| sets.find(i)).collect();
        all.find_corners(&corners(zones, &level));
        all
    }

    /// Adds the cells at a height, between the edges that pass it. `joined` gets those that hang together although a hair
    /// is between them.
    fn fill(
        &mut self,
        board: &Board,
        zones: &mut PlaneZones<'_>,
        active: &[usize],
        y: f64,
        joined: &mut Vec<(usize, usize)>,
    ) {
        let mut row: Vec<(f64, usize)> = active.iter().map(|&i| (self.edges[i].x(y), i)).collect();
        row.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        // How far apart two edges are. Of an edge that is almost level only the distance across it counts.
        let edges = &self.edges;
        let apart = |a: &(f64, usize), b: &(f64, usize)| {
            (b.0 - a.0) * edges[a.1].steepness().max(edges[b.1].steepness())
        };
        let mut turns: BTreeMap<(usize, usize), i32> = BTreeMap::new();
        let mut inside: BTreeSet<usize> = BTreeSet::new();
        // The right side of the last cell.
        let mut last: Option<(f64, usize)> = None;
        for [left, right] in row.array_windows::<2>() {
            let (zone, ring) = edges[left.1].ring;
            *turns.entry((zone, ring)).or_default() += edges[left.1].turn;
            // In the outline, the first ring, and in none of the holes.
            let mut wound = turns.range((zone, 0)..=(zone, usize::MAX));
            let is_inside = turns.get(&(zone, 0)).is_some_and(|n| *n != 0)
                && wound.all(|((_, ring), n)| *ring == 0 || *n == 0);
            if is_inside {
                inside.insert(zone);
            } else {
                inside.remove(&zone);
            }
            if apart(left, right) <= GAP {
                continue;
            }
            let Some((net, zones)) = owners(board, zones, &inside) else {
                continue;
            };
            let near = last.filter(|last| apart(last, left) <= GAP);
            last = Some(*right);
            let number = self.cells.len();
            if let Some(before) = self.cells.last_mut().filter(|_| near.is_some())
                && before.net == net
            {
                if before.zones == zones {
                    before.right = right.1;
                    continue;
                }
                joined.push((number - 1, number));
            }
            self.cells.push(Cell {
                net,
                zones,
                left: left.1,
                right: right.1,
            });
        }
    }

    /// The sides of a cell at a height.
    fn sides(&self, cell: usize, y: f64) -> [f64; 2] {
        let cell = &self.cells[cell];
        [cell.left, cell.right].map(|i| self.edges[i].x(y))
    }

    /// Joins the cells of one net in two bands, where one lies on the other.
    fn join(&self, below: &Band, above: &Band, joined: &mut Vec<(usize, usize)>) {
        let (mut a, mut b) = (
            below.cells.clone().peekable(),
            above.cells.clone().peekable(),
        );
        while let (Some(&i), Some(&j)) = (a.peek(), b.peek()) {
            let [[from, to], [start, end]] = [i, j].map(|cell| self.sides(cell, above.low));
            if self.cells[i].net == self.cells[j].net && to.min(end) - from.max(start) > GAP {
                joined.push((i, j));
            }
            if to < end {
                a.next();
            } else {
                b.next();
            }
        }
    }

    /// Files the zones of every piece with the corners on it, which are in the order of their heights.
    fn find_corners(&mut self, corners: &[Corner]) {
        let mut pieces: BTreeMap<usize, BTreeMap<usize, BTreeSet<Point>>> = BTreeMap::new();
        for band in &self.bands {
            for cell in band.cells.clone() {
                let piece = pieces.entry(self.piece_of[cell]).or_default();
                for &zone in &self.cells[cell].zones {
                    piece.entry(zone).or_default();
                }
            }
            for y in [band.low, band.high] {
                let first = corners.partition_point(|c| c.y < y);
                for corner in corners.iter().skip(first).take_while(|c| c.y <= y) {
                    let x = corner.at.x as f64;
                    for cell in band.cells.clone() {
                        let [left, right] = self.sides(cell, y);
                        let is_on = left - GAP <= x && x <= right + GAP;
                        let piece = pieces.get_mut(&self.piece_of[cell]).filter(|_| is_on);
                        if let Some(zone) = piece.and_then(|p| p.get_mut(&corner.zone)) {
                            zone.insert(corner.at);
                        }
                    }
                }
            }
        }
        self.zones = pieces;
    }

    /// The pieces that a zone of the board has copper in, each with its corners there.
    pub(super) fn of_zone(&self, zone: usize) -> impl Iterator<Item = (usize, &BTreeSet<Point>)> {
        let pieces = self.zones.iter();
        pieces.filter_map(move |(piece, zones)| Some((*piece, zones.get(&zone)?)))
    }

    /// The piece of a net at a point, or no further away than rounding.
    pub(super) fn at(&self, p: Point, net: NetId) -> Option<usize> {
        let [x, y] = at(p);
        let first = self.bands.partition_point(|b| b.high < y - GAP);
        let near = self.bands.iter().skip(first);
        let near = near.take_while(|b| b.low <= y + GAP);
        let cells = near.flat_map(|band| {
            let height = y.clamp(band.low, band.high);
            band.cells.clone().map(move |cell| (cell, height))
        });
        let away = cells.filter(|(cell, _)| self.cells[*cell].net == net);
        let away = away.map(|(cell, height)| {
            let [left, right] = self.sides(cell, height);
            (
                (left - x).max(x - right).max(0.0) + (y - height).abs(),
                cell,
            )
        });
        let nearest = away.min_by(|a, b| a.0.total_cmp(&b.0));
        nearest
            .filter(|(away, _)| *away <= 2.0 * GAP)
            .map(|(_, cell)| self.piece_of[cell])
    }
}

/// The net of the zone that wins where those of `inside` lie, and the zones of this net that no other net takes away.
fn owners(
    board: &Board,
    zones: &mut PlaneZones<'_>,
    inside: &BTreeSet<usize>,
) -> Option<(NetId, Vec<usize>)> {
    let all: Vec<usize> = inside.iter().map(|&i| zones.indices()[i]).collect();
    let net_of = |zone: usize| board.zones.get(zone)?.net;
    let net = net_of(zones.winner(all.iter().copied())?)?;
    let (own, others): (Vec<_>, Vec<_>) = all.iter().partition(|zone| net_of(**zone) == Some(net));
    let mut own: Vec<usize> = own;
    own.retain(|&zone| {
        let mut others = others.iter();
        others.all(|&other: &usize| {
            let pair = [zone.min(other), zone.max(other)];
            zones.winner(pair) == Some(zone)
        })
    });
    Some((net, own))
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

/// The places where edges cross. The edges are in the order of their lower ends.
fn crossings(edges: &[Edge]) -> Vec<Xy> {
    let mut found = Vec::new();
    let mut active: Vec<(usize, [Xy; 2])> = Vec::new();
    for (i, edge) in edges.iter().enumerate() {
        active.retain(|(_, [_, high])| high[1] > edge.low[1]);
        let own = bounds([edge.low, edge.high]);
        let near = active
            .iter()
            .filter(|(_, [low, high])| low[0] <= own[1][0] && high[0] >= own[0][0]);
        found.extend(near.filter_map(|(k, _)| edge.crossing(&edges[*k])));
        active.push((i, own));
    }
    found
}
