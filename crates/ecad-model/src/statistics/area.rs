//! Areas of drawn shapes in square millimetres, with everything that overlaps counted once.

use std::borrow::Cow;

use i_overlay::core::overlay::ShapeType;
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::overlay::FloatOverlay;
use i_overlay::i_float::adapter::FloatPointAdapter;

use super::boxes::{Boxes, around, bounds_of, is_near};

use crate::geometry::{Contour, Coord, PathSegment, Point, Polygon, Shape, arc_steps};

pub(super) use crate::plane2d::Xy;
use crate::plane2d::{along, crosses_right_of, dot, length, less};

/// Shapes, each a counter-clockwise outline and its clockwise holes. They may overlap.
#[derive(Debug, Clone, Default)]
pub(super) struct Region {
    shapes: Vec<Vec<Vec<Xy>>>,
    /// Whether no two shapes overlap or touch, so that [`Region::merged`] and [`Region::area`] have nothing to join. That
    /// takes seconds for a plane with many holes.
    is_merged: bool,
}

/// Twice the signed area of a ring.
fn doubled_area(ring: &[Xy]) -> f64 {
    // From the first corner, so that a board far from the origin keeps its digits.
    let Some(&[ox, oy]) = ring.first() else {
        return 0.0;
    };
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .map(|(a, b)| (a[0] - ox) * (b[1] - oy) - (b[0] - ox) * (a[1] - oy))
        .sum()
}

/// The chords of a turn of `degrees` around a circle of `radius` nanometres.
fn chords(radius: f64, degrees: f64, tolerance: f64) -> usize {
    // A chord cuts more from a small circle in proportion: at most 1/200 of the radius.
    arc_steps(radius, degrees, tolerance.min(radius / 200.0)).max(4)
}

/// A circle as a polygon with the area of the circle, not one that lies inside it.
fn disc(center: Point, radius: f64, tolerance: f64) -> Vec<Xy> {
    let n = chords(radius, 360.0, tolerance);
    let step = std::f64::consts::TAU / n as f64;
    let r = radius / 1e6 * (step / step.sin()).sqrt();
    let [x, y] = millimetres(center);
    (0..n)
        .map(|i| {
            let (sin, cos) = (step * i as f64).sin_cos();
            [x + r * cos, y + r * sin]
        })
        .collect()
}

/// The centre and radius of a contour that is one full circle.
fn full_circle(contour: &Contour) -> Option<(Point, f64)> {
    let mut turn = 0.0;
    let mut middle = None;
    for segment in &contour.segments {
        let PathSegment::Arc { center, sweep, .. } = *segment else {
            return None;
        };
        if *middle.get_or_insert(center) != center {
            return None;
        }
        turn += sweep;
    }
    let center = middle.filter(|_| (f64::abs(turn) - 360.0).abs() < 1e-6)?;
    Some((center, center.distance(contour.start)))
}

fn ring(contour: &Contour, tolerance: f64) -> Vec<Xy> {
    full_circle(contour).map_or_else(
        || {
            contour
                .flatten(tolerance)
                .into_iter()
                .map(millimetres)
                .collect()
        },
        |(center, radius)| disc(center, radius, tolerance),
    )
}

/// The path of a round pen from one point to the next. It is as wide as the pen and has the area of its round ends.
fn stadium(a: Point, b: Point, width: Coord, tolerance: f64) -> Vec<Xy> {
    let radius = width as f64 / 2.0;
    let n = chords(radius, 180.0, tolerance);
    let r = radius / 1e6;
    // The corners at the sides keep the width. Those between them lie a hair beyond the circle, so that the half polygon,
    // whose area is s r (2 x + (n - 2) x²) / 2 with x the radius of these and s the sine of a step, is half the circle.
    let (chords, turn) = (n as f64 - 2.0, std::f64::consts::PI);
    let beyond = ((1.0 + chords * turn / (turn / n as f64).sin()).sqrt() - 1.0) / chords;
    let along = ((b.y - a.y) as f64).atan2((b.x - a.x) as f64);
    let ends = [
        (millimetres(b), along - std::f64::consts::FRAC_PI_2),
        (millimetres(a), along + std::f64::consts::FRAC_PI_2),
    ];
    ends.into_iter()
        .flat_map(|([x, y], from)| {
            (0..=n).map(move |i| {
                let (sin, cos) = (from + turn * i as f64 / n as f64).sin_cos();
                let r = if i == 0 || i == n { r } else { r * beyond };
                [x + r * cos, y + r * sin]
            })
        })
        .collect()
}

