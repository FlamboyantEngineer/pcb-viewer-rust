//! Measuring in a 3D scene: distances, clearances, angles, radii and areas.
//!
//! Nothing here needs a window. The Measure mode of `Scene3dView` makes the
//! same [`Query`] from its picks and asks the same [`Measurer`], so a program gets the numbers that
//! a pointer gets.
//!
//! ```
//! use ecad_scene::assembly::Features;
//! use ecad_scene::measure::{BodyId, Measurer, Quantity, Query, Subject};
//! # use ecad_scene::Scene3dData;
//! # fn show(scene: &Scene3dData) -> Result<(), ecad_scene::measure::MeasureError> {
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

pub(crate) mod desk;
mod session;
pub(crate) mod solid;
mod solve;
pub(crate) mod tool;

pub use solve::Measurer;
pub use tool::{Annotations, MeasurePicture, MeasureSession, MeasureStage};

pub use session::{
    Annotation, MeasureEvent, MeasurePrompt, MeasureSettings, MeasureState, PickFilter,
};

use ecad_field::geometry::{V3, add, scaled, sub};

use crate::assembly::{AssemblyError, FeatureId, LengthUnit, Shape, trimmed};
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// What is measured.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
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
    /// What a tool offers, each with a [`Self::label`] of its own. A distance can be measured along any other
    /// [`Direction`] too.
    pub const COMMON: [Self; 8] = [
        Self::Distance,
        Self::Along(Direction::X),
        Self::Along(Direction::Y),
        Self::Along(Direction::Z),
        Self::Clearance,
        Self::Angle,
        Self::Radius,
        Self::Area,
    ];

    /// Its name in English.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Distance => "Distance",
            Self::Along(Direction::X) => "Along X",
            Self::Along(Direction::Y) => "Along Y",
            Self::Along(Direction::Z) => "Along Z",
            Self::Along(_) => "Along a direction",
            Self::Clearance => "Clearance",
            Self::Angle => "Angle",
            Self::Radius => "Radius",
            Self::Area => "Area",
        }
    }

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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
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
    #[doc(hidden)]
    pub fn of(self, shape: &Shape) -> Option<V3> {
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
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
    #[doc(hidden)]
    pub fn meshes(self, scene: &Scene3dData) -> impl Iterator<Item = &CpuMesh> {
        let is_own = move |id: &MeshId| id.instance == self.instance && self.part.has(id.component);
        (scene.meshes.iter()).filter(move |m| is_own(&m.id) && m.has_pixels())
    }
}

/// What a measurement is taken of.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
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

impl Subject {
    /// The instance that it is of.
    #[must_use]
    pub fn instance(&self) -> u32 {
        match self {
            Self::Point(anchor) => anchor.instance,
            Self::Spot(id, _) | Self::Feature(id) | Self::Axis(id) => id.mesh.instance,
            Self::Body(body) => body.instance,
        }
    }
}

/// One thing to measure. It names all that it needs, so a host that keeps dimensions saves this, in a form of
/// its own or with the feature `serde`.
///
/// The names in it hold as a [`FeatureId`] does: for the same triangles and the same
/// [`Features::VERSION`](crate::assembly::Features::VERSION). [`Self::rebound`] brings a saved one into a scene
/// that was built again.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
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

    /// The instances that it names, each once and in order.
    #[must_use]
    pub fn instances(&self) -> Vec<u32> {
        let along = match self.quantity {
            Quantity::Along(Direction::Feature(id)) => Some(id.mesh.instance),
            _ => None,
        };
        let subjects = self.subjects.iter().map(Subject::instance);
        let all: std::collections::BTreeSet<u32> = subjects.chain(along).collect();
        all.into_iter().collect()
    }

    /// The same query in a scene that was built again: `instance` gives the number that an instance has there,
    /// and every name in the query gets the revision that it has there. `None` when an instance is gone.
    ///
    /// Only the caller knows whether the geometry is what it was when the query was made. When it is not,
    /// drop the query, for its names may mean other faces.
    #[must_use]
    pub fn rebound(
        &self,
        scene: &Scene3dData,
        instance: impl Fn(u32) -> Option<u32>,
    ) -> Option<Self> {
        self.renamed(|of, _| {
            let number = instance(of)?;
            Some((number, scene.instance_revision(number)?))
        })
    }

    /// The same query with the number and the revision that `name` gives for those of each instance.
    fn renamed(&self, name: impl Fn(u32, u64) -> Option<(u32, u64)>) -> Option<Self> {
        let feature = |id: FeatureId| {
            let (instance, revision) = name(id.mesh.instance, id.revision)?;
            Some(FeatureId {
                mesh: MeshId {
                    instance,
                    ..id.mesh
                },
                revision,
                ..id
            })
        };
        let subject = |subject: &Subject| {
            Some(match *subject {
                Subject::Point(anchor) => {
                    let (instance, revision) = name(anchor.instance, anchor.revision)?;
                    Subject::Point(Anchor {
                        instance,
                        revision,
                        ..anchor
                    })
                }
                Subject::Spot(id, spot) => Subject::Spot(feature(id)?, spot),
                Subject::Feature(id) => Subject::Feature(feature(id)?),
                Subject::Axis(id) => Subject::Axis(feature(id)?),
                Subject::Body(body) => {
                    let (instance, revision) = name(body.instance, body.revision)?;
                    Subject::Body(BodyId {
                        instance,
                        revision,
                        ..body
                    })
                }
            })
        };
        Some(Self {
            quantity: match self.quantity {
                Quantity::Along(Direction::Feature(id)) => {
                    Quantity::Along(Direction::Feature(feature(id)?))
                }
                other => other,
            },
            subjects: self.subjects.iter().map(subject).collect::<Option<_>>()?,
        })
    }
}

