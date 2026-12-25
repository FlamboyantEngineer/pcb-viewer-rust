//! The answer for two bodies.

use std::ops::ControlFlow;

use crate::math::{Mat4, add, apply, dot, rigid_inverse, scaled, sub};
use crate::nearest::{Box3, Nearest, SLACK, around, moved, pairs_within, walk};

use super::overlap::{Overlap, crossing, is_rigid, overlap, within_corner};
use super::patch::{Facing, Near, Piece, Placed, area, contacts, facing, shared};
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
    /// The lines in which triangles cross.
    crossing: Vec<Piece>,
    /// How far round surfaces that cross may be off.
    doubt: f64,
    range: Range,
}

/// Between which distances two bodies may be, when round surfaces lie as far beside their triangles
/// as they may.
#[derive(Clone, Copy)]
struct Range {
    least: f64,
    most: f64,
}

impl Default for Range {
    fn default() -> Self {
        Self {
            least: f64::INFINITY,
            most: f64::INFINITY,
        }
    }
}

impl Range {
    /// Takes in a pair of triangles. A surface lies beside its triangle along the normal, which
    /// brings it nearer only as far as it faces the other body.
    fn add(&mut self, a: Placed<'_>, b: Placed<'_>, pair: &Nearest, touch: f64) {
        let of_a = a.geometry.deviation_of(pair.triangle_a);
        let of_b = b.geometry.deviation_of(pair.triangle_b);
        let mut off = of_a + of_b;
        // Even as far off as it may be, it is not the one that counts.
        if pair.distance - off >= self.least && pair.distance >= self.most {
            return;
        }
        if off > 0.0 {
            let (n, m) = (a.normal(pair.triangle_a), b.normal(pair.triangle_b));
            off = if pair.distance > touch {
                let way = scaled(sub(pair.b, pair.a), 1.0 / pair.distance);
                of_a * dot(n, way).abs() + of_b * dot(m, way).abs()
            } else {
                // The way from one to the other is rounding here.
                off * dot(n, m).abs()
            };
        }
        self.least = self.least.min(pair.distance - off);
        self.most = self.most.min(pair.distance + off);
    }

