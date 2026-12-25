//! A small host of the viewers: an imported board in 3D and 2D side by side, a metal lid to look
//! under and to cut open, and analytic fields to draw on them and in between.
//!
//! The fields are formulas in [`fields`]. They are test data with a known answer, never the
//! result of a simulation, and the window says so.
//!
//! Beside the board there are small scenes, each a [`Case`]: a coil, a trace, capacitors and each of
//! Maxwell's equations, computed from the laws themselves.
//!
//! Everything the window shows is a [`State`]. It is set from the command line, from the query
//! of the web page and by the controls, so a picture can be made again from its text.

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

#[cfg(not(target_arch = "wasm32"))]
mod bench;
mod board;
#[cfg(not(target_arch = "wasm32"))]
mod capture;
#[cfg(not(target_arch = "wasm32"))]
mod cases;
mod diagnostics;
pub mod fields;
mod heatmap;
mod lid;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod physics;
mod planes;
mod review;
mod state;
mod vectors;
#[cfg(not(target_arch = "wasm32"))]
mod verify;
mod viewer;

pub use board::{BoardError, BoardScene, LAYERS, LayerInfo};
pub use diagnostics::{Along, Checks, Marked};
pub use lid::{Lid, lid};
#[cfg(not(target_arch = "wasm32"))]
pub use native::run;
pub use physics::{Case, Text};
pub use state::{Compare, Covered, Cuts, Orbit, Panes, Parts, Sampled, Source, State, StateError};
pub use vectors::{Copper, Length, Seeds, VectorField};
pub use viewer::Viewer;

/// Starts the example on its web page in the state that its words give, such as
/// `?lid=on&field=bump`.
#[cfg(target_arch = "wasm32")]
pub fn start() {
    viewer_shell::start("board", |words| {
        let mut state = State::default();
        for word in words {
            state.set(word).map_err(|e| e.to_string())?;
        }
        Viewer::new(state).map_err(|e| e.to_string())
    });
}
