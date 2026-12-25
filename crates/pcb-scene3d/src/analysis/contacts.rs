//! Which solids touch, found from their finished surfaces alone.

use std::collections::{BTreeMap, BTreeSet};

use i_overlay::core::overlay_rule::OverlayRule;

use super::{Conductor, Contact, Role, Solid, region_area};
use crate::edges::{SAME_LINE, segments, shared};
use crate::mesh::Xy;
use crate::regions::run_jobs;
use crate::surface::{Region, bounds, combine};

/// Smallest shared area that counts as a contact, mm²: a tenth of a square micrometre. Corners
/// that meet in a point share less.
const LEAST_AREA: f64 = 1e-7;

/// Largest difference between heights that count as one, mm.
pub(super) const SAME_HEIGHT: f64 = 1e-9;

/// `[min x, min y, max x, max y]`.
pub(super) type Boxed = [f64; 4];

pub(super) fn edge_box([a, b]: [Xy; 2]) -> Boxed {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    ]
}

/// Calls `meet` once for every two boxes that overlap or come within [`SAME_LINE`].
///
/// The plane is cut into strips along X, and in each one the boxes are passed from left to right.
pub(super) fn sweep(boxes: &[Boxed], mut meet: impl FnMut(usize, usize)) {
    let (low, high) = (boxes.iter()).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), b| {
        (lo.min(b[1]), hi.max(b[3]))
    });
    let count = ((boxes.len() as f64).sqrt() / 2.0).ceil();
    // Boxes without a height are all in the first strip.
    let strip = |y: f64| ((y - low) / (high - low) * count).clamp(0.0, count - 1.0) as u32;
    let mut entries: Vec<(u32, usize)> = (boxes.iter().enumerate())
        .flat_map(|(i, b)| (strip(b[1])..=strip(b[3] + SAME_LINE)).map(move |s| (s, i)))
        .collect();
    entries.sort_unstable_by(|(s, i), (t, j)| {
        (s.cmp(t))
            .then(boxes[*i][0].total_cmp(&boxes[*j][0]))
            .then(i.cmp(j))
    });
    for (at, &(here, i)) in entries.iter().enumerate() {
        let a = &boxes[i];
        for &(there, j) in &entries[at + 1..] {
            let b = &boxes[j];
            if there != here || b[0] > a[2] + SAME_LINE {
                break;
            }
            // Two boxes can meet in several strips. The one where the upper one begins counts.
            if a[1] <= b[3] + SAME_LINE && b[1] <= a[3] + SAME_LINE && strip(a[1].max(b[1])) == here
            {
                meet(i, j);
            }
        }
    }
}

/// A solid that can be in a contact.
struct Body<'a> {
    /// Its index.
    at: usize,
    solid: &'a Solid,
    /// The boxes of its rings, the outline first.
    boxes: Vec<Boxed>,
}

/// Solids, by index, and an area they share.
type Shared = (usize, usize, f64);

/// The contacts among conductors and fills.
pub(super) fn contacts(solids: &[Solid]) -> Vec<Contact> {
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
    let mut areas: BTreeMap<[usize; 2], f64> = BTreeMap::new();
    for (a, b, area) in side_by_side(&bodies).into_iter().chain(on_top(&bodies)) {
        *areas.entry([a.min(b), a.max(b)]).or_default() += area;
    }
    (areas.into_iter())
        .filter(|(_, area)| *area > LEAST_AREA)
        .map(|(solids, area)| Contact { solids, area })
        .collect()
}

/// Walls that share a stretch of their outline and some height.
fn side_by_side(bodies: &[Body<'_>]) -> Vec<Shared> {
    let ends = |b: &Body<'_>| [b.solid.bottom, b.solid.top];
    let mut heights: Vec<f64> = bodies.iter().flat_map(ends).collect();
    heights.sort_unstable_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() <= SAME_HEIGHT);
    let found = run_jobs(heights.len().saturating_sub(1), |i| {
        walls_between(bodies, heights[i], heights[i + 1])
    });
    found.concat()
}

