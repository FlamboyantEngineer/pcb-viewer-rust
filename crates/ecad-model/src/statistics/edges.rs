//! Distances between areas, and how wide an area or a gap is at each place of its boundary.

use std::cell::Cell;
use std::collections::BTreeSet;

use super::area::Region;
use super::boxes::{Boxes, bounds_of, box_gap, is_near};
use crate::plane2d::{Xy, along, between, cross, dot, length, less, nearest_on};
use crate::sets::Sets;

/// Where a segment crosses the height `y`, or rather a hair above it: a corner at that height is in the edges that go up
/// from it. They all get the exact place of the corner.
fn crossing([a, b]: [Xy; 2], y: f64) -> Option<f64> {
    let (low, high) = match (a[1] > y, b[1] > y) {
        (false, true) => (a, b),
        (true, false) => (b, a),
        (true, true) | (false, false) => return None,
    };
    Some(low[0] + (y - low[1]) * (high[0] - low[0]) / (high[1] - low[1]))
}

/// Most pairs of edges that [`gap_between`] compares one by one. Filing the edges by place is quicker for more.
const MAX_PAIRS: usize = 50_000;

/// The shortest way from the boundary of `a` to that of `b`, for two small areas. For one area and a whole layer there is
/// [`Edges::from_area`]. `None` when it is longer than `limit` millimetres.
pub(super) fn gap_between(a: &Region, b: &Region, limit: f64) -> Option<Gap> {
    let (from, to) = (a.bounds(), b.bounds());
    // Only edges that face the other area can be nearest.
    let apart = |p: Xy, q: Xy| length(less(q, p));
    // Two corners that face each other are a first bound.
    let middle = [0, 1].map(|k| f64::midpoint(to[k], to[k + 2]));
    let facing = |r: &Region, p: Xy| {
        let corners = r.edges().map(|[q, _]| q);
        corners.min_by(|&q, &s| apart(p, q).total_cmp(&apart(p, s)))
    };
    let near = facing(a, middle)?;
    let bound = apart(near, facing(b, near)?).min(limit) * (1.0 + 1e-9);
    let those = |r: &Region, other: [f64; 4]| -> Vec<[Xy; 2]> {
        let edges = r.edges();
        edges
            .filter(|&e| box_gap(bounds_of(e), other) <= bound)
            .collect()
    };
    let (ours, others) = (those(a, to), those(b, from));
    if ours.len().saturating_mul(others.len()) > MAX_PAIRS {
        return Edges::new([(0, b)]).from_area(a, bound.min(limit), |_| true);
    }
    let mut best: Option<Gap> = None;
    for edge in ours {
        for &other in &others {
            let [from, to] = between(edge, other);
            let width = apart(from, to);
            if width <= limit && best.is_none_or(|b| width < b.width) {
                best = Some(Gap {
                    width,
                    from,
                    to,
                    tag: 0,
                });
            }
        }
    }
    best
}

/// The shortest way between two areas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Gap {
    /// Its length, millimetres. 0 where they touch or overlap.
    pub width: f64,
    pub from: Xy,
    pub to: Xy,
    /// The tag of the area at `to`.
    pub tag: usize,
}

/// How far across an area or a gap is at one place of its boundary.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::struct_field_names,
    reason = "the width is one of the things known of it"
)]
pub(super) struct Width {
    /// The diameter of the largest circle that touches the boundary at `from`, millimetres.
    pub width: f64,
    pub from: Xy,
    /// The place of the boundary across from it.
    pub to: Xy,
    /// The tags of the areas at both places.
    pub tags: [usize; 2],
    /// Whether it is one of the places spaced evenly along the boundary, which make up a distribution. The others are
    /// there so that no narrow place is missed between them.
    pub is_sample: bool,
}

/// A place of a boundary with nothing across from it up to the limit.
#[derive(Debug, Clone, Copy)]
pub(super) struct Beyond {
    pub from: Xy,
    /// The tag of its area.
    pub tag: usize,
    /// As [`Width::is_sample`].
    is_sample: bool,
}

/// What was looked at along some boundaries.
#[derive(Debug, Default)]
pub(super) struct Widths {
    pub found: Vec<Width>,
    pub beyond: Vec<Beyond>,
}

impl Widths {
    /// How many samples have nothing across from them, or places where the areas are too small for a sample.
    pub fn count_beyond(&self) -> usize {
        let samples = self.beyond.iter().filter(|b| b.is_sample).count();
        if samples == 0 {
            self.beyond.len()
        } else {
            samples
        }
    }
}

#[derive(Clone, Copy)]
struct Edge {
    ends: [Xy; 2],
    tag: usize,
}

impl Edge {
    fn length(&self) -> f64 {
        length(less(self.ends[1], self.ends[0]))
    }

    /// The place `way` millimetres from its start.
    fn at(&self, way: f64) -> Xy {
        let d = less(self.ends[1], self.ends[0]);
        along(self.ends[0], d, way / length(d))
    }
}

/// What a circle that grows from one place of a boundary runs into.
#[derive(Clone, Copy)]
enum Across {
    /// The boundary across from it. The second is how far along all boundaries it is.
    Boundary(Width, f64),
    /// Nothing up to the limit. The second is the diameter of a circle that has room there, millimetres.
    Nothing(Beyond, f64),
    /// The boundary beside it, as in a corner.
    Beside,
}

/// A place of a boundary that was looked at.
#[derive(Clone, Copy)]
struct Place {
    /// How far along all boundaries it is.
    at: f64,
    across: Across,
}

/// The way once around a ring.
struct Circuit {
    /// How far along all boundaries it starts.
    start: f64,
    around: f64,
    /// How far from its start the corners are that are points on the side that is measured, in their order.
    points: Vec<f64>,
}

impl Circuit {
    /// Whether the sides at two places run together into a point of this ring. The places are so far along all boundaries,
    /// and `lean` is above 0 where the sides come closer on the way ahead.
    fn runs_together(&self, lean: f64, [from, to]: [f64; 2]) -> bool {
        let is_here = (0.0..=self.around).contains(&(to - self.start));
        if lean.abs() <= LEAN || !is_here {
            return false;
        }
        let [first, last] = if lean > 0.0 { [from, to] } else { [to, from] };
        let way = (last - first).rem_euclid(self.around);
        // A circle touches both sides of a point equally far from it, or nearly so where they are curved.
        let middle = first - self.start + way / 2.0;
        [middle, middle - self.around].into_iter().any(|m| {
            let next = self.points.partition_point(|&p| p < m - way * 0.1);
            self.points.get(next).is_some_and(|&p| p <= m + way * 0.1)
        })
    }
}

/// The edges of some areas, filed by place. Every area has a tag, such as its number in a list.
pub(super) struct Edges {
    all: Vec<Edge>,
    /// The number after the last edge of each ring.
    ring_ends: Vec<usize>,
    /// Where the edges of each cell start in `filed`.
    starts: Vec<usize>,
    filed: Vec<u32>,
    origin: Xy,
    cell: f64,
    columns: usize,
    rows: usize,
}

/// The answer of `ask` for a tag, asked again only for another tag than the last one. The edges of a cell are in the order
/// of their areas, and to compare the nets of two areas takes longer than to measure an edge.
fn once_for_each(ask: impl Fn(usize) -> bool) -> impl Fn(usize) -> bool {
    let last = Cell::new(None);
    move |tag| {
        let known = last.get().filter(|(of, _)| *of == tag);
        let (_, answer) = known.unwrap_or_else(|| (tag, ask(tag)));
        last.set(Some((tag, answer)));
        answer
    }
}

/// Most cells of the grid that files the edges.
const MAX_CELLS: f64 = 1_000_000.0;

