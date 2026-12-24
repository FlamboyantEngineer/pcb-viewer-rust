//! The difference of two fields, only where they can be compared.

use crate::geometry::{length, sub};
use crate::{FieldError, FieldInfo, Grid2, Interpolation, Reading, Samples, blend};

/// Which parts of the two frames must be the same, bit for bit. A part that neither side states
/// counts as the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent choice for each part of a frame"
)]
pub struct FrameMatch {
    /// The position in the list of frames.
    pub index: bool,
    /// The time.
    pub time: bool,
    /// The frequency.
    pub frequency: bool,
    /// The phase.
    pub phase: bool,
}

impl FrameMatch {
    /// Any two frames, as for the change from one time to another.
    pub const ANY: Self = Self {
        index: false,
        time: false,
        frequency: false,
        phase: false,
    };
}

impl Default for FrameMatch {
    /// The same time, frequency and phase, wherever they are in each list.
    fn default() -> Self {
        Self {
            index: false,
            time: true,
            frequency: true,
            phase: true,
        }
    }
}

/// What the host vouches for, because no number shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Stated {
    /// Both sides hold the same physical quantity, by the same definition.
    pub same_quantity: bool,
    /// Both sides are registered to each other: in the same coordinates, and a sample of one is at
    /// the place of the sample with the same index of the other.
    pub registered: bool,
    /// What must be the same about the frames.
    pub frames: FrameMatch,
}

/// Which check two fields failed.
#[derive(Debug, Clone, PartialEq)]
pub enum CompareError {
    /// The host does not state that the quantities are the same.
    Quantity,
    /// The host does not state that the fields are registered to each other.
    Registration,
    /// The units differ as text. Nothing is converted.
    Units {
        /// The unit of the first field.
        a: String,
        /// The unit of the second field.
        b: String,
    },
    /// A part of the frame that must be the same is not: `index`, `time`, `frequency` or `phase`.
    Frame(&'static str),
    /// The fields differ in their number of samples, or the grids along one side.
    Size {
        /// Samples of the first field.
        a: usize,
        /// Samples of the second field.
        b: usize,
    },
    /// The grids lie farther apart than the tolerance.
    Placement {
        /// The largest distance between two samples of the same index, in millimetres.
        distance: f64,
    },
    /// At no sample do both fields have a value.
    NoOverlap,
    /// The tolerance is not a number of at least 0.
    Tolerance,
}

impl std::fmt::Display for CompareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Quantity => write!(f, "the quantities are not stated to be the same"),
            Self::Registration => write!(f, "the fields are not stated to be registered"),
            Self::Units { a, b } => write!(f, "the units differ: '{a}' and '{b}'"),
            Self::Frame(part) => write!(f, "the frames differ in {part}"),
            Self::Size { a, b } => write!(f, "the sizes differ: {a} and {b} samples"),
            Self::Placement { distance } => write!(f, "the grids lie {distance} mm apart"),
            Self::NoOverlap => write!(f, "the fields have no sample in common"),
            Self::Tolerance => write!(f, "the tolerance is not usable"),
        }
    }
}

impl std::error::Error for CompareError {}

/// At how many samples each side has a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Coverage {
    /// Both, so that there is a difference.
    pub both: usize,
    /// Only the first.
    pub only_a: usize,
    /// Only the second.
    pub only_b: usize,
    /// Neither.
    pub neither: usize,
}

impl Coverage {
    fn of(a: &Samples, b: &Samples) -> Self {
        let mut n = Self::default();
        for (a, b) in a.iter().zip(b.iter()) {
            match (a, b) {
                (Reading::Value(_), Reading::Value(_)) => n.both += 1,
                (Reading::Value(_), Reading::None(_)) => n.only_a += 1,
                (Reading::None(_), Reading::Value(_)) => n.only_b += 1,
                (Reading::None(_), Reading::None(_)) => n.neither += 1,
            }
        }
        n
    }
}

/// Two fields that passed every check. It holds the data that was checked, so a difference cannot
/// be made of anything else.
#[derive(Debug, Clone, Copy)]
pub struct Compatible<'a, D> {
    a: &'a D,
    b: &'a D,
    coverage: Coverage,
}

impl<D> Compatible<'_, D> {
    /// Where the fields overlap.
    #[must_use]
    pub fn coverage(&self) -> Coverage {
        self.coverage
    }
}

