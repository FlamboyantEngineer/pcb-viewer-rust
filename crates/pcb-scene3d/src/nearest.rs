//! The least distance between two sets of triangles, with the two points it lies between.
//!
//! A [`Soup`] keeps the triangles of one geometry in its own frame with a tree of boxes over
//! them. It is made once; the same soup is asked again at any placement, and copies of a part
//! share it.

use std::ops::ControlFlow;
use std::task::Poll;

use crate::math::{IDENTITY, Mat4, apply, cross, distance, dot, length, lerp, sub};

/// A point or direction in millimetres.
pub type V3 = [f64; 3];

/// Most triangles kept in one box.
const LEAF: usize = 4;

/// The distances of [`nearest`] are the least ones to within this many millimetres. Between
/// parallel faces a great many pairs are equally near but for rounding, and without a margin
/// each of them would be looked at.
pub const SLACK: f64 = 1e-9;

/// The rounding of the sums that take a pair of triangles away unseen may not take one that is
/// just within the limit.
const ROUNDING: f64 = 1e-9;

/// A box around some triangles: its lowest and its highest corner.
pub(crate) type Box3 = (V3, V3);

const EMPTY: Box3 = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);

fn grow(b: &mut Box3, p: V3) {
    for (i, v) in p.into_iter().enumerate() {
        b.0[i] = b.0[i].min(v);
        b.1[i] = b.1[i].max(v);
    }
}

/// The box around points.
pub(crate) fn around(points: impl IntoIterator<Item = V3>) -> Box3 {
    points.into_iter().fold(EMPTY, |mut b, p| {
        grow(&mut b, p);
        b
    })
}

/// The box around a box that `m` has moved.
pub(crate) fn moved(b: &Box3, m: &Mat4) -> Box3 {
    let middle = apply(m, [0, 1, 2].map(|i| f64::midpoint(b.0[i], b.1[i])));
    let half = [0, 1, 2].map(|i| (b.1[i] - b.0[i]) / 2.0);
    let reach = [0, 1, 2].map(|i| (0..3).map(|k| m[k * 4 + i].abs() * half[k]).sum::<f64>());
    (
        [0, 1, 2].map(|i| middle[i] - reach[i]),
        [0, 1, 2].map(|i| middle[i] + reach[i]),
    )
}

/// The square of the distance between two boxes, 0 when they meet.
pub(crate) fn apart(a: &Box3, b: &Box3) -> f64 {
    let gaps = [0, 1, 2].map(|i| (a.0[i] - b.1[i]).max(b.0[i] - a.1[i]).max(0.0));
    dot(gaps, gaps)
}

#[derive(Debug, Clone, Copy)]
enum Inside {
    /// The places of two smaller boxes.
    Boxes(usize, usize),
    /// Triangles, by the first one and the one after the last in [`Soup::triangles`].
    Triangles(usize, usize),
}

#[derive(Debug, Clone, Copy)]
struct Node {
    around: Box3,
    inside: Inside,
}

/// Triangles in their own frame, ready to be asked for distances.
#[derive(Debug, Clone, Default)]
pub struct Soup {
    /// The corners, and the place each triangle was given at.
    triangles: Vec<([V3; 3], usize)>,
    /// The first one holds all others.
    nodes: Vec<Node>,
}

impl Soup {
    /// Triangles by their corners, millimetres. One with a coordinate that is not a finite
    /// number is left out; [`Self::len`] tells how many remain.
    pub fn new(triangles: impl IntoIterator<Item = [V3; 3]>) -> Self {
        let numbered = triangles.into_iter().enumerate();
        let finite = numbered.filter(|(_, t)| t.iter().flatten().all(|v| v.is_finite()));
        let mut soup = Self {
            triangles: finite.map(|(i, t)| (t, i)).collect(),
            nodes: Vec::new(),
        };
        if !soup.triangles.is_empty() {
            soup.divide(0, soup.triangles.len());
        }
        soup
    }

