//! What a host sets for assembly editing and what it is told: settings, state and events.

use std::collections::BTreeSet;

use ecad_field::geometry::V3;

use super::{Alignment, AssemblyError, Feature, Pose, Snap};

/// Which features the pointer finds in align mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum FeatureFilter {
    /// Faces, and edges near the pointer.
    #[default]
    All,
    /// Faces only.
    Faces,
    /// Edges only.
    Edges,
}

/// What a host sets for assembly editing. It takes effect at once and moves nothing.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct AssemblySettings {
    /// The steps of a drag.
    pub snap: Snap,
    /// The instances that stay where they are. They can be selected and aligned with. A gesture that
    /// moves one ends as cancelled when it is locked. A lock keeps hands off, not the document
    /// (`Scene3dView::restore_instance_pose`).
    pub locked: BTreeSet<u32>,
    /// What the pointer finds in align mode.
    /// `Scene3dView::align_pick` takes any feature.
    pub filter: FeatureFilter,
}

/// What happened in assembly editing.
///
/// `Began`, any number of `Previewed`, then one of `Committed` and `Cancelled` make a gesture, a drag
/// of a handle or an alignment. A commit is one step for an undo history. What a host does itself with
/// `Scene3dView::select_instance` and
/// `Scene3dView::set_instance_pose` is not told back to it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum AssemblyEvent {
    /// A click selected an instance, or none on empty space.
    Selected(Option<u32>),
    /// The selected instance is not in the scene that `Scene3dView::set_data`
    /// brought. Nothing is selected now.
    SelectionGone(u32),
    /// A gesture began at this pose. An alignment does with its source, which tells what moves.
    Began {
        /// The instance.
        instance: u32,
        /// Where it is.
        pose: Pose,
    },
    /// The instance is shown at another pose.
    Previewed {
        /// The instance.
        instance: u32,
        /// Where it is shown.
        pose: Pose,
    },
    /// The gesture ended and the instance stays where it is.
    Committed {
        /// The instance.
        instance: u32,
        /// Where it was before.
        from: Pose,
        /// Where it is now.
        to: Pose,
    },
    /// The gesture ended without a change, by Escape, by the host, or because nothing was moved.
    Cancelled {
        /// The instance.
        instance: u32,
        /// Where it is again.
        pose: Pose,
    },
    /// A face or an edge was clicked that cannot be taken. Those chosen before stay.
    Refused(AssemblyError),
    /// Align mode was turned off, by Escape or by the host. It follows the `Cancelled` of an alignment
    /// that was under way.
    AlignEnded,
}

/// What an alignment waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum AlignStep {
    /// A face or an edge of the instance that is to move.
    Source,
    /// A face or an edge of another instance, also in place of one that gives no result.
    Target,
    /// Both are there and the result is shown. It can be applied.
    Ready,
}

impl std::fmt::Display for AlignStep {
    /// What to do next, for a person who reads English.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Source => "Pick a face or an edge of the part that moves",
            Self::Target => "Pick the face or the edge of another part that it goes to",
            Self::Ready => "Apply the alignment, or change it",
        })
    }
}

/// Align mode while it is on.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct AlignState {
    /// Relation, offset and direction.
    pub how: Alignment,
    /// The feature under the pointer.
    pub hovered: Option<Feature>,
    /// Why the last pick was refused, or the picks were dropped. Why two that were taken give no result
    /// is in [`AlignPicks::Both`].
    pub problem: Option<AssemblyError>,
    /// What was picked.
    pub picks: AlignPicks,
}

/// What was picked in align mode.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum AlignPicks {
    /// Nothing, so nothing moves.
    None,
    /// What moves.
    Source(MovingPick),
    /// What moves and what it goes to.
    Both {
        /// What moves.
        moving: MovingPick,
        /// The feature it is aligned with.
        target: Feature,
        /// Where the instance goes and is shown, or why it cannot. Then it is where it was.
        result: Result<Pose, AssemblyError>,
    },
}

/// The source of an alignment and the instance that moves with it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct MovingPick {
    /// The instance: the one that the source is on.
    pub instance: u32,
    /// Where it was.
    pub from: Pose,
    /// The feature that is aligned, where it is shown now.
    pub source: Feature,
}

impl AlignState {
    /// What the alignment waits for.
    #[must_use]
    pub fn step(&self) -> AlignStep {
        match self.picks {
            AlignPicks::None => AlignStep::Source,
            AlignPicks::Source(_) | AlignPicks::Both { result: Err(_), .. } => AlignStep::Target,
            AlignPicks::Both { result: Ok(_), .. } => AlignStep::Ready,
        }
    }

    /// What moves, once a source was picked.
    #[must_use]
    pub fn moving(&self) -> Option<MovingPick> {
        match self.picks {
            AlignPicks::None => None,
            AlignPicks::Source(moving) | AlignPicks::Both { moving, .. } => Some(moving),
        }
    }

    /// The feature that the source is aligned with.
    #[must_use]
    pub fn target(&self) -> Option<Feature> {
        match self.picks {
            AlignPicks::None | AlignPicks::Source(_) => None,
            AlignPicks::Both { target, .. } => Some(target),
        }
    }
}

/// A drag of a handle under way.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct DragState {
    /// The instance that moves.
    pub instance: u32,
    /// The handle.
    pub handle: Handle,
    /// How far it has gone, in millimetres for an arrow and in degrees for an arc.
    pub travel: f64,
}

impl DragState {
    #[doc(hidden)]
    #[must_use]
    pub const fn new(instance: u32, handle: Handle, travel: f64) -> Self {
        Self {
            instance,
            handle,
            travel,
        }
    }
}

/// An axis of the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum Axis {
    /// To the right on a board seen from the top.
    X,
    /// Up on a board seen from the top.
    Y,
    /// Out of the top of a board.
    Z,
}

impl Axis {
    /// All three.
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    /// Its place in a list of three numbers.
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Self::X => 0,
            Self::Y => 1,
            Self::Z => 2,
        }
    }

    /// The one after it: Y after X, and X after Z.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::X => Self::Y,
            Self::Y => Self::Z,
            Self::Z => Self::X,
        }
    }

    /// Its name.
    #[must_use]
    pub fn label(self) -> &'static str {
        ["X", "Y", "Z"][self.index()]
    }

    /// Its direction in the scene.
    #[must_use]
    pub fn direction(self) -> V3 {
        let mut v = [0.0; 3];
        v[self.index()] = 1.0;
        v
    }
}

/// One of the six handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub enum Handle {
    /// The arrow that moves along an axis.
    Move(Axis),
    /// The arc that turns about an axis.
    Turn(Axis),
}

impl Handle {
    /// All six.
    pub const ALL: [Self; 6] = [
        Self::Move(Axis::X),
        Self::Move(Axis::Y),
        Self::Move(Axis::Z),
        Self::Turn(Axis::X),
        Self::Turn(Axis::Y),
        Self::Turn(Axis::Z),
    ];

    /// What it changes: `X` to `Z`, or `Rx` to `Rz`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Move(axis) => axis.label(),
            Self::Turn(axis) => ["Rx", "Ry", "Rz"][axis.index()],
        }
    }
}
