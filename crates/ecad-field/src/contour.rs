//! Lines of equal value on a grid.

use crate::chain::{join_equal, walk};
use crate::geometry::V3;
use crate::{FieldError, Grid2, Plane};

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
/// the grid lies. At most `limit` pieces are made, each crossing one cell, those of the first levels
/// before those of the later ones. `keep_going` is asked before each row. When it says no, the answer
/// is `None`.
///
/// With a `period`, for values that go round such as a phase, a level is also met a whole number of
/// periods away, and no line runs where the numbers jump: a cell counts only when all its corners
/// lie within a quarter of a period of the level. Give a level once, not at both ends of a turn.
///
/// Values change in proportion between neighbouring samples, whatever
/// [`Grid2::interpolation`] says. A cell with a corner without a value has no line. A sample at
/// the level counts as above it, so an area that has the level all over has no line inside. Where
/// two opposite corners are above the level and two below, the value at the saddle point of the
/// bilinear surface decides which are connected.
///
/// # Errors
/// [`FieldError::Range`] when a level is not a number or the period is not a number above 0.
pub fn contours(
    grid: &Grid2<f32>,
    plane: &Plane,
    levels: &[f32],
    period: Option<f32>,
    limit: usize,
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<Contours>, FieldError> {
    let turns = period.is_none_or(|p| p.is_finite() && p > 0.0);
    if !turns || levels.iter().any(|v| !v.is_finite()) {
        return Err(FieldError::Range);
    }
    let mut out = Contours::default();
    if levels.is_empty() {
        return Ok(Some(out));
    }
    let Some(pieces) = crossings(grid, levels, period, limit, keep_going) else {
        return Ok(None);
    };
    out.truncated = pieces.truncated;
    for (&level, ends) in levels.iter().zip(&pieces.ends) {
        for (line, closed) in walk(&join_equal(ends)) {
            let mut points: Vec<V3> = Vec::with_capacity(line.len());
            for p in line
                .iter()
                .filter_map(|e| point(grid, level, period, ends[*e]))
            {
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
    }
    Ok(Some(out))
}

/// A side of a cell: twice the index of its first sample, and 1 more when it runs up a column.
type Side = usize;

/// The value as near to the level as whole periods bring it. `None` farther than a quarter of one
/// from it: between such values the numbers jump, and no line runs there.
fn near(value: f32, level: f32, period: Option<f32>) -> Option<f32> {
    let Some(period) = period else {
        return Some(value);
    };
    let off = value - level;
    let off = off - period * (off / period).round();
    (off.abs() < period / 4.0).then_some(level + off)
}

/// The sides at which the pieces of each level start and end, two by two.
struct Pieces {
    ends: Vec<Vec<Side>>,
    count: usize,
    limit: usize,
    truncated: bool,
}

impl Pieces {
    /// Adds a piece. When there are too many, those of the last levels go.
    fn push(&mut self, level: usize, piece: [Side; 2]) {
        if self.count == self.limit {
            self.truncated = true;
            // The limit is reached once and then stays, so no level gets a piece after it lost one.
            let last = self.ends.iter().rposition(|e| !e.is_empty());
            let Some(last) = last.filter(|last| *last > level) else {
                return;
            };
            let left = self.ends[last].len() - 2;
            self.ends[last].truncate(left);
            self.count -= 1;
        }
        self.ends[level].extend(piece);
        self.count += 1;
    }
}

/// The levels by value, to find those that a cell can have.
struct Ladder {
    /// Rising, each with its place in the list asked for. With a period from 0 up to it.
    rungs: Vec<(f64, usize)>,
    period: Option<f64>,
}

impl Ladder {
    fn new(levels: &[f32], period: Option<f32>) -> Self {
        let period = period.map(f64::from);
        let place = |v: f32| period.map_or(f64::from(v), |p| f64::from(v).rem_euclid(p));
        let mut rungs: Vec<_> = (levels.iter().enumerate())
            .map(|(i, v)| (place(*v), i))
            .collect();
        rungs.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { rungs, period }
    }

    /// Those above `low` and up to `high`, which every line between the two has.
    fn between(&self, low: f64, high: f64) -> impl Iterator<Item = usize> {
        let first = self.rungs.partition_point(|(v, _)| *v <= low);
        let rest = self.rungs.get(first..).unwrap_or_default();
        (rest.iter().take_while(move |(v, _)| *v <= high)).map(|(_, i)| *i)
    }

    /// The levels that a cell with these corners can have, each once.
    fn of_cell(&self, corners: [f32; 4], mut found: impl FnMut(usize)) {
        let mut corners = corners.map(f64::from);
        let Some(period) = self.period else {
            let low = corners.into_iter().fold(f64::INFINITY, f64::min);
            let high = corners.into_iter().fold(f64::NEG_INFINITY, f64::max);
            self.between(low, high).for_each(found);
            return;
        };
        let first = corners[0];
        corners = corners.map(|v| v - period * ((v - first) / period).round());
        let low = corners.into_iter().fold(f64::INFINITY, f64::min);
        let high = corners.into_iter().fold(f64::NEG_INFINITY, f64::max);
        // What rounding in single precision can move a value by. `near` decides.
        let room = (first.abs() + period) * 1e-6;
        if high - low > period / 2.0 + 2.0 * room {
            return;
        }
        let turn = ((low - room) / period).floor() * period;
        let (low, high) = (low - room - turn, high + room - turn);
        self.between(low, high).for_each(&mut found);
        // The range goes on past the end of the turn. It is shorter than one.
        self.between(-1.0, high - period).for_each(found);
    }
}

fn crossings(
    grid: &Grid2<f32>,
    levels: &[f32],
    period: Option<f32>,
    limit: usize,
    keep_going: &dyn Fn() -> bool,
) -> Option<Pieces> {
    let [w, h] = grid.size();
    let ladder = Ladder::new(levels, period);
    let mut out = Pieces {
        ends: vec![Vec::new(); levels.len()],
        count: 0,
        limit,
        truncated: false,
    };
    let row = |j: usize| -> Vec<Option<f32>> {
        (0..w)
            .map(|i| grid.samples().get(j * w + i).value())
            .collect()
    };
    let mut above = row(0);
    for j in 1..h {
        if !keep_going() {
            return None;
        }
        let below = std::mem::replace(&mut above, row(j));
        let cells = below.windows(2).zip(above.windows(2)).enumerate();
        for (i, (low, high)) in cells {
            let (&[Some(a), Some(b)], &[Some(d), Some(c)]) = (low, high) else {
                continue;
            };
            let low = (j - 1) * w + i;
            ladder.of_cell([a, b, c, d], |k| {
                let level = levels[k];
                let [Some(a), Some(b), Some(c), Some(d)] =
                    [a, b, c, d].map(|v| near(v, level, period))
                else {
                    return;
                };
                let (crossed, n) = cell([a, b, c, d], level, low, w);
                for piece in crossed[..n].as_chunks::<2>().0 {
                    out.push(k, *piece);
                }
            });
        }
    }
    Some(out)
}

/// The sides of the cell from the sample `low` on that a level crosses, two for each piece, and how
/// many there are. The corners are in turning order.
fn cell(corners: [f32; 4], level: f32, low: usize, width: usize) -> ([Side; 4], usize) {
    let above = corners.map(|v| v >= level);
    // Side `k` joins corner `k` to the next one.
    let sides = [2 * low, 2 * (low + 1) + 1, 2 * (low + width), 2 * low + 1];
    let mut crossed = [0; 4];
    let mut n = 0;
    for k in 0..4 {
        if above[k] != above[(k + 1) % 4] {
            crossed[n] = sides[k];
            n += 1;
        }
    }
    if n == 4 {
        let [a, b, c, d] = corners.map(f64::from);
        let saddle = (a * c - b * d) / (a + c - b - d);
        // Corners 0 and 2 are connected when they are on the side of the saddle point.
        // Then each piece goes round corner 1 or 3, else round corner 0 or 2.
        if (saddle >= f64::from(level)) != above[0] {
            crossed.rotate_right(1);
        }
    }
    (crossed, n)
}

/// Where a level crosses a side.
fn point(grid: &Grid2<f32>, level: f32, period: Option<f32>, side: Side) -> Option<V3> {
    let (sample, up) = (side / 2, side % 2);
    let width = grid.size()[0];
    let next = if up == 1 { sample + width } else { sample + 1 };
    let value = |i| near(grid.samples().get(i).value()?, level, period).map(f64::from);
    let (a, b) = (value(sample)?, value(next)?);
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
    use crate::{Reading, Samples, Validity};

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
        contours(grid, &slanted(), levels, None, 100_000, &|| true)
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
            let got = contours(&field, &plane, &[1.0], None, 10, &|| true)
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
        let got = contours(&field, &plane, &[0.05, 1.05], None, 25, &|| true)
            .unwrap()
            .unwrap();
        assert!(got.truncated);
        let pieces: usize = got.lines.iter().map(|l| l.points.len() - 1).sum();
        assert_eq!(pieces, 25);
        assert_eq!(
            contours(&field, &plane, &[0.0], None, 25, &|| false),
            Ok(None)
        );
        assert_eq!(
            contours(&field, &plane, &[f32::NAN], None, 25, &|| true),
            Err(FieldError::Range)
        );
    }

    /// PV-FIELD-21.1, PV-FIELD-21.3
    #[test]
    fn many_levels_give_the_lines_of_each_alone() {
        let field = grid(41, |[u, v]| {
            let value = (u * 3.0).sin() * (v * 2.0).cos() * 10.0;
            (u.hypot(v - 0.3) > 0.4).then_some(value as f32)
        });
        // Not in order, one twice, and some that no cell has.
        let levels = [3.0, -4.0, 0.0, 9.5, 3.0, -20.0, 50.0, 7.25];
        let one = |level: f32| all(&field, &[level]).lines;
        let each: Vec<Contour> = levels.into_iter().flat_map(one).collect();
        let together = all(&field, &levels);
        assert_eq!(together.lines, each);
        assert!(each.len() > 20 && !together.truncated);

        // The last levels go first when there are too many pieces.
        let pieces = |lines: &[Contour]| -> usize {
            let of = |l: &Contour| l.points.len() - usize::from(!l.closed);
            lines.iter().map(of).sum()
        };
        let limit = pieces(&one(3.0)) + pieces(&one(-4.0));
        let few = contours(&field, &slanted(), &levels, None, limit, &|| true);
        let few = few.unwrap().unwrap();
        let first: Vec<Contour> = [3.0, -4.0].into_iter().flat_map(one).collect();
        assert!(few.truncated);
        assert_eq!(few.lines, first);
    }

    /// PV-FIELD-21.5
    #[test]
    fn a_level_of_a_phase_is_met_in_every_turn() {
        let turning = |[u, v]: [f64; 2]| {
            let phase = (u * 150.0 + v * 70.0 + 180.0).rem_euclid(360.0) - 180.0;
            Some(phase as f32)
        };
        let field = grid(41, turning);
        let levels = [-180.0, -90.0, 0.0, 45.0];
        let plane = slanted();
        let found = contours(&field, &plane, &levels, Some(360.0), 100_000, &|| true);
        let found = found.unwrap().unwrap();
        // The same as of values that are moved near to one level and then have no jump beside it.
        let each = levels.into_iter().flat_map(|level| {
            let near = grid(41, |at| {
                let off = f64::from(turning(at)? - level);
                let off = off - 360.0 * (off / 360.0).round();
                (off.abs() < 90.0).then_some(level + off as f32)
            });
            all(&near, &[level]).lines
        });
        assert_eq!(found.lines, each.collect::<Vec<_>>());
        assert!(found.lines.len() >= 10, "{}", found.lines.len());
        for period in [0.0, -1.0, f32::NAN] {
            let got = contours(&field, &plane, &levels, Some(period), 9, &|| true);
            assert_eq!(got, Err(FieldError::Range));
        }
    }
}
