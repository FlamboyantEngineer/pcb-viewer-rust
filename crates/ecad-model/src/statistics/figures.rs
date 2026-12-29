//! What the statistics are made of: spreads of values, shares and places.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::Owner;
use crate::geometry::Point;
use crate::layer::Layer;

/// The spread of some values. The field that holds it names the unit.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Distribution {
    /// How many values there are.
    pub count: usize,
    /// The smallest.
    pub min: f64,
    /// The largest.
    pub max: f64,
    /// The mean.
    pub mean: f64,
    /// The standard deviation of the values themselves, not of a sample.
    pub std_dev: f64,
    /// The value that 1 % of the others do not reach. Percentiles lie between two values in proportion.
    pub p1: f64,
    /// The 5th percentile.
    pub p5: f64,
    /// The median.
    pub median: f64,
    /// The 95th percentile.
    pub p95: f64,
    /// The 99th percentile.
    pub p99: f64,
}

impl Distribution {
    /// The spread of `values`. `None` without a finite one.
    pub fn of(values: impl IntoIterator<Item = f64>) -> Option<Self> {
        let mut sorted: Vec<f64> = values.into_iter().filter(|v| v.is_finite()).collect();
        sorted.sort_by(f64::total_cmp);
        let (&min, &max) = (sorted.first()?, sorted.last()?);
        let count = sorted.len();
        let mean = sorted.iter().sum::<f64>() / count as f64;
        let variance = sorted.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / count as f64;
        let at = |share: f64| {
            let place = share * (count - 1) as f64;
            let low = sorted.get(place.floor() as usize).copied().unwrap_or(min);
            let high = sorted.get(place.ceil() as usize).copied().unwrap_or(max);
            low + (high - low) * place.fract()
        };
        Some(Self {
            count,
            min,
            max,
            // The sum of equal values can end a hair beside them.
            mean: mean.clamp(min, max),
            std_dev: variance.sqrt(),
            p1: at(0.01),
            p5: at(0.05),
            median: at(0.5),
            p95: at(0.95),
            p99: at(0.99),
        })
    }

    /// The spread of values with weights, such as widths with lengths. `count` is the number of values. A percentile is
    /// the first value up to which that share of all weight lies. `None` without a finite value of some weight.
    pub fn weighted(values: impl IntoIterator<Item = (f64, f64)>) -> Option<Self> {
        let is_whole = |&(v, w): &(f64, f64)| v.is_finite() && w.is_finite() && w > 0.0;
        let mut sorted: Vec<(f64, f64)> = values.into_iter().filter(is_whole).collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (&(min, _), &(max, _)) = (sorted.first()?, sorted.last()?);
        let whole: f64 = sorted.iter().map(|(_, w)| w).sum();
        let mean = sorted.iter().map(|(v, w)| v * w).sum::<f64>() / whole;
        let squares = sorted.iter().map(|(v, w)| (v - mean).powi(2) * w);
        let std_dev = (squares.sum::<f64>() / whole).sqrt();
        let mut sum = 0.0;
        let sums: Vec<f64> = sorted
            .iter()
            .map(|(_, w)| {
                sum += w;
                sum
            })
            .collect();
        let at = |share: f64| {
            // A hair less, so that rounding does not pass over the value that just reaches the share.
            let place = sums.partition_point(|&s| s < whole * share * (1.0 - 1e-12));
            sorted.get(place).map_or(max, |(v, _)| *v)
        };
        Some(Self {
            count: sorted.len(),
            min,
            max,
            mean: mean.clamp(min, max),
            std_dev,
            p1: at(0.01),
            p5: at(0.05),
            median: at(0.5),
            p95: at(0.95),
            p99: at(0.99),
        })
    }
}

/// The values from `from` up to and without `to`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Interval {
    /// The lower end.
    pub from: f64,
    /// The upper end. `None` for the last interval, which has none.
    pub to: Option<f64>,
    /// How many values lie in it.
    pub count: usize,
    /// The sum of their weights, such as a length. It is the count where the values have none.
    pub weight: f64,
    /// The share of all weight, percent.
    pub percent: f64,
}

