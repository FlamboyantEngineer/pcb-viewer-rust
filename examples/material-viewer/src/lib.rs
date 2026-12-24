//! A small host that shows materials and interfaces in the 3D view: two copies of a board, one in a
//! housing. [`material_map`] is what an application has to make, [`App`] what it does with the
//! events.

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod app;
mod assembly;
mod map;
#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(target_arch = "wasm32")]
mod web;

pub use app::{App, SHOTS};
pub use assembly::Assembly;
pub use map::{BOARD_ON_BOSSES, LID_ON_GASKET, PAD_ON_CHIP, material_map};
#[cfg(not(target_arch = "wasm32"))]
pub use native::run;
#[cfg(target_arch = "wasm32")]
pub use web::start;
