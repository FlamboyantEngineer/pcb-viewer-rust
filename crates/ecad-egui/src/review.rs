//! Looking at fields over frames and beside each other, and coming back to a view.
//!
//! - [`FrameSequence`] plays the frames of a field, loads them around the current one and never shows
//!   the values of one frame under the name of another. [`frame_controls`] are the buttons for it.
//! - [`CameraLink`] keeps two 3D views at the same camera, and [`same_place`] reads in one what was
//!   pointed at in the other.
//! - [`Difference`] is one field less another, once the host says that they can be compared.
//! - [`ReviewState`] is what a view shows, as a value and as text, without any samples.
//!
//! One scale for all frames, or for both sides of a comparison, comes from their statistics
//! together:
//!
//! ```
//! use ecad_field::{ColorScale, Mapping, Samples, Stats};
//!
//! let frames = [vec![0.0, 2.0], vec![-3.0, 1.0]].map(|v: Vec<f32>| Samples::new(v));
//! let all = frames.iter().map(|s| Stats::of(s.iter())).reduce(Stats::union);
//! let scale = ColorScale::automatic(Mapping::Symmetric, &all.unwrap_or_default())?;
//! assert_eq!(scale.map(|s| s.range()), Some((-3.0, 3.0)));
//! # Ok::<(), ecad_field::FieldError>(())
//! ```

mod difference;
mod frames;
mod pair;
mod state;
mod text;

pub use difference::{Compared, Difference, DifferenceError};
pub use frames::{FrameRequest, FrameSequence, FrameState, Prefetch, frame_controls};
pub use pair::{CameraLink, same_place};
pub use state::{
    NotRestored, ReviewState, SavedClip, SavedLayer, SavedPin, SavedPlane, SavedVectors, Seeds,
};
