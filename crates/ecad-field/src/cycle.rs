//! Numbers that swing with one frequency, kept once for all moments of a cycle.
//!
//! [`phasor::instant`](crate::phasor::instant) makes a new list for each angle. A [`Cycle`] keeps the
//! amplitudes, and the [`Samples`] of a moment only add an angle to them. So playing a cycle costs
//! neither time nor memory for each frame, and a renderer that has the amplitudes needs two numbers
//! for the next one.

use std::sync::{Arc, OnceLock};

use crate::phasor::{Complex, Component, Phasor, TimeSign, moment, sin_cos};
use crate::sample::Stamp;
use crate::{Reading, Samples, Stats, Validity, blend};

/// The two parts of what swings. At the angle `a` it is `first cos a + second sin a`.
#[derive(Debug, Clone, PartialEq)]
pub enum Amplitudes {
    /// A number with its sign: the first and the second part of each sample.
    Number(Vec<[f32; 2]>),
    /// The length of a vector: the first and the second part of each sample.
    Length(Vec<[[f32; 3]; 2]>),
}

impl Amplitudes {
    fn len(&self) -> usize {
        match self {
            Self::Number(list) => list.len(),
            Self::Length(list) => list.len(),
        }
    }
}

#[derive(Debug)]
struct Inner {
    amplitudes: Amplitudes,
    validity: Option<Vec<Validity>>,
    stamp: Arc<Stamp>,
    stats: OnceLock<Stats>,
}

/// A number at each place that swings with the angle `ωt`. Clones share the amplitudes.
///
/// ```
/// use ecad_field::{Cycle, Reading, Samples, TimeSign};
///
/// // 3 + 4j under exp(+jωt).
/// let cycle = Cycle::number(&Samples::new(vec![[3.0, 4.0]]), TimeSign::Plus);
/// assert_eq!(cycle.at(0.0).get(0), Reading::Value(3.0));
/// assert_eq!(cycle.at(90.0).get(0), Reading::Value(-4.0));
/// assert_eq!(cycle.stats().bounds, Some((-5.0, 5.0)));
/// ```
#[derive(Debug, Clone)]
pub struct Cycle(Arc<Inner>);

/// The list and the validity of readings, whose reasons go first.
fn parted<T: Default>(
    readings: impl Iterator<Item = Reading<T>>,
) -> (Vec<T>, Option<Vec<Validity>>) {
    let (list, validity): (Vec<T>, Vec<Validity>) = readings
        .map(|r| match r {
            Reading::Value(v) => (v, Validity::Valid),
            Reading::None(why) => (T::default(), why),
        })
        .unzip();
    let gaps = validity.iter().any(|v| *v != Validity::Valid);
    (list, gaps.then_some(validity))
}

fn over<T, U>(r: Reading<T>, f: impl FnOnce(T) -> U) -> Reading<U> {
    match r {
        Reading::Value(v) => Reading::Value(f(v)),
        Reading::None(why) => Reading::None(why),
    }
}

impl Cycle {
    fn new(amplitudes: Amplitudes, validity: Option<Vec<Validity>>) -> Self {
        Self(Arc::new(Inner {
            amplitudes,
            validity,
            stamp: Stamp::new(),
            stats: OnceLock::new(),
        }))
    }

    /// Numbers given as complex peak amplitudes.
    #[must_use]
    pub fn number(amplitudes: &Samples<Complex>, sign: TimeSign) -> Self {
        let readings = amplitudes.iter().map(|r| over(r, |z| parts(z, sign)));
        let (list, validity) = parted(readings);
        Self::new(Amplitudes::Number(list), validity)
    }

    /// A component of vectors: along an axis the number with its sign, for [`Component::Magnitude`]
    /// the length that the vector has at each moment.
    #[must_use]
    pub fn component(phasors: &Samples<Phasor>, which: Component, sign: TimeSign) -> Self {
        if let Some(axis) = which.axis() {
            let readings = phasors.iter().map(|r| over(r, |p| parts(p[axis], sign)));
            let (list, validity) = parted(readings);
            return Self::new(Amplitudes::Number(list), validity);
        }
        let readings = phasors.iter().map(|r| over(r, |p| halves(p, sign)));
        let (list, validity) = parted(readings);
        Self::new(Amplitudes::Length(list), validity)
    }