impl Edges {
    /// Files the edges of areas, which are [merged](Region::merged) each by itself.
    pub fn new<'a>(areas: impl IntoIterator<Item = (usize, &'a Region)>) -> Self {
        let mut edges = Vec::new();
        let mut ring_ends = Vec::new();
        for (tag, area) in areas {
            for ring in area.rings() {
                let next = ring.iter().cycle().skip(1);
                let ends = ring.iter().zip(next).map(|(&a, &b)| [a, b]);
                let whole = ends.map(|ends| Edge { ends, tag });
                edges.extend(whole.filter(|e| e.length() > 0.0));
                ring_ends.push(edges.len());
            }
        }
        let [origin, size] = if edges.is_empty() {
            [[0.0; 2]; 2]
        } else {
            let [left, bottom, right, top] = bounds_of(edges.iter().flat_map(|e| e.ends));
            [[left, bottom], less([right, top], [left, bottom])]
        };
        // About one cell for each edge, and never a side of more than all the cells.
        let wanted = (edges.len() as f64 * 2.0).clamp(1.0, MAX_CELLS);
        let cell = (size[0] * size[1] / wanted)
            .sqrt()
            .max(size[0].max(size[1]) / wanted)
            .max(1e-6);
        let count = |extent: f64| (extent / cell) as usize + 1;
        let mut out = Self {
            starts: Vec::new(),
            filed: Vec::new(),
            origin,
            cell,
            columns: count(size[0]),
            rows: count(size[1]),
            all: edges,
            ring_ends,
        };
        out.file();
        out
    }

    fn file(&mut self) {
        let mut counts = vec![0; self.columns * self.rows + 1];
        for edge in &self.all {
            self.crossed(edge.ends, |cell| counts[cell + 1] += 1);
        }
        for i in 1..counts.len() {
            counts[i] += counts[i - 1];
        }
        let mut next = counts.clone();
        let mut filed = vec![0; counts.last().copied().unwrap_or(0)];
        for (i, edge) in (0_u32..).zip(&self.all) {
            self.crossed(edge.ends, |cell| {
                filed[next[cell]] = i;
                next[cell] += 1;
            });
        }
        self.starts = counts;
        self.filed = filed;
    }

    fn column(&self, x: f64) -> usize {
        (((x - self.origin[0]) / self.cell).max(0.0) as usize).min(self.columns - 1)
    }

    fn row(&self, y: f64) -> usize {
        (((y - self.origin[1]) / self.cell).max(0.0) as usize).min(self.rows - 1)
    }

    /// Calls `visit` with every cell that a segment passes.
    fn crossed(&self, [a, b]: [Xy; 2], mut visit: impl FnMut(usize)) {
        let (low, high) = if a[1] <= b[1] { (a, b) } else { (b, a) };
        let (first, last) = (self.row(low[1]), self.row(high[1]));
        let slope = (high[0] - low[0]) / (high[1] - low[1]);
        for row in first..=last {
            // The part of the segment in this row.
            let (mut from, mut to) = (low[0], high[0]);
            if first != last {
                let bottom = self.origin[1] + row as f64 * self.cell;
                let at = |y: f64| low[0] + (y.clamp(low[1], high[1]) - low[1]) * slope;
                (from, to) = (at(bottom), at(bottom + self.cell));
            }
            // One hair more, so that rounding leaves no cell out.
            let hair = self.cell * 1e-9;
            let columns = self.column(from.min(to) - hair)..=self.column(from.max(to) + hair);
            for column in columns {
                visit(row * self.columns + column);
            }
        }
    }

    /// Whether there is no boundary at all.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// The numbers of the edges in a cell.
    fn filed_in(&self, cell: usize) -> &[u32] {
        &self.filed[self.starts[cell]..self.starts[cell + 1]]
    }

    fn in_cell(&self, cell: usize) -> impl Iterator<Item = &Edge> {
        self.filed_in(cell).iter().map(|&i| &self.all[i as usize])
    }

    /// The edges in the cells that the box around a segment meets with `margin` more on each side. One in several cells
    /// comes several times.
    fn beside(&self, ends: [Xy; 2], margin: f64) -> impl Iterator<Item = &Edge> {
        let [left, bottom, right, top] = bounds_of(ends);
        let rows = self.row(bottom - margin)..=self.row(top + margin);
        let columns = self.column(left - margin)..=self.column(right + margin);
        let cells = rows.flat_map(move |row| columns.clone().map(move |c| (row, c)));
        cells.flat_map(|(row, column)| self.in_cell(row * self.columns + column))
    }

    /// The edges whose boxes meet a box, of the areas whose tag `counts`, in their order.
    pub fn near_box(
        &self,
        box_: [f64; 4],
        counts: impl Fn(usize) -> bool,
    ) -> impl Iterator<Item = [Xy; 2]> {
        let [left, bottom, right, top] = box_;
        let (rows, columns) = (
            self.row(bottom)..=self.row(top),
            self.column(left)..=self.column(right),
        );
        let cells = rows.flat_map(|row| columns.clone().map(move |c| row * self.columns + c));
        let mut found: Vec<u32> = cells.flat_map(|c| self.filed_in(c)).copied().collect();
        found.sort_unstable();
        found.dedup();
        let edges = found.into_iter().map(|i| self.all[i as usize]);
        edges
            .filter(move |e| counts(e.tag) && is_near(bounds_of(e.ends), box_, 0.0))
            .map(|e| e.ends)
    }

    /// The nearest place to `p` that `accept`s, by its edge and itself, no further than `limit`, and the number of its
    /// edge. Only areas whose tag `counts` are looked at, and nothing is measured of the others: beside a hole of a large
    /// net there can be thousands of edges of its own copper.
    fn nearest(
        &self,
        p: Xy,
        limit: f64,
        counts: impl Fn(usize) -> bool,
        accept: impl Fn(&Edge, Xy) -> bool,
    ) -> Option<(Gap, u32)> {
        let counts = once_for_each(counts);
        let mut best: Option<(Gap, u32)> = None;
        let mut reach = limit;
        let (column, row) = (self.column(p[0]), self.row(p[1]));
        // The cell nearest to a place outside the grid is this far away.
        let mut ring = 0;
        loop {
            // Nothing in this ring or beyond can be nearer than this.
            let outside = [
                (self.origin[0] - p[0])
                    .max(p[0] - self.origin[0] - self.columns as f64 * self.cell),
                (self.origin[1] - p[1]).max(p[1] - self.origin[1] - self.rows as f64 * self.cell),
            ];
            let to_grid = length(outside.map(|v| v.max(0.0)));
            let beyond = (ring as f64 - 1.0).max(0.0) * self.cell;
            let last = self.columns.max(self.rows);
            if ring > last || beyond.max(to_grid) > reach {
                return best;
            }
            let rows = row.saturating_sub(ring)..=(row + ring).min(self.rows - 1);
            for r in rows {
                let is_edge = r.abs_diff(row) == ring;
                let columns = column.saturating_sub(ring)..=(column + ring).min(self.columns - 1);
                for c in columns.filter(|c| is_edge || c.abs_diff(column) == ring) {
                    for &i in self.filed_in(r * self.columns + c) {
                        let edge = &self.all[i as usize];
                        if !counts(edge.tag) {
                            continue;
                        }
                        let to = nearest_on(edge.ends, p);
                        let width = length(less(to, p));
                        let is_nearer = width <= reach && best.is_none_or(|b| width < b.0.width);
                        if is_nearer && accept(edge, to) {
                            reach = width;
                            let (from, tag) = (p, edge.tag);
                            best = Some((
                                Gap {
                                    width,
                                    from,
                                    to,
                                    tag,
                                },
                                i,
                            ));
                        }
                    }
                }
            }
            ring += 1;
        }
    }

    /// The nearest boundary to a place among the areas whose tag `accept`s, no further than `limit` millimetres.
    #[expect(
        clippy::wrong_self_convention,
        reason = "it measures from the argument, and `to` would be no clearer"
    )]
    pub fn from_place(&self, p: Xy, limit: f64, accept: impl Fn(usize) -> bool) -> Option<Gap> {
        self.nearest(p, limit, accept, |_, _| true)
            .map(|(gap, _)| gap)
    }

    /// The tag of the area that a place is in, of areas that do not overlap.
    pub fn around(&self, [x, y]: Xy) -> Option<usize> {
        let place = less([x, y], self.origin);
        let size = [self.columns as f64, self.rows as f64].map(|n| n * self.cell);
        if self.all.is_empty() || (0..2).any(|k| !(0.0..=size[k]).contains(&place[k])) {
            return None;
        }
        let row = self.row(y);
        // The nearest edge to the left has the area on its right side, or the place is in none.
        for column in (0..=self.column(x)).rev() {
            let crossing = |edge: &Edge| {
                let at = crossing(edge.ends, y)?;
                let [a, b] = edge.ends;
                let slope = (b[0] - a[0]) / (b[1] - a[1]);
                // An edge is in several cells, and crosses in one.
                let is_here = at < x && self.column(at) == column;
                is_here.then_some((at, slope, a[1] > b[1], edge.tag))
            };
            let crossings = self.in_cell(row * self.columns + column);
            // Of edges that start in one corner at the height of the place, the nearest is the one that is so a hair
            // above it.
            let nearest = crossings
                .filter_map(crossing)
                .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            if let Some((_, _, is_inside, tag)) = nearest {
                return is_inside.then_some(tag);
            }
        }
        None
    }

    /// Places spaced evenly along the boundary, with the tag of their area.
    pub fn samples(&self, step: f64) -> Vec<(usize, Xy)> {
        let mut out = Vec::new();
        self.walk(step, |edge, at, is_sample| {
            if is_sample {
                out.push((edge.tag, edge.at(at)));
            }
        });
        out
    }

    /// The shortest way from the boundary of `area` to that of an area whose tag `accept`s, no further than `limit`
    /// millimetres. It is measured between boundaries: an area that lies wholly inside another has a distance to its
    /// edge too, so ask [`Region::within`] first where that can happen.
    #[expect(
        clippy::wrong_self_convention,
        reason = "it measures from the argument, and `to` would be no clearer"
    )]
    pub fn from_area(
        &self,
        area: &Region,
        limit: f64,
        accept: impl Fn(usize) -> bool,
    ) -> Option<Gap> {
        let mut best: Option<Gap> = None;
        let mut reach = limit;
        // A place whose boundary is known to be at least so far away. No other place is nearer than that by more than its
        // distance from there, which leaves most of a long boundary without a search.
        let mut far: Option<(Xy, f64)> = None;
        // How much further than needed to look, so that a place with nothing near lets the next ones pass as well. It
        // grows until something is found, or until there is nothing in the whole grid.
        let mut spare = limit;
        let mut is_any = false;
        for ends in area.edges() {
            let long = length(less(ends[1], ends[0]));
            if far.is_some_and(|(p, width)| width - length(less(ends[0], p)) - long > reach) {
                continue;
            }
            let ahead = reach + long + if is_any { reach } else { spare };
            let start = self.from_place(ends[0], ahead, &accept);
            far = Some((ends[0], start.map_or(ahead, |g| g.width)));
            let Some(start) = start else {
                if !is_any && ahead >= self.farthest(ends[0]) {
                    return None;
                }
                spare *= 2.0;
                continue;
            };
            is_any = true;
            let counts = once_for_each(&accept);
            let gap = self.near_segment(ends, start, reach, |e| counts(e.tag));
            if let Some(gap) = gap.filter(|g| best.is_none_or(|b| g.width < b.width)) {
                reach = gap.width;
                best = Some(gap);
            }
        }
        best
    }

    /// The tags of the areas whose boundary is within `margin` millimetres of that of `area`, in their order.
    pub fn touching(&self, area: &Region, margin: f64) -> Vec<usize> {
        let mut found = BTreeSet::new();
        for ends in area.edges() {
            for edge in self.beside(ends, margin) {
                let is_near = || {
                    let [from, to] = between(ends, edge.ends);
                    length(less(to, from)) <= margin
                };
                if !found.contains(&edge.tag) && is_near() {
                    found.insert(edge.tag);
                }
            }
        }
        found.into_iter().collect()
    }

    /// How far the farthest corner of the grid is from a place. No edge is further away.
    fn farthest(&self, p: Xy) -> f64 {
        let size = [self.columns as f64, self.rows as f64];
        length([0, 1].map(|k| {
            let low = self.origin[k] - p[k];
            low.abs().max((low + size[k] * self.cell).abs())
        }))
    }

    /// The shortest way from a segment, or from a place when both its ends are the same, to an edge that `accept`s by the
    /// tag of its area and its ends, no further than `limit` millimetres. It is 0 where the two cross.
    pub fn nearest_to(
        &self,
        ends: [Xy; 2],
        limit: f64,
        accept: impl Fn(usize, [Xy; 2]) -> bool,
    ) -> Option<Gap> {
        let accepted = |e: &Edge| accept(e.tag, e.ends);
        let long = length(less(ends[1], ends[0]));
        if long == 0.0 {
            return self
                .nearest(ends[0], limit, |_| true, |e, _| accepted(e))
                .map(|(g, _)| g);
        }
        // Nothing is nearer to the segment than to its start by more than its length, so most segments end here.
        let (start, _) = self.nearest(ends[0], limit + long, |_| true, |e, _| accepted(e))?;
        self.near_segment(ends, start, limit, accepted)
    }

    /// The shortest way from a segment to an edge that `accept`s, no further than `limit`, from the nearest one to its
    /// start, which keeps the search small.
    fn near_segment(
        &self,
        ends: [Xy; 2],
        start: Gap,
        limit: f64,
        accept: impl Fn(&Edge) -> bool,
    ) -> Option<Gap> {
        let mut best = Some(start).filter(|s| s.width <= limit);
        if start.width - length(less(ends[1], ends[0])) > limit {
            return best;
        }
        let reach = start.width.min(limit);
        for edge in self.beside(ends, reach).filter(|e| accept(e)) {
            let [from, to] = between(ends, edge.ends);
            let width = length(less(to, from));
            if width <= limit && best.is_none_or(|b| width < b.width) {
                best = Some(Gap {
                    width,
                    from,
                    to,
                    tag: edge.tag,
                });
            }
        }
        best
    }

    /// The tags of the areas that a place is in, in their order.
    pub fn containing(&self, p: Xy) -> Vec<usize> {
        let mut inside = BTreeSet::new();
        let row = self.row(p[1]);
        for column in self.column(p[0])..self.columns {
            for edge in self.in_cell(row * self.columns + column) {
                let Some(x) = crossing(edge.ends, p[1]) else {
                    continue;
                };
                // An edge is in every cell that it passes. It counts in the one where it crosses the line to the right.
                if x > p[0] && self.column(x) == column && !inside.remove(&edge.tag) {
                    inside.insert(edge.tag);
                }
            }
        }
        inside.into_iter().collect()
    }

    /// How wide the areas are along their boundary, with a sample every `step` millimetres. Places where they are wider
    /// than `limit` millimetres, and corners, where no two edges face each other, have none.
    pub fn widths(&self, step: f64, limit: f64) -> Widths {
        found(&self.across(step, limit, limit, 1.0))
    }

    /// How wide the gaps between and inside the areas are, as [`Edges::widths`].
    pub fn gaps(&self, step: f64, limit: f64) -> Widths {
        found(&self.across(step, limit, limit, -1.0))
    }

    /// The [widths](Edges::widths) of the areas, and the narrowest place of each neck: a stretch that widens to
    /// [`NECK`] times that place wherever it ends in more of the area. The branches of a stretch are one neck. The ends
    /// are looked for so far beyond the limit that every neck up to it is found.
    pub fn widths_and_necks(&self, step: f64, limit: f64) -> (Widths, Vec<Width>) {
        let rings = self.across(step, limit, limit * NECK, 1.0);
        let necks = necks(&rings);
        (found(&rings), necks)
    }

    /// What is across from each place of the boundary up to `limit`, ring by ring. How much room there is beyond that is
    /// told up to `farthest`.
    fn across(&self, step: f64, limit: f64, farthest: f64, inward: f64) -> Vec<Vec<Place>> {
        let mut starts = Vec::with_capacity(self.all.len());
        let mut whole = 0.0;
        for edge in &self.all {
            starts.push(whole);
            whole += edge.length();
        }
        let mut rings: Vec<Vec<Place>> = Vec::new();
        // The edge across from the last place. It is most often the one across from the next place too.
        let mut last = None;
        let mut ahead = None;
        let mut look = |edge: &Edge, at: f64, from: Xy, normal: Xy, is_sample, ring: &Circuit| {
            let nothing = |room: f64| {
                let beyond = Beyond {
                    from,
                    tag: edge.tag,
                    is_sample,
                };
                Across::Nothing(beyond, room)
            };
            let across = match self.opposite(from, normal, farthest, &mut last) {
                Opposite::Nothing => nothing(farthest),
                Opposite::Boundary(Gap { width: room, .. }, _) | Opposite::Beside(room)
                    if room >= limit =>
                {
                    nothing(room)
                }
                Opposite::Boundary(gap, i) => {
                    let width = Width {
                        width: gap.width,
                        from,
                        to: gap.to,
                        tags: [edge.tag, gap.tag],
                        is_sample,
                    };
                    let i = i as usize;
                    let way = length(less(gap.to, self.all[i].ends[0]));
                    let ahead = [normal[1] * inward, -normal[0] * inward];
                    let lean = lean(&width, ahead);
                    if ring.runs_together(lean, [at, starts[i] + way]) {
                        Across::Beside
                    } else {
                        Across::Boundary(width, starts[i] + way)
                    }
                }
                Opposite::Beside(_) => Across::Beside,
            };
            Place { at, across }
        };
        let mut due = step / 2.0;
        for range in self.rings() {
            let mut ring = Vec::new();
            let circuit = self.circuit(range.clone(), &starts, inward);
            for i in range.clone() {
                let edge = &self.all[i];
                let next = if i + 1 < range.end {
                    i + 1
                } else {
                    range.start
                };
                let next = &self.all[next];
                let d = less(edge.ends[1], edge.ends[0]);
                let long = length(d);
                // The area is on the left of its edges.
                let normal = [-d[1] / long * inward, d[0] / long * inward];
                // Beside the middle of a chord the next chord cuts into the circle, so a round area would have hardly any
                // samples. An edge this short has the width at its middle everywhere.
                let half = long / 2.0;
                let middle = look(
                    edge,
                    starts[i] + half,
                    edge.at(half),
                    normal,
                    false,
                    &circuit,
                );
                let first = ring.len();
                due = steps(due, step, long, |way, is_sample| {
                    let at = starts[i] + way;
                    let place = match middle.across {
                        _ if !is_sample => middle,
                        Across::Boundary(width, across) if long * 8.0 <= width.width => {
                            let width = Width { is_sample, ..width };
                            Place {
                                at,
                                across: Across::Boundary(width, across),
                            }
                        }
                        _ => look(edge, at, edge.at(way), normal, is_sample, &circuit),
                    };
                    ring.push(place);
                });
                let ends = [starts[i], starts[i] + long];
                let ends = taper_ends(
                    &ring[first..],
                    ends,
                    less(edge.ends[1], edge.ends[0]),
                    |at| look(edge, at, edge.at(at - starts[i]), normal, false, &circuit),
                );
                if !ends.is_empty() {
                    ring.extend(ends);
                    ring[first..].sort_by(|a, b| a.at.total_cmp(&b.at));
                }
                if let Some(toward) = self.corner_direction([edge, next], limit, inward, &mut ahead)
                {
                    ring.push(look(
                        edge,
                        starts[i] + long,
                        edge.ends[1],
                        toward,
                        false,
                        &circuit,
                    ));
                }
            }
            rings.push(ring);
        }
        rings
    }

    /// The way around a ring and its points on the side that is measured.
    fn circuit(&self, range: std::ops::Range<usize>, starts: &[f64], inward: f64) -> Circuit {
        let edges = self.all[range.clone()].iter().zip(&starts[range]);
        let start = edges.clone().next().map_or(0.0, |(_, &at)| at);
        let around = edges.clone().map(|(e, _)| e.length()).sum();
        let mut points = Vec::new();
        for ((a, at), (b, _)) in edges.clone().zip(edges.cycle().skip(1)) {
            let [d, e] = [a, b].map(|e| less(e.ends[1], e.ends[0]));
            if cross(d, e) * inward > 0.0
                && dot(d, e) < (POINT_TURN - ANGLE_MARGIN) * a.length() * b.length()
            {
                points.push(at + a.length() - start);
            }
        }
        Circuit {
            start,
            around,
            points,
        }
    }

    /// The direction from the end of `edge` to the nearest boundary that it points at, for a corner that stands out into
    /// the side that is measured. The narrowest place is often at such a corner, and none of its edges faces there.
    fn corner_direction(
        &self,
        [edge, next]: [&Edge; 2],
        limit: f64,
        inward: f64,
        last: &mut Option<u32>,
    ) -> Option<Xy> {
        let corner = edge.ends[1];
        let [before, after] = [edge, next].map(|e| {
            let d = less(e.ends[1], e.ends[0]);
            d.map(|v| v / length(d))
        });
        let turn = dot(before, after);
        if turn >= CURVE_TURN + ANGLE_MARGIN || cross(before, after) * inward >= 0.0 {
            return None;
        }
        let ahead = [before[0] - after[0], before[1] - after[1]];
        let ahead = ahead.map(|v| v / length(ahead));
        if turn > SMALL_TURN + ANGLE_MARGIN {
            return Some(ahead);
        }
        // The circle straight ahead keeps the search small. Where it meets nothing at all, no way at up to 45 degrees
        // from it meets anything within 0.7 of the limit.
        let limit = match self.opposite(corner, ahead, limit, last) {
            Opposite::Boundary(gap, _) => length(less(gap.to, corner)) * (1.0 + 1e-9),
            Opposite::Nothing if turn >= 0.0 => return None,
            Opposite::Nothing | Opposite::Beside(_) => limit,
        };
        let is_ahead = |_: &Edge, to: Xy| {
            let v = less(to, corner);
            dot(v, v) > 0.0 && dot(v, before) >= 0.0 && dot(v, after) <= 0.0
        };
        let (gap, _) = self.nearest(corner, limit, |_| true, is_ahead)?;
        Some(less(gap.to, corner).map(|v| v / gap.width))
    }

    /// The numbers of the edges of each ring.
    fn rings(&self) -> impl Iterator<Item = std::ops::Range<usize>> {
        let starts = std::iter::once(&0).chain(&self.ring_ends);
        let rings = starts.zip(&self.ring_ends).map(|(&start, &end)| start..end);
        rings.filter(|r| !r.is_empty())
    }

    /// Calls `visit` for the middle of every edge and for a place every `step` millimetres along the boundary, with
    /// the edge, the way from its start and whether it is one of the even steps.
    fn walk(&self, step: f64, mut visit: impl FnMut(&Edge, f64, bool)) {
        let mut due = step / 2.0;
        for edge in &self.all {
            due = steps(due, step, edge.length(), |way, is_sample| {
                visit(edge, way, is_sample);
            });
        }
    }

    /// The largest circle that touches the boundary at `from` on the side of `normal` and crosses no edge. It shrinks to
    /// each edge that cuts into it, first to the one in `last`, which gets the number of the one that stopped it.
    fn opposite(&self, from: Xy, normal: Xy, limit: f64, last: &mut Option<u32>) -> Opposite {
        let mut radius = limit / 2.0;
        let mut stopped_by = None;
        if let Some(edge) = last.and_then(|i| self.all.get(i as usize))
            && shrink(&mut radius, edge.ends, from, normal)
        {
            stopped_by = *last;
        }
        // Rings of cells around the start: what is near makes the circle small before the far cells are looked at.
        let (column, row) = (self.column(from[0]), self.row(from[1]));
        let mut ring = 0;
        loop {
            let center = along(from, normal, radius);
            let columns = [
                self.column(center[0] - radius),
                self.column(center[0] + radius),
            ];
            let rows = [self.row(center[1] - radius), self.row(center[1] + radius)];
            let farthest = [
                columns[0].abs_diff(column),
                columns[1].abs_diff(column),
                rows[0].abs_diff(row),
                rows[1].abs_diff(row),
            ];
            if farthest.into_iter().all(|f| ring > f) {
                break;
            }
            let ring_rows = row.saturating_sub(ring).max(rows[0])..=(row + ring).min(rows[1]);
            for r in ring_rows {
                let is_end = r.abs_diff(row) == ring;
                let mut column_at = column.saturating_sub(ring).max(columns[0]);
                let end = (column + ring).min(columns[1]);
                while column_at <= end {
                    let is_ring = is_end || column_at.abs_diff(column) == ring;
                    if !is_ring {
                        // Only the two ends of the row are in the ring.
                        column_at = column + ring;
                        continue;
                    }
                    let cell = r * self.columns + column_at;
                    for &i in self.filed_in(cell) {
                        if shrink(&mut radius, self.all[i as usize].ends, from, normal) {
                            stopped_by = Some(i);
                        }
                    }
                    column_at += 1;
                }
            }
            ring += 1;
        }
        *last = stopped_by;
        // Only a boundary across the circle makes a width. At a corner, and at the round end of a line, the circle
        // touches on one side.
        if radius * 2.0 >= limit {
            return Opposite::Nothing;
        }
        let center = along(from, normal, radius);
        let is_across = |edge: &Edge, _: Xy| {
            let way = less(nearest_on(edge.ends, center), center);
            let far = length(way);
            // Beside the chords of a curve the circle stops a little early.
            far <= radius * 1.01 && dot(way, normal) >= far * (ACROSS - ANGLE_MARGIN)
        };
        let pole = along(center, normal, radius);
        let Some((found, i)) = self.nearest(pole, radius * 0.53, |_| true, is_across) else {
            return Opposite::Beside(radius * 2.0);
        };
        let to = nearest_on(self.all[i as usize].ends, center);
        let width = radius * 2.0;
        let tag = found.tag;
        Opposite::Boundary(
            Gap {
                width,
                from,
                to,
                tag,
            },
            i,
        )
    }
}

