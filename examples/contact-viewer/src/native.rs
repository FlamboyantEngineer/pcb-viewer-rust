//! The native window and its command line.

use std::path::PathBuf;

use eframe::egui::{self, Ui};
use pcb_scene3d::contact::Class;
use viewer_shell::{Outcome, Pictures, Script};

use crate::viewer::Viewer;

const USAGE: &str = "\
contact-viewer                 opens a window
contact-viewer --capture DIR   saves pictures of the main cases into a folder and closes";

/// Frames drawn before a picture: the check, the fit of the camera, the focus and the list
/// that scrolls to the picked row take a few.
const FRAMES: u32 = 40;

/// One picture: its name and what is picked for it.
type Shot = (&'static str, Option<(&'static str, &'static str)>);

const SHOTS: [Shot; 7] = [
    ("overview", None),
    ("contact-area", Some(("Board", "Standoff"))),
    ("contact-line", Some(("Board", "Rod"))),
    ("contact-point", Some(("Lid", "Spring"))),
    ("small-gap", Some(("Lid", "Heat spreader"))),
    ("overlap", Some(("Tray", "Connector"))),
    ("in-a-void", Some(("Can", "Element in the can"))),
];

/// Runs the command line, and returns what is to be printed when it is done.
///
/// # Errors
/// A message for the terminal, when the command line, the graphics or a picture fails.
pub fn run(mut args: impl Iterator<Item = String>) -> Outcome {
    let folder = match (args.next().as_deref(), args.next()) {
        (None, _) => None,
        (Some("--capture"), Some(folder)) => Some(PathBuf::from(folder)),
        _ => return Err(USAGE.to_owned()),
    };
    let viewer = Viewer::new().map_err(|e| e.to_string())?;
    let native = viewer_shell::options("Contacts, gaps and overlaps", [1280.0, 760.0]);
    let Some(folder) = folder else {
        viewer_shell::open("contact-viewer", native, viewer)?;
        return Ok(String::new());
    };
    let capture = Capture {
        viewer,
        folder: viewer_shell::folder(folder)?,
        shot: 0,
        frames: 0,
        pictures: Pictures::default(),
    };
    viewer_shell::run("contact-viewer", native, capture)
}

/// Goes through the pictures, then closes the window.
struct Capture {
    viewer: Viewer,
    folder: PathBuf,
    shot: usize,
    frames: u32,
    pictures: Pictures,
}

impl Capture {
    /// Goes on by a frame. Tells whether every picture is there.
    fn advance(&mut self, ctx: &egui::Context) -> Result<bool, String> {
        let Some((name, pair)) = SHOTS.get(self.shot) else {
            return Ok(true);
        };
        if let Some(image) = self.pictures.take()? {
            viewer_shell::save(&self.folder, name, &image)?;
            (self.shot, self.frames) = (self.shot + 1, 0);
            return Ok(false);
        }
        self.frames += 1;
        if self.frames == 2 {
            if let Some((a, b)) = pair {
                self.viewer.pick(a, b);
                self.viewer.focus = true;
            }
            let classes = &mut self.viewer.panel.filter.classes;
            if *name == "in-a-void" && !classes.contains(&Class::Separated) {
                classes.push(Class::Separated);
            }
        }
        if self.frames == FRAMES {
            self.pictures.request(ctx);
        }
        Ok(false)
    }
}

impl Script for Capture {
    fn step(&mut self, ui: &mut Ui, _: &mut eframe::Frame) -> Result<Option<String>, String> {
        self.viewer.show(ui);
        let is_done = self.advance(ui.ctx())?;
        Ok(is_done.then(|| format!("{} pictures saved\n", SHOTS.len())))
    }
}
