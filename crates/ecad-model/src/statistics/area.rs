//! Areas of drawn shapes in square millimetres, with everything that overlaps counted once.

use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::geometry::{Contour, Coord, PathSegment, Point, Polygon, Shape, arc_steps};

/// A point in millimetres.
pub(super) type Xy = [f64; 2];

/// Shapes, each a counter-clockwise outline and its clockwise holes. They may overlap.
#[derive(Debug, Clone, Default)]
pub(super) struct Region {
    shapes: Vec<Vec<Vec<Xy>>>,
    /// Whether no two shapes overlap or touch, so that [`Region::merged`] and [`Region::area`] have nothing to join. That
    /// takes seconds for a plane with many holes.
    is_merged: bool,
}

fn xy(p: Point) -> Xy {
    [p.x as f64 / 1e6, p.y as f64 / 1e6]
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
    let [x, y] = xy(center);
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
        || contour.flatten(tolerance).into_iter().map(xy).collect(),
        |(center, radius)| disc(center, radius, tolerance),
    )
}

/// The path of a round pen from one point to the next.
fn stadium(a: Point, b: Point, width: Coord, tolerance: f64) -> Vec<Xy> {
    let radius = width as f64 / 2.0;
    let n = chords(radius, 180.0, tolerance);
    let r = radius / 1e6;
    let along = ((b.y - a.y) as f64).atan2((b.x - a.x) as f64);
    let ends = [
        (xy(b), along - std::f64::consts::FRAC_PI_2),
        (xy(a), along + std::f64::consts::FRAC_PI_2),
    ];
    ends.into_iter()
        .flat_map(|([x, y], from)| {
            (0..=n).map(move |i| {
                let (sin, cos) = (from + std::f64::consts::PI * i as f64 / n as f64).sin_cos();
                [x + r * cos, y + r * sin]
            })
        })
        .collect()
}

/// `[min x, min y, max x, max y]` of some shapes.
fn bounds<'a>(rings: impl IntoIterator<Item = &'a Vec<Xy>>) -> [f64; 4] {
    let none = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    rings.into_iter().flatten().fold(none, |b, &[x, y]| {
        [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)]
    })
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
        let none: Vec<Vec<Vec<Xy>>> = Vec::new();
        Self {
            shapes: vec![vec![ring]].overlay(&none, OverlayRule::Subject, FillRule::NonZero),
            is_merged: true,
        }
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
                    Self::enclosed(line.into_iter().map(xy).collect())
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

    fn overlay(&self, other: &Self, rule: OverlayRule) -> Self {
        Self {
            shapes: self.shapes.overlay(&other.shapes, rule, FillRule::NonZero),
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
        let b = bounds(other.shapes.iter().flatten());
        let whole = std::mem::take(self);
        let is_near = |shape: &Vec<Vec<Xy>>| {
            let a = bounds(shape);
            a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
        };
        let is_merged = whole.is_merged;
        let (shapes, far) = whole.shapes.into_iter().partition(is_near);
        *self = Self {
            shapes: far,
            is_merged,
        };
        self.add(Self { shapes, is_merged }.less(other));
    }

    /// The area, with overlapping shapes counted once.
    pub fn area(&self) -> f64 {
        if !self.is_merged {
            return self.merged().area();
        }
        // An empty sum of floats is -0.
        self.rings().fold(0.0, |sum, r| sum + doubled_area(r)) / 2.0
    }
}

/// The place of a corner on the board.
pub(super) fn point([x, y]: Xy) -> Point {
    Point::from_mm(x, y)
}

impl Region {
    /// The same area without shapes that overlap or touch: each is one connected piece with its holes.
    #[must_use]
    pub fn merged(&self) -> Self {
        if self.is_merged {
            return self.clone();
        }
        self.overlay(&Self::default(), OverlayRule::Subject)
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
        self.edges()
            .map(|[a, b]| (b[0] - a[0]).hypot(b[1] - a[1]))
            .sum()
    }

    /// `[min x, min y, max x, max y]`, millimetres. The minimum is above the maximum for an empty region.
    pub fn bounds(&self) -> [f64; 4] {
        bounds(self.shapes.iter().flatten())
    }

    /// The shapes whose box comes within `margin` millimetres of `box_`, for work on a part of a large region.
    #[must_use]
    pub fn near(&self, box_: [f64; 4], margin: f64) -> Self {
        let is_near = |shape: &&Vec<Vec<Xy>>| {
            let a = bounds(shape.iter());
            a[0] <= box_[2] + margin
                && box_[0] - margin <= a[2]
                && a[1] <= box_[3] + margin
                && box_[1] - margin <= a[3]
        };
        self.some(self.shapes.iter().filter(is_near).cloned().collect())
    }

    /// Whether a place in millimetres is inside a [merged](Region::merged) region.
    pub fn contains(&self, [x, y]: Xy) -> bool {
        self.edges().fold(false, |inside, [a, b]| {
            let crosses = (a[1] > y) != (b[1] > y);
            inside ^ (crosses && x < a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]))
        })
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
}
