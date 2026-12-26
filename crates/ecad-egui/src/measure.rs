//! Measuring in a 3D scene: distances, clearances, angles, radii and areas.
//!
//! Nothing here needs a window. The Measure mode of [`Scene3dView`](crate::Scene3dView) makes the
//! same [`Query`] from its picks and asks the same [`Measurer`], so a program gets the numbers that
//! a pointer gets.
//!
//! ```
//! use ecad_egui::assembly::Features;
//! use ecad_egui::measure::{BodyId, Measurer, Quantity, Query, Subject};
//! # use ecad_egui::Scene3dData;
//! # fn show(scene: &Scene3dData) -> Result<(), ecad_egui::measure::MeasureError> {
//! // How near do the parts 1 and 2 of an assembly come?
//! let bodies = [1, 2].map(|i| BodyId::instance(scene, i).map(Subject::Body));
//! let [Some(one), Some(two)] = bodies else { return Ok(()) };
//! let query = Query::new(Quantity::Clearance, [one, two]);
//! let gap = Measurer::default().measure(scene, &mut Features::default(), &query)?;
//! println!("{} mm, off by no more than {} mm", gap.value, gap.tolerance);
//! # Ok(())
//! # }
//! # assert_eq!(show(&Scene3dData::default()), Ok(()));
//! ```
//!
//! Specification: [measurement](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/MEASURE.md).

mod session;
mod solid;
mod solve;

pub(crate) use solid::stretch;
pub use solve::Measurer;

pub use session::{Annotation, MeasureEvent, MeasureSettings, MeasureState, PickFilter};

use ecad_field::geometry::{V3, add, scaled};

use crate::assembly::{AssemblyError, FeatureId, LengthUnit, Shape, trimmed};
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// What is measured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Quantity {
    /// From one point to another, with its parts along X, Y and Z.
    Distance,
    /// From one subject to another along a direction, however far they are beside each other.
    Along(Direction),
    /// The least distance between two subjects.
    Clearance,
    /// Between two lines, planes or axes: 0 to 90 degrees.
    Angle,
    /// The radius of a round edge or wall. [`Measurement::diameter`] is twice that.
    Radius,
    /// Of one or more faces together.
    Area,
}

impl Quantity {
    /// How many subjects it takes, at least and at most.
    #[must_use]
    pub fn subjects(&self) -> (usize, usize) {
        match self {
            Self::Distance | Self::Along(_) | Self::Clearance | Self::Angle => (2, 2),
            Self::Radius => (1, 1),
            Self::Area => (1, usize::MAX),
        }
    }

    /// The unit of its value.
    #[must_use]
    pub fn unit(&self) -> Unit {
        match self {
            Self::Distance | Self::Along(_) | Self::Clearance | Self::Radius => Unit::Millimetre,
            Self::Angle => Unit::Degree,
            Self::Area => Unit::SquareMillimetre,
        }
    }
}

/// The direction of a distance along an axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Direction {
    /// A direction of the scene, of any length.
    Scene(V3),
    /// That of a straight edge, an axis or the normal of a flat face.
    Feature(FeatureId),
}

impl Direction {
    /// X of the scene.
    pub const X: Self = Self::Scene([1.0, 0.0, 0.0]);
    /// Y of the scene.
    pub const Y: Self = Self::Scene([0.0, 1.0, 0.0]);
    /// Z of the scene.
    pub const Z: Self = Self::Scene([0.0, 0.0, 1.0]);
}

/// A place that a feature has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Spot {
    /// One end of a straight edge.
    Start,
    /// The other end.
    End,
    /// Half way along a straight edge.
    Middle,
    /// The middle of a round edge.
    Center,
}

impl Spot {
    /// Where it is, if the shape has it.
    pub(crate) fn of(self, shape: &Shape) -> Option<V3> {
        match (self, *shape) {
            (Self::Start, Shape::Line { from, .. }) => Some(from),
            (Self::End, Shape::Line { to, .. }) => Some(to),
            (Self::Middle, Shape::Line { from, to }) => Some(scaled(add(from, to), 0.5)),
            (Self::Center, Shape::Circle { center, .. }) => Some(center),
            _ => None,
        }
    }
}

