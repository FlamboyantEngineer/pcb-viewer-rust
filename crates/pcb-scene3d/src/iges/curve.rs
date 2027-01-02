//! Curves in space: what the edges of a face run along.

use std::f64::consts::{PI, TAU};

use super::spline::{Knots, Spline, Weighted, plain, weighted};
use super::{Vec3, distance};
use crate::math::{Mat4, add, apply, cross, direction, dot, length, lerp, normalize, scaled, sub};

/// How far a curve may be from the simpler one that replaces it, millimetres.
pub(super) const SAME_MM: f64 = 1e-6;

/// Points of a full circle that are looked at.
const ROUND: f64 = 24.0;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Curve {
    Line([Vec3; 2]),
    Arc(Arc),
    Spline(Spline),
}

/// Part of a circle or ellipse: `center + cos(t) x + sin(t) y`, with `x` and `y` at right angles, from
/// `from` to a greater `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Arc {
    pub center: Vec3,
    pub x: Vec3,
    pub y: Vec3,
    pub from: f64,
    pub to: f64,
}

impl Arc {
    fn at(&self, t: f64) -> Vec3 {
        let (s, c) = t.sin_cos();
        std::array::from_fn(|k| self.center[k] + c * self.x[k] + s * self.y[k])
    }

    /// The radius of a circle.
    pub(super) fn radius(&self) -> Option<f64> {
        let (a, b) = (length(self.x), length(self.y));
        ((a - b).abs() <= SAME_MM).then_some(f64::midpoint(a, b))
    }

    pub(super) fn axis(&self) -> Vec3 {
        normalize(cross(self.x, self.y))
    }

    /// As a rational spline of quarters.
    fn spline(&self) -> Option<Spline> {
        let turn = self.to - self.from;
        let pieces = (turn / (PI / 2.0) - 1e-9).ceil().max(1.0);
        let half = turn / pieces / 2.0;
        let mut points = vec![weighted(self.at(self.from), 1.0)];
        let mut knots = vec![self.from; 3];
        for i in 0..pieces as usize {
            let t = self.from + 2.0 * half * i as f64;
            // Where the tangents of a piece meet.
            let out = sub(self.at(t + half), self.center);
            let corner = add(self.center, scaled(out, 1.0 / half.cos()));
            points.push(weighted(corner, half.cos()));
            points.push(weighted(self.at(t + 2.0 * half), 1.0));
            knots.extend([t + 2.0 * half; 2]);
        }
        knots.push(self.to);
        let end = knots.len() - 3;
        knots[end..].fill(self.to);
        let knots = Knots::new(2, knots, points.len())?;
        Spline::new(knots, points, (self.from, self.to))
    }
}

impl Curve {
    pub(super) fn range(&self) -> (f64, f64) {
        match self {
            Self::Line(_) => (0.0, 1.0),
            Self::Arc(a) => (a.from, a.to),
            Self::Spline(s) => s.range(),
        }
    }

    pub(super) fn at(&self, t: f64) -> Vec3 {
        match self {
            Self::Line([a, b]) => lerp(*a, *b, t),
            Self::Arc(a) => a.at(t),
            Self::Spline(s) => s.at(t),
        }
    }

    pub(super) fn slope(&self, t: f64) -> Vec3 {
        match self {
            Self::Line([a, b]) => sub(*b, *a),
            Self::Arc(a) => {
                let (s, c) = t.sin_cos();
                std::array::from_fn(|k| c * a.y[k] - s * a.x[k])
            }
            Self::Spline(s) => s.evaluate(t)[1],
        }
    }

    pub(super) fn ends(&self) -> [Vec3; 2] {
        let (from, to) = self.range();
        [self.at(from), self.at(to)]
    }

    pub(super) fn is_closed(&self) -> bool {
        let [a, b] = self.ends();
        distance(a, b) <= SAME_MM
    }

    pub(super) fn middle(&self) -> Vec3 {
        let (from, to) = self.range();
        self.at(f64::midpoint(from, to))
    }

    pub(super) fn reversed(&self) -> Self {
        match self {
            Self::Line([a, b]) => Self::Line([*b, *a]),
            Self::Arc(a) => Self::Arc(Arc {
                y: a.y.map(|v| -v),
                from: -a.to,
                to: -a.from,
                ..*a
            }),
            Self::Spline(s) => Self::Spline(s.reversed()),
        }
    }

    /// Moves, turns, mirrors and scales it, the latter alike in all directions.
    pub(super) fn transform(&mut self, m: &Mat4) {
        match self {
            Self::Line(ends) => *ends = ends.map(|p| apply(m, p)),
            Self::Arc(a) => {
                a.center = apply(m, a.center);
                a.x = direction(m, a.x);
                a.y = direction(m, a.y);
            }
            Self::Spline(s) => s.transform(m),
        }
    }

