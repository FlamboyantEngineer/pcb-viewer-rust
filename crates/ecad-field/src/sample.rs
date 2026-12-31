//! Values with what is known about each of them. A value that is not there is never drawn or
//! reported as a number.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use crate::{Cycle, FieldError};

/// A quantity a field can hold at a point: a scalar, a vector, or a complex vector.
pub trait Value: Copy + Default + PartialEq + Send + Sync + std::fmt::Debug + 'static {
    /// Whether every component is a number.
    fn is_finite(&self) -> bool;
    /// The mix of values by weights that make 1 together. No component leaves the least and the
    /// greatest of those given, also not by rounding.
    fn weighted(parts: &[(Self, f32)]) -> Self;
}

impl Value for f32 {
    fn is_finite(&self) -> bool {
        f32::is_finite(*self)
    }

    fn weighted(parts: &[(Self, f32)]) -> Self {
        let mut parts = parts.iter().copied();
        let Some((first, weight)) = parts.next() else {
            return 0.0;
        };
        let start = (first * weight, first, first);
        let (sum, least, most) = parts.fold(start, |(sum, least, most), (v, w)| {
            (sum + v * w, least.min(v), most.max(v))
        });
        // As field.frag does it. A value just past the samples would be past the end of the scale.
        sum.max(least).min(most)
    }
}

impl<T: Value, const N: usize> Value for [T; N]
where
    [T; N]: Default,
{
    fn is_finite(&self) -> bool {
        self.iter().all(Value::is_finite)
    }

    fn weighted(parts: &[(Self, f32)]) -> Self {
        // No array here is longer than the eight corners of a cell.
        std::array::from_fn(|i| {
            let mut one = [(T::default(), 0.0); 8];
            let n = parts.len().min(one.len());
            for (o, (v, w)) in one.iter_mut().zip(parts) {
                *o = (v[i], *w);
            }
            T::weighted(&one[..n])
        })
    }
}

/// Why a sample has no value to show, or that it has one. Of several reasons the lowest is given, so
/// the order of the variants counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Validity {
    /// The value counts, also when it is 0.
    #[default]
    Valid = 0,
    /// The host excluded it: inside a conductor, a hole, another region.
    Masked = 1,
    /// Nothing was computed there.
    Missing = 2,
    /// The value given is not a number.
    NotFinite = 3,
}

impl Validity {
    /// Why what depends on all of these has no value. `None` when each is valid.
    pub(crate) fn reason(all: impl IntoIterator<Item = Self>) -> Option<Self> {
        all.into_iter().filter(|v| *v != Self::Valid).min()
    }
}

/// What a field holds at a place.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Reading<T = f32> {
    /// The value.
    Value(T),
    /// No value, and why. Never [`Validity::Valid`].
    None(Validity),
}

impl<T: Copy> Reading<T> {
    /// What `f` makes of the value. Without one the reason stays.
    #[must_use]
    pub fn and_then<U>(self, f: impl FnOnce(T) -> Reading<U>) -> Reading<U> {
        match self {
            Self::Value(v) => f(v),
            Self::None(why) => Reading::None(why),
        }
    }

    /// The value, when there is one.
    pub fn value(self) -> Option<T> {
        match self {
            Self::Value(v) => Some(v),
            Self::None(_) => None,
        }
    }

    /// [`Validity::Valid`] for a value, else the reason.
    pub fn validity(self) -> Validity {
        match self {
            Self::Value(_) => Validity::Valid,
            Self::None(why) => why,
        }
    }
}

/// Combines readings by weight. One corner without a value leaves the whole without one: a
/// value is never spread over a gap. Of several reasons the first in the order masked, missing,
/// not a number is given. Corners with weight 0 do not count. At most eight corners are read.
/// Rounding never takes the result past the corners, so equal ones give exactly their value.
pub fn blend<T: Value>(corners: &[(Reading<T>, f32)]) -> Reading<T> {
    let mut parts = [(T::default(), 0.0); 8];
    let mut n = 0;
    let mut worst: Option<Validity> = None;
    for &(reading, weight) in corners.iter().filter(|(_, w)| *w > 0.0).take(parts.len()) {
        match reading {
            Reading::Value(v) => {
                parts[n] = (v, weight);
                n += 1;
            }
            Reading::None(why) => {
                worst = Some(worst.map_or(why, |w| w.min(why)));
            }
        }
    }
    match worst {
        Some(why) => Reading::None(why),
        None if n == 0 => Reading::None(Validity::Missing),
        None => Reading::Value(T::weighted(&parts[..n])),
    }
}

