//! Analytic test data, not a simulation result: formulas whose value at any point is known.
//!
//! Points are in the scene's frame, millimetres with Z up and the board's midplane at Z = 0.

use ecad_field::{FrameId, V3};

/// Shown wherever one of these fields is.
pub const NOTICE: &str = "Analytic test data, not a simulation result";

/// The centre of pad U1.9 on the top copper, under the slot of the lid.
pub const PAD: V3 = [7.8, -0.75, 0.8];
/// The centre of pad C3.1 on the top copper, beside the lid.
pub const OTHER_PAD: V3 = [0.85, 2.4, 0.8];
/// How far a bump reaches: the distance at which it is down to 61 %.
const REACH: f64 = 2.5;
/// Degrees the phase turns for each millimetre.
const TURN: f64 = 45.0;

/// `x + 2y - 3z`. A linear interpolation between samples gives it exactly.
pub fn linear([x, y, z]: V3) -> f64 {
    x + 2.0 * y - 3.0 * z
}

fn hill(p: V3, centre: V3) -> f64 {
    let r = distance(p, centre);
    (-r * r / (2.0 * REACH * REACH)).exp()
}

fn distance(a: V3, b: V3) -> f64 {
    ecad_field::geometry::length(ecad_field::geometry::sub(a, b))
}

/// A smooth bump: 1 at [`PAD`], falling to 0 around it.
pub fn bump(p: V3) -> f64 {
    hill(p, PAD)
}

/// Both signs: near 1 at [`PAD`], near -1 at [`OTHER_PAD`], 0 halfway.
pub fn signed(p: V3) -> f64 {
    hill(p, PAD) - hill(p, OTHER_PAD)
}

/// A phase in degrees, from -180 up to 180: 0 at [`PAD`], turning with the distance from it.
pub fn phase(p: V3) -> f64 {
    (distance(p, PAD) * TURN + 180.0).rem_euclid(360.0) - 180.0
}

/// `(-y, x, 0)`: field lines are circles about the Z axis.
pub fn swirl([x, y, _]: V3) -> V3 {
    [-y, x, 0.0]
}

/// The phasor `(1, -i, 0)`, as real and imaginary part of each component. With the convention
/// `Re(v · exp(iθ))` the vector at phase θ is `(cos θ, sin θ, 0)`.
pub fn rotating(_: V3) -> [[f64; 2]; 3] {
    [[1.0, 0.0], [0.0, -1.0], [0.0, 0.0]]
}

/// A current about the middle of the board, along its surfaces: 0 in the middle, 1 at most.
pub fn current([x, y, _]: V3) -> V3 {
    let r = x.hypot(y) / 5.0;
    let size = (1.0 - r).exp() / 5.0;
    [-y * size, x * size, 0.0]
}

/// Power along x, 1 in the axis of the beam 3.6 mm above the midplane.
pub fn power([_, y, z]: V3) -> V3 {
    let off = (y - PAD[1]).hypot(z - 3.6) / 2.5;
    [(-off * off).exp(), 0.0, 0.0]
}

/// The inverse square field of a source at [`PAD`] and a sink at [`OTHER_PAD`], per square
/// millimetre. None within 0.4 mm of either.
pub fn poles(p: V3) -> Option<V3> {
    use ecad_field::geometry::{length, scaled, sub};
    let of = |pole: V3| {
        let away = sub(p, pole);
        let r = length(away);
        (r > 0.4).then(|| scaled(away, 1.0 / (r * r * r)))
    };
    Some(sub(of(PAD)?, of(OTHER_PAD)?))
}

/// Where heat is made: inside U1, U2 and D1, each time nearer to one corner. With the degrees each
/// adds and how far it reaches.
pub(crate) const HEAT: [(V3, f64, f64); 3] = [
    ([7.2, -0.9, 1.7], 60.0, 1.1),
    ([-3.9, 4.4, 1.5], 45.0, 0.9),
    ([11.4, 4.6, 1.0], 35.0, 0.8),
];

/// Degrees that fall with the distance from three places in parts, 25 far away. It differs on every
/// side of a part.
pub fn heat(p: V3) -> f64 {
    let of = |(at, rise, reach): (V3, f64, f64)| rise / (1.0 + (distance(p, at) / reach).powi(2));
    25.0 + HEAT.into_iter().map(of).sum::<f64>()
}

/// Frames in one turn of a wave.
pub const FRAMES: usize = 24;

/// A frame of a wave: 15 degrees on from the one before.
pub fn frame(index: usize) -> FrameId {
    FrameId {
        index,
        time: None,
        frequency: Some(2.4e9),
        phase: Some(index as f64 * 360.0 / FRAMES as f64),
    }
}

