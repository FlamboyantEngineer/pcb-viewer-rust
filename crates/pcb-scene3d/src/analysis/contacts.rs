//! Which solids touch, found from their finished surfaces alone.

use std::collections::{BTreeMap, BTreeSet};

use i_overlay::core::overlay_rule::OverlayRule;

use super::{Conductor, Contact, Role, Solid, region_area};
use crate::edges::{SAME_LINE, segments, shared};
use crate::mesh::Xy;
use crate::surface::{Region, bounds, combine};

/// Smallest shared area that counts as a contact, mm²: a tenth of a square micrometre. Corners
/// that meet in a point share less.
const LEAST_AREA: f64 = 1e-7;

/// Largest difference between heights that count as one, mm.
const SAME_HEIGHT: f64 = 1e-9;

type Boxed = [f64; 4];

/// Calls `meet` for every two boxes that overlap or come within [`SAME_LINE`].
pub(super) fn sweep(boxes: &[Boxed], mut meet: impl FnMut(usize, usize)) {
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    order.sort_unstable_by(|&a, &b| boxes[a][0].total_cmp(&boxes[b][0]));
    for (at, &i) in order.iter().enumerate() {
        let a = &boxes[i];
        for &j in &order[at + 1..] {
            let b = &boxes[j];
            if b[0] > a[2] + SAME_LINE {
                break;
            }
            if a[1] <= b[3] + SAME_LINE && b[1] <= a[3] + SAME_LINE {
                meet(i, j);
            }
        }
    }
}

fn box_of(region: &Region) -> Option<Boxed> {
    let boxes = region.iter().filter_map(|shape| bounds(shape));
    boxes.reduce(|a, b| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// One section of a solid that can be in a contact.
struct Slice<'a> {
    solid: usize,
    bottom: f64,
    top: f64,
    region: &'a Region,
    bounds: Boxed,
}

/// The contacts among conductors and fills.
pub(super) fn contacts(solids: &[Solid]) -> Vec<Contact> {
    let slices: Vec<Slice<'_>> = (solids.iter().enumerate())
        .filter(|(_, s)| s.role != Role::Dielectric)
        .flat_map(|(i, s)| s.prisms.iter().map(move |p| (i, p)))
        .filter_map(|(solid, p)| {
            Some(Slice {
                solid,
                bottom: p.bottom,
                top: p.top,
                region: &p.region,
                bounds: box_of(&p.region)?,
            })
        })
        .collect();
    let mut areas: BTreeMap<[usize; 2], f64> = BTreeMap::new();
    let mut add = |a: usize, b: usize, area: f64| {
        if a != b {
            *areas.entry([a.min(b), a.max(b)]).or_default() += area;
        }
    };
    side_by_side(&slices, &mut add);
    on_top(&slices, &mut add);
    (areas.into_iter())
        .filter(|(_, area)| *area > LEAST_AREA)
        .map(|(solids, area)| Contact { solids, area })
        .collect()
}

/// Walls that share a stretch of their outline and some height.
fn side_by_side(slices: &[Slice<'_>], add: &mut impl FnMut(usize, usize, f64)) {
    let mut heights: Vec<f64> = slices.iter().flat_map(|s| [s.bottom, s.top]).collect();
    heights.sort_unstable_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() <= SAME_HEIGHT);
    for &[lo, hi] in heights.array_windows::<2>() {
        let middle = f64::midpoint(lo, hi);
        let here: Vec<&Slice<'_>> = (slices.iter())
            .filter(|s| s.bottom < middle && middle < s.top)
            .collect();
        // Only outlines of slices that come close are compared.
        let boxes: Vec<Boxed> = here.iter().map(|s| s.bounds).collect();
        let mut close = vec![false; here.len()];
        sweep(&boxes, |i, j| {
            close[i] = true;
            close[j] = true;
        });
        let edges: Vec<(usize, [Xy; 2])> = (here.iter().zip(&close))
            .filter(|(_, close)| **close)
            .flat_map(|(s, _)| {
                let rings = s.region.iter().flatten();
                rings.flat_map(|ring| segments(ring).map(|e| (s.solid, e)))
            })
            .collect();
        let boxes: Vec<Boxed> = (edges.iter())
            .map(|(_, [a, b])| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                ]
            })
            .collect();
        sweep(&boxes, |i, j| {
            let ((a, first), (b, second)) = (edges[i], edges[j]);
            // Material is on the left of every edge, so walls that face each other run in
            // opposite directions.
            if a != b
                && let Some((from, to, true)) = shared(first, second)
            {
                add(a, b, (to - from) * (hi - lo));
            }
        });
    }
}

/// Faces at one height that look at each other.
fn on_top(slices: &[Slice<'_>], add: &mut impl FnMut(usize, usize, f64)) {
    let mut ends: Vec<(f64, bool, &Slice<'_>)> = (slices.iter())
        .flat_map(|s| [(s.top, true, s), (s.bottom, false, s)])
        .collect();
    ends.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    for level in ends.chunk_by(|a, b| b.0 - a.0 <= SAME_HEIGHT) {
        let boxes: Vec<Boxed> = level.iter().map(|(_, _, s)| s.bounds).collect();
        sweep(&boxes, |i, j| {
            let ((_, up, a), (_, other_up, b)) = (level[i], level[j]);
            if up != other_up && a.solid != b.solid {
                let both = combine(a.region, b.region, OverlayRule::Intersect);
                add(a.solid, b.solid, region_area(&both));
            }
        });
    }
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
