//! Vectors that oscillate, given as complex amplitudes: from phasors to numbers and real
//! vectors that can be drawn.
//!
//! Amplitudes are **peak** values: a component with amplitude 3 swings between -3 and 3. A host
//! whose amplitudes are effective (rms) values multiplies them by √2 first.
//!
//! Between samples, blend the phasors and then ask for a phase. Phases themselves do not
//! blend: halfway between 179° and -179° lies 180°, not 0°.

use crate::cycle::{axes, halves, parts};
use crate::{Reading, Samples, Validity, Value};

/// A complex number: real part, imaginary part.
pub type Complex = [f32; 2];

/// The complex peak amplitudes of a vector's three components.
pub type Phasor = [Complex; 3];

/// The time dependence the amplitudes belong to. The same numbers turn the other way round
/// under the other sign, so a host has to know which one its solver uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeSign {
    /// `exp(+jωt)`, common in engineering: at the angle `a = ωt` the vector is
    /// `re cos a - im sin a`, and a positive phase is ahead in time.
    Plus,
    /// `exp(-jωt)`, common in physics: at the angle `a = ωt` the vector is
    /// `re cos a + im sin a`, and a positive phase is behind in time.
    Minus,
}

/// What of a vector is shown as a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Component {
    /// Along the first axis.
    X,
    /// Along the second axis.
    Y,
    /// Along the third axis.
    Z,
    /// The length.
    #[default]
    Magnitude,
}

impl Component {
    pub(crate) fn axis(self) -> Option<usize> {
        match self {
            Self::X => Some(0),
            Self::Y => Some(1),
            Self::Z => Some(2),
            Self::Magnitude => None,
        }
    }

    /// This component of a real vector: signed for an axis, the length for
    /// [`Self::Magnitude`].
    #[must_use]
    pub fn of(self, v: [f32; 3]) -> f32 {
        match self.axis() {
            Some(i) => v[i],
            None => root(squares(&v)),
        }
    }
}

fn squares(v: &[f32]) -> f64 {
    v.iter().map(|x| f64::from(*x).powi(2)).sum()
}

fn root(square: f64) -> f32 {
    square.sqrt() as f32
}

fn each<T: Value, U: Value>(samples: &Samples<T>, f: impl Fn(T) -> Reading<U>) -> Samples<U> {
    Samples::from_readings(samples.iter().map(|r| r.and_then(&f)))
}

/// One component of real vectors, as [`Component::of`] gives it.
#[must_use]
pub fn component(vectors: &Samples<[f32; 3]>, which: Component) -> Samples<f32> {
    each(vectors, |v| Reading::Value(which.of(v)))
}

/// The amplitude of a component: the peak it reaches over a cycle.
///
/// For [`Component::Magnitude`] it is the length of the complex vector, `√(|x|² + |y|² + |z|²)`.
/// That is √2 times [`rms`]. The vector only gets as long as that when its components swing in
/// step; [`peak`] is the length it does reach.
#[must_use]
pub fn magnitude(phasors: &Samples<Phasor>, which: Component) -> Samples<f32> {
    each(phasors, |p| {
        Reading::Value(root(match which.axis() {
            Some(i) => squares(&p[i]),
            None => squares(p.as_flattened()),
        }))
    })
}

/// The phase of a component's amplitude in degrees, above -180 and up to 180. `None` for
/// [`Component::Magnitude`], which has no phase.
///
/// It is the angle of the number as given. What it means in time depends on [`TimeSign`]. An
/// amplitude of 0 has no phase: such a sample is [`Validity::Masked`], not 0.
#[must_use]
pub fn phase_degrees(phasors: &Samples<Phasor>, which: Component) -> Option<Samples<f32>> {
    let axis = which.axis()?;
    Some(each(phasors, |p| {
        let [re, im] = p[axis];
        if re == 0.0 && im == 0.0 {
            return Reading::None(Validity::Masked);
        }
        let degrees = f64::from(im).atan2(f64::from(re)).to_degrees() as f32;
        // The negative real axis with an imaginary part of -0.
        Reading::Value(if degrees <= -180.0 { 180.0 } else { degrees })
    }))
}

/// Sine and cosine of an angle in degrees, exact at the quarter turns, so that what is 0 there comes out as 0. Opposite
/// angles have the same digits.
#[must_use]
pub fn sin_cos(degrees: f64) -> (f64, f64) {
    let turn = degrees.rem_euclid(360.0);
    let quarter = (turn / 90.0).floor();
    let (s, c) = (turn - quarter * 90.0).to_radians().sin_cos();
    let (s, c) = match quarter as i32 {
        1 => (c, -s),
        2 => (-s, -c),
        3 => (-c, s),
        _ => (s, c),
    };
    // Without the sign that a 0 can have by now.
    (s + 0.0, c + 0.0)
}

/// The real vectors at the angle `ωt` of the cycle, in degrees. These have a direction to
/// draw or trace; the phasors do not.
///
/// An angle that is not finite gives samples that are [`Validity::NotFinite`].
#[must_use]
pub fn instant(phasors: &Samples<Phasor>, sign: TimeSign, degrees: f64) -> Samples<[f32; 3]> {
    let (s, c) = sin_cos(degrees);
    each(phasors, |p| {
        Reading::Value(p.map(|z| {
            let [a, b] = parts(z, sign);
            moment(a, b, [c, s])
        }))
    })
}

/// `a cos + b sin`.
pub(crate) fn moment(a: f32, b: f32, [cos, sin]: [f64; 2]) -> f32 {
    let (a, b) = (f64::from(a) * cos, f64::from(b) * sin);
    // What rounding leaves of two parts that cancel would pass for a direction.
    if (a + b).abs() <= 1e-14 * (a.abs() + b.abs()) {
        0.0
    } else {
        (a + b) as f32
    }
}

