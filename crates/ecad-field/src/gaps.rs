//! Where a field has no value: samples without one that lie together, and why.

use std::cmp::Reverse;

use crate::geometry::{V3, add, length, scaled, sub};
use crate::{Grid2, Samples, Validity, Value};

/// Samples that lie together and have no value for the same reason.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GapRegion {
    /// Why there is no value.
    pub why: Validity,
    /// How many samples it has.
    pub samples: usize,
    /// The one nearest to the middle of the region, which can itself lie outside it.
    pub sample: usize,
    /// Where that sample lies.
    pub at: V3,
    /// The lowest corner of the box that holds the samples.
    pub low: V3,
    /// The highest corner of it.
    pub high: V3,
}

/// The regions of a field without a value, the largest first.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GapRegions {
    /// Those with the most samples.
    pub regions: Vec<GapRegion>,
    /// How many more there are.
    pub left_out: usize,
}

const NONE: u32 = u32::MAX;

/// The first sample of the region that `i` is in. Shortens the way to it.
fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while parent[i as usize] != i {
        let up = parent[parent[i as usize] as usize];
        parent[i as usize] = up;
        i = up;
    }
    i
}

/// Joins samples without a value that `links` connects and that have the same reason. `place` gives
/// where a sample lies, or `None` for one that is not to be counted. At most `most` regions are
/// listed. Links to samples that do not exist are passed over.
pub fn gap_regions<T: Value>(
    samples: &Samples<T>,
    place: impl Fn(usize) -> Option<V3>,
    links: impl IntoIterator<Item = [usize; 2]>,
    most: usize,
) -> GapRegions {
    let why = |i: usize| samples.get(i).validity();
    let gaps = |i: usize| why(i) != Validity::Valid && place(i).is_some();
    let mut parent: Vec<u32> = (0..samples.len())
        .map(|i| if gaps(i) { i as u32 } else { NONE })
        .collect();
    if parent.iter().all(|p| *p == NONE) {
        return GapRegions::default();
    }
    for [a, b] in links {
        let there = |i: usize| parent.get(i).is_some_and(|p| *p != NONE);
        if there(a) && there(b) && why(a) == why(b) {
            let (a, b) = (root(&mut parent, a as u32), root(&mut parent, b as u32));
            parent[a.max(b) as usize] = a.min(b);
        }
    }
    let mut regions: Vec<GapRegion> = Vec::new();
    let mut sums: Vec<V3> = Vec::new();
    // The number of the region of each sample. The first sample of a region has the lowest index.
    let mut region: Vec<u32> = vec![NONE; samples.len()];
    for i in 0..samples.len() {
        if parent[i] == NONE {
            continue;
        }
        let Some(at) = place(i) else {
            continue;
        };
        let first = root(&mut parent, i as u32) as usize;
        if first == i {
            region[i] = regions.len() as u32;
            regions.push(GapRegion {
                why: why(i),
                samples: 0,
                sample: i,
                at,
                low: at,
                high: at,
            });
            sums.push([0.0; 3]);
        }
        region[i] = region[first];
        let k = region[i] as usize;
        let r = &mut regions[k];
        r.samples += 1;
        r.low = std::array::from_fn(|c| r.low[c].min(at[c]));
        r.high = std::array::from_fn(|c| r.high[c].max(at[c]));
        sums[k] = add(sums[k], at);
    }
    let middle = |k: usize, r: &GapRegion| scaled(sums[k], 1.0 / r.samples as f64);
    let mut best = vec![f64::INFINITY; regions.len()];
    for (i, k) in region.iter().enumerate().filter(|(_, k)| **k != NONE) {
        let k = *k as usize;
        let Some(at) = place(i) else {
            continue;
        };
        let away = length(sub(at, middle(k, &regions[k])));
        if away < best[k] {
            best[k] = away;
            (regions[k].sample, regions[k].at) = (i, at);
        }
    }
    // A stable sort: of equal ones the one with the lowest sample stays first.
    regions.sort_by_key(|r| Reverse(r.samples));
    let left_out = regions.len().saturating_sub(most);
    regions.truncate(most);
    GapRegions { regions, left_out }
}

/// [`gap_regions`] of a grid, whose samples touch along its two directions.
pub fn grid_gaps<T: Value>(grid: &Grid2<T>, most: usize) -> GapRegions {
    let width = grid.size()[0];
    let place = |i| Some(grid.position(i % width, i / width));
    gap_regions(grid.samples(), place, grid_links(grid.size()), most)
}

/// The pairs of neighbours in a grid of this size.
pub fn grid_links([width, height]: [usize; 2]) -> impl Iterator<Item = [usize; 2]> {
    let count = width.saturating_mul(height);
    (0..count).flat_map(move |i| {
        let right = (i % width + 1 < width).then_some([i, i + 1]);
        let up = (i / width + 1 < height).then_some([i, i + width]);
        right.into_iter().chain(up)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Plane, Reading};

    fn grid(signs: [&str; 4]) -> Grid2 {
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        Grid2::over(&plane, [0.0, 0.0], [5.0, 3.0], [6, 4], |p| {
            let sign = signs[p[1].round() as usize].as_bytes()[p[0].round() as usize];
            match sign {
                b'm' => Reading::None(Validity::Masked),
                b'-' => Reading::None(Validity::Missing),
                b'n' => Reading::None(Validity::NotFinite),
                _ => Reading::Value(1.0),
            }
        })
        .unwrap()
    }

    #[test]
    fn regions_are_split_by_reason_and_by_values_between_them() {
        let grid = grid(["mm.n..", "m-....", ".-..mm", "....mm"]);
        let found = grid_gaps(&grid, 10);
        let short: Vec<_> = found.regions.iter().map(|r| (r.why, r.samples)).collect();
        assert_eq!(
            short,
            [
                (Validity::Masked, 4),
                (Validity::Masked, 3),
                (Validity::Missing, 2),
                (Validity::NotFinite, 1),
            ]
        );
        let square = found.regions[0];
        assert_eq!(
            (square.low, square.high),
            ([4.0, 2.0, 0.0], [5.0, 3.0, 0.0])
        );
        // The middle of the bent one is nearest to its corner.
        assert_eq!(
            (found.regions[1].sample, found.regions[1].at),
            (0, [0.0; 3])
        );
        assert_eq!(found.left_out, 0);
        let few = grid_gaps(&grid, 1);
        assert_eq!((few.regions.len(), few.left_out), (1, 3));
        assert_eq!(few.regions[0], square);
    }

    #[test]
    fn a_whole_grid_of_values_has_none_and_an_empty_one_is_one_region() {
        assert_eq!(grid_gaps(&grid(["......"; 4]), 9), GapRegions::default());
        let all = grid_gaps(&grid(["------"; 4]), 9);
        assert_eq!((all.regions.len(), all.regions[0].samples), (1, 24));
    }

    #[test]
    fn samples_without_a_place_do_not_count() {
        let s = Samples::new(vec![f32::NAN; 4]);
        let place = |i: usize| (i != 1).then_some([i as f64, 0.0, 0.0]);
        let found = gap_regions(&s, place, [[0, 1], [1, 2], [2, 3], [3, 9]], 9);
        let counts: Vec<_> = found.regions.iter().map(|r| r.samples).collect();
        assert_eq!(counts, [2, 1]);
    }
}
