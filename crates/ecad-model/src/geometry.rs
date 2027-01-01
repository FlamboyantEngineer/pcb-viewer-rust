//! Units, points, angles and the shapes shared by boards and schematics.
//!
//! Every length is an integer number of nanometres ([`Coord`]). Both source formats map onto it
//! exactly: KiCad stores nanometres internally and one Altium unit (1/10 000 mil) is 2.54 nm.
//!
//! The frame is Y-up: positive `y` points north on the board or sheet, as in Gerber and Altium.
//! Readers of Y-down formats (KiCad) negate `y` on import. Angles are degrees, counter-clockwise.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::outline::{arc_points, bezier_steps, ellipse_contour, flatten_bezier};

/// A length in nanometres.
pub type Coord = i64;

/// Nanometres per millimetre.
pub const NM_PER_MM: f64 = 1_000_000.0;
/// Nanometres per mil (1/1000 inch).
pub const NM_PER_MIL: f64 = 25_400.0;

/// Converts millimetres to nanometres, rounding to the nearest nanometre.
pub fn mm(value: f64) -> Coord {
    (value * NM_PER_MM).round() as Coord
}

/// Converts mils to nanometres, rounding to the nearest nanometre.
pub fn mil(value: f64) -> Coord {
    (value * NM_PER_MIL).round() as Coord
}

/// Converts nanometres to millimetres.
pub fn to_mm(value: Coord) -> f64 {
    value as f64 / NM_PER_MM
}

/// Converts nanometres to mils.
pub fn to_mil(value: Coord) -> f64 {
    value as f64 / NM_PER_MIL
}

/// A 2D point or vector in nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Point {
    /// East coordinate.
    pub x: Coord,
    /// North coordinate.
    pub y: Coord,
}

impl Point {
    /// The origin.
    pub const ZERO: Point = Point { x: 0, y: 0 };

    /// Makes a point.
    pub const fn new(x: Coord, y: Coord) -> Self {
        Self { x, y }
    }

    /// Makes a point from millimetres.
    pub fn from_mm(x: f64, y: f64) -> Self {
        Self::new(mm(x), mm(y))
    }

    /// Makes a point from floating nanometres, rounding.
    pub fn from_f64(x: f64, y: f64) -> Self {
        Self::new(x.round() as Coord, y.round() as Coord)
    }

    /// Euclidean distance to `other`, in nanometres.
    pub fn distance(self, other: Point) -> f64 {
        (self.x.abs_diff(other.x) as f64).hypot(self.y.abs_diff(other.y) as f64)
    }

    /// Euclidean distance to the nearest point of the segment from `a` to `b`, in nanometres.
    pub fn distance_to_segment(self, a: Point, b: Point) -> f64 {
        let (dx, dy) = (span(a.x, b.x), span(a.y, b.y));
        let (px, py) = (span(a.x, self.x), span(a.y, self.y));
        let square = dx * dx + dy * dy;
        let t = if square > 0.0 {
            ((px * dx + py * dy) / square).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (px - t * dx).hypot(py - t * dy)
    }

    /// Rotates the point counter-clockwise by `degrees` around `center`. An angle that is not
    /// finite counts as 0.
    #[must_use]
    pub fn rotated(self, center: Point, degrees: f64) -> Point {
        if degrees == 0.0 || !degrees.is_finite() || self == center {
            return self;
        }
        // A quarter turn needs no rounding. Keep the translation wide until the final point
        // because even two representable points can be more than Coord::MAX apart.
        let turn = degrees % 360.0;
        if turn % 90.0 == 0.0 {
            let (x, y) = (i128::from(center.x), i128::from(center.y));
            let (dx, dy) = (i128::from(self.x) - x, i128::from(self.y) - y);
            let (rx, ry) = match turn {
                90.0 | -270.0 => (-dy, dx),
                180.0 | -180.0 => (-dx, -dy),
                270.0 | -90.0 => (dy, -dx),
                _ => return self,
            };
            let coord = |v: i128| v.clamp(i128::from(Coord::MIN), i128::from(Coord::MAX)) as Coord;
            return Point::new(coord(x + rx), coord(y + ry));
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let dx = span(center.x, self.x);
        let dy = span(center.y, self.y);
        Point::from_f64(
            center.x as f64 + dx * cos - dy * sin,
            center.y as f64 + dx * sin + dy * cos,
        )
    }

    /// The angle of the vector from `center` to this point, in degrees in `[0, 360)`.
    pub fn angle_from(self, center: Point) -> f64 {
        let a = span(center.y, self.y)
            .atan2(span(center.x, self.x))
            .to_degrees();
        normalize_degrees(a)
    }

    /// The point at `t` of the way from here to `to`: 0 is this point, 1 is `to`.
    #[must_use]
    pub fn lerp(self, to: Point, t: f64) -> Point {
        match t {
            0.0 => self,
            1.0 => to,
            _ => Point::from_f64(
                self.x as f64 + span(self.x, to.x) * t,
                self.y as f64 + span(self.y, to.y) * t,
            ),
        }
    }
}

// Point arithmetic stops at the ends of the `Coord` range instead of overflowing: a saved
// design can hold any number.
impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, other: Point) -> Point {
        Point::new(
            self.x.saturating_add(other.x),
            self.y.saturating_add(other.y),
        )
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, other: Point) -> Point {
        Point::new(
            self.x.saturating_sub(other.x),
            self.y.saturating_sub(other.y),
        )
    }
}

impl std::ops::Neg for Point {
    type Output = Point;
    fn neg(self) -> Point {
        Point::new(self.x.saturating_neg(), self.y.saturating_neg())
    }
}

/// The signed distance `to - from`, exact for every distance an `i64` can hold and close to it
/// for longer ones, so extreme coordinates cannot overflow.
pub(crate) fn span(from: Coord, to: Coord) -> f64 {
    match to.checked_sub(from) {
        Some(delta) => delta as f64,
        None => to as f64 - from as f64,
    }
}

/// An angle as the model's helpers use it: one that is not finite counts as 0.
pub fn finite_angle(degrees: f64) -> f64 {
    if degrees.is_finite() { degrees } else { 0.0 }
}

/// Whether an angle is a multiple of 90°, within 1e-9° on either side.
fn is_quarter_turn(degrees: f64) -> bool {
    let quarter = degrees.rem_euclid(90.0);
    quarter < 1e-9 || 90.0 - quarter < 1e-9
}

/// Wraps an angle into `[0, 360)`. An angle that is not finite counts as 0.
pub fn normalize_degrees(degrees: f64) -> f64 {
    let a = finite_angle(degrees).rem_euclid(360.0);
    if a >= 360.0 { 0.0 } else { a }
}

/// How far two directions are apart, in degrees from 0 to 180: 359 and 1 are 2 apart. An angle that is not finite makes
/// it 0.
pub fn degrees_apart(a: f64, b: f64) -> f64 {
    let turn = normalize_degrees(a - b);
    turn.min(360.0 - turn)
}

/// The point of a circle at an angle.
pub(crate) fn arc_point(center: Point, radius: Coord, degrees: f64) -> Point {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Point::from_f64(
        center.x as f64 + radius as f64 * cos,
        center.y as f64 + radius as f64 * sin,
    )
}

/// A 3D vector in nanometres, used for 3D model offsets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Point3 {
    /// East.
    pub x: Coord,
    /// North.
    pub y: Coord,
    /// Up, away from the top surface of the board.
    pub z: Coord,
}

/// A width and height in nanometres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Size {
    /// Extent along X.
    pub width: Coord,
    /// Extent along Y.
    pub height: Coord,
}

impl Size {
    /// Makes a size.
    pub const fn new(width: Coord, height: Coord) -> Self {
        Self { width, height }
    }
}

/// An axis-aligned bounding box. An empty box has `min > max`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct BBox {
    /// South-west corner.
    pub min: Point,
    /// North-east corner.
    pub max: Point,
}

impl Default for BBox {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Coordinates as a design tool shows them, in millimetres. The model has Y up; KiCad shows Y pointing down.
/// [`crate::Design::frame`] gives the one of a design.
///
/// ```
/// use ecad_model::Point;
/// use ecad_model::geometry::DesignFrame;
/// let kicad = DesignFrame { y_down: true };
/// assert_eq!(kicad.show(Point::from_mm(1.5, 2.0)), [1.5, -2.0]);
/// assert_eq!(kicad.point([1.5, -2.0]), Point::from_mm(1.5, 2.0));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DesignFrame {
    /// Whether Y points down.
    pub y_down: bool,
}

impl DesignFrame {
    /// The Y that the tool shows for a Y of the model, and the other way round. The unit does not matter.
    pub fn flip(self, y: f64) -> f64 {
        // Without a negative zero, which JSON would show.
        if self.y_down { 0.0 - y } else { y }
    }

    /// A point of the model as the tool shows it.
    pub fn show(self, p: Point) -> [f64; 2] {
        [to_mm(p.x), self.flip(to_mm(p.y))]
    }

    /// The point of the model that the tool shows at these coordinates.
    pub fn point(self, [x, y]: [f64; 2]) -> Point {
        Point::from_mm(x, self.flip(y))
    }

    /// The lower and the upper coordinates of a box as the tool shows it. `None` for an empty box.
    pub fn show_box(self, b: BBox) -> Option<[[f64; 2]; 2]> {
        let ([ax, ay], [bx, by]) = (self.show(b.min), self.show(b.max));
        (!b.is_empty()).then(|| [[ax.min(bx), ay.min(by)], [ax.max(bx), ay.max(by)]])
    }

    /// The box of the model between two corners as the tool shows them.
    pub fn box_of(self, corners: [[f64; 2]; 2]) -> BBox {
        corners.into_iter().map(|c| self.point(c)).collect()
    }
}

impl FromIterator<Point> for BBox {
    /// The box around some points: empty when there are none.
    fn from_iter<I: IntoIterator<Item = Point>>(points: I) -> Self {
        let mut b = BBox::EMPTY;
        points.into_iter().for_each(|p| b.include(p));
        b
    }
}

impl BBox {
    /// The box that contains nothing.
    pub const EMPTY: BBox = BBox {
        min: Point::new(Coord::MAX, Coord::MAX),
        max: Point::new(Coord::MIN, Coord::MIN),
    };

    /// Whether the box contains no point.
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y
    }

    /// Grows the box to include `p`.
    pub fn include(&mut self, p: Point) {
        self.min.x = self.min.x.min(p.x);
        self.min.y = self.min.y.min(p.y);
        self.max.x = self.max.x.max(p.x);
        self.max.y = self.max.y.max(p.y);
    }

    /// Grows the box to include a circle.
    pub fn include_circle(&mut self, center: Point, radius: Coord) {
        self.include(Point::new(
            center.x.saturating_sub(radius),
            center.y.saturating_sub(radius),
        ));
        self.include(Point::new(
            center.x.saturating_add(radius),
            center.y.saturating_add(radius),
        ));
    }

    /// Grows the box to include another box.
    pub fn union(&mut self, other: &BBox) {
        if !other.is_empty() {
            self.include(other.min);
            self.include(other.max);
        }
    }

    /// Whether `p` is in the box or on its edge.
    pub fn contains(&self, p: Point) -> bool {
        (self.min.x..=self.max.x).contains(&p.x) && (self.min.y..=self.max.y).contains(&p.y)
    }

    /// Whether all of `other` is in the box or on its edge. [`BBox::EMPTY`] is in every box.
    pub fn contains_box(&self, other: &BBox) -> bool {
        self.min.x <= other.min.x
            && self.min.y <= other.min.y
            && self.max.x >= other.max.x
            && self.max.y >= other.max.y
    }

    /// Whether the boxes overlap or touch.
    pub fn meets(&self, other: &BBox) -> bool {
        self.min.x.max(other.min.x) <= self.max.x.min(other.max.x)
            && self.min.y.max(other.min.y) <= self.max.y.min(other.max.y)
    }

    /// Width of the box, zero when empty.
    pub fn width(&self) -> Coord {
        if self.is_empty() {
            0
        } else {
            self.max.x.saturating_sub(self.min.x)
        }
    }

    /// Height of the box, zero when empty.
    pub fn height(&self) -> Coord {
        if self.is_empty() {
            0
        } else {
            self.max.y.saturating_sub(self.min.y)
        }
    }

    /// Center of the box; [`Point::ZERO`] for an empty box. Never overflows.
    pub fn center(&self) -> Point {
        if self.is_empty() {
            return Point::ZERO;
        }
        // Half the extent, rounded toward `min`, computed wide so huge boxes cannot overflow.
        let mid = |lo: Coord, hi: Coord| {
            (i128::from(lo) + (i128::from(hi) - i128::from(lo)) / 2) as Coord
        };
        Point::new(mid(self.min.x, self.max.x), mid(self.min.y, self.max.y))
    }
}