    /// How many triangles there are.
    pub fn len(&self) -> usize {
        self.triangles.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    /// The lowest and the highest corner of a box around all triangles, in their own frame.
    pub fn bounds(&self) -> Option<(V3, V3)> {
        self.nodes.first().map(|n| n.around)
    }

    /// Gives the triangles whose boxes, and all boxes around them, `meets` accepts, with the
    /// places they were given at: for a ray, a plane or a region. `meets` gets the lowest and the
    /// highest corner in the triangles' own frame, and `visit` may end the search.
    pub fn search<B>(
        &self,
        mut meets: impl FnMut(&(V3, V3)) -> bool,
        mut visit: impl FnMut(&[V3; 3], usize) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        let mut open = if self.is_empty() { vec![] } else { vec![0] };
        while let Some(at) = open.pop() {
            let node = &self.nodes[at];
            if !meets(&node.around) {
                continue;
            }
            match node.inside {
                Inside::Boxes(low, high) => open.extend([high, low]),
                Inside::Triangles(from, to) => {
                    for (t, place) in &self.triangles[from..to] {
                        visit(t, *place)?;
                    }
                }
            }
        }
        ControlFlow::Continue(())
    }

    /// Where each triangle is kept, for [`Self::at`], in the order given. One that was left out has the place 0.
    pub(crate) fn places(&self) -> Vec<u32> {
        let given = self.triangles.iter().map(|(_, given)| given + 1).max();
        let mut places = vec![0; given.unwrap_or(0)];
        for (at, (_, given)) in self.triangles.iter().enumerate() {
            places[*given] = at as u32;
        }
        places
    }

    /// The corners of the triangle kept at a place.
    pub(crate) fn at(&self, place: u32) -> [V3; 3] {
        self.triangles[place as usize].0
    }

    /// The point of the triangles nearest to `p`, both in their own frame, when it is no more
    /// than `limit` millimetres away: [`Nearest::b`] is that point and [`Nearest::a`] is `p`.
    pub fn nearest_to(&self, p: V3, limit: f64) -> Option<Nearest> {
        let mut best: Option<Nearest> = None;
        let mut least = if limit < 0.0 {
            return None;
        } else {
            limit * limit
        };
        let gap = |i: usize| (apart(&self.nodes[i].around, &(p, p)), i);
        let mut open = if self.is_empty() {
            vec![]
        } else {
            vec![gap(0)]
        };
        // Nearer boxes first: once a triangle is found, most of the others are farther.
        while let Some((square, i)) = open.pop() {
            if square > least {
                continue;
            }
            match self.nodes[i].inside {
                Inside::Boxes(low, high) => {
                    let (low, high) = (gap(low), gap(high));
                    open.extend(if low.0 <= high.0 {
                        [high, low]
                    } else {
                        [low, high]
                    });
                }
                Inside::Triangles(from, to) => {
                    for (t, place) in &self.triangles[from..to] {
                        let q = on_triangle(p, t);
                        let way = sub(q, p);
                        let square = dot(way, way);
                        if square < least || (best.is_none() && square <= least) {
                            least = square;
                            best = Some(Nearest {
                                distance: square.sqrt(),
                                a: p,
                                b: q,
                                triangle_a: 0,
                                triangle_b: *place,
                            });
                        }
                    }
                }
            }
        }
        best
    }

    /// [`nearest_within`] for two sets in one frame.
    pub(crate) fn nearest_in(&self, other: &Self, limit: f64) -> Option<Nearest> {
        let found = nearest_within(self, &IDENTITY, other, &IDENTITY, limit, || false);
        found.continue_value().flatten()
    }

    /// Whether a triangle comes within `limit` of `p`, both in their own frame.
    pub(crate) fn is_within(&self, p: V3, limit: f64) -> bool {
        self.is_near(p, limit, |_| limit)
    }

    /// Whether a triangle comes as near to `p` as `limit_of` says for its place in the list given,
    /// which is never more than `widest`.
    pub(crate) fn is_near(&self, p: V3, widest: f64, limit_of: impl Fn(usize) -> f64) -> bool {
        let meets = |around: &Box3| apart(around, &(p, p)) <= widest * widest;
        let end = self.search(meets, |t, place| {
            let (way, limit) = (sub(on_triangle(p, t), p), limit_of(place));
            if dot(way, way) <= limit * limit {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        end.is_break()
    }

    /// Makes the box of some triangles and those within it, and gives its place.
    fn divide(&mut self, from: usize, to: usize) -> usize {
        let at = self.nodes.len();
        self.nodes.push(Node {
            around: EMPTY,
            inside: Inside::Triangles(from, to),
        });
        if to - from <= LEAF {
            let own = self.triangles[from..to].iter();
            self.nodes[at].around = around(own.flat_map(|(t, _)| *t));
        } else {
            let middle = |t: &[V3; 3], i: usize| t[0][i] + t[1][i] + t[2][i];
            let mut middles = EMPTY;
            for (t, _) in &self.triangles[from..to] {
                grow(&mut middles, [0, 1, 2].map(|i| middle(t, i)));
            }
            let size = sub(middles.1, middles.0);
            let axis = (0..3).fold(0, |best, i| if size[i] > size[best] { i } else { best });
            let half = (to - from) / 2;
            self.triangles[from..to].select_nth_unstable_by(half, |(a, _), (b, _)| {
                middle(a, axis).total_cmp(&middle(b, axis))
            });
            let low = self.divide(from, from + half);
            let high = self.divide(from + half, to);
            let [low_box, high_box] = [low, high].map(|i| self.nodes[i].around);
            self.nodes[at].around = around([low_box.0, low_box.1, high_box.0, high_box.1]);
            self.nodes[at].inside = Inside::Boxes(low, high);
        }
        at
    }
}

/// How near two sets of triangles come.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nearest {
    /// The distance, millimetres: 0 where triangles touch or cross.
    pub distance: f64,
    /// The point on the first set, where it is placed.
    pub a: V3,
    /// The point on the second set, where it is placed.
    pub b: V3,
    /// The triangle of the first set, by its place in the list given to [`Soup::new`].
    pub triangle_a: usize,
    /// The triangle of the second set.
    pub triangle_b: usize,
}

/// The least distance between `a` and `b`, moved by a matrix each. `None` when either is empty.
///
/// Surfaces are compared, not volumes: a body wholly within another one has the distance to the
/// skin around it. The matrices may scale; distances are measured after them.
pub fn nearest(a: &Soup, at_a: &Mat4, b: &Soup, at_b: &Mat4) -> Option<Nearest> {
    match nearest_within(a, at_a, b, at_b, f64::INFINITY, || false) {
        ControlFlow::Continue(found) => found,
        ControlFlow::Break(()) => None,
    }
}

/// [`nearest`] when it is no more than `limit` millimetres. `stop` is asked before each pair of
/// triangles; once it says yes the search breaks off without an answer.
pub fn nearest_within(
    a: &Soup,
    at_a: &Mat4,
    b: &Soup,
    at_b: &Mat4,
    limit: f64,
    mut stop: impl FnMut() -> bool,
) -> ControlFlow<(), Option<Nearest>> {
    enum End {
        Stopped,
        Touching,
    }
    let mut best = Best::default();
    let mut limit = limit;
    let end = walk((a, at_a), (b, at_b), &mut limit, &mut |found, limit| {
        if stop() {
            return ControlFlow::Break(End::Stopped);
        }
        if best.offer(found, limit) {
            return ControlFlow::Break(End::Touching);
        }
        ControlFlow::Continue(())
    });
    match end {
        ControlFlow::Break(End::Stopped) => ControlFlow::Break(()),
        ControlFlow::Break(End::Touching) | ControlFlow::Continue(()) => {
            ControlFlow::Continue(best.0)
        }
    }
}

/// The nearest pair of those that a search has come to.
#[derive(Debug, Clone, Copy, Default)]
struct Best(Option<Nearest>);

impl Best {
    /// How near another pair has to be to be worth a look.
    fn limit(&self) -> f64 {
        (self.0).map_or(f64::INFINITY, |b| (b.distance - SLACK).max(0.0))
    }

    /// Takes a pair that is nearer, and lowers the limit then. Gives whether it touches: nothing is nearer
    /// than that.
    fn offer(&mut self, found: Nearest, limit: &mut f64) -> bool {
        let is_nearer = self.0.is_none_or(|b| found.distance < b.distance);
        if found.distance > *limit || !is_nearer {
            return false;
        }
        self.0 = Some(found);
        *limit = self.limit();
        found.distance <= 0.0
    }
}

/// Gives every pair of triangles of `a` and `b` that are within `limit` millimetres of each
/// other, moved by a matrix each, in no particular order. Those that touch or cross have the
/// distance 0. `visit` may end the search, which is then what is returned.
pub fn pairs_within<B>(
    a: &Soup,
    at_a: &Mat4,
    b: &Soup,
    at_b: &Mat4,
    limit: f64,
    mut visit: impl FnMut(Nearest) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let mut within = limit;
    walk((a, at_a), (b, at_b), &mut within, &mut |found, within| {
        if found.distance <= *within {
            visit(found)?;
        }
        ControlFlow::Continue(())
    })
}

/// A search for what [`nearest`] finds that can be left and taken up again, so that a long one can be
/// spread over the frames of a view. It holds for the two sets and the places it began with.
#[derive(Debug, Clone, Default)]
pub struct Search {
    /// `None` before the first step.
    open: Option<Vec<Pair>>,
    best: Best,
}

impl Search {
    /// Goes on for about `steps` pairs of boxes or triangles, at least one, and takes what it used
    /// from them. Give the same sets and places each time. Once it is ready it says the same again.
    pub fn go_on(
        &mut self,
        a: (&Soup, &Mat4),
        b: (&Soup, &Mat4),
        steps: &mut u64,
    ) -> Poll<Option<Nearest>> {
        let (a, b) = (Set::new(a), Set::new(b));
        let mut open = (self.open.take()).unwrap_or_else(|| Pair::first(a, b));
        let mut limit = self.best.limit();
        let mut of_leaf = Vec::with_capacity(LEAF);
        while let Some(pair) = open.pop() {
            let mut used = 1;
            let best = &mut self.best;
            let end = pair.look(
                a,
                b,
                &mut open,
                &mut of_leaf,
                &mut limit,
                &mut |found, limit| {
                    used += 1;
                    if best.offer(found, limit) {
                        return ControlFlow::Break(());
                    }
                    ControlFlow::Continue(())
                },
            );
            if end.is_break() {
                open.clear();
            }
            *steps = steps.saturating_sub(used);
            if *steps == 0 && !open.is_empty() {
                self.open = Some(open);
                return Poll::Pending;
            }
        }
        self.open = Some(open);
        Poll::Ready(self.best.0)
    }
}

/// Goes through the pairs whose boxes are within `limit`, nearer boxes first. `visit` may lower
/// it.
pub(crate) fn walk<B>(
    a: (&Soup, &Mat4),
    b: (&Soup, &Mat4),
    limit: &mut f64,
    visit: &mut impl FnMut(Nearest, &mut f64) -> ControlFlow<B>,
) -> ControlFlow<B> {
    let (a, b) = (Set::new(a), Set::new(b));
    let mut open = Pair::first(a, b);
    let mut of_leaf = Vec::with_capacity(LEAF);
    while let Some(pair) = open.pop() {
        pair.look(a, b, &mut open, &mut of_leaf, limit, visit)?;
    }
    ControlFlow::Continue(())
}

/// One of two sets that are searched, and where it is.
#[derive(Clone, Copy)]
struct Set<'a> {
    soup: &'a Soup,
    /// `None` for one that stays in its own frame.
    at: Option<&'a Mat4>,
}

impl<'a> Set<'a> {
    fn new((soup, at): (&'a Soup, &'a Mat4)) -> Self {
        let is_still = at.map(f64::to_bits) == IDENTITY.map(f64::to_bits);
        Self {
            soup,
            at: (!is_still).then_some(at),
        }
    }

    /// The box of a node where it is placed, with its number.
    fn node(self, i: usize) -> (usize, Box3) {
        let own = &self.soup.nodes[i].around;
        (i, self.at.map_or(*own, |at| moved(own, at)))
    }

    /// Triangles of a leaf where they are placed, with their numbers.
    fn leaf(self, from: usize, to: usize) -> impl Iterator<Item = ([V3; 3], usize)> + 'a {
        let own = self.soup.triangles[from..to].iter();
        own.map(move |(t, i)| (self.at.map_or(*t, |at| t.map(|p| apply(at, p))), *i))
    }
}

/// The triangles of a leaf where they are placed, each with its box and its number.
type Leaf = Vec<([V3; 3], Box3, usize)>;

/// A box of one set and a box of the other, by their places, where they are and how far they are apart.
#[derive(Debug, Clone, Copy)]
struct Pair {
    /// The square of the distance.
    gap: f64,
    a: (usize, Box3),
    b: (usize, Box3),
}

impl Pair {
    fn new(a: (usize, Box3), b: (usize, Box3)) -> Self {
        Self {
            gap: apart(&a.1, &b.1),
            a,
            b,
        }
    }