/// A wave that travels along x with the phase in degrees, 8 mm long, 1 at most and falling away from
/// y = 0.
pub fn wave([x, y, _]: V3, phase: f64) -> f64 {
    let angle: f64 = x * TURN - phase;
    angle.to_radians().cos() * (-(y / 6.0).powi(2)).exp()
}

/// The [`wave`] at 60 % of its height and 60 degrees later.
pub fn echo(p: V3, phase: f64) -> f64 {
    0.6 * wave(p, phase - 60.0)
}

/// The [`wave`] or its [`echo`] in all frames at once: what it has of the cosine and of the sine of the
/// phase, as a complex amplitude under `exp(-jωt)`. `None` for a field that does not swing.
pub fn amplitude(field: Field, p: V3) -> Option<[f64; 2]> {
    let of: fn(V3, f64) -> f64 = match field {
        Field::Wave => wave,
        Field::Echo => echo,
        Field::Linear
        | Field::Bump
        | Field::Heat
        | Field::Signed
        | Field::Phase
        | Field::Swirl
        | Field::Rotating => return None,
    };
    Some([of(p, 0.0), of(p, 90.0)])
}

/// What a field has at a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldValue {
    /// A number.
    Scalar(f64),
    /// A vector in the scene's frame.
    Vector(V3),
    /// A phasor: real and imaginary part of each component.
    Phasor([[f64; 2]; 3]),
}

/// One of the formulas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// [`linear`].
    Linear,
    /// [`bump`].
    Bump,
    /// [`heat`].
    Heat,
    /// [`signed`].
    Signed,
    /// [`phase`].
    Phase,
    /// [`swirl`].
    Swirl,
    /// [`rotating`].
    Rotating,
    /// [`wave`], which has [`FRAMES`] frames.
    Wave,
    /// [`echo`], which has as many.
    Echo,
}

impl Field {
    /// Every field, in the order of the menu.
    pub const ALL: [Self; 9] = [
        Self::Linear,
        Self::Bump,
        Self::Heat,
        Self::Signed,
        Self::Phase,
        Self::Swirl,
        Self::Rotating,
        Self::Wave,
        Self::Echo,
    ];

    /// The name in a [`crate::State`].
    pub fn key(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Bump => "bump",
            Self::Heat => "heat",
            Self::Signed => "signed",
            Self::Phase => "phase",
            Self::Swirl => "swirl",
            Self::Rotating => "rotating",
            Self::Wave => "wave",
            Self::Echo => "echo",
        }
    }

    /// The name in the window.
    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear: x + 2y - 3z",
            Self::Bump => "Bump at pad U1.9",
            Self::Heat => "Heat in three parts",
            Self::Signed => "Signed: U1.9 less C3.1",
            Self::Phase => "Phase around U1.9",
            Self::Swirl => "Vector (-y, x, 0)",
            Self::Rotating => "Rotating phasor (1, -i, 0)",
            Self::Wave => "Travelling wave, 24 frames",
            Self::Echo => "Its echo, lower and later",
        }
    }

    /// The unit of the numbers. Plain numbers have none.
    pub fn unit(self) -> Option<&'static str> {
        match self {
            Self::Linear | Self::Swirl => Some("mm"),
            Self::Phase => Some("deg"),
            Self::Heat => Some("°C"),
            Self::Signed => Some("V"),
            Self::Bump | Self::Rotating | Self::Wave | Self::Echo => None,
        }
    }

    /// Its frames. Those that do not change have one without a name.
    pub fn frames(self) -> Vec<FrameId> {
        match self {
            Self::Wave | Self::Echo => (0..FRAMES).map(frame).collect(),
            Self::Linear
            | Self::Bump
            | Self::Heat
            | Self::Signed
            | Self::Phase
            | Self::Swirl
            | Self::Rotating => vec![FrameId::default()],
        }
    }

    /// The value at a scene point in a frame.
    pub fn at(self, p: V3, of: usize) -> FieldValue {
        let now = || frame(of).phase.unwrap_or_default();
        match self {
            Self::Wave => FieldValue::Scalar(wave(p, now())),
            Self::Echo => FieldValue::Scalar(echo(p, now())),
            Self::Linear => FieldValue::Scalar(linear(p)),
            Self::Bump => FieldValue::Scalar(bump(p)),
            Self::Heat => FieldValue::Scalar(heat(p)),
            Self::Signed => FieldValue::Scalar(signed(p)),
            Self::Phase => FieldValue::Scalar(phase(p)),
            Self::Swirl => FieldValue::Vector(swirl(p)),
            Self::Rotating => FieldValue::Phasor(rotating(p)),
        }
    }
}

