//! Where an instance is, and the units and steps it is moved in.

use ecad_field::geometry::{V3, add, dot, length, scaled};
use ecad_field::phasor::sin_cos;
use ecad_field::{FieldError, Transform};

/// How far the axes of a placement may be from length 1 and from square.
const RIGID: f64 = 1e-6;
/// Nearer than this to straight up or down, turning about X and about Z are the same.
const POLE: f64 = 1e-7;

/// Scenes are drawn in single precision, in which a length above this many millimetres has no square.
const FARTHEST: f64 = 1e18;

/// The place of an instance: where the origin of its own frame is, in millimetres of the scene, and
/// how it is turned. The angles are in degrees and counter-clockwise seen from the tip of the axis.
/// They are applied about the fixed X axis first, then Y, then Z, so the matrix is
/// `T(position) · Rz · Ry · Rx`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Pose {
    /// X, Y and Z of the origin, millimetres.
    pub position: V3,
    /// Rx, Ry and Rz, degrees.
    pub rotation: V3,
}

/// The turn by an angle in degrees about an axis of length 1 through the origin.
pub(crate) fn rotation(axis: V3, degrees: f64) -> Transform {
    let (s, c) = sin_cos(degrees);
    let k = 1.0 - c;
    let [x, y, z] = axis;
    #[rustfmt::skip]
    let matrix = [
        c + x * x * k, y * x * k + z * s, z * x * k - y * s, 0.0,
        x * y * k - z * s, c + y * y * k, z * y * k + x * s, 0.0,
        x * z * k + y * s, y * z * k - x * s, c + z * z * k, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ];
    // A turn is always a usable transform when its numbers are finite.
    Transform::new(matrix).unwrap_or_default()
}

/// An angle within half a turn of 0, without the last digits that rounding leaves.
fn wrapped(degrees: f64) -> f64 {
    let turned = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    let tidy = (turned * 1e9).round() / 1e9;
    // Half a turn is 180 whichever way it went, and 0 has no sign.
    if tidy <= -180.0 { 180.0 } else { tidy + 0.0 }
}

impl Pose {
    /// A place without a turn.
    #[must_use]
    pub fn at(position: V3) -> Self {
        Self {
            position,
            rotation: [0.0; 3],
        }
    }

    /// The matrix of this pose.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when a number is not finite.
    pub fn transform(&self) -> Result<Transform, FieldError> {
        if !self.rotation.iter().all(|v| v.is_finite()) {
            return Err(FieldError::Transform);
        }
        let [x, y, z] = self.rotation;
        let turned = rotation([0.0, 0.0, 1.0], z)
            .after(&rotation([0.0, 1.0, 0.0], y))
            .after(&rotation([1.0, 0.0, 0.0], x));
        let mut matrix = *turned.matrix();
        matrix[12..15].copy_from_slice(&self.position);
        Transform::new(matrix)
    }

    /// The pose of a transform, or `None` when it scales, shears or mirrors. The angles lie within
    /// half a turn of 0.
    #[must_use]
    pub fn from_transform(transform: &Transform) -> Option<Self> {
        Self::from_transform_near(transform, [0.0; 3])
    }

    /// [`Self::from_transform`] with the angles that are nearest to `near`, each within half a turn of
    /// its own there. Two sets of angles give each turn, and where Ry is a quarter turn there are many:
    /// Rz then stays.
    #[must_use]
    pub fn from_transform_near(transform: &Transform, near: V3) -> Option<Self> {
        let m = transform.matrix();
        let [a, b, c] = [0, 4, 8].map(|i| [m[i], m[i + 1], m[i + 2]]);
        let square = [dot(a, b), dot(b, c), dot(c, a)];
        let ones = [a, b, c].map(|v| length(v) - 1.0);
        let mirrored = dot(ecad_field::geometry::cross(a, b), c) < 0.0;
        if mirrored || square.iter().chain(&ones).any(|v| v.abs() > RIGID) {
            return None;
        }
        let level = a[0].hypot(a[1]);
        let y = (-a[2]).atan2(level).to_degrees();
        let rotation = if level < POLE {
            let z = near[2];
            let across = rotation([0.0, 0.0, 1.0], -z).direction(b);
            let x = (across[0] * -a[2].signum()).atan2(across[1]).to_degrees();
            [x, y, z]
        } else {
            let x = b[2].atan2(c[2]).to_degrees();
            let z = a[1].atan2(a[0]).to_degrees();
            let other = [x + 180.0, 180.0 - y, z + 180.0];
            let far = |angles: &V3| {
                (0..3)
                    .map(|i| wrapped(angles[i] - near[i]).abs())
                    .sum::<f64>()
            };
            let first = [x, y, z];
            if far(&other) + 1e-6 < far(&first) {
                other
            } else {
                first
            }
        };
        // The digits of an angle that did not change stay as they are.
        let beside = |i: usize| match wrapped(rotation[i] - near[i]) {
            0.0 => near[i],
            step => ((near[i] + step) * 1e9).round() / 1e9,
        };
        Some(Self {
            position: [m[12], m[13], m[14]],
            rotation: [0, 1, 2].map(beside),
        })
    }