/// The unit of a [`Measurement::value`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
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
            (Self::Degree, _) => 3,
            (Self::SquareMillimetre, LengthUnit::Mil) => 1,
            (Self::Millimetre | Self::SquareMillimetre, _) => length.decimals(),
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum Method {
    /// From shapes and points that the host gave. Exact but for the last digits of `f64`.
    Analytic,
    /// From the corners and flat sides of triangles.
    Triangles,
    /// From a line, plane, circle or cylinder that was fitted to the corners of triangles. They are
    /// taken to lie on the shape that was meant.
    Fitted,
}

/// Between which middles a [`RoundLength`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum RoundKind {
    /// Between the axes of two holes or shafts. For parallel ones it is square to both, at whatever
    /// heights they are.
    AxisToAxis,
    /// Between the middles of two round edges, straight from the one to the other.
    CenterToCenter,
    /// From the axis of a hole or shaft to the middle of a round edge.
    AxisToCenter,
    /// From the axis of a hole or shaft to something that is not round.
    ToAxis,
    /// From the middle of a round edge to something that is not round.
    ToCenter,
}

impl RoundKind {
    /// What is written before the value.
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::AxisToAxis => "Between axes",
            Self::CenterToCenter => "Centre to centre",
            Self::AxisToCenter => "Axis to centre",
            Self::ToAxis => "To axis",
            Self::ToCenter => "To centre",
        }
    }
}

/// What a clearance is from the middle of what is round, instead of from its surface.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct RoundLength {
    /// Between which middles.
    pub kind: RoundKind,
    /// Millimetres.
    pub value: f64,
    /// How it was found.
    pub method: Method,
    /// How far the value may be off, millimetres.
    pub tolerance: f64,
    /// Where it was measured on the side of the first subject, in the scene.
    pub from: V3,
    /// The same on the side of the second.
    pub to: V3,
}

impl RoundLength {
    /// The kind and the value for a person, as [`Measurement::text`] writes them:
    /// `Between axes ≈ 12 mm`.
    #[must_use]
    pub fn text(&self, unit: LengthUnit) -> String {
        format!("{} {}", self.kind.text(), self.value_text(unit))
    }

    /// The value alone: `≈ 12 mm`.
    #[must_use]
    pub fn value_text(&self, unit: LengthUnit) -> String {
        let number = Rounded {
            unit: Unit::Millimetre,
            value: self.value,
            tolerance: self.tolerance,
            method: self.method,
        };
        number.text("", unit)
    }
}

/// Where a value was measured, in the scene, and what else belongs to its quantity.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase", rename_all_fields = "camelCase")
)]
#[non_exhaustive]
pub enum Detail {
    /// A length between two subjects.
    #[non_exhaustive]
    Length {
        /// The point on the first.
        from: V3,
        /// The point on the second.
        to: V3,
        /// Whether what a clearance was measured between comes together, as near as single precision
        /// tells. How far a curve reaches past its triangles does not count here, only in
        /// [`Measurement::tolerance`]. Other lengths never say so.
        touches: bool,
        /// With a clearance of a round edge or wall: the same from its middle or axis, where that says
        /// something.
        round: Option<RoundLength>,
    },
    /// An angle.
    #[non_exhaustive]
    Angle {
        /// A point on the first side.
        from: V3,
        /// Where the sides meet. Parallel ones do not.
        corner: Option<V3>,
        /// A point on the second side.
        to: V3,
    },
    /// A radius.
    #[non_exhaustive]
    Radius {
        /// The middle.
        center: V3,
        /// A point on the rim.
        rim: V3,
    },
    /// An area.
    #[non_exhaustive]
    Area {
        /// A point of each face.
        places: Vec<V3>,
    },
}

