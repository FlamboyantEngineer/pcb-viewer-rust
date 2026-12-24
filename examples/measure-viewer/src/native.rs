//! The native window and its command line.

use eframe::egui;

use crate::capture::Capture;
use crate::known::check;
use crate::viewer::Viewer;

const USAGE: &str = "\
measure-viewer
    opens a window
measure-viewer --check
    measures without a window and compares with the dimensions the parts were made with
measure-viewer --capture DIR
    works the window with its own pointer and saves a picture of each step in DIR";

/// Does what the command line asks for, and gives what is to be printed.
///
/// # Errors
/// A message for the terminal.
pub fn run(args: impl Iterator<Item = String>) -> Result<String, String> {
    let args: Vec<String> = args.collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Measuring bodies of known dimensions")
            .with_inner_size([1240.0, 760.0]),
        depth_buffer: 24,
        renderer: eframe::Renderer::Glow,
        ..eframe::NativeOptions::default()
    };
    match words[..] {
        [] => {
            let viewer = Viewer::new()?;
            eframe::run_native("measure-viewer", native, Box::new(|_| Ok(Box::new(viewer))))
                .map_err(|e| e.to_string())?;
            Ok(String::new())
        }
        ["--check"] => check(),
        ["--capture", folder] => {
            std::fs::create_dir_all(folder).map_err(|e| format!("{folder}: {e}"))?;
            let (capture, outcome) = Capture::new(Viewer::new()?, folder.into());
            eframe::run_native(
                "measure-viewer",
                native,
                Box::new(|_| Ok(Box::new(capture))),
            )
            .map_err(|e| e.to_string())?;
            let closed = |_| "the window closed before every picture was taken".to_owned();
            outcome.try_recv().map_err(closed)?
        }
        _ => Err(USAGE.to_owned()),
    }
}
