//! Pictures of the window, one state after the other, without anyone at the screen.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use ecad_egui::Uploads;
use eframe::egui::{self, ColorImage, Ui};
use viewer_shell::{Pictures, Script};

use crate::state::{Compare, State};
use crate::verify::{verify, verify_vectors};
use crate::viewer::Viewer;

/// Frames drawn after everything is in place: text and layers settle over the first few.
const FRAMES: u32 = 8;

/// One picture to take.
#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    /// File name without its extension.
    pub name: String,
    /// Size of the window, points.
    pub size: [f32; 2],
    /// Pixels for each point.
    pub density: f32,
    /// What it shows.
    pub state: State,
}

/// Runs the viewer through the shots, then closes the window.
pub struct Capture {
    viewer: Viewer,
    folder: PathBuf,
    shots: VecDeque<Shot>,
    saved: Vec<PathBuf>,
    /// Whether the viewer has the state of the shot, and the frames since the shot was in place.
    begun: bool,
    frames: u32,
    /// Whether pictures are compared with the probes, and the last one without a field, arrows and
    /// lines.
    verify: bool,
    /// What the last picture showed, and what the 3D view had uploaded for it.
    before: Option<(State, Uploads)>,
    plain: Option<Arc<ColorImage>>,
    pictures: Pictures,
}

impl Capture {
    /// A capture into `folder`, which has to exist.
    pub fn new(viewer: Viewer, folder: PathBuf, shots: Vec<Shot>, verify: bool) -> Self {
        Self {
            viewer,
            folder,
            shots: shots.into(),
            saved: Vec::new(),
            begun: false,
            frames: 0,
            verify,
            before: None,
            plain: None,
            pictures: Pictures::default(),
        }
    }

    /// Checks and saves the picture that has arrived.
    fn keep(&mut self, image: &Arc<ColorImage>) -> Result<(), String> {
        let Some(shot) = self.shots.pop_front() else {
            return Ok(());
        };
        let uploads = self.viewer.scene.uploads();
        if self.verify {
            self.check_uploads(&shot, uploads)?;
        }
        self.before = Some((shot.state.clone(), uploads));
        let vectors = (shot.state.arrows, shot.state.lines) != (None, None);
        if self.verify && shot.state.field.is_none() && !vectors {
            self.plain = Some(Arc::clone(image));
        } else if self.verify {
            let compare = if vectors { verify_vectors } else { verify };
            let found = compare(&mut self.viewer, image, shot.density, self.plain.as_deref());
            #[expect(
                clippy::print_stderr,
                reason = "the command line shows how each picture compares"
            )]
            {
                eprintln!("{}: {found:?}", shot.name);
            }
            if found.coloured == 0 || found.wrong > 0 {
                return Err(format!("{}: the picture and the probes differ", shot.name));
            }
            if shot.state.compare == Compare::Pair {
                self.viewer.swap();
                let plain = self.plain.as_deref();
                let found = compare(&mut self.viewer, image, shot.density, plain);
                self.viewer.swap();
                if found.coloured == 0 || found.wrong > 0 {
                    return Err(format!("{}, B: {found:?} differ", shot.name));
                }
            }
        }
        let path = viewer_shell::save(&self.folder, &shot.name, image)?;
        self.saved.push(path.clone());
        let recipe = path.with_extension("txt");
        let words = again(&shot.name, shot.size, shot.density, self.viewer.state());
        std::fs::write(&recipe, words).map_err(|e| format!("{}: {e}", recipe.display()))?;
        self.saved.push(recipe);
        self.begun = false;
        self.frames = 0;
        Ok(())
    }

    /// Another frame of the same view may upload its values and no geometry.
    fn check_uploads(&self, shot: &Shot, now: Uploads) -> Result<(), String> {
        let Some((state, before)) = &self.before else {
            return Ok(());
        };
        let geometry = now.geometry - before.geometry;
        let values = now.values - before.values;
        let frame = State {
            frame: shot.state.frame,
            ..state.clone()
        };
        if frame != shot.state {
            return Ok(());
        }
        #[expect(
            clippy::print_stderr,
            reason = "the command line shows what a frame costs"
        )]
        {
            eprintln!("{}: {values} bytes of values uploaded", shot.name);
        }
        if geometry > 0 {
            return Err(format!("{}: {geometry} bytes of geometry too", shot.name));
        }
        Ok(())
    }

    /// Puts the window and the viewer in place for the next picture and asks for it.
    fn aim(&mut self, ctx: &egui::Context) {
        let Some(shot) = self.shots.front() else {
            return;
        };
        let is_sized = self.pictures.sized(ctx, shot.size, shot.density);
        if !is_sized || !self.begun {
            // Fitted cameras follow from the size the window has in the end.
            self.viewer.set_state(shot.state.clone());
            self.begun = true;
            self.frames = 0;
        } else if self.viewer.settled() {
            self.frames += 1;
            if self.frames == FRAMES {
                self.pictures.request(ctx);
            }
        }
    }
}

/// The arguments that take a picture again, with the cameras as they came out.
fn again(name: &str, [width, height]: [f32; 2], density: f32, state: &State) -> String {
    format!("--shot {name} --size {width}x{height} --density {density} {state}\n")
}

impl Script for Capture {
    fn step(&mut self, ui: &mut Ui, _: &mut eframe::Frame) -> Result<Option<String>, String> {
        self.viewer.show(ui);
        let name = self.shots.front().map(|shot| shot.name.clone());
        let taken = self.pictures.take();
        if let Some(image) = taken.map_err(|e| format!("{}: {e}", name.unwrap_or_default()))? {
            self.keep(&image)?;
        }
        self.aim(ui.ctx());
        let is_done = self.shots.is_empty();
        Ok(is_done.then(|| viewer_shell::lines(&self.saved)))
    }
}