/// What [`Edges::opposite`] finds.
enum Opposite {
    /// The boundary across the circle and the number of its edge.
    Boundary(Gap, u32),
    Nothing,
    /// The boundary beside the place, with the diameter of the circle.
    Beside(f64),
}

/// How much the cosine of an angle can be off by the rounding of coordinates: one or two thousandths of a degree at the
/// limits here. Drawn angles and the chords of circles are often at exactly such a limit, and count as at it.
const ANGLE_MARGIN: f64 = 1e-5;

/// The cosine of 30 degrees. Two sides that are out of parallel by up to that angle face each other: the circle between
/// them touches the second one so far from the place opposite the first.
const ACROSS: f64 = 0.866_025_403_784_438_6;

/// The sine of 4 degrees. Sides that are out of parallel by more than twice that have no width where they run together
/// into a point: it would be nothing but the distance from the point.
const LEAN: f64 = 0.069_756_473_744_125_3;

/// The cosine of 135 degrees. A corner that turns by more is a point.
const POINT_TURN: f64 = -std::f64::consts::FRAC_1_SQRT_2;

/// How exactly the narrow end of a taper is found along its side, millimetres.
const TAPER_END: f64 = 1e-4;

/// The cosine of 15 degrees. The chords of a curve turn by less from one to the next.
const CURVE_TURN: f64 = 0.965_925_826_289_068_3;