/// An RGBA color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Color {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha, 255 is opaque.
    pub a: u8,
}

impl Color {
    /// An opaque color.
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// A color with alpha.
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// The color as `#rrggbb`.
    pub fn hex(&self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// The color as `#rrggbb`, or as `#rrggbbaa` when it is not opaque. It reads back with [`str::parse`].
    pub fn hex_alpha(&self) -> String {
        let hex = self.hex();
        if self.a == 255 {
            hex
        } else {
            format!("{hex}{:02x}", self.a)
        }
    }

    /// Alpha as a fraction in `[0, 1]`.
    pub fn opacity(&self) -> f64 {
        f64::from(self.a) / 255.0
    }
}

/// The text that [`Color`] cannot be read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseColorError(String);

impl std::fmt::Display for ParseColorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} is no color such as #ff8000", self.0)
    }
}

impl std::error::Error for ParseColorError {}

impl std::str::FromStr for Color {
    type Err = ParseColorError;

    /// Reads `#rgb`, `#rrggbb` and `#rrggbbaa`, in any case.
    ///
    /// ```
    /// use ecad_model::geometry::Color;
    /// assert_eq!("#FF800080".parse(), Ok(Color::rgba(255, 128, 0, 128)));
    /// assert!("ff8000".parse::<Color>().is_err());
    /// ```
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let error = || ParseColorError(text.to_owned());
        let digits = text.strip_prefix('#').ok_or_else(error)?;
        let digits: Option<Vec<u8>> = digits
            .chars()
            .map(|c| u8::try_from(c.to_digit(16)?).ok())
            .collect();
        match digits.as_deref() {
            Some(&[r, g, b]) => Ok(Self::rgb(r * 17, g * 17, b * 17)),
            Some(&[r, s, g, h, b, c]) => Ok(Self::rgb(r * 16 + s, g * 16 + h, b * 16 + c)),
            Some(&[r, s, g, h, b, c, a, d]) => {
                Ok(Self::rgba(r * 16 + s, g * 16 + h, b * 16 + c, a * 16 + d))
            }
            _ => Err(error()),
        }
    }
}

/// One piece of a [`Contour`], drawn from the end of the previous piece.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum PathSegment {
    /// A straight line to `to`.
    Line {
        /// End point.
        to: Point,
    },
    /// A circular arc around `center` ending at `to`.
    Arc {
        /// Arc center.
        center: Point,
        /// End point.
        to: Point,
        /// Signed sweep in degrees; positive is counter-clockwise.
        #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
        sweep: f64,
    },
}

impl PathSegment {
    /// The end point of the segment.
    pub fn end(&self) -> Point {
        match *self {
            PathSegment::Line { to } | PathSegment::Arc { to, .. } => to,
        }
    }
}

/// A closed outline made of lines and arcs. The last segment returns to `start`.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Contour {
    /// First vertex.
    pub start: Point,
    /// Segments in drawing order.
    pub segments: Vec<PathSegment>,
}

impl Contour {
    /// The contour with every point mapped through `f`; `mirrored` says whether `f` flips
    /// handedness, which reverses arc sweeps.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(Point) -> Point, mirrored: bool) -> Contour {
        let mut out = self.clone();
        out.move_points(&f, mirrored);
        out
    }

    /// [`Contour::mapped`] in place.
    fn move_points(&mut self, f: &dyn Fn(Point) -> Point, mirrored: bool) {
        self.start = f(self.start);
        for segment in &mut self.segments {
            match segment {
                PathSegment::Line { to } => *to = f(*to),
                PathSegment::Arc { center, to, sweep } => {
                    *center = f(*center);
                    *to = f(*to);
                    if mirrored {
                        *sweep = -*sweep;
                    }
                }
            }
        }
    }

    /// Makes a contour from straight-line vertices.
    pub fn from_points(points: &[Point]) -> Self {
        let Some((&start, rest)) = points.split_first() else {
            return Self::default();
        };
        let mut segments: Vec<PathSegment> =
            rest.iter().map(|&to| PathSegment::Line { to }).collect();
        if rest.last().is_some_and(|&last| last != start) {
            segments.push(PathSegment::Line { to: start });
        }
        Self { start, segments }
    }

    /// Makes an axis-aligned rectangle contour.
    pub fn rect(min: Point, max: Point) -> Self {
        Self::from_points(&[min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)])
    }

    /// Makes a circle as two half arcs.
    pub fn circle(center: Point, radius: Coord) -> Self {
        let start = Point::new(center.x.saturating_add(radius), center.y);
        let mid = Point::new(center.x.saturating_sub(radius), center.y);
        Self {
            start,
            segments: vec![
                PathSegment::Arc {
                    center,
                    to: mid,
                    sweep: 180.0,
                },
                PathSegment::Arc {
                    center,
                    to: start,
                    sweep: 180.0,
                },
            ],
        }
    }

    /// Makes an axis-aligned rectangle with corners rounded to `radius`, clamped to half the
    /// shorter side.
    pub fn rounded_rect(min: Point, max: Point, radius: Coord) -> Self {
        let r = radius
            .min(max.x.saturating_sub(min.x) / 2)
            .min(max.y.saturating_sub(min.y) / 2)
            .max(0);
        if r == 0 {
            return Self::rect(min, max);
        }
        let arc = |cx: Coord, cy: Coord, to: Point| PathSegment::Arc {
            center: Point::new(cx, cy),
            to,
            sweep: 90.0,
        };
        Self {
            start: Point::new(min.x + r, min.y),
            segments: vec![
                PathSegment::Line {
                    to: Point::new(max.x - r, min.y),
                },
                arc(max.x - r, min.y + r, Point::new(max.x, min.y + r)),
                PathSegment::Line {
                    to: Point::new(max.x, max.y - r),
                },
                arc(max.x - r, max.y - r, Point::new(max.x - r, max.y)),
                PathSegment::Line {
                    to: Point::new(min.x + r, max.y),
                },
                arc(min.x + r, max.y - r, Point::new(min.x, max.y - r)),
                PathSegment::Line {
                    to: Point::new(min.x, min.y + r),
                },
                arc(min.x + r, min.y + r, Point::new(min.x + r, min.y)),
            ],
        }
    }

    /// Whether the contour has no segments.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Approximates the contour as vertices, with arcs split so that no chord strays more than
    /// `tolerance` nanometres from the true arc. The closing vertex is not repeated.
    pub fn flatten(&self, tolerance: f64) -> Vec<Point> {
        let mut out = vec![self.start];
        let mut cursor = self.start;
        for seg in &self.segments {
            match *seg {
                PathSegment::Line { to } => out.push(to),
                PathSegment::Arc { center, to, sweep } => {
                    let before = out.len();
                    flatten_arc_into(&mut out, center, cursor, sweep, tolerance);
                    // The last chord ends exactly at `to`; an arc with no chords (non-finite
                    // sweep) becomes a straight edge to it.
                    if out.len() > before
                        && let Some(last) = out.last_mut()
                    {
                        *last = to;
                    } else {
                        out.push(to);
                    }
                }
            }
            cursor = seg.end();
        }
        out.dedup();
        while out.len() > 1 && out.last() == Some(&self.start) {
            out.pop();
        }
        out
    }

    /// Bounding box of the contour, with the true extent of its arcs.
    /// [`BBox::EMPTY`] for a contour without segments.
    pub fn bbox(&self) -> BBox {
        let mut b = BBox::EMPTY;
        if self.is_empty() {
            return b;
        }
        b.include(self.start);
        let mut cursor = self.start;
        for seg in &self.segments {
            if let PathSegment::Arc { center, sweep, .. } = *seg {
                include_arc(&mut b, center, cursor, sweep);
            }
            cursor = seg.end();
            b.include(cursor);
        }
        b
    }

    /// Signed area in square nanometres (positive is counter-clockwise) of the flattened contour.
    pub fn signed_area(&self) -> f64 {
        signed_area(&self.flatten(1000.0))
    }

    /// The contour scaled about the origin by `sx` along X and `sy` along Y (factors, any
    /// sign). With `|sx| == |sy|` arcs stay arcs; otherwise every arc is flattened to lines
    /// within `tolerance` nanometres of the scaled arc (use [`crate::outline::DEFAULT_TOLERANCE`]
    /// as `f64` unless you need finer). When exactly one factor is negative the orientation
    /// reverses. Non-finite factors give an empty contour.
    #[must_use]
    pub fn scaled(&self, sx: f64, sy: f64, tolerance: f64) -> Contour {
        if !sx.is_finite() || !sy.is_finite() {
            return Contour::default();
        }
        let sp = move |p: Point| Point::from_f64(p.x as f64 * sx, p.y as f64 * sy);
        if uniform(sx, sy) {
            return self.mapped(sp, sx * sy < 0.0);
        }
        let pts: Vec<Point> = self
            .flatten(source_tolerance(tolerance, sx, sy))
            .into_iter()
            .map(sp)
            .collect();
        Contour::from_points(&pts)
    }

    /// The contour moved inward by `distance` nanometres on every side (a negative offset,
    /// as for a solder-mask or paste opening with a negative expansion). The contour is
    /// flattened within `tolerance` first, so the result has straight edges only; see
    /// [`inset_points`] for the rules. `None` when the shape collapses to nothing.
    pub fn inset(&self, distance: Coord, tolerance: f64) -> Option<Contour> {
        inset_points(&self.flatten(tolerance), distance).map(|p| Contour::from_points(&p))
    }

    /// Moves every point by `delta`.
    pub fn translate(&mut self, delta: Point) {
        self.move_points(&|p| p + delta, false);
    }
}

/// Whether two scale factors have the same magnitude (a similarity, possibly mirrored).
fn uniform(sx: f64, sy: f64) -> bool {
    (sx.abs() - sy.abs()).abs() <= 1e-12 * sx.abs().max(sy.abs())
}

/// A flattening tolerance in the unscaled frame that stays within `tolerance` after scaling.
fn source_tolerance(tolerance: f64, sx: f64, sy: f64) -> f64 {
    let k = sx.abs().max(sy.abs());
    if k > 1e-12 { tolerance / k } else { tolerance }
}

