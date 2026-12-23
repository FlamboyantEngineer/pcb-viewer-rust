//! Sampled fields on and around a board, without a renderer.
//!
//! A host brings numbers that something else computed. This crate says what they mean at a
//! point: whether there is a value, how it is interpolated and which colour it has. The viewers
//! of `ecad-egui` draw by the same rules, so what is read and what is seen agree.
//!
//! - [`sample`]: values with their validity.
//! - [`geometry`]: planes and placements in the scene, in millimetres.
//! - [`grid`]: values on a flat grid, registered to a place.
//! - [`frame`]: which frame a field belongs to.
//! - [`playback`]: stepping through frames, and a bounded cache of them.
//! - [`compare`]: the difference of two fields that passed the checks for one.
//! - [`hotspot`]: the most extreme samples.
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

pub mod compare;
pub mod frame;
pub mod geometry;
pub mod grid;
pub mod hotspot;
pub mod playback;
pub mod sample;

pub use compare::{CompareError, Compatible, Coverage, FrameMatch, Stated};
pub use frame::{FieldInfo, FrameId};
pub use geometry::{Plane, Transform, V3};
pub use grid::{Grid2, GridHit, Interpolation};
pub use hotspot::{Extreme, Hotspot, grid_hotspots, hotspots};
pub use playback::{FrameCache, LoopMode, Playback, Ticket};
pub use sample::{Reading, Samples, Validity, Value, blend};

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
    /// A bound, step or limit that is not a usable number.
    Range,
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Length { expected, got } => write!(f, "expected {expected} entries, got {got}"),
            Self::Index { index, len } => write!(f, "index {index} is outside {len} entries"),
            Self::Size => write!(f, "a size is zero or too large"),
            Self::Transform => write!(f, "a transform or axis is not usable"),
            Self::Range => write!(f, "a bound, step or limit is not usable"),
        }
    }
}

impl std::error::Error for FieldError {}
