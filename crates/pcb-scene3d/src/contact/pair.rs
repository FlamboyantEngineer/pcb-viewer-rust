//! The answer for two bodies.

use std::ops::ControlFlow;

use crate::math::{Mat4, dot, rigid_inverse, sub};
use crate::nearest::{Nearest, nearest_within, pairs_within};

use super::geometry::{Shell, placed_box};
use super::overlap::{Overlap, crossing, is_rigid, overlap, within_corner};
use super::patch::{Facing, Near, Placed, add, area, contacts, facing, scaled, shared};
use super::{Class, Geometry, PairResult, Reason, Settings, V3};

/// Pieces of the line in which two surfaces cross that a result keeps.
const CROSSINGS: usize = 20_000;
/// Surfaces no farther apart than this meet, millimetres: positions are not known better.
const MEETING: f64 = 1e-6;

/// The box that two boxes share, `None` when they are apart.
fn common((a, b): (V3, V3), (c, d): (V3, V3)) -> Option<(V3, V3)> {
    let low: V3 = std::array::from_fn(|i| a[i].max(c[i]));
    let high: V3 = std::array::from_fn(|i| b[i].min(d[i]));
    (0..3).all(|i| low[i] <= high[i]).then_some((low, high))
}

/// Checks two bodies on their own, each moved by a matrix that turns and moves only. In the result
/// they are the bodies 0 and 1, with revision 0. `None` when a matrix or a setting cannot be used.
///
/// The distance is found however far they are apart.
pub fn check_pair(
    a: &Geometry,
    at_a: &Mat4,
    b: &Geometry,
    at_b: &Mat4,
    settings: &Settings,
) -> Option<PairResult> {
    if !(is_rigid(at_a) && is_rigid(at_b) && settings.is_valid()) {
        return None;
    }
    let (from_a, from_b) = (rigid_inverse(at_a), rigid_inverse(at_b));
    let placed = |id, geometry, pose, inverse| Placed {
        id,
        revision: 0,
        geometry,
        pose,
        inverse,
    };
    check(
        placed(0, a, at_a, &from_a),
        placed(1, b, at_b, &from_b),
        settings,
        &|| true,
    )
}

/// What the triangles near each other tell.
#[derive(Default)]
struct Evidence {
    near: Vec<Near>,
    /// The deepest crossing of flat faces.
    depth: f64,
    /// The deepest crossing of all, and a place in the corner it makes.
    corner: Option<(f64, V3)>,
    crossing: Vec<[V3; 2]>,
    /// How far round surfaces that cross may be off.
    doubt: f64,
}

/// Looks at all triangles that may touch. `None` when stopped.
fn collect(
    a: Placed<'_>,
    b: Placed<'_>,
    touch: f64,
    keep_going: &dyn Fn() -> bool,
) -> Option<Evidence> {
    let mut found = Evidence::default();
    let reach = touch + a.geometry.deviation() + b.geometry.deviation();
    let (soup_a, soup_b) = (&a.geometry.soup, &b.geometry.soup);
    let mut looked = 0_u32;
    let walk = pairs_within(soup_a, a.pose, soup_b, b.pose, reach, |pair| {
        looked = looked.wrapping_add(1);
        if looked.is_multiple_of(256) && !keep_going() {
            return ControlFlow::Break(());
        }
        let (s, t) = (pair.triangle_a, pair.triangle_b);
        let doubt = a.geometry.deviation_of(s) + b.geometry.deviation_of(t);
        if pair.distance > touch + doubt {
            return ControlFlow::Continue(());
        }
        if pair.distance <= touch
            && let Some((depth, line)) = crossing(a.triangle(s), b.triangle(t))
            && depth > touch
        {
            if found.crossing.len() < CROSSINGS {
                found.crossing.push(line);
            }
            if doubt > 0.0 {
                found.doubt = found.doubt.max(doubt);
            } else {
                found.depth = found.depth.max(depth);
            }
            if found.corner.is_none_or(|(deepest, _)| depth > deepest) {
                let place = within_corner(line, a.normal(s), b.normal(t), depth / 8.0);
                found.corner = Some((depth, place));
            }
        }
        found.near.push(Near {
            a: s,
            b: t,
            reach: touch + doubt,
        });
        ControlFlow::Continue(())
    });
    walk.is_continue().then_some(found)
}

/// Whether there is material of both bodies at a place.
enum Shared {
    /// Nowhere.
    No,
    /// Only as deep as round surfaces may be off, or bounded by such surfaces. A place in it.
    Doubtful(V3),
    /// Here.
    At(V3),
}