    /// The two parts before and behind a parameter inside the range.
    pub(super) fn split(&self, t: f64) -> [Self; 2] {
        match self {
            Self::Line([a, b]) => {
                let p = lerp(*a, *b, t);
                [Self::Line([*a, p]), Self::Line([p, *b])]
            }
            Self::Arc(a) => [
                Self::Arc(Arc { to: t, ..*a }),
                Self::Arc(Arc { from: t, ..*a }),
            ],
            Self::Spline(s) => {
                let (from, to) = s.range();
                [Self::Spline(s.part(from, t)), Self::Spline(s.part(t, to))]
            }
        }
    }

    /// Parameters from one end to the other, close enough to show where the curve goes.
    pub(super) fn steps(&self) -> Vec<f64> {
        let (from, to) = self.range();
        let even = |from: f64, to: f64, n: usize| {
            (0..n).map(move |i| from + (to - from) * i as f64 / n as f64)
        };
        let mut out: Vec<f64> = match self {
            Self::Line(_) => even(from, to, 8).collect(),
            Self::Arc(_) => even(
                from,
                to,
                ((to - from) / TAU * ROUND).ceil().max(4.0) as usize,
            )
            .collect(),
            Self::Spline(s) => {
                let each = (s.knots.degree * 2).clamp(4, 12);
                let knots = s.knots.distinct();
                (knots.windows(2))
                    .flat_map(|w| even(w[0], w[1], each))
                    .collect()
            }
        };
        out.push(to);
        out
    }

    /// Whether all of the curve is farther than `reach` from `p`, as far as that takes no search. `false` says nothing.
    pub(super) fn is_clear_of(&self, p: Vec3, reach: f64) -> bool {
        let Self::Arc(arc) = self else {
            return false;
        };
        let Some(radius) = arc.radius() else {
            return false;
        };
        // An arc with slanted axes is part of an ellipse.
        if dot(arc.x, arc.y).abs() > SAME_MM * radius {
            return false;
        }
        let to = sub(p, arc.center);
        let height = dot(to, arc.axis());
        let beside = (dot(to, to) - height * height).max(0.0).sqrt();
        // The axes may be off by as much as the same point is.
        height.hypot(beside - radius) > reach + 4.0 * SAME_MM
    }