/// `[min x, min y, max x, max y]` of a shape.
fn bounds(shape: &[Vec<Xy>]) -> [f64; 4] {
    bounds_of(shape.iter().flatten().copied())
}

/// The numbers of the shapes with these boxes that can meet one of the `others`. Shapes that are not merged can cross each
/// other, and the grid rounds where they do. So those that such a shape is connected with count too.
fn meeting(own: &[[f64; 4]], is_merged: bool, others: &[[f64; 4]], margin: f64) -> Vec<usize> {
    if own.len() < 2 {
        return (0..own.len()).collect();
    }
    let filed = Boxes::new(own.iter().copied().enumerate());
    let mut meets = vec![false; own.len()];
    let mut open = Vec::new();
    let mut find = |near: [f64; 4], open: &mut Vec<usize>| {
        filed.visit(near, margin, |i| {
            if !std::mem::replace(&mut meets[i], true) {
                open.push(i);
            }
        });
    };
    for &other in others {
        find(other, &mut open);
    }
    if !is_merged {
        while let Some(i) = open.pop() {
            find(own[i], &mut open);
        }
    }
    (0..own.len()).filter(|&i| meets[i]).collect()
}

impl Region {
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    fn one(ring: Vec<Xy>) -> Self {
        Self {
            shapes: vec![vec![ring]],
            is_merged: true,
        }
    }

    /// Some of the shapes of this one, which overlap no more than all of them.
    fn some(&self, shapes: Vec<Vec<Vec<Xy>>>) -> Self {
        Self {
            shapes,
            is_merged: self.is_merged,
        }
    }

    /// What one ring encloses by the non-zero rule, whichever way it turns or crosses itself.
    fn enclosed(ring: Vec<Xy>) -> Self {
        if ring.len() < 3 {
            return Self::default();
        }
        Self::one(ring).overlay(&Self::default(), OverlayRule::Subject)
    }

    pub fn contour(contour: &Contour, tolerance: f64) -> Self {
        Self::enclosed(ring(contour, tolerance))
    }

    pub fn circle(center: Point, diameter: Coord, tolerance: f64) -> Self {
        if diameter <= 0 {
            return Self::default();
        }
        Self::one(disc(center, diameter as f64 / 2.0, tolerance))
    }

