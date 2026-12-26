//! The size of stroke text and the lines around it, for readers that draw what a tool breaks
//! around its text, such as the bar of a dimension.

use crate::geometry::Point;

/// Units of the stroke font in one glyph width.
const UNITS: f64 = 21.0;
/// Advances of U+0020 to U+007E in the stroke font, in its units.
const ASCII: [u8; 95] = [
    16, 10, 16, 21, 20, 24, 26, 10, 14, 14, 16, 26, 10, 26, 10, 22, 20, 20, 20, 20, 20, 20, 20, 20,
    20, 20, 10, 10, 26, 26, 26, 18, 27, 18, 21, 21, 21, 19, 18, 21, 22, 10, 16, 21, 17, 24, 22, 22,
    21, 22, 21, 20, 16, 22, 18, 24, 20, 18, 20, 14, 14, 14, 12, 16, 8, 19, 19, 18, 19, 18, 12, 19,
    19, 10, 10, 17, 11, 28, 19, 19, 19, 19, 13, 17, 12, 19, 16, 22, 17, 16, 17, 14, 20, 14, 15,
];
/// Advances of U+00A0 to U+00FF in the stroke font, in its units.
const LATIN: [u8; 96] = [
    16, 10, 18, 19, 21, 24, 10, 18, 12, 36, 15, 20, 26, 0, 36, 12, 16, 26, 16, 16, 8, 22, 23, 16,
    10, 16, 14, 20, 22, 22, 22, 18, 18, 18, 18, 18, 18, 18, 26, 21, 19, 19, 19, 19, 10, 10, 10, 10,
    21, 22, 22, 22, 22, 22, 22, 26, 22, 22, 22, 22, 22, 18, 21, 23, 19, 19, 19, 19, 19, 19, 28, 18,
    18, 18, 18, 18, 10, 10, 12, 12, 19, 19, 19, 19, 19, 19, 19, 26, 19, 19, 19, 19, 19, 16, 19, 16,
];

/// Advance of `c` in the stroke font, in glyph widths: that of the glyph for U+0020 to U+007E and
/// U+00A0 to U+00FF, nothing for a control character, and one glyph width for the others.
pub fn stroke_advance(c: char) -> f64 {
    if c.is_control() {
        return 0.0;
    }
    let code = c as usize;
    let latin = || LATIN.get(code.checked_sub(0xA0)?);
    let units = code.checked_sub(0x20).and_then(|i| ASCII.get(i));
    units
        .or_else(latin)
        .map_or(1.0, |&units| f64::from(units) / UNITS)
}

/// Width of the longest line of `text` in the stroke font, in glyph widths, without the pen.
/// Markup counts as text.
pub fn stroke_width(text: &str) -> f64 {
    text.lines()
        .map(|line| line.chars().map(stroke_advance).sum())
        .fold(0.0, f64::max)
}

/// A turned box about a text that lines stay out of, in nanometres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBox {
    /// Its centre.
    pub centre: (f64, f64),
    /// Half its size along and across the text.
    pub half: (f64, f64),
    /// The angle of the text, degrees counter-clockwise.
    pub angle: f64,
}

impl TextBox {
    /// A model point in the box's own frame.
    fn local(&self, p: Point) -> (f64, f64) {
        let (s, c) = self.angle.to_radians().sin_cos();
        let (dx, dy) = (p.x as f64 - self.centre.0, p.y as f64 - self.centre.1);
        (dx * c + dy * s, -dx * s + dy * c)
    }

    /// The parameter range `[t0, t1]` of segment `a`–`b` inside the box, if any.
    pub fn clip(&self, a: Point, b: Point) -> Option<(f64, f64)> {
        let (ax, ay) = self.local(a);
        let (bx, by) = self.local(b);
        let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
        for (p, d, h) in [(ax, bx - ax, self.half.0), (ay, by - ay, self.half.1)] {
            if d.abs() < 1e-12 {
                if p.abs() > h {
                    return None;
                }
                continue;
            }
            let (mut e0, mut e1) = ((-h - p) / d, (h - p) / d);
            if e0 > e1 {
                std::mem::swap(&mut e0, &mut e1);
            }
            t0 = t0.max(e0);
            t1 = t1.min(e1);
            if t0 > t1 {
                return None;
            }
        }
        Some((t0, t1))
    }

    /// The pieces of segment `a`–`b` outside the box.
    pub fn outside(&self, a: Point, b: Point) -> Vec<(Point, Point)> {
        let Some((enter, leave)) = self.clip(a, b) else {
            return vec![(a, b)];
        };
        [(0.0, enter), (leave, 1.0)]
            .into_iter()
            .filter(|(from, to)| from < to)
            .map(|(from, to)| (a.lerp(b, from), a.lerp(b, to)))
            .collect()
    }

    /// The four corners in the model frame.
    pub fn corners(&self) -> Vec<Point> {
        let (s, c) = self.angle.to_radians().sin_cos();
        let (hx, hy) = self.half;
        [(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)]
            .into_iter()
            .map(|(x, y)| {
                Point::from_f64(self.centre.0 + x * c - y * s, self.centre.1 + x * s + y * c)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_stops_at_both_ends_of_the_text() {
        let text = TextBox {
            centre: (0.0, 0.0),
            half: (10.0, 2.0),
            angle: 90.0,
        };
        let [below, above] = [Point::new(0, -20), Point::new(0, 20)];
        assert_eq!(
            text.outside(below, above),
            [(below, Point::new(0, -10)), (Point::new(0, 10), above)]
        );
        let beside = (Point::new(5, -20), Point::new(5, 20));
        assert_eq!(text.outside(beside.0, beside.1), [beside]);
        assert_eq!(text.outside(Point::new(0, -5), Point::new(0, 5)), []);
    }

    #[test]
    fn the_longest_line_counts() {
        assert!((stroke_width("1\n236.0 mm") - 162.0 / 21.0).abs() < 1e-9);
        assert_eq!(stroke_width(""), 0.0);
    }
}
