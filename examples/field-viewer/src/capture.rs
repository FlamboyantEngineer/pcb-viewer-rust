//! Pictures of the window, one state after the other, without anyone at the screen.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ecad_egui::Uploads;
use eframe::egui::{self, ColorImage, Ui, ViewportCommand};

use crate::state::{Compare, State};
use crate::verify::{verify, verify_vectors};
use crate::viewer::Viewer;

/// Frames drawn after everything is in place: text and layers settle over the first few.
const FRAMES: u32 = 8;
/// How long one picture may take, for a window system that refuses the size or draws nothing.
const PATIENCE: Duration = Duration::from_secs(60);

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

/// The pictures saved, or what went wrong.
pub type Outcome = Result<Vec<PathBuf>, String>;

/// Runs the viewer through the shots, then closes the window.
pub struct Capture {
    viewer: Viewer,
    folder: PathBuf,
    shots: VecDeque<Shot>,
    saved: Vec<PathBuf>,
    /// Frames since the shot was in place, and when it was begun.
    frames: u32,
    begun: Option<Instant>,
    done: Sender<Outcome>,
    /// Whether pictures are compared with the probes, and the last one without a field, arrows and
    /// lines.
    verify: bool,
    /// What the last picture showed, and what the 3D view had uploaded for it.
    before: Option<(State, Uploads)>,
    plain: Option<Arc<ColorImage>>,
    /// The way of a picture from the graphics to the next frame.
    pictures: (Sender<Arc<ColorImage>>, Receiver<Arc<ColorImage>>),
}

impl Capture {
    /// A capture into `folder`, which has to exist. The outcome is sent as the window closes.
    pub fn new(
        viewer: Viewer,
        folder: PathBuf,
        shots: Vec<Shot>,
        verify: bool,
    ) -> (Self, Receiver<Outcome>) {
        let (done, outcome) = channel();
        let capture = Self {
            viewer,
            folder,
            shots: shots.into(),
            saved: Vec::new(),
            frames: 0,
            begun: None,
            done,
            verify,
            before: None,
            plain: None,
            pictures: channel(),
        };
        (capture, outcome)
    }

    fn finish(&mut self, ctx: &egui::Context, outcome: Outcome) {
        self.shots.clear();
        // Without a receiver nobody waits for the outcome.
        let _ = self.done.send(outcome);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Takes the picture that has arrived, if one has.
    fn take(&mut self) -> Result<(), String> {
        let Ok(image) = self.pictures.1.try_recv() else {
            return Ok(());
        };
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
            self.plain = Some(Arc::clone(&image));
        } else if self.verify {
            let compare = if vectors { verify_vectors } else { verify };
            let found = compare(
                &mut self.viewer,
                &image,
                shot.density,
                self.plain.as_deref(),
            );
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
                let found = compare(&mut self.viewer, &image, shot.density, plain);
                self.viewer.swap();
                if found.coloured == 0 || found.wrong > 0 {
                    return Err(format!("{}, B: {found:?} differ", shot.name));
                }
            }
        }
        let path = self.folder.join(&shot.name).with_extension("png");
        write(&path, &image).map_err(|e| format!("{}: {e}", path.display()))?;
        self.saved.push(path.clone());
        let recipe = path.with_extension("txt");
        let words = again(&shot.name, shot.size, shot.density, self.viewer.state());
        std::fs::write(&recipe, words).map_err(|e| format!("{}: {e}", recipe.display()))?;
        self.saved.push(recipe);
        self.begun = None;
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
    fn aim(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let Some(shot) = self.shots.front() else {
            return Ok(());
        };
        let begun = *self.begun.get_or_insert_with(|| {
            self.viewer.set_state(shot.state.clone());
            Instant::now()
        });
        if begun.elapsed() > PATIENCE {
            let [w, h] = shot.size;
            let got = ctx.content_rect().size();
            return Err(format!(
                "{}: no picture in time; the window is {got:?} points, not {w}x{h}",
                shot.name
            ));
        }
        let size = egui::Vec2::from(shot.size);
        let there = (ctx.content_rect().size() - size).abs().max_elem() <= 1.0
            && (ctx.pixels_per_point() - shot.density).abs() < 1e-3;
        if !there {
            ctx.set_pixels_per_point(shot.density);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            self.frames = 0;
            // Fitted cameras follow from the size the window has in the end.
            self.viewer.set_state(shot.state.clone());
        } else if self.viewer.settled() {
            self.frames += 1;
            if self.frames == FRAMES {
                let taken = self.pictures.0.clone();
                ctx.request_screenshot(move |image| {
                    // The capture is gone when the window was closed meanwhile.
                    let _ = taken.send(image);
                });
            }
        }
        Ok(())
    }
}

/// The arguments that take a picture again, with the cameras as they came out.
fn again(name: &str, [width, height]: [f32; 2], density: f32, state: &State) -> String {
    format!("--shot {name} --size {width}x{height} --density {density} {state}\n")
}

pub(crate) fn write(path: &Path, image: &ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    let [width, height] = image.resolution();
    let picture = ecad_raster::Image {
        width: width.try_into()?,
        height: height.try_into()?,
        rgba: image.as_raw().to_vec(),
    };
    std::fs::write(path, picture.to_png()?)?;
    Ok(())
}

impl eframe::App for Capture {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.viewer.show(ui);
        let ctx = ui.ctx().clone();
        let waiting = !self.shots.is_empty();
        let step = self.take().and_then(|()| self.aim(&ctx));
        match step {
            Err(error) => self.finish(&ctx, Err(error)),
            Ok(()) if waiting && self.shots.is_empty() => {
                let saved = std::mem::take(&mut self.saved);
                self.finish(&ctx, Ok(saved));
            }
            Ok(()) => ctx.request_repaint(),
        }
    }
}
