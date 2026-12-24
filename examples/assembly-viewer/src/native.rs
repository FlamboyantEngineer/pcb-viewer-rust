//! The native window and its command line.

use std::path::PathBuf;

use eframe::egui;

use crate::tour::{DENSITY, Tour};
use crate::viewer::Viewer;

const USAGE: &str = "\
assembly-viewer
    opens a window
assembly-viewer --tour DIR
    works through the example with a pointer of its own, checks every step in numbers, saves
    pictures of the steps in DIR and closes the window";

/// Opens the window the command line asks for, and returns when it is closed. Gives what is to be
/// printed.
///
/// # Errors
/// A message for the terminal, when the command line, the graphics or a step of the tour fails.
pub fn run(mut args: impl Iterator<Item = String>) -> Result<String, String> {
    let folder = match (args.next().as_deref(), args.next(), args.next()) {
        (None, ..) => None,
        (Some("--tour"), Some(folder), None) => Some(PathBuf::from(folder)),
        _ => return Err(USAGE.to_owned()),
    };
    // The window counts in pixels until the tour sets its density.
    let scale = if folder.is_some() { DENSITY } else { 1.0 };
    let viewer = Viewer::new().map_err(|e| e.to_string())?;
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Assembly of boards and parts")
            .with_inner_size([1120.0 * scale, 720.0 * scale]),
        depth_buffer: 24,
        renderer: eframe::Renderer::Glow,
        ..eframe::NativeOptions::default()
    };
    let Some(folder) = folder else {
        eframe::run_native(
            "assembly-viewer",
            native,
            Box::new(|_| Ok(Box::new(viewer))),
        )
        .map_err(|e| e.to_string())?;
        return Ok(String::new());
    };
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let (tour, outcome) = Tour::new(viewer, folder);
    eframe::run_native("assembly-viewer", native, Box::new(|_| Ok(Box::new(tour))))
        .map_err(|e| e.to_string())?;
    outcome
        .try_recv()
        .map_err(|_| "the window closed before the end of the tour".to_owned())?
}

#[cfg(test)]
mod tests {
    #[test]
    fn wrong_command_lines_are_refused() {
        for line in ["--tour", "--tour a b", "--unknown", "a"] {
            let words = line.split_whitespace().map(str::to_owned);
            assert!(super::run(words).is_err(), "{line}");
        }
    }
}
