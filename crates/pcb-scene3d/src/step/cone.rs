//! Cones up to their tip, where the angle means nothing.
//!
//! A `CONICAL_SURFACE` is given by a circle anywhere on it, and a file can bound a face around the
//! tip by one circle alone. The mesher then fills the face to the end of the range of the surface,
//! which must so be the tip: with a range that starts at the given circle it makes a collar on the
//! wrong side of it. The parameters of a point are computed here, since the search of the geometry
//! library divides by the distance from the axis.

use std::f64::consts::{PI, TAU};

use truck_geometry::prelude::*;
use truck_geotrait::SPHint2D;

use super::geometry::{Cone, Curve};
use super::poles::{self, End};

/// Furthest tip, in millimetres or radii of the given circle. A narrower cone is meshed as it is
/// given: no face of a component reaches that tip.
const MAX_SLENDERNESS: f64 = 1e6;

/// Gives the cone of a face the range from its tip along the side the face is on, where the face
/// can reach the tip, and tells where that is. `edges` are the edges of its boundaries in space, and
/// `is_joined` whether one of them is used twice: such a seam leads from one boundary to the other,
/// or to the tip itself.
pub(super) fn start_at_tip<'a>(
    cone: &mut Cone,
    edges: impl Iterator<Item = &'a Curve>,
    is_joined: bool,
) -> Option<Point3> {
    let side = *cone.entity().entity_curve();
    let along = side.1 - side.0;
    let to_tip = -side.0.x / along.x;
    if !to_tip.is_finite() || to_tip.abs() > MAX_SLENDERNESS * side.0.x.abs().max(1.0) {
        return None;
    }
    let inverse = cone.transform().inverse_transform()?;
    // Exactly on the axis, for the mesher to see that all angles meet there.
    let tip = Point3::new(0.0, 0.0, side.0.z + along.z * to_tip);
    let mut height = 0.0;
    let mut is_at_tip = false;
    for edge in edges {
        let (start, end) = edge.range_tuple();
        for t in [start, start.midpoint(end), end] {
            let from_tip = inverse.transform_point(edge.subs(t)) - tip;
            height += from_tip.z;
            is_at_tip |= from_tip.so_small();
        }
    }
    if is_joined && !is_at_tip {
        return None;
    }
    let side = if height < 0.0 {
        Line(tip - along, tip)
    } else {
        Line(tip, tip + along)
    };
    let turned = RevolutedCurve::by_revolution(side, Point3::origin(), Vector3::unit_z());
    let mut out = Processor::new(turned).transformed(*cone.transform());
    if out.orientation() != cone.orientation() {
        out.invert();
    }
    *cone = out;
    Some(cone.transform().transform_point(tip))
}

/// Whether the range of a cone ends at its tip.
pub(super) fn has_tip(cone: &Cone) -> bool {
    let side = cone.entity().entity_curve();
    is_tip(side.0) || is_tip(side.1)
}

fn is_tip(p: Point3) -> bool {
    p.x == 0.0 && p.y == 0.0
}

/// The parameters of the point next to `point` on a cone that [`has_tip`], on the side of its range.
/// At the tip the angle is that of the `hint`.
pub(super) fn parameters(cone: &Cone, point: Point3, hint: SPHint2D) -> Option<(f64, f64)> {
    let at = cone.transform().inverse_transform()?.transform_point(point);
    let side = cone.entity().entity_curve();
    let along = side.1 - side.0;
    // Beyond the tip the line is on the other side of the axis from the point it is turned to.
    let is_beyond = side.0.x + side.1.x < 0.0;
    let from_axis = at.x.hypot(at.y);
    let x = if is_beyond { -from_axis } else { from_axis };
    let t = Vector3::new(x - side.0.x, 0.0, at.z - side.0.z).dot(along) / along.magnitude2();
    if from_axis.so_small() {
        let end = if is_tip(side.0) {
            End::Front
        } else {
            End::Back
        };
        let found = poles::parameters(end, t, cone.orientation(), hint);
        return t.is_finite().then_some(found);
    }
    let angle = (at.y.atan2(at.x) + if is_beyond { PI } else { 0.0 }).rem_euclid(TAU);
    let found = if cone.orientation() {
        (t, angle)
    } else {
        (angle, t)
    };
    (found.0.is_finite() && found.1.is_finite()).then_some(found)
}