/// Looks for material of both where no surfaces cross: a face of one lies in the other, or two faces
/// are flush with the material on the same side. `None` when stopped.
fn shared_place(
    a: Placed<'_>,
    b: Placed<'_>,
    evidence: &Evidence,
    touch: f64,
    keep_going: &dyn Fn() -> bool,
) -> Option<Shared> {
    let near = &evidence.near;
    let mut answer = Shared::No;
    let first = |shells: &[Shell]| shells.iter().map(|s| s.triangle).collect::<Vec<_>>();
    let near_of = |pick: fn(&Near) -> usize, shells: &[Shell]| {
        let mut all: Vec<usize> = near.iter().map(pick).chain(first(shells)).collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let of_a = near_of(|n| n.a, a.geometry.shells());
    let of_b = near_of(|n| n.b, b.geometry.shells());
    for (body, triangles, other) in [(a, of_a, b), (b, of_b, a)] {
        for (k, t) in triangles.into_iter().enumerate() {
            if k % 64 == 0 && !keep_going() {
                return None;
            }
            let [p, q, r] = body.triangle(t);
            let middle = scaled(add(add(p, q), r), 1.0 / 3.0);
            if other.contains(middle) {
                let depth = other.clearance(middle);
                let doubt = body.geometry.deviation_of(t) + other.geometry.deviation();
                if depth > touch + doubt {
                    return Some(Shared::At(middle));
                }
                if depth > touch {
                    answer = Shared::Doubtful(middle);
                }
            }
        }
    }
    for (k, pair) in near.iter().enumerate() {
        if k % 64 == 0 && !keep_going() {
            return None;
        }
        if facing(a, pair.a, b, pair.b) != Facing::Same {
            continue;
        }
        let polygon = shared(a, pair.a, b, pair.b, touch);
        if area(&polygon) <= touch * touch {
            continue;
        }
        let sum = polygon.iter().fold([0.0; 3], |sum, p| add(sum, *p));
        let middle = scaled(sum, 1.0 / polygon.len() as f64);
        let below = add(middle, scaled(a.normal(pair.a), -4.0 * pair.reach));
        let is_deep =
            |body: Placed<'_>| body.contains(below) && body.clearance(below) * 2.0 > touch;
        if is_deep(a) && is_deep(b) {
            if evidence.doubt <= 0.0 {
                return Some(Shared::At(below));
            }
            answer = Shared::Doubtful(below);
        }
    }
    Some(answer)
}

/// Whether a shell of `inner` lies within the material of `outer`, when their surfaces do not meet.
/// `None` when `outer` has no inside and the shell is where it might be in it.
fn holds(outer: Placed<'_>, inner: Placed<'_>) -> Option<bool> {
    let around = outer.geometry.placed_bounds(outer.pose);
    let mut is_known = true;
    for shell in inner.geometry.shells() {
        let (low, high) = placed_box(shell.bounds, inner.pose);
        // The surfaces do not cross, so a shell within has its box within.
        if (0..3).any(|i| high[i] < around.0[i] || low[i] > around.1[i]) {
            continue;
        }
        if !outer.geometry.validity().is_solid() {
            let is_within = (0..3).all(|i| low[i] >= around.0[i] && high[i] <= around.1[i]);
            is_known &= !is_within;
        } else if outer.contains(inner.triangle(shell.triangle)[0]) {
            return Some(true);
        }
    }
    is_known.then_some(false)
}

/// The nearest places of two bodies. Bodies that meet have a great many places equally near but for
/// rounding, so there the first one found is taken. `None` when stopped.
fn closest(a: Placed<'_>, b: Placed<'_>, keep_going: &dyn Fn() -> bool) -> Option<Nearest> {
    let mut looked = 0_u32;
    let mut stop = || {
        looked = looked.wrapping_add(1);
        looked.is_multiple_of(256) && !keep_going()
    };
    let (soup_a, soup_b) = (&a.geometry.soup, &b.geometry.soup);
    let meeting = pairs_within(soup_a, a.pose, soup_b, b.pose, MEETING, |pair| {
        ControlFlow::Break((!stop()).then_some(pair))
    });
    if let ControlFlow::Break(pair) = meeting {
        return pair;
    }
    match nearest_within(soup_a, a.pose, soup_b, b.pose, f64::INFINITY, stop) {
        ControlFlow::Continue(found) => found,
        ControlFlow::Break(()) => None,
    }
}

/// The pair `a` and `b`. `None` when `keep_going` said no.
pub(super) fn check(
    a: Placed<'_>,
    b: Placed<'_>,
    settings: &Settings,
    keep_going: &dyn Fn() -> bool,
) -> Option<PairResult> {
    let touch = settings.touch;
    let near = closest(a, b, keep_going)?;
    let Nearest {
        distance,
        triangle_a,
        triangle_b,
        ..
    } = near;
    let uncertainty = a.geometry.deviation_of(triangle_a) + b.geometry.deviation_of(triangle_b);
    let mut result = PairResult {
        bodies: [a.id, b.id],
        revisions: [a.revision, b.revision],
        class: class_of(distance, settings),
        reason: None,
        separation: distance,
        witness: [near.a, near.b],
        surfaces: [a.surface(triangle_a), b.surface(triangle_b)],
        contacts: Vec::new(),
        overlap: None,
        uncertainty,
    };
    let boxes = (
        a.geometry.placed_bounds(a.pose),
        b.geometry.placed_bounds(b.pose),
    );
    let area = common(boxes.0, boxes.1);

    if distance > touch {
        let Some(area) = area else {
            return Some(result);
        };
        let (in_a, in_b) = (holds(a, b), holds(b, a));
        if in_a == Some(true) || in_b == Some(true) {
            result.class = Class::Overlapping;
            let start = if in_a == Some(true) { near.b } else { near.a };
            result.overlap = Some(overlap(a, b, area, &[start], Vec::new()));
        } else if in_a.is_none() || in_b.is_none() {
            result.class = Class::Unresolved;
            result.reason = Some(Reason::OpenSurface);
        }
        return Some(result);
    }

    let evidence = collect(a, b, touch, keep_going)?;
    let is_solid = a.geometry.validity().is_solid() && b.geometry.validity().is_solid();
    if is_solid {
        let place = if evidence.depth > 0.0 {
            Shared::At(evidence.corner.map_or(near.a, |c| c.1))
        } else {
            shared_place(a, b, &evidence, touch, keep_going)?
        };
        let known = match place {
            Shared::At(place) | Shared::Doubtful(place) => Some(place),
            Shared::No => evidence.corner.map(|c| c.1),
        };
        let both = known.map(|known| {
            let area = area.unwrap_or(boxes.0);
            overlap(a, b, area, &[known], evidence.crossing)
        });
        // Facets of round surfaces cross where the true ones may not.
        let doubt = (evidence.doubt).max(a.geometry.deviation() + b.geometry.deviation());
        let is_deep = |o: &Overlap| o.thickness > touch + doubt;
        result.class = match (place, both) {
            (Shared::At(_), both) => {
                result.overlap = both;
                return Some(PairResult {
                    class: Class::Overlapping,
                    ..result
                });
            }
            (_, Some(both)) if is_deep(&both) => {
                result.overlap = Some(both);
                return Some(PairResult {
                    class: Class::Overlapping,
                    ..result
                });
            }
            (Shared::No, None) => Class::Touching,
            (Shared::No | Shared::Doubtful(_), _) => {
                result.reason = Some(Reason::Approximation);
                Class::Unresolved
            }
        };
    } else {
        result.class = Class::Unresolved;
        result.reason = Some(Reason::OpenSurface);
    }
    // Contact that is stated is closer than `touch`. Where the class is open, it is as close as the
    // triangles can tell.
    let is_open = result.reason == Some(Reason::Approximation);
    let mut near_enough = evidence.near;
    if !is_open {
        for n in &mut near_enough {
            n.reach = touch;
        }
    }
    let witness = (near.a, triangle_a, triangle_b);
    result.contacts = contacts(a, b, &near_enough, witness, is_solid);
    Some(result)
}

/// The class of bodies apart by `distance`, neither within the other.
pub(super) fn class_of(distance: f64, settings: &Settings) -> Class {
    if distance > settings.gap {
        Class::Separated
    } else if distance > settings.touch {
        Class::WithinTolerance
    } else {
        Class::Touching
    }
}

/// The distance between two boxes, 0 when they meet.
pub(super) fn apart(a: &(V3, V3), b: &(V3, V3)) -> f64 {
    let away: V3 = std::array::from_fn(|i| {
        let after = sub(b.0, a.1)[i];
        let before = sub(a.0, b.1)[i];
        after.max(before).max(0.0)
    });
    dot(away, away).sqrt()
}