/// Moves the edges of a simple polygon inward by `distance` nanometres (a negative offset;
/// a negative `distance` moves them outward instead). Corners stay sharp (mitred): each new
/// vertex is where two neighbouring offset edges meet. Moving outward, a corner whose mitre
/// would reach more than `2 * |distance|` from the corner (a turn sharper than 120°) is
/// clipped there, so a sharp tip does not shoot out.
///
/// `points` is one closed loop in either orientation, the closing vertex not repeated (it is
/// dropped if present); repeated and collinear vertices are removed first. The result keeps the
/// input's orientation. An edge that shrinks to nothing on the way (a short side next to two
/// convex corners, as on a chamfer) is dropped and its neighbours meet directly; when that
/// makes two opposite walls neighbours (a thin tab moving inward, a narrow slot moving
/// outward), the tab or slot between them is gone and both walls are dropped.
///
/// Returns `None` when the polygon collapses: fewer than three vertices or no area remain
/// (`distance` at or beyond the inradius of a convex shape, a strip thinner than
/// `2 * distance`), and for an input with no area. The polygon must be simple; when an inset
/// would split a non-convex polygon into several pieces the result is not meaningful (it may
/// self-intersect), which this helper does not detect.
pub fn inset_points(points: &[Point], distance: Coord) -> Option<Vec<Point>> {
    type V = (f64, f64);
    let cross = |a: V, b: V| a.0 * b.1 - a.1 * b.0;
    let dot = |a: V, b: V| a.0 * b.0 + a.1 * b.1;
    let mut pts: Vec<Point> = points.to_vec();
    pts.dedup();
    while pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    // Drop collinear vertices (a straight run is one edge), always the first one in the loop.
    // A vertex needs another look only when a neighbour goes, so the queue holds just those.
    let mut ring = Ring::new(pts.len());
    let mut todo: BinaryHeap<Reverse<usize>> = (0..pts.len()).map(Reverse).collect();
    while let Some(Reverse(i)) = todo.pop() {
        if ring.len < 3 {
            return None;
        }
        if !ring.alive[i] {
            continue;
        }
        let (a, b, c) = (pts[ring.prev[i]], pts[i], pts[ring.next[i]]);
        let ab = (span(a.x, b.x), span(a.y, b.y));
        let bc = (span(b.x, c.x), span(b.y, c.y));
        if cross(ab, bc) == 0.0 {
            let (p, n) = ring.remove(i);
            todo.push(Reverse(p));
            todo.push(Reverse(n));
        }
    }
    let pts: Vec<Point> = ring.alive().map(|i| pts[i]).collect();
    if pts.len() < 3 {
        return None;
    }
    let area = signed_area(&pts);
    if area == 0.0 || !area.is_finite() {
        return None;
    }
    if distance == 0 {
        return Some(pts);
    }
    let d = distance as f64;
    let ccw = area > 0.0;
    // Offset lines: a point and a unit direction per edge.
    let n = pts.len();
    let lines: Vec<(V, V)> = (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let (dx, dy) = (span(a.x, b.x), span(a.y, b.y));
            let len = dx.hypot(dy);
            let u = (dx / len, dy / len);
            let inward = if ccw { (-u.1, u.0) } else { (u.1, -u.0) };
            ((a.x as f64 + inward.0 * d, a.y as f64 + inward.1 * d), u)
        })
        .collect();
    // Vertex `k` is where line `k` meets the line before it; `None` for two opposite walls.
    let vertex = |before: usize, k: usize| -> Option<V> {
        let (pa, ua) = lines[before];
        let (pb, ub) = lines[k];
        let den = cross(ua, ub);
        if den.abs() < 1e-12 {
            return (dot(ua, ub) >= 0.0).then_some(pb);
        }
        let t = cross((pb.0 - pa.0, pb.1 - pa.1), ub) / den;
        Some((pa.0 + ua.0 * t, pa.1 + ua.1 * t))
    };
    // Lines leave the ring one at a time: opposite walls first, then the shortest new edge
    // (the first of equals). Dropping a line moves one vertex and changes two edge lengths, so
    // only those are computed again; `version` marks the older lengths in the heap as stale.
    let mut ring = Ring::new(n);
    let mut verts: Vec<V> = vec![(0.0, 0.0); n];
    let mut version = vec![0u32; n];
    let mut todo: BinaryHeap<Reverse<usize>> = (0..n).map(Reverse).collect();
    let mut lengths: BinaryHeap<Reverse<(i64, usize, u32)>> = BinaryHeap::with_capacity(n);
    let mut moved: Vec<usize> = Vec::new();
    loop {
        while let Some(Reverse(k)) = todo.pop() {
            if !ring.alive[k] {
                continue;
            }
            let before = ring.prev[k];
            if let Some(v) = vertex(before, k) {
                verts[k] = v;
                moved.push(k);
                continue;
            }
            // Two opposite walls met: the tab or slot between them is gone (and the whole
            // shape, when it was a strip: fewer than three lines remain).
            ring.remove(before);
            let (_, next) = ring.remove(k);
            if ring.len < 3 {
                return None;
            }
            todo.push(Reverse(next));
        }
        for k in moved.drain(..) {
            if !ring.alive[k] {
                continue;
            }
            for edge in [ring.prev[k], k] {
                // Signed length of the new edge along its original direction.
                let (a, b) = (verts[edge], verts[ring.next[edge]]);
                let len = dot((b.0 - a.0, b.1 - a.1), lines[edge].1);
                version[edge] += 1;
                lengths.push(Reverse((total_order(len), edge, version[edge])));
            }
        }
        let worst = loop {
            let Reverse((len, k, v)) = lengths.pop()?;
            if ring.alive[k] && version[k] == v {
                break (len, k);
            }
        };
        if worst.0 > total_order(1e-6) {
            break;
        }
        let (_, next) = ring.remove(worst.1);
        if ring.len < 3 {
            return None;
        }
        todo.push(Reverse(next));
    }
    let (lines, verts): (Vec<(V, V)>, Vec<V>) = ring.alive().map(|k| (lines[k], verts[k])).unzip();
    let n = lines.len();
    let mut out: Vec<Point> = Vec::with_capacity(n);
    for k in 0..n {
        let v = verts[k];
        let (ua, ub) = (lines[(k + n - 1) % n].1, lines[k].1);
        let turn = cross(ua, ub);
        // cos and sin of half the turn angle.
        let cos_half = f64::midpoint(1.0, dot(ua, ub)).max(0.0).sqrt();
        let sin_half = f64::midpoint(1.0, -dot(ua, ub)).max(0.0).sqrt();
        let limit = 2.0 * d.abs();
        if d < 0.0 && turn != 0.0 && (turn > 0.0) == ccw && d.abs() > limit * cos_half {
            // Clip the mitre square to its bisector at `limit` from the corner.
            let mitre = d.abs() / cos_half;
            let near = |j: usize| {
                let (a, b) = (verts[j], verts[(j + 1) % n]);
                (b.0 - a.0).hypot(b.1 - a.1) / 2.0
            };
            let back = ((mitre - limit) / sin_half)
                .min(near((k + n - 1) % n))
                .min(near(k));
            out.push(Point::from_f64(v.0 - ua.0 * back, v.1 - ua.1 * back));
            out.push(Point::from_f64(v.0 + ub.0 * back, v.1 + ub.1 * back));
        } else {
            out.push(Point::from_f64(v.0, v.1));
        }
    }
    out.dedup();
    let a = signed_area(&out);
    (a.abs() >= 1.0 && (a > 0.0) == ccw).then_some(out)
}

/// A loop of numbered items that can leave it in constant time.
struct Ring {
    prev: Vec<usize>,
    next: Vec<usize>,
    alive: Vec<bool>,
    len: usize,
}

impl Ring {
    fn new(n: usize) -> Self {
        Ring {
            prev: (0..n).map(|i| (i + n - 1) % n).collect(),
            next: (0..n).map(|i| (i + 1) % n).collect(),
            alive: vec![true; n],
            len: n,
        }
    }

    /// Takes `i` out and returns its former neighbours.
    fn remove(&mut self, i: usize) -> (usize, usize) {
        let (p, n) = (self.prev[i], self.next[i]);
        self.next[p] = n;
        self.prev[n] = p;
        self.alive[i] = false;
        self.len -= 1;
        (p, n)
    }

    /// The items left, in their original order.
    fn alive(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.alive.len()).filter(|&i| self.alive[i])
    }
}

/// An integer that sorts as [`f64::total_cmp`] does.
fn total_order(v: f64) -> i64 {
    let bits = v.to_bits() as i64;
    bits ^ (((bits >> 63) as u64) >> 1) as i64
}

/// Signed area of a vertex loop, positive when counter-clockwise. It is the same wherever the loop lies.
pub fn signed_area(points: &[Point]) -> f64 {
    let Some(&origin) = points.first().filter(|_| points.len() >= 3) else {
        return 0.0;
    };
    // From the first point: the products of large coordinates do not fit a float to the last digit.
    let from = |v: Coord, origin: Coord| (i128::from(v) - i128::from(origin)) as f64;
    let local = |p: &Point| (from(p.x, origin.x), from(p.y, origin.y));
    let next = points.iter().cycle().skip(1);
    let sum: f64 = (points.iter().zip(next))
        .map(|(a, b)| {
            let ((ax, ay), (bx, by)) = (local(a), local(b));
            ax * by - bx * ay
        })
        .sum();
    sum / 2.0
}

/// Appends the vertices of an arc that starts at `from` (already in `out`) and sweeps `sweep`
/// degrees counter-clockwise around `center`. Appends nothing for a non-finite sweep. A sweep
/// beyond a full turn counts as one full turn: more covers nothing new.
pub fn flatten_arc_into(
    out: &mut Vec<Point>,
    center: Point,
    from: Point,
    sweep: f64,
    tolerance: f64,
) {
    if !sweep.is_finite() {
        return;
    }
    let sweep = sweep.clamp(-360.0, 360.0);
    let radius = from.distance(center);
    let steps = arc_steps(radius, sweep, tolerance);
    let start = span(center.y, from.y).atan2(span(center.x, from.x));
    let step = sweep.to_radians() / steps as f64;
    for i in 1..=steps {
        let a = start + step * i as f64;
        out.push(Point::from_f64(
            center.x as f64 + radius * a.cos(),
            center.y as f64 + radius * a.sin(),
        ));
    }
}

/// Grows `b` by the points of an arc from `from` around `center` where it runs furthest east,
/// north, west and south. The ends are the caller's; an arc with a non-finite sweep adds nothing.
fn include_arc(b: &mut BBox, center: Point, from: Point, sweep: f64) {
    if !sweep.is_finite() {
        return;
    }
    let radius = from.distance(center);
    let start = from.angle_from(center);
    let (cx, cy) = (center.x as f64, center.y as f64);
    for (angle, x, y) in [
        (0.0, radius, 0.0),
        (90.0, 0.0, radius),
        (180.0, -radius, 0.0),
        (270.0, 0.0, -radius),
    ] {
        let turn: f64 = if sweep > 0.0 {
            angle - start
        } else {
            start - angle
        };
        if turn.rem_euclid(360.0) <= sweep.abs() {
            b.include(Point::from_f64(cx + x, cy + y));
        }
    }
}

/// Upper bound of [`arc_steps`] and of the chords of a Bézier: bounds the work per curve.
pub(crate) const MAX_ARC_STEPS: usize = 720;

/// How many chords approximate an arc within `tolerance`: at least 1 and at most 720, or 0
/// when the radius or the sweep is not finite (such an arc has no defined points). A tolerance
/// that is zero, negative or not a number asks for the finest result and counts as 1 nm.
pub fn arc_steps(radius: f64, sweep_degrees: f64, tolerance: f64) -> usize {
    if !radius.is_finite() || !sweep_degrees.is_finite() {
        return 0;
    }
    let tolerance = if tolerance > 0.0 { tolerance } else { 1.0 };
    if radius <= tolerance || radius <= 0.0 {
        return ((sweep_degrees.abs() / 90.0).ceil().max(1.0) as usize).min(MAX_ARC_STEPS);
    }
    let max_step = 2.0 * (1.0 - tolerance / radius).clamp(-1.0, 1.0).acos();
    // A step too small for the arithmetic; the bound of 720 chords decides then.
    let max_step = max_step.max(1e-6);
    ((sweep_degrees.abs().to_radians() / max_step).ceil() as usize).clamp(1, MAX_ARC_STEPS)
}

/// A filled area: one outer contour minus any holes.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Polygon {
    /// Outer boundary.
    pub outline: Contour,
    /// Holes cut from the outline.
    pub holes: Vec<Contour>,
}

impl Polygon {
    /// A polygon without holes.
    pub fn simple(outline: Contour) -> Self {
        Self {
            outline,
            holes: Vec::new(),
        }
    }

    /// The outline, then the holes.
    pub fn rings(&self) -> impl Iterator<Item = &Contour> {
        std::iter::once(&self.outline).chain(&self.holes)
    }

    /// The outline, then the holes, to change them.
    pub fn rings_mut(&mut self) -> impl Iterator<Item = &mut Contour> {
        std::iter::once(&mut self.outline).chain(&mut self.holes)
    }

    /// The polygon with every point mapped through `f`, see [`Contour::mapped`].
    #[must_use]
    pub fn mapped(&self, f: impl Fn(Point) -> Point, mirrored: bool) -> Polygon {
        let mut out = self.clone();
        out.move_points(&f, mirrored);
        out
    }

    /// [`Polygon::mapped`] in place.
    pub(crate) fn move_points(&mut self, f: &dyn Fn(Point) -> Point, mirrored: bool) {
        self.rings_mut().for_each(|r| r.move_points(f, mirrored));
    }
}

/// A basic drawable shape.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum Shape {
    /// A straight segment.
    Line {
        /// Start point.
        start: Point,
        /// End point.
        end: Point,
    },
    /// A circular arc.
    Arc {
        /// Center.
        center: Point,
        /// Radius.
        radius: Coord,
        /// Angle of the start point, degrees.
        #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
        start_angle: f64,
        /// Signed sweep in degrees; positive is counter-clockwise.
        #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
        sweep: f64,
    },
    /// A full circle.
    Circle {
        /// Center.
        center: Point,
        /// Radius.
        radius: Coord,
    },
    /// A full ellipse, possibly rotated.
    Ellipse {
        /// Center.
        center: Point,
        /// Radius along the ellipse's own X.
        radius_x: Coord,
        /// Radius along the ellipse's own Y.
        radius_y: Coord,
        /// Rotation of the ellipse, degrees.
        #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
        rotation: f64,
    },
    /// An axis-aligned rectangle, optionally with rounded corners.
    Rect {
        /// One corner.
        min: Point,
        /// The opposite corner.
        max: Point,
        /// Corner radius, zero for square corners.
        corner_radius: Coord,
    },
    /// An open polyline.
    Polyline {
        /// Vertices.
        points: Vec<Point>,
    },
    /// A closed polygon, possibly with arcs and holes.
    Polygon(Polygon),
    /// A cubic Bézier curve.
    Bezier {
        /// The four control points.
        points: [Point; 4],
    },
}