fn check_info(a: &FieldInfo, b: &FieldInfo, stated: Stated) -> Result<(), CompareError> {
    if !stated.same_quantity {
        return Err(CompareError::Quantity);
    }
    if !stated.registered {
        return Err(CompareError::Registration);
    }
    if a.unit != b.unit {
        return Err(CompareError::Units {
            a: a.unit.clone(),
            b: b.unit.clone(),
        });
    }
    let bits = |v: Option<f64>| v.map(f64::to_bits);
    let (fa, fb, must) = (a.frame, b.frame, stated.frames);
    let parts = [
        ("index", must.index, fa.index == fb.index),
        ("time", must.time, bits(fa.time) == bits(fb.time)),
        (
            "frequency",
            must.frequency,
            bits(fa.frequency) == bits(fb.frequency),
        ),
        ("phase", must.phase, bits(fa.phase) == bits(fb.phase)),
    ];
    match parts.iter().find(|(_, must, same)| *must && !same) {
        Some((part, ..)) => Err(CompareError::Frame(part)),
        None => Ok(()),
    }
}

fn check_samples(a: &Samples, b: &Samples) -> Result<Coverage, CompareError> {
    if a.len() != b.len() {
        return Err(CompareError::Size {
            a: a.len(),
            b: b.len(),
        });
    }
    let coverage = Coverage::of(a, b);
    if coverage.both == 0 {
        return Err(CompareError::NoOverlap);
    }
    Ok(coverage)
}

fn subtract(a: &Samples, b: &Samples) -> Samples {
    // The same moment of two cycles is a moment of their difference.
    if let (Some((x, at)), Some((y, then))) = (a.cycle(), b.cycle())
        && at.to_bits() == then.to_bits()
        && let Some(cycle) = x.less(y)
    {
        return cycle.at(at);
    }
    Samples::from_readings(a.iter().zip(b.iter()).map(|pair| match pair {
        (Reading::Value(a), Reading::Value(b)) => Reading::Value(a - b),
        // Gives the reason that comes first when both have one.
        (a, b) => blend(&[(a, 1.0), (b, 1.0)]),
    }))
}

