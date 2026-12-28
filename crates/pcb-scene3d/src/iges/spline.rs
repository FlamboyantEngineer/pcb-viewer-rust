//! B-spline curves and surfaces: values, knots put in, and parts cut out.
//!
//! Control points are kept with their weight as `[wx, wy, wz, w]`, so that rational splines need no
//! cases of their own.

use super::Vec3;
use crate::math::{Mat4, apply};

pub(super) type Weighted = [f64; 4];

/// Highest degree that is read, more than any program writes: the work grows with its square.
const MAX_DEGREE: usize = 25;

/// Whether two knots are one that counts twice.
#[expect(
    clippy::float_cmp,
    reason = "a knot that is repeated is the same number"
)]
pub(super) fn is_same(a: f64, b: f64) -> bool {
    a == b
}

pub(super) fn weighted(p: Vec3, w: f64) -> Weighted {
    [p[0] * w, p[1] * w, p[2] * w, w]
}

pub(super) fn plain([x, y, z, w]: Weighted) -> Vec3 {
    [x / w, y / w, z / w]
}

fn mix(a: Weighted, b: Weighted, t: f64) -> Weighted {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

/// A curve whose knots begin and end with `degree + 1` equal ones, so that it starts and ends in its
/// first and last control point.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Spline {
    pub knots: Knots,
    pub points: Vec<Weighted>,
}

/// The knots of one direction with their degree, before the ends are put right.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Knots {
    pub degree: usize,
    pub knots: Vec<f64>,
}

impl Knots {
    /// Knots that rise and have a degree a spline with `count` control points can have. Knots that
    /// rounding took apart become one.
    pub(super) fn new(degree: usize, mut knots: Vec<f64>, count: usize) -> Option<Self> {
        if !(1..=MAX_DEGREE).contains(&degree)
            || count <= degree
            || knots.len() != count + degree + 1
            || !knots.is_sorted()
        {
            return None;
        }
        let (start, end) = (*knots.get(degree)?, *knots.get(count)?);
        let near = 1e-9 * (end - start);
        if near <= 0.0 {
            return None;
        }
        let mut last = f64::NEG_INFINITY;
        for k in &mut knots {
            if *k - last <= near {
                *k = last;
            }
            last = *k;
        }
        // Where more than `degree` are equal the spline has a gap.
        let is_whole = (knots.chunk_by(|a, b| is_same(*a, *b)))
            .all(|same| same.len() <= degree || same[0] <= start || same[0] >= end);
        is_whole.then_some(Self { degree, knots })
    }

    /// The interval in which all functions of the basis add up to 1.
    pub(super) fn range(&self) -> (f64, f64) {
        let last = self.knots.len() - 1 - self.degree;
        (self.knots[self.degree], self.knots[last])
    }

    /// The span that `t` is in: the last knot at or before it with a longer one behind.
    fn span(&self, t: f64) -> usize {
        let last = self.knots.len() - 2 - self.degree;
        let above = self.knots.partition_point(|k| *k <= t);
        let mut span = above.saturating_sub(1).clamp(self.degree, last);
        while span > self.degree && self.knots[span] >= self.knots[span + 1] {
            span -= 1;
        }
        span
    }

    /// How often `t` stands among the knots.
    fn count(&self, t: f64) -> usize {
        self.knots.iter().filter(|k| is_same(**k, t)).count()
    }

    /// The value and the derivative at `t` of the spline with the control points `point`.
    fn evaluate(&self, t: f64, point: impl Fn(usize) -> Weighted) -> [Weighted; 2] {
        let p = self.degree;
        let span = self.span(t);
        let mut row = [[0.0; 4]; MAX_DEGREE + 1];
        for (k, slot) in row.iter_mut().take(p + 1).enumerate() {
            *slot = point(span - p + k);
        }
        let mut slope = [0.0; 4];
        for level in 1..=p {
            if level == p {
                let width = self.knots[span + 1] - self.knots[span];
                slope = std::array::from_fn(|k| (row[p][k] - row[p - 1][k]) * p as f64 / width);
            }
            for k in (level..=p).rev() {
                let from = self.knots[span - p + k];
                let to = self.knots[span + 1 + k - level];
                row[k] = mix(row[k - 1], row[k], (t - from) / (to - from));
            }
        }
        [row[p], slope]
    }

