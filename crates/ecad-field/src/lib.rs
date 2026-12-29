//! Sampled fields on and around a board, without a renderer.
//!
//! A host brings numbers that something else computed. This crate says what they mean at a
//! point: whether there is a value, how it is interpolated and which colour it has. The viewers
//! of `ecad-egui` draw by the same rules, so what is read and what is seen agree.
//!
//! - [`sample`]: values with their validity.
//! - [`geometry`]: planes and placements in the scene, in millimetres.
//! - [`grid`]: values on a flat grid, registered to a place.
//! - [`scale`]: one colour scale for every view, its bounds and its ticks.
//! - [`palette`]: the colours of a scale.
//! - [`phasor`]: complex amplitudes to magnitudes, phases and the vector at a moment.
//! - [`cycle`]: numbers that swing, kept once for all moments of a cycle.
//! - [`arrows`]: vectors at points to arrows to draw.
//! - [`trace`]: lines that follow a vector field, and paths a host has.
//! - [`cells`]: values in nonuniform, oriented rectangular cells.
//! - [`volume`]: values in space, and their slices on a plane.
//! - [`contour`]: lines of equal value on a grid.
//! - [`cut`]: where a plane cuts a mesh, and the faces it leaves.
//! - [`mod@profile`]: values along a line.
//! - [`frame`]: which frame a field belongs to.
//! - [`playback`]: stepping through frames, and a bounded cache of them.
//! - [`compare`]: the difference of two fields that passed the checks for one.
//! - [`hotspot`]: the most extreme samples.
//! - [`gaps`]: samples without a value that lie together.
//!
//! With the feature `serde` samples, grids, planes, scales and results are written as JSON or the
//! like. What is read back passes the checks of the constructors.
//!
//! Nothing here computes a field quantity, converts a unit or reads a file.
//!
//! Specification: [fields](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/FIELDS.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod arrows;
pub mod cells;
mod chain;
pub mod compare;
pub mod contour;
pub mod cut;
pub mod cycle;
pub mod elements;
pub mod frame;
pub mod gaps;
pub mod geometry;
pub mod grid;
pub mod hotspot;
#[cfg(feature = "serde")]
mod json;
pub mod palette;
pub mod phasor;
pub mod playback;
pub mod profile;
pub mod sample;
pub mod scale;
pub mod trace;
pub mod volume;

pub use arrows::{Arrow, ArrowLength, ArrowStyle, Arrows, Basis, Surface};
pub use cells::{CellField, CellMesh, Cuboid};
pub use compare::{CompareError, Compatible, Coverage, FrameMatch, Registered, Stated};
pub use contour::{Contour, Contours, contours};
pub use cut::{CutLine, Level, cut_faces, cut_lines, join_lines};
pub use cycle::Cycle;
pub use frame::{FieldInfo, FrameId};
pub use gaps::{GapRegion, GapRegions, gap_regions};
pub use geometry::{Plane, Transform, V3};
pub use grid::{Grid2, Interpolation, Stretch};
pub use hotspot::{Extreme, Hotspot, hotspots};
pub use palette::Palette;
pub use phasor::{Component, Phasor, TimeSign};
pub use playback::{FrameCache, LoopMode, Playback, Ticket};
pub use profile::{ProfilePoint, Spacing, profile, profile_on, profile_with};
pub use sample::{Reading, Samples, Stamp, Validity, Value, blend};
pub use scale::{Coefficients, ColorScale, Ink, Mapping, Peak, Position, Stats, Tick, number};
pub use trace::{SnapshotKey, StreamLines, TraceJob, Tracing};
pub use volume::{Grid3, PlaneStack, Volume, VolumeHit, plane_box, slice};

/// Why field data was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldError {
    /// A list has another length than what it belongs to.
    Length {
        /// How many there should be.
        expected: usize,
        /// How many there are.
        got: usize,
    },
    /// An index points outside what it refers to.
    Index {
        /// The index.
        index: usize,
        /// How many there are.
        len: usize,
    },
    /// A size is 0, or so large that its product cannot be held.
    Size,
    /// A transform or an axis is not finite or has no direction or volume.
    Transform,
    /// The data was made for another revision of the geometry.
    Revision,
    /// A bound, step or limit that is not a usable number.
    Range,
    /// Something is not given for every moment of a cycle, or the moment has no phase.
    Phase,
}

impl FieldError {
    /// Refuses a list of another length than what it belongs to.
    ///
    /// # Errors
    /// [`Self::Length`] when the two differ.
    pub fn check_length(expected: usize, got: usize) -> Result<(), Self> {
        if expected == got {
            Ok(())
        } else {
            Err(Self::Length { expected, got })
        }
    }

    /// Refuses what is not a length, a rate or another number above 0.
    ///
    /// # Errors
    /// [`Self::Range`] for 0, a negative number and one that is not finite.
    pub fn check_above_zero(value: f64) -> Result<(), Self> {
        if value.is_finite() && value > 0.0 {
            Ok(())
        } else {
            Err(Self::Range)
        }
    }
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Length { expected, got } => write!(f, "expected {expected} entries, got {got}"),
            Self::Index { index, len } => write!(f, "index {index} is outside {len} entries"),
            Self::Size => write!(f, "a size is zero or too large"),
            Self::Transform => write!(f, "a transform or axis is not usable"),
            Self::Revision => write!(f, "the data belongs to another revision of the geometry"),
            Self::Range => write!(f, "a bound, step or limit is not usable"),
            Self::Phase => write!(f, "there is no cycle to take a moment of"),
        }
    }
}

impl std::error::Error for FieldError {}

#[cfg(test)]
mod tests {
    use super::FieldError;

    #[test]
    fn only_equal_lengths_and_numbers_above_zero_pass() {
        assert_eq!(FieldError::check_length(2, 2), Ok(()));
        let error = FieldError::Length {
            expected: 2,
            got: 3,
        };
        assert_eq!(FieldError::check_length(2, 3), Err(error));
        assert_eq!(FieldError::check_above_zero(f64::MIN_POSITIVE), Ok(()));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let refused = FieldError::check_above_zero(bad);
            assert_eq!(refused, Err(FieldError::Range), "{bad}");
        }
    }
}