impl<'a> Compatible<'a, Samples> {
    /// Checks two sets of samples on the same mesh.
    ///
    /// # Errors
    /// The first check that fails: what is stated, units, frames, size, overlap.
    pub fn samples(
        a: (&FieldInfo, &'a Samples),
        b: (&FieldInfo, &'a Samples),
        stated: Stated,
    ) -> Result<Self, CompareError> {
        check_info(a.0, b.0, stated)?;
        let coverage = check_samples(a.1, b.1)?;
        Ok(Self {
            a: a.1,
            b: b.1,
            coverage,
        })
    }

    /// The first field less the second, with its sign. No value where either has none.
    #[must_use]
    pub fn difference(&self) -> Samples {
        subtract(self.a, self.b)
    }
}

/// Two grids whose samples of the same index lie in the same place. What their samples hold was not
/// looked at, so making one costs the same for any number of samples.
#[derive(Debug, Clone, Copy)]
pub struct Registered<'a> {
    a: &'a Grid2,
    b: &'a Grid2,
}

impl<'a> Registered<'a> {
    /// Checks all of two grids but their values. Samples of the same index may lie `tolerance`
    /// millimetres apart.
    ///
    /// # Errors
    /// The first check that fails: tolerance, what is stated, units, frames, size, placement.
    pub fn new(
        a: (&FieldInfo, &'a Grid2),
        b: (&FieldInfo, &'a Grid2),
        stated: Stated,
        tolerance: f64,
    ) -> Result<Self, CompareError> {
        if !(tolerance.is_finite() && tolerance >= 0.0) {
            return Err(CompareError::Tolerance);
        }
        check_info(a.0, b.0, stated)?;
        let (a, b) = (a.1, b.1);
        let (sa, sb) = (a.size(), b.size());
        if let Some(k) = (0..2).find(|&k| sa[k] != sb[k]) {
            return Err(CompareError::Size { a: sa[k], b: sb[k] });
        }
        // The distance changes linearly along both sides, so it is largest at a corner.
        let distance = a
            .corners()
            .into_iter()
            .zip(b.corners())
            .map(|(p, q)| length(sub(p, q)))
            // `max` passes over a NaN, which comes of places too far out to subtract.
            .map(|d| if d.is_nan() { f64::INFINITY } else { d })
            .fold(0.0, f64::max);
        if distance > tolerance {
            return Err(CompareError::Placement { distance });
        }
        Ok(Self { a, b })
    }

    /// Values for the samples of both, such as their difference, at the places of the first. They are
    /// read between samples only when both grids are.
    ///
    /// # Errors
    /// [`FieldError::Length`] when the samples do not fill the grid.
    pub fn with_samples(&self, samples: Samples) -> Result<Grid2, FieldError> {
        let grid = self.a.with_samples(samples)?;
        Ok(match self.b.interpolation {
            Interpolation::Nearest => grid.with_interpolation(Interpolation::Nearest),
            Interpolation::Linear => grid,
        })
    }
}

impl<'a> Compatible<'a, Grid2> {
    /// Checks two grids. Samples of the same index may lie `tolerance` millimetres apart.
    ///
    /// # Errors
    /// The first check that fails: those of [`Registered::new`], then overlap.
    pub fn grids(
        a: (&FieldInfo, &'a Grid2),
        b: (&FieldInfo, &'a Grid2),
        stated: Stated,
        tolerance: f64,
    ) -> Result<Self, CompareError> {
        let Registered { a, b } = Registered::new(a, b, stated, tolerance)?;
        let coverage = check_samples(a.samples(), b.samples())?;
        Ok(Self { a, b, coverage })
    }

    /// The first field less the second at the places of the first, with its sign. No value where
    /// either has none. It is read between samples only when both fields are.
    ///
    /// # Errors
    /// None for grids that passed the checks. The type comes from [`Grid2::with_samples`].
    pub fn difference(&self) -> Result<Grid2, FieldError> {
        let (a, b) = (self.a, self.b);
        Registered { a, b }.with_samples(subtract(a.samples(), b.samples()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameId, Validity};

    const STATED: Stated = Stated {
        same_quantity: true,
        registered: true,
        frames: FrameMatch::ANY,
    };

    fn info(unit: &str, frame: FrameId) -> FieldInfo {
        FieldInfo {
            unit: unit.to_owned(),
            frame,
            ..FieldInfo::default()
        }
    }

    fn volts() -> FieldInfo {
        info("V", FrameId::default())
    }

    fn grid(origin: [f64; 3], step: f64, readings: Vec<Reading>) -> Grid2 {
        let steps = [[step, 0.0, 0.0], [0.0, step, 0.0]];
        Grid2::new([3, 2], origin, steps, Samples::from_readings(readings)).unwrap()
    }

    #[test]
    fn a_difference_keeps_its_sign_and_the_gaps_of_both() {
        let v = Reading::Value;
        let gap = Reading::None;
        let a = Samples::from_readings([
            v(1.0),
            v(5.0),
            v(0.0),
            gap(Validity::Missing),
            v(2.0),
            gap(Validity::Missing),
            v(f32::NAN),
            v(f32::MAX),
        ]);
        let b = Samples::from_readings([
            v(4.0),
            v(2.5),
            v(0.0),
            v(1.0),
            gap(Validity::Masked),
            gap(Validity::Masked),
            v(1.0),
            v(-f32::MAX),
        ]);
        let info = volts();
        let pair = Compatible::samples((&info, &a), (&info, &b), STATED).unwrap();
        assert_eq!(
            pair.coverage(),
            Coverage {
                both: 4,
                only_a: 1,
                only_b: 2,
                neither: 1
            }
        );
        let got: Vec<_> = pair.difference().iter().collect();
        assert_eq!(
            got,
            [
                v(-3.0),
                v(2.5),
                v(0.0),
                gap(Validity::Missing),
                gap(Validity::Masked),
                gap(Validity::Masked),
                gap(Validity::NotFinite),
                gap(Validity::NotFinite),
            ]
        );
    }

    #[test]
    fn grids_are_compared_only_at_the_same_place() {
        let values = |k: f32| (0..6).map(|i| Reading::Value(k * i as f32)).collect();
        let a = grid([10.0, 0.0, 1.0], 0.5, values(1.0));
        let b = grid([10.0, 0.0, 1.0], 0.5, values(3.0));
        let info = volts();
        let check = |b: &Grid2, tolerance| {
            Compatible::grids((&info, &a), (&info, b), STATED, tolerance)
                .map(|c| c.difference().unwrap())
        };
        let d = check(&b, 0.0).unwrap();
        assert_eq!(d.origin(), a.origin());
        let hit = d.sample([10.75, 0.25, 1.0], 0.01);
        // -2 times the index, which is 1.5 along the first side and half a row of 3.
        assert_eq!(hit.reading, Reading::Value(-6.0));
        assert!(hit.interpolated);

        let cells = b.clone().with_interpolation(Interpolation::Nearest);
        let d = check(&cells, 0.0).unwrap();
        assert_eq!(d.interpolation, Interpolation::Nearest);

        // The first samples agree; the far corner is off by 0.1 along X and 0.05 along Y.
        let wider = grid([10.0, 0.0, 1.0], 0.55, values(3.0));
        let Err(CompareError::Placement { distance }) = check(&wider, 0.11) else {
            panic!("a grid with other steps passed");
        };
        assert!((distance - 0.0125_f64.sqrt()).abs() < 1e-12);
        assert!(check(&wider, 0.12).is_ok());
        for bad in [-1.0, f64::NAN] {
            assert_eq!(check(&b, bad).unwrap_err(), CompareError::Tolerance);
        }
        let turned = Grid2::new([2, 3], a.origin(), a.step(), a.samples().clone()).unwrap();
        assert_eq!(
            check(&turned, 100.0).unwrap_err(),
            CompareError::Size { a: 3, b: 2 }
        );
    }

    #[test]
    fn each_failed_check_is_named() {
        let s = Samples::new(vec![1.0_f32, 2.0]);
        let hole = Samples::from_readings([Reading::None(Validity::Masked); 2]);
        let fail = |a: &FieldInfo, b: &FieldInfo, other: &Samples, stated| {
            Compatible::samples((a, &s), (b, other), stated).unwrap_err()
        };
        let v = volts();
        let no_quantity = Stated {
            same_quantity: false,
            ..STATED
        };
        assert_eq!(fail(&v, &v, &s, no_quantity), CompareError::Quantity);
        let unregistered = Stated {
            registered: false,
            ..STATED
        };
        assert_eq!(fail(&v, &v, &s, unregistered), CompareError::Registration);
        let mv = info("mV", FrameId::default());
        assert_eq!(
            fail(&v, &mv, &s, STATED),
            CompareError::Units {
                a: "V".to_owned(),
                b: "mV".to_owned()
            }
        );
        let three = Samples::new(vec![0.0_f32; 3]);
        assert_eq!(
            fail(&v, &v, &three, STATED),
            CompareError::Size { a: 2, b: 3 }
        );
        assert_eq!(fail(&v, &v, &hole, STATED), CompareError::NoOverlap);
    }

    #[test]
    fn only_the_chosen_parts_of_a_frame_must_match() {
        let s = Samples::new(vec![1.0_f32]);
        let at = |index, time| {
            let frame = FrameId {
                index,
                time: Some(time),
                ..FrameId::default()
            };
            info("K", frame)
        };
        let check = |b: &FieldInfo, frames| {
            let stated = Stated { frames, ..STATED };
            Compatible::samples((&at(0, 1.0), &s), (b, &s), stated).map(|_| ())
        };
        assert_eq!(check(&at(4, 1.0), FrameMatch::default()), Ok(()));
        assert_eq!(
            check(&at(0, 2.0), FrameMatch::default()),
            Err(CompareError::Frame("time"))
        );
        assert_eq!(check(&at(0, 2.0), FrameMatch::ANY), Ok(()));
        let index = FrameMatch {
            index: true,
            ..FrameMatch::ANY
        };
        assert_eq!(check(&at(4, 1.0), index), Err(CompareError::Frame("index")));
        let unstated = info("K", FrameId::default());
        assert_eq!(
            check(&unstated, FrameMatch::default()),
            Err(CompareError::Frame("time"))
        );
    }

    #[test]
    fn known_differences_are_laid_on_any_pair_that_is_registered() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0].map(Reading::Value).to_vec();
        let a = grid([0.0; 3], 1.0, values.clone());
        let b = grid([0.0, 0.001, 0.0], 1.0, values).with_interpolation(Interpolation::Nearest);
        let place = |by| Registered::new((&volts(), &a), (&volts(), &b), STATED, by);
        let apart = CompareError::Placement { distance: 0.001 };
        assert_eq!(place(1e-4).unwrap_err(), apart);
        let pair = place(0.01).unwrap();
        let less = subtract(a.samples(), b.samples());
        let made = pair.with_samples(less.clone()).unwrap();
        assert_eq!(made.samples().version(), less.version(), "not copied");
        assert_eq!(made.origin(), a.origin());
        assert_eq!(made.interpolation, Interpolation::Nearest);
        let few = Samples::from_readings([Reading::Value(1.0)]);
        assert!(pair.with_samples(few).is_err());
    }
}
