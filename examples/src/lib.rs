//! A small original design to try the viewer crates on: a four-layer sensor node with a
//! microcontroller, a regulator, an I²C memory and two LEDs, as a board and as a schematic.
//!
//! [`design`] builds it in memory, so it needs no file reader. The `pictures` program of this
//! package draws the pictures of the README from it. The design is for looking at, it was
//! never built.

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod board;
mod pour;
mod routes;
mod sheet;
mod stack;

pub use board::board;
pub use sheet::schematic;
pub use stack::hdi_board;

use ecad_model::{Design, SourceInfo};

/// The demo design: one board and one schematic sheet with the same parts and nets.
///
/// ```
/// let design = pcb_viewer_examples::design();
/// let project = ecad_project::Project::analyze(&design, None);
/// assert!(project.checks.is_empty(), "{:?}", project.checks);
/// ```
#[must_use]
pub fn design() -> Design {
    Design {
        source: SourceInfo {
            file_name: "sensor-node".into(),
            ..SourceInfo::default()
        },
        board: Some(board()),
        schematic: Some(schematic()),
        ..Design::default()
    }
}

/// Compiles and runs the examples of the README.
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
pub struct Readme;