    /// How far a distance may be off.
    fn beside(&self, distance: f64) -> f64 {
        (distance - self.least).max(self.most - distance).max(0.0)
    }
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
                found.crossing.push((line, (s, t)));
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
        found.range.add(a, b, &pair, touch);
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

fn middle_of([p, q, r]: [V3; 3]) -> V3 {
    scaled(add(add(p, q), r), 1.0 / 3.0)
}

/// A triangle of each shell away from the other body, whose surface tells where the shell is. `near`
/// are those at the other body, in rising order. When the first one of a shell is among them, the one
/// farthest from `witness` is taken, if there is one that is not.
fn far_ones(body: Placed<'_>, near: &[usize], witness: V3) -> Vec<usize> {
    let shells = body.geometry.shells();
    let is_near = |t: usize| near.binary_search(&t).is_ok();
    let mut far: Vec<(f64, usize)> = shells.iter().map(|s| (0.0, s.triangle)).collect();
    let open: Vec<bool> = shells.iter().map(|s| is_near(s.triangle)).collect();
    if open.contains(&true) {
        let from = apply(body.inverse, witness);
        for (t, (corners, _)) in body.geometry.all_triangles().enumerate() {
            let shell = body.geometry.shell_of(t);
            if open.get(shell) != Some(&true) || is_near(t) {
                continue;
            }
            let way = sub(middle_of(corners), from);
            if dot(way, way) > far[shell].0 {
                far[shell] = (dot(way, way), t);
            }
        }
    }
    far.into_iter().map(|(_, t)| t).collect()
}

/// Looks for material of both where no surfaces cross: a face of one lies in the other, or two faces
/// are flush with the material on the same side. `None` when stopped.
fn shared_place(
    a: Placed<'_>,
    b: Placed<'_>,
    evidence: &Evidence,
    witness: V3,
    touch: f64,
    keep_going: &dyn Fn() -> bool,
) -> Option<Shared> {
    let near = &evidence.near;
    let mut answer = Shared::No;
    let near_of = |pick: fn(&Near) -> usize, body: Placed<'_>| {
        let mut all: Vec<usize> = near.iter().map(pick).collect();
        all.sort_unstable();
        all.dedup();
        all.extend(far_ones(body, &all, witness));
        all
    };
    let (of_a, of_b) = (near_of(|n| n.a, a), near_of(|n| n.b, b));
    for (body, triangles, other) in [(a, of_a, b), (b, of_b, a)] {
        for (k, t) in triangles.into_iter().enumerate() {
            if k % 64 == 0 && !keep_going() {
                return None;
            }
            let middle = middle_of(body.triangle(t));
            // Most of them lie on the other body, which is quicker to tell than what is inside it.
            if other.is_within(middle, touch) || !other.contains(middle) {
                continue;
            }
            if !other.may_reach(middle, touch + body.geometry.deviation_of(t)) {
                return Some(Shared::At(middle));
            }
            answer = Shared::Doubtful(middle);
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

/// Where a shell lies to another body, when their surfaces do not meet.
#[derive(Clone, Copy)]
enum Held {
    No,
    /// The other body has no inside, and the shell is where it might be in it.
    Unknown,
    /// In its material, within this box.
    In(Box3),
}

/// Whether a shell of `inner` lies within the material of `outer`, when their surfaces do not meet.
fn holds(outer: Placed<'_>, inner: Placed<'_>) -> Held {
    let around = outer.geometry.placed_bounds(outer.pose);
    let mut is_known = true;
    for shell in inner.geometry.shells() {
        let (low, high) = moved(&shell.bounds, inner.pose);
        // The surfaces do not cross, so a shell within has its box within.
        if (0..3).any(|i| high[i] < around.0[i] || low[i] > around.1[i]) {
            continue;
        }
        if !outer.geometry.validity().is_solid() {
            let is_within = (0..3).all(|i| low[i] >= around.0[i] && high[i] <= around.1[i]);
            is_known &= !is_within;
        } else if outer.contains(inner.triangle(shell.triangle)[0]) {
            return Held::In((low, high));
        }
    }
    if is_known { Held::No } else { Held::Unknown }
}

/// The nearest places of two bodies, and between which distances they may be. Bodies that meet have a
/// great many places equally near but for rounding, so there the first one found is taken, and the
/// range is left to [`collect`]. `None` when stopped.
fn closest(
    a: Placed<'_>,
    b: Placed<'_>,
    touch: f64,
    keep_going: &dyn Fn() -> bool,
) -> Option<(Nearest, Range)> {
    let mut looked = 0_u32;
    let mut stop = || {
        looked = looked.wrapping_add(1);
        looked.is_multiple_of(256) && !keep_going()
    };
    let (soup_a, soup_b) = (&a.geometry.soup, &b.geometry.soup);
    let mut range = Range::default();
    let meeting = pairs_within(soup_a, a.pose, soup_b, b.pose, MEETING, |pair| {
        ControlFlow::Break((!stop()).then_some(pair))
    });
    if let ControlFlow::Break(pair) = meeting {
        return Some((pair?, range));
    }
    let widest = a.geometry.deviation() + b.geometry.deviation();
    let mut best: Option<Nearest> = None;
    let mut limit = f64::INFINITY;
    let walked = walk(
        (soup_a, a.pose),
        (soup_b, b.pose),
        &mut limit,
        &mut |pair, limit| {
            if stop() {
                return ControlFlow::Break(());
            }
            range.add(a, b, &pair, touch);
            if best.is_none_or(|b| pair.distance <= b.distance - SLACK) {
                best = Some(pair);
            }
            // Beside the nearest pair, one a little farther apart but round may be the nearer one.
            let nearest = best.map_or(f64::INFINITY, |b| b.distance);
            *limit = if widest > 0.0 {
                (range.least + widest).max(range.most)
            } else {
                nearest - SLACK
            };
            ControlFlow::Continue(())
        },
    );
    if walked.is_break() {
        return None;
    }
    best.map(|nearest| (nearest, range))
}

/// The pair `a` and `b`. `None` when `keep_going` said no.
pub(super) fn check(
    a: Placed<'_>,
    b: Placed<'_>,
    settings: &Settings,
    keep_going: &dyn Fn() -> bool,
) -> Option<PairResult> {
    let touch = settings.touch;
    let (near, range) = closest(a, b, touch, keep_going)?;
    let Nearest {
        distance,
        triangle_a,
        triangle_b,
        ..
    } = near;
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
        uncertainty: 0.0,
    };
    let boxes = (
        a.geometry.placed_bounds(a.pose),
        b.geometry.placed_bounds(b.pose),
    );
    let area = common(boxes.0, boxes.1);
    let is_solid = a.geometry.validity().is_solid() && b.geometry.validity().is_solid();

    if distance > touch {
        result.uncertainty = range.beside(distance);
        let Some(area) = area else {
            return Some(result);
        };
        let (part, start) = match (holds(a, b), holds(b, a)) {
            (Held::No, Held::No) => return Some(result),
            (Held::In(part), _) if is_solid => (part, near.b),
            (_, Held::In(part)) if is_solid => (part, near.a),
            // A sheet has no material that could be in the other body.
            (Held::No | Held::Unknown | Held::In(_), _) => {
                result.class = Class::Unresolved;
                result.reason = Some(Reason::OpenSurface);
                return Some(result);
            }
        };
        result.class = Class::Overlapping;
        result.overlap = Some(overlap(a, b, area, Some(part), start, Vec::new()));
        return Some(result);
    }

    let evidence = collect(a, b, touch, keep_going)?;
    result.uncertainty = evidence.range.beside(distance);
    if is_solid {
        let place = if evidence.depth > 0.0 {
            Shared::At(evidence.corner.map_or(near.a, |c| c.1))
        } else {
            shared_place(a, b, &evidence, near.a, touch, keep_going)?
        };
        let known = match place {
            Shared::At(place) | Shared::Doubtful(place) => Some(place),
            Shared::No => evidence.corner.map(|c| c.1),
        };
        let both = known.map(|known| {
            let area = area.unwrap_or(boxes.0);
            let lines: Vec<[V3; 2]> = evidence.crossing.iter().map(|(line, _)| *line).collect();
            // Both surfaces are at the line, so all of it is at the overlap.
            let part = (!lines.is_empty()).then(|| around(lines.iter().flatten().copied()));
            overlap(a, b, area, part, known, lines)
        });
        // Facets of round surfaces cross where the true ones may not.
        let is_deep = |o: &Overlap| {
            let doubt = (evidence.doubt).max(a.deviation_at(o.at) + b.deviation_at(o.at));
            o.thickness > touch + doubt
        };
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
    let crossing = if result.class == Class::Unresolved {
        evidence.crossing
    } else {
        Vec::new()
    };
    let mut near_enough = evidence.near;
    if !is_open {
        for n in &mut near_enough {
            n.reach = touch;
        }
    }
    let witness = (near.a, triangle_a, triangle_b);
    result.contacts = contacts(a, b, &near_enough, crossing, witness, is_solid);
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
