//! A small host of assembly editing: two copies of an imported board, an enclosure and a standoff.
//!
//! The viewer draws, picks, drags and aligns. What belongs to an application is here and small on
//! purpose: the [`Document`] with its undo history, and a property panel in [`Viewer`].

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod document;
mod markers;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod parts;
#[cfg(not(target_arch = "wasm32"))]
mod tour;
mod viewer;

pub use document::{Document, Part, Step};
#[cfg(not(target_arch = "wasm32"))]
pub use native::run;
pub use parts::{BOARD_1, BOARD_2, ENCLOSURE, STANDOFF, SceneError, scene, standoff_features};
pub use viewer::Viewer;

/// Starts the example on its web page.
#[cfg(target_arch = "wasm32")]
pub fn start() {
    viewer_shell::start("board", |_| Viewer::new());
}
