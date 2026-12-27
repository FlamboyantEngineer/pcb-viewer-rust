//! Placing the boards and parts of an assembly: poses, units, geometric features and alignment.
//!
//! Nothing here needs a window. `Scene3dView` uses the same types and the same
//! calculations for its handles and its align mode, so a program gets the poses a pointer gets.
//!
//! ```
//! use ecad_scene::assembly::{Alignment, Pose, Shape, align};
//!
//! // A part lying 10 mm above a floor is seated on it, and keeps its place along the floor.
//! let pose = Pose::at([4.0, 5.0, 10.0]);
//! let bottom = Shape::Plane { point: [4.0, 5.0, 9.0], normal: [0.0, 0.0, -1.0] };
//! let floor = Shape::Plane { point: [0.0; 3], normal: [0.0, 0.0, 1.0] };
//! let seated = align(&pose, pose.position, &bottom, &floor, Alignment::default())?;
//! assert_eq!(seated, Pose::at([4.0, 5.0, 1.0]));
//! # Ok::<(), ecad_scene::assembly::AssemblyError>(())
//! ```
//!
//! Specification: [assemblies](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/ASSEMBLY.md).

mod align;
pub(crate) mod aligning;
pub mod expression;
pub(crate) mod feature;
mod infer;
mod outline;
pub(crate) mod pose;
mod session;

pub use align::{Alignment, Relation, align};
pub use aligning::{AlignSession, AlignStage};
pub(crate) use feature::is_body;
pub use feature::{
    Certainty, Feature, FeatureId, FeatureKind, FeaturePart, Features, Shape, SuppliedFeature,
};
pub(crate) use infer::Topology;
pub use pose::{LengthStep, LengthUnit, Pose, Snap};
pub(crate) use pose::{rotation, trimmed};

pub use session::{
    AlignPicks, AlignState, AlignStep, AssemblyEvent, AssemblySettings, Axis, DragState,
    FeatureFilter, Handle, MovingPick,
};

/// Why an assembly was not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum AssemblyError {
    /// Assembly editing is off.
    Off,
    /// The scene has no such instance, or none is selected.
    UnknownInstance,
    /// The instance is locked.
    Locked,
    /// Instance 0 is the scene's own board, whose coordinates the scene has. It stays in place.
    Fixed,
    /// The instance is scaled or mirrored, so no position and angles describe its place.
    NotRigid,
    /// A drag or an alignment is under way.
    Busy,
    /// A number is not finite, or a direction or radius is 0.
    Range,
    /// The geometry was replaced after the feature was found.
    Stale,
    /// There is no such feature.
    UnknownFeature,
    /// The feature is on a part of the scene that is not shown.
    Hidden,
    /// The feature is no plane, straight edge, circle or cylinder.
    Unsupported,
    /// The triangles fit more than one shape, such as a cylinder and a prism with eight sides.
    Ambiguous,
    /// The two features cannot be aligned with each other.
    Incompatible,
    /// A source and a target have to be chosen first.
    Incomplete,
    /// The faces and edges of a large part are being looked for. A later frame has them.
    Pending,
    /// The number for a new instance is 0, which is the scene's own board, or has an instance already.
    InstanceTaken,
}

impl std::fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Off => "assembly editing is off",
            Self::UnknownInstance => "there is no such instance",
            Self::Locked => "the instance is locked",
            Self::Fixed => "the scene's own board stays in place",
            Self::NotRigid => "the instance is scaled or mirrored",
            Self::Busy => "a drag or an alignment is under way",
            Self::Range => "a number is not usable",
            Self::Stale => "the geometry was replaced after this feature was found",
            Self::UnknownFeature => "there is no such feature",
            Self::Hidden => "the feature is hidden",
            Self::Unsupported => "only planes, straight edges, circles and cylinders are aligned",
            Self::Ambiguous => "the triangles fit more than one shape",
            Self::Incompatible => "these two features cannot be aligned with each other",
            Self::Incomplete => "choose a source and a target first",
            Self::Pending => "its faces and edges are being looked for",
            Self::InstanceTaken => "the number for a new instance is 0 or has one already",
        })
    }
}

impl std::error::Error for AssemblyError {}
