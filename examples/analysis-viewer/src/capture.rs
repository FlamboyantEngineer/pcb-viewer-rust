//! Saves a picture of each view.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use ecad_egui::OrbitCamera;
use eframe::egui::{self, ColorImage, Ui, ViewportCommand};
use pcb_scene3d::analysis::{AnalysisView, Role, SolidId};

use crate::window::{Shown, State, Window};

/// Size of the window, points.
pub const SIZE: [f32; 2] = [1280.0, 800.0];
/// Pixels for each point.
const DENSITY: f32 = 2.0;
/// Frames for the window, the text and the camera to settle.
const FRAMES: u32 = 12;
/// Frames after which the window system is taken to refuse the size.
const PATIENCE: u32 = 600;

struct Shot {
    name: &'static str,
    state: State,
    /// Looks at this solid from nearby.
    near: Option<SolidId>,
}

struct Capture {
    window: Window,
    folder: PathBuf,
    shots: Vec<Shot>,
    at: usize,
    /// Frames since the window had its size, and since the picture was begun.
    frames: u32,
    waited: u32,
    saved: Vec<PathBuf>,
    done: Sender<Result<String, String>>,
    /// The way of a picture from the graphics to the next frame.
    pictures: (Sender<Arc<ColorImage>>, Receiver<Arc<ColorImage>>),
}

fn shots(window: &Window) -> Vec<Shot> {
    let first = |role: fn(Role) -> bool| {
        let mut solids = window.analysis().solids.iter();
        solids.find(|s| role(s.role)).map(|s| s.id)
    };
    let shot = |name, shown| Shot {
        name,
        state: State {
            shown,
            has_dielectric: true,
            is_placed_twice: false,
            selected: None,
        },
        near: None,
    };
    let roles = Shown::Solids(AnalysisView::Roles);
    let mut shots = vec![
        shot("picture", Shown::Picture),
        shot("roles", roles),
        shot("conductors", Shown::Solids(AnalysisView::Conductors)),
        shot("quality", Shown::Solids(AnalysisView::Quality)),
    ];
    let castellation = first(|role| {
        matches!(
            role,
            Role::HoleWall {
                is_castellated: true
            }
        )
    });
    let bare = |name, near: Option<SolidId>, selected, is_placed_twice| Shot {
        name,
        state: State {
            shown: roles,
            has_dielectric: false,
            is_placed_twice,
            selected,
        },
        near,
    };
    for (name, near) in [
        ("castellation", castellation),
        ("cap", first(|role| role == Role::Cap)),
    ] {
        if near.is_some() {
            shots.push(bare(name, near, None, false));
        }
    }
    let edge = first(|role| role == Role::EdgePlating);
    shots.push(bare("placements", None, edge, true));
    shots
}

/// Opens the window, saves the pictures in `folder` and closes it. Gives the paths.
pub fn run(
    native: eframe::NativeOptions,
    window: Window,
    folder: PathBuf,
) -> Result<String, String> {
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let (done, outcome) = channel();
    let capture = Capture {
        shots: shots(&window),
        window,
        folder,
        at: 0,
        frames: 0,
        waited: 0,
        saved: Vec::new(),
        done,
        pictures: channel(),
    };
    eframe::run_native(
        "analysis-viewer",
        native,
        Box::new(|_| Ok(Box::new(capture))),
    )
    .map_err(|e| e.to_string())?;
    outcome
        .try_recv()
        .map_err(|_| "the window closed before every picture was taken".to_owned())?
}

fn save(path: &Path, image: &ColorImage) -> Result<(), String> {
    let [width, height] = image.resolution().map(u32::try_from);
    let (Ok(width), Ok(height)) = (width, height) else {
        return Err("the picture is too large".to_owned());
    };
    let rgba = image.as_raw().to_vec();
    let picture = ecad_raster::Image {
        width,
        height,
        rgba,
    };
    let png = picture.to_png().map_err(|e| e.to_string())?;
    std::fs::write(path, png).map_err(|e| format!("{}: {e}", path.display()))
}

impl Capture {
    fn finish(&mut self, ctx: &egui::Context, outcome: Result<String, String>) {
        self.at = self.shots.len();
        // Without a receiver nobody waits for the outcome.
        let _ = self.done.send(outcome);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    /// Turns the camera to the solid the picture is about.
    fn aim(&mut self, near: SolidId) {
        let Some(solid) = self.window.analysis().solid(near) else {
            return;
        };
        let mesh = solid.mesh(0);
        let Some((lo, hi)) = mesh.bounds() else {
            return;
        };
        let middle = [0, 1, 2].map(|i| f32::midpoint(lo[i], hi[i]));
        self.window.view.restore_camera(OrbitCamera {
            target: middle,
            // From the outside for what is at the right edge, over the board for the rest.
            yaw: -35.0,
            pitch: 30.0,
            distance: 6.0,
            ..OrbitCamera::default()
        });
    }

    fn step(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let Some(shot) = self.shots.get(self.at) else {
            return Ok(());
        };
        if let Ok(image) = self.pictures.1.try_recv() {
            let path = self.folder.join(shot.name).with_extension("png");
            save(&path, &image)?;
            self.saved.push(path);
            self.at += 1;
            self.frames = 0;
            self.waited = 0;
            return Ok(());
        }
        let near = shot.near;
        self.waited += 1;
        if self.waited > PATIENCE {
            return Err("the window does not take its size".to_owned());
        }
        let size = egui::Vec2::from(SIZE);
        let is_sized = (ctx.content_rect().size() - size).abs().max_elem() <= 1.0
            && (ctx.pixels_per_point() - DENSITY).abs() < 1e-3;
        if !is_sized {
            ctx.set_pixels_per_point(DENSITY);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
            self.frames = 0;
            return Ok(());
        }
        if self.frames == 0 {
            self.window.set_state(shot.state);
        }
        self.frames += 1;
        if self.frames == FRAMES / 2 {
            match near {
                Some(near) => self.aim(near),
                None => self.window.view.fit(),
            }
        } else if self.frames == FRAMES {
            let taken = self.pictures.0.clone();
            ctx.request_screenshot(move |image| {
                // The capture is gone when the window was closed meanwhile.
                let _ = taken.send(image);
            });
        }
        Ok(())
    }
}

impl eframe::App for Capture {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.at == self.shots.len() {
            return;
        }
        let step = self.step(&ctx);
        self.window.show(ui);
        match step {
            Err(error) => self.finish(&ctx, Err(error)),
            Ok(()) if self.at == self.shots.len() => {
                let paths = self.saved.iter().map(|p| format!("{}\n", p.display()));
                let paths = paths.collect();
                self.finish(&ctx, Ok(paths));
            }
            Ok(()) => ctx.request_repaint(),
        }
    }
}
