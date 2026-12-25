//! An assembly whose contacts, gaps and overlaps are known, checked and shown with
//! [`pcb_scene3d::contact`] and [`ecad_egui::contact`].

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod model;
#[cfg(not(target_arch = "wasm32"))]
mod native;
mod viewer;

pub use model::{Part, parts};
#[cfg(not(target_arch = "wasm32"))]
pub use native::run;
pub use viewer::Viewer;

/// Starts the example on its web page.
#[cfg(target_arch = "wasm32")]
pub fn start() {
    viewer_shell::start("assembly", |_| Viewer::new());
}