/// What was measured.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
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
    /// Where it was measured, and what holds for its quantity only.
    pub detail: Detail,
}

/// A number with what its digits depend on.
struct Rounded {
    unit: Unit,
    value: f64,
    tolerance: f64,
    method: Method,
}

impl Rounded {
    /// The decimals that the tolerance leaves meaning to.
    fn decimals(&self, length: LengthUnit) -> usize {
        let most = self.unit.decimals(length);
        if self.method == Method::Analytic {
            most
        } else {
            first_digit(self.unit.number(self.tolerance, length), most)
        }
    }

    fn text(&self, before: &str, length: LengthUnit) -> String {
        let is_exact = self.method == Method::Analytic;
        let sign = if is_exact { "" } else { "≈ " };
        let number = self.unit.written(self.value, length, self.decimals(length));
        format!("{sign}{before}{number}")
    }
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
        matches!(self.detail, Detail::Length { touches: true, .. })
    }

    /// Twice the radius that was measured.
    #[must_use]
    pub fn diameter(&self) -> Option<f64> {
        matches!(self.detail, Detail::Radius { .. }).then_some(self.value * 2.0)
    }

    /// From the first subject to the second along X, Y and Z of the scene, for lengths between two
    /// subjects.
    #[must_use]
    pub fn components(&self) -> Option<V3> {
        match &self.detail {
            Detail::Length { from, to, .. } => Some(sub(*to, *from)),
            Detail::Angle { .. } | Detail::Radius { .. } | Detail::Area { .. } => None,
        }
    }

    /// The same clearance from the middle or the axis of what is round, where that says something.
    #[must_use]
    pub fn round(&self) -> Option<&RoundLength> {
        match &self.detail {
            Detail::Length { round, .. } => round.as_ref(),
            Detail::Angle { .. } | Detail::Radius { .. } | Detail::Area { .. } => None,
        }
    }

    /// The points of [`Self::detail`] in order: the two ends of a length, a point on each side of an
    /// angle with the corner between them, the middle and the rim of a radius, a place on each face.
    #[must_use]
    pub fn witnesses(&self) -> Vec<V3> {
        match &self.detail {
            Detail::Length { from, to, .. } => vec![*from, *to],
            Detail::Angle { from, corner, to } => [Some(*from), *corner, Some(*to)]
                .into_iter()
                .flatten()
                .collect(),
            Detail::Radius { center, rim } => vec![*center, *rim],
            Detail::Area { places } => places.clone(),
        }
    }

    /// What [`Self::text`] writes, which can be a diameter.
    fn rounded(&self) -> Rounded {
        let times = if self.diameter().is_some() { 2.0 } else { 1.0 };
        Rounded {
            unit: self.unit,
            value: self.value * times,
            tolerance: self.tolerance * times,
            method: self.method,
        }
    }

    /// The value for a person, with `≈` before one that is not exact and no digits that the
    /// tolerance makes meaningless: `≈ 10 mm`, `Ø 3.2 mm`.
    #[must_use]
    pub fn text(&self, unit: LengthUnit) -> String {
        let before = if self.diameter().is_some() { "Ø " } else { "" };
        self.rounded().text(before, unit)
    }

    /// The radius for a person, beside the diameter that [`Self::text`] writes: `R 1.6 mm`.
    #[must_use]
    pub fn radius_text(&self, unit: LengthUnit) -> Option<String> {
        self.diameter()?;
        let radius = Rounded {
            unit: self.unit,
            value: self.value,
            tolerance: self.tolerance,
            method: self.method,
        };
        Some(radius.text("R ", unit))
    }

    /// [`Self::components`] for a person, with as many digits as the value has: `X 10  Y 3  Z -4`.
    #[must_use]
    pub fn components_text(&self, unit: LengthUnit) -> Option<String> {
        let decimals = self.rounded().decimals(unit);
        let [x, y, z] = (self.components()?).map(|v| trimmed(unit.from_mm(v), decimals));
        Some(format!("X {x}  Y {y}  Z {z}"))
    }

    /// The tolerance for a person, to one digit and rounded up: `± 0.02 mm`. With a diameter in
    /// [`Self::text`] it is that of the diameter.
    #[must_use]
    pub fn tolerance_text(&self, unit: LengthUnit) -> String {
        let off = self.rounded().tolerance;
        let decimals = first_digit(self.unit.number(off, unit), 12);
        // Up by half of the last digit, which rounding to the nearest takes away again.
        let step = self.unit.number(1.0, unit);
        let up = off + 0.499 * 10f64.powi(-(decimals as i32)) / step;
        format!("± {}", self.unit.written(up, unit, decimals))
    }
}

