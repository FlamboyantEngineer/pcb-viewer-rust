//! Saves a picture of each view.

use std::path::PathBuf;

use ecad_egui::OrbitCamera;
use eframe::egui::Ui;
use pcb_scene3d::analysis::{AnalysisView, Role, SolidId};
use viewer_shell::{Outcome, Pictures, Script};

use crate::window::{Shown, State, Window};

/// Size of the window, points.
pub const SIZE: [f32; 2] = [1280.0, 800.0];
/// Pixels for each point.
const DENSITY: f32 = 2.0;
/// Frames for the window, the text and the camera to settle.
const FRAMES: u32 = 12;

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
    /// Frames since the window had its size.
    frames: u32,
    saved: Vec<PathBuf>,
    pictures: Pictures,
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
pub fn run(native: eframe::NativeOptions, window: Window, folder: PathBuf) -> Outcome {
    let capture = Capture {
        shots: shots(&window),
        window,
        folder: viewer_shell::folder(folder)?,
        at: 0,
        frames: 0,
        saved: Vec::new(),
        pictures: Pictures::default(),
    };
    viewer_shell::run("analysis-viewer", native, capture)
}

impl Capture {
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
        let mut camera = OrbitCamera::default();
        camera.target = middle;
        // From the outside for what is at the right edge, over the board for the rest.
        camera.yaw = -35.0;
        camera.pitch = 30.0;
        camera.distance = 6.0;
        self.window.view.restore_camera(camera);
    }
}

impl Script for Capture {
    fn step(&mut self, ui: &mut Ui, _: &mut eframe::Frame) -> Result<Option<String>, String> {
        let ctx = ui.ctx().clone();
        let image = self.pictures.take()?;
        let Some(shot) = self.shots.get(self.at) else {
            return Ok(Some(viewer_shell::lines(&self.saved)));
        };
        if let Some(image) = image {
            let path = viewer_shell::save(&self.folder, shot.name, &image)?;
            self.saved.push(path);
            self.at += 1;
            self.frames = 0;
        } else if self.pictures.sized(&ctx, SIZE, DENSITY) {
            let near = shot.near;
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
                self.pictures.request(&ctx);
            }
        } else {
            self.frames = 0;
        }
        self.window.show(ui);
        Ok(None)
    }
}