    /// This pose moved along a direction by a distance in millimetres. The angles stay as they are.
    #[must_use]
    pub fn moved(&self, along: V3, distance: f64) -> Self {
        Self {
            position: add(self.position, scaled(along, distance)),
            ..*self
        }
    }

    /// This pose turned by an angle in degrees about an axis of the scene through `pivot`.
    #[must_use]
    pub fn turned(&self, axis: V3, degrees: f64, pivot: V3) -> Self {
        self.turned_by(&rotation(axis, degrees), pivot)
    }

    /// This pose after a turn about `pivot`.
    pub(crate) fn turned_by(&self, turn: &Transform, pivot: V3) -> Self {
        let from_pivot = ecad_field::geometry::sub(self.position, pivot);
        let own = Self {
            position: [0.0; 3],
            ..*self
        };
        let angles = own
            .transform()
            .ok()
            .and_then(|own| Self::from_transform_near(&turn.after(&own), self.rotation));
        Self {
            // The pivot itself stays exactly where it is.
            position: add(pivot, turn.direction(from_pivot)),
            rotation: angles.map_or(self.rotation, |p| p.rotation),
        }
    }

    /// Whether every number is finite and what is there can be drawn.
    pub(crate) fn is_usable(&self) -> bool {
        self.is_finite() && self.position.iter().all(|v| v.abs() < FARTHEST)
    }

    /// Whether every number is finite.
    pub(crate) fn is_finite(&self) -> bool {
        (self.position.iter().chain(&self.rotation)).all(|v| v.is_finite())
    }
}

/// A unit for lengths on the screen and for drag steps. Poses are always in millimetres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum LengthUnit {
    /// Millimetres.
    #[default]
    Mm,
    /// Inches.
    Inch,
    /// Thousandths of an inch.
    Mil,
}

impl LengthUnit {
    /// All units.
    pub const ALL: [Self; 3] = [Self::Mm, Self::Inch, Self::Mil];

    /// Its symbol: `mm`, `in` or `mil`.
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Inch => "in",
            Self::Mil => "mil",
        }
    }

    /// Millimetres in this unit.
    #[must_use]
    pub fn from_mm(self, mm: f64) -> f64 {
        match self {
            Self::Mm => mm,
            Self::Inch => mm / 25.4,
            Self::Mil => mm / 25.4 * 1000.0,
        }
    }

    /// A length in this unit in millimetres.
    #[must_use]
    pub fn to_mm(self, length: f64) -> f64 {
        match self {
            Self::Mm => length,
            Self::Inch => length * 25.4,
            Self::Mil => length * 25.4 / 1000.0,
        }
    }

    /// The step of a drag when the host chose none, in millimetres: 1 mm, 0.1 in or 100 mil.
    #[must_use]
    pub fn drag_step(self) -> f64 {
        match self {
            Self::Mm => 1.0,
            Self::Inch | Self::Mil => 2.54,
        }
    }

    /// Millimetres as a number of this unit for a person, to 0.0001 mm or finer and without zeros at
    /// its end. It is rounded: never read a position back from it.
    #[must_use]
    pub fn number(self, mm: f64) -> String {
        trimmed(self.from_mm(mm), self.decimals())
    }

    /// The most decimals that are written of a length.
    pub(crate) fn decimals(self) -> usize {
        match self {
            Self::Mm => 4,
            Self::Inch => 6,
            Self::Mil => 3,
        }
    }

    /// [`Self::number`] with the symbol, such as `0.5 in`.
    #[must_use]
    pub fn text(self, mm: f64) -> String {
        format!("{} {}", self.number(mm), self.symbol())
    }
}