/// Why there is no value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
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
    /// The same thing twice, a body and a part of it, or an edge and a place of it.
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
    /// It takes longer than a frame of the view and is being worked out. A later frame has it.
    Pending,
}

impl From<AssemblyError> for MeasureError {
    fn from(error: AssemblyError) -> Self {
        match error {
            AssemblyError::UnknownInstance => Self::UnknownInstance,
            AssemblyError::Stale => Self::Stale,
            AssemblyError::Ambiguous => Self::Ambiguous,
            AssemblyError::NotRigid => Self::NotRigid,
            AssemblyError::Range => Self::Range,
            AssemblyError::Pending => Self::Pending,
            AssemblyError::UnknownFeature | AssemblyError::Hidden => Self::UnknownFeature,
            AssemblyError::Off => Self::Off,
            AssemblyError::Unsupported
            | AssemblyError::Incompatible
            | AssemblyError::Incomplete
            | AssemblyError::Locked
            | AssemblyError::Fixed
            | AssemblyError::Busy
            | AssemblyError::InstanceTaken => Self::Unsupported,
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
            Self::Pending => "it is being worked out",
        })
    }
}

impl std::error::Error for MeasureError {}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(quantity: Quantity, value: f64, tolerance: f64) -> Measurement {
        Measurement {
            unit: quantity.unit(),
            query: Query::new(quantity, []),
            value,
            method: Method::Triangles,
            tolerance,
            detail: match quantity {
                Quantity::Radius => Detail::Radius {
                    center: [0.0; 3],
                    rim: [0.0; 3],
                },
                _ => Detail::Area { places: Vec::new() },
            },
        }
    }

    /// PV-MEAS-2.4
    #[test]
    fn a_coarse_value_keeps_the_zeros_before_its_point() {
        let gap = plain(Quantity::Clearance, 12.7, 0.03);
        assert_eq!(gap.text(LengthUnit::Mil), "≈ 500 mil");
        let area = plain(Quantity::Area, 200.0, 9.6);
        assert_eq!(area.text(LengthUnit::Mm), "≈ 200 mm²");
        assert_eq!(area.tolerance_text(LengthUnit::Mm), "± 10 mm²");
        let angle = plain(Quantity::Angle, 90.0, 1.2);
        assert_eq!(angle.text(LengthUnit::Mm), "≈ 90°");
        let none = plain(Quantity::Clearance, 0.0, 0.03);
        assert_eq!(none.text(LengthUnit::Mil), "≈ 0 mil");
    }

    /// PV-MEAS-2.4
    #[test]
    fn a_diameter_and_the_parts_of_a_distance_have_no_more_digits_than_they_deserve() {
        let hole = plain(Quantity::Radius, 1.607, 0.006);
        assert_eq!(hole.text(LengthUnit::Mm), "≈ Ø 3.21 mm");
        assert_eq!(hole.tolerance_text(LengthUnit::Mm), "± 0.02 mm");
        let radius = hole.radius_text(LengthUnit::Mm);
        assert_eq!(radius.as_deref(), Some("≈ R 1.607 mm"));
        let far = Measurement {
            detail: Detail::Length {
                from: [0.0; 3],
                to: [0.123_45, -0.25, 0.0],
                touches: false,
                round: None,
            },
            ..plain(Quantity::Distance, 0.2788, 0.02)
        };
        assert_eq!(far.text(LengthUnit::Mm), "≈ 0.28 mm");
        let parts = far.components_text(LengthUnit::Mm);
        assert_eq!(parts.as_deref(), Some("X 0.12  Y -0.25  Z 0"));
        assert_eq!(hole.components_text(LengthUnit::Mm), None);
        assert_eq!(far.radius_text(LengthUnit::Mm), None);
    }
}
