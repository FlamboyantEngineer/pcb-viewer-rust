//! Lines of equal value on a grid.

use crate::chain::{join_equal, walk};
use crate::geometry::V3;
use crate::{FieldError, Grid2, Plane, Reading};

/// One line of equal value.
#[derive(Debug, Clone, PartialEq)]
pub struct Contour {
    /// The value along the line.
    pub level: f32,
    /// The line in the scene.
    pub points: Vec<V3>,
    /// The same points in coordinates of the plane.
    pub flat: Vec<[f64; 2]>,
    /// Whether the last point joins the first, which is not repeated. An open line ends at the
    /// edge of the grid or at a gap.
    pub closed: bool,
}

/// The lines of all levels.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contours {
    /// The lines, level by level in the order asked for.
    pub lines: Vec<Contour>,
    /// Whether the limit was reached, so that lines are missing or cut short.
    pub truncated: bool,
}

/// The lines along which `grid` has each of `levels`, with their coordinates on `plane`, in which
/// the grid lies. At most `limit` pieces are made, each crossing one cell. `keep_going` is asked
/// before each row of each level. When it says no, the answer is `None`.
///
/// Values change in proportion between neighbouring samples, whatever
/// [`Grid2::interpolation`] says. A cell with a corner without a value has no line. A sample at
/// the level counts as above it, so an area that has the level all over has no line inside. Where
/// two opposite corners are above the level and two below, the value at the saddle point of the
/// bilinear surface decides which are connected.
///
/// # Errors
/// [`FieldError::Range`] when a level is not a number.
pub fn contours(
    grid: &Grid2<f32>,
    plane: &Plane,
    levels: &[f32],
    limit: usize,
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<Contours>, FieldError> {
    if levels.iter().any(|v| !v.is_finite()) {
        return Err(FieldError::Range);
    }
    let mut out = Contours::default();
    let mut left = limit;
    for &level in levels {
        let Some((ends, cut_short)) = crossings(grid, level, left, keep_going) else {
            return Ok(None);
        };
        left -= ends.len() / 2;
        for (line, closed) in walk(&join_equal(&ends)) {
            let mut points: Vec<V3> = Vec::with_capacity(line.len());
            for p in line.iter().filter_map(|e| point(grid, level, ends[*e])) {
                if points.last() != Some(&p) {
                    points.push(p);
                }
            }
            if closed && points.len() > 1 && points.first() == points.last() {
                points.pop();
            }
            // A single sample at the level makes a ring without a size around itself.
            if points.len() > 1 {
                out.lines.push(Contour {
                    level,
                    flat: points.iter().map(|p| plane.project(*p)).collect(),
                    points,
                    closed,
                });
            }
        }
        if cut_short {
            out.truncated = true;
            break;
        }
    }
    Ok(Some(out))
}

/// A side of a cell: twice the index of its first sample, and 1 more when it runs up a column.
type Side = usize;

/// The sides at which the pieces of one level start and end, two by two, and whether there were
/// more than `limit` pieces.
fn crossings(
    grid: &Grid2<f32>,
    level: f32,
    limit: usize,
    keep_going: &dyn Fn() -> bool,
) -> Option<(Vec<Side>, bool)> {
    let [w, h] = grid.size();
    let mut ends = Vec::new();
    for j in 1..h {
        if !keep_going() {
            return None;
        }
        for i in 1..w {
            let low = (j - 1) * w + i - 1;
            let corners = [low, low + 1, low + w + 1, low + w];
            let [
                Reading::Value(a),
                Reading::Value(b),
                Reading::Value(c),
                Reading::Value(d),
            ] = corners.map(|s| grid.samples().get(s))
            else {
                continue;
            };
            let above = [a, b, c, d].map(|v| v >= level);
            // In turning order. Side `k` joins corner `k` to the next one.
            let sides = [2 * low, 2 * (low + 1) + 1, 2 * (low + w), 2 * low + 1];
            let mut crossed = [0; 4];
            let mut n = 0;
            for k in 0..4 {
                if above[k] != above[(k + 1) % 4] {
                    crossed[n] = sides[k];
                    n += 1;
                }
            }
            if n == 4 {
                let [a, b, c, d] = [a, b, c, d].map(f64::from);
                let saddle = (a * c - b * d) / (a + c - b - d);
                // Corners 0 and 2 are connected when they are on the side of the saddle point.
                // Then each piece goes round corner 1 or 3, else round corner 0 or 2.
                if (saddle >= f64::from(level)) != above[0] {
                    crossed.rotate_right(1);
                }
            }
            for piece in crossed[..n].as_chunks::<2>().0 {
                if ends.len() / 2 == limit {
                    return Some((ends, true));
                }
                ends.extend_from_slice(piece);
            }
        }
    }
    Some((ends, false))
}

/// Where a level crosses a side.
fn point(grid: &Grid2<f32>, level: f32, side: Side) -> Option<V3> {
    let (sample, up) = (side / 2, side % 2);
    let width = grid.size()[0];
    let next = if up == 1 { sample + width } else { sample + 1 };
    let a = f64::from(grid.samples().get(sample).value()?);
    let b = f64::from(grid.samples().get(next).value()?);
    let t = (f64::from(level) - a) / (b - a);
    let mut at = [(sample % width) as f64, (sample / width) as f64];
    // Whole at a sample, so that all sides around it meet in the same point.
    at[up] += t;
    Some(grid.at(at))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{dot, length, sub};
    use crate::{Samples, Validity};

    fn slanted() -> Plane {
        Plane::across([5.0, -2.0, 1.0], [0.3, 0.2, 0.9]).unwrap()
    }

    fn grid(size: usize, value: impl Fn([f64; 2]) -> Option<f32>) -> Grid2 {
        let plane = slanted();
        Grid2::over(&plane, [-2.0; 2], [2.0; 2], [size; 2], |p| {
            value(plane.project(p)).map_or(Reading::None(Validity::Masked), Reading::Value)
        })
        .unwrap()
    }

    fn all(grid: &Grid2, levels: &[f32]) -> Contours {
        contours(grid, &slanted(), levels, 100_000, &|| true)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn contours_of_the_squared_radius_are_circles() {
        let steps = 80;
        let field = grid(steps + 1, |[u, v]| Some((u * u + v * v) as f32));
        let got = all(&field, &[0.25, 1.0, 2.25]);
        assert!(!got.truncated);
        assert_eq!(got.lines.len(), 3);
        let h = 4.0 / steps as f64;
        for (line, r) in got.lines.iter().zip([0.5, 1.0, 1.5]) {
            assert!(line.closed);
            assert_eq!(f64::from(line.level), r * r);
            for (p, flat) in line.points.iter().zip(&line.flat) {
                let d = sub(*p, slanted().origin());
                assert!(dot(d, slanted().normal()).abs() < 1e-9);
                assert!((length(d) - flat[0].hypot(flat[1])).abs() < 1e-9);
                // Along a side the squared radius bends by h² / 4 at most.
                assert!((length(d) - r).abs() <= h * h / (8.0 * r) + 1e-6, "{r}");
            }
            let turned: f64 = line
                .flat
                .iter()
                .zip(line.flat.iter().cycle().skip(1))
                .map(|(a, b)| a[0] * b[1] - a[1] * b[0])
                .sum::<f64>()
                / 2.0;
            assert!((turned.abs() - std::f64::consts::PI * r * r).abs() < 0.01);
        }
    }

    #[test]
    fn a_gap_and_the_edge_end_a_line() {
        // u = 0.05 from edge to edge, with a hole in the middle.
        let field = grid(41, |[u, v]| (v.abs() > 0.55).then_some(u as f32));
        let got = all(&field, &[0.05]);
        assert_eq!(got.lines.len(), 2);
        for line in &got.lines {
            assert!(!line.closed);
            let ends = [line.flat[0], line.flat[line.flat.len() - 1]].map(|p| p[1].abs());
            let (near, far) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
            assert!(
                (near - 0.6).abs() < 1e-9 && (far - 2.0).abs() < 1e-9,
                "{ends:?}"
            );
            assert!(line.flat.iter().all(|p| (p[0] - 0.05).abs() < 1e-6));
        }
    }

    #[test]
    fn the_saddle_point_decides_what_is_connected() {
        let samples = |peak: f32| Samples::new(vec![peak, 0.0, 0.0, peak]);
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        let steps = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        // The saddle value is half the peak: above the level 1 for 3, below it for 1.5.
        for (peak, connected) in [(3.0, true), (1.5, false)] {
            let field = Grid2::new([2, 2], [0.0; 3], steps, samples(peak)).unwrap();
            let got = contours(&field, &plane, &[1.0], 10, &|| true)
                .unwrap()
                .unwrap();
            assert_eq!(got.lines.len(), 2);
            for line in &got.lines {
                // A piece round a peak has both ends on the same side of the falling diagonal.
                let round_peak = {
                    let s = [line.flat[0], line.flat[1]].map(|p| p[0] + p[1] > 1.0);
                    s[0] == s[1]
                };
                assert_eq!(round_peak, !connected, "{peak}");
            }
        }
    }

    #[test]
    fn samples_at_the_level_give_whole_lines_and_flat_areas_none() {
        let field = grid(5, |[u, _]| Some(u as f32));
        let got = all(&field, &[1.0]);
        assert_eq!(got.lines.len(), 1);
        assert_eq!(got.lines[0].points.len(), 5);
        assert_eq!(all(&grid(5, |_| Some(1.0)), &[1.0]).lines.len(), 0);
        let peak = grid(5, |[u, v]| Some(-(u * u + v * v) as f32));
        assert_eq!(all(&peak, &[0.0]).lines.len(), 0);
    }

    #[test]
    fn too_many_pieces_and_a_stop_are_reported() {
        let field = grid(21, |[u, _]| Some(u as f32));
        let plane = slanted();
        let got = contours(&field, &plane, &[0.05, 1.05], 25, &|| true)
            .unwrap()
            .unwrap();
        assert!(got.truncated);
        let pieces: usize = got.lines.iter().map(|l| l.points.len() - 1).sum();
        assert_eq!(pieces, 25);
        assert_eq!(contours(&field, &plane, &[0.0], 25, &|| false), Ok(None));
        assert_eq!(
            contours(&field, &plane, &[f32::NAN], 25, &|| true),
            Err(FieldError::Range)
        );
    }
}