    /// The parameter of the point nearest to `p`, and how far that is. `samples` are the points at
    /// [`Self::steps`].
    pub(super) fn nearest(&self, p: Vec3, samples: &[(f64, Vec3)]) -> (f64, f64) {
        if let Self::Line([a, b]) = self {
            let along = sub(*b, *a);
            let size = dot(along, along);
            let t = if size > 0.0 {
                (dot(sub(p, *a), along) / size).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return (t, distance(self.at(t), p));
        }
        let place = (0..samples.len())
            .min_by(|i, j| distance(samples[*i].1, p).total_cmp(&distance(samples[*j].1, p)));
        let Some(place) = place else {
            return (0.0, f64::INFINITY);
        };
        let mut low = samples[place.saturating_sub(1)].0;
        let mut high = samples[(place + 1).min(samples.len() - 1)].0;
        // Between its neighbours the distance has one minimum.
        for _ in 0..60 {
            let third = (high - low) / 3.0;
            let (a, b) = (low + third, high - third);
            if distance(self.at(a), p) < distance(self.at(b), p) {
                high = b;
            } else {
                low = a;
            }
        }
        let t = f64::midpoint(low, high);
        let (t, at) = [(t, self.at(t)), samples[place]]
            .into_iter()
            .min_by(|a, b| distance(a.1, p).total_cmp(&distance(b.1, p)))
            .unwrap_or(samples[place]);
        (t, distance(at, p))
    }

    /// Lines, circles and polylines that are written as splines as what they are.
    pub(super) fn simplified(self) -> Vec<Self> {
        let Self::Spline(s) = &self else {
            return vec![self];
        };
        if s.knots.degree == 1 {
            let points: Vec<Vec3> = s.points.iter().map(|p| plain(*p)).collect();
            return polyline(&points);
        }
        if let Some(line) = straight(s) {
            return vec![line];
        }
        match circle(s) {
            Some(arc) => vec![Self::Arc(arc)],
            None => vec![self],
        }
    }

    pub(super) fn spline(&self) -> Option<Spline> {
        match self {
            Self::Line(ends) => {
                let points: Vec<Weighted> = ends.iter().map(|p| weighted(*p, 1.0)).collect();
                Spline::new(
                    Knots::new(1, vec![0.0, 0.0, 1.0, 1.0], 2)?,
                    points,
                    (0.0, 1.0),
                )
            }
            Self::Arc(a) => a.spline(),
            Self::Spline(s) => Some(s.clone()),
        }
    }
}

/// The lines between points, those in one direction as one.
pub(super) fn polyline(points: &[Vec3]) -> Vec<Curve> {
    let mut out: Vec<[Vec3; 2]> = Vec::new();
    for w in points.windows(2) {
        if distance(w[0], w[1]) <= SAME_MM {
            continue;
        }
        if let Some(last) = out.last_mut()
            && is_between(last[0], last[1], w[1])
        {
            last[1] = w[1];
        } else {
            out.push([out.last().map_or(w[0], |l| l[1]), w[1]]);
        }
    }
    out.into_iter().map(Curve::Line).collect()
}

/// Whether `p` is on the straight way from `a` to `b`.
fn is_between(a: Vec3, p: Vec3, b: Vec3) -> bool {
    let along = sub(b, a);
    let size = dot(along, along);
    let t = dot(sub(p, a), along) / size;
    size > 0.0 && (0.0..=1.0).contains(&t) && distance(lerp(a, b, t), p) <= SAME_MM
}

fn straight(s: &Spline) -> Option<Curve> {
    let points: Vec<Vec3> = s.points.iter().map(|p| plain(*p)).collect();
    let (a, b) = (*points.first()?, *points.last()?);
    if distance(a, b) <= SAME_MM || !points.iter().all(|p| is_between(a, *p, b)) {
        return None;
    }
    // Control points that go back and forth would run over the same line twice.
    let along = sub(b, a);
    let goes_on = points
        .windows(2)
        .all(|w| dot(sub(w[1], w[0]), along) >= 0.0);
    goes_on.then_some(Curve::Line([a, b]))
}

fn circle(s: &Spline) -> Option<Arc> {
    let (from, to) = s.range();
    let at = |i: u32| s.at(from + (to - from) * f64::from(i) / 3.0);
    let [a, b, c] = [at(0), at(1), at(2)];
    // The centre of the circle through three points.
    let (p, q) = (sub(b, a), sub(c, a));
    let n = cross(p, q);
    let size = dot(n, n);
    if size.sqrt() <= SAME_MM * SAME_MM {
        return None;
    }
    let out = add(
        scaled(cross(q, n), dot(p, p)),
        scaled(cross(n, p), dot(q, q)),
    );
    let center = add(a, scaled(out, 0.5 / size));
    let radius = distance(center, a);
    if !radius.is_finite() || radius > 1e4 {
        return None;
    }
    let axis = normalize(n);
    let x = normalize(sub(a, center));
    let y = cross(axis, x);
    let angle = |p: Vec3| {
        let d = sub(p, center);
        dot(d, y).atan2(dot(d, x))
    };
    let mut turn = 0.0;
    let mut last = 0.0;
    let knots = s.knots.distinct();
    for w in knots.windows(2) {
        for i in 1..=8 {
            let p = s.at(w[0] + (w[1] - w[0]) * f64::from(i) / 8.0);
            let d = sub(p, center);
            if (length(d) - radius).abs() > SAME_MM || dot(d, axis).abs() > SAME_MM {
                return None;
            }
            let next = angle(p);
            let step = (next - last + PI).rem_euclid(TAU) - PI;
            if step <= 0.0 {
                return None;
            }
            turn += step;
            last = next;
        }
    }
    if (turn - TAU).abs() * radius <= SAME_MM {
        turn = TAU;
    }
    (turn <= TAU).then(|| Arc {
        center,
        x: scaled(x, radius),
        y: scaled(y, radius),
        from: 0.0,
        to: turn,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arc(from: f64, to: f64) -> Arc {
        Arc {
            center: [1.0, 2.0, 3.0],
            x: [2.0, 0.0, 0.0],
            y: [0.0, 0.0, 2.0],
            from,
            to,
        }
    }

    fn samples(c: &Curve) -> Vec<(f64, Vec3)> {
        c.steps().into_iter().map(|t| (t, c.at(t))).collect()
    }

    /// What is left out of the search for the nearest point is never near.
    #[test]
    fn a_point_that_an_arc_is_clear_of_is_far_from_it() {
        let reach = 0.02;
        let own = Curve::Arc(arc(0.3, 4.0));
        let samples = samples(&own);
        let mut clear = 0;
        for i in 0..720 {
            let t = f64::from(i) * 0.1;
            let away = 2.0 + 0.03 * (t * 7.0).sin();
            let p = [
                1.0 + away * t.cos(),
                2.0 + 0.03 * (t * 3.0).cos(),
                3.0 + away * t.sin(),
            ];
            let (_, off) = own.nearest(p, &samples);
            if own.is_clear_of(p, reach) {
                clear += 1;
                assert!(off > reach, "{p:?} is {off} from the arc");
            }
        }
        assert!(clear > 200, "{clear}");
        // Nothing is said of an ellipse, a slanted one among them, or of a line.
        let far = [90.0, 90.0, 90.0];
        let wide = Arc {
            y: [0.0, 0.0, 3.0],
            ..arc(0.3, 4.0)
        };
        let slanted = Arc {
            y: [1.2, 0.0, 1.6],
            ..arc(0.3, 4.0)
        };
        let line = Curve::Line([[0.0; 3], [1.0; 3]]);
        for curve in [Curve::Arc(wide), Curve::Arc(slanted), line] {
            assert!(!curve.is_clear_of(far, reach), "{curve:?}");
        }
    }

    /// PV-IGES-3.3: a circle comes back from its rational spline.
    #[test]
    fn a_spline_that_is_a_circle_becomes_one() {
        for (from, to) in [(0.0, TAU), (0.3, 1.2), (-1.0, 3.0)] {
            let own = Curve::Arc(arc(from, to));
            let spline = Curve::Spline(own.spline().unwrap());
            let made = spline.clone().simplified();
            let [Curve::Arc(found)] = made.as_slice() else {
                panic!("{made:?}");
            };
            assert!((found.to - found.from - (to - from)).abs() < 1e-9);
            assert!((found.radius().unwrap() - 2.0).abs() < 1e-9);
            for (a, b) in [(own.ends(), made[0].ends()), (own.ends(), spline.ends())] {
                assert!(distance(a[0], b[0]) < 1e-9 && distance(a[1], b[1]) < 1e-9);
            }
            assert!(distance(own.middle(), made[0].middle()) < 1e-9);
        }
        let ellipse = Arc {
            y: [0.0, 0.0, 1.0],
            ..arc(0.0, 2.0)
        };
        let spline = Curve::Spline(Curve::Arc(ellipse).spline().unwrap());
        assert_eq!(spline.clone().simplified(), [spline]);
    }

    /// PV-IGES-3.3
    #[test]
    fn straight_splines_become_lines() {
        let of = |degree: usize, points: &[Vec3]| {
            let ends = |t: f64| std::iter::repeat_n(t, degree + 1);
            let inner = (1..points.len() - degree).map(|i| i as f64);
            let end = (points.len() - degree) as f64;
            let knots = ends(0.0).chain(inner).chain(ends(end)).collect();
            let knots = Knots::new(degree, knots, points.len()).unwrap();
            let points = points.iter().map(|p| weighted(*p, 1.0)).collect();
            Curve::Spline(Spline::new(knots, points, (0.0, end)).unwrap()).simplified()
        };
        let on = |x: f64| [x, 2.0 * x, 0.0];
        let whole = [Curve::Line([on(0.0), on(4.0)])];
        assert_eq!(of(3, &[on(0.0), on(1.0), on(2.5), on(4.0)]), whole);
        assert_eq!(of(1, &[on(0.0), on(1.0), on(4.0)]), whole);
        let corner = of(1, &[on(0.0), on(1.0), [0.0, 5.0, 0.0]]);
        assert_eq!(corner.len(), 2);
        assert!(matches!(
            of(2, &[on(0.0), [1.0, 0.0, 1.0], on(4.0)])[..],
            [Curve::Spline(_)]
        ));
    }

    #[test]
    fn parts_and_the_way_back_meet() {
        for curve in [
            Curve::Line([[0.0; 3], [3.0, 4.0, 0.0]]),
            Curve::Arc(arc(0.5, 3.0)),
            Curve::Spline(arc(0.5, 3.0).spline().unwrap()),
        ] {
            let (from, to) = curve.range();
            let t = from + 0.3 * (to - from);
            let p = curve.at(t);
            let (found, off) = curve.nearest(p, &samples(&curve));
            assert!((found - t).abs() < 1e-6 && off < 1e-9, "{found} {t} {off}");
            let [a, b] = curve.split(t);
            assert!(distance(a.ends()[1], p) < 1e-9 && distance(b.ends()[0], p) < 1e-9);
            assert_eq!(b.ends()[1], curve.ends()[1]);
            let back = curve.reversed();
            assert!(distance(back.ends()[0], curve.ends()[1]) < 1e-9);
            assert!(distance(back.middle(), curve.middle()) < 1e-9);
        }
    }
}