/// The cosine of 30 degrees. At a corner that turns by less, the nearest way is so close to straight ahead that a circle
/// there is at most 4 % wider.
const SMALL_TURN: f64 = 0.866_025_403_784_438_6;

/// How far out of parallel both sides of a width are: the sine of half the angle between them. It is above 0 where they
/// come closer in the direction `ahead`, of length 1.
fn lean(width: &Width, ahead: Xy) -> f64 {
    let way = less(width.to, width.from);
    dot(way, ahead) / length(way).max(f64::MIN_POSITIVE)
}

/// The narrowest places at the ends of the tapers along one edge from `ends[0]` to `ends[1]`, where the circle meets what
/// closes the narrow end. All places are given by how far along all boundaries they are, and `look` looks at one.
fn taper_ends(
    places: &[Place],
    ends: [f64; 2],
    ahead: Xy,
    mut look: impl FnMut(f64) -> Place,
) -> Vec<Place> {
    let ahead = ahead.map(|v| v / length(ahead));
    let mut out = Vec::new();
    for (k, place) in places.iter().enumerate() {
        let Across::Boundary(width, _) = place.across else {
            continue;
        };
        let lean = lean(&width, ahead);
        // Short edges of a curve have their neighbours beside them.
        if lean.abs() < 4e-3 || (ends[1] - ends[0]) * 8.0 <= width.width {
            continue;
        }
        let next = if lean > 0.0 {
            Some(k + 1)
        } else {
            k.checked_sub(1)
        };
        let next = next.and_then(|k| places.get(k));
        if next.is_some_and(|n| matches!(n.across, Across::Boundary(..))) {
            continue;
        }
        let end = ends[usize::from(lean > 0.0)];
        let (mut is, mut is_not) = (place.at, next.map_or(end, |n| n.at));
        let mut best = None;
        while (is - is_not).abs() > TAPER_END {
            let place = look(f64::midpoint(is, is_not));
            if let Across::Boundary(..) = place.across {
                is = place.at;
                best = Some(place);
            } else {
                is_not = place.at;
            }
        }
        out.extend(best);
    }
    out
}

/// Calls `visit` for the middle of an edge and for its even steps. Steps run on from one edge to the next, so that short
/// edges of an arc count as their length: `due` is the way to the first, and the way on the next edge is given back.
fn steps(mut due: f64, step: f64, long: f64, mut visit: impl FnMut(f64, bool)) -> f64 {
    let middle = long / 2.0;
    let mut is_past = false;
    while due < long {
        if !is_past && due >= middle {
            visit(middle, false);
            is_past = true;
        }
        visit(due, true);
        due += step;
    }
    if !is_past {
        visit(middle, false);
    }
    due - long
}

fn found(rings: &[Vec<Place>]) -> Widths {
    let mut out = Widths::default();
    for place in rings.iter().flatten() {
        match place.across {
            Across::Boundary(width, _) => out.found.push(width),
            Across::Nothing(beyond, _) => out.beyond.push(beyond),
            Across::Beside => {}
        }
    }
    out
}

/// How many times wider than its narrowest place an area gets at the ends of a neck. Where tracks of one width meet, a
/// circle of 1.25 times that width fits, which is not an end.
pub(super) const NECK: f64 = 1.45;

/// A part of a ring between two wide places.
struct Stretch {
    ring: usize,
    /// Its first and last place along all boundaries. One that runs on over the end of the ring has its last beyond it.
    from: f64,
    to: f64,
    narrowest: Width,
    /// The places across from it.
    across: Vec<f64>,
}

