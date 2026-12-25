//! The native window and its command line.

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
pub fn run(args: impl Iterator<Item = String>) -> viewer_shell::Outcome {
    let args: Vec<String> = args.collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let native = viewer_shell::options("Measuring bodies of known dimensions", [1240.0, 760.0]);
    match words[..] {
        [] => {
            viewer_shell::open("measure-viewer", native, Viewer::new()?)?;
            Ok(String::new())
        }
        ["--check"] => check(),
        ["--capture", folder] => {
            let capture = Capture::new(Viewer::new()?, viewer_shell::folder(folder)?);
            viewer_shell::run("measure-viewer", native, capture)
        }
        _ => Err(USAGE.to_owned()),
    }
}
