//! The native window and its command line.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui::{self, Ui, ViewportCommand};
use pcb_scene3d::contact::Class;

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
pub fn run(mut args: impl Iterator<Item = String>) -> Result<String, String> {
    let folder = match (args.next().as_deref(), args.next()) {
        (None, _) => None,
        (Some("--capture"), Some(folder)) => Some(PathBuf::from(folder)),
        _ => return Err(USAGE.to_owned()),
    };
    let viewer = Viewer::new().map_err(|e| e.to_string())?;
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Contacts, gaps and overlaps")
            .with_inner_size([1280.0, 760.0]),
        depth_buffer: 24,
        renderer: eframe::Renderer::Glow,
        ..eframe::NativeOptions::default()
    };
    let (told, outcome) = channel();
    let app: Box<dyn eframe::App> = match folder {
        None => Box::new(viewer),
        Some(folder) => {
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            Box::new(Capture {
                viewer,
                folder,
                shot: 0,
                frames: 0,
                pictures: channel(),
                told,
            })
        }
    };
    eframe::run_native("contact-viewer", native, Box::new(|_| Ok(app)))
        .map_err(|e| e.to_string())?;
    // Nothing is told when a window was closed by hand.
    outcome.try_recv().unwrap_or(Ok(String::new()))
}

/// Goes through the pictures, then closes the window.
struct Capture {
    viewer: Viewer,
    folder: PathBuf,
    shot: usize,
    frames: u32,
    pictures: (
        Sender<std::sync::Arc<egui::ColorImage>>,
        Receiver<std::sync::Arc<egui::ColorImage>>,
    ),
    told: Sender<Result<String, String>>,
}

impl Capture {
    fn write(
        &self,
        name: &str,
        image: &egui::ColorImage,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let [width, height] = image.resolution();
        let picture = ecad_raster::Image {
            width: width.try_into()?,
            height: height.try_into()?,
            rgba: image.as_raw().to_vec(),
        };
        std::fs::write(
            self.folder.join(name).with_extension("png"),
            picture.to_png()?,
        )?;
        Ok(())
    }

    fn step(&mut self, ctx: &egui::Context) -> Result<bool, String> {
        let Some((name, pair)) = SHOTS.get(self.shot) else {
            return Ok(true);
        };
        if let Ok(image) = self.pictures.1.try_recv() {
            self.write(name, &image)
                .map_err(|e| format!("{name}: {e}"))?;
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
            let taken = self.pictures.0.clone();
            ctx.request_screenshot(move |image| {
                // The window may have been closed meanwhile.
                let _ = taken.send(image);
            });
        }
        Ok(false)
    }
}

impl eframe::App for Capture {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.viewer.show(ui);
        let ctx = ui.ctx().clone();
        let end = match self.step(&ctx) {
            Ok(false) => return ctx.request_repaint(),
            Ok(true) => Ok(format!("{} pictures saved\n", SHOTS.len())),
            Err(error) => Err(error),
        };
        // Without a receiver nobody waits for the outcome.
        let _ = self.told.send(end);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}