impl std::fmt::Display for FieldValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Scalar(v) => write!(f, "{v:.4}"),
            Self::Vector([x, y, z]) => write!(f, "({x:.4}, {y:.4}, {z:.4})"),
            Self::Phasor(v) => {
                let [x, y, z] = v.map(|[re, im]| format!("{re:.4} {im:+.4}i"));
                write!(f, "({x}, {y}, {z})")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_formulas_give_their_known_values() {
        assert_eq!(linear([1.0, 2.0, 3.0]), -4.0);
        assert_eq!(bump(PAD), 1.0);
        let beside = [PAD[0] + REACH, PAD[1], PAD[2]];
        assert!((bump(beside) - (-0.5_f64).exp()).abs() < 1e-12);
        let middle = std::array::from_fn(|i| f64::midpoint(PAD[i], OTHER_PAD[i]));
        assert!(signed(middle).abs() < 1e-12);
        assert!(signed(PAD) > 0.9 && signed(OTHER_PAD) < -0.9);
        assert_eq!(swirl([3.0, 4.0, 5.0]), [-4.0, 3.0, 0.0]);
    }

    #[test]
    fn the_amplitude_gives_every_frame_of_the_wave_and_its_echo() {
        let at = [[1.3, -2.0, 0.8], [-7.1, 4.4, 0.0]];
        for (field, p) in [Field::Wave, Field::Echo]
            .into_iter()
            .flat_map(|f| at.map(|p| (f, p)))
        {
            let [a, b] = amplitude(field, p).unwrap();
            for of in 0..FRAMES {
                let (sin, cos) = frame(of).phase.unwrap().to_radians().sin_cos();
                let FieldValue::Scalar(want) = field.at(p, of) else {
                    panic!("a wave is a number")
                };
                assert!((a * cos + b * sin - want).abs() < 1e-12, "{field:?} {of}");
            }
        }
        assert_eq!(amplitude(Field::Bump, PAD), None);
    }

    #[test]
    fn the_vector_formulas_give_their_known_values() {
        assert!((current([5.0, 0.0, 0.8])[1] - 1.0).abs() < 1e-12);
        assert_eq!(current([0.0; 3]), [0.0; 3]);
        assert_eq!(power([9.0, PAD[1], 3.6]), [1.0, 0.0, 0.0]);
        assert_eq!(poles(PAD), None);
        // Halfway both poles push the same way.
        let middle: V3 = std::array::from_fn(|i| f64::midpoint(PAD[i], OTHER_PAD[i]));
        let half = distance(PAD, OTHER_PAD) / 2.0;
        let v = poles(middle).unwrap();
        assert!((distance(v, [0.0; 3]) - 2.0 / (half * half)).abs() < 1e-12);
        assert!(v[0] < 0.0, "from the source to the sink");
    }

    #[test]
    fn the_wave_travels_a_third_of_a_millimetre_with_each_frame() {
        let on = |x: f64| [x, 0.0, 0.8];
        assert_eq!(wave(on(0.0), 0.0), 1.0);
        for index in 0..FRAMES {
            let phase = frame(index).phase.unwrap();
            let crest = on(index as f64 / 3.0);
            assert!((wave(crest, phase) - 1.0).abs() < 1e-12, "{index}");
            assert!((echo(on(crest[0] - 60.0 / TURN), phase) - 0.6).abs() < 1e-12);
        }
    }

    #[test]
    fn the_phase_wraps_at_half_a_turn() {
        let along = |r: f64| phase([PAD[0] + r, PAD[1], PAD[2]]);
        assert_eq!(along(0.0), 0.0);
        assert!((along(2.0) - 90.0).abs() < 1e-9);
        assert!((along(4.0) + 180.0).abs() < 1e-9);
        assert!((along(6.0) + 90.0).abs() < 1e-9);
    }

    #[test]
    fn the_phasor_turns_from_x_to_y() {
        for (degrees, expected) in [
            (0.0, [1.0, 0.0]),
            (90.0, [0.0, 1.0]),
            (180.0, [-1.0, 0.0]),
            (270.0, [0.0, -1.0]),
        ] {
            let (sin, cos) = f64::to_radians(degrees).sin_cos();
            let now = rotating([0.0; 3]).map(|[re, im]| re * cos - im * sin);
            assert!((now[0] - expected[0]).abs() < 1e-12, "{degrees}");
            assert!((now[1] - expected[1]).abs() < 1e-12, "{degrees}");
        }
    }
}