/// The values of readings, the default where there is none, and the validities when one has a reason.
pub(crate) fn parted<T: Copy + Default>(
    readings: impl IntoIterator<Item = Reading<T>>,
) -> (Vec<T>, Option<Vec<Validity>>) {
    let readings = readings.into_iter();
    let expected = readings.size_hint().0;
    let (mut values, mut validity) = (Vec::with_capacity(expected), None);
    for reading in readings {
        let why = reading.validity();
        // A dense field needs no parallel list. Fill its prefix only at the first gap.
        if why != Validity::Valid && validity.is_none() {
            let mut list = Vec::with_capacity(expected);
            list.resize(values.len(), Validity::Valid);
            validity = Some(list);
        }
        if let Some(list) = &mut validity {
            list.push(why);
        }
        values.push(reading.value().unwrap_or_default());
    }
    (values, validity)
}

/// Names numbers that are stored once, for as long as something still has them. A renderer that keeps
/// them too can hold a [`Weak`](std::sync::Weak) of it, to know when they are gone.
#[derive(Debug, PartialEq, Eq)]
pub struct Stamp(u64);

impl Stamp {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(next_version()))
    }

    /// Differs between any two lists stored in this process.
    #[must_use]
    pub fn number(&self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone)]
enum Numbers<T> {
    Given {
        values: Arc<[T]>,
        validity: Option<Arc<[Validity]>>,
    },
    /// Worked out where they are read. Only numbers of this kind have one.
    Moment {
        cycle: Cycle,
        degrees: f64,
        factors: [f64; 2],
        read: fn(&Cycle, usize, [f64; 2]) -> Reading<T>,
        /// All of them, once something asks for the list.
        list: Arc<OnceLock<Arc<[T]>>>,
    },
}

/// Values by index, with their validity. Clones share the numbers. Every new set has its own
/// [`Self::version`], and what it is stored as has a [`Self::stamp`], by which a renderer knows what
/// it has already uploaded.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(
        try_from = "crate::json::RawSamples<Vec<T>>",
        bound(deserialize = "T: Value + serde::Deserialize<'de>")
    )
)]
pub struct Samples<T = f32> {
    numbers: Numbers<T>,
    version: u64,
    stamp: Arc<Stamp>,
}

/// A number never given before in this process.
pub(crate) fn next_version() -> u64 {
    static VERSION: AtomicU64 = AtomicU64::new(1);
    VERSION.fetch_add(1, Ordering::Relaxed)
}

impl Samples {
    pub(crate) fn turned_to(cycle: &Cycle, degrees: f64) -> Self {
        if !degrees.is_finite() {
            let readings = (0..cycle.len()).map(|i| match cycle.validity(i) {
                Validity::Valid => Reading::None(Validity::NotFinite),
                why => Reading::None(why),
            });
            return Self::from_readings(readings);
        }
        Self {
            numbers: Numbers::Moment {
                cycle: cycle.clone(),
                degrees,
                factors: Cycle::factors(degrees),
                read: Cycle::read,
                list: Arc::default(),
            },
            version: next_version(),
            stamp: Arc::clone(cycle.stamp()),
        }
    }

    /// The same cycle at another angle in degrees. `None` when these are not the moment of a
    /// [`Cycle`].
    #[must_use]
    pub fn turned(&self, degrees: f64) -> Option<Self> {
        self.cycle().map(|(cycle, _)| cycle.at(degrees))
    }
}

impl<T: Value> Samples<T> {
    fn given(values: Arc<[T]>, validity: Option<Arc<[Validity]>>) -> Self {
        let stamp = Stamp::new();
        Self {
            numbers: Numbers::Given { values, validity },
            version: stamp.number(),
            stamp,
        }
    }

    /// Values that all count, except those that are not numbers.
    pub fn new(values: impl Into<Arc<[T]>>) -> Self {
        Self::given(values.into(), None)
    }

    /// Values with one validity each.
    ///
    /// # Errors
    /// [`FieldError::Length`] when the two differ in length.
    pub fn with_validity(
        values: impl Into<Arc<[T]>>,
        validity: impl Into<Arc<[Validity]>>,
    ) -> Result<Self, FieldError> {
        let (values, validity) = (values.into(), validity.into());
        FieldError::check_length(values.len(), validity.len())?;
        Ok(Self::given(values, Some(validity)))
    }

    /// Values from readings.
    pub fn from_readings(readings: impl IntoIterator<Item = Reading<T>>) -> Self {
        let (values, validity) = parted(readings);
        Self::given(values.into(), validity.map(Into::into))
    }