    /// An outline, less every hole in it. Holes may overlap or leave the outline.
    pub fn area_of<'a>(rings: impl IntoIterator<Item = &'a Contour>, tolerance: f64) -> Self {
        let mut rings = rings.into_iter().map(|c| Self::contour(c, tolerance));
        let Some(outline) = rings.next() else {
            return Self::default();
        };
        let mut holes = Self::default();
        rings.for_each(|hole| holes.add(hole));
        outline.less(&holes)
    }

    pub fn polygon(polygon: &Polygon, tolerance: f64) -> Self {
        let rings = std::iter::once(&polygon.outline).chain(&polygon.holes);
        Self::area_of(rings, tolerance)
    }

    /// What a pen of `width` covers along the lines of a shape.
    pub fn stroke(shape: &Shape, width: Coord, tolerance: f64) -> Self {
        if width <= 0 {
            return Self::default();
        }
        if let Shape::Circle { center, radius } = *shape {
            let inner = Self::circle(center, radius.saturating_mul(2) - width, tolerance);
            let outer = Self::circle(center, radius.saturating_mul(2) + width, tolerance);
            return outer.less(&inner);
        }
        let mut out = Self::default();
        for line in shape.lines(tolerance) {
            let before = out.shapes.len();
            let moves = line.array_windows::<2>().filter(|[a, b]| a != b);
            for &[a, b] in moves {
                out.add(Self::one(stadium(a, b, width, tolerance)));
            }
            if out.shapes.len() == before
                && let Some(&dot) = line.first()
            {
                out.add(Self::circle(dot, width, tolerance));
            }
        }
        out
    }

    /// The inside of a closed shape. An open one has none.
    pub fn inside(shape: &Shape, tolerance: f64) -> Self {
        match shape {
            Shape::Line { .. }
            | Shape::Arc { .. }
            | Shape::Polyline { .. }
            | Shape::Bezier { .. } => Self::default(),
            Shape::Circle { center, radius } => {
                Self::circle(*center, radius.saturating_mul(2), tolerance)
            }
            Shape::Polygon(polygon) => Self::polygon(polygon, tolerance),
            Shape::Ellipse { .. } | Shape::Rect { .. } => {
                let mut lines = shape.lines(tolerance).into_iter();
                lines.next().map_or_else(Self::default, |line| {
                    Self::enclosed(line.into_iter().map(millimetres).collect())
                })
            }
        }
    }

    pub fn add(&mut self, mut other: Self) {
        self.is_merged = match (self.is_empty(), other.is_empty()) {
            (true, _) => other.is_merged,
            (false, true) => self.is_merged,
            (false, false) => false,
        };
        self.shapes.append(&mut other.shapes);
    }

    /// The shapes of this region without those of `other`, or what both have in common. What lies far from all of the
    /// other region is left out of the work where it does not count: of the holes near a long net few touch it.
    fn overlay(&self, other: &Self, rule: OverlayRule) -> Self {
        let [ours, theirs] = [self, other].map(|r| -> Vec<[f64; 4]> { r.boxes().collect() });
        let [left, bottom, right, top] = around(ours.iter().chain(&theirs));
        // The grid is that of all shapes, so that leaving some out changes no digit.
        let corners = [[left, bottom], [right, top]];
        let corners = corners.iter().filter(|_| left <= right);
        let grid = FloatPointAdapter::with_iter_conservative(corners);
        // Far above a step of the grid.
        let margin = (right - left).max(top - bottom) * 1e-7;
        let clip = meeting(&theirs, other.is_merged, &ours, margin);
        let subject = if rule == OverlayRule::Intersect {
            meeting(&ours, self.is_merged, &theirs, margin)
        } else {
            (0..ours.len()).collect()
        };
        let parts = [
            (self, subject, ShapeType::Subject),
            (other, clip, ShapeType::Clip),
        ];
        let rings = || {
            let shapes = parts
                .iter()
                .flat_map(|(of, those, kind)| those.iter().map(move |&i| (&of.shapes[i], *kind)));
            shapes.flat_map(|(shape, kind)| shape.iter().map(move |ring| (ring, kind)))
        };
        let count = rings().map(|(ring, _)| ring.len()).sum();
        let overlay = FloatOverlay::<Xy>::with_adapter(grid, count);
        let filled = rings().fold(overlay, |o, (ring, kind)| o.unsafe_add_contour(ring, kind));
        Self {
            shapes: { filled }.overlay(rule, FillRule::NonZero),
            is_merged: true,
        }
    }

    #[must_use]
    pub fn less(self, other: &Self) -> Self {
        if self.is_empty() || other.is_empty() {
            return self;
        }
        self.overlay(other, OverlayRule::Difference)
    }

    #[must_use]
    pub fn within(&self, other: &Self) -> Self {
        self.overlay(other, OverlayRule::Intersect)
    }

    /// Takes `other` away. Shapes that no part of it comes near stay as they are, which keeps artwork with many
    /// clear objects quick.
    pub fn erase(&mut self, other: &Self) {
        let filed = Boxes::new(other.boxes().enumerate());
        let whole = std::mem::take(self);
        let is_merged = whole.is_merged;
        let (shapes, far) = whole
            .shapes
            .into_iter()
            .partition(|shape: &Vec<_>| filed.any(bounds(shape), 0.0, |_| true));
        *self = Self {
            shapes: far,
            is_merged,
        };
        self.add(Self { shapes, is_merged }.less(other));
    }

    /// The area, with overlapping shapes counted once.
    pub fn area(&self) -> f64 {
        if !self.is_merged {
            return self.as_merged().area();
        }
        // An empty sum of floats is -0.
        self.rings().fold(0.0, |sum, r| sum + doubled_area(r)) / 2.0
    }
}

/// The place of a corner on the board.
pub(super) fn point([x, y]: Xy) -> Point {
    Point::from_mm(x, y)
}

/// A place on the board in the millimetres of a [`Region`].
pub(super) fn millimetres(p: Point) -> Xy {
    [p.x as f64 / 1e6, p.y as f64 / 1e6]
}

impl Region {
    /// The same area without shapes that overlap or touch: each is one connected piece with its holes.
    #[must_use]
    pub fn merged(self) -> Self {
        if self.is_merged {
            return self;
        }
        self.overlay(&Self::default(), OverlayRule::Subject)
    }