impl Shape {
    /// The shape with every point mapped through `f`, such as a footprint or symbol placement.
    /// `rotation` (degrees) is added to arc start and ellipse angles; `mirrored` says whether
    /// `f` flips handedness, which reverses arc sweeps. Arc start angles are measured from the
    /// mapped start point, so any mix of rotation and mirroring stays exact. A rectangle turned
    /// off the axes becomes a polygon; with a corner radius, that polygon keeps the four corner
    /// arcs. Angles that are not finite count as 0.
    #[must_use]
    pub fn mapped(&self, f: impl Fn(Point) -> Point, rotation: f64, mirrored: bool) -> Shape {
        // A thin generic shell: the body is compiled once, not once per caller's closure.
        self.mapped_dyn(&f, rotation, mirrored)
    }

    fn mapped_dyn(&self, f: &dyn Fn(Point) -> Point, rotation: f64, mirrored: bool) -> Shape {
        let rotation = finite_angle(rotation);
        match self {
            Shape::Line { start, end } => Shape::Line {
                start: f(*start),
                end: f(*end),
            },
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                let start = arc_point(*center, *radius, finite_angle(*start_angle));
                let new_center = f(*center);
                Shape::Arc {
                    center: new_center,
                    radius: *radius,
                    start_angle: f(start).angle_from(new_center),
                    sweep: if mirrored { -sweep } else { *sweep },
                }
            }
            Shape::Circle { center, radius } => Shape::Circle {
                center: f(*center),
                radius: *radius,
            },
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation: r,
            } => {
                let r = finite_angle(*r);
                Shape::Ellipse {
                    center: f(*center),
                    radius_x: *radius_x,
                    radius_y: *radius_y,
                    rotation: if mirrored { rotation - r } else { r + rotation },
                }
            }
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => {
                let a = f(*min);
                let b = f(*max);
                if is_quarter_turn(rotation) {
                    let BBox { min, max } = [a, b].into_iter().collect();
                    Shape::Rect {
                        min,
                        max,
                        corner_radius: *corner_radius,
                    }
                } else if *corner_radius > 0 {
                    let b = BBox::from_iter([*min, *max]);
                    let mut contour = Contour::rounded_rect(b.min, b.max, *corner_radius);
                    contour.move_points(f, mirrored);
                    Shape::Polygon(Polygon::simple(contour))
                } else {
                    let c = f(Point::new(max.x, min.y));
                    let d = f(Point::new(min.x, max.y));
                    Shape::Polygon(Polygon::simple(Contour::from_points(&[a, c, b, d])))
                }
            }
            Shape::Polyline { points } => Shape::Polyline {
                points: points.iter().map(|p| f(*p)).collect(),
            },
            Shape::Polygon(poly) => Shape::Polygon(poly.mapped(f, mirrored)),
            Shape::Bezier { points } => Shape::Bezier {
                points: points.map(f),
            },
        }
    }

    /// The lines along which the shape is drawn, with curves within `tolerance` nanometres of the true ones as in
    /// [`Contour::flatten`]. A closed line ends where it begins; a polygon has one for each hole too.
    pub fn lines(&self, tolerance: f64) -> Vec<Vec<Point>> {
        let closed = |contour: &Contour| {
            let mut ring = contour.flatten(tolerance);
            ring.dedup();
            ring.extend(ring.first().copied());
            ring
        };
        match self {
            Shape::Line { start, end } => vec![vec![*start, *end]],
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                vec![arc_points(
                    *center,
                    *radius,
                    *start_angle,
                    *sweep,
                    tolerance,
                )]
            }
            Shape::Circle { center, radius } => vec![closed(&Contour::circle(*center, *radius))],
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation,
            } => {
                let around = ellipse_contour(*center, *radius_x, *radius_y, *rotation, tolerance);
                vec![closed(&around)]
            }
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => {
                let b = BBox::from_iter([*min, *max]);
                vec![closed(&Contour::rounded_rect(b.min, b.max, *corner_radius))]
            }
            Shape::Polyline { points } => vec![points.clone()],
            Shape::Polygon(polygon) => polygon.rings().map(closed).collect(),
            Shape::Bezier { points } => {
                vec![flatten_bezier(points, bezier_steps(points, tolerance))]
            }
        }
    }

    /// The shape moved by `delta`.
    #[must_use]
    pub fn translated(&self, delta: Point) -> Shape {
        let mut s = self.clone();
        match &mut s {
            Shape::Line { start, end } => {
                *start = *start + delta;
                *end = *end + delta;
            }
            Shape::Arc { center, .. }
            | Shape::Circle { center, .. }
            | Shape::Ellipse { center, .. } => *center = *center + delta,
            Shape::Rect { min, max, .. } => {
                *min = *min + delta;
                *max = *max + delta;
            }
            Shape::Polyline { points } => points.iter_mut().for_each(|p| *p = *p + delta),
            Shape::Polygon(p) => p.rings_mut().for_each(|ring| ring.translate(delta)),
            Shape::Bezier { points } => points.iter_mut().for_each(|p| *p = *p + delta),
        }
        s
    }

    /// The shape scaled about the origin by `sx` along X and `sy` along Y (factors, any sign),
    /// as KiCad's footprint `(transform (scale sx sy))` does before rotating and moving the
    /// footprint: scale with this, then place with [`Shape::mapped`].
    ///
    /// With `|sx| == |sy|` the result is exact and keeps its kind (radii scale, arcs stay arcs;
    /// a negative product mirrors, reversing arc sweeps and ellipse angles). With different
    /// magnitudes: a circle becomes an axis-aligned [`Shape::Ellipse`] (exact); an ellipse at a
    /// multiple of 90° stays an ellipse; a rounded rectangle, a rotated ellipse and the arcs of a
    /// polygon become straight edges and an arc becomes a [`Shape::Polyline`], all within
    /// `tolerance` nanometres of the exact scaled curve (use
    /// [`crate::outline::DEFAULT_TOLERANCE`] as `f64` unless you need finer). Lines,
    /// polylines, rectangles and Bézier control points scale exactly. Non-finite factors give
    /// an empty polyline.
    #[must_use]
    pub fn scaled(&self, sx: f64, sy: f64, tolerance: f64) -> Shape {
        if !sx.is_finite() || !sy.is_finite() {
            return Shape::Polyline { points: Vec::new() };
        }
        let sp = move |p: Point| Point::from_f64(p.x as f64 * sx, p.y as f64 * sy);
        let same = uniform(sx, sy);
        let k = sx.abs();
        let mirrored = sx * sy < 0.0;
        let scale = |v: Coord, f: f64| (v as f64 * f).round() as Coord;
        let tol = source_tolerance(tolerance, sx, sy);
        match self {
            Shape::Line { start, end } => Shape::Line {
                start: sp(*start),
                end: sp(*end),
            },
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                let from = arc_start(*center, *radius, *start_angle);
                if same {
                    let c = sp(*center);
                    Shape::Arc {
                        center: c,
                        radius: scale(*radius, k),
                        start_angle: sp(from).angle_from(c),
                        sweep: if mirrored { -sweep } else { *sweep },
                    }
                } else {
                    let mut pts = vec![from];
                    flatten_arc_into(&mut pts, *center, from, *sweep, tol);
                    Shape::Polyline {
                        points: pts.into_iter().map(sp).collect(),
                    }
                }
            }
            Shape::Circle { center, radius } => {
                if same {
                    Shape::Circle {
                        center: sp(*center),
                        radius: scale(*radius, k),
                    }
                } else {
                    Shape::Ellipse {
                        center: sp(*center),
                        radius_x: scale(*radius, sx.abs()),
                        radius_y: scale(*radius, sy.abs()),
                        rotation: 0.0,
                    }
                }
            }
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation,
            } => {
                let rotation = finite_angle(*rotation);
                let r = if mirrored { -rotation } else { rotation };
                if same {
                    Shape::Ellipse {
                        center: sp(*center),
                        radius_x: scale(*radius_x, k),
                        radius_y: scale(*radius_y, k),
                        rotation: r,
                    }
                } else if is_quarter_turn(rotation) {
                    // The ellipse's own X lies along the board X (0°, 180°) or Y (90°, 270°).
                    let along_x =
                        rotation.rem_euclid(180.0) < 45.0 || rotation.rem_euclid(180.0) > 135.0;
                    let (fx, fy) = if along_x {
                        (sx.abs(), sy.abs())
                    } else {
                        (sy.abs(), sx.abs())
                    };
                    Shape::Ellipse {
                        center: sp(*center),
                        radius_x: scale(*radius_x, fx),
                        radius_y: scale(*radius_y, fy),
                        rotation: r,
                    }
                } else {
                    let contour = ellipse_contour(*center, *radius_x, *radius_y, rotation, tol);
                    Shape::Polygon(Polygon::simple(contour.scaled(sx, sy, tolerance)))
                }
            }
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => {
                if *corner_radius > 0 && !same {
                    let b = BBox::from_iter([*min, *max]);
                    let contour = Contour::rounded_rect(b.min, b.max, *corner_radius);
                    return Shape::Polygon(Polygon::simple(contour.scaled(sx, sy, tolerance)));
                }
                let BBox { min, max } = [sp(*min), sp(*max)].into_iter().collect();
                Shape::Rect {
                    min,
                    max,
                    corner_radius: scale(*corner_radius, k),
                }
            }
            Shape::Polyline { points } => Shape::Polyline {
                points: points.iter().map(|p| sp(*p)).collect(),
            },
            Shape::Polygon(poly) => Shape::Polygon(Polygon {
                outline: poly.outline.scaled(sx, sy, tolerance),
                holes: poly
                    .holes
                    .iter()
                    .map(|h| h.scaled(sx, sy, tolerance))
                    .collect(),
            }),
            Shape::Bezier { points } => Shape::Bezier {
                points: points.map(sp),
            },
        }
    }

    /// Makes an arc from its center, start point and end point, sweeping counter-clockwise when
    /// `ccw` and clockwise otherwise.
    pub fn arc_from_points(center: Point, start: Point, end: Point, ccw: bool) -> Shape {
        let radius = start.distance(center).round() as Coord;
        let a0 = start.angle_from(center);
        let a1 = end.angle_from(center);
        let mut sweep = if ccw { a1 - a0 } else { a0 - a1 };
        sweep = normalize_degrees(sweep);
        if sweep == 0.0 {
            sweep = 360.0;
        }
        Shape::Arc {
            center,
            radius,
            start_angle: a0,
            sweep: if ccw { sweep } else { -sweep },
        }
    }

    /// Makes an arc that passes through `start`, `mid` and `end`. With `start == end` and
    /// another `mid` it is the full circle whose diameter runs from `start` to `mid` (a sweep of
    /// 360°). Collinear points give a line.
    pub fn arc_through(start: Point, mid: Point, end: Point) -> Shape {
        if start == end && mid != start {
            let center = Point::new(start.x.midpoint(mid.x), start.y.midpoint(mid.y));
            return Shape::Arc {
                center,
                radius: (start.distance(mid) / 2.0).round() as Coord,
                start_angle: start.angle_from(center),
                sweep: 360.0,
            };
        }
        match circle_through(start, mid, end) {
            Some(center) => {
                let ccw = cross(start, mid, end) > 0.0;
                Shape::arc_from_points(center, start, end, ccw)
            }
            None => Shape::Line { start, end },
        }
    }

    /// The start, the middle and the end of a line or an arc, the way back from [`Shape::arc_through`]. `None` for
    /// other shapes, which have no ends.
    pub fn start_mid_end(&self) -> Option<[Point; 3]> {
        match *self {
            Shape::Line { start, end } => {
                let mid = Point::new(start.x.midpoint(end.x), start.y.midpoint(end.y));
                Some([start, mid, end])
            }
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => Some([0.0, 0.5, 1.0].map(|t| {
                let (sin, cos) = (start_angle + t * sweep).to_radians().sin_cos();
                let r = radius as f64;
                center + Point::from_f64(r * cos, r * sin)
            })),
            _ => None,
        }
    }

    /// The bounding box of the shape's geometry, ignoring stroke width: the extent of the true
    /// curve, not of its chords or control points. An arc with an angle that is not finite is
    /// the point at its centre.
    pub fn bbox(&self) -> BBox {
        let mut b = BBox::EMPTY;
        match self {
            Shape::Line { start, end } => {
                b.include(*start);
                b.include(*end);
            }
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                if !start_angle.is_finite() || !sweep.is_finite() {
                    // No defined points: a degenerate box at the centre.
                    b.include(*center);
                    return b;
                }
                let from = arc_start(*center, *radius, *start_angle);
                b.include(from);
                b.include(arc_start(*center, *radius, start_angle + sweep));
                include_arc(&mut b, *center, from, *sweep);
            }
            Shape::Circle { center, radius } => b.include_circle(*center, *radius),
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation,
            } => {
                let (sin, cos) = finite_angle(*rotation).to_radians().sin_cos();
                let (rx, ry) = (*radius_x as f64, *radius_y as f64);
                let half = Point::from_f64((rx * cos).hypot(ry * sin), (rx * sin).hypot(ry * cos));
                b.include(*center - half);
                b.include(*center + half);
            }
            Shape::Rect { min, max, .. } => {
                b.include(*min);
                b.include(*max);
            }
            Shape::Polyline { points } => points.iter().for_each(|p| b.include(*p)),
            Shape::Polygon(p) => b.union(&p.outline.bbox()),
            Shape::Bezier { points } => {
                b.include(points[0]);
                b.include(points[3]);
                for t in bezier_extremes(points.map(|p| p.x as f64))
                    .into_iter()
                    .chain(bezier_extremes(points.map(|p| p.y as f64)))
                    .flatten()
                {
                    b.include(bezier_point(points, t));
                }
            }
        }
        b
    }
}