    /// Puts `t` in once. `lines` are the rows of control points that run along this direction.
    fn insert(&mut self, t: f64, lines: &mut [Vec<Weighted>]) {
        let p = self.degree;
        let span = self.span(t);
        let ratio = |i: usize| {
            let (from, to) = (self.knots[i], self.knots[i + p]);
            if t >= to {
                1.0
            } else {
                ((t - from) / (to - from)).max(0.0)
            }
        };
        for line in lines {
            let mut made = Vec::with_capacity(line.len() + 1);
            made.extend_from_slice(&line[..=span - p]);
            made.extend((span - p + 1..=span).map(|i| mix(line[i - 1], line[i], ratio(i))));
            made.extend_from_slice(&line[span..]);
            *line = made;
        }
        self.knots.insert(span + 1, t);
    }

    /// Puts in all knots of `wanted` that are missing, each as often as it stands there, and gives the control
    /// points for them. `wanted` rises and lies in the range. The work grows with the length of both alone.
    fn refine(&mut self, wanted: &[f64], points: &[Weighted]) -> Vec<Weighted> {
        let mut missing = Vec::new();
        let mut at = 0;
        for same in wanted.chunk_by(|a, b| is_same(*a, *b)) {
            at += self.knots[at..].partition_point(|k| *k < same[0]);
            let known = self.knots[at..].partition_point(|k| *k <= same[0]);
            missing.extend(same.iter().skip(known));
        }
        let (Some(first), Some(last)) = (missing.first(), missing.last()) else {
            return points.to_vec();
        };
        // From the end to the start, so that every value is still there when it is needed.
        let p = self.degree;
        let more = missing.len();
        let (low, high) = (self.span(*first), self.span(*last) + 1);
        let old = &self.knots;
        let mut knots = vec![0.0; old.len() + more];
        let mut made = vec![[0.0; 4]; points.len() + more];
        made[..=low - p].copy_from_slice(&points[..=low - p]);
        made[high - 1 + more..].copy_from_slice(&points[high - 1..]);
        knots[..=low].copy_from_slice(&old[..=low]);
        knots[high + p + more..].copy_from_slice(&old[high + p..]);
        let mut from = high + p - 1;
        let mut to = from + more;
        for t in missing.into_iter().rev() {
            while t <= old[from] && from > low {
                made[to - p - 1] = points[from - p - 1];
                knots[to] = old[from];
                from -= 1;
                to -= 1;
            }
            made[to - p - 1] = made[to - p];
            for level in 1..=p {
                let next = to - p + level;
                let rest = knots[to + level] - t;
                made[next - 1] = if rest > 0.0 {
                    let ratio = rest / (knots[to + level] - old[from - p + level]);
                    mix(made[next], made[next - 1], ratio)
                } else {
                    made[next]
                };
            }
            knots[to] = t;
            to -= 1;
        }
        self.knots = knots;
        made
    }

    /// Cuts everything outside of `from..to` off, which has to be inside the range.
    fn clip(&mut self, from: f64, to: f64, lines: &mut [Vec<Weighted>]) {
        let p = self.degree;
        for t in [from, to] {
            while self.count(t) < p {
                self.insert(t, lines);
            }
        }
        // The curve is at the control point behind the knots before `from`, and at the one before
        // the last `p` knots at `to`.
        let first = self.knots.partition_point(|k| *k <= from) - 1 - p;
        let last = self.knots.partition_point(|k| *k < to) - 1;
        for line in lines {
            line.truncate(last + 1);
            line.drain(..first);
        }
        let inner = self.knots.iter().copied().filter(|k| from < *k && *k < to);
        let ends = |t: f64| std::iter::repeat_n(t, p + 1);
        self.knots = ends(from).chain(inner).chain(ends(to)).collect();
    }

    /// Cuts off what is outside of the range and of `part`, where that is a part of it.
    fn narrow(&mut self, part: (f64, f64), lines: &mut [Vec<Weighted>]) {
        let (from, to) = self.range();
        let near = 1e-9 * (to - from);
        let snapped = |t: f64, end: f64| if (t - end).abs() <= near { end } else { t };
        let (a, b) = (snapped(part.0.max(from), from), snapped(part.1.min(to), to));
        let (a, b) = if b - a > near { (a, b) } else { (from, to) };
        self.clip(a, b, lines);
    }