/// A number with at most so many decimals, and no more than it needs.
pub fn trimmed(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    let short = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.')
    } else {
        &text
    };
    if short == "-0" { "0" } else { short }.to_owned()
}

/// The step in which a drag moves an instance.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum LengthStep {
    /// The one of the unit, [`LengthUnit::drag_step`].
    #[default]
    Unit,
    /// Millimetres. One that is not above 0 snaps to nothing.
    Mm(f64),
    /// As the pointer moves.
    Off,
}

/// The steps of a drag. They count from where the drag began, so a part that lies off any grid does
/// not jump when it is taken hold of. Typed numbers and alignments never snap.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Snap {
    /// Along an axis.
    pub length: LengthStep,
    /// About an axis, degrees. `None` turns as the pointer moves.
    pub angle: Option<f64>,
}

impl Default for Snap {
    /// The step of the unit, and 5 degrees.
    fn default() -> Self {
        Self {
            length: LengthStep::Unit,
            angle: Some(5.0),
        }
    }
}

/// The nearest whole number of steps.
fn stepped(value: f64, step: Option<f64>) -> f64 {
    step.filter(|s| s.is_finite() && *s > 0.0)
        .map_or(value, |s| (value / s).round() * s)
}

impl Snap {
    /// A distance from the start of a drag, in millimetres, as the drag takes it.
    #[must_use]
    pub fn travel(&self, unit: LengthUnit, mm: f64) -> f64 {
        let step = match self.length {
            LengthStep::Unit => Some(unit.drag_step()),
            LengthStep::Mm(step) => Some(step),
            LengthStep::Off => None,
        };
        stepped(mm, step)
    }