    /// The same as [`merged`](Self::merged) without a copy where nothing has to be joined.
    pub fn as_merged(&self) -> Cow<'_, Self> {
        if self.is_merged {
            Cow::Borrowed(self)
        } else {
            Cow::Owned(self.overlay(&Self::default(), OverlayRule::Subject))
        }
    }

    /// Every connected piece of a [merged](Region::merged) region.
    pub fn pieces(&self) -> impl Iterator<Item = Self> + '_ {
        let shapes = self.shapes.iter();
        shapes.map(|shape| self.some(vec![shape.clone()]))
    }

    /// The area cut into tiles of at most `most` edges, so that a question on one place asks only what is near it. A tile
    /// of a micrometre is not cut further.
    pub fn tiles(self, most: usize) -> Vec<Self> {
        let mut out = Vec::new();
        let mut open = vec![self];
        while let Some(area) = open.pop() {
            let [left, low, right, high] = area.bounds();
            let is_flat = right - left > high - low;
            if area.edges().count() <= most || (right - left).max(high - low) <= 1e-3 {
                out.push(area);
                continue;
            }
            let halves = if is_flat {
                let middle = f64::midpoint(left, right);
                [[left, low, middle, high], [middle, low, right, high]]
            } else {
                let middle = f64::midpoint(low, high);
                [[left, low, right, middle], [left, middle, right, high]]
            };
            let halves = halves.map(|[a, b, c, d]| {
                let half = Self::one(vec![[a, b], [c, b], [c, d], [a, d]]);
                area.within(&half)
            });
            open.extend(halves.into_iter().filter(|h| !h.is_empty()));
        }
        out
    }

    /// The holes of the shapes, each as an area of its own.
    pub fn cavities(&self) -> Vec<Self> {
        let holes = self.shapes.iter().flat_map(|shape| shape.iter().skip(1));
        holes
            .map(|ring| Self::one(ring.iter().rev().copied().collect()))
            .collect()
    }

    /// The outlines, each shape's own first, then its holes, in millimetres. An outline turns counter-clockwise and a
    /// hole clockwise, so the area is on the left of every edge.
    pub fn rings(&self) -> impl Iterator<Item = &[Xy]> {
        self.shapes.iter().flatten().map(Vec::as_slice)
    }

    /// The areas inside the outer outlines, or those of the holes in them.
    #[must_use]
    pub fn enclosing(&self, holes: bool) -> Self {
        let rings = self.rings().filter(|r| (doubled_area(r) < 0.0) == holes);
        Self {
            shapes: rings.map(|r| vec![r.to_vec()]).collect(),
            is_merged: false,
        }
    }

    /// The same area with those holes filled that `is_filled` picks by their boundary.
    #[must_use]
    pub fn filled(&self, mut is_filled: impl FnMut(&[Xy]) -> bool) -> Self {
        let shapes = self.shapes.iter().map(|shape| {
            let holes = shape.iter().skip(1).filter(|hole| !is_filled(hole));
            shape.iter().take(1).chain(holes).cloned().collect()
        });
        // A shape can lie in a hole of another one.
        Self {
            shapes: shapes.collect(),
            is_merged: false,
        }
    }

    /// Up to `most` places just inside the boundary, spread evenly over its edges.
    pub fn places_inside(&self, most: usize) -> Vec<Xy> {
        /// Far enough from the edge to be clear of rounding, millimetres.
        const INSIDE: f64 = 2e-3;
        let count = self.rings().map(<[Xy]>::len).sum::<usize>();
        let every = count.div_ceil(most.max(1)).max(1);
        let edges = self.edges().step_by(every);
        edges
            .filter_map(|[a, b]| {
                let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
                let long = dx.hypot(dy);
                let inward = INSIDE / long;
                (long > 0.0).then(|| {
                    [
                        f64::midpoint(a[0], b[0]) - dy * inward,
                        f64::midpoint(a[1], b[1]) + dx * inward,
                    ]
                })
            })
            .collect()
    }

    /// The edges of all rings. The area is on the left of each.
    pub fn edges(&self) -> impl Iterator<Item = [Xy; 2]> + '_ {
        self.rings()
            .flat_map(|r| r.iter().copied().zip(r.iter().copied().cycle().skip(1)))
            .map(|(a, b)| [a, b])
    }

    /// The length of the boundary of a [merged](Region::merged) region, millimetres.
    pub fn perimeter(&self) -> f64 {
        let lengths = self.edges().map(|[a, b]| (b[0] - a[0]).hypot(b[1] - a[1]));
        // An empty sum of floats is -0.
        lengths.fold(0.0, |sum, length| sum + length)
    }

    /// Whether nothing of a [merged](Region::merged) region is wider than what rounding leaves where two areas should
    /// only touch: a hair of up to 4 nm.
    pub fn is_rounding(&self) -> bool {
        // A hair has half its width times its boundary as its area.
        self.area() <= 2e-6 * self.perimeter()
    }

    /// The same area with every edge moved outwards by `step` millimetres. It is for steps far below the details of the
    /// area: what runs into itself by that is not looked after.
    #[must_use]
    pub fn grown(&self, step: f64) -> Self {
        /// The longest way of a corner, in times of the way of its edges. Only a tip of less than 6 degrees needs more.
        const TIP: f64 = 20.0;
        let moved = |ring: &Vec<Xy>| {
            let mut ring = ring.clone();
            ring.dedup();
            let count = ring.len();
            let to_right = |a: Xy, b: Xy| {
                let d = less(b, a);
                let long = length(d);
                if long > 0.0 {
                    [d[1] / long, -d[0] / long]
                } else {
                    [0.0; 2]
                }
            };
            let corner = |i: usize| {
                let [before, at, after] = [i + count - 1, i, i + 1].map(|i| ring[i % count]);
                let [a, b] = [to_right(before, at), to_right(at, after)];
                let middle = [a[0] + b[0], a[1] + b[1]];
                let far = (1.0 + dot(a, b)).max(2.0 / (TIP * TIP));
                along(at, middle, step / far)
            };
            (0..count).map(corner).collect()
        };
        let shapes = self.shapes.iter();
        Self {
            shapes: shapes.map(|s| s.iter().map(moved).collect()).collect(),
            is_merged: false,
        }
    }

    /// The box of each shape, as [`bounds`](Self::bounds).
    pub fn boxes(&self) -> impl Iterator<Item = [f64; 4]> + '_ {
        self.shapes.iter().map(|shape| bounds(shape))
    }

    /// Whether a shape has a hole in it.
    pub fn has_cavities(&self) -> bool {
        self.shapes.iter().any(|shape| shape.len() > 1)
    }

    /// `[min x, min y, max x, max y]`, millimetres. The minimum is above the maximum for an empty region.
    pub fn bounds(&self) -> [f64; 4] {
        bounds_of(self.rings().flatten().copied())
    }

    /// The shapes whose box comes within `margin` millimetres of `box_`, for work on a part of a large region.
    #[must_use]
    pub fn near(&self, box_: [f64; 4], margin: f64) -> Self {
        let shapes = self.shapes.iter();
        let near = shapes.filter(|shape| is_near(bounds(shape), box_, margin));
        self.some(near.cloned().collect())
    }

    /// Whether a place in millimetres is inside a [merged](Region::merged) region.
    pub fn contains(&self, p: Xy) -> bool {
        let edges = self.edges();
        edges.fold(false, |inside, edge| inside ^ crosses_right_of(edge, p))
    }

    /// The middles of the parts into which the edges cut a way between two places. Each part is inside or outside as a
    /// whole. Parts that are only rounding are left out.
    pub fn along_way(&self, [from, to]: [Xy; 2]) -> Vec<Xy> {
        /// A part of a way where an edge lies on its end, millimetres.
        const ROUNDING: f64 = 5e-6;
        let d = [to[0] - from[0], to[1] - from[1]];
        let long = d[0].hypot(d[1]);
        // How far along the way and how far beside it a place is.
        let seen = |p: Xy| {
            let v = [p[0] - from[0], p[1] - from[1]];
            let [along, beside] = [v[0] * d[0] + v[1] * d[1], d[0] * v[1] - d[1] * v[0]];
            [along / long, beside / long]
        };
        let crossing = |[a, b]: [Xy; 2]| {
            let [a, b] = [seen(a), seen(b)];
            let is_crossed = (a[1] > 0.0) != (b[1] > 0.0);
            let at = a[0] - a[1] * (b[0] - a[0]) / (b[1] - a[1]);
            (is_crossed && (0.0..=long).contains(&at)).then_some(at)
        };
        let mut cuts: Vec<f64> = self.edges().filter_map(crossing).collect();
        cuts.extend([0.0, long]);
        cuts.sort_by(f64::total_cmp);
        let parts = cuts.array_windows::<2>().filter(|[a, b]| b - a > ROUNDING);
        let middle = |&[a, b]: &[f64; 2]| {
            let t = f64::midpoint(a, b) / long;
            [from[0] + d[0] * t, from[1] + d[1] * t]
        };
        parts.map(middle).collect()
    }

    /// The centre of area of a [merged](Region::merged) region, millimetres. `None` without an area.
    pub fn centroid(&self) -> Option<Xy> {
        let &[ox, oy] = self.rings().next()?.first()?;
        let sums = self.edges().fold([0.0; 3], |[area, mx, my], [a, b]| {
            let ([ax, ay], [bx, by]) = ([a[0] - ox, a[1] - oy], [b[0] - ox, b[1] - oy]);
            let cross = ax * by - bx * ay;
            [area + cross, mx + (ax + bx) * cross, my + (ay + by) * cross]
        });
        let [doubled, mx, my] = sums;
        (doubled > 0.0).then(|| [ox + mx / (3.0 * doubled), oy + my / (3.0 * doubled)])
    }
}

