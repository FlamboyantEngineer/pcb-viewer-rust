//! Which solids touch, found from their finished surfaces alone.

use std::collections::{BTreeMap, BTreeSet};

use i_overlay::core::overlay_rule::OverlayRule;

use super::{Conductor, Contact, Role, Solid, region_area};
use crate::edges::{SAME_LINE, segments, shared};
use crate::jobs::Watch;
use crate::mesh::Xy;
use crate::regions::run_jobs;
use crate::surface::{Region, bounds, combine};
use crate::sweep::{Flat, sweep};

/// Smallest shared area that counts as a contact, mm²: a tenth of a square micrometre. Corners
/// that meet in a point share less.
const LEAST_AREA: f64 = 1e-7;

/// Largest difference between heights that count as one, mm.
pub(super) const SAME_HEIGHT: f64 = 1e-9;

pub(super) fn edge_box([a, b]: [Xy; 2]) -> Flat {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    ]
}

/// A solid that can be in a contact.
struct Body<'a> {
    /// Its index.
    at: usize,
    solid: &'a Solid,
    /// The boxes of its rings, the outline first.
    boxes: Vec<Flat>,
}

/// Solids, by index, and an area they share.
type Shared = (usize, usize, f64);

/// The contacts among conductors and fills, or `None` when it was stopped.
pub(super) fn contacts(solids: &[Solid], watch: &Watch<'_>) -> Option<Vec<Contact>> {
    let bodies: Vec<Body<'_>> = (solids.iter().enumerate())
        .filter(|(_, s)| s.role != Role::Dielectric)
        .filter_map(|(at, solid)| {
            let rings = solid.rings.iter();
            let boxes = rings.map(|r| bounds(std::slice::from_ref(r)));
            Some(Body {
                at,
                solid,
                boxes: boxes
                    .collect::<Option<Vec<_>>>()
                    .filter(|b| !b.is_empty())?,
            })
        })
        .collect();
    let ends = |b: &Body<'_>| [b.solid.bottom, b.solid.top];
    let mut heights: Vec<f64> = bodies.iter().flat_map(ends).collect();
    heights.sort_unstable_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() <= SAME_HEIGHT);
    let mut faces: Vec<(f64, bool, &Body<'_>)> = (bodies.iter())
        .flat_map(|b| [(b.solid.top, true, b), (b.solid.bottom, false, b)])
        .collect();
    faces.sort_by(|a, b| a.0.total_cmp(&b.0));
    let levels: Vec<_> = (faces.chunk_by(|a, b| b.0 - a.0 <= SAME_HEIGHT)).collect();
    let between = heights.len().saturating_sub(1);
    watch.expect(between + levels.len());
    let found = run_jobs(between + levels.len(), |i| {
        watch.step(|| match i.checked_sub(between) {
            None => walls_between(&bodies, heights[i], heights[i + 1]),
            Some(level) => on_top(levels[level]),
        })
    });
    let found: Option<Vec<Vec<Shared>>> = found.into_iter().collect();
    let mut areas: BTreeMap<[usize; 2], f64> = BTreeMap::new();
    for (a, b, area) in found?.into_iter().flatten() {
        *areas.entry([a.min(b), a.max(b)]).or_default() += area;
    }
    let contacts = (areas.into_iter())
        .filter(|(_, area)| *area > LEAST_AREA)
        .map(|(solids, area)| Contact { solids, area });
    Some(contacts.collect())
}