/// A point fixed to an instance. It goes along when the instance is moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    /// The instance.
    pub instance: u32,
    /// [`Scene3dData::instance_revision`] when it was set.
    pub revision: u64,
    /// Where it is in the frame of the instance, millimetres.
    pub at: V3,
    /// How far it may be from the place that is meant: 0 for a point the caller knows, more for one
    /// that was found on triangles.
    pub tolerance: f64,
}

impl Anchor {
    /// Fixes a point of the scene to an instance. `None` when there is no such instance.
    #[must_use]
    pub fn new(scene: &Scene3dData, instance: u32, at: V3) -> Option<Self> {
        Some(Self {
            instance,
            revision: scene.instance_revision(instance)?,
            at: scene.instance_transform(instance).inverse().point(at),
            tolerance: 0.0,
        })
    }
}

/// Which meshes of an instance make a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BodyPart {
    /// All of them.
    Whole,
    /// Those that belong to no component: the board with its coatings, or the body of a part.
    Board,
    /// Those of one component, by its number in its own board.
    Component(usize),
}

impl BodyPart {
    /// Whether a mesh, by the component it belongs to in its own board, is in this part.
    #[must_use]
    pub fn has(self, component: Option<usize>) -> bool {
        match self {
            Self::Whole => true,
            Self::Board => component.is_none(),
            Self::Component(c) => component == Some(c),
        }
    }
}

/// Names a body. As with a [`FeatureId`], moving keeps the name and replacing the geometry makes it
/// [`MeasureError::Stale`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyId {
    /// The instance.
    pub instance: u32,
    /// [`Scene3dData::instance_revision`] when it was named.
    pub revision: u64,
    /// Which of its meshes.
    pub part: BodyPart,
}

impl BodyId {
    /// The whole of an instance as it is now. `None` when there is no such instance.
    #[must_use]
    pub fn instance(scene: &Scene3dData, instance: u32) -> Option<Self> {
        Self::part(scene, instance, BodyPart::Whole)
    }

    /// Some of an instance as it is now. `None` when there is no such instance.
    #[must_use]
    pub fn part(scene: &Scene3dData, instance: u32, part: BodyPart) -> Option<Self> {
        Some(Self {
            instance,
            revision: scene.instance_revision(instance)?,
            part,
        })
    }

    /// The meshes that are measured: not those that are fully clear.
    pub(crate) fn meshes(self, scene: &Scene3dData) -> impl Iterator<Item = &CpuMesh> {
        let is_own = move |id: &MeshId| id.instance == self.instance && self.part.has(id.component);
        (scene.meshes.iter()).filter(move |m| is_own(&m.id) && m.color[3] > 0.0)
    }
}

/// What a measurement is taken of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Subject {
    /// A point fixed to an instance.
    Point(Anchor),
    /// A place that a feature has. It is as exact as the feature.
    Spot(FeatureId, Spot),
    /// A face or an edge as far as it goes.
    Feature(FeatureId),
    /// The endless line along a straight edge, or through the middle of a round edge or wall.
    Axis(FeatureId),
    /// All surfaces of a body.
    Body(BodyId),
}

/// One thing to measure.
#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    /// What is measured.
    pub quantity: Quantity,
    /// What it is taken of, see [`Quantity::subjects`].
    pub subjects: Vec<Subject>,
}

impl Query {
    /// A quantity of some subjects.
    pub fn new(quantity: Quantity, subjects: impl IntoIterator<Item = Subject>) -> Self {
        Self {
            quantity,
            subjects: subjects.into_iter().collect(),
        }
    }
}

/// The unit of a [`Measurement::value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Unit {
    /// Millimetres.
    Millimetre,
    /// Degrees.
    Degree,
    /// Square millimetres.
    SquareMillimetre,
}

impl Unit {
    /// A value of this unit for a person, with lengths and areas in `length`, such as `0.5 in` or
    /// `12 mm²`. It is rounded.
    #[must_use]
    pub fn text(self, value: f64, length: LengthUnit) -> String {
        self.written(value, length, self.decimals(length))
    }