/// Files values with their weights in the intervals that start at `starts`, which rise. Smaller values are in the
/// first one.
pub fn intervals(values: impl IntoIterator<Item = (f64, f64)>, starts: &[f64]) -> Vec<Interval> {
    let ends = starts.iter().skip(1).copied().map(Some).chain([None]);
    let mut out: Vec<Interval> = starts
        .iter()
        .zip(ends)
        .map(|(&from, to)| Interval {
            from,
            to,
            count: 0,
            weight: 0.0,
            percent: 0.0,
        })
        .collect();
    for (value, weight) in values {
        let at = starts.partition_point(|&s| s <= value).max(1) - 1;
        if let Some(interval) = out.get_mut(at) {
            interval.count += 1;
            interval.weight += weight;
        }
    }
    let whole: f64 = out.iter().map(|i| i.weight).sum();
    for interval in &mut out {
        interval.percent = percent(interval.weight, whole).unwrap_or(0.0);
    }
    out
}

/// `part` of `whole` in percent. `None` when there is no whole.
pub fn percent(part: f64, whole: f64) -> Option<f64> {
    (whole > 0.0).then(|| part / whole * 100.0)
}

/// A number of things and their share of all of them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Share {
    /// How many.
    pub count: usize,
    /// Percent of all. `None` when there are none at all.
    pub percent: Option<f64>,
}

impl Share {
    /// `count` things of `all`.
    pub fn of(count: usize, all: usize) -> Self {
        Self {
            count,
            percent: percent(count as f64, all as f64),
        }
    }
}

/// A measured value and where it was measured. The field that holds it names the unit.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Located {
    /// The value.
    pub value: f64,
    /// The layer, for a value of one layer.
    pub layer: Option<Layer>,
    /// One end of what was measured, or its place.
    pub from: Point,
    /// The other end. The same as `from` for a value of one place.
    pub to: Point,
    /// What the ends are on, where that is known: at most one for each end.
    pub owners: Vec<Owner>,
}

/// The largest amount for each unit of area that a square window of one size finds on a board.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LocalPeak {
    /// The side of the window, millimetres.
    pub window_mm: f64,
    /// The amount in the window for each square centimetre of it. The field that holds it names what is counted.
    pub peak_per_cm2: f64,
    /// The lower left corner of the window.
    pub from: Point,
    /// The upper right corner of the window.
    pub to: Point,
}

/// The one of `found` with the smallest value. The first one wins a tie.
pub(super) fn least(found: impl IntoIterator<Item = Located>) -> Option<Located> {
    found
        .into_iter()
        .reduce(|a, b| if b.value < a.value { b } else { a })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-STAT-7.1: percentiles lie between the values, and no value gives no spread.
    #[test]
    fn a_distribution_has_its_percentiles_between_the_values() {
        let d = Distribution::of((1..=101).rev().map(f64::from)).unwrap();
        assert_eq!((d.count, d.min, d.max, d.median), (101, 1.0, 101.0, 51.0));
        assert_eq!((d.p1, d.p5, d.p95, d.p99), (2.0, 6.0, 96.0, 100.0));
        assert!((d.std_dev - 850.0_f64.sqrt()).abs() < 1e-9);
        assert_eq!(Distribution::of([1.0, 2.0]).unwrap().median, 1.5);
        assert_eq!(Distribution::of([f64::NAN]), None);
    }

    /// PV-STAT-14.2: values count with their weights.
    #[test]
    fn a_weighted_distribution_counts_the_weights() {
        let d = Distribution::weighted([(3.0, 10.0), (1.0, 30.0), (2.0, 0.0)]).unwrap();
        assert_eq!((d.count, d.min, d.max, d.mean), (2, 1.0, 3.0, 1.5));
        assert_eq!((d.p5, d.median, d.p95), (1.0, 1.0, 3.0));
        assert!((d.std_dev - 0.75_f64.sqrt()).abs() < 1e-12);
        assert_eq!(Distribution::weighted([(1.0, 0.0)]), None);
    }

    /// PV-STAT-7.2: intervals keep the start and not the end, and small values are in the first.
    #[test]
    fn intervals_file_values_by_their_start() {
        let values = [(0.5, 1.0), (1.0, 1.0), (2.0, 4.0), (9.0, 2.0)];
        let found = intervals(values, &[1.0, 2.0, 3.0]);
        let counts: Vec<_> = found
            .iter()
            .map(|i| (i.count, i.weight, i.percent))
            .collect();
        assert_eq!(counts, [(2, 2.0, 25.0), (1, 4.0, 50.0), (1, 2.0, 25.0)]);
        assert_eq!((found[1].to, found[2].to), (Some(3.0), None));
        assert_eq!(intervals([(1.0, 1.0)], &[]), []);
    }
}
