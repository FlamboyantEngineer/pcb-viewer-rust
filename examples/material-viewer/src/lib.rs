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

pub use app::{App, SHOTS};
pub use assembly::Assembly;
pub use map::{BOARD_ON_BOSSES, LID_ON_GASKET, PAD_ON_CHIP, material_map};
#[cfg(not(target_arch = "wasm32"))]
pub use native::run;

/// Starts the example on its web page in the state of its words, `?show=isolated`.
#[cfg(target_arch = "wasm32")]
pub fn start() {
    viewer_shell::start("board", |words| {
        let mut app = app::App::new().map_err(|e| e.to_string())?;
        let mut names = words.iter().filter_map(|w| w.strip_prefix("show="));
        if let Some(name) = names.next_back()
            && !app.show_state(name).map_err(|e| e.to_string())?
        {
            return Err(format!("there is no state {name}"));
        }
        Ok(app)
    });
}