/// The point at `start_angle` on a circle, where an arc starts.
fn arc_start(center: Point, radius: Coord, start_angle: f64) -> Point {
    Point::new(center.x.saturating_add(radius), center.y).rotated(center, start_angle)
}

/// The point of a cubic Bézier at `t` in `[0, 1]`.
pub(crate) fn bezier_point(points: &[Point; 4], t: f64) -> Point {
    let u = 1.0 - t;
    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let x: f64 = points.iter().zip(w).map(|(p, w)| p.x as f64 * w).sum();
    let y: f64 = points.iter().zip(w).map(|(p, w)| p.y as f64 * w).sum();
    Point::from_f64(x, y)
}

/// Where one coordinate of a cubic Bézier turns around, strictly between its ends: the roots of
/// its derivative.
fn bezier_extremes(p: [f64; 4]) -> [Option<f64>; 2] {
    let d = [p[1] - p[0], p[2] - p[1], p[3] - p[2]];
    // d0·u² + 2·d1·u·t + d2·t² = a·t² + 2·b·t + c
    let (a, b, c) = (d[0] - 2.0 * d[1] + d[2], d[1] - d[0], d[0]);
    let root = (b * b - a * c).sqrt();
    // The form that stays exact when `a` is small or zero.
    let q = -(b + root.copysign(b));
    [q / a, c / q].map(|t| Some(t).filter(|t| *t > 0.0 && *t < 1.0))
}

fn cross(a: Point, b: Point, c: Point) -> f64 {
    span(a.x, b.x) * span(a.y, c.y) - span(a.y, b.y) * span(a.x, c.x)
}

/// The center of the circle through three points, or `None` when they are collinear.
pub fn circle_through(a: Point, b: Point, c: Point) -> Option<Point> {
    let (ax, ay) = (a.x as f64, a.y as f64);
    let (bx, by) = (b.x as f64, b.y as f64);
    let (cx, cy) = (c.x as f64, c.y as f64);
    let d = 2.0 * (ax * (by - cy) + bx * (cy - ay) + cx * (ay - by));
    if d.abs() < 1e-9 {
        return None;
    }
    let a2 = ax * ax + ay * ay;
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (a2 * (by - cy) + b2 * (cy - ay) + c2 * (ay - by)) / d;
    let uy = (a2 * (cx - bx) + b2 * (ax - cx) + c2 * (bx - ax)) / d;
    Some(Point::from_f64(ux, uy))
}

/// Line style of a stroke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Dash {
    /// Continuous.
    #[default]
    Solid,
    /// Dashed.
    Dash,
    /// Dotted.
    Dot,
    /// Dash dot.
    DashDot,
    /// Dash dot dot.
    DashDotDot,
}

/// How an outline is stroked.
///
/// Width rule, the same for every reader and consumer: `width > 0` is a line of that width;
/// `width == 0` is a hairline, the thinnest line the viewer draws (it is visible: consumers
/// substitute their hairline width and never emit a zero-width stroke); `width < 0`
/// ([`Stroke::is_none`]) means the outline is not stroked at all. There is no separate flag.
/// A Gerber draw with a zero-size aperture produces no image, so the Gerber reader does not
/// store it as a hairline.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Stroke {
    /// Line width, nanometres: `> 0` that width, `0` hairline (the viewer's thinnest line),
    /// `< 0` not stroked (KiCad writes a negative width for "no outline"); see the type docs
    /// and [`Stroke::is_none`].
    pub width: Coord,
    /// Explicit color, or `None` for the layer or theme default.
    pub color: Option<Color>,
    /// Dash style.
    #[cfg_attr(feature = "serde", serde(default))]
    pub dash: Dash,
    /// Line ending drawn at the start of an open shape (KiCad 11 `start_shape`), `None` for a
    /// plain end. See [`LineEnding`]. Ignored on closed shapes (circles, ellipses,
    /// rectangles, polygons) and on anything that is not a drawn graphic (wires, tracks,
    /// pads, …), where readers leave it `None`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub start_ending: Option<LineEnding>,
    /// Line ending drawn at the end of an open shape (KiCad 11 `end_shape`); see
    /// [`Stroke::start_ending`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub end_ending: Option<LineEnding>,
}

impl Stroke {
    /// Whether the outline is not stroked at all (negative width).
    pub fn is_none(&self) -> bool {
        self.width < 0
    }

    /// Whether the stroke has a line ending at either end.
    pub fn has_endings(&self) -> bool {
        self.start_ending.is_some() || self.end_ending.is_some()
    }
}

/// The figure of a [`LineEnding`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LineEndingStyle {
    /// A filled triangle whose tip is the end point (KiCad `arrow`). Shortens the body by the
    /// full ending length.
    #[default]
    Arrow,
    /// Two strokes from the end point back to the base corners, open at the back (KiCad
    /// `arrow_open`). Does not shorten the body.
    OpenArrow,
    /// A filled ellipse centred on the end point, `length` along the line and `width` across
    /// (KiCad `circle`). Shortens the body by half the length.
    Circle,
    /// A filled rectangle centred on the end point, `length` along the line and `width`
    /// across (KiCad `square`). Shortens the body by half the length.
    Square,
}

impl LineEndingStyle {
    /// How much of the line a figure of this `length` hides behind the end point.
    fn covered_length(self, length: Coord) -> Coord {
        match self {
            Self::Arrow => length,
            Self::Circle | Self::Square => length / 2,
            Self::OpenArrow => 0,
        }
    }
}

/// A decoration at one end of an open drawn shape (line, arc, polyline, Bézier), as KiCad 11
/// draws it: sizes follow [`LineEnding::effective_size`], the body of the line
/// is shortened by [`LineEnding::shorten_depth`], and the figure is placed in a frame whose +X
/// is the outward tangent at that end (pointing away from the line body) with its origin on
/// the original, unshortened end point. Tangents are those of the unshortened shape: a line's
/// or polyline's end segment, an arc's exact tangent at its end; for a Bézier, the direction
/// from the point [`LineEnding::orientation_depth`] back along the curve to the end point.
/// The figure takes the stroke's color and is never dashed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct LineEnding {
    /// Figure.
    pub style: LineEndingStyle,
    /// Size along the line, nanometres; `0` is automatic (see [`LineEnding::effective_size`]).
    pub length: Coord,
    /// Size across the line, nanometres; `0` is automatic.
    pub width: Coord,
    /// Outline pen of the figure, nanometres. `0` (the usual case) draws closed figures
    /// filled without an outline and an open arrow with the line's own width; `> 0` adds an
    /// outline of that width around closed figures (reducing the shortening by half of it)
    /// and draws an open arrow with it.
    pub stroke_width: Coord,
}

impl LineEnding {
    /// The automatic size of an ending, as a multiple of the line width.
    pub const DEFAULT_RATIO: f64 = 5.0;

    /// An ending of `style` with automatic size and no outline.
    pub const fn new(style: LineEndingStyle) -> Self {
        Self {
            style,
            length: 0,
            width: 0,
            stroke_width: 0,
        }
    }

    /// `(length, width)` as drawn on a line of `line_width`: a positive `length`/`width` is
    /// used as is; when only one is positive the other takes the same value; when neither is,
    /// both are `5 × line_width`.
    pub fn effective_size(&self, line_width: Coord) -> (Coord, Coord) {
        let given = [self.length, self.width].map(|size| Some(size).filter(|s| *s > 0));
        let other = given[0]
            .or(given[1])
            .unwrap_or_else(|| (line_width.max(0) as f64 * Self::DEFAULT_RATIO).round() as Coord);
        let [length, width] = given.map(|size| size.unwrap_or(other));
        (length, width)
    }

    /// How far the line body is shortened at this end on a line of `line_width`: the full
    /// length for an arrow, half the length for a circle or square, nothing for an open
    /// arrow; less half of a positive `stroke_width`, never below zero.
    pub fn shorten_depth(&self, line_width: Coord) -> Coord {
        let covered = self.style.covered_length(self.effective_size(line_width).0);
        (covered - self.stroke_width.max(0) / 2).max(0)
    }

    /// How far back along a curved body the ending looks to orient itself: the length for
    /// an open arrow, otherwise [`LineEnding::shorten_depth`].
    pub fn orientation_depth(&self, line_width: Coord) -> Coord {
        match self.style {
            LineEndingStyle::OpenArrow => self.effective_size(line_width).0,
            _ => self.shorten_depth(line_width),
        }
    }
}

/// How a closed shape is filled.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(tag = "kind", content = "color", rename_all = "snake_case")
)]
pub enum Fill {
    /// Not filled.
    #[default]
    None,
    /// Filled with the stroke or layer color.
    Outline,
    /// Filled with the theme's symbol background color.
    Background,
    /// Filled with an explicit color.
    Color(Color),
}

/// Horizontal text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum HAlign {
    /// Anchor at the left edge.
    Left,
    /// Anchor at the center.
    #[default]
    Center,
    /// Anchor at the right edge.
    Right,
}

impl HAlign {
    /// The alignment of the text seen from the other side, or turned by half.
    #[must_use]
    pub fn flipped(self) -> Self {
        match self {
            Self::Left => Self::Right,
            Self::Center => Self::Center,
            Self::Right => Self::Left,
        }
    }
}

/// Vertical text alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum VAlign {
    /// Anchor at the top.
    Top,
    /// Anchor at the middle.
    #[default]
    Middle,
    /// Anchor at the baseline/bottom.
    Bottom,
}

impl VAlign {
    /// The alignment of the text upside down.
    #[must_use]
    pub fn flipped(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Middle => Self::Middle,
            Self::Bottom => Self::Top,
        }
    }
}

/// Font and placement of a piece of text.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct TextStyle {
    /// Text size. Its meaning is selected by [`TextStyle::metrics`]: for
    /// [`TextMetrics::KiCad`] it is the tool's text size (the nominal glyph height of KiCad's
    /// stroke font, which capitals fill); for [`TextMetrics::Altium`] it is the cap height of the
    /// glyphs, for stroke and TrueType text alike (the reader scales TrueType font heights to it).
    pub height: Coord,
    /// Glyph width for stroke fonts; zero lets the viewer choose.
    pub width: Coord,
    /// Stroke thickness for stroke fonts; zero lets the viewer choose.
    pub thickness: Coord,
    /// Font family for TrueType text, `None` for the default stroke font.
    pub font: Option<String>,
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// Horizontal anchor.
    pub h_align: HAlign,
    /// Vertical anchor.
    pub v_align: VAlign,
    /// Mirrored, as text seen from the bottom side. Final: readers resolve the tool's rules and
    /// consumers draw exactly this, whatever the layer.
    pub mirrored: bool,
    /// Explicit color.
    pub color: Option<Color>,
    /// How stroke text sits around its anchor, which differs between tools. It selects glyph
    /// metrics, anchor placement and the meaning of `height`, nothing else.
    #[cfg_attr(feature = "serde", serde(default))]
    pub metrics: TextMetrics,
    /// Width the drawn glyphs span when the source fixes it (Altium stores the autosized
    /// box of each text); zero when the font's own advances decide.
    #[cfg_attr(feature = "serde", serde(default))]
    pub fit_width: Coord,
    /// Multiplier of the distance between the baselines of a multi-line text (KiCad's
    /// `(font (line_spacing x))`): `1.0`, the default, is the font's own pitch (1.61 × height
    /// for the stroke font, 1.15 em for outline faces); `2.0` doubles it. Readers of formats
    /// without the setting leave `1.0`. Consumers treat a value that is not finite or not
    /// positive as `1.0`.
    #[cfg_attr(
        feature = "serde",
        serde(
            default = "crate::serde_util::one",
            skip_serializing_if = "crate::serde_util::is_one",
            with = "crate::serde_util::angle"
        )
    )]
    pub line_spacing: f64,
}