    /// The most decimals that are written.
    fn decimals(self, length: LengthUnit) -> usize {
        match (self, length) {
            (Self::Degree, _) | (Self::Millimetre, LengthUnit::Mil) => 3,
            (Self::Millimetre | Self::SquareMillimetre, LengthUnit::Mm) => 4,
            (Self::Millimetre | Self::SquareMillimetre, LengthUnit::Inch) => 6,
            (Self::SquareMillimetre, LengthUnit::Mil) => 1,
        }
    }

    /// The value in the unit that is written.
    fn number(self, value: f64, length: LengthUnit) -> f64 {
        match self {
            Self::Millimetre => length.from_mm(value),
            Self::Degree => value,
            Self::SquareMillimetre => length.from_mm(length.from_mm(value)),
        }
    }

    fn written(self, value: f64, length: LengthUnit, decimals: usize) -> String {
        let number = trimmed(self.number(value, length), decimals);
        match self {
            Self::Millimetre => format!("{number} {}", length.symbol()),
            Self::Degree => format!("{number}°"),
            Self::SquareMillimetre => format!("{number} {}²", length.symbol()),
        }
    }
}

/// The decimals that show the first digit of a small number, up to `most`.
fn first_digit(number: f64, most: usize) -> usize {
    (0..most)
        .find(|d| number * 10f64.powi(*d as i32) >= 1.0)
        .unwrap_or(most)
}

/// How a value was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Method {
    /// From shapes and points that the host gave. Exact but for the last digits of `f64`.
    Analytic,
    /// From the corners and flat sides of triangles.
    Triangles,
    /// From a line, plane, circle or cylinder that was fitted to the corners of triangles. They are
    /// taken to lie on the shape that was meant.
    Fitted,
}

/// What was measured.
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    /// What was asked, with the names of all that was measured.
    pub query: Query,
    /// The value in [`Self::unit`].
    pub value: f64,
    /// Millimetres, degrees or square millimetres.
    pub unit: Unit,
    /// How it was found.
    pub method: Method,
    /// How far the value may be from that of the shapes that were meant, in [`Self::unit`]. With
    /// curved surfaces that are known as triangles only it is an estimate from how far their chords
    /// are inside the curve.
    pub tolerance: f64,
    /// Where it was measured, in the scene:
    /// - lengths between two subjects: the point on the first and that on the second;
    /// - angles: a point on the first, the corner, a point on the second. Parallel subjects have no
    ///   corner and two points;
    /// - radii: the middle and a point on the rim;
    /// - areas: a point of each face.
    pub witnesses: Vec<V3>,
    /// From the first subject to the second along X, Y and Z of the scene. For lengths between two
    /// subjects.
    pub components: Option<V3>,
    /// Whether what a clearance was measured between comes together, as near as single precision tells.
    /// How far a curve reaches past its triangles does not count here, only in [`Self::tolerance`].
    pub touches: bool,
    /// With a clearance of a round edge or wall: the same from its middle or axis, and between two
    /// round ones from the one middle to the other.
    pub centers: Option<Box<Measurement>>,
}

impl Measurement {
    /// Whether the value comes from shapes the host gave, not from triangles.
    #[must_use]
    pub fn is_exact(&self) -> bool {
        self.method == Method::Analytic
    }

    /// Whether a clearance is none: the surfaces touch or cross.
    #[must_use]
    pub fn is_touching(&self) -> bool {
        self.query.quantity == Quantity::Clearance && self.touches
    }

    /// Twice the radius that was measured.
    #[must_use]
    pub fn diameter(&self) -> Option<f64> {
        (self.query.quantity == Quantity::Radius).then_some(self.value * 2.0)
    }

    /// The tolerance of what [`Self::text`] writes, which can be a diameter.
    fn off(&self) -> f64 {
        self.tolerance * if self.diameter().is_some() { 2.0 } else { 1.0 }
    }

    /// The decimals that the tolerance leaves meaning to.
    fn decimals(&self, unit: LengthUnit) -> usize {
        let most = self.unit.decimals(unit);
        if self.is_exact() {
            most
        } else {
            first_digit(self.unit.number(self.off(), unit), most)
        }
    }

    /// The value for a person, with `≈` before one that is not exact and no digits that the
    /// tolerance makes meaningless: `≈ 10 mm`, `Ø 3.2 mm`.
    #[must_use]
    pub fn text(&self, unit: LengthUnit) -> String {
        let sign = if self.is_exact() { "" } else { "≈ " };
        let (round, value) = match self.diameter() {
            Some(diameter) => ("Ø ", diameter),
            None => ("", self.value),
        };
        let number = self.unit.written(value, unit, self.decimals(unit));
        format!("{sign}{round}{number}")
    }