    /// An angle from the start of a drag, in degrees, as the drag takes it.
    #[must_use]
    pub fn turn(&self, degrees: f64) -> f64 {
        stepped(degrees, self.angle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: V3, b: V3) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-9)
    }

    /// PV-ASM-1.2
    #[test]
    fn angles_turn_about_x_then_y_then_z() {
        let pose = Pose {
            position: [1.0, 2.0, 3.0],
            rotation: [90.0, 0.0, 90.0],
        };
        let t = pose.transform().unwrap();
        // Y goes to Z about X and stays there about Z; X stays, then goes to Y.
        assert_eq!(t.direction([0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
        assert_eq!(t.direction([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        assert_eq!(t.point([0.0; 3]), [1.0, 2.0, 3.0]);
        let tilted = Pose {
            position: [0.0; 3],
            rotation: [0.0, 90.0, 0.0],
        };
        let t = tilted.transform().unwrap();
        assert_eq!(t.direction([0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]);
        let broken = Pose {
            rotation: [f64::NAN, 0.0, 0.0],
            ..pose
        };
        assert!(broken.transform().is_err());
    }

    /// PV-ASM-1.2: opposite turns have the same digits.
    #[test]
    fn half_a_turn_more_only_changes_the_signs() {
        for degrees in 0..180 {
            let turned = |by: f64| *rotation([0.0, 0.0, 1.0], f64::from(degrees) + by).matrix();
            let (here, there) = (turned(0.0), turned(180.0));
            for i in [0, 1, 4, 5] {
                assert_eq!(here[i], -there[i], "{degrees}");
            }
        }
    }

    /// PV-ASM-1.3
    #[test]
    fn a_transform_gives_the_angles_it_was_made_of() {
        for x in [-170.0, -90.0, 0.0, 35.0, 180.0] {
            for y in [-89.0, -90.0, 0.0, 12.5, 90.0, 110.0] {
                for z in [-120.0, 0.0, 45.0, 180.0] {
                    let pose = Pose {
                        position: [0.1, -0.2, 0.3],
                        rotation: [x, y, z],
                    };
                    let t = pose.transform().unwrap();
                    let kept = Pose::from_transform_near(&t, pose.rotation).unwrap();
                    let is_same = near(kept.rotation, pose.rotation);
                    assert!(is_same, "{pose:?} {kept:?}");
                    let any = Pose::from_transform(&t).unwrap().transform().unwrap();
                    for (a, b) in any.matrix().iter().zip(t.matrix()) {
                        assert!((a - b).abs() < 1e-9, "{pose:?}");
                    }
                }
            }
        }
        let mut wide = *Transform::IDENTITY.matrix();
        wide[0] = 2.0;
        assert_eq!(Pose::from_transform(&Transform::new(wide).unwrap()), None);
        wide[0] = -1.0;
        assert_eq!(Pose::from_transform(&Transform::new(wide).unwrap()), None);
    }

    /// PV-ASM-1.3
    #[test]
    fn a_turn_goes_on_from_the_angles_that_were_typed() {
        let up = [0.0, 0.0, 1.0];
        for (typed, by, after) in [
            (270.0, 5.0, 275.0),
            (350.0, 15.0, 365.0),
            (-200.0, -10.0, -210.0),
            (45.123_456_789_12, 0.0, 45.123_456_789_12),
        ] {
            let pose = Pose {
                rotation: [0.0, 0.0, typed],
                ..Pose::default()
            };
            let turned = pose.turned(up, by, [0.0; 3]);
            assert_eq!(turned.rotation, [0.0, 0.0, after]);
        }
    }

    #[test]
    fn a_turn_about_the_origin_of_the_part_leaves_its_position_to_the_last_bit() {
        let pose = Pose {
            position: [0.1, 0.2, 12.7],
            rotation: [10.0, 20.0, 30.0],
        };
        let turned = pose.turned([0.0, 0.0, 1.0], 15.0, pose.position);
        assert_eq!(turned.position, pose.position);
        assert!(near(turned.rotation, [10.0, 20.0, 45.0]), "{turned:?}");
        let around = Pose::at([2.0, 0.0, 0.0]).turned([0.0, 0.0, 1.0], 90.0, [1.0, 0.0, 0.0]);
        assert!(near(around.position, [1.0, 1.0, 0.0]));
        assert_eq!(around.rotation, [0.0, 0.0, 90.0]);
    }

    /// PV-ASM-2.1 and 2.2
    #[test]
    fn a_length_is_told_in_each_unit_and_comes_back_whole() {
        let [mm, inch, mil] = LengthUnit::ALL;
        assert_eq!(mm.text(12.7), "12.7 mm");
        assert_eq!(inch.text(12.7), "0.5 in");
        assert_eq!(mil.text(12.7), "500 mil");
        assert_eq!(mm.text(-0.000_01), "0 mm");
        for unit in LengthUnit::ALL {
            for v in [12.7, 0.123_456_789, -3.3] {
                assert!((unit.to_mm(unit.from_mm(v)) - v).abs() < 1e-14 * 10.0);
            }
        }
    }

    #[test]
    fn only_zeros_behind_the_point_are_left_out() {
        for (value, decimals, text) in [
            (500.0, 0, "500"),
            (0.0, 0, "0"),
            (-0.2, 0, "0"),
            (90.0, 2, "90"),
            (2.50, 3, "2.5"),
            (-0.0001, 2, "0"),
        ] {
            assert_eq!(trimmed(value, decimals), text);
        }
    }

    /// PV-ASM-2.3 and 2.4
    #[test]
    fn a_step_counts_from_the_start_of_the_drag() {
        let snap = Snap::default();
        let start = 12.7;
        for (unit, travel, text) in [
            (LengthUnit::Mm, 1.2, "13.7 mm"),
            (LengthUnit::Inch, 2.2, "0.6 in"),
            (LengthUnit::Mil, 2.2, "600 mil"),
        ] {
            assert_eq!(unit.text(start + snap.travel(unit, travel)), text);
            // Taken hold of off the grid, it does not jump.
            assert_eq!(snap.travel(unit, 0.3).to_bits(), 0.0_f64.to_bits());
        }
        let own = Snap {
            length: LengthStep::Mm(0.25),
            angle: None,
        };
        assert!((own.travel(LengthUnit::Inch, 0.6) - 0.5).abs() < 1e-12);
        assert!((own.turn(12.34) - 12.34).abs() < 1e-12);
        for length in [
            LengthStep::Off,
            LengthStep::Mm(0.0),
            LengthStep::Mm(f64::NAN),
        ] {
            let free = Snap { length, ..snap };
            assert!((free.travel(LengthUnit::Mm, 0.333) - 0.333).abs() < 1e-12);
        }
        assert!((snap.turn(12.4) - 10.0).abs() < 1e-12);
    }
}