impl TextStyle {
    /// [`TextStyle::line_spacing`] as drawn: the value when finite and positive, else `1.0`.
    pub fn effective_line_spacing(&self) -> f64 {
        if self.line_spacing.is_finite() && self.line_spacing > 0.0 {
            self.line_spacing
        } else {
            1.0
        }
    }
}

/// The typeface class of a text, as the drawers approximate it: the single-stroke plotter font
/// or a generic outline family. Both `ecad-draw` and the readers that convert TrueType font
/// heights (Altium stores the em size, the model wants the cap height) use these ratios, so a
/// text keeps its size from reader to screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum FontFamily {
    /// The single-stroke plotter font (no TrueType family named, or KiCad's own font).
    #[default]
    Stroke,
    /// A sans-serif outline font (Arial and the like; the fallback for unknown names).
    Sans,
    /// A serif outline font (Times New Roman and the like).
    Serif,
    /// A monospaced outline font (Courier and the like).
    Mono,
}

impl FontFamily {
    /// The family of a text style: [`FontFamily::Stroke`] unless `style.font` names a TrueType
    /// family, then [`FontFamily::from_name`].
    pub fn of(style: &TextStyle) -> Self {
        match style.font.as_deref().map(str::trim) {
            None | Some("") => FontFamily::Stroke,
            Some(name) => Self::from_name(name),
        }
    }

    /// The family closest to a font family name, ASCII case-insensitively: `KiCad Font` and
    /// `newstroke` are the stroke font; names containing `mono`, `courier`, `consol`, `fixed` or
    /// `lucida console` are monospaced; names containing `times`, `serif`, `roman`, `georgia`,
    /// `garamond`, `cambria` or `book` (but not `sans`) are serif; anything else is sans-serif.
    pub fn from_name(name: &str) -> Self {
        let n = name.trim().to_ascii_lowercase();
        if ["kicad font", "newstroke"].iter().any(|k| n == *k) {
            FontFamily::Stroke
        } else if ["mono", "courier", "consol", "fixed", "lucida console"]
            .iter()
            .any(|k| n.contains(k))
        {
            FontFamily::Mono
        } else if [
            "times", "serif", "roman", "georgia", "garamond", "cambria", "book",
        ]
        .iter()
        .any(|k| n.contains(k))
            && !n.contains("sans")
        {
            FontFamily::Serif
        } else {
            FontFamily::Sans
        }
    }

    /// Cap height as a fraction of the em size: 1 for the stroke font (its size is its cap
    /// height), 0.716 sans, 0.662 serif, 0.66 mono. `em = cap_height / cap_ratio()`.
    pub fn cap_ratio(self) -> f64 {
        match self {
            FontFamily::Stroke => 1.0,
            FontFamily::Sans => 0.716,
            FontFamily::Serif => 0.662,
            FontFamily::Mono => 0.66,
        }
    }

    /// Average advance per character as a fraction of the em size, for width estimates:
    /// 0.6 stroke and mono, 0.55 sans, 0.5 serif.
    pub fn advance_ratio(self) -> f64 {
        match self {
            FontFamily::Stroke | FontFamily::Mono => 0.6,
            FontFamily::Sans => 0.55,
            FontFamily::Serif => 0.5,
        }
    }
}

/// The placement rules of a tool's stroke text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum TextMetrics {
    /// KiCad: the anchor box runs from a descender's depth below the baseline to just above
    /// the capitals, and is as wide as the advances plus the pen width.
    #[default]
    KiCad,
    /// Altium: the anchor sits on the baseline at the left end of the glyphs.
    Altium,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            height: mm(1.27),
            width: 0,
            thickness: 0,
            font: None,
            bold: false,
            italic: false,
            h_align: HAlign::Left,
            v_align: VAlign::Bottom,
            mirrored: false,
            color: None,
            metrics: TextMetrics::KiCad,
            fit_width: 0,
            line_spacing: 1.0,
        }
    }
}

/// A run of text placed on a board or sheet.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Text {
    /// The text, with lines separated by `\n`.
    pub text: String,
    /// Anchor point.
    pub position: Point,
    /// Rotation about the anchor, degrees counter-clockwise: the angle the text is drawn at.
    /// Readers resolve tool rules such as KiCad's keep-upright for footprint text; consumers
    /// draw this angle as is.
    #[cfg_attr(feature = "serde", serde(default, with = "crate::serde_util::angle"))]
    pub rotation: f64,
    /// Font and alignment.
    #[cfg_attr(feature = "serde", serde(default))]
    pub style: TextStyle,
    /// Whether the text is shown.
    #[cfg_attr(feature = "serde", serde(default = "crate::serde_util::yes"))]
    pub visible: bool,
}

impl Text {
    /// Visible text in the default style, not turned.
    pub fn new(text: impl Into<String>, position: Point) -> Self {
        Self {
            text: text.into(),
            position,
            rotation: 0.0,
            style: TextStyle::default(),
            visible: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_holds_its_edge_and_meets_what_touches_it() {
        let boxed = |a: Coord, b: Coord| BBox::from_iter([Point::new(b, a), Point::new(a, b)]);
        let b = boxed(0, 10);
        assert!(b.contains(Point::new(0, 10)) && !b.contains(Point::new(11, 5)));
        assert!(b.contains_box(&boxed(0, 10)) && b.contains_box(&BBox::EMPTY));
        assert!(!b.contains_box(&boxed(5, 11)));
        assert!(b.meets(&boxed(10, 20)) && boxed(-5, 0).meets(&b));
        assert!(!b.meets(&boxed(11, 20)) && !b.meets(&BBox::EMPTY));
        assert!(!BBox::EMPTY.contains(Point::ZERO));
        assert!(!boxed(Coord::MIN, Coord::MAX).meets(&BBox::EMPTY));
        let inverted = BBox {
            min: Point::new(6, 1),
            max: Point::new(4, 8),
        };
        assert!(!inverted.meets(&b) && !b.meets(&inverted));
    }

    #[test]
    fn directions_beside_zero_are_close() {
        for (a, b, apart) in [
            (359.0, 1.0, 2.0),
            (1.0, 359.0, 2.0),
            (-90.0, 270.0, 0.0),
            (0.0, 180.0, 180.0),
            (10.0, 200.0, 170.0),
            (f64::NAN, 5.0, 0.0),
        ] {
            assert_eq!(degrees_apart(a, b), apart, "{a} {b}");
        }
    }

    #[test]
    fn a_segment_is_nearest_at_an_end_or_between() {
        let (a, b) = (Point::new(0, 0), Point::new(10, 0));
        let to = |x, y| Point::new(x, y).distance_to_segment(a, b);
        assert_eq!(
            [to(5, 4), to(-3, 4), to(13, -4), to(7, 0)],
            [4.0, 5.0, 5.0, 0.0]
        );
        assert_eq!(Point::new(3, 4).distance_to_segment(a, a), 5.0);
    }

    #[test]
    fn a_polygon_is_mapped_with_its_holes() {
        let area = Polygon {
            outline: Contour::rect(Point::ZERO, Point::new(10, 10)),
            holes: vec![Contour::circle(Point::new(5, 4), 2)],
        };
        let over = area.mapped(|p| Point::new(p.x, -p.y), true);
        assert_eq!(over.rings().count(), 2);
        assert_eq!(
            over.outline.bbox(),
            BBox::from_iter([Point::ZERO, Point::new(10, -10)])
        );
        let mut circle = Contour::circle(Point::new(5, -4), 2);
        for segment in &mut circle.segments {
            if let PathSegment::Arc { sweep, .. } = segment {
                *sweep = -180.0;
            }
        }
        assert_eq!(over.holes, [circle]);
        let mut moved = area.clone();
        moved
            .rings_mut()
            .for_each(|ring| ring.translate(Point::new(1, 2)));
        assert_eq!(moved, area.mapped(|p| p + Point::new(1, 2), false));
    }

    #[test]
    fn bbox_center_is_safe_on_empty_and_huge_boxes() {
        assert_eq!(BBox::EMPTY.center(), Point::ZERO);
        let huge = BBox {
            min: Point::new(Coord::MIN, Coord::MIN + 1),
            max: Point::new(Coord::MAX, Coord::MAX),
        };
        assert_eq!(huge.center(), Point::new(-1, 0));
        assert_eq!((huge.width(), huge.height()), (Coord::MAX, Coord::MAX));
        assert!(huge.min.distance(huge.max) > Coord::MAX as f64);
        let mut edge = BBox::EMPTY;
        edge.include_circle(Point::new(Coord::MAX, Coord::MIN), 100);
        assert_eq!(edge.min, Point::new(Coord::MAX - 100, Coord::MIN));
        assert_eq!(edge.max, Point::new(Coord::MAX, Coord::MIN + 100));
        let b = BBox {
            min: Point::new(-3, 2),
            max: Point::new(4, 9),
        };
        assert_eq!(b.center(), Point::new(0, 5));
    }

    #[test]
    fn a_color_reads_back_from_its_text() {
        // PV-CONV-1.10
        let read = |text: &str| text.parse::<Color>();
        assert_eq!(read("#f80"), Ok(Color::rgb(255, 136, 0)));
        assert_eq!(read("#Ff8001"), Ok(Color::rgb(255, 128, 1)));
        assert_eq!(read("#ff800140"), Ok(Color::rgba(255, 128, 1, 64)));
        for color in [Color::rgb(1, 2, 3), Color::rgba(1, 2, 3, 0)] {
            assert_eq!(read(&color.hex_alpha()), Ok(color));
        }
        assert_eq!(Color::rgb(1, 2, 3).hex_alpha(), "#010203");
        for wrong in [
            "", "#", "#12", "#+12345", "12345g", "#12345g", "#ff80é", "ff8000",
        ] {
            assert_eq!(read(wrong), Err(ParseColorError(wrong.into())));
        }
    }

    /// D5-9: KiCad's ending sizes and body shortening.
    #[test]
    fn line_endings_size_and_shorten_like_kicad() {
        let w = mm(0.2);
        let arrow = LineEnding::new(LineEndingStyle::Arrow);
        assert_eq!(arrow.effective_size(w), (mm(1.0), mm(1.0)));
        assert_eq!(arrow.shorten_depth(w), mm(1.0));
        let open = LineEnding::new(LineEndingStyle::OpenArrow);
        assert_eq!(open.shorten_depth(w), 0);
        assert_eq!(open.orientation_depth(w), mm(1.0));
        let circle = LineEnding {
            length: mm(2.0),
            ..LineEnding::new(LineEndingStyle::Circle)
        };
        assert_eq!(circle.effective_size(w), (mm(2.0), mm(2.0)));
        assert_eq!(circle.shorten_depth(w), mm(1.0));
        let square = LineEnding {
            width: mm(0.6),
            stroke_width: mm(0.2),
            ..LineEnding::new(LineEndingStyle::Square)
        };
        assert_eq!(square.effective_size(w), (mm(0.6), mm(0.6)));
        assert_eq!(square.shorten_depth(w), mm(0.2));
        // A wide open arrow looks back its length, its pen does not count; the others look
        // back as far as they shorten the line.
        let open = LineEnding {
            length: mm(3.0),
            width: mm(1.5),
            stroke_width: mm(0.4),
            ..open
        };
        assert_eq!(open.effective_size(w), (mm(3.0), mm(1.5)));
        assert_eq!(open.orientation_depth(w), mm(3.0));
        assert_eq!(square.orientation_depth(w), mm(0.2));
        // A pen wider than the figure leaves the line whole; without a width there is no
        // automatic size.
        let heavy = LineEnding {
            stroke_width: mm(9.0),
            ..arrow
        };
        assert_eq!(heavy.shorten_depth(w), 0);
        assert_eq!(arrow.effective_size(-1), (0, 0));
        // Negative sizes count as not given.
        let negative = LineEnding {
            length: -5,
            stroke_width: -7,
            ..arrow
        };
        assert_eq!(negative.shorten_depth(w), mm(1.0));
    }

    /// D5-7 / D5-9: the new fields read back from older JSON as their defaults and are left
    /// out of the JSON at those defaults.
    #[cfg(feature = "serde")]
    #[test]
    fn line_spacing_and_endings_default_from_older_json() {
        let style = TextStyle::default();
        let json = serde_json::to_string(&style).unwrap();
        assert!(!json.contains("line_spacing"), "{json}");
        let back: TextStyle = serde_json::from_str(&json).unwrap();
        assert!((back.line_spacing - 1.0).abs() < f64::EPSILON);
        let spaced = TextStyle {
            line_spacing: 1.5,
            ..TextStyle::default()
        };
        let back: TextStyle =
            serde_json::from_str(&serde_json::to_string(&spaced).unwrap()).unwrap();
        assert_eq!(back, spaced);
        let stroke = Stroke::default();
        let json = serde_json::to_string(&stroke).unwrap();
        assert!(!json.contains("ending"), "{json}");
        let ended = Stroke {
            end_ending: Some(LineEnding {
                length: mm(1.0),
                ..LineEnding::new(LineEndingStyle::OpenArrow)
            }),
            ..Stroke::default()
        };
        let json = serde_json::to_string(&ended).unwrap();
        let back: Stroke = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ended);
        let back: Stroke = serde_json::from_str(
            r#"{"width":0,"color":null,"dash":"solid","end_ending":{"style":"square"}}"#,
        )
        .unwrap();
        assert_eq!(
            back.end_ending,
            Some(LineEnding::new(LineEndingStyle::Square))
        );
    }

    #[test]
    fn negative_stroke_width_means_no_stroke() {
        assert!(
            Stroke {
                width: -100,
                ..Stroke::default()
            }
            .is_none()
        );
        assert!(!Stroke::default().is_none());
    }

    #[test]
    fn rounded_rect_keeps_its_corners_off_axis() {
        let r = Shape::Rect {
            min: Point::from_mm(0.0, 0.0),
            max: Point::from_mm(4.0, 2.0),
            corner_radius: mm(0.5),
        };
        let Shape::Polygon(poly) = r.mapped(|p| p.rotated(Point::ZERO, 30.0), 30.0, false) else {
            panic!("an off-axis rectangle becomes a polygon");
        };
        let arcs: Vec<(Point, Point)> = poly
            .outline
            .segments
            .iter()
            .scan(poly.outline.start, |from, s| {
                let start = *from;
                *from = s.end();
                Some((start, *s))
            })
            .filter_map(|(from, s)| match s {
                PathSegment::Arc { center, .. } => Some((center, from)),
                PathSegment::Line { .. } => None,
            })
            .collect();
        assert_eq!(arcs.len(), 4);
        for (center, from) in arcs {
            assert!((center.distance(from) - mm(0.5) as f64).abs() < 2.0);
        }
        let unrounded = 8.0e12 - (4.0 - std::f64::consts::PI) * 0.25e12;
        assert!((poly.outline.signed_area() - unrounded).abs() / unrounded < 1e-3);
    }

    #[test]
    fn rotation_quarter_turn() {
        let p = Point::new(10, 0).rotated(Point::ZERO, 90.0);
        assert_eq!(p, Point::new(0, 10));
    }

    #[test]
    fn turns_and_endpoints_keep_nanometres_beyond_float_precision() {
        // PV-CONV-1.1: both ends of a segment can be outside the exact range of f64.
        let center = Point::new(Coord::MAX - 20, Coord::MIN + 20);
        let from = center + Point::new(1, 2);
        let to = center + Point::new(-2, 1);
        assert_eq!(from.lerp(to, 0.0), from);
        assert_eq!(from.lerp(to, 1.0), to);
        assert_eq!(from.rotated(center, 450.0), to);
        assert_eq!(to.rotated(center, -90.0), from);
        assert_eq!(from.rotated(center, -180.0), center - Point::new(1, 2));
        assert_eq!(from.rotated(center, 360.0), from);

        let corner = Point::new(Coord::MIN, Coord::MAX);
        assert_eq!(
            corner.rotated(center, -90.0),
            Point::new(Coord::MAX, Coord::MAX)
        );
    }

    #[test]
    fn arc_through_three_points_is_ccw_half_circle() {
        let s = Shape::arc_through(Point::new(10, 0), Point::new(0, 10), Point::new(-10, 0));
        let Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        } = s
        else {
            panic!("not an arc")
        };
        assert_eq!(center, Point::ZERO);
        assert_eq!(radius, 10);
        assert!(start_angle.abs() < 1e-9);
        assert!((sweep - 180.0).abs() < 1e-9);
    }

