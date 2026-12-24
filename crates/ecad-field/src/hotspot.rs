//! The most extreme samples of a field, for markers.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

use crate::geometry::{V3, length, sub};
use crate::{FieldError, Grid2, Samples};

/// Which values stand out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Extreme {
    /// The highest.
    #[default]
    Highest,
    /// The lowest.
    Lowest,
    /// The farthest from 0, of either sign.
    Magnitude,
}

/// One sample that stands out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hotspot {
    /// Index of the sample.
    pub sample: usize,
    /// Where it lies.
    pub point: V3,
    /// Its value as given.
    pub value: f32,
}

/// Orders a heap by how much a value stands out, then by the lower index.
#[derive(PartialEq, Eq)]
struct Rank(u32, Reverse<usize>);

impl Rank {
    fn new(value: f32, index: usize, extreme: Extreme) -> Self {
        let v = match extreme {
            Extreme::Highest => value,
            Extreme::Lowest => -value,
            Extreme::Magnitude => value.abs(),
        };
        // Adding 0 makes one zero of the two. The bits then run in the order of the numbers.
        let bits = (v + 0.0).to_bits();
        let sign = 1 << 31;
        let key = if bits & sign == 0 { bits | sign } else { !bits };
        Self(key, Reverse(index))
    }
}

impl Ord for Rank {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.0, self.1).cmp(&(other.0, other.1))
    }
}