fn necks(rings: &[Vec<Place>]) -> Vec<Width> {
    let mut stretches = Vec::new();
    for (number, ring) in rings.iter().enumerate() {
        narrow_stretches(number, ring, &mut stretches);
    }
    stretches.sort_by(|a, b| a.ring.cmp(&b.ring).then(a.from.total_cmp(&b.from)));
    let holding = |at: f64| {
        let number = rings.partition_point(|r| r.last().is_some_and(|p| p.at < at));
        let ring = rings.get(number)?;
        [at, at + turn(ring)].into_iter().find_map(|at| {
            let is_before = |s: &Stretch| (s.ring, s.from) <= (number, at);
            let i = stretches.partition_point(is_before).checked_sub(1)?;
            let is_in = |s: &&Stretch| s.ring == number && at <= s.to;
            stretches.get(i).filter(is_in).map(|_| i)
        })
    };
    // Both sides of a neck are stretches, and so are those between the branches.
    let mut same = Sets::new(stretches.len());
    for (i, stretch) in stretches.iter().enumerate() {
        for j in stretch.across.iter().filter_map(|&at| holding(at)) {
            same.join(i, j);
        }
    }
    let mut narrowest: Vec<Option<Width>> = vec![None; stretches.len()];
    for (i, stretch) in stretches.iter().enumerate() {
        let best = &mut narrowest[same.find(i)];
        if best.is_none_or(|b| stretch.narrowest.width < b.width) {
            *best = Some(stretch.narrowest);
        }
    }
    narrowest.into_iter().flatten().collect()
}

/// What takes a place of a ring once around it.
fn turn(ring: &[Place]) -> f64 {
    let ends = ring.first().zip(ring.last());
    ends.map_or(0.0, |(first, last)| last.at - first.at)
}

/// Finds the stretches of a ring that are narrow between two wide places.
fn narrow_stretches(number: usize, ring: &[Place], out: &mut Vec<Stretch>) {
    // Each place with its width. A corner has none.
    let places: Vec<(&Place, f64)> = ring
        .iter()
        .filter_map(|p| match p.across {
            Across::Boundary(width, _) => Some((p, width.width)),
            Across::Nothing(_, room) => Some((p, room)),
            Across::Beside => None,
        })
        .collect();
    let widest = (0..places.len()).max_by(|&a, &b| places[a].1.total_cmp(&places[b].1));
    let Some(widest) = widest else { return };
    // Once around from the widest place and back to it, as numbers that run on over the end of the ring.
    let value = |i: usize| places[i % places.len()].1;
    let (mut high, mut low) = (value(widest), None::<usize>);
    for i in widest..=widest + places.len() {
        let width = value(i);
        let Some(least) = low else {
            high = high.max(width);
            low = (width * NECK <= high).then_some(i);
            continue;
        };
        if width < value(least) {
            low = Some(i);
        } else if width >= value(least) * NECK {
            let is_narrow = |i: &usize| value(*i) < value(least) * NECK;
            let first = (0..least)
                .rev()
                .take_while(is_narrow)
                .last()
                .unwrap_or(least);
            let part = first..i;
            let at = |i: usize| {
                let turns = (i / places.len() - first / places.len()) as f64;
                places[i % places.len()].0.at + turns * turn(ring)
            };
            if let Across::Boundary(narrowest, _) = places[least % places.len()].0.across {
                out.push(Stretch {
                    ring: number,
                    from: at(first),
                    to: at(i - 1),
                    narrowest,
                    across: part
                        .filter_map(|i| match places[i % places.len()].0.across {
                            Across::Boundary(_, at) => Some(at),
                            Across::Nothing(..) | Across::Beside => None,
                        })
                        .collect(),
                });
            }
            (high, low) = (width, None);
        }
    }
}

/// Makes a circle that touches the boundary at `from` on the side of `normal` as small as an edge needs that cuts into
/// it. Whether the edge does.
fn shrink(radius: &mut f64, ends: [Xy; 2], from: Xy, normal: Xy) -> bool {
    let v = less(nearest_on(ends, along(from, normal, *radius)), from);
    // The square of the distance from the centre, less that of the radius. A cut of rounding is none.
    if dot(v, v) - 2.0 * *radius * dot(v, normal) >= -2e-6 * *radius * *radius {
        return false;
    }
    // The circle that touches the line of the edge, if it does so between the ends. Else it touches an end.
    let d = less(ends[1], ends[0]);
    let long = length(d);
    let height = cross(d, less(from, ends[0])) / long;
    let toward = -cross(d, normal) / long * height.signum();
    let on_line = height.abs() / (1.0 + toward);
    let foot = dot(less(along(from, normal, on_line), ends[0]), d) / (long * long);
    if (0.0..=1.0).contains(&foot) {
        *radius = radius.min(on_line);
    } else {
        for v in ends.map(|end| less(end, from)) {
            let ahead = dot(v, normal);
            if ahead > 0.0 {
                *radius = radius.min(dot(v, v) / (2.0 * ahead));
            }
        }
    }
    true
}

/// Whether there can be a gap beside an area: between two boundaries, or between two sides of one. Sides that face each
/// other are at most 30 degrees out of parallel, so between them the boundary turns towards itself by 150 or more.
pub(super) fn has_space(area: &Region) -> bool {
    let mut rings = area.rings();
    let Some(ring) = rings.next() else {
        return false;
    };
    if rings.next().is_some() {
        return true;
    }
    let ways: Vec<Xy> = (ring.iter().zip(ring.iter().cycle().skip(1)))
        .map(|(a, b)| less(*b, *a))
        .filter(|way| length(*way) > 0.0)
        .collect();
    let turns = ways.iter().zip(ways.iter().cycle().skip(1));
    // The area is on the left, so a turn to the right is one towards itself.
    let inward = turns.map(|(a, b)| -cross(*a, *b).atan2(dot(*a, *b)));
    // The most that successive corners turn, from any corner to any other. Turns away from itself count against it, so
    // that the two corners of a T do not add up. Twice around is enough to pass the start of the ring.
    let turns: Vec<f64> = inward.collect();
    let all = turns.iter().chain(&turns);
    let mut so_far = 0.0_f64;
    all.fold(0.0_f64, |most, turn| {
        so_far = (so_far + turn).max(0.0);
        most.max(so_far)
    }) > 120.0_f64.to_radians()
}

/// Whether the boundary of a region runs within `margin` millimetres of a place.
pub(super) fn runs_by(region: &Region, p: Xy, margin: f64) -> bool {
    let mut edges = region.edges();
    edges.any(|ends| length(less(nearest_on(ends, p), p)) <= margin)
}

/// The narrowest place of a [merged](Region::merged) area that ends in a corner of its boundary, shorter than `limit`
/// millimetres. [`Edges::widths`] has none where only corners face each other, as between two pointed notches. The
/// corner points into the area with more than 10 degrees, and the way to the other place is a shortest one at both ends.
pub(super) fn neck_at_corners(area: &Region, limit: f64) -> Option<[Xy; 2]> {
    /// How far the ends of an edge can lie off by the nanometres of a board and the grid of a boolean, millimetres.
    const ROUNDING: f64 = 3e-6;
    /// A corner with the ways to its neighbours.
    struct Corner {
        at: Xy,
        before: Xy,
        after: Xy,
        points_in: bool,
    }
    // Whether `v` leads away from an edge. At right angles it does, whatever rounding the ends of both have.
    let is_away = |v: Xy, edge: Xy| dot(v, edge) <= ROUNDING * (length(v) + length(edge));
    // `v` leads away from both edges of the corner, so no place of them is nearer.
    let is_ahead = |c: &Corner, v: Xy| is_away(v, c.before) && is_away(v, c.after);
    let mut corners = Vec::new();
    for ring in area.rings() {
        let last = ring.iter().rev().take(1);
        let before = last.chain(ring);
        let after = ring.iter().cycle().skip(1);
        for ((&a, &at), &b) in before.zip(ring).zip(after) {
            let (before, after) = (less(a, at), less(b, at));
            // The area is on the left, so a turn to the right points into it.
            let turn = -cross(before, after);
            let points_in = turn < -0.17 * length(before) * length(after)
                || (turn < 0.0 && dot(before, after) > 0.0);
            corners.push(Corner {
                at,
                before,
                after,
                points_in,
            });
        }
    }
    // The edge that starts at a corner, with the corner itself. Every edge of the area is one of them.
    let edge_from = |c: &Corner| [c.at, along(c.at, c.after, 1.0)];
    let filed = Boxes::new(corners.iter().map(|c| bounds_of(edge_from(c))).enumerate());
    let is_cut = |way: [Xy; 2]| {
        filed.any(bounds_of(way), 0.0, |i| {
            let edge = corners.get(i).map(edge_from);
            edge.is_some_and(|edge| is_crossed(way, edge))
        })
    };
    let mut best: Option<(f64, [Xy; 2])> = None;
    for from in corners.iter().filter(|c| c.points_in) {
        let reach = best.map_or(limit, |(width, _)| width);
        // The place on an edge where the way from the corner ends.
        let measure = |i: usize, _| {
            let to = corners.get(i)?;
            let edge = edge_from(to);
            let place = nearest_on(edge, from.at);
            let way = less(place, from.at);
            let width = length(way);
            if width >= reach || width == 0.0 || !is_ahead(from, way) {
                return None;
            }
            let back = less(from.at, place);
            let is_shortest = if length(less(place, edge[0])) == 0.0 {
                to.points_in && is_ahead(to, back)
            } else {
                length(less(place, edge[1])) > 0.0 && cross(to.after, back) > 0.0
            };
            (is_shortest && !is_cut([from.at, place])).then_some((width, place))
        };
        if let Some((_, width, place)) = filed.nearest(bounds_of([from.at]), reach, measure) {
            best = Some((width, [from.at, place]));
        }
    }
    best.map(|(_, ends)| ends)
}