    #[test]
    fn a_design_frame_turns_y_over_and_back() {
        // PV-CONV-1.9
        let b = BBox {
            min: Point::from_mm(1.0, 2.0),
            max: Point::from_mm(4.0, 7.5),
        };
        for (y_down, shown) in [
            (false, [[1.0, 2.0], [4.0, 7.5]]),
            (true, [[1.0, -7.5], [4.0, -2.0]]),
        ] {
            let frame = DesignFrame { y_down };
            assert_eq!(frame.point(frame.show(b.max)), b.max);
            assert_eq!(frame.show_box(b), Some(shown));
            assert_eq!(frame.box_of(shown), b);
            assert_eq!(frame.show_box(BBox::EMPTY), None);
            assert!(frame.show(Point::ZERO)[1].is_sign_positive());
        }
    }

    #[test]
    fn a_small_arc_far_from_the_origin_keeps_its_centre() {
        // PV-CONV-1.8
        let center = Point::from_mm(400.0, 300.0);
        let arc = Shape::Arc {
            center,
            radius: mm(0.1),
            start_angle: 10.0,
            sweep: 80.0,
        };
        let [a, b, c] = arc.start_mid_end().unwrap();
        let found = circle_through(a, b, c).unwrap();
        // The three points themselves are rounded to 1 nm.
        assert!(found.distance(center) < 5.0, "{found:?}");
    }

    #[test]
    fn an_arc_survives_its_three_points() {
        // PV-CONV-1.8
        for sweep in [90.0, -90.0, 200.0, -200.0, 340.0] {
            let arc = Shape::Arc {
                center: Point::from_mm(3.0, -2.0),
                radius: mm(5.0),
                start_angle: 30.0,
                sweep,
            };
            let [a, b, c] = arc.start_mid_end().unwrap();
            let Shape::Arc {
                center,
                radius,
                start_angle,
                sweep: back,
            } = Shape::arc_through(a, b, c)
            else {
                panic!("{sweep}");
            };
            assert!(center.distance(Point::from_mm(3.0, -2.0)) < 5.0, "{sweep}");
            assert!((radius - mm(5.0)).abs() < 5, "{sweep}");
            assert!((start_angle - 30.0).abs() < 1e-3, "{sweep}");
            assert!((back - sweep).abs() < 1e-3, "{sweep} {back}");
        }
        let line = Shape::Line {
            start: Point::new(0, 0),
            end: Point::new(10, 4),
        };
        let ends = [Point::new(0, 0), Point::new(5, 2), Point::new(10, 4)];
        assert_eq!(line.start_mid_end(), Some(ends));
        assert_eq!(
            Shape::Circle {
                center: Point::ZERO,
                radius: 5
            }
            .start_mid_end(),
            None
        );
    }

    #[test]
    fn circle_contour_area() {
        let c = Contour::circle(Point::ZERO, mm(1.0));
        let area = c.signed_area();
        let expected = std::f64::consts::PI * NM_PER_MM * NM_PER_MM;
        assert!(
            (area - expected).abs() / expected < 0.01,
            "{area} vs {expected}"
        );
    }

