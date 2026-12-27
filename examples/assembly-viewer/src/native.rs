//! The native window and its command line.

use std::path::PathBuf;

use crate::tour::{DENSITY, Tour};
use crate::viewer::Viewer;

const USAGE: &str = "\
assembly-viewer
    opens a window
assembly-viewer --markers
    opens the marker lab
assembly-viewer --markers DIR
    checks placement in both themes and sizes, saves pictures in DIR and closes
assembly-viewer --tour DIR
    works through the example with a pointer of its own, checks every step in numbers, saves
    pictures of the steps in DIR and closes the window";

/// Opens the window the command line asks for, and returns when it is closed. Gives what is to be
/// printed.
///
/// # Errors
/// A message for the terminal, when the command line, the graphics or a step of the tour fails.
pub fn run(mut args: impl Iterator<Item = String>) -> viewer_shell::Outcome {
    let option = args.next();
    let markers = option.as_deref() == Some("--markers");
    let folder = match (option.as_deref(), args.next(), args.next()) {
        (None, ..) | (Some("--markers"), None, None) => None,
        (Some("--tour" | "--markers"), Some(folder), None) => Some(PathBuf::from(folder)),
        _ => return Err(USAGE.to_owned()),
    };
    // The window counts in pixels until the tour sets its density.
    let scale = if !markers && folder.is_some() {
        DENSITY
    } else {
        1.0
    };
    let mut viewer = Viewer::new().map_err(|e| e.to_string())?;
    let native = viewer_shell::options(
        "Assembly of boards and parts",
        [1120.0, 720.0].map(|v| v * scale),
    );
    let Some(folder) = folder else {
        if markers {
            viewer.markers = Some(crate::markers::Lab::default());
        }
        viewer_shell::open("assembly-viewer", native, viewer)?;
        return Ok(String::new());
    };
    let tour = Tour::new(viewer, viewer_shell::folder(folder)?, markers);
    viewer_shell::run("assembly-viewer", native, tour)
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