fn walls_between(bodies: &[Body<'_>], lo: f64, hi: f64) -> Vec<Shared> {
    let middle = f64::midpoint(lo, hi);
    let here: Vec<&Body<'_>> = (bodies.iter())
        .filter(|b| b.solid.bottom < middle && middle < b.solid.top)
        .collect();
    // Only outlines of bodies that come close are compared.
    let boxes: Vec<Boxed> = here.iter().map(|b| b.boxes[0]).collect();
    let mut close = vec![false; here.len()];
    sweep(&boxes, |i, j| {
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
    let boxes: Vec<Boxed> = edges.iter().map(|(_, e)| edge_box(*e)).collect();
    let mut found = Vec::new();
    sweep(&boxes, |i, j| {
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
fn on_top(bodies: &[Body<'_>]) -> Vec<Shared> {
    let mut ends: Vec<(f64, bool, &Body<'_>)> = (bodies.iter())
        .flat_map(|b| [(b.solid.top, true, b), (b.solid.bottom, false, b)])
        .collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let levels: Vec<_> = ends.chunk_by(|a, b| b.0 - a.0 <= SAME_HEIGHT).collect();
    let found = run_jobs(levels.len(), |i| {
        let level = levels[i];
        let boxes: Vec<Boxed> = level.iter().map(|(_, _, b)| b.boxes[0]).collect();
        let mut found = Vec::new();
        sweep(&boxes, |i, j| {
            let ((_, up, a), (_, other_up, b)) = (level[i], level[j]);
            if up != other_up && a.at != b.at {
                found.push((a.at, b.at, common_area(a, b)));
            }
        });
        found
    });
    found.concat()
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

/// The part of a section in a box, as a region for the non-zero rule: a ring that leaves the box
/// goes along its sides until it comes back.
fn within_box(body: &Body<'_>, limits: &Boxed) -> Region {
    let [x0, y0, x1, y1] = *limits;
    let rings = body.solid.rings.iter().zip(&body.boxes);
    let meets = |b: &Boxed| b[0] < x1 && x0 < b[2] && b[1] < y1 && y0 < b[3];
    let rings = rings.filter(|(_, b)| meets(b)).map(|(ring, b)| {
        let mut ring = ring.clone();
        for (axis, limit, is_least) in
            [(0, x0, true), (0, x1, false), (1, y0, true), (1, y1, false)]
        {
            let is_over = if is_least {
                b[axis] < limit
            } else {
                b[axis + 2] > limit
            };
            if is_over {
                ring = one_side(&ring, axis, limit, is_least);
            }
        }
        ring
    });
    let rings: Vec<_> = rings.filter(|ring| ring.len() > 2).collect();
    if rings.is_empty() {
        return Region::new();
    }
    vec![rings]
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

    /// The next of a row of numbers from 0 to 1 that look random.
    fn random(state: &mut u64) -> f64 {
        *state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (*state >> 33) as f64 / (1u64 << 31) as f64
    }

    /// PV-SOLID-5.1
    #[test]
    fn every_two_boxes_that_meet_are_found_once() {
        let mut state = 1;
        let mut boxes: Vec<Boxed> = (0..600)
            .map(|i| {
                let [x, y, w, h] = [(); 4].map(|()| random(&mut state));
                // Small ones, wide ones, high ones and some without any size.
                let [w, h] = match i % 5 {
                    0 => [w * 8.0, h * 0.1],
                    1 => [w * 0.1, h * 8.0],
                    2 => [0.0, 0.0],
                    _ => [w * 0.3, h * 0.3],
                };
                [x * 10.0, y * 10.0, x * 10.0 + w, y * 10.0 + h]
            })
            .collect();
        // Neighbours above and beside that are half of the least distance away.
        for i in 0..200 {
            let [x0, y0, x1, y1] = boxes[i];
            let gap = SAME_LINE / 2.0;
            boxes.push([x0, y1 + gap, x1, y1 + 0.2]);
            boxes.push([x1 + gap, y0, x1 + 0.2, y1]);
        }
        let mut found = Vec::new();
        sweep(&boxes, |i, j| found.push((i.min(j), i.max(j))));
        found.sort_unstable();
        let meets = |a: &Boxed, b: &Boxed| {
            (0..2).all(|k| a[k] <= b[k + 2] + SAME_LINE && b[k] <= a[k + 2] + SAME_LINE)
        };
        let expected: Vec<_> = (0..boxes.len())
            .flat_map(|i| (i + 1..boxes.len()).map(move |j| (i, j)))
            .filter(|&(i, j)| meets(&boxes[i], &boxes[j]))
            .collect();
        assert!(expected.len() > 2000);
        assert_eq!(found, expected);
        // All on one line, and none at all.
        let mut count = 0;
        sweep(&[[0.0, 1.0, 2.0, 1.0], [1.0, 1.0, 3.0, 1.0]], |_, _| {
            count += 1;
        });
        sweep(&[], |_, _| count += 1);
        assert_eq!(count, 1);
    }

    fn solid(rings: Vec<Vec<Xy>>, bottom: f64, top: f64) -> Solid {
        Solid {
            id: SolidId {
                region: None,
                part: Part::Edge(0),
                piece: 0,
            },
            role: Role::Fill(Some(HoleFill::Conductive)),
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
            let found = contacts(&solids);
            assert_eq!(found.len(), 1, "{center:?}");
            assert_eq!(found[0].solids, [0, 1]);
            let area = found[0].area;
            assert!((area - expected).abs() < 1e-6, "{area} {expected}");
        }
    }
}