    /// [`Self::components`] for a person, with as many digits as the value has: `X 10  Y 3  Z -4`.
    #[must_use]
    pub fn components_text(&self, unit: LengthUnit) -> Option<String> {
        let decimals = self.decimals(unit);
        let [x, y, z] = (self.components?).map(|v| trimmed(unit.from_mm(v), decimals));
        Some(format!("X {x}  Y {y}  Z {z}"))
    }

    /// [`Self::centers`] for a person: `Centre to centre ≈ 12 mm`, or `To centre ≈ 12 mm` when only one
    /// of the two is round.
    #[must_use]
    pub fn centers_text(&self, unit: LengthUnit) -> Option<String> {
        let centers = self.centers.as_deref()?;
        let both = (self.query.subjects.iter())
            .zip(&centers.query.subjects)
            .all(|(own, middle)| own != middle);
        let what = if both {
            "Centre to centre"
        } else {
            "To centre"
        };
        Some(format!("{what} {}", centers.text(unit)))
    }

    /// The tolerance for a person, to one digit and rounded up: `± 0.02 mm`. With a diameter in
    /// [`Self::text`] it is that of the diameter.
    #[must_use]
    pub fn tolerance_text(&self, unit: LengthUnit) -> String {
        let off = self.off();
        let decimals = first_digit(self.unit.number(off, unit), 12);
        // Up by half of the last digit, which rounding to the nearest takes away again.
        let step = self.unit.number(1.0, unit);
        let up = off + 0.499 * 10f64.powi(-(decimals as i32)) / step;
        format!("± {}", self.unit.written(up, unit, decimals))
    }
}

/// Why there is no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MeasureError {
    /// Measure mode is off.
    Off,
    /// The scene has no such instance.
    UnknownInstance,
    /// The instance has no such face, edge or component.
    UnknownFeature,
    /// The geometry was replaced after it was named.
    Stale,
    /// It takes more or fewer subjects.
    Count,
    /// The same thing twice, or a body and a part of it.
    Same,
    /// This quantity is not defined for such a subject.
    Unsupported,
    /// The triangles fit more than one shape, such as a cylinder and a prism with eight sides.
    Ambiguous,
    /// The subject is there, but nothing says how far it reaches: the host gave it without triangles
    /// or lines.
    NoGeometry,
    /// The instance is scaled or mirrored, so its faces and edges have no known shape. Bodies can
    /// still be measured.
    NotRigid,
    /// A number is not finite, or a direction is 0.
    Range,
}

impl From<AssemblyError> for MeasureError {
    fn from(error: AssemblyError) -> Self {
        match error {
            AssemblyError::UnknownInstance => Self::UnknownInstance,
            AssemblyError::Stale => Self::Stale,
            AssemblyError::Ambiguous => Self::Ambiguous,
            AssemblyError::NotRigid => Self::NotRigid,
            AssemblyError::Range => Self::Range,
            AssemblyError::UnknownFeature | AssemblyError::Hidden => Self::UnknownFeature,
            AssemblyError::Off => Self::Off,
            AssemblyError::Unsupported
            | AssemblyError::Incompatible
            | AssemblyError::Incomplete
            | AssemblyError::Locked
            | AssemblyError::Fixed
            | AssemblyError::Busy => Self::Unsupported,
        }
    }
}

impl std::fmt::Display for MeasureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Off => "measuring is off",
            Self::UnknownInstance => "there is no such instance",
            Self::UnknownFeature => "there is no such face, edge or part",
            Self::Stale => "the geometry was replaced after it was picked",
            Self::Count => "it takes another number of picks",
            Self::Same => "choose two different things",
            Self::Unsupported => "this cannot be measured here",
            Self::Ambiguous => "the triangles fit more than one shape",
            Self::NoGeometry => "nothing says how far this reaches",
            Self::NotRigid => "the instance is scaled or mirrored",
            Self::Range => "a number is not usable",
        })
    }
}

impl std::error::Error for MeasureError {}