    /// The knots without those that stand there more than once, inside the range.
    pub(super) fn distinct(&self) -> Vec<f64> {
        let (from, to) = self.range();
        let mut out: Vec<f64> = (self.knots.iter().copied())
            .filter(|k| (from..=to).contains(k))
            .collect();
        out.dedup();
        out
    }
}

impl Spline {
    /// The part of a spline between two parameters.
    pub(super) fn new(mut knots: Knots, points: Vec<Weighted>, range: (f64, f64)) -> Option<Self> {
        if !points.iter().all(is_sound) {
            return None;
        }
        let mut lines = [points];
        knots.narrow(range, &mut lines);
        let [points] = lines;
        (points.iter().all(is_sound)).then_some(Self { knots, points })
    }

    pub(super) fn range(&self) -> (f64, f64) {
        self.knots.range()
    }

    /// Cuts out what is between two parameters inside the range.
    pub(super) fn part(&self, from: f64, to: f64) -> Self {
        let mut knots = self.knots.clone();
        let mut lines = [self.points.clone()];
        knots.clip(from, to, &mut lines);
        let [points] = lines;
        Self { knots, points }
    }

    pub(super) fn at(&self, t: f64) -> Vec3 {
        plain(self.knots.evaluate(t, |i| self.points[i])[0])
    }

    /// The place and the derivative.
    pub(super) fn evaluate(&self, t: f64) -> [Vec3; 2] {
        let [value, slope] = self.knots.evaluate(t, |i| self.points[i]);
        let at = plain(value);
        [at, moved(at, slope, value[3])]
    }

    pub(super) fn reversed(&self) -> Self {
        let (from, to) = self.range();
        let knots = self.knots.knots.iter().rev().map(|k| from + to - k);
        Self {
            knots: Knots {
                degree: self.knots.degree,
                knots: knots.collect(),
            },
            points: self.points.iter().rev().copied().collect(),
        }
    }

    pub(super) fn transform(&mut self, m: &Mat4) {
        for p in &mut self.points {
            *p = weighted(apply(m, plain(*p)), p[3]);
        }
    }

    /// The same curve with a higher degree, by raising each of its Bézier pieces.
    fn raised(&self, degree: usize) -> Self {
        let mut out = self.clone();
        while out.knots.degree < degree {
            out = out.raised_once();
        }
        out
    }

    fn raised_once(&self) -> Self {
        let p = self.knots.degree;
        let mut knots = self.knots.clone();
        let distinct = knots.distinct();
        let every = distinct.iter().flat_map(|t| std::iter::repeat_n(*t, p));
        let every: Vec<f64> = every.collect();
        let points = knots.refine(&every, &self.points);
        let mut raised = vec![points[0]];
        for piece in points.windows(p + 1).step_by(p) {
            for i in 1..=p + 1 {
                let t = i as f64 / (p + 1) as f64;
                let own = piece.get(i);
                raised.push(own.map_or(piece[p], |own| mix(*own, piece[i - 1], t)));
            }
        }
        let last = distinct.len() - 1;
        let knots = (distinct.iter().enumerate()).flat_map(|(i, t)| {
            let ends = usize::from(i == 0 || i == last);
            std::iter::repeat_n(*t, p + 1 + ends)
        });
        Self {
            knots: Knots {
                degree: p + 1,
                knots: knots.collect(),
            },
            points: raised,
        }
    }

    /// The same curve with these knots put in where it does not have them.
    fn refined(mut self, wanted: &[f64]) -> Self {
        self.points = self.knots.refine(wanted, &self.points);
        self
    }

    /// The same curve with the parameters `0..1`.
    fn unit(mut self) -> Self {
        let (from, to) = self.range();
        // Rounded, so that the knots of two curves in the same places are equal.
        for k in &mut self.knots.knots {
            *k = ((*k - from) / (to - from) * 1e12).round() / 1e12;
        }
        self
    }
}

