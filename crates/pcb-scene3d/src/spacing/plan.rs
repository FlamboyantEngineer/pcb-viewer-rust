//! Shortest ways in a plane that keep to one side of walls: over a face of the board around its
//! openings, or through the air of an opening around the board.
//!
//! A shortest way is straight but for bends at corners of walls. A search starts without any wall and takes in
//! the corners of one when a way runs into it. It looks at the ways in the order of the least they can cost, so
//! a shorter way that is not free is always looked at before a longer one that is, and gives its wall. That
//! makes a board with thousands of holes cost as much as the few that are in the way.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{BTreeSet, BinaryHeap, HashMap};
use std::ops::ControlFlow;

use ecad_model::plane2d::{distance, ring_contains};
use i_overlay::core::overlay_rule::OverlayRule;

use crate::jobs;
use crate::math::IDENTITY;
use crate::mesh::{Xy, ring_area};
use crate::nearest::{Soup, V3, on_triangle, walk};
use crate::surface::{Region, bounds, combine, overlaps};
use crate::sweep::Flat;

/// Points this near to a line are on it, millimetres. Polygon operations round by less.
pub(super) const ON_LINE: f64 = 1e-6;

/// A point of the plane for a [`Soup`].
pub(super) fn flat([x, y]: Xy) -> V3 {
    [x, y, 0.0]
}

/// The edges of rings.
pub(super) fn edges<'a>(rings: impl IntoIterator<Item = &'a Vec<Xy>>) -> Soup {
    let sides = rings
        .into_iter()
        .flat_map(|ring| crate::edges::segments(ring));
    Soup::new(sides.map(|[a, b]| [flat(a), flat(b), flat(b)]))
}

/// A corner that a shortest way can bend around.
struct Corner {
    at: Xy,
    before: Xy,
    after: Xy,
}

impl Corner {
    /// The sides of a line from the corner to `other` that its wall is on: left, right. `long` is the distance
    /// between the two, which a caller has already.
    fn sides(&self, other: Xy, long: f64) -> [bool; 2] {
        let way = [other[0] - self.at[0], other[1] - self.at[1]];
        let off = [self.before, self.after].map(|p| {
            (way[0] * (p[1] - self.at[1]) - way[1] * (p[0] - self.at[0])) / long.max(ON_LINE)
        });
        [
            off.iter().any(|o| *o > ON_LINE),
            off.iter().any(|o| *o < -ON_LINE),
        ]
    }

    /// Whether the wall stays on one side of a line through the corner. A way that is as short as it can be
    /// has no others. `long` is the distance to `other`.
    fn is_touched(&self, other: Xy, long: f64) -> bool {
        long <= ON_LINE || self.sides(other, long) != [true; 2]
    }

    /// Whether a way that comes from `from` bends around the wall here, or not at all, on its way to `to`. With
    /// any other bend there is a shorter one. `a` and `b` are the distances to the two.
    fn is_tight(&self, (from, a): (Xy, f64), (to, b): (Xy, f64)) -> bool {
        if a <= ON_LINE || b <= ON_LINE {
            return true;
        }
        let turn = (self.at[0] - from[0]) * (to[1] - self.at[1])
            - (self.at[1] - from[1]) * (to[0] - self.at[0]);
        // The bend moves the way by this much where it is shorter.
        let off = turn / a.max(b);
        match self.sides(to, b) {
            [true, true] => false,
            [true, false] => off >= -ON_LINE,
            [false, true] => off <= ON_LINE,
            [false, false] => true,
        }
    }
}

/// A closed ring that a way may touch and not cross.
pub(super) struct Wall {
    pub ring: Vec<Xy>,
    /// Whether ways are inside of it.
    is_around: bool,
    around: Flat,
    edges: Soup,
    corners: Vec<Corner>,
}