    /// The numbers at the angle `ωt`, in degrees. They are worked out where they are read.
    ///
    /// An angle that is not finite gives samples that are [`Validity::NotFinite`].
    #[must_use]
    pub fn at(&self, degrees: f64) -> Samples {
        Samples::turned_to(self, degrees)
    }

    /// Number of samples.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.amplitudes.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The amplitudes, 0 where there is none.
    #[must_use]
    pub fn amplitudes(&self) -> &Amplitudes {
        &self.0.amplitudes
    }

    /// Whether a sample has an amplitude, or why not.
    #[must_use]
    pub fn validity(&self, i: usize) -> Validity {
        match &self.0.validity {
            _ if i >= self.len() => Validity::Missing,
            Some(list) => list.get(i).copied().unwrap_or(Validity::Missing),
            None => Validity::Valid,
        }
    }

    pub(crate) fn stamp(&self) -> &Arc<Stamp> {
        &self.0.stamp
    }

    /// The factors of the first and the second part at an angle in degrees. Exact at quarter turns.
    #[must_use]
    pub fn factors(degrees: f64) -> [f64; 2] {
        let (s, c) = sin_cos(degrees);
        [c, s]
    }

    pub(crate) fn read(&self, i: usize, by: [f64; 2]) -> Reading {
        match self.validity(i) {
            Validity::Valid => Reading::Value(match &self.0.amplitudes {
                Amplitudes::Number(list) => list.get(i).map_or(0.0, |[a, b]| moment(*a, *b, by)),
                Amplitudes::Length(list) => list
                    .get(i)
                    .map_or(0.0, |parts| Component::Magnitude.of(moments(parts, by))),
            }),
            why => Reading::None(why),
        }
    }

    /// What the numbers do over the whole cycle, for one scale and one legend at every moment: the
    /// bounds hold each of them always, and one that is 0 or negative at some moment counts as such.
    /// The smallest above 0 is the smallest that a sample swings to, but no less than a thousandth of
    /// the greatest it reaches: a length that nearly gets to 0 would leave most of a logarithmic scale
    /// without a value. For one that does get to 0 it is the greatest. [`Stats::swings_down_to`] says
    /// how far below that the numbers get. Worked out once.
    #[must_use]
    pub fn stats(&self) -> Stats {
        *self.0.stats.get_or_init(|| {
            // Each reaches both ends, so two sets have all that one moment after another has.
            let ends = |i: usize| match self.validity(i) {
                Validity::Valid => Reading::Value(self.reach(i)),
                why => Reading::None(why),
            };
            let most = Stats::of((0..self.len()).map(|i| over(ends(i), |[_, most]| most)));
            let least = (0..self.len()).filter_map(|i| Some(ends(i).value()?[0]));
            let non_positive = least.clone().filter(|v| *v <= 0.0).count();
            let low = least.fold(f32::INFINITY, f32::min);
            let mut stats = Stats {
                bounds: most.bounds.map(|(lo, hi)| (lo.min(low), hi)),
                non_positive,
                ..most
            };
            let least_of = |a: Option<f32>, b: f32| Some(a.map_or(b, |a| a.min(b)));
            for [least, most] in (0..self.len()).filter_map(|i| ends(i).value()) {
                if most <= 0.0 {
                    continue;
                }
                let shown = if least > 0.0 {
                    least.max(most * NEARLY_ZERO)
                } else {
                    most
                };
                stats.smallest_positive = least_of(stats.smallest_positive, shown);
                if least < shown {
                    stats.swings_down_to = least_of(stats.swings_down_to, least.max(0.0));
                }
            }
            stats
        })
    }

    /// The least and the greatest that a sample is during the cycle.
    fn reach(&self, i: usize) -> [f32; 2] {
        match &self.0.amplitudes {
            Amplitudes::Number(list) => {
                let [a, b] = list.get(i).copied().unwrap_or_default().map(f64::from);
                let most = a.hypot(b) as f32;
                [-most, most]
            }
            Amplitudes::Length(list) => {
                axes(list.get(i).copied().unwrap_or_default()).map(|v| v as f32)
            }
        }
    }