/// The derivative of a place from that of its weighted form.
fn moved(at: Vec3, slope: Weighted, weight: f64) -> Vec3 {
    std::array::from_fn(|k| (slope[k] - at[k] * slope[3]) / weight)
}

fn is_sound(p: &Weighted) -> bool {
    p.iter().all(|v| v.is_finite()) && p[3] > 1e-12
}

/// A surface; the first direction runs from row to row, the second along a row.
#[derive(Debug, Clone)]
pub(crate) struct SplineSurface {
    pub u: Knots,
    pub v: Knots,
    pub rows: Vec<Vec<Weighted>>,
}

fn turned(rows: &[Vec<Weighted>]) -> Vec<Vec<Weighted>> {
    let across = rows.first().map_or(0, Vec::len);
    let column = |i: usize| rows.iter().map(|r| r[i]).collect();
    (0..across).map(column).collect()
}

impl SplineSurface {
    /// The part of a surface between two parameters of each direction.
    pub(super) fn new(
        mut u: Knots,
        mut v: Knots,
        rows: Vec<Vec<Weighted>>,
        ranges: [(f64, f64); 2],
    ) -> Option<Self> {
        if !rows.iter().flatten().all(is_sound) {
            return None;
        }
        let mut rows = rows;
        v.narrow(ranges[1], &mut rows);
        let mut columns = turned(&rows);
        u.narrow(ranges[0], &mut columns);
        let rows = turned(&columns);
        (rows.iter().flatten().all(is_sound)).then_some(Self { u, v, rows })
    }

    /// The surface of straight lines from one curve to another, which are its second direction.
    pub(super) fn ruled(a: &Spline, b: &Spline) -> Self {
        let degree = a.knots.degree.max(b.knots.degree);
        let [a, b] = [a, b].map(|c| c.raised(degree).unit());
        let (first, second) = (&a.knots.knots, &b.knots.knots);
        let mut all: Vec<f64> = Vec::with_capacity(first.len());
        let (mut i, mut j) = (0, 0);
        // Each knot as often as the curve has it that has it more often.
        while let (Some(x), Some(y)) = (first.get(i), second.get(j)) {
            all.push(x.min(*y));
            i += usize::from(x <= y);
            j += usize::from(y <= x);
        }
        let [a, b] = [a, b].map(|c| c.refined(&all));
        let rows = (a.points.iter().zip(&b.points)).map(|(p, q)| vec![*p, *q]);
        Self {
            rows: rows.collect(),
            u: a.knots,
            v: Knots {
                degree: 1,
                knots: vec![0.0, 0.0, 1.0, 1.0],
            },
        }
    }

    /// The place and the derivatives in both directions.
    pub(super) fn evaluate(&self, u: f64, v: f64) -> [Vec3; 3] {
        let p = self.u.degree;
        let span = self.u.span(u);
        let mut values = [[0.0; 4]; MAX_DEGREE + 1];
        let mut slopes = [[0.0; 4]; MAX_DEGREE + 1];
        for k in 0..=p {
            let row = &self.rows[span - p + k];
            [values[k], slopes[k]] = self.v.evaluate(v, |i| row[i]);
        }
        let [value, along_u] = self.u.evaluate(u, |i| values[i + p - span]);
        let [along_v, _] = self.u.evaluate(u, |i| slopes[i + p - span]);
        let at = plain(value);
        [
            at,
            moved(at, along_u, value[3]),
            moved(at, along_v, value[3]),
        ]
    }

    /// The curve along its first direction at the start or end of the second one.
    pub(super) fn row_edge(&self, is_end: bool) -> Spline {
        let pick = |r: &Vec<Weighted>| if is_end { r[r.len() - 1] } else { r[0] };
        Spline {
            knots: self.u.clone(),
            points: self.rows.iter().map(pick).collect(),
        }
    }