    /// The boxes around everything.
    fn first(a: Set<'_>, b: Set<'_>) -> Vec<Self> {
        if a.soup.is_empty() || b.soup.is_empty() {
            return Vec::new();
        }
        vec![Self::new(a.node(0), b.node(0))]
    }

    /// Puts the smaller boxes within these two on the stack, or visits their triangles.
    fn look<B>(
        self,
        a: Set<'_>,
        b: Set<'_>,
        open: &mut Vec<Self>,
        of_leaf: &mut Leaf,
        limit: &mut f64,
        visit: &mut impl FnMut(Nearest, &mut f64) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        if self.gap > *limit * *limit {
            return ControlFlow::Continue(());
        }
        // Moved when they are come to: two large sets that meet in one place open few of their boxes.
        let size = |(_, (low, high)): &(usize, Box3)| {
            let d = sub(*high, *low);
            dot(d, d)
        };
        // Opens the larger of the two boxes.
        let halves = match (a.soup.nodes[self.a.0].inside, b.soup.nodes[self.b.0].inside) {
            (Inside::Triangles(a0, a1), Inside::Triangles(b0, b1)) => {
                of_leaf.clear();
                of_leaf.extend(b.leaf(b0, b1).map(|(t, place)| (t, around(t), place)));
                for (ta, place_a) in a.leaf(a0, a1) {
                    let box_a = around(ta);
                    for (tb, box_b, place_b) in &*of_leaf {
                        let reach = *limit + ROUNDING;
                        if apart(&box_a, box_b) > reach * reach || are_apart(&ta, tb, reach) {
                            continue;
                        }
                        let (p, q) = between(&ta, tb);
                        let found = Nearest {
                            distance: distance(p, q),
                            a: p,
                            b: q,
                            triangle_a: place_a,
                            triangle_b: *place_b,
                        };
                        visit(found, limit)?;
                    }
                }
                return ControlFlow::Continue(());
            }
            (Inside::Boxes(l, h), Inside::Boxes(..)) if size(&self.a) > size(&self.b) => {
                [l, h].map(|i| Self::new(a.node(i), self.b))
            }
            (_, Inside::Boxes(l, h)) => [l, h].map(|k| Self::new(self.a, b.node(k))),
            (Inside::Boxes(l, h), Inside::Triangles(..)) => {
                [l, h].map(|i| Self::new(a.node(i), self.b))
            }
        };
        let [x, y] = halves;
        // The last one put on the stack is the next one looked at. Of two as near it is the second.
        open.extend(if y.gap > x.gap { [y, x] } else { [x, y] });
        ControlFlow::Continue(())
    }
}

/// Whether two triangles are farther apart than `limit` along one of the directions that divide
/// most of them: the normals of their planes and, within these, of their edges. A cheap no for pairs
/// that only share a box.
fn are_apart(a: &[V3; 3], b: &[V3; 3], limit: f64) -> bool {
    // The distance of two segments takes less time than this.
    if is_segment(a) && is_segment(b) {
        return false;
    }
    let gap = |axis: V3| {
        let square = dot(axis, axis);
        let span = |t: &[V3; 3]| {
            let [p, q, r] = t.map(|p| dot(axis, sub(p, a[0])));
            (p.min(q).min(r), p.max(q).max(r))
        };
        let ((low_a, high_a), (low_b, high_b)) = (span(a), span(b));
        let gap = (low_a - high_b).max(low_b - high_a);
        gap > 0.0 && gap * gap > limit * limit * square
    };
    [a, b].into_iter().any(|t| {
        let edges = [sub(t[1], t[0]), sub(t[2], t[1]), sub(t[0], t[2])];
        let normal = cross(edges[0], edges[1]);
        gap(normal) || edges.into_iter().any(|e| gap(cross(normal, e)))
    })
}

/// Whether a triangle is a line between its first two corners.
fn is_segment(t: &[V3; 3]) -> bool {
    t[1].map(f64::to_bits) == t[2].map(f64::to_bits)
}

/// The nearest points of two triangles, the same point twice where they meet.
fn between(a: &[V3; 3], b: &[V3; 3]) -> (V3, V3) {
    let edges = |t: &[V3; 3]| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])];
    let mut best = (f64::INFINITY, a[0], b[0]);
    let mut keep = |p: V3, q: V3| {
        let d = sub(p, q);
        let square = dot(d, d);
        if square < best.0 {
            best = (square, p, q);
        }
    };
    if is_segment(a) && is_segment(b) {
        let (own, other) = ((a[0], a[1]), (b[0], b[1]));
        let (p, q) = between_segments(own, other);
        keep(p, q);
        // Exact also where the two are nearly parallel.
        for p in [own.0, own.1] {
            keep(p, between_segments((p, p), other).1);
        }
        for q in [other.0, other.1] {
            keep(between_segments((q, q), own).1, q);
        }
        return (best.1, best.2);
    }
    for (p, q) in edges(a) {
        if let Some(x) = pierced(p, q, b) {
            return (x, x);
        }
        for (r, s) in edges(b) {
            let (x, y) = between_segments((p, q), (r, s));
            keep(x, y);
        }
    }
    for (p, q) in edges(b) {
        if let Some(x) = pierced(p, q, a) {
            return (x, x);
        }
    }
    for p in *a {
        if let Some(q) = above(p, b) {
            keep(p, q);
        }
    }
    for q in *b {
        if let Some(p) = above(q, a) {
            keep(p, q);
        }
    }
    (best.1, best.2)
}