/// The area of a region and its first and second moments about a place, in powers of a millimetre.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Moments {
    pub area: f64,
    /// The integrals of x and y.
    pub first: Xy,
    /// The integrals of x², y² and xy.
    pub second: [f64; 3],
}

impl Moments {
    /// These with `factor` times the `other` ones, which have the same place.
    #[must_use]
    pub fn plus(self, other: Self, factor: f64) -> Self {
        let sum = |a: f64, b: f64| b.mul_add(factor, a);
        Self {
            area: sum(self.area, other.area),
            first: [0, 1].map(|k| sum(self.first[k], other.first[k])),
            second: [0, 1, 2].map(|k| sum(self.second[k], other.second[k])),
        }
    }
}

impl Region {
    /// The moments of a [merged](Region::merged) region about `place`. They are exact for its polygons.
    pub fn moments(&self, place: Xy) -> Moments {
        let mut sum = Moments::default();
        for [a, b] in self.edges() {
            let ([ax, ay], [bx, by]) = (
                [a[0] - place[0], a[1] - place[1]],
                [b[0] - place[0], b[1] - place[1]],
            );
            let cross = ax * by - bx * ay;
            let triangle = Moments {
                area: 0.5,
                first: [(ax + bx) / 6.0, (ay + by) / 6.0],
                second: [
                    (ax * ax + ax * bx + bx * bx) / 12.0,
                    (ay * ay + ay * by + by * by) / 12.0,
                    (ax * by + 2.0 * (ax * ay + bx * by) + bx * ay) / 24.0,
                ],
            };
            sum = sum.plus(triangle, cross);
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-STAT-10.1: a filled shape and its holes add up, and both turn as areas do.
    #[test]
    fn shapes_come_apart_into_what_they_enclose_and_their_holes() {
        let rect = |x: f64, w: f64| {
            let corners = [Point::from_mm(x, x), Point::from_mm(x + w, x + w)];
            Region::contour(&Contour::rect(corners[0], corners[1]), 1000.0)
        };
        let mut plate = rect(0.0, 10.0).less(&rect(2.0, 5.0));
        plate.add(rect(3.0, 1.0));
        let plate = plate.merged();
        let holes = plate.cavities();
        assert_eq!(holes.len(), 1);
        assert!((holes[0].area() - 25.0).abs() < 1e-6);
        assert_eq!(plate.filled(|_| true).rings().count(), 2);
        assert!((plate.filled(|_| true).area() - 100.0).abs() < 1e-6);
        assert!((plate.area() - 76.0).abs() < 1e-6);
    }

    /// PV-STAT-1.2: a boolean looks at the shapes that can meet the other side, and leaves the rest as they are.
    #[test]
    fn shapes_that_meet_nothing_stay_out_of_a_boolean() {
        let boxes = [0.0, 1.0, 2.5, 8.0].map(|x| [x, 0.0, x + 1.0, 1.0]);
        let other = [[0.0, 0.0, 0.5, 1.0]];
        assert_eq!(meeting(&boxes, true, &other, 0.0), [0]);
        // The first two of these touch, so without a union the second can change what the first gives.
        assert_eq!(meeting(&boxes, false, &other, 0.0), [0, 1]);

        let square = |x: f64| {
            let corners = [Point::from_mm(x, 0.0), Point::from_mm(x + 1.0, 1.0)];
            Region::contour(&Contour::rect(corners[0], corners[1]), 1000.0)
        };
        let mut row = square(0.0);
        row.add(square(5.0));
        let row = row.merged();
        let half = square(0.5);
        assert!((row.within(&half).area() - 0.5).abs() < 1e-6);
        let rest = row.less(&half);
        assert_eq!(rest.pieces().count(), 2);
        assert!((rest.area() - 1.5).abs() < 1e-6);
    }
}