impl PartialOrd for Rank {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// At most `count` samples that stand out, the most extreme first. Each lies at least `separation`
/// millimetres from the ones before it, so one peak does not take every place. Of equal values the
/// lower index comes first. Samples without a value are left out.
///
/// # Errors
/// [`FieldError::Length`] when there is not one position for each sample, [`FieldError::Range`]
/// when the separation is not a number of at least 0 or a position is not finite.
pub fn hotspots(
    positions: &[V3],
    samples: &Samples,
    extreme: Extreme,
    count: usize,
    separation: f64,
) -> Result<Vec<Hotspot>, FieldError> {
    if positions.len() != samples.len() {
        return Err(FieldError::Length {
            expected: samples.len(),
            got: positions.len(),
        });
    }
    if !positions.iter().flatten().all(|v| v.is_finite()) {
        return Err(FieldError::Range);
    }
    pick(|i| positions[i], samples, extreme, count, separation)
}

/// [`hotspots`] of a grid.
///
/// # Errors
/// [`FieldError::Range`] when the separation is not a number of at least 0.
pub fn grid_hotspots(
    grid: &Grid2,
    extreme: Extreme,
    count: usize,
    separation: f64,
) -> Result<Vec<Hotspot>, FieldError> {
    let width = grid.size()[0];
    let place = |i| grid.position(i % width, i / width);
    pick(place, grid.samples(), extreme, count, separation)
}

fn pick(
    place: impl Fn(usize) -> V3,
    samples: &Samples,
    extreme: Extreme,
    count: usize,
    separation: f64,
) -> Result<Vec<Hotspot>, FieldError> {
    if !(separation.is_finite() && separation >= 0.0) {
        return Err(FieldError::Range);
    }
    let mut found: Vec<Hotspot> = Vec::new();
    if count == 0 {
        return Ok(found);
    }
    // A heap is made in linear time and sorts no more than what is looked at.
    let mut heap: BinaryHeap<Rank> = samples
        .iter()
        .enumerate()
        .filter_map(|(i, r)| Some(Rank::new(r.value()?, i, extreme)))
        .collect();
    while found.len() < count
        && let Some(Rank(_, Reverse(sample))) = heap.pop()
    {
        let point = place(sample);
        let apart = found
            .iter()
            .all(|h| length(sub(h.point, point)) >= separation);
        if let (true, Some(value)) = (apart, samples.get(sample).value()) {
            found.push(Hotspot {
                sample,
                point,
                value,
            });
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Plane, Reading, Validity};

    fn line(values: &[f32]) -> (Vec<V3>, Samples) {
        let places = (0..values.len()).map(|i| [i as f64, 0.0, 0.0]).collect();
        (places, Samples::new(values.to_vec()))
    }

    fn indices(found: &[Hotspot]) -> Vec<usize> {
        found.iter().map(|h| h.sample).collect()
    }

    #[test]
    fn extremes_keep_their_distance_and_their_sign() {
        let (at, s) = line(&[1.0, 9.0, 8.0, 0.0, -10.0, 7.0, f32::NAN, 7.0]);
        let find = |extreme, count, separation| {
            indices(&hotspots(&at, &s, extreme, count, separation).unwrap())
        };
        assert_eq!(find(Extreme::Highest, 3, 0.0), [1, 2, 5]);
        assert_eq!(find(Extreme::Highest, 3, 2.0), [1, 5, 7]);
        // At exactly the separation a sample still counts, just below it does not.
        assert_eq!(find(Extreme::Highest, 2, 4.0), [1, 5]);
        assert_eq!(find(Extreme::Highest, 2, 4.001), [1, 7]);
        assert_eq!(find(Extreme::Lowest, 2, 0.0), [4, 3]);
        assert_eq!(find(Extreme::Magnitude, 2, 0.0), [4, 1]);
        assert_eq!(find(Extreme::Highest, 0, 0.0), [0_usize; 0]);
        assert_eq!(find(Extreme::Highest, usize::MAX, 0.0).len(), 7);
        let lowest = hotspots(&at, &s, Extreme::Magnitude, 1, 0.0).unwrap();
        assert_eq!((lowest[0].value, lowest[0].point), (-10.0, [4.0, 0.0, 0.0]));
    }

    #[test]
    fn equal_values_go_by_index_also_for_both_zeros() {
        let (at, s) = line(&[-0.0, 0.0, -1.0, 0.0, -0.0]);
        for extreme in [Extreme::Highest, Extreme::Lowest, Extreme::Magnitude] {
            let found = indices(&hotspots(&at, &s, extreme, 5, 0.0).unwrap());
            let zeros: Vec<_> = found.into_iter().filter(|i| *i != 2).collect();
            assert_eq!(zeros, [0, 1, 3, 4], "{extreme:?}");
        }
    }

    #[test]
    fn both_peaks_of_a_grid_are_found() {
        let plane = Plane::across([5.0, 5.0, 1.0], [0.0, 0.0, 1.0]).unwrap();
        let peak = |p: V3, at: V3| (-length(sub(p, at)).powi(2)).exp();
        let (high, low) = ([3.0, 4.0, 1.0], [7.0, 6.0, 1.0]);
        let grid = Grid2::over(&plane, [-5.0, -5.0], [5.0, 5.0], [41, 41], |p| {
            if p[0] > 9.0 {
                return Reading::None(Validity::Masked);
            }
            Reading::Value((2.0 * peak(p, high) + peak(p, low)) as f32)
        })
        .unwrap();
        let found = grid_hotspots(&grid, Extreme::Highest, 2, 2.0).unwrap();
        assert!(length(sub(found[0].point, high)) < 1e-9);
        assert!(length(sub(found[1].point, low)) < 1e-9);
        for h in &found {
            assert_eq!(grid.samples().get(h.sample), Reading::Value(h.value));
        }
    }

    #[test]
    fn unusable_input_is_refused() {
        let (mut at, s) = line(&[1.0, 2.0]);
        for separation in [-1.0, f64::NAN, f64::INFINITY] {
            let got = hotspots(&at, &s, Extreme::Highest, 1, separation);
            assert_eq!(got, Err(FieldError::Range));
        }
        let short = hotspots(&at[..1], &s, Extreme::Highest, 1, 0.0);
        assert_eq!(
            short,
            Err(FieldError::Length {
                expected: 2,
                got: 1
            })
        );
        at[1][2] = f64::NAN;
        let got = hotspots(&at, &s, Extreme::Highest, 1, 0.0);
        assert_eq!(got, Err(FieldError::Range));
    }
}