    /// This cycle less another, sample by sample. `None` for lengths, whose difference does not
    /// swing as they do, and for lists of different lengths.
    #[must_use]
    pub fn less(&self, other: &Self) -> Option<Self> {
        let (Amplitudes::Number(a), Amplitudes::Number(b)) =
            (&self.0.amplitudes, &other.0.amplitudes)
        else {
            return None;
        };
        if a.len() != b.len() {
            return None;
        }
        let readings = a.iter().zip(b).enumerate().map(|(i, (a, b))| {
            match (self.validity(i), other.validity(i)) {
                (Validity::Valid, Validity::Valid) => Reading::Value([a[0] - b[0], a[1] - b[1]]),
                // Of two reasons the first in order, as for any difference.
                (a, b) => {
                    let of = |v| match v {
                        Validity::Valid => Reading::Value(0.0_f32),
                        why => Reading::None(why),
                    };
                    Reading::None(blend(&[(of(a), 1.0), (of(b), 1.0)]).validity())
                }
            }
        });
        let finite = readings.map(|r| match r {
            Reading::Value(v) if !v.iter().all(|v| v.is_finite()) => {
                Reading::None(Validity::NotFinite)
            }
            other => other,
        });
        let (list, validity) = parted(finite);
        Some(Self::new(Amplitudes::Number(list), validity))
    }
}

/// The part of its greatest length up to which a length counts as nearly 0.
const NEARLY_ZERO: f32 = 1e-3;

/// What a complex amplitude has of the cosine and of the sine.
pub(crate) fn parts([re, im]: Complex, sign: TimeSign) -> [f32; 2] {
    match sign {
        TimeSign::Plus => [re, -im],
        TimeSign::Minus => [re, im],
    }
}

/// What a complex vector has of the cosine and of the sine.
pub(crate) fn halves(p: Phasor, sign: TimeSign) -> [[f32; 3]; 2] {
    let each = p.map(|z| parts(z, sign));
    [0, 1].map(|k| each.map(|c| c[k]))
}

/// The vector at a moment.
pub(crate) fn moments([a, b]: &[[f32; 3]; 2], by: [f64; 2]) -> [f32; 3] {
    std::array::from_fn(|k| moment(a[k], b[k], by))
}