/// The normal of a triangle, twice its area long. `None` when it has no area: its corners are on
/// one line to within the rounding of their coordinates, and the direction of the rest is noise.
pub(crate) fn normal_of(t: &[V3; 3]) -> Option<V3> {
    let edges = [sub(t[1], t[0]), sub(t[2], t[0]), sub(t[2], t[1])];
    let normal = cross(edges[0], edges[1]);
    let size = t
        .iter()
        .flatten()
        .fold(0.0, |size: f64, v| size.max(v.abs()));
    let long = edges.iter().fold(0.0, |long: f64, e| long.max(dot(*e, *e)));
    let noise = 32.0 * f64::EPSILON * size;
    (dot(normal, normal) > noise * noise * long).then_some(normal)
}

/// How much of the view from `p` a triangle takes, of 4π: more than 0 when `p` is behind it. The sum
/// over a closed surface that faces outward is 4π inside of it and 0 outside.
pub(crate) fn solid_angle(p: V3, t: &[V3; 3]) -> f64 {
    let [a, b, c] = t.map(|q| sub(q, p));
    let [la, lb, lc] = [a, b, c].map(length);
    let below = la * lb * lc + dot(a, b) * lc + dot(b, c) * la + dot(c, a) * lb;
    2.0 * dot(a, cross(b, c)).atan2(below)
}

