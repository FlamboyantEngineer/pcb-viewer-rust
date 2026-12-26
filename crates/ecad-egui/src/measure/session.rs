//! What a host sets for Measure mode and what it is told: settings, state and events.

use super::{MeasureError, Measurement, Quantity, Query, Subject};
use crate::assembly::LengthUnit;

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

/// What Measure mode measures. A host may change it at any time; picks that do not suit another
/// quantity are dropped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasureSettings {
    /// What is measured next.
    pub quantity: Quantity,
    /// What the pointer finds.
    pub filter: PickFilter,
    /// The unit of what is written on the screen. Values are always in millimetres and degrees.
    pub unit: LengthUnit,
}

impl Default for MeasureSettings {
    fn default() -> Self {
        Self {
            quantity: Quantity::Distance,
            filter: PickFilter::Auto,
            unit: LengthUnit::Mm,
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
    /// Why the last pick was refused, or why what is under the pointer cannot be picked.
    pub problem: Option<MeasureError>,
    /// What to do next, for a person.
    pub prompt: &'static str,
}
