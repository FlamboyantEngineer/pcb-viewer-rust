//! What a host sets for Measure mode and what it is told: settings, state and events.

use super::{MeasureError, Measurement, Quantity, Query, Subject};

/// What the pointer finds in Measure mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[non_exhaustive]
pub enum PickFilter {
    /// What suits the quantity: points for distances, faces for areas, corners, edges and faces for
    /// clearances, edges and faces else.
    #[default]
    Auto,
    /// Ends and middles of straight edges, middles of round ones, and places on a surface.
    Points,
    /// Edges.
    Edges,
    /// Faces.
    Faces,
    /// The endless line along a straight edge, or through the middle of a round edge or wall.
    Axes,
    /// Whole bodies: a component, a board or a part.
    Bodies,
}

impl PickFilter {
    /// Each of them.
    pub const ALL: [Self; 6] = [
        Self::Auto,
        Self::Points,
        Self::Edges,
        Self::Faces,
        Self::Axes,
        Self::Bodies,
    ];

    /// Its name in English.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Points => "Points",
            Self::Edges => "Edges",
            Self::Faces => "Faces",
            Self::Axes => "Axes",
            Self::Bodies => "Bodies",
        }
    }
}

/// What Measure mode measures. A host may change it at any time; picks that do not suit another
/// quantity are dropped.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct MeasureSettings {
    /// What is measured next.
    pub quantity: Quantity,
    /// What the pointer finds.
    pub filter: PickFilter,
}

impl Default for MeasureSettings {
    fn default() -> Self {
        Self {
            quantity: Quantity::Distance,
            filter: PickFilter::Auto,
        }
    }
}

/// What happened in Measure mode.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MeasureEvent {
    /// A click picked this. Picks a host makes itself are not told back to it.
    Picked(Subject),
    /// A click on a face that was picked for an area took it out again.
    Dropped(Subject),
    /// A click or a scene that changed left something out. Earlier picks that still hold stay.
    Refused(MeasureError),
    /// Enough was picked and the value is known. The dimension stays on the picture and the next picks
    /// begin another one. A value that takes long comes some frames after the last pick; until then
    /// the dimension is [`MeasureError::Pending`].
    Measured {
        /// [`Annotation::id`].
        id: u64,
        /// The value.
        measurement: Measurement,
    },
    /// The picks were dropped, by Escape or by the end of the mode.
    Cancelled,
    /// Measure mode was turned off, by the host or because another tool was turned on. It follows the
    /// `Cancelled` of picks that were there.
    Ended,
}

/// A dimension on the picture. It follows the instances it measures.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
#[non_exhaustive]
pub struct Annotation {
    /// Names it in this view.
    pub id: u64,
    /// What it measures. A host that keeps dimensions saves this.
    pub query: Query,
    /// The value in the scene as it is now, or why there is none any more. It is
    /// [`MeasureError::Pending`] while something large that moved is measured again.
    pub result: Result<Measurement, MeasureError>,
    /// The last value while the one of now is pending. It is not that of the scene as it is.
    pub earlier: Option<Measurement>,
}

/// The measurement under way.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MeasureState {
    /// What was picked, in order.
    pub picks: Vec<Subject>,
    /// What a click at the pointer would pick.
    pub hovered: Option<Subject>,
    /// The value with what is under the pointer, or of the faces picked so far.
    pub preview: Option<Measurement>,
    /// Whether that value takes longer than a frame and is still being worked out.
    pub is_pending: bool,
    /// The radius of what was picked last, if that is a round edge or wall, its middle, its axis or a point
    /// on it. It needs no other pick, whatever the quantity is.
    pub radius: Option<Measurement>,
    /// Why the last pick was refused, or why what is under the pointer cannot be picked.
    pub problem: Option<MeasureError>,
    /// What to do next.
    pub prompt: MeasurePrompt,
}

/// What Measure mode waits for, in the terms of the quantity and the filter that are set. A host with
/// another language has its own text for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MeasurePrompt {
    /// The first point of a distance.
    FirstPoint,
    /// Its second point.
    SecondPoint,
    /// The begin of a distance along an axis.
    Begin,
    /// Its end.
    End,
    /// What a clearance is measured from.
    Clearance,
    /// What it is measured to.
    ClearanceTo,
    /// One side of an angle.
    Angle,
    /// Its other side.
    AngleTo,
    /// What has a radius.
    Round,
    /// The same, while only edges are found.
    RoundEdge,
    /// The same, while only faces are found.
    RoundWall,
    /// Another face for an area, or its end.
    MoreFaces,
    /// A point, while only those are found.
    Point,
    /// A point after another pick.
    NextPoint,
    /// An edge, while only those are found.
    Edge,
    /// An edge after another pick.
    NextEdge,
    /// A face, for an area or while only those are found.
    Face,
    /// A face after another pick.
    NextFace,
    /// What has an axis, while only those are found.
    Axis,
    /// What has an axis after another pick.
    NextAxis,
    /// A whole body, while only those are found.
    Part,
    /// A whole body after another pick.
    NextPart,
}

impl std::fmt::Display for MeasurePrompt {
    /// What to do next, for a person who reads English.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::FirstPoint => "Pick the first point",
            Self::SecondPoint => "Pick the second point",
            Self::Begin => "Pick where the distance begins",
            Self::End => "Pick where the distance ends",
            Self::Clearance => "Pick a corner, an edge or a face",
            Self::ClearanceTo => "Pick what to measure to",
            Self::Angle => "Pick a straight edge, a flat face or an axis",
            Self::AngleTo => "Pick the other side of the angle",
            Self::Round => "Pick a round edge or wall",
            Self::RoundEdge => "Pick a round edge",
            Self::RoundWall => "Pick a round wall",
            Self::MoreFaces => "Pick more faces, or press Enter to finish",
            Self::Point => "Pick a point",
            Self::NextPoint => "Now pick a point",
            Self::Edge => "Pick an edge",
            Self::NextEdge => "Now pick an edge",
            Self::Face => "Pick a face",
            Self::NextFace => "Now pick a face",
            Self::Axis => "Pick a straight edge, or a round edge or wall",
            Self::NextAxis => "Now pick a straight edge, or a round edge or wall",
            Self::Part => "Pick a part",
            Self::NextPart => "Now pick a part",
        })
    }
}