/// The point of `t`'s plane nearest to `p`, when it is within the triangle. `None` also for a
/// triangle without an area, whose edges say all there is.
fn above(p: V3, t: &[V3; 3]) -> Option<V3> {
    let normal = normal_of(t)?;
    let within = |a: V3, b: V3| dot(cross(sub(b, a), sub(p, a)), normal) >= 0.0;
    let is_within = within(t[0], t[1]) && within(t[1], t[2]) && within(t[2], t[0]);
    let height = dot(sub(p, t[0]), normal) / dot(normal, normal);
    is_within.then(|| [0, 1, 2].map(|i| p[i] - normal[i] * height))
}

/// The point of a triangle nearest to `p`.
pub(crate) fn on_triangle(p: V3, t: &[V3; 3]) -> V3 {
    if is_segment(t) {
        return between_segments((p, p), (t[0], t[1])).1;
    }
    above(p, t).unwrap_or_else(|| {
        let on_edges = [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]
            .map(|(from, to)| between_segments((p, p), (from, to)).1);
        let square = |q: V3| {
            let way = sub(p, q);
            dot(way, way)
        };
        let nearer = |q, r| if square(r) < square(q) { r } else { q };
        on_edges.into_iter().reduce(nearer).unwrap_or(t[0])
    })
}