/// The short and the long half axis of the ellipse that a vector's tip runs along.
pub(crate) fn axes([a, b]: [[f32; 3]; 2]) -> [f64; 2] {
    // The squared length is half the sum of the squares, plus a part at twice the frequency.
    let dot = |a: [f32; 3], b: [f32; 3]| -> f64 {
        a.iter()
            .zip(b)
            .map(|(a, b)| f64::from(*a) * f64::from(b))
            .sum()
    };
    let (aa, bb) = (dot(a, a), dot(b, b));
    let swing = f64::hypot(aa - bb, 2.0 * dot(a, b));
    let [least, most] = [aa + bb - swing, aa + bb + swing].map(|v| v / 2.0);
    // What rounding leaves of a vector that swings along a line has no width.
    let least = if least <= most * 1e-12 { 0.0 } else { least };
    [least.sqrt(), most.sqrt()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phasor::{component, instant};
    use crate::{ColorScale, Mapping, Position};

    fn phasors() -> Samples<Phasor> {
        Samples::from_readings([
            Reading::Value([[2.0, 0.0], [0.0, -2.0], [0.0, 0.0]]),
            Reading::Value([[1.0, 0.5], [-2.0, 0.3], [0.7, 1.9]]),
            Reading::None(Validity::Masked),
            Reading::Value([[1.0, 1.0], [-3.0, -3.0], [0.0, 0.0]]),
            Reading::Value([[f32::NAN, 0.0]; 3]),
        ])
    }

    #[test]
    fn a_moment_of_a_cycle_is_what_the_phasors_give_then() {
        for sign in [TimeSign::Plus, TimeSign::Minus] {
            for which in [
                Component::X,
                Component::Y,
                Component::Z,
                Component::Magnitude,
            ] {
                let cycle = Cycle::component(&phasors(), which, sign);
                for degrees in [0.0, 37.0, 45.0, 90.0, 180.0, 225.0, 359.0, -400.0, f64::NAN] {
                    let want = component(&instant(&phasors(), sign, degrees), which);
                    let got = cycle.at(degrees);
                    assert!(
                        got.iter().eq(want.iter()),
                        "{sign:?} {which:?} at {degrees}"
                    );
                }
            }
        }
    }

    #[test]
    fn all_moments_share_what_is_stored() {
        let cycle = Cycle::component(&phasors(), Component::X, TimeSign::Plus);
        let (a, b) = (cycle.at(10.0), cycle.at(20.0));
        assert_ne!(a.version(), b.version(), "the numbers differ");
        assert!(Arc::ptr_eq(a.stamp(), b.stamp()));
        let list: Vec<f32> = a.iter().map(|r| r.value().unwrap_or(0.0)).collect();
        assert_eq!(a.values()[..], list, "the list for who needs one");
        let again = b.turned(10.0).unwrap();
        assert!(again.iter().eq(a.iter()));
        assert!(Samples::new(vec![1.0_f32]).turned(10.0).is_none());
        let gone = Arc::downgrade(a.stamp());
        drop((a, b, again, cycle));
        assert_eq!(
            gone.strong_count(),
            0,
            "nothing keeps it when the samples are gone"
        );
    }

    #[test]
    fn the_bounds_of_a_cycle_are_those_of_all_its_moments() {
        for which in [Component::X, Component::Z, Component::Magnitude] {
            let cycle = Cycle::component(&phasors(), which, TimeSign::Plus);
            let every = (0..3600).map(|i| Stats::of(cycle.at(f64::from(i) * 0.1).iter()));
            let all = every.reduce(Stats::union).unwrap();
            let got = cycle.stats();
            let (lo, hi) = got.bounds.unwrap();
            let (low, high) = all.bounds.unwrap();
            assert!(
                lo <= low && (lo - low).abs() < 2e-3,
                "{which:?}: {lo} {low}"
            );
            assert!(
                hi >= high - 1e-6 && (hi - high).abs() < 1e-4,
                "{which:?}: {hi} {high}"
            );
            assert_eq!((got.valid, got.masked, got.not_finite), (3, 1, 1));
        }
        let turning = Cycle::component(&phasors(), Component::Magnitude, TimeSign::Plus);
        // Only the vector that swings along a line gets to 0.
        assert_eq!(turning.stats().non_positive, 1);
    }

    /// PV-FIELD-2.3
    #[test]
    fn a_logarithmic_scale_holds_every_length_of_a_turning_vector() {
        let turning = |a: f32, b: f32| Reading::Value([[a, 0.0], [0.0, -b], [0.0, 0.0]]);
        let of = |list: Vec<Reading<Phasor>>| {
            let phasors = Samples::from_readings(list);
            Cycle::component(&phasors, Component::Magnitude, TimeSign::Plus)
        };
        let cycle = of(vec![turning(1.0, 5.0), turning(40.0, 50.0)]);
        let scale = ColorScale::automatic(Mapping::Log, &cycle.stats());
        let scale = scale.unwrap().unwrap();
        for degrees in 0..360 {
            for v in cycle.at(f64::from(degrees)).iter() {
                let at = scale.position(v.value().unwrap());
                assert!(matches!(at, Position::At(_)), "{v:?} at {degrees}");
            }
        }
        // One that comes close to 0 does not stretch the scale over decades without values.
        let thin = of(vec![turning(1e-5, 5.0)]).stats();
        assert!((thin.smallest_positive.unwrap() - 5e-3).abs() < 1e-8);
        assert!((thin.swings_down_to.unwrap() - 1e-5).abs() < 1e-9);
        let line = of(vec![turning(0.0, 5.0)]).stats();
        assert_eq!((line.smallest_positive, line.non_positive), (Some(5.0), 1));
        assert_eq!(line.union(thin).swings_down_to, Some(0.0));
        assert_eq!(cycle.stats().swings_down_to, None);
    }

    #[test]
    fn a_difference_swings_as_the_two_do() {
        let of = |z: Complex, sign| {
            let list = [
                Reading::Value(z),
                Reading::Value(z),
                Reading::None(Validity::Missing),
            ];
            Cycle::number(&Samples::from_readings(list), sign)
        };
        let (a, b) = (
            of([3.0, 1.0], TimeSign::Plus),
            of([1.0, 2.0], TimeSign::Minus),
        );
        let less = a.less(&b).unwrap();
        for degrees in [0.0, 30.0, 90.0, 200.0] {
            let value = |c: &Cycle| c.at(degrees).get(1).value().unwrap();
            assert!(
                (value(&less) - (value(&a) - value(&b))).abs() < 1e-6,
                "{degrees}"
            );
            assert_eq!(less.at(degrees).get(2), Reading::None(Validity::Missing));
        }
        let length = Cycle::component(&phasors(), Component::Magnitude, TimeSign::Plus);
        assert!(length.less(&length).is_none());
    }
}