/// Walls that share a stretch of their outline between two heights.
fn walls_between(bodies: &[Body<'_>], lo: f64, hi: f64) -> Vec<Shared> {
    let middle = f64::midpoint(lo, hi);
    let here: Vec<&Body<'_>> = (bodies.iter())
        .filter(|b| b.solid.bottom < middle && middle < b.solid.top)
        .collect();
    // Only outlines of bodies that come close are compared.
    let boxes: Vec<Flat> = here.iter().map(|b| b.boxes[0]).collect();
    let mut close = vec![false; here.len()];
    sweep(&boxes, SAME_LINE, |i, j| {
        close[i] = true;
        close[j] = true;
    });
    let edges: Vec<(usize, [Xy; 2])> = (here.iter().zip(&close))
        .filter(|(_, close)| **close)
        .flat_map(|(b, _)| {
            let rings = b.solid.rings.iter();
            rings.flat_map(|ring| segments(ring).map(|e| (b.at, e)))
        })
        .collect();
    let boxes: Vec<Flat> = edges.iter().map(|(_, e)| edge_box(*e)).collect();
    let mut found = Vec::new();
    sweep(&boxes, SAME_LINE, |i, j| {
        let ((a, first), (b, second)) = (edges[i], edges[j]);
        // Material is on the left of every edge, so walls that face each other run in opposite
        // directions.
        if a != b
            && let Some((from, to, true)) = shared(first, second)
        {
            found.push((a, b, (to - from) * (hi - lo)));
        }
    });
    found
}

/// Faces at one height that look at each other.
fn on_top(level: &[(f64, bool, &Body<'_>)]) -> Vec<Shared> {
    let boxes: Vec<Flat> = level.iter().map(|(_, _, b)| b.boxes[0]).collect();
    let mut found = Vec::new();
    sweep(&boxes, SAME_LINE, |i, j| {
        let ((_, up, a), (_, other_up, b)) = (level[i], level[j]);
        if up != other_up && a.at != b.at {
            found.push((a.at, b.at, common_area(a, b)));
        }
    });
    found
}

/// The area two sections share. Only what lies in the box of both is worked on: a plane has
/// thousands of holes, and a hole's wall under it meets one of them.
fn common_area(a: &Body<'_>, b: &Body<'_>) -> f64 {
    let (p, q) = (a.boxes[0], b.boxes[0]);
    let limits = [
        p[0].max(q[0]),
        p[1].max(q[1]),
        p[2].min(q[2]),
        p[3].min(q[3]),
    ];
    let [a, b] = [a, b].map(|body| within_box(body, &limits));
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    region_area(&combine(&a, &b, OverlayRule::Intersect))
}

/// The part of a section in a box, as a region for the non-zero rule.
fn within_box(body: &Body<'_>, limits: &Flat) -> Region {
    let rings = body.solid.rings.iter().zip(&body.boxes);
    let rings: Vec<_> = rings
        .filter_map(|(ring, b)| within(ring, b, limits))
        .collect();
    if rings.is_empty() {
        return Region::new();
    }
    vec![rings]
}

/// The part of a ring in a box, `b` being the box around it: where it leaves the box it goes along the sides until it
/// comes back. `None` when nothing is in the box.
pub(super) fn within(ring: &[Xy], b: &Flat, limits: &Flat) -> Option<Vec<Xy>> {
    let [x0, y0, x1, y1] = *limits;
    if !(b[0] < x1 && x0 < b[2] && b[1] < y1 && y0 < b[3]) {
        return None;
    }
    let mut ring = ring.to_vec();
    for (axis, limit, is_least) in [(0, x0, true), (0, x1, false), (1, y0, true), (1, y1, false)] {
        let is_over = if is_least {
            b[axis] < limit
        } else {
            b[axis + 2] > limit
        };
        if is_over {
            ring = one_side(&ring, axis, limit, is_least);
        }
    }
    (ring.len() > 2).then_some(ring)
}

/// A ring with everything beyond a line across `axis` pushed onto the line, less the corners that
/// this makes useless.
fn one_side(ring: &[Xy], axis: usize, limit: f64, is_least: bool) -> Vec<Xy> {
    let is_kept = |p: Xy| (p[axis] >= limit) == is_least || p[axis].total_cmp(&limit).is_eq();
    let mut out = Vec::new();
    for [a, b] in segments(ring) {
        if is_kept(a) {
            out.push(a);
        }
        if is_kept(a) != is_kept(b) {
            let t = (limit - a[axis]) / (b[axis] - a[axis]);
            let mut p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            p[axis] = limit;
            out.push(p);
        }
    }
    out
}

/// The first member of the group of `i`.
fn find(leader: &mut [usize], mut i: usize) -> usize {
    while leader[i] != i {
        leader[i] = leader[leader[i]];
        i = leader[i];
    }
    i
}

/// Groups the solids that conduct by their contacts.
pub(super) fn conductors(solids: &[Solid], contacts: &[Contact]) -> Vec<Conductor> {
    let conducts = |i: usize| solids[i].role.conducts() == Some(true);
    let mut leader: Vec<usize> = (0..solids.len()).collect();
    for Contact { solids: [a, b], .. } in contacts {
        if conducts(*a) && conducts(*b) {
            let (a, b) = (find(&mut leader, *a), find(&mut leader, *b));
            leader[a.max(b)] = a.min(b);
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in (0..solids.len()).filter(|&i| conducts(i)) {
        groups.entry(find(&mut leader, i)).or_default().push(i);
    }
    (groups.into_values())
        .map(|members| {
            let nets: BTreeSet<_> = members.iter().filter_map(|&i| solids[i].net).collect();
            Conductor {
                solids: members,
                nets: nets.into_iter().collect(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Part, SolidId};
    use super::*;
    use crate::mesh::circle;
    use ecad_model::board::{HoleFill, ValueSource};

    fn solid(rings: Vec<Vec<Xy>>, bottom: f64, top: f64) -> Solid {
        Solid {
            id: SolidId {
                region: None,
                part: Part::Edge { edge: 0 },
                piece: 0,
            },
            role: Role::Fill {
                material: Some(HoleFill::Conductive),
            },
            net: None,
            layer: None,
            origins: Vec::new(),
            thickness: top - bottom,
            thickness_source: ValueSource::File,
            bottom,
            top,
            rings,
        }
    }

    fn hole(center: Xy, radius: f64) -> Vec<Xy> {
        let mut ring = circle(center, radius, 64);
        ring.reverse();
        ring
    }

    /// PV-SOLID-5.1, PV-SOLID-5.2: a ring under a plane with many holes, across the corner of an
    /// edge with teeth and with one hole of the plane inside it.
    #[test]
    fn faces_on_each_other_share_the_area_of_the_whole_sections() {
        let mut outline: Vec<Xy> = vec![[10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        outline.extend((0..100).map(|i| [f64::from(i % 2) * 0.05, 10.0 - f64::from(i) * 0.1]));
        let places = (0..81).map(|i| [f64::from(i % 9) + 1.0, f64::from(i / 9) + 1.0]);
        let mut plane = vec![outline];
        plane.extend(places.map(|p| hole(p, 0.2)));
        for center in [
            [0.02, 5.0],
            [3.0, 3.0],
            [9.95, 9.95],
            [5.5, 5.5],
            [3.3, 3.3],
        ] {
            let ring = vec![circle(center, 0.3, 64), hole(center, 0.1)];
            let whole = combine(
                &vec![ring.clone()],
                &vec![plane.clone()],
                OverlayRule::Intersect,
            );
            let expected = region_area(&whole);
            assert!(expected > 0.01);
            let solids = [solid(ring, 0.0, 1.0), solid(plane.clone(), 1.0, 1.1)];
            let found = contacts(&solids, &Watch::new(&|_| true, 0, 0)).unwrap();
            assert_eq!(found.len(), 1, "{center:?}");
            assert_eq!(found[0].solids, [0, 1]);
            let area = found[0].area;
            assert!((area - expected).abs() < 1e-6, "{area} {expected}");
        }
    }
}