    /// The curve along its second direction at the start or end of the first one.
    pub(super) fn column_edge(&self, is_end: bool) -> Spline {
        let row = if is_end { self.rows.len() - 1 } else { 0 };
        Spline {
            knots: self.v.clone(),
            points: self.rows[row].clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{length, sub};

    fn spline(degree: usize, knots: &[f64], points: &[Weighted]) -> Spline {
        let knots = Knots::new(degree, knots.to_vec(), points.len()).unwrap();
        let range = knots.range();
        Spline::new(knots, points.to_vec(), range).unwrap()
    }

    fn sample() -> Spline {
        let at = |x: f64, y: f64, z: f64, w: f64| weighted([x, y, z], w);
        spline(
            3,
            &[0.0, 0.5, 1.0, 2.0, 2.5, 4.0, 4.0, 5.0, 6.0, 7.0],
            &[
                at(0.0, 0.0, 0.0, 1.0),
                at(1.0, 2.0, 0.0, 2.0),
                at(3.0, 2.0, 1.0, 1.0),
                at(4.0, 0.0, 1.0, 0.5),
                at(6.0, 1.0, 0.0, 1.0),
                at(7.0, 3.0, 2.0, 1.5),
            ],
        )
    }

    fn near(a: Vec3, b: Vec3) {
        assert!(length(sub(a, b)) < 1e-9, "{a:?} {b:?}");
    }

    /// The knots at the ends, a cut and a higher degree leave the curve where it is.
    #[test]
    fn a_curve_keeps_its_shape() {
        let curve = sample();
        assert_eq!(curve.range(), (2.0, 4.0));
        assert_eq!(curve.at(2.0), plain(curve.points[0]));
        let part = curve.part(2.2, 3.7);
        let high = curve.raised(5);
        assert_eq!(high.knots.knots.len(), high.points.len() + 6);
        let back = curve.reversed();
        for i in 0..=15 {
            let t = 2.2 + f64::from(i) * 0.1;
            near(curve.at(t), part.at(t));
            near(curve.at(t), high.at(t));
            near(curve.at(t), back.at(6.0 - t));
            let [_, slope] = curve.evaluate(t);
            let step = sub(curve.at(t + 1e-6), curve.at(t - 1e-6));
            assert!(length(sub(slope, step.map(|v| v / 2e-6))) < 1e-3, "{t}");
        }
    }

    /// Knots put in together give what they give one after the other.
    #[test]
    fn many_knots_are_put_in_at_once() {
        let curve = sample();
        let (from, to) = curve.range();
        let mut wanted = vec![from; 4];
        wanted.extend([2.1, 2.1, 2.5, 2.5, 2.5, 3.0, 3.3, 3.9]);
        wanted.extend([to; 4]);
        for wanted in [&wanted[..], &wanted[..4], &wanted[3..6], &[], &[2.5]] {
            let many = curve.clone().refined(wanted);
            let mut knots = curve.knots.clone();
            let mut lines = [curve.points.clone()];
            for same in wanted.chunk_by(|a, b| is_same(*a, *b)) {
                while knots.count(same[0]) < same.len() {
                    knots.insert(same[0], &mut lines);
                }
            }
            assert_eq!(many.knots, knots);
            assert_eq!(many.points.len(), lines[0].len());
            for (a, b) in many.points.iter().zip(&lines[0]) {
                near(plain(*a), plain(*b));
            }
        }
    }

    #[test]
    fn a_ruled_surface_meets_both_curves() {
        let a = sample();
        let b = spline(
            1,
            &[0.0, 0.0, 1.0, 1.0],
            &[
                weighted([0.0, 0.0, 9.0], 1.0),
                weighted([8.0, 0.0, 9.0], 1.0),
            ],
        );
        let surface = SplineSurface::ruled(&a, &b);
        for i in 0..=10 {
            let t = f64::from(i) / 10.0;
            near(surface.evaluate(t, 0.0)[0], a.at(2.0 + 2.0 * t));
            near(surface.evaluate(t, 1.0)[0], b.at(t));
            near(surface.row_edge(true).at(t), b.at(t));
        }
        near(surface.column_edge(true).at(1.0), b.at(1.0));
    }

    #[test]
    fn knots_that_no_spline_has_are_refused() {
        for (degree, knots, count) in [
            (0, vec![0.0, 1.0], 1),
            (1, vec![0.0, 0.0, 1.0], 2),
            (1, vec![0.0, 1.0, 0.5, 2.0], 2),
            (1, vec![1.0; 4], 2),
            (3, vec![0.0, 0.0, 1.0, 1.0], 2),
        ] {
            assert!(Knots::new(degree, knots, count).is_none());
        }
    }
}