/// Where the segment from `p` to `q` goes through a triangle.
fn pierced(p: V3, q: V3, t: &[V3; 3]) -> Option<V3> {
    let normal = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let (from, to) = (dot(sub(p, t[0]), normal), dot(sub(q, t[0]), normal));
    // One in the plane is found by its ends and the edges it crosses.
    let fall = from - to;
    if from * to > 0.0 || fall.abs() <= 0.0 {
        return None;
    }
    let along = from / fall;
    above(lerp(p, q, along), t)
}

/// The nearest points of two segments. Either may be a point.
pub fn between_segments(a: (V3, V3), b: (V3, V3)) -> (V3, V3) {
    let (da, db, r) = (sub(a.1, a.0), sub(b.1, b.0), sub(a.0, b.0));
    let (aa, bb, ab) = (dot(da, da), dot(db, db), dot(da, db));
    let (ar, br) = (dot(da, r), dot(db, r));
    let part = |over: f64, under: f64| {
        if under > 0.0 {
            (over / under).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    // Where the lines come nearest, held within the first segment; any place for parallel ones.
    let s = part(ab * br - ar * bb, aa * bb - ab * ab);
    let t = part(ab * s + br, bb);
    let s = part(ab * t - ar, aa);
    (lerp(a.0, a.1, s), lerp(b.0, b.1, t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{add, mul, rotate_x, rotate_y, rotate_z, translate};

    /// The twelve triangles of a box around the origin.
    fn block(size: V3) -> Soup {
        let half = size.map(|v| v / 2.0);
        let corner = |bits: usize| {
            [0, 1, 2].map(|i| {
                if bits >> i & 1 == 1 {
                    half[i]
                } else {
                    -half[i]
                }
            })
        };
        let sides = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        Soup::new(sides.iter().flat_map(|side| {
            let [a, b, c, d] = side.map(corner);
            [[a, b, c], [a, c, d]]
        }))
    }

    /// Numbers that look random and are the same on every run.
    struct Numbers(u64);

    impl Numbers {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 33) as f64 / f64::from(1u32 << 31)
        }

        fn point(&mut self, size: f64) -> V3 {
            [0; 3].map(|_| (self.next() - 0.5) * size)
        }
    }

    #[test]
    fn the_gap_of_two_blocks_is_found_with_a_point_on_each() {
        let cube = block([10.0; 3]);
        let found = nearest(&cube, &IDENTITY, &cube, &translate(20.0, 1.0, -2.0)).unwrap();
        assert!((found.distance - 10.0).abs() < 1e-9, "{found:?}");
        assert!((found.a[0] - 5.0).abs() < 1e-9 && (found.b[0] - 15.0).abs() < 1e-9);
        assert!((found.a[1] - found.b[1]).abs() < 1e-9 && (found.a[2] - found.b[2]).abs() < 1e-9);
    }

    #[test]
    fn a_corner_over_a_face_and_two_crossed_edges_are_exact() {
        let cube = block([2.0; 3]);
        // Turned so that a corner looks straight down.
        let tip = mul(
            &rotate_y((1.0 / 3f64.sqrt()).acos().to_degrees()),
            &rotate_z(45.0),
        );
        let above = mul(&translate(0.1, 0.2, 1.0 + 3f64.sqrt() + 0.7), &tip);
        let found = nearest(&cube, &IDENTITY, &cube, &above).unwrap();
        assert!((found.distance - 0.7).abs() < 1e-9, "{found:?}");
        // Edges along X below and along Y above.
        let ridge = rotate_x(45.0);
        let other = mul(
            &translate(0.0, 0.0, 2.0 * 2f64.sqrt() + 0.3),
            &rotate_y(45.0),
        );
        let found = nearest(&cube, &ridge, &cube, &other).unwrap();
        assert!((found.distance - 0.3).abs() < 1e-9, "{found:?}");
    }

    #[test]
    fn bodies_that_touch_or_cross_are_no_distance_apart() {
        let cube = block([10.0; 3]);
        for x in [10.0, 9.0, 3.0, 0.0] {
            let found = nearest(&cube, &IDENTITY, &cube, &translate(x, 0.5, 0.25)).unwrap();
            assert!(found.distance < 1e-9, "at {x}: {found:?}");
        }
        // Within the other one: the distance to its skin.
        let small = block([2.0; 3]);
        let found = nearest(&small, &IDENTITY, &cube, &translate(1.0, 0.0, 0.0)).unwrap();
        assert!((found.distance - 3.0).abs() < 1e-9, "{found:?}");
    }

    /// PV-MEAS-1.5
    #[test]
    fn a_search_in_short_steps_ends_with_the_same_pair() {
        let mut numbers = Numbers(3);
        let mut some = |n: usize, high: f64| {
            let one = |_| {
                let at = numbers.point(20.0);
                [0; 3].map(|_| {
                    let p = numbers.point(3.0);
                    [at[0] + p[0], at[1] + p[1], high + p[2]]
                })
            };
            Soup::new((0..n).map(one).collect::<Vec<_>>())
        };
        let (a, b) = (some(200, 0.0), some(150, 0.0));
        let empty = Soup::default();
        for (b, high) in [(&b, 9.0), (&b, 2.0), (&b, 0.0), (&empty, 0.0)] {
            let place = mul(&translate(0.0, 0.0, high), &rotate_z(20.0));
            let whole = nearest(&a, &IDENTITY, b, &place);
            for size in [1, 40, u64::MAX] {
                let (mut search, mut turns) = (Search::default(), 0);
                let found = loop {
                    turns += 1;
                    let mut steps = size;
                    let next = search.go_on((&a, &IDENTITY), (b, &place), &mut steps);
                    if let Poll::Ready(found) = next {
                        break found;
                    }
                    assert_eq!(steps, 0);
                };
                assert_eq!(found, whole);
                assert_eq!(turns > 1, size < 41 && whole.is_some());
                let again = search.go_on((&a, &IDENTITY), (b, &place), &mut 1);
                assert_eq!(again, Poll::Ready(whole));
            }
        }
    }

    #[test]
    fn the_tree_finds_what_every_pair_finds() {
        let mut numbers = Numbers(7);
        for round in 0..40 {
            let mut some = |n: usize| -> Vec<[V3; 3]> {
                let one = |_| {
                    let at = numbers.point(20.0);
                    [0; 3].map(|_| {
                        let p = numbers.point(3.0);
                        [0, 1, 2].map(|i| at[i] + p[i])
                    })
                };
                (0..n).map(one).collect()
            };
            let (a, b) = (some(60), some(50));
            let place = mul(
                &translate(18.0 + f64::from(round) * 0.3, 0.0, 1.0),
                &mul(&rotate_z(f64::from(round) * 9.0), &rotate_x(31.0)),
            );
            let mut all = Vec::new();
            for (i, ta) in a.iter().enumerate() {
                for (k, tb) in b.iter().enumerate() {
                    let (p, q) = between(ta, &tb.map(|p| apply(&place, p)));
                    let d = sub(p, q);
                    all.push((dot(d, d).sqrt(), i, k));
                }
            }
            let least = all.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
            let (a, b) = (Soup::new(a), Soup::new(b));
            let found = nearest(&a, &IDENTITY, &b, &place).unwrap();
            assert!((found.distance - least).abs() <= SLACK, "{found:?} {least}");
            let limit = least + 1.5;
            let mut near = Vec::new();
            let _: ControlFlow<()> = pairs_within(&a, &IDENTITY, &b, &place, limit, |p| {
                near.push((p.triangle_a, p.triangle_b));
                ControlFlow::Continue(())
            });
            near.sort_unstable();
            let within = all.iter().filter(|p| p.0 <= limit);
            assert_eq!(near, within.map(|p| (p.1, p.2)).collect::<Vec<_>>());
        }
    }

    /// No point of either triangle, taken from a grid over both, is nearer than what is found.
    #[test]
    fn two_triangles_have_no_nearer_points_than_those_found() {
        let mut numbers = Numbers(3);
        let grid = |t: &[V3; 3]| -> Vec<V3> {
            let mut points = Vec::new();
            for i in 0..=20 {
                for k in 0..=20 - i {
                    let (u, v) = (f64::from(i) / 20.0, f64::from(k) / 20.0);
                    points.push(
                        [0, 1, 2].map(|c| t[0][c] * (1.0 - u - v) + t[1][c] * u + t[2][c] * v),
                    );
                }
            }
            points
        };
        for _ in 0..200 {
            let mut one = || [0; 3].map(|_| numbers.point(4.0));
            let (a, b) = (one(), one());
            let (p, q) = between(&a, &b);
            let d = sub(p, q);
            let found = dot(d, d).sqrt();
            let mut least = f64::INFINITY;
            for x in grid(&a) {
                for y in grid(&b) {
                    let d = sub(x, y);
                    least = least.min(dot(d, d).sqrt());
                }
            }
            assert!(found <= least + 1e-9, "{found} but {least}");
            assert!(least - found < 0.5, "{found} but {least}");
        }
    }

    #[test]
    fn a_search_ends_when_asked_and_an_empty_set_has_no_distance() {
        let cube = block([1.0; 3]);
        let mut seen = 0;
        let ended = pairs_within(&cube, &IDENTITY, &cube, &IDENTITY, 0.1, |_| {
            seen += 1;
            ControlFlow::Break("enough")
        });
        assert_eq!((ended, seen), (ControlFlow::Break("enough"), 1));
        let nothing = Soup::new([[[f64::NAN; 3]; 3]]);
        assert!(nothing.is_empty() && nothing.bounds().is_none());
        assert_eq!(nearest(&cube, &IDENTITY, &nothing, &IDENTITY), None);
    }

    #[test]
    fn a_point_has_a_nearest_place_and_a_ray_meets_only_boxes_on_its_way() {
        let cube = block([10.0; 3]);
        let found = cube.nearest_to([1.0, 9.0, 2.0], 5.0).unwrap();
        assert_eq!((found.distance, found.b), (4.0, [1.0, 5.0, 2.0]));
        assert_eq!(cube.nearest_to([1.0, 9.0, 2.0], 3.0), None);
        let stopped = nearest_within(&cube, &IDENTITY, &cube, &IDENTITY, 1.0, || true);
        assert_eq!(stopped, ControlFlow::Break(()));
        let mut met = Vec::new();
        let above = |b: &(V3, V3)| b.1[2] >= 5.0 && b.0[2] >= 5.0 || b.1[2] - b.0[2] > 9.0;
        let _: ControlFlow<()> = cube.search(above, |_, place| {
            met.push(place);
            ControlFlow::Continue(())
        });
        assert!(met.contains(&2) && met.contains(&3), "{met:?}");
    }

    /// Asked for a point, the tree says what the least distance over all triangles says, and what it
    /// says for a set that is this point.
    #[test]
    fn a_point_is_as_far_as_the_nearest_of_all_triangles() {
        let mut numbers = Numbers(5);
        for round in 0..200 {
            let triangles: Vec<[V3; 3]> = (0..70)
                .map(|k| {
                    let at = numbers.point(20.0);
                    let [p, q] = [0; 2].map(|_| numbers.point(4.0));
                    let last = match k % 7 {
                        // No area, and almost none.
                        0 => lerp(p, q, 0.3),
                        1 => lerp(p, q, 0.6).map(|v| v + 1e-7),
                        _ => numbers.point(4.0),
                    };
                    [p, q, last].map(|p| add(at, p))
                })
                .collect();
            let p = numbers.point(25.0);
            let to = |t: &[V3; 3]| distance(on_triangle(p, t), p);
            let least = triangles.iter().map(to).fold(f64::INFINITY, f64::min);
            let soup = Soup::new(triangles.iter().copied());
            let found = soup.nearest_to(p, f64::INFINITY).unwrap();
            assert!((found.distance - least).abs() < 1e-12, "{round}: {found:?}");
            assert!((to(&triangles[found.triangle_b]) - least).abs() < 1e-12);
            assert!((distance(found.b, p) - least).abs() < 1e-12);
            let point = Soup::new([[p; 3]]);
            let other = nearest(&soup, &IDENTITY, &point, &IDENTITY).unwrap();
            assert!((other.distance - least).abs() < 2.0 * SLACK, "{other:?}");
            assert_eq!(soup.nearest_to(p, least * 0.999), None);
            assert!(soup.is_within(p, least * 1.001) && !soup.is_within(p, least * 0.999));
        }
    }

    #[test]
    fn a_triangle_without_an_area_counts_as_its_edges() {
        let line = Soup::new([[[0.0; 3], [4.0, 0.0, 0.0], [2.0, 0.0, 0.0]]]);
        let point = Soup::new([[[3.0, 2.0, 0.0]; 3]]);
        let found = nearest(&line, &IDENTITY, &point, &IDENTITY).unwrap();
        assert_eq!((found.distance, found.a), (2.0, [3.0, 0.0, 0.0]));
    }

    /// PV-MEAS-1.1: turning rounds the corners, so that three on one line have a normal of noise.
    #[test]
    fn a_turned_triangle_without_an_area_still_counts_as_its_edges() {
        let mut numbers = Numbers(11);
        for round in 0..20_000 {
            let line = (numbers.point(20.0), numbers.point(20.0));
            // Corners as a model in single precision has them, all at one height.
            let corner = |t: f64| {
                let p = lerp(line.0, line.1, t);
                [line.0[0], p[1], line.0[2]].map(|v| f64::from(v as f32))
            };
            let flat = [corner(0.0), corner(1.0), corner(numbers.next())];
            let away = numbers.point(20.0);
            let point = [flat[0][0], away[1], away[2]];
            let turn = rotate_z([30.0, 45.0, 90.0, 131.0][round % 4]);
            let found = nearest(&Soup::new([flat]), &turn, &Soup::new([[point; 3]]), &turn);
            let edges = [(0, 1), (1, 2), (2, 0)].map(|(i, k)| {
                let (p, q) = between_segments((flat[i], flat[k]), (point, point));
                let way = sub(p, q);
                dot(way, way).sqrt()
            });
            let least = edges.into_iter().fold(f64::INFINITY, f64::min);
            let got = found.unwrap().distance;
            assert!((got - least).abs() < 1e-9, "{round}: {got} is not {least}");
        }
    }
}