impl Wall {
    /// `None` for a ring that encloses nothing.
    pub fn new(mut ring: Vec<Xy>, is_around: bool) -> Option<Self> {
        ring.dedup();
        while ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        let area = ring_area(&ring);
        if ring.len() < 3 || area == 0.0 {
            return None;
        }
        if area < 0.0 {
            ring.reverse();
        }
        let n = ring.len();
        let corner = |i: usize| {
            let [before, at, after] = [ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]];
            let turn =
                (at[0] - before[0]) * (after[1] - at[1]) - (at[1] - before[1]) * (after[0] - at[0]);
            let is_bend = if is_around { turn < 0.0 } else { turn > 0.0 };
            is_bend.then_some(Corner { at, before, after })
        };
        Some(Self {
            corners: (0..n).filter_map(corner).collect(),
            around: bounds(std::slice::from_ref(&ring))?,
            edges: edges([&ring]),
            ring,
            is_around,
        })
    }

    /// The box around it.
    pub fn bounds(&self) -> &Flat {
        &self.around
    }

    /// Whether a point is inside the ring or on it.
    pub fn holds(&self, p: Xy) -> bool {
        let near = [
            p[0] - ON_LINE,
            p[1] - ON_LINE,
            p[0] + ON_LINE,
            p[1] + ON_LINE,
        ];
        overlaps(&self.around, &near)
            && (ring_contains(&self.ring, p) || self.edges.is_within(flat(p), ON_LINE))
    }

    /// Whether the straight way from `a` to `b`, both on the right side, goes through the wall.
    fn bars(&self, a: Xy, b: Xy) -> bool {
        let long = distance(a, b);
        if long <= ON_LINE {
            return false;
        }
        let way = [(b[0] - a[0]) / long, (b[1] - a[1]) / long];
        // Along the way, and to the left of it.
        let place = |p: V3| {
            let (x, y) = (p[0] - a[0], p[1] - a[1]);
            (x * way[0] + y * way[1], y * way[0] - x * way[1])
        };
        let mut stops = Vec::new();
        let mut met: Vec<[V3; 3]> = Vec::new();
        let meets = |around: &(V3, V3)| is_near(around, a, b);
        let end = self.edges.search::<()>(meets, |edge, _| {
            let ((s, off_s), (t, off_t)) = (place(edge[0]), place(edge[1]));
            let ends = [(s, off_s), (t, off_t)];
            let on = ends.into_iter().filter(|(_, off)| off.abs() <= ON_LINE);
            let before = stops.len();
            stops.extend(on.map(|(s, _)| s));
            if stops.len() == before {
                if off_s * off_t > 0.0 {
                    return ControlFlow::Continue(());
                }
                stops.push(s + (t - s) * off_s / (off_s - off_t));
            }
            met.push(*edge);
            ControlFlow::Continue(())
        });
        debug_assert!(end.is_continue(), "nothing ends this search");
        if stops.is_empty() {
            return false;
        }
        stops.extend([0.0, long]);
        stops.retain(|s| (0.0..=long).contains(s));
        stops.sort_unstable_by(f64::total_cmp);
        stops.array_windows::<2>().any(|&[from, to]| {
            if to - from <= 10.0 * ON_LINE {
                return false;
            }
            let s = f64::midpoint(from, to);
            let p = [a[0] + way[0] * s, a[1] + way[1] * s];
            let is_on = |edge: &[V3; 3]| {
                let q = on_triangle(flat(p), edge);
                distance(p, [q[0], q[1]]) <= 2.0 * ON_LINE
            };
            !met.iter().any(is_on) && ring_contains(&self.ring, p) != self.is_around
        })
    }
}

/// A part of the plane between walls.
pub(super) struct Space {
    pub walls: Vec<Wall>,
    /// The diagonals of the boxes around the walls, to find those near a line.
    boxes: Soup,
}

impl Space {
    pub fn new(walls: Vec<Wall>) -> Self {
        let boxes = walls.iter().map(|w| {
            let [x0, y0, x1, y1] = w.around;
            [flat([x0, y0]), flat([x1, y1]), flat([x1, y1])]
        });
        Self {
            boxes: Soup::new(boxes),
            walls,
        }
    }

    /// An outline and its holes, to go over.
    pub fn over(shape: &[Vec<Xy>]) -> Self {
        let walls = shape.iter().enumerate();
        Self::new(
            walls
                .filter_map(|(i, ring)| Wall::new(ring.clone(), i == 0))
                .collect(),
        )
    }

    /// The corners that a way can bend at.
    pub fn bends(&self) -> impl Iterator<Item = Xy> {
        self.walls.iter().flat_map(|w| &w.corners).map(|c| c.at)
    }

    /// The rings of its walls as a shape, with the openings wound against the outline.
    pub fn rings(&self) -> Vec<Vec<Xy>> {
        let wound = |wall: &Wall| {
            let mut ring = wall.ring.clone();
            if !wall.is_around {
                ring.reverse();
            }
            ring
        };
        self.walls.iter().map(wound).collect()
    }

    /// A wall that the straight way from `a` to `b` goes through.
    pub fn bar(&self, a: Xy, b: Xy) -> Option<usize> {
        let meets = |around: &(V3, V3)| is_near(around, a, b);
        let end = self.boxes.search(meets, |_, i| {
            if self.walls.get(i).is_some_and(|w| w.bars(a, b)) {
                ControlFlow::Break(i)
            } else {
                ControlFlow::Continue(())
            }
        });
        end.break_value()
    }
}

/// Whether a line between two points meets a box.
fn is_near((low, high): &(V3, V3), a: Xy, b: Xy) -> bool {
    let limits = [
        a[0].min(b[0]) - ON_LINE,
        a[1].min(b[1]) - ON_LINE,
        a[0].max(b[0]) + ON_LINE,
        a[1].max(b[1]) + ON_LINE,
    ];
    let way = [b[0] - a[0], b[1] - a[1]];
    let middle = [0, 1].map(|i| f64::midpoint(low[i], high[i]) - a[i]);
    let off = middle[1] * way[0] - middle[0] * way[1];
    let reach = f64::midpoint(
        (high[0] - low[0]) * way[1].abs(),
        (high[1] - low[1]) * way[0].abs(),
    );
    overlaps(&[low[0], low[1], high[0], high[1]], &limits)
        && off.abs() <= reach + ON_LINE * way[0].hypot(way[1])
}