    #[test]
    fn rect_contour_closes() {
        let c = Contour::rect(Point::ZERO, Point::new(10, 5));
        assert_eq!(c.flatten(1.0).len(), 4);
        assert!((c.signed_area() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn mapped_shapes_follow_rotation_and_mirroring() {
        let rot = |p: Point| p.rotated(Point::ZERO, 90.0) + Point::new(1000, 0);
        let arc = Shape::Arc {
            center: Point::new(0, 0),
            radius: 100,
            start_angle: 0.0,
            sweep: 90.0,
        };
        let Shape::Arc {
            center,
            start_angle,
            sweep,
            ..
        } = arc.mapped(rot, 90.0, false)
        else {
            panic!("arc stays an arc")
        };
        assert_eq!(center, Point::new(1000, 0));
        assert!((start_angle - 90.0).abs() < 1e-9 && (sweep - 90.0).abs() < 1e-9);
        // Mirroring left to right reverses the sweep and reflects the start.
        let mirror = |p: Point| Point::new(-p.x, p.y);
        let Shape::Arc {
            start_angle, sweep, ..
        } = arc.mapped(mirror, 0.0, true)
        else {
            panic!("arc stays an arc")
        };
        assert!(
            (start_angle.rem_euclid(360.0) - 180.0).abs() < 1e-9 && (sweep + 90.0).abs() < 1e-9
        );
        // A rectangle stays one on quarter turns and becomes a polygon otherwise.
        let r = Shape::Rect {
            min: Point::new(0, 0),
            max: Point::new(200, 100),
            corner_radius: 0,
        };
        assert_eq!(
            r.mapped(rot, 90.0, false),
            Shape::Rect {
                min: Point::new(900, 0),
                max: Point::new(1000, 200),
                corner_radius: 0
            }
        );
        let turned = r.mapped(|p| p.rotated(Point::ZERO, 30.0), 30.0, false);
        assert!(matches!(turned, Shape::Polygon(_)));
        let poly = Shape::Polygon(Polygon::simple(Contour::from_points(&[
            Point::new(0, 0),
            Point::new(10, 0),
            Point::new(0, 10),
        ])));
        assert_eq!(
            poly.mapped(|p| p + Point::new(5, 5), 0.0, false),
            poly.translated(Point::new(5, 5))
        );
        assert_eq!(
            Shape::Line {
                start: Point::new(1, 2),
                end: Point::new(3, 4)
            }
            .translated(Point::new(10, 10)),
            Shape::Line {
                start: Point::new(11, 12),
                end: Point::new(13, 14)
            }
        );
    }

    /// A sweep that is not finite (the radius tiny or zero) used to ask for `usize::MAX`
    /// chords, so every bounding box over such an arc ran out of memory.
    #[test]
    fn non_finite_arcs_have_no_steps_and_a_degenerate_box() {
        for radius in [0.0, 10.0, 1e6] {
            for sweep in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
                assert_eq!(arc_steps(radius, sweep, 1000.0), 0, "{radius} {sweep}");
            }
        }
        assert_eq!(arc_steps(f64::NAN, 90.0, 1000.0), 0);
        assert_eq!(arc_steps(f64::INFINITY, 90.0, 1000.0), 0);
        // Zero radius and finite sweeps keep at least one step, huge sweeps a bounded number.
        assert_eq!(arc_steps(0.0, 90.0, 1000.0), 1);
        assert_eq!(arc_steps(0.0, 0.0, 1000.0), 1);
        assert_eq!(arc_steps(0.0, 1e300, 1000.0), 720);
        assert_eq!(arc_steps(1e6, 1e300, 1000.0), 720);

        let center = Point::new(5, 7);
        let arc = |radius, start_angle, sweep| Shape::Arc {
            center,
            radius,
            start_angle,
            sweep,
        };
        for shape in [
            arc(0, 0.0, f64::INFINITY),
            arc(10, f64::NAN, f64::NEG_INFINITY),
            arc(10, 0.0, f64::NAN),
            arc(1_000_000, f64::INFINITY, 90.0),
        ] {
            assert_eq!(
                shape.bbox(),
                BBox {
                    min: center,
                    max: center
                },
                "{shape:?}"
            );
        }
        // A zero-radius arc with a finite sweep sits on its centre.
        let b = arc(0, 30.0, 90.0).bbox();
        assert_eq!((b.min, b.max), (center, center));

        let mut out = vec![Point::ZERO];
        flatten_arc_into(&mut out, center, Point::ZERO, f64::INFINITY, 1000.0);
        assert_eq!(out, [Point::ZERO]);
        // In a contour the arc becomes a straight edge to its end.
        let c = Contour {
            start: Point::new(0, 0),
            segments: vec![
                PathSegment::Arc {
                    center: Point::new(5, 0),
                    to: Point::new(10, 0),
                    sweep: f64::INFINITY,
                },
                PathSegment::Line {
                    to: Point::new(10, 10),
                },
            ],
        };
        assert_eq!(
            c.flatten(1.0),
            [Point::new(0, 0), Point::new(10, 0), Point::new(10, 10)]
        );
        assert_eq!(arc_points(center, 10, f64::NAN, 90.0, 1000.0), [center]);

        // The board and sheet boxes over such arcs finish.
        let mut board = crate::board::Board::default();
        board.graphics.push(crate::board::Graphic::new(
            crate::layer::Layer::User(0),
            arc(0, 0.0, f64::INFINITY),
            Stroke::default(),
        ));
        assert_eq!(board.bbox().min, center);
        let mut sheet = crate::schematic::Sheet::default();
        sheet.graphics.push(crate::schematic::SchGraphic {
            shape: arc(0, f64::NAN, f64::INFINITY),
            stroke: Stroke::default(),
            fill: Fill::default(),
        });
        assert_eq!(sheet.page_bbox().max, center);
    }
}

#[cfg(test)]
mod round2_tests {
    use super::*;

    fn sq(min: f64, max: f64) -> Vec<Point> {
        vec![
            Point::from_mm(min, min),
            Point::from_mm(max, min),
            Point::from_mm(max, max),
            Point::from_mm(min, max),
        ]
    }

    #[test]
    fn inset_shrinks_a_square_and_collapses_past_its_inradius() {
        assert_eq!(inset_points(&sq(0.0, 10.0), mm(1.0)), Some(sq(1.0, 9.0)));
        // Clockwise input keeps its orientation.
        let mut cw = sq(0.0, 10.0);
        cw.reverse();
        let out = inset_points(&cw, mm(1.0)).unwrap();
        assert!(signed_area(&out) < 0.0);
        assert_eq!(
            signed_area(&out).abs().to_bits(),
            signed_area(&sq(1.0, 9.0)).to_bits()
        );
        // Exactly the inradius and beyond: nothing left.
        assert_eq!(inset_points(&sq(0.0, 10.0), mm(5.0)), None);
        assert_eq!(inset_points(&sq(0.0, 10.0), mm(6.0)), None);
        // A thin strip goes once its width is used up.
        let strip = [
            Point::from_mm(0.0, 0.0),
            Point::from_mm(10.0, 0.0),
            Point::from_mm(10.0, 2.0),
            Point::from_mm(0.0, 2.0),
        ];
        assert!(inset_points(&strip, mm(0.5)).is_some());
        assert_eq!(inset_points(&strip, mm(1.0)), None);
        // Zero distance only cleans: repeated, closing and collinear vertices go.
        let messy = [
            Point::from_mm(0.0, 0.0),
            Point::from_mm(5.0, 0.0),
            Point::from_mm(10.0, 0.0),
            Point::from_mm(10.0, 0.0),
            Point::from_mm(10.0, 10.0),
            Point::from_mm(0.0, 10.0),
            Point::from_mm(0.0, 0.0),
        ];
        assert_eq!(inset_points(&messy, 0), Some(sq(0.0, 10.0)));
        // Degenerate input.
        assert_eq!(inset_points(&messy[..2], mm(0.1)), None);
        // A negative distance grows with mitred corners.
        assert_eq!(inset_points(&sq(1.0, 9.0), -mm(1.0)), Some(sq(0.0, 10.0)));
    }

    #[test]
    fn inset_handles_concave_shapes_and_drops_short_edges() {
        // An L: 10 x 10 with the upper-right 6 x 6 quarter removed (arms 4 mm wide).
        let l = [
            Point::from_mm(0.0, 0.0),
            Point::from_mm(10.0, 0.0),
            Point::from_mm(10.0, 4.0),
            Point::from_mm(4.0, 4.0),
            Point::from_mm(4.0, 10.0),
            Point::from_mm(0.0, 10.0),
        ];
        assert_eq!(
            inset_points(&l, mm(1.0)),
            Some(vec![
                Point::from_mm(1.0, 1.0),
                Point::from_mm(9.0, 1.0),
                Point::from_mm(9.0, 3.0),
                Point::from_mm(3.0, 3.0),
                Point::from_mm(3.0, 9.0),
                Point::from_mm(1.0, 9.0),
            ])
        );
        assert_eq!(inset_points(&l, mm(2.0)), None);
        // A square with a 0.5 mm chamfer: inset by 1 mm, the chamfer edge vanishes and the two
        // sides meet in a sharp corner.
        let chamfered = [
            Point::from_mm(0.0, 0.0),
            Point::from_mm(10.0, 0.0),
            Point::from_mm(10.0, 9.5),
            Point::from_mm(9.5, 10.0),
            Point::from_mm(0.0, 10.0),
        ];
        let out = inset_points(&chamfered, mm(1.0)).unwrap();
        assert_eq!(out.len(), 4, "{out:?}");
        assert!(out.contains(&Point::from_mm(9.0, 9.0)), "{out:?}");
        // A circle contour shrinks by the distance.
        let c = Contour::circle(Point::ZERO, mm(5.0))
            .inset(mm(1.0), 1000.0)
            .unwrap();
        let b = c.bbox();
        assert!((b.width() - mm(8.0)).abs() <= 2_000, "{b:?}");
        assert!(
            Contour::circle(Point::ZERO, mm(1.0))
                .inset(mm(1.0), 1000.0)
                .is_none()
        );
    }

    #[test]
    fn non_uniform_scale_turns_curves_into_ellipses_or_lines() {
        let tol = crate::outline::DEFAULT_TOLERANCE as f64;
        let circle = Shape::Circle {
            center: Point::from_mm(1.0, 1.0),
            radius: mm(1.0),
        };
        assert_eq!(
            circle.scaled(2.0, 2.0, tol),
            Shape::Circle {
                center: Point::from_mm(2.0, 2.0),
                radius: mm(2.0)
            }
        );
        assert_eq!(
            circle.scaled(2.0, 0.5, tol),
            Shape::Ellipse {
                center: Point::from_mm(2.0, 0.5),
                radius_x: mm(2.0),
                radius_y: mm(0.5),
                rotation: 0.0
            }
        );
        // A quarter arc under a uniform mirror stays an arc with the sweep reversed.
        let arc = Shape::Arc {
            center: Point::ZERO,
            radius: mm(1.0),
            start_angle: 0.0,
            sweep: 90.0,
        };
        let Shape::Arc {
            radius,
            start_angle,
            sweep,
            ..
        } = arc.scaled(-1.5, 1.5, tol)
        else {
            panic!("an arc stays an arc under a similarity");
        };
        assert_eq!(radius, mm(1.5));
        assert!((start_angle - 180.0).abs() < 1e-9 && (sweep + 90.0).abs() < 1e-12);
        // Non-uniform: a polyline whose points lie on the scaled ellipse within the tolerance.
        let Shape::Polyline { points } = arc.scaled(3.0, 1.0, tol) else {
            panic!("non-uniform arc becomes a polyline");
        };
        assert_eq!(points.first(), Some(&Point::from_mm(3.0, 0.0)));
        assert_eq!(points.last(), Some(&Point::from_mm(0.0, 1.0)));
        for p in &points {
            let (x, y) = (p.x as f64 / mm(3.0) as f64, p.y as f64 / mm(1.0) as f64);
            assert!((x.hypot(y) - 1.0).abs() < 1e-3, "{p:?}");
        }
        // Midpoints of the chords stay within the tolerance of the true curve.
        for w in points.windows(2) {
            let m = (
                (w[0].x + w[1].x) as f64 / 2.0 / mm(3.0) as f64,
                (w[0].y + w[1].y) as f64 / 2.0 / mm(1.0) as f64,
            );
            assert!((1.0 - m.0.hypot(m.1)) * mm(3.0) as f64 <= tol + 1.0);
        }
        // A rounded rectangle becomes a polygon; a plain one stays a rectangle.
        let rr = Shape::Rect {
            min: Point::ZERO,
            max: Point::from_mm(2.0, 2.0),
            corner_radius: mm(0.5),
        };
        assert!(matches!(rr.scaled(2.0, 1.0, tol), Shape::Polygon(_)));
        let r = Shape::Rect {
            min: Point::ZERO,
            max: Point::from_mm(2.0, 2.0),
            corner_radius: 0,
        };
        assert_eq!(
            r.scaled(-2.0, 1.0, tol),
            Shape::Rect {
                min: Point::from_mm(-4.0, 0.0),
                max: Point::from_mm(0.0, 2.0),
                corner_radius: 0
            }
        );
        // An ellipse at 90 degrees swaps which factor applies to which radius.
        let e = Shape::Ellipse {
            center: Point::ZERO,
            radius_x: mm(2.0),
            radius_y: mm(1.0),
            rotation: 90.0,
        };
        assert_eq!(
            e.scaled(3.0, 1.0, tol),
            Shape::Ellipse {
                center: Point::ZERO,
                radius_x: mm(2.0),
                radius_y: mm(3.0),
                rotation: 90.0
            }
        );
        // One of a few nanometres has no side without length.
        let tiny = Shape::Ellipse {
            center: Point::ZERO,
            radius_x: 2,
            radius_y: 1,
            rotation: 45.0,
        };
        let Shape::Polygon(tiny) = tiny.scaled(1000.0, 2000.0, 1.0) else {
            panic!("tilted ellipse becomes a polygon")
        };
        let corners = tiny.outline.flatten(1.0);
        assert_eq!(tiny.outline.segments.len(), corners.len(), "{tiny:?}");
        let tilted = Shape::Ellipse {
            center: Point::ZERO,
            radius_x: mm(2.0),
            radius_y: mm(1.0),
            rotation: 30.0,
        };
        assert!(matches!(tilted.scaled(3.0, 1.0, tol), Shape::Polygon(_)));
        assert_eq!(
            circle.scaled(f64::NAN, 1.0, tol),
            Shape::Polyline { points: Vec::new() }
        );
    }

    #[test]
    fn font_families_share_one_cap_ratio_table() {
        for (name, family, cap) in [
            ("Arial", FontFamily::Sans, 0.716),
            ("Times New Roman", FontFamily::Serif, 0.662),
            ("Courier New", FontFamily::Mono, 0.66),
            ("KiCad Font", FontFamily::Stroke, 1.0),
            ("Liberation Sans", FontFamily::Sans, 0.716),
        ] {
            assert_eq!(FontFamily::from_name(name), family, "{name}");
            assert!((family.cap_ratio() - cap).abs() < 1e-12);
        }
        assert_eq!(FontFamily::of(&TextStyle::default()), FontFamily::Stroke);
    }

    /// M4-5: closing a thin tab (inward) or a narrow slot (outward) drops only the tab or
    /// slot, and a sharp tip moving outward is clipped instead of shooting out.
    #[test]
    fn inset_drops_closed_tabs_and_slots_and_limits_mitres() {
        let area_mm2 = |p: &[Point]| signed_area(p).abs() / 1e12;
        // 2 x 2 mm with a 0.2 mm wide, 1 mm long tab on top.
        let tab = [
            Point::from_mm(0.0, 0.0),
            Point::from_mm(2.0, 0.0),
            Point::from_mm(2.0, 2.0),
            Point::from_mm(1.1, 2.0),
            Point::from_mm(1.1, 3.0),
            Point::from_mm(0.9, 3.0),
            Point::from_mm(0.9, 2.0),
            Point::from_mm(0.0, 2.0),
        ];
        let out = inset_points(&tab, mm(0.15)).expect("the body stays");
        assert!((area_mm2(&out) - 2.89).abs() < 1e-6, "{out:?}");
        // 2 x 2 mm with a 0.08 mm wide slot cut 1 mm down from the top.
        let slot = [
            Point::from_mm(0.0, 0.0),
            Point::from_mm(2.0, 0.0),
            Point::from_mm(2.0, 2.0),
            Point::from_mm(1.04, 2.0),
            Point::from_mm(1.04, 1.0),
            Point::from_mm(0.96, 1.0),
            Point::from_mm(0.96, 2.0),
            Point::from_mm(0.0, 2.0),
        ];
        let out = inset_points(&slot, -mm(0.05)).expect("the body stays");
        assert!((area_mm2(&out) - 4.41).abs() < 1e-6, "{out:?}");
        // A 3 mm long triangle with a 3.8° tip, grown by 0.05 mm: the tip moves at most
        // 2 x 0.05 mm (a plain mitre would move it 1.5 mm).
        let h = 3.0 * (1.9f64).to_radians().tan();
        let tri = [
            Point::from_mm(0.0, -h),
            Point::from_mm(3.0, 0.0),
            Point::from_mm(0.0, h),
        ];
        let out = inset_points(&tri, -mm(0.05)).unwrap();
        let reach = out.iter().map(|p| p.x).max().unwrap();
        assert!(reach > mm(3.05) && reach <= mm(3.1) + 1, "{reach} {out:?}");
        // Square corners still mitre exactly.
        assert_eq!(inset_points(&sq(1.0, 9.0), -mm(1.0)), Some(sq(0.0, 10.0)));
    }
}