/// Whether an edge cuts a way between its ends.
fn is_crossed([a, b]: [Xy; 2], [c, d]: [Xy; 2]) -> bool {
    let (way, edge) = (less(b, a), less(d, c));
    let sides = [cross(way, less(c, a)), cross(way, less(d, a))];
    let ends = [cross(edge, less(a, c)), cross(edge, less(b, c))];
    // A place on the edge itself counts as beside it by a hair.
    let hair = 1e-9 * length(edge).max(1e-9);
    sides[0] * sides[1] < 0.0
        && ((ends[0] > hair && ends[1] < -hair) || (ends[0] < -hair && ends[1] > hair))
}

/// Cells of one size over a rectangle, in rows from the bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Grid {
    /// The lower left corner, millimetres.
    pub origin: Xy,
    /// The side of a cell, millimetres.
    pub cell: f64,
    pub columns: usize,
    pub rows: usize,
}

impl Grid {
    /// The cells that cover `[min x, min y, max x, max y]`, starting at its lower left corner. A side is made longer
    /// when more than `most` of them were needed.
    pub fn over(bounds: [f64; 4], cell: f64, most: usize) -> Self {
        let [width, height] = [bounds[2] - bounds[0], bounds[3] - bounds[1]].map(|v| v.max(0.0));
        let count = |extent: f64, cell: f64| ((extent / cell - 1e-9).ceil().max(1.0)) as usize;
        let mut cell = cell.max(1e-3);
        while count(width, cell).saturating_mul(count(height, cell)) > most.max(1) {
            cell *= 2.0;
        }
        Self {
            origin: [bounds[0], bounds[1]],
            cell,
            columns: count(width, cell),
            rows: count(height, cell),
        }
    }

    /// The centre of a cell, by its place in the lists that this grid gives.
    pub fn center(&self, index: usize) -> Xy {
        let (row, column) = (index / self.columns, index % self.columns);
        [
            self.origin[0] + (column as f64 + 0.5) * self.cell,
            self.origin[1] + (row as f64 + 0.5) * self.cell,
        ]
    }

    /// Cuts a segment at the lines of the grid. `visit` has the row, the column and both ends of each part. Parts beside
    /// the grid are in the outer rows and columns.
    fn cut(&self, [a, b]: [Xy; 2], mut visit: impl FnMut(usize, usize, Xy, Xy)) {
        let d = less(b, a);
        let mut cuts = vec![0.0, 1.0];
        let counts = [self.columns, self.rows];
        for k in 0..2 {
            let [from, to] = [a[k], b[k]].map(|v| (v - self.origin[k]) / self.cell);
            let first = (from.min(to).floor() + 1.0).max(0.0) as usize;
            let last = (from.max(to).ceil() - 1.0).min(counts[k] as f64);
            for line in (first..).take_while(|&l| l as f64 <= last) {
                cuts.push((line as f64 - from) / (to - from));
            }
        }
        cuts.sort_by(f64::total_cmp);
        for (&from, &to) in cuts.iter().zip(cuts.iter().skip(1)).filter(|(f, t)| f < t) {
            let middle = along(a, d, f64::midpoint(from, to));
            let [column, row] = [0, 1].map(|k| {
                let at = ((middle[k] - self.origin[k]) / self.cell).max(0.0) as usize;
                at.min(counts[k] - 1)
            });
            visit(row, column, along(a, d, from), along(a, d, to));
        }
    }

    /// The part of a [merged](Region::merged) region in each cell, square millimetres. The region lies inside the grid.
    pub fn areas(&self, region: &Region) -> Vec<f64> {
        let mut areas = vec![0.0; self.columns * self.rows];
        // What each cell adds to every cell on its left in the same row.
        let mut to_left = areas.clone();
        for edge in region.edges() {
            self.cut(edge, |row, column, a, b| {
                let index = row * self.columns + column;
                let rise = b[1] - a[1];
                let left = self.origin[0] + column as f64 * self.cell;
                areas[index] += rise * (f64::midpoint(a[0], b[0]) - left);
                to_left[index] += rise * self.cell;
            });
        }
        for row in 0..self.rows {
            let mut sum = 0.0;
            for index in (row * self.columns..(row + 1) * self.columns).rev() {
                areas[index] += sum;
                sum += to_left[index];
            }
        }
        // Rounding can leave an empty cell a hair below 0.
        areas.into_iter().map(|a| a.max(0.0)).collect()
    }

    /// The length of the boundary of a region in each cell, millimetres.
    pub fn lengths(&self, region: &Region) -> Vec<f64> {
        let mut lengths = vec![0.0; self.columns * self.rows];
        for edge in region.edges() {
            self.cut(edge, |row, column, a, b| {
                lengths[row * self.columns + column] += length(less(b, a));
            });
        }
        lengths
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Contour, Point, Shape, mm};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Region {
        let corners = [Point::from_mm(x, y), Point::from_mm(x + w, y + h)];
        Region::contour(&Contour::rect(corners[0], corners[1]), 100.0).merged()
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-3
    }

    /// PV-STAT-7.4: the distance of two areas is that of their nearest places, corners included.
    #[test]
    fn distances_are_between_the_nearest_places() {
        let areas = [rect(0.0, 0.0, 2.0, 1.0), rect(5.0, 5.0, 1.0, 1.0)];
        let edges = Edges::new(areas.iter().enumerate());
        let gap = edges.from_area(&areas[0], 100.0, |tag| tag != 0).unwrap();
        assert!(near(gap.width, 5.0), "{gap:?}");
        assert_eq!((gap.from, gap.to, gap.tag), ([2.0, 1.0], [5.0, 5.0], 1));
        assert_eq!(edges.from_area(&areas[0], 4.9, |tag| tag != 0), None);
        let cross = rect(1.0, -1.0, 0.5, 5.0);
        assert_eq!(edges.from_area(&cross, 9.0, |t| t == 0).unwrap().width, 0.0);
        let [a, b] = &areas;
        assert_eq!(gap_between(a, b, 100.0).unwrap().width, gap.width);
        assert_eq!(gap_between(a, b, 4.9), None);
        assert_eq!(gap_between(a, &cross, 4.9).unwrap().width, 0.0);
        assert!(near(box_gap(a.bounds(), b.bounds()), 5.0));
        // Enough edges to file them by place.
        let disc = |x: f64| Region::circle(Point::from_mm(x, 0.0), mm(20.0), 1.0);
        let gap = gap_between(&disc(0.0), &disc(20.5), 9.0).unwrap();
        assert!(disc(0.0).edges().count() > 500 && near(gap.width, 0.5));
        let far = edges
            .from_place([50.0, 0.5], 100.0, |tag| tag == 0)
            .unwrap();
        assert!(near(far.width, 48.0), "{far:?}");
        assert_eq!(Edges::new([]).from_place([0.0; 2], 9.0, |_| true), None);
    }

    /// PV-STAT-7.4: a segment has its nearest edge anywhere along it, among the edges that are asked for.
    #[test]
    fn a_segment_has_its_nearest_edge_along_it() {
        let areas = [rect(0.0, 0.0, 10.0, 1.0), rect(4.0, 1.5, 0.5, 1.0)];
        let edges = Edges::new(areas.iter().enumerate());
        let line = [[2.0, 3.0], [8.0, 3.0]];
        let gap = edges.nearest_to(line, 9.0, |_, _| true).unwrap();
        assert!(near(gap.width, 0.5) && gap.tag == 1, "{gap:?}");
        let gap = edges.nearest_to(line, 9.0, |tag, _| tag == 0).unwrap();
        assert!(near(gap.width, 2.0), "{gap:?}");
        assert_eq!(edges.nearest_to(line, 0.4, |_, _| true), None);
        let through = [[4.2, 0.5], [4.2, 9.0]];
        let gap = edges.nearest_to(through, 9.0, |_, _| true).unwrap();
        assert_eq!(gap.width, 0.0);
        let is_upright = |_, [a, b]: [Xy; 2]| (a[0] - b[0]).abs() < 1e-9;
        let gap = edges.nearest_to(line, 9.0, is_upright).unwrap();
        assert!(near(gap.width, 0.5), "{gap:?}");
    }

    /// PV-STAT-7.4: a place is in every area around it, and not in a hole of one.
    #[test]
    fn a_place_is_in_the_areas_around_it() {
        let plate = rect(0.0, 0.0, 10.0, 10.0).less(&rect(2.0, 2.0, 3.0, 3.0));
        let island = rect(3.0, 3.0, 1.0, 1.0);
        let disc = Region::circle(Point::from_mm(8.0, 8.0), mm(2.0), 100.0);
        let edges = Edges::new([(0, &plate), (1, &island), (2, &disc)]);
        assert_eq!(edges.containing([1.0, 3.5]), [0]);
        assert_eq!(edges.containing([3.5, 3.5]), [1]);
        assert_eq!(edges.containing([2.5, 3.5]), [0; 0]);
        assert_eq!(edges.containing([8.0, 8.0]), [0, 2]);
        assert_eq!(edges.containing([12.0, 8.0]), [0; 0]);
        assert_eq!(edges.containing([-1.0, 3.5]), [0; 0]);
        assert_eq!(Edges::new([]).containing([0.0; 2]), [0; 0]);
    }