    /// Number of samples.
    #[must_use]
    pub fn len(&self) -> usize {
        match &self.numbers {
            Numbers::Given { values, .. } => values.len(),
            Numbers::Moment { cycle, .. } => cycle.len(),
        }
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The numbers as given, valid or not. Those of a moment of a [`Cycle`] are worked out by the
    /// first call, and are 0 where there is none.
    #[must_use]
    pub fn values(&self) -> &Arc<[T]> {
        match &self.numbers {
            Numbers::Given { values, .. } => values,
            Numbers::Moment { list, .. } => {
                list.get_or_init(|| self.iter().map(|r| r.value().unwrap_or_default()).collect())
            }
        }
    }

    /// The cycle these are a moment of, and its angle in degrees.
    #[must_use]
    pub fn cycle(&self) -> Option<(&Cycle, f64)> {
        match &self.numbers {
            Numbers::Given { .. } => None,
            Numbers::Moment { cycle, degrees, .. } => Some((cycle, *degrees)),
        }
    }

    /// What is known at an index. Outside the samples nothing is: [`Validity::Missing`].
    #[must_use]
    pub fn get(&self, i: usize) -> Reading<T> {
        let (values, validity) = match &self.numbers {
            Numbers::Given { values, validity } => (values, validity),
            Numbers::Moment {
                cycle,
                factors,
                read,
                ..
            } => return read(cycle, i, *factors),
        };
        let Some(&v) = values.get(i) else {
            return Reading::None(Validity::Missing);
        };
        match validity.as_ref().map_or(Validity::Valid, |m| m[i]) {
            Validity::Valid if v.is_finite() => Reading::Value(v),
            Validity::Valid => Reading::None(Validity::NotFinite),
            why => Reading::None(why),
        }
    }

    /// Every reading in order.
    pub fn iter(&self) -> impl Iterator<Item = Reading<T>> {
        (0..self.len()).map(|i| self.get(i))
    }

    /// Differs between any two sets of samples made in this process.
    #[must_use]
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Names what is stored. The moments of one [`Cycle`] share it, though their numbers differ.
    #[must_use]
    pub fn stamp(&self) -> &Arc<Stamp> {
        &self.stamp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_tells_zero_from_the_three_ways_to_have_no_value() {
        let s = Samples::with_validity(
            vec![0.0, 5.0, 6.0, f32::NAN],
            vec![
                Validity::Valid,
                Validity::Masked,
                Validity::Missing,
                Validity::Valid,
            ],
        )
        .unwrap();
        let got: Vec<_> = s.iter().collect();
        assert_eq!(
            got,
            [
                Reading::Value(0.0),
                Reading::None(Validity::Masked),
                Reading::None(Validity::Missing),
                Reading::None(Validity::NotFinite),
            ]
        );
        assert_eq!(s.get(4), Reading::None(Validity::Missing));
        assert_ne!(s.version(), Samples::new(vec![0.0_f32]).version());
        assert_eq!(
            Samples::with_validity(vec![0.0_f32], vec![]).unwrap_err(),
            FieldError::Length {
                expected: 1,
                got: 0
            }
        );
    }

    #[test]
    fn only_a_gap_needs_a_validity_list() {
        let dense = [Reading::Value(0.0_f32), Reading::Value(1.0)];
        assert_eq!(parted(dense), (vec![0.0, 1.0], None));
        let tail = [
            Reading::None(Validity::Masked),
            Reading::Value(3.0),
            Reading::None(Validity::Missing),
        ];
        let mixed = dense.into_iter().chain(tail);
        let (values, validity) = parted(mixed);
        assert_eq!(values, [0.0, 1.0, 0.0, 3.0, 0.0]);
        assert_eq!(
            validity,
            Some(vec![
                Validity::Valid,
                Validity::Valid,
                Validity::Masked,
                Validity::Valid,
                Validity::Missing
            ])
        );
    }

    #[test]
    fn a_blend_never_spreads_over_a_gap() {
        let v = Reading::Value;
        assert_eq!(blend(&[(v(2.0), 0.25), (v(4.0), 0.75)]), v(3.5));
        let hole = Reading::None(Validity::Missing);
        let mask = Reading::None(Validity::Masked);
        assert_eq!(blend(&[(v(2.0), 0.9), (hole, 0.05), (mask, 0.05)]), mask);
        assert_eq!(blend(&[(v(2.0), 1.0), (hole, 0.0)]), v(2.0));
        assert_eq!(blend::<f32>(&[]), hole);
        let vectors = [
            (Reading::Value([1.0, 0.0, 2.0]), 0.5),
            (Reading::Value([3.0, 4.0, 0.0]), 0.5),
        ];
        assert_eq!(blend(&vectors), Reading::Value([2.0, 2.0, 1.0]));
    }
}
