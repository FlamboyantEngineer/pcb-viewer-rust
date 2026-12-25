//! A small host of Measure mode: bodies whose dimensions are known, a panel to choose what is
//! measured, and the same measurements by calls without a window ([`check`]).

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
mod capture;
mod known;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod parts;
mod viewer;

pub use known::{Known, check, known};
#[cfg(not(target_arch = "wasm32"))]
pub use native::run;
pub use parts::{BALL, BLOCKS, NUT, PLATE, TIPPED, bench, name};
pub use viewer::Viewer;

/// Starts the example on its web page.
#[cfg(target_arch = "wasm32")]
pub fn start() {
    viewer_shell::start("bench", |_| Viewer::new());
}
