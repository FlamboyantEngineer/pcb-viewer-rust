//! Areas of drawn shapes in square millimetres, with everything that overlaps counted once.

use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::geometry::{Contour, Coord, PathSegment, Point, Polygon, Shape, arc_steps};

/// A point in millimetres.
type Xy = [f64; 2];

/// Shapes, each a counter-clockwise outline and its clockwise holes. They may overlap.
#[derive(Debug, Clone, Default)]
pub(super) struct Region(Vec<Vec<Vec<Xy>>>);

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
        self.0.is_empty()
    }

    /// What one ring encloses by the non-zero rule, whichever way it turns or crosses itself.
    fn enclosed(ring: Vec<Xy>) -> Self {
        if ring.len() < 3 {
            return Self::default();
        }
        let none: Vec<Vec<Vec<Xy>>> = Vec::new();
        Self(vec![vec![ring]].overlay(&none, OverlayRule::Subject, FillRule::NonZero))
    }

    pub fn contour(contour: &Contour, tolerance: f64) -> Self {
        Self::enclosed(ring(contour, tolerance))
    }

    pub fn circle(center: Point, diameter: Coord, tolerance: f64) -> Self {
        if diameter <= 0 {
            return Self::default();
        }
        Self(vec![vec![disc(center, diameter as f64 / 2.0, tolerance)]])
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
            let before = out.0.len();
            let moves = line.array_windows::<2>().filter(|[a, b]| a != b);
            out.0
                .extend(moves.map(|&[a, b]| vec![stadium(a, b, width, tolerance)]));
            if out.0.len() == before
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
        self.0.append(&mut other.0);
    }

    fn overlay(&self, other: &Self, rule: OverlayRule) -> Self {
        Self(self.0.overlay(&other.0, rule, FillRule::NonZero))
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
        let b = bounds(other.0.iter().flatten());
        let (near, far) = std::mem::take(&mut self.0).into_iter().partition(|shape| {
            let a = bounds(shape);
            a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
        });
        self.0 = far;
        self.add(Self(near).less(other));
    }

    /// The area, with overlapping shapes counted once.
    pub fn area(&self) -> f64 {
        let merged = self.overlay(&Self::default(), OverlayRule::Subject);
        let rings = merged.0.iter().flatten();
        // An empty sum of floats is -0.
        rings.fold(0.0, |sum, r| sum + doubled_area(r)) / 2.0
    }
}
