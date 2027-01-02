//! The part of its curve that an edge takes: an `EDGE_CURVE` can lie on a spline or polyline that goes on
//! beyond its vertices, or on a closed one that starts elsewhere.

use truck_geometry::prelude::*;
use truck_geotrait::SPHint1D;

use super::geometry::Curve;

/// A curve between two of its parameters. `to` is not above `from` where the part runs through the seam
/// of a closed curve.
#[derive(Debug, Clone)]
pub(super) struct Part {
    pub curve: Curve,
    from: f64,
    to: f64,
}

/// The parameters that a spline is there for. Knots of one that is not clamped extend past them. Out
/// there a rational basis can have zero weight and give a point that is not finite.
pub(super) fn active(knots: &[f64], degree: usize) -> (f64, f64) {
    (knots[degree], knots[knots.len() - 1 - degree])
}

/// The parameters for which a curve is drawn.
pub(super) fn range(curve: &Curve) -> (f64, f64) {
    match curve {
        Curve::BSplineCurve(c) => active(c.knot_vec(), c.degree()),
        Curve::NurbsCurve(c) => active(c.knot_vec(), c.degree()),
        Curve::Line(_) | Curve::Polyline(_) | Curve::Conic(_) => curve.range_tuple(),
    }
}

impl Part {
    pub(super) fn whole(curve: Curve) -> Self {
        let (from, to) = range(&curve);
        Self { curve, from, to }
    }

    /// The part between two points. A line and a conic end there already. A curve that does not meet
    /// both points in this order is taken whole, or not at all when it `must_meet` them.
    pub(super) fn between(curve: Curve, ends: [Point3; 2], must_meet: bool) -> Option<Self> {
        if matches!(curve, Curve::Line(_) | Curve::Conic(_)) {
            return Some(Self::whole(curve));
        }
        match places(&curve, ends) {
            Some((from, to)) => Some(Self { curve, from, to }),
            None if must_meet => None,
            None => Some(Self::whole(curve)),
        }
    }

    /// Its parameters in one or two pieces, each from start to end.
    pub(super) fn pieces(&self) -> impl Iterator<Item = (f64, f64)> {
        let (from, to) = (self.from, self.to);
        let (start, end) = range(&self.curve);
        let pieces = if from < to {
            [Some((from, to)), None]
        } else {
            [Some((from, end)), Some((start, to))]
        };
        pieces.into_iter().flatten().filter(|(a, b)| a < b)
    }
}

/// How near to a vertex a curve has to come, as a share of how far from it the curve ends.
const NEAREST: f64 = 1e-2;

/// Where a curve meets two points, the second after the first or across the seam.
fn places(curve: &Curve, [from, to]: [Point3; 2]) -> Option<(f64, f64)> {
    let (start, end) = range(curve);
    let near = 1e-3 * from.distance(to) + TOLERANCE;
    let away = |t: f64, p: Point3| curve.subs(t).distance(p);
    let place = |p: Point3, own_end: f64| {
        let without = away(own_end, p);
        if without <= TOLERANCE {
            return Some(own_end);
        }
        let all = SPHint1D::Range(start, end);
        let found = curve.search_nearest_parameter(p, all, 100);
        let t = found.filter(|t| t.is_finite())?.clamp(start, end);
        // A vertex can be a little off its curve. To end next to it is still better than to go on far past it.
        (away(t, p) <= near.max(NEAREST * without)).then_some(t)
    };
    let (a, b) = (place(from, start)?, place(to, end)?);
    let is_closed = || curve.subs(start).distance(curve.subs(end)) <= TOLERANCE;
    (a < b || is_closed()).then_some((a, b))
}