/// The greatest length the real vector reaches during a cycle: the long half axis of the
/// ellipse its tip runs along.
#[must_use]
pub fn peak(phasors: &Samples<Phasor>) -> Samples<f32> {
    each(phasors, |p| {
        let [_, most] = axes(halves(p, TimeSign::Plus));
        Reading::Value(most as f32)
    })
}

/// The root mean square of the real vector's length over a cycle.
#[must_use]
pub fn rms(phasors: &Samples<Phasor>) -> Samples<f32> {
    each(phasors, |p| {
        Reading::Value(root(squares(p.as_flattened()) / 2.0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `x - jy`: one turn per cycle, counter-clockwise under `exp(+jωt)`.
    const TURNING: Phasor = [[2.0, 0.0], [0.0, -2.0], [0.0, 0.0]];

    fn one(p: Phasor) -> Samples<Phasor> {
        Samples::new(vec![p])
    }

    #[test]
    fn a_turning_vector_points_the_right_way_at_each_quarter_cycle() {
        let plus = [
            [2.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
            [-2.0, 0.0, 0.0],
            [0.0, -2.0, 0.0],
        ];
        for (quarter, want) in plus.into_iter().enumerate() {
            let at = 90.0 * quarter as f64;
            let got = |sign, at| instant(&one(TURNING), sign, at).get(0);
            assert_eq!(got(TimeSign::Plus, at), Reading::Value(want), "{at}");
            assert_eq!(got(TimeSign::Plus, at - 720.0), Reading::Value(want));
            let mirrored = [want[0], -want[1], 0.0];
            assert_eq!(got(TimeSign::Minus, at), Reading::Value(mirrored), "{at}");
        }
    }

    #[test]
    fn opposite_angles_have_the_same_digits_and_zero_has_no_sign() {
        for turn in -400..400 {
            let degrees = f64::from(turn);
            let ((s, c), (t, d)) = (sin_cos(degrees), sin_cos(degrees + 180.0));
            assert_eq!((s, c), (-t, -d), "{turn}");
            assert!((s - degrees.to_radians().sin()).abs() < 1e-14, "{turn}");
            assert!([s, c].iter().all(|v| *v != 0.0 || v.is_sign_positive()));
        }
        assert_eq!(
            [0.0, 90.0, 180.0, 270.0].map(|d| sin_cos(d).0),
            [0.0, 1.0, 0.0, -1.0]
        );
    }

    #[test]
    fn a_vector_at_its_zero_crossing_is_exactly_zero() {
        let p = [[1.0, 1.0], [-3.0, -3.0], [0.0, 0.0]];
        let at = |deg| instant(&one(p), TimeSign::Plus, deg).get(0);
        assert_eq!(at(45.0), Reading::Value([0.0; 3]));
        assert_eq!(at(225.0), Reading::Value([0.0; 3]));
        assert_eq!(at(f64::NAN), Reading::None(Validity::NotFinite));
    }

    #[test]
    fn peak_and_rms_match_a_sampled_cycle() {
        for p in [
            TURNING,
            [[3.0, 4.0], [0.0, 0.0], [0.0, 0.0]],
            [[1.0, 0.5], [-2.0, 0.3], [0.7, 1.9]],
        ] {
            let n = 3600;
            let lengths: Vec<f64> = (0..n)
                .map(|i| {
                    let v = instant(&one(p), TimeSign::Plus, f64::from(i) * 0.1).get(0);
                    f64::from(Component::Magnitude.of(v.value().unwrap()))
                })
                .collect();
            let most = lengths.iter().copied().fold(0.0, f64::max);
            let mean = lengths.iter().map(|l| l * l).sum::<f64>() / f64::from(n);
            let got = |s: Samples<f32>| f64::from(s.get(0).value().unwrap());
            assert!((got(peak(&one(p))) - most).abs() < 1e-5, "{p:?}");
            assert!((got(rms(&one(p))) - mean.sqrt()).abs() < 1e-5, "{p:?}");
            let whole = got(magnitude(&one(p), Component::Magnitude));
            assert!((whole - (2.0 * mean).sqrt()).abs() < 1e-5, "{p:?}");
        }
    }

    #[test]
    fn phase_is_given_in_degrees_and_missing_where_the_amplitude_is_zero() {
        let samples = Samples::with_validity(
            vec![
                [[0.0, 2.0], [-1.0, -0.0], [0.0, 0.0]],
                [[1.0, 0.0]; 3],
                [[f32::NAN, 0.0]; 3],
            ],
            vec![Validity::Valid, Validity::Missing, Validity::Valid],
        )
        .unwrap();
        let phase = |c| phase_degrees(&samples, c).unwrap();
        assert_eq!(phase(Component::X).get(0), Reading::Value(90.0));
        assert_eq!(phase(Component::Y).get(0), Reading::Value(180.0));
        assert_eq!(phase(Component::Z).get(0), Reading::None(Validity::Masked));
        assert!(phase_degrees(&samples, Component::Magnitude).is_none());
        let size = magnitude(&samples, Component::Z);
        assert_eq!(size.get(0), Reading::Value(0.0));
        assert_eq!(size.get(1), Reading::None(Validity::Missing));
        assert_eq!(size.get(2), Reading::None(Validity::NotFinite));
    }

    #[test]
    fn components_of_real_vectors_keep_their_sign() {
        let v = Samples::new(vec![[-3.0, 0.0, 4.0]]);
        assert_eq!(component(&v, Component::X).get(0), Reading::Value(-3.0));
        let length = component(&v, Component::Magnitude);
        assert_eq!(length.get(0), Reading::Value(5.0));
    }
}