/// Where ways begin, or what they go to.
#[derive(Clone, Copy)]
pub(super) enum End<'a> {
    /// Anywhere on these edges.
    Edges(&'a Soup),
    Point(Xy),
}

impl End<'_> {
    /// Its place nearest to `p`, with the distance.
    fn nearest(&self, p: Xy, limit: f64) -> Option<(f64, Xy)> {
        match self {
            Self::Edges(edges) => {
                let found = edges.nearest_to(flat(p), limit)?;
                Some((found.distance, [found.b[0], found.b[1]]))
            }
            Self::Point(at) => Some((distance(*at, p), *at)).filter(|(cost, _)| *cost <= limit),
        }
    }

    /// No place of it is farther from `p`.
    fn farthest(&self, p: Xy) -> f64 {
        match self {
            Self::Edges(edges) => edges.bounds().map_or(0.0, |(low, high)| {
                let most = [0, 1].map(|i| (p[i] - low[i]).abs().max((p[i] - high[i]).abs()));
                most[0].hypot(most[1])
            }),
            Self::Point(at) => distance(*at, p),
        }
    }
}

/// A corner that a way from the start reaches.
struct Reached<'a> {
    corner: &'a Corner,
    cost: f64,
    from: From,
    /// The place before it, with the distance.
    before: (Xy, f64),
}

#[derive(Debug, Clone, Copy)]
pub(super) enum From {
    Start(Xy),
    /// The corner before, by its place in [`Search::reached`].
    Corner(usize),
}

/// A way to a corner that is still to be looked at.
struct Open {
    /// The least that a way through it to the goal costs.
    least: f64,
    /// By its place in [`Search::corners`].
    corner: usize,
    cost: f64,
    /// `None` while the cost is only the least that the straight way from the start can have.
    from: Option<From>,
}

impl Ord for Open {
    /// The one with the least cost is the greatest, as a heap gives that first.
    fn cmp(&self, other: &Self) -> Ordering {
        let least = other.least.total_cmp(&self.least);
        least.then_with(|| other.corner.cmp(&self.corner))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Open {}

/// A corner of a wall that was met.
struct Place<'a> {
    corner: &'a Corner,
    /// The least distance to it from the start.
    cost: f64,
    /// The least distance from it to the goal.
    rest: f64,
}

/// How far the search of a [`Field`] is.
#[derive(Default)]
struct Search<'a> {
    corners: Vec<Place<'a>>,
    /// For each of them, whether a way to it was found.
    is_reached: Vec<bool>,
    reached: Vec<Reached<'a>>,
    open: BinaryHeap<Open>,
}

/// The walls that ways ran into.
#[derive(Default)]
struct Met {
    all: BTreeSet<usize>,
    /// Those whose corners are not in the search yet.
    new: Vec<usize>,
}

/// The shortest ways from a start towards a goal, and to places on the way there.
///
/// It looks at the corners in the order of the least that a way through them can cost, and only as far as a
/// question needs. Whether a wall is in the way costs the most, so that is asked last.
pub(super) struct Field<'a> {
    space: &'a Space,
    start: End<'a>,
    goal: End<'a>,
    limit: f64,
    met: RefCell<Met>,
    /// The wall that was in the way last. It often is in the way of the next line too.
    last: Cell<Option<usize>>,
    search: RefCell<Search<'a>>,
}

impl<'a> Field<'a> {
    /// Ways to the goal that are longer than `limit` are not looked for.
    pub fn new(space: &'a Space, start: End<'a>, goal: End<'a>, limit: f64) -> Self {
        Self {
            space,
            start,
            goal,
            limit,
            met: RefCell::default(),
            last: Cell::default(),
            search: RefCell::default(),
        }
    }

    /// Whether no wall is between two places. One that is gets into the search.
    fn is_free(&self, a: Xy, b: Xy) -> bool {
        let last = self.last.get().and_then(|i| self.space.walls.get(i));
        if last.is_some_and(|w| w.bars(a, b)) {
            return false;
        }
        let Some(wall) = self.space.bar(a, b) else {
            return true;
        };
        self.last.set(Some(wall));
        let mut met = self.met.borrow_mut();
        if met.all.insert(wall) {
            met.new.push(wall);
        }
        false
    }