    /// PV-STAT-7.5: a track is as wide as its pen and a disc as its diameter, and corners and ends have no width.
    #[test]
    fn widths_are_those_of_circles_that_fit() {
        let line = Shape::Line {
            start: Point::ZERO,
            end: Point::from_mm(10.0, 3.0),
        };
        let track = Region::stroke(&line, mm(0.2), 100.0).merged();
        let found = Edges::new([(0, &track)]).widths(0.05, 5.0).found;
        assert!(found.len() > 300, "{}", found.len());
        assert!(found.iter().all(|w| (w.width - 0.2).abs() < 2e-3));

        let disc = Region::circle(Point::from_mm(3.0, 3.0), mm(1.0), 100.0);
        let found = Edges::new([(0, &disc)]).widths(0.05, 5.0).found;
        assert!(found.len() > 30 && found.iter().all(|w| (w.width - 1.0).abs() < 5e-3));
        // One sample for each step along the boundary, however coarse the chords.
        let coarse = Region::circle(Point::from_mm(3.0, 3.0), mm(1.0), 1e6);
        let found = Edges::new([(0, &coarse)]).widths(0.05, 5.0).found;
        let samples = found.iter().filter(|w| w.is_sample).count();
        assert!((61..=64).contains(&samples), "{samples}");

        // A plate of 3 mm by 1 mm: 1 mm along the long sides, and at most 1 mm near the corners.
        let plate = rect(0.0, 0.0, 3.0, 1.0);
        let found = Edges::new([(0, &plate)]).widths(0.01, 5.0).found;
        let widest = found.iter().map(|w| w.width).fold(0.0, f64::max);
        let narrowest = found.iter().map(|w| w.width).fold(9.0, f64::min);
        assert!(near(widest, 1.0) && near(narrowest, 1.0), "{narrowest}");
    }

    /// PV-STAT-10.7: a neck between two corners is found where nothing lies between them, and only within the limit.
    #[test]
    fn necks_at_corners_run_through_the_area() {
        let points = |corners: &[[f64; 2]]| {
            let corners: Vec<Point> = corners.iter().map(|&[x, y]| Point::from_mm(x, y)).collect();
            Region::contour(&Contour::from_points(&corners), 100.0).merged()
        };
        let waist = [
            [0.0, 0.0],
            [5.0, 4.0],
            [10.0, 0.0],
            [10.0, 9.0],
            [5.0, 6.0],
            [0.0, 9.0],
        ];
        let waist = points(&waist);
        let [a, b] = neck_at_corners(&waist, 20.0).unwrap();
        assert!(near(length(less(b, a)), 2.0), "{a:?} {b:?}");
        assert_eq!(neck_at_corners(&waist, 2.0), None);
        // A slot between the two corners leaves no way from one to the other.
        let slotted = waist.less(&rect(1.0, 4.9, 8.0, 0.2));
        let [a, b] = neck_at_corners(&slotted.merged(), 20.0).unwrap();
        assert!(near(length(less(b, a)), 0.9), "{a:?} {b:?}");
        assert_eq!(neck_at_corners(&rect(0.0, 0.0, 3.0, 1.0), 20.0), None);
    }