    /// Takes in the corners of walls that were met since the last time.
    fn take_in(&self, search: &mut Search<'a>) {
        let new = std::mem::take(&mut self.met.borrow_mut().new);
        let walls = new.into_iter().filter_map(|i| self.space.walls.get(i));
        for corner in walls.flat_map(|w| &w.corners) {
            let start = self.start.nearest(corner.at, self.limit);
            let goal = self.goal.nearest(corner.at, self.limit);
            let ends = start.zip(goal).filter(|(a, b)| a.0 + b.0 <= self.limit);
            let Some(((cost, _), (rest, _))) = ends else {
                continue;
            };
            let corner_at = search.corners.len();
            let place = Place { corner, cost, rest };
            search.open.push(Open {
                least: cost + rest,
                corner: corner_at,
                cost,
                from: None,
            });
            for (i, near) in search.reached.iter().enumerate() {
                search
                    .open
                    .extend(self.step((i, near), (corner_at, &place)));
            }
            search.corners.push(place);
            search.is_reached.push(false);
        }
    }

    /// The straight way from a corner that was reached to another.
    fn step(
        &self,
        (i, near): (usize, &Reached<'a>),
        (corner, to): (usize, &Place<'a>),
    ) -> Option<Open> {
        let (to, rest) = (to.corner, to.rest);
        let long = distance(near.corner.at, to.at);
        let cost = near.cost + long;
        let is_short = cost + rest <= self.limit;
        let is_way = is_short
            && near.corner.is_tight(near.before, (to.at, long))
            && to.is_touched(near.corner.at, long);
        is_way.then_some(Open {
            least: cost + rest,
            corner,
            cost,
            from: Some(From::Corner(i)),
        })
    }

    /// Looks at the next corner, unless every way through it costs `limit` or more. Whether there was one.
    fn advance(&self, limit: f64) -> bool {
        let mut search = self.search.borrow_mut();
        let search = &mut *search;
        self.take_in(search);
        if search.open.peek().is_none_or(|next| next.least >= limit) {
            return false;
        }
        let Some(next) = search.open.pop() else {
            return false;
        };
        let i = next.corner;
        let Some(place) = search.corners.get(i).filter(|_| !search.is_reached[i]) else {
            return true;
        };
        let (corner, rest) = (place.corner, place.rest);
        let Some(from) = next.from else {
            let most = wider(next.cost, place.cost).min(self.limit);
            // A way that goes on from the corner does not cut into its wall before it.
            let is_open = |q| corner.is_touched(q, distance(corner.at, q));
            let found = self.direct(corner.at, most, is_open);
            if found.is_some() || most < self.start.farthest(corner.at).min(self.limit) {
                let cost = found.map_or(most, |(cost, _)| cost);
                search.open.push(Open {
                    least: cost + rest,
                    cost,
                    from: found.map(|(_, at)| From::Start(at)),
                    ..next
                });
            }
            return true;
        };
        let before = match from {
            From::Start(at) => at,
            From::Corner(i) => search.reached[i].corner.at,
        };
        if matches!(from, From::Corner(_)) && !self.is_free(before, corner.at) {
            return true;
        }
        search.is_reached[i] = true;
        let near = Reached {
            corner,
            cost: next.cost,
            from,
            before: (before, distance(before, corner.at)),
        };
        let place = search.reached.len();
        let others = search.corners.iter().enumerate();
        let others = others.filter(|(k, _)| !search.is_reached[*k]);
        let steps = others.filter_map(|(k, to)| self.step((place, &near), (k, to)));
        search.open.extend(steps);
        search.reached.push(near);
        true
    }

    /// The straight way from the start, from a place there that `is_open` accepts.
    fn direct(&self, p: Xy, limit: f64, is_open: impl Fn(Xy) -> bool) -> Option<(f64, Xy)> {
        let nearest = self.start.nearest(p, limit)?;
        if self.is_free(nearest.1, p) {
            return Some(nearest);
        }
        let End::Edges(edges) = self.start else {
            return None;
        };
        // The nearest place of every other edge. Those close by come first, as most are far away.
        let last = limit.min(self.start.farthest(p));
        let mut most = nearest.0;
        while most < last {
            most = wider(most, nearest.0).min(last);
            let mut best: Option<(f64, Xy)> = None;
            let least = Cell::new(most);
            let meets = |around: &(V3, V3)| {
                let q = [0, 1].map(|i| p[i].clamp(around.0[i], around.1[i]));
                distance(p, q) <= least.get()
            };
            let end = edges.search::<()>(meets, |edge, _| {
                let q = on_triangle(flat(p), edge);
                let q = [q[0], q[1]];
                let cost = distance(p, q);
                if cost <= least.get() && is_open(q) && self.is_free(q, p) {
                    least.set(cost);
                    best = Some((cost, q));
                }
                ControlFlow::Continue(())
            });
            debug_assert!(end.is_continue(), "nothing ends this search");
            if best.is_some() {
                return best;
            }
        }
        None
    }

    /// The shortest way to a place `p`, and what comes before `p` on it.
    pub fn reach(&self, p: Xy, limit: f64) -> Option<(f64, From)> {
        let (cost, at) = self.start.nearest(p, limit)?;
        if self.is_free(at, p) {
            return Some((cost, From::Start(at)));
        }
        // A way through a corner to `p` and on to the goal is no shorter than one through the corner to the
        // goal, so what is left from `p` tells how far to look.
        let rest = self
            .goal
            .nearest(p, f64::INFINITY)
            .map_or(0.0, |(rest, _)| rest);
        let mut best = None;
        let mut least = limit;
        let mut next = 0;
        loop {
            let search = self.search.borrow();
            for (i, near) in search.reached.iter().enumerate().skip(next) {
                let long = distance(near.corner.at, p);
                let cost = near.cost + long;
                if cost < least
                    && near.corner.is_tight(near.before, (p, long))
                    && self.is_free(near.corner.at, p)
                {
                    least = cost;
                    best = Some((cost, From::Corner(i)));
                }
            }
            next = search.reached.len();
            drop(search);
            if self.advance(least + rest) {
                continue;
            }
            if let Some((cost, at)) = self.direct(p, least, |_| true) {
                return Some((cost, From::Start(at)));
            }
            if self.met.borrow().new.is_empty() {
                return best;
            }
        }
    }

    /// The points of a way in its order, without the one it goes to.
    pub fn way(&self, mut from: From) -> Vec<Xy> {
        let search = self.search.borrow();
        let mut way = Vec::new();
        loop {
            match from {
                From::Start(at) => {
                    way.push(at);
                    way.reverse();
                    return way;
                }
                From::Corner(i) => {
                    let Some(near) = search.reached.get(i) else {
                        return way;
                    };
                    way.push(near.corner.at);
                    from = near.from;
                }
            }
        }
    }

    /// The shortest way from `from`, the edges it starts at, to `to`, which are among those of its goal.
    pub fn to_edges(&self, from: &Soup, to: &Soup, limit: f64) -> Option<(f64, Vec<Xy>)> {
        let nearest = from.nearest_in(to, limit)?;
        let [a, b] = [nearest.a, nearest.b].map(|p| [p[0], p[1]]);
        if self.is_free(a, b) {
            return Some((nearest.distance, vec![a, b]));
        }
        let mut best: Option<(f64, Vec<Xy>)> = None;
        let mut least = limit;
        let back = Field::new(self.space, End::Edges(to), End::Edges(from), limit);
        let mut next = 0;
        loop {
            let reached = {
                let search = self.search.borrow();
                search.reached.get(next).map(|r| (r.corner.at, r.cost))
            };
            if let Some((at, cost)) = reached {
                if let Some((rest, end)) = back.direct(at, least - cost, |_| true)
                    && cost + rest < least
                {
                    least = cost + rest;
                    let mut way = self.way(From::Corner(next));
                    way.push(end);
                    best = Some((least, way));
                }
                self.meet(&back);
                next += 1;
                continue;
            }
            if self.advance(least) {
                continue;
            }
            let end = walk::<()>(
                (from, &IDENTITY),
                (to, &IDENTITY),
                &mut least,
                &mut |found, least| {
                    let (a, b) = ([found.a[0], found.a[1]], [found.b[0], found.b[1]]);
                    if found.distance < *least && self.is_free(a, b) {
                        *least = found.distance;
                        best = Some((found.distance, vec![a, b]));
                    }
                    ControlFlow::Continue(())
                },
            );
            debug_assert!(end.is_continue(), "nothing ends this search");
            if self.met.borrow().new.is_empty() {
                return best;
            }
        }
    }

    /// Takes over the walls that another search ran into.
    fn meet(&self, other: &Field<'_>) {
        let mut met = self.met.borrow_mut();
        for wall in std::mem::take(&mut other.met.borrow_mut().new) {
            if met.all.insert(wall) {
                met.new.push(wall);
            }
        }
    }
}

/// The next distance to look at after `most`, where `nearest` is the least there is.
fn wider(most: f64, nearest: f64) -> f64 {
    nearest + (2.0 * (most - nearest)).max(0.1)
}

/// Fills openings narrower than `width`. Nothing of the area is lost: growing and shrinking it alone can leave the
/// side of a wider opening a little inside the board, and the ways down its wall would begin behind that.
///
/// What stays open is what a disc of that width can reach. A disc stays in one opening, so each is looked at by itself. All
/// of them at once take many seconds on a board with thousands of holes, as the outlines of small ones cross themselves
/// when the area grows.
pub(super) fn bridged(area: &Region, width: f64, tolerance: f64) -> Region {
    let (around, openings) = openings(area);
    let filled = bridged_at_once(&around, width, tolerance);
    // Many holes of a board are of a few sizes, and what is reached in one is the same wherever it is.
    let mut known: HashMap<Vec<[i64; 2]>, usize> = HashMap::new();
    let mut kinds: Region = Vec::new();
    let mut places: Vec<(usize, Xy)> = Vec::new();
    for opening in openings.iter().filter(|o| is_wide(o, width)) {
        let Some(&corner) = opening.first().and_then(|ring| ring.first()) else {
            continue;
        };
        let own = moved(opening, [-corner[0], -corner[1]]);
        // The length of each ring and then its points, in steps far smaller than the unit of a board.
        let key = own.iter().flat_map(|ring| {
            let points = ring.iter().map(|p| p.map(|v| (v * 1e9).round() as i64));
            std::iter::once([ring.len() as i64, 0]).chain(points)
        });
        let kind = *known.entry(key.collect()).or_insert(kinds.len());
        if kind == kinds.len() {
            kinds.push(own);
        }
        places.push((kind, corner));
    }
    let reached = jobs::run(kinds.len(), |i| reached(&kinds[i], width, tolerance));
    let open = places.iter().flat_map(|&(kind, corner)| {
        let shapes = reached[kind].iter();
        shapes.map(move |shape| moved(shape, corner))
    });
    let open: Region = open.collect();
    let filled = combine(&filled, &open, OverlayRule::Difference);
    let mut filled = combine(&filled, area, OverlayRule::Union);
    without_crumbs(&mut filled, area);
    filled
}

/// Drops the parts that hold no part of `area`. Rounding leaves such crumbs in openings, and one would count as a board of
/// its own.
fn without_crumbs(filled: &mut Region, area: &Region) {
    if filled.len() < 2 {
        return;
    }
    let size = |ring: &Vec<Xy>| ring_area(ring).abs();
    let parts = area.iter().filter_map(|shape| shape.first());
    let parts: Vec<(Xy, f64)> = parts
        .filter_map(|ring| Some((*ring.first()?, size(ring))))
        .collect();
    filled.retain(|shape| {
        let Some(outline) = shape.first().and_then(|ring| Wall::new(ring.clone(), true)) else {
            return false;
        };
        let own = size(&outline.ring);
        // One that only touches the corner of a part is smaller than that.
        (parts.iter()).any(|&(corner, part)| own > part / 2.0 && outline.holds(corner))
    });
}

/// Rings in another place.
fn moved(rings: &[Vec<Xy>], [x, y]: Xy) -> Vec<Vec<Xy>> {
    let moved = |ring: &Vec<Xy>| ring.iter().map(|p| [p[0] + x, p[1] + y]).collect();
    rings.iter().map(moved).collect()
}

/// Whether a disc of a width can fit in the box around an opening.
fn is_wide(opening: &[Vec<Xy>], width: f64) -> bool {
    let around = opening
        .first()
        .and_then(|ring| bounds(std::slice::from_ref(ring)));
    around.is_some_and(|[x0, y0, x1, y1]| x1 - x0 >= width && y1 - y0 >= width)
}

/// What is inside the outermost outlines of an area, without its openings, and each opening as an area of its own, less the
/// parts of the area that are in it.
fn openings(area: &Region) -> (Region, Region) {
    let holes = area.iter().flat_map(|shape| shape.iter().skip(1));
    let mut found: Vec<(Option<Flat>, Vec<Vec<Xy>>)> = holes
        .map(|ring| (bounds(std::slice::from_ref(ring)), vec![ring.clone()]))
        .collect();
    let mut around = Region::new();
    for outline in area.iter().filter_map(|shape| shape.first()) {
        let Some(&[x, y]) = outline.first() else {
            continue;
        };
        // The innermost one that it is in. Its own holes are all inside of it and do not hold its corner.
        let holding = found.iter_mut().filter(|(around, rings)| {
            around.is_some_and(|b| overlaps(&b, &[x, y, x, y])) && ring_contains(&rings[0], [x, y])
        });
        let size = |(_, rings): &(Option<Flat>, Vec<Vec<Xy>>)| ring_area(&rings[0]).abs();
        match holding.min_by(|a, b| size(a).total_cmp(&size(b))) {
            Some((_, rings)) => rings.push(outline.clone()),
            None => around.push(vec![outline.clone()]),
        }
    }
    let mut openings: Region = found.into_iter().map(|(_, rings)| rings).collect();
    crate::surface::wind(&mut openings);
    crate::surface::wind(&mut around);
    (around, openings)
}

/// What a disc of a width reaches of an opening.
fn reached(opening: &[Vec<Xy>], width: f64, tolerance: f64) -> Region {
    let Some([x0, y0, x1, y1]) = bounds(opening) else {
        return Region::new();
    };
    let plate = vec![vec![crate::mesh::rectangle(
        [x0 - width, y0 - width],
        [x1 + width, y1 + width],
    )]];
    let area = combine(&plate, &vec![opening.to_vec()], OverlayRule::Difference);
    let filled = bridged_at_once(&area, width, tolerance);
    combine(&plate, &filled, OverlayRule::Difference)
}

/// An area that grew by a radius and shrank again, or the other way around with a radius of less than 0.
fn grown_and_back(area: &Region, radius: f64, tolerance: f64) -> Region {
    use i_overlay::mesh::float::outline::offset::OutlineOffset;
    use i_overlay::mesh::float::style::{LineJoin, OutlineStyle};
    // The angle whose chord is `tolerance` from a circle of this radius.
    let angle = 2.0 * (1.0 - (tolerance / radius.abs()).min(0.5)).acos();
    let style = |offset| OutlineStyle::new(offset).line_join(LineJoin::Round(angle));
    let first: Region = area.outline(&style(radius));
    first.outline(&style(-radius))
}

/// What is left of a shape without parts as thin as the rounding of polygon operations.
pub(super) fn without_hairs(shape: &[Vec<Xy>]) -> Region {
    grown_and_back(&vec![shape.to_vec()], -ON_LINE, ON_LINE)
}

/// [`bridged`] for an area with few openings.
fn bridged_at_once(area: &Region, width: f64, tolerance: f64) -> Region {
    let filled = grown_and_back(area, width / 2.0, tolerance);
    let filled = combine(&filled, area, OverlayRule::Union);
    let mouths = mouths(&filled, area, width, tolerance);
    if mouths.is_empty() {
        return filled;
    }
    combine(&filled, &mouths, OverlayRule::Union)
}

/// What is between the filled part of a narrow opening and the straight line across its mouth. Filling rounds it there, so
/// that a way along an edge would dip into each notch.
fn mouths(filled: &Region, area: &Region, width: f64, tolerance: f64) -> Region {
    let sides = edges(area.iter().flatten());
    let corners = area.iter().flatten().flatten().map(|p| [flat(*p); 3]);
    let corners = Soup::new(corners);
    let mut found = Region::new();
    for ring in filled.iter().flatten() {
        let is_on = |p: &Xy| sides.is_within(flat(*p), tolerance / 2.0);
        let is_on: Vec<bool> = ring.iter().map(is_on).collect();
        let Some(first) = is_on.iter().position(|on| *on) else {
            continue;
        };
        // From one place on the real edge to the next.
        let n = ring.len();
        let mut from = first;
        for to in (first + 1..=first + n).filter(|i| is_on[i % n]) {
            let arc = (from..=to).map(|i| ring[i % n]);
            let ends = [from, to].map(|i| ring[i % n]);
            let is_side = to - from < 2;
            from = to;
            if is_side {
                continue;
            }
            // The corners that it goes between. Rounding leaves it a little beside them.
            let [a, b] = ends.map(|p| {
                let near = corners.nearest_to(flat(p), 4.0 * tolerance)?;
                Some([near.b[0], near.b[1]])
            });
            // One that touches two straight sides is in the corner of an opening and not at its mouth.
            let is_mouth = a.is_some() || b.is_some();
            let long = distance(a.unwrap_or(ends[0]), b.unwrap_or(ends[1]));
            if is_mouth && long <= width + 4.0 * tolerance {
                let arc = a.into_iter().chain(arc).chain(b).collect();
                let mut shape = vec![vec![arc]];
                crate::surface::wind(&mut shape);
                found.extend(shape);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::rectangle;
    use crate::surface::clipped;

    /// Three bars of 1 × 8 in an area of 20 × 10, with ways up and down between them.
    fn maze() -> Space {
        Space::over(&[
            rectangle([0.0, 0.0], [20.0, 10.0]),
            rectangle([5.0, -1.0], [6.0, 8.0]),
            rectangle([10.0, 2.0], [11.0, 11.0]),
            rectangle([15.0, -1.0], [16.0, 8.0]),
        ])
    }

    #[test]
    fn a_way_bends_at_the_corners_of_the_walls_in_it_only() {
        let from = edges([&rectangle([1.0, 1.0], [2.0, 2.0])]);
        let to = edges([&rectangle([7.0, 1.0], [8.0, 2.0])]);
        let maze = maze();
        let field = Field::new(&maze, End::Edges(&from), End::Edges(&to), f64::INFINITY);
        let (long, way) = field.to_edges(&from, &to, f64::INFINITY).unwrap();
        // From (2, 2) over (5, 8) and (6, 8) to (7, 2).
        let expected = 45.0_f64.sqrt() + 1.0 + 37.0_f64.sqrt();
        assert!((long - expected).abs() < 1e-9, "{long} {way:?}");
        assert_eq!(way, [[2.0, 2.0], [5.0, 8.0], [6.0, 8.0], [7.0, 2.0]]);
        let met = field.met.borrow().all.clone();
        assert!(
            met.contains(&1) && !met.contains(&3),
            "the last bar is not looked at: {met:?}"
        );
        let none = field.to_edges(&from, &to, expected - 0.01);
        assert!(none.is_none(), "it is longer than the limit");
    }

    #[test]
    fn a_line_may_run_along_a_wall_and_not_through_it() {
        let maze = maze();
        let is_free = |a, b| maze.bar(a, b).is_none();
        assert!(is_free([5.0, 8.0], [6.0, 8.0]));
        assert!(is_free([5.0, 1.0], [5.0, 8.0]));
        assert!(is_free([4.0, 7.0], [6.0, 9.0]), "at a corner");
        assert!(!is_free([5.0, 1.0], [6.0, 7.0]), "both ends on it");
        assert!(!is_free([5.0, 0.0], [6.0, 8.0]), "to a corner");
        assert_eq!(maze.bar([4.0, 1.0], [7.0, 1.0]), Some(1));
        assert!(maze.walls[1].holds([5.0, 3.0]) && !maze.walls[1].holds([4.9, 3.0]));
    }

    /// PV-SPACE-3.6
    #[test]
    fn a_narrow_opening_is_filled_and_a_wide_one_stays() {
        let mut area = vec![vec![
            rectangle([0.0, 0.0], [20.0, 10.0]),
            rectangle([5.0, 1.0], [5.8, 9.0]),
            rectangle([10.0, 1.0], [12.0, 9.0]),
        ]];
        crate::surface::wind(&mut area);
        let filled = bridged(&area, 1.0, 1e-3);
        let long: Vec<usize> = filled.iter().map(Vec::len).collect();
        assert_eq!(long, [2], "one shape with one hole");
        let hole = ring_area(&filled[0][1]).abs();
        // The corners of the slot are rounded with half of the width.
        let round = (4.0 - std::f64::consts::PI) * 0.25;
        assert!((hole - (16.0 - round)).abs() < 0.01, "{hole}");
    }

    #[test]
    fn a_crumb_beside_a_board_is_no_part_of_it() {
        let board = vec![rectangle([0.0, 0.0], [20.0, 10.0])];
        let island = vec![rectangle([30.0, 0.0], [31.0, 1.0])];
        let crumb = |x: f64, y: f64| vec![rectangle([x, y], [x + 1e-3, y + 3e-4])];
        let area = vec![board.clone(), island.clone()];
        // One of them touches the corner of the board.
        let mut filled = vec![crumb(25.0, 5.0), board, crumb(-1e-3, -3e-4), island];
        without_crumbs(&mut filled, &area);
        assert_eq!(filled, area);
    }

    /// A round hole with its corners on the circle.
    fn round([x, y]: Xy, radius: f64) -> Vec<Xy> {
        crate::mesh::circle([x, y], radius, 40)
    }

    /// Areas of the two that the other lacks.
    fn difference(a: &Region, b: &Region) -> f64 {
        let size = |region: &Region| -> f64 {
            let rings = region.iter().flatten();
            rings.map(|ring| ring_area(ring)).sum::<f64>().abs()
        };
        size(&combine(a, b, OverlayRule::Xor))
    }

    /// PV-SPACE-3.6: openings of all kinds, one by one, are filled as when the whole area grows and shrinks.
    #[test]
    fn openings_are_filled_one_by_one_as_all_at_once() {
        let corner = |x: f64, y: f64, a: f64, b: f64| {
            vec![
                [x, y],
                [x + a, y],
                [x + a, y + b],
                [x + b, y + b],
                [x + b, y + a],
                [x, y + a],
            ]
        };
        let plate = vec![vec![rectangle([0.0, 0.0], [30.0, 20.0])]];
        let holes: Region = [
            // Narrower than all widths, as wide as one of them, and wider.
            round([3.0, 3.0], 0.1),
            round([6.0, 3.0], 0.5),
            round([9.0, 3.0], 1.2),
            rectangle([12.0, 2.0], [12.2, 6.0]),
            rectangle([14.0, 2.0], [15.2, 6.0]),
            // Two arms of an L that are narrower than the widest.
            corner(18.0, 2.0, 5.0, 1.1),
            // Holes that run into each other, and that touch at a corner.
            round([4.0, 10.0], 0.4),
            round([4.6, 10.0], 0.4),
            round([5.2, 10.0], 0.8),
            rectangle([8.0, 9.0], [9.0, 10.0]),
            rectangle([9.0, 10.0], [10.4, 11.4]),
            // On the outline, as a notch with a narrow mouth, and one that only touches it.
            rectangle([13.0, 18.0], [13.8, 21.0]),
            round([20.0, 20.0], 0.6),
            rectangle([27.0, 10.0], [30.0, 10.7]),
            round([0.5, 15.0], 0.5),
            // Around a part that hangs on nothing: a wide gap and a narrow one.
            rectangle([22.0, 12.0], [26.0, 16.0]),
        ]
        .map(|ring| vec![ring])
        .into();
        let mut area = clipped(plate.clone(), &plate, &holes);
        area.push(vec![rectangle([22.3, 12.3], [24.5, 14.5])]);
        crate::surface::wind(&mut area);
        for width in [0.25, 1.0, 1.5] {
            let (own, all) = (
                bridged(&area, width, 1e-3),
                bridged_at_once(&area, width, 1e-3),
            );
            let off = difference(&own, &all);
            assert!(off < 1e-4, "{off} mm² at {width}");
            let lost = combine(&area, &own, OverlayRule::Difference);
            assert!(difference(&lost, &Region::new()) < 1e-5, "at {width}");
        }
    }
}