    /// The least of all ways from a corner to an edge, asked of every pair.
    fn neck_of_all(area: &Region, limit: f64) -> Option<f64> {
        let corners = area.rings().flat_map(|ring| {
            let n = ring.len();
            (0..n).map(move |i| [ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]])
        });
        let corners: Vec<[Xy; 3]> = corners.collect();
        let points_in = |[a, at, b]: &[Xy; 3]| {
            let (before, after) = (less(*a, *at), less(*b, *at));
            let turn = -cross(before, after);
            turn < -0.17 * length(before) * length(after)
                || (turn < 0.0 && dot(before, after) > 0.0)
        };
        let is_ahead = |[a, at, b]: &[Xy; 3], v: Xy| {
            dot(v, less(*a, *at)) <= 0.0 && dot(v, less(*b, *at)) <= 0.0
        };
        let mut ways = Vec::new();
        for from in corners.iter().filter(|c| points_in(c)) {
            for to in &corners {
                let place = nearest_on([to[1], to[2]], from[1]);
                let way = less(place, from[1]);
                let back = less(from[1], place);
                let is_at = |corner: Xy| length(less(place, corner)) == 0.0;
                let is_shortest = if is_at(to[1]) {
                    points_in(to) && is_ahead(to, back)
                } else {
                    !is_at(to[2]) && cross(less(to[2], to[1]), back) > 0.0
                };
                let is_way = length(way) > 0.0 && length(way) < limit && is_ahead(from, way);
                if is_way && is_shortest && !area.edges().any(|e| is_crossed([from[1], place], e)) {
                    ways.push(length(way));
                }
            }
        }
        ways.into_iter().min_by(f64::total_cmp)
    }

    /// PV-STAT-10.8: the neck at corners is the least over all pairs, however many cut-outs there are.
    #[test]
    fn the_neck_at_corners_is_the_least_of_all_ways() {
        let mut state = 7_u64;
        let mut next = |most: f64| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (state >> 40) as f64 / f64::from(1 << 24) * most
        };
        let mut found = 0;
        for _ in 0..40 {
            let mut slots = Region::default();
            for i in 0..16 {
                let (x, y) = (f64::from(i % 4) * 5.0 + 3.0, f64::from(i / 4) * 5.0 + 3.0);
                let corners: Vec<[f64; 2]> = (0..5)
                    .map(|k| {
                        let (sin, cos) = (f64::from(k) * 1.25 + next(0.6)).sin_cos();
                        let r = 0.8 + next(1.5);
                        [x + r * cos, y + r * sin]
                    })
                    .collect();
                slots.add(polygon(&corners));
            }
            let plate = rect(0.0, 0.0, 21.0, 21.0).less(&slots);
            for limit in [30.0, 1.0] {
                let all = neck_of_all(&plate, limit);
                let neck = neck_at_corners(&plate, limit).map(|[a, b]| length(less(a, b)));
                found += usize::from(all.is_some());
                assert_eq!(neck.is_some(), all.is_some());
                assert!(
                    neck.zip(all).is_none_or(|(a, b)| near(a, b)),
                    "{neck:?} {all:?}"
                );
            }
        }
        assert!(found > 40);
    }

    /// PV-STAT-7.5: gaps are measured between areas and across a hole in one, up to the limit.
    #[test]
    fn gaps_are_measured_outside_the_areas() {
        let mut two = rect(0.0, 0.0, 2.0, 4.0);
        two.add(rect(2.3, 0.0, 2.0, 4.0));
        let found = Edges::new([(7, &two)]).gaps(0.1, 1.0).found;
        assert!(found.len() > 70);
        assert!(found.iter().all(|w| near(w.width, 0.3) && w.tags == [7, 7]));
        let ring = rect(0.0, 0.0, 9.0, 9.0).less(&rect(4.0, 4.0, 0.5, 2.0));
        let found = Edges::new([(0, &ring)]).gaps(0.1, 1.0).found;
        assert!(found.iter().all(|w| near(w.width, 0.5)) && !found.is_empty());
    }

    fn polygon(corners: &[[f64; 2]]) -> Region {
        let corners: Vec<Point> = corners.iter().map(|c| Point::from_mm(c[0], c[1])).collect();
        Region::contour(&Contour::from_points(&corners), 100.0).merged()
    }

    fn narrowest(found: &[Width]) -> Width {
        let least = found.iter().min_by(|a, b| a.width.total_cmp(&b.width));
        *least.expect("a width")
    }

    /// PV-STAT-7.5: a neck shorter than the step between samples is found, with its exact width.
    #[test]
    fn a_neck_between_two_samples_is_found() {
        let mut bone = rect(0.0, 0.0, 2.0, 2.0);
        bone.add(rect(2.05, 0.0, 2.0, 2.0));
        bone.add(rect(1.9, 0.9, 0.3, 0.2));
        let edges = Edges::new([(0, &bone.merged())]);
        let (Widths { found: widths, .. }, necks) = edges.widths_and_necks(1.0, 5.0);
        assert!(
            widths
                .iter()
                .filter(|w| w.width < 1.0)
                .all(|w| !w.is_sample)
        );
        assert!(near(narrowest(&widths).width, 0.2), "{widths:?}");
        assert_eq!(necks.len(), 1, "{necks:?}");
        assert!(near(necks[0].width, 0.2));
        // The slot between the halves is as wide as the neck is long.
        assert!(near(narrowest(&edges.gaps(1.0, 5.0).found).width, 0.05));
    }

    /// PV-STAT-7.5: the narrowest place at a corner is the way from the corner itself.
    #[test]
    fn a_corner_gives_the_exact_narrowest_place() {
        let notched = [
            [0.0, 0.0],
            [9.0, 0.0],
            [9.0, 2.0],
            [4.0, 2.0],
            [3.13, 0.3],
            [3.0, 2.0],
            [0.0, 2.0],
        ];
        let edges = Edges::new([(0, &polygon(&notched))]);
        let found = narrowest(&edges.widths(1.0, 5.0).found);
        assert!(near(found.width, 0.3), "{found:?}");
        let ends = [found.from, found.to];
        assert!(ends.iter().all(|p| near(p[0], 3.13)), "{found:?}");
    }

    /// PV-STAT-7.5: sides up to 30 degrees out of parallel face each other, down to the circle that touches the narrow end.
    #[test]
    fn a_taper_has_a_width() {
        let taper = |degrees: f64, end: f64| {
            let wide = end + 20.0 * degrees.to_radians().tan();
            polygon(&[[0.0, 0.0], [20.0, 0.0], [20.0, wide], [0.0, end]])
        };
        for degrees in [5.0, 9.0, 15.0, 22.0, 29.0_f64] {
            let (sin, cos) = degrees.to_radians().sin_cos();
            let found = Edges::new([(0, &taper(degrees, 1.0))])
                .widths(0.1, 50.0)
                .found;
            // The circle that touches both sides and the end.
            let exact = 2.0 * cos / (1.0 + cos - sin);
            let least = narrowest(&found).width;
            assert!((least - exact).abs() < 0.01 * exact, "{least} {exact}");
            assert!(found.len() > 290, "{degrees}: {}", found.len());
        }
        let blunt = Edges::new([(0, &taper(31.0, 1.0))]).widths(0.1, 50.0).found;
        assert_eq!(blunt.len(), 0);
        // Exactly 30 degrees count, however the board lies and its coordinates are rounded.
        let sharp = [
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 1.0 + 20.0 / 3.0_f64.sqrt()],
            [0.0, 1.0],
        ];
        for turn in 0..36 {
            let (sin, cos) = (f64::from(turn) * 10.0_f64.to_radians()).sin_cos();
            let turned = sharp.map(|[x, y]| [x * cos - y * sin, x * sin + y * cos]);
            let found = Edges::new([(0, &polygon(&turned))]).widths(0.1, 50.0).found;
            assert!(found.len() > 290, "{turn}: {}", found.len());
            let least = narrowest(&found).width;
            assert!((least - 1.268).abs() < 0.013, "{turn}: {least}");
        }
        // Two pads whose gap opens by 10 degrees from 0.2 mm.
        let upper = 0.2 + 10.0 * 10.0_f64.to_radians().tan();
        let pads = [
            rect(0.0, -3.0, 10.0, 3.0),
            polygon(&[[0.0, 0.2], [10.0, upper], [10.0, 6.0], [0.0, 6.0]]),
        ];
        let found = Edges::new(pads.iter().enumerate()).gaps(0.1, 5.0).found;
        let samples = found.iter().filter(|w| w.is_sample).count();
        assert!((185..=202).contains(&samples), "{samples}");
        let least = narrowest(&found);
        assert!((least.width - 0.2).abs() < 2e-3, "{least:?}");
        assert_ne!(least.tags[0], least.tags[1]);
    }

    /// PV-STAT-7.5: the sides of a point, also of a curved one, have no width, and where they are parallel they do.
    #[test]
    fn a_point_has_no_width() {
        let widths = |r: &Region| Edges::new([(0, r)]).widths(0.05, 9.0).found;
        for height in [2.0, 3.0, 4.0] {
            let found = widths(&polygon(&[[0.0, 0.0], [10.0, 0.0], [10.0, height]]));
            assert_eq!(found.len(), 0, "{height}");
        }
        let pencil = [[0.0, 0.5], [3.0, 0.0], [10.0, 0.0], [10.0, 1.0], [3.0, 1.0]];
        let found = widths(&polygon(&pencil));
        assert!(found.iter().all(|w| near(w.width, 1.0)), "{found:?}");
        assert!(found.len() > 200, "{}", found.len());
        // Between two discs that nearly touch the gap is 0.1 mm and more, and where they cut each other it is none.
        let gaps = |apart: f64| {
            let disc = |x: f64| Region::circle(Point::from_mm(x, 0.0), mm(4.0), 100.0);
            let mut both = disc(0.0);
            both.add(disc(apart));
            Edges::new([(0, &both.merged())]).gaps(0.05, 1.0).found
        };
        assert!((narrowest(&gaps(4.1)).width - 0.1).abs() < 1e-3);
        let found = gaps(3.97);
        let least = found.iter().map(|w| w.width).fold(9.0, f64::min);
        assert!(least > 0.1, "{least} {}", found.len());
    }

    /// PV-STAT-7.4: a plane with holes and nothing near takes few searches, and the way to what is near is exact.
    #[test]
    fn a_plane_with_holes_is_searched_once_for_each_place() {
        let mut holes = Region::default();
        for k in 0..400 {
            let [x, y] = [k % 20, k / 20].map(|i| 1.0 + f64::from(i) * 1.27);
            holes.add(Region::circle(Point::from_mm(x, y), mm(0.9), 1e5));
        }
        let plane = rect(0.0, 0.0, 26.0, 26.0).less(&holes).merged();
        let land = rect(13.0, 26.7, 1.0, 1.0);
        let asked = Cell::new(0_usize);
        let others = |tag: usize| {
            asked.set(asked.get() + 1);
            tag != 0
        };
        let edges = Edges::new([(0, &plane)]);
        assert_eq!(edges.from_area(&plane, 5.0, others), None);
        let count = plane.edges().count();
        assert!(asked.get() < count * 20, "{} {count}", asked.get());
        let edges = Edges::new([(0, &plane), (1, &land)]);
        let gap = edges.from_area(&plane, 5.0, |tag| tag != 0).unwrap();
        assert!(near(gap.width, 0.7) && gap.tag == 1, "{gap:?}");
        assert_eq!(edges.from_area(&plane, 0.6, |tag| tag != 0), None);
        let far = Edges::new([(0, &plane), (1, &rect(60.0, 0.0, 1.0, 1.0))]);
        assert_eq!(far.from_area(&plane, 5.0, |tag| tag != 0), None);
        let gap = far.from_area(&plane, 40.0, |tag| tag != 0).unwrap();
        assert!(near(gap.width, 34.0), "{gap:?}");
    }

    /// PV-STAT-14.4: tracks between lands are necks, a track with branches is one, and a track without lands is none.
    #[test]
    fn necks_lie_between_wider_places() {
        let track = |[a, b]: [[f64; 2]; 2]| {
            let [start, end] = [a, b].map(|p| Point::from_mm(p[0], p[1]));
            Region::stroke(&Shape::Line { start, end }, mm(0.2), 100.0)
        };
        let land = |x: f64, y: f64| Region::circle(Point::from_mm(x, y), mm(0.8), 100.0);
        let necks = |parts: Vec<Region>| {
            let mut whole = Region::default();
            for part in parts {
                whole.add(part);
            }
            Edges::new([(0, &whole.merged())])
                .widths_and_necks(0.1, 5.0)
                .1
        };
        let (a, b) = ([0.0, 0.0], [4.0, 0.0]);
        assert_eq!(necks(vec![track([a, b])]).len(), 0);
        let two = necks(vec![track([a, b]), land(0.0, 0.0), land(4.0, 0.0)]);
        assert_eq!(two.len(), 1, "{two:?}");
        assert!((two[0].width - 0.2).abs() < 2e-3);
        let branched = vec![
            track([a, b]),
            track([[2.0, 0.0], [2.0, 3.0]]),
            land(0.0, 0.0),
            land(4.0, 0.0),
            land(2.0, 3.0),
        ];
        assert_eq!(necks(branched).len(), 1);
        let chain = vec![
            track([a, [8.0, 0.0]]),
            land(0.0, 0.0),
            land(4.0, 0.0),
            land(8.0, 0.0),
        ];
        assert_eq!(necks(chain).len(), 2);
    }

    /// PV-STAT-11.3: the area that a place is in, by its tag.
    #[test]
    fn a_place_is_in_the_area_around_it() {
        let ring = rect(0.0, 0.0, 9.0, 9.0).less(&rect(3.0, 3.0, 3.0, 3.0));
        let areas = [ring, rect(4.0, 4.0, 1.0, 1.0)];
        let edges = Edges::new(areas.iter().enumerate());
        assert_eq!(edges.around([1.0, 4.5]), Some(0));
        assert_eq!(edges.around([4.5, 4.5]), Some(1));
        assert_eq!(edges.around([3.5, 4.5]), None);
        assert_eq!(edges.around([8.0, 3.0]), Some(0));
        assert_eq!(edges.around([12.0, 4.5]), None);
        assert_eq!(Edges::new([]).around([0.0, 0.0]), None);
        assert_eq!(edges.samples(1.0).len(), 52);
    }

    /// PV-STAT-11.3: where areas meet in a corner at the height of a place, the edge nearest to the place decides.
    #[test]
    fn a_corner_that_areas_share_tells_them_apart() {
        let tip = polygon(&[[2.0, 2.0], [1.0, 4.0], [0.0, 4.0]]);
        let plate = polygon(&[[2.0, 2.0], [3.0, 0.0], [6.0, 0.0], [6.0, 5.0], [2.5, 5.0]]);
        let hung = polygon(&[[2.0, 2.0], [0.0, 1.0], [1.0, 0.0]]);
        let areas = [&tip, &plate, &hung];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let edges = Edges::new(order.map(|i| (i, areas[i])));
            assert_eq!(edges.around([2.2, 2.0]), Some(1), "{order:?}");
            assert_eq!(edges.around([1.9, 2.0]), None, "{order:?}");
        }
    }

    /// PV-STAT-7.6: the cells of a grid share out the area and the boundary.
    #[test]
    fn a_grid_shares_out_area_and_boundary() {
        let plate = rect(0.5, 0.5, 3.0, 2.0).less(&rect(1.0, 1.0, 0.5, 0.5));
        let grid = Grid::over([0.0, 0.0, 4.0, 3.0], 1.0, 100);
        assert_eq!((grid.columns, grid.rows), (4, 3));
        let areas = grid.areas(&plate);
        assert!(near(areas.iter().sum(), plate.area()));
        assert!(near(areas[0], 0.25) && near(areas[1], 0.5));
        assert!(near(areas[5], 0.75) && near(areas[6], 1.0) && near(areas[7], 0.5));
        let lengths = grid.lengths(&plate);
        assert!(near(lengths.iter().sum(), plate.perimeter()));
        assert!(near(lengths[0], 1.0) && near(lengths[6], 0.0));
        assert_eq!(grid.center(5), [1.5, 1.5]);
        assert_eq!(Grid::over([0.0, 0.0, 4.0, 3.0], 1.0, 4).cell, 2.0);
    }

    /// PV-STAT-7.3: the boundary, the centre and the pieces of an area.
    #[test]
    fn an_area_has_a_boundary_a_centre_and_pieces() {
        let mut two = rect(10.0, 10.0, 2.0, 1.0);
        two.add(rect(11.0, 10.0, 3.0, 1.0));
        two.add(rect(30.0, 10.0, 1.0, 1.0));
        let two = two.merged();
        assert!(near(two.perimeter(), 14.0));
        let pieces: Vec<_> = two.pieces().map(|p| p.area()).collect();
        assert_eq!(pieces.len(), 2);
        let [x, y] = rect(10.0, 10.0, 4.0, 1.0).centroid().unwrap();
        assert!(near(x, 12.0) && near(y, 10.5));
        assert!(two.contains([13.0, 10.5]) && !two.contains([20.0, 10.5]));
        assert_eq!(two.near([0.0, 0.0, 9.0, 20.0], 1.5).pieces().count(), 1);
    }
}
