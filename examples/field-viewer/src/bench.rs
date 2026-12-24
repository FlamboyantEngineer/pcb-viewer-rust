//! Times of a large board with fields, as a table: a generated board, a million samples in each frame
//! of the field, and every way in which a picture changes.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use ecad_egui::field::{Inspect, MarkChoice, Pin, ProfileMark, SampleMarks};
use ecad_egui::scene3d::{Scene3dData, Scene3dView};
use ecad_egui::{Clip, FieldLayer, FieldPlane, GpuMemory, Surroundings};
use ecad_field::phasor::{Phasor, component, instant};
use ecad_field::{
    ColorScale, Component, Extreme, FieldError, FieldInfo, FrameId, Grid2, Grid3, Palette, Plane,
    Reading, Samples, Spacing, TimeSign, V3, Validity, Volume,
};
use ecad_model::Board;
use ecad_model::board::{Track, Via, ViaMask, ViaProtection};
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::layer::{Layer, LayerSpan};
use eframe::egui::{Ui, ViewportCommand};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene};

/// The size of the board, millimetres.
const BOARD: [u16; 2] = [160, 120];
/// Millimetres from one group of tracks and a via to the next.
const PITCH: u16 = 5;
/// Samples along the sides of the grid, and of the volume.
const GRID: [usize; 2] = [1200, 900];
const VOLUME: [usize; 3] = [160, 120, 52];
/// Frames of the field that are held while they are switched.
const HELD: usize = 6;
/// Frames before the times of a step count: what was changed is uploaded in the first.
const WARM: usize = 3;

type Failed = Box<dyn std::error::Error>;

/// A track, a track across it and a via in each square, on both sides.
fn board() -> Board {
    let [width, height] = BOARD.map(f64::from);
    let at = |x: f64, y: f64| Point::new(mm(x), mm(y));
    let mut board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(at(0.0, 0.0), at(width, height))],
        ..Board::default()
    };
    for i in 0..BOARD[0] / PITCH {
        for j in 0..BOARD[1] / PITCH {
            let (x, y) = (f64::from(i * PITCH) + 0.5, f64::from(j * PITCH) + 0.5);
            for (layer, end) in [
                (Layer::TOP_COPPER, at(x + 4.0, y)),
                (Layer::TOP_COPPER, at(x, y + 4.0)),
                (Layer::BOTTOM_COPPER, at(x + 4.0, y + 4.0)),
                (Layer::BOTTOM_COPPER, at(x + 4.0, y)),
            ] {
                let start = at(x, y);
                board.tracks.push(Track {
                    layer,
                    width: mm(1.2),
                    shape: Shape::Line { start, end },
                    net: None,
                    component: None,
                });
            }
            board.vias.push(Via {
                position: at(x, y),
                diameter: mm(1.6),
                drill: mm(0.8),
                span: LayerSpan::THROUGH,
                net: None,
                mask: [ViaMask::Covered; 2],
                layer_diameters: Vec::new(),
                protection: ViaProtection::default(),
            });
        }
    }
    board
}

/// Waves that move with the frame, in volts.
fn wave([x, y, z]: V3, frame: usize) -> f64 {
    (x * 0.21 + frame as f64).sin() * (y * 0.17).cos() * (1.0 - z * 0.1)
}

fn info(frame: usize) -> FieldInfo {
    FieldInfo {
        id: "bench".into(),
        name: "Test wave".into(),
        unit: "V".into(),
        frame: FrameId {
            index: frame,
            ..FrameId::default()
        },
    }
}

fn millis(from: Instant) -> f64 {
    from.elapsed().as_secs_f64() * 1000.0
}

/// Bytes of memory that the process holds, where the system tells.
fn resident() -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kilobytes: usize = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kilobytes * 1024)
}

fn megabytes(bytes: usize) -> f64 {
    bytes as f64 / 1e6
}

/// What is timed.
struct Rig {
    data: Arc<Scene3dData>,
    grids: Vec<Arc<Grid2>>,
    phasors: Samples<Phasor>,
    volume: Arc<dyn Volume<f32>>,
    layer: FieldLayer,
    /// A frame without values in a circle of every 10 mm.
    holes: FieldLayer,
    view: Scene3dView,
}

/// The values of one frame on both sides of the board.
fn layer(data: &Scene3dData, grid: &Arc<Grid2>, frame: usize) -> Result<FieldLayer, FieldError> {
    let scale = ColorScale::linear(-1.0, 1.0)?.with_unit("V");
    let mut layer = FieldLayer::new(data, info(frame), scale);
    let on =
        |m: &&ecad_egui::scene3d::CpuMesh| m.layer_id().is_some_and(|id| id.ends_with("_copper"));
    for mesh in data.meshes.iter().filter(on) {
        layer.on_grid(data, mesh.id, grid, 2.0)?;
    }
    Ok(layer)
}

impl Rig {
    /// Builds everything and writes what it took.
    fn new(out: &mut String) -> Result<Self, Failed> {
        let mut part = Instant::now();
        let mut say = |what: &str| {
            let line = writeln!(out, "{what:<44} {:>9.1} ms", millis(part));
            part = Instant::now();
            line
        };
        let board = board();
        let built = build_scene(&board, &SceneOptions::default());
        say("board to triangles")?;
        let data = Arc::new(Scene3dData::from_scene(&built, &board, &mut NoModels));
        say("triangles to the scene of the view")?;
        let [x, y] = BOARD.map(|side| f64::from(side) / 2.0);
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0])?;
        let grids = (0..HELD)
            .map(|frame| {
                let read = |p| Reading::Value(wave(p, frame) as f32);
                Grid2::over(&plane, [-x, -y], [x, y], GRID, read).map(Arc::new)
            })
            .collect::<Result<Vec<_>, _>>()?;
        say(&format!("{HELD} frames of the field from a formula"))?;
        let turning = |i: usize| {
            let a = i as f32 * 1e-3;
            Reading::Value([[a.cos(), a.sin()], [0.5, 0.0], [0.0, 0.2]])
        };
        let phasors = Samples::from_readings((0..GRID[0] * GRID[1]).map(turning));
        let step = |k: usize, long: f64| long / (VOLUME[k] - 1) as f64;
        let steps = [step(0, 2.0 * x), step(1, 2.0 * y), step(2, 10.0)];
        let samples = (0..VOLUME.iter().product()).map(|i: usize| {
            let (i, j, k) = (
                i % VOLUME[0],
                i / VOLUME[0] % VOLUME[1],
                i / (VOLUME[0] * VOLUME[1]),
            );
            let place = |n: usize, k: usize, from: f64| from + n as f64 * steps[k];
            let p = [place(i, 0, -x), place(j, 1, -y), place(k, 2, -5.0)];
            Reading::Value(wave(p, 0) as f32)
        });
        let [a, b, c] = steps;
        let volume = Grid3::new(
            VOLUME,
            [-x, -y, -5.0],
            [[a, 0.0, 0.0], [0.0, b, 0.0], [0.0, 0.0, c]],
            Samples::from_readings(samples),
        )?;
        say("phasors and a volume from formulas")?;
        let first = grids.first().ok_or(FieldError::Size)?;
        let layer = layer(&data, first, 0)?;
        say("the field put on the copper")?;
        let read = |p: V3| {
            let [a, b] = [p[0], p[1]].map(|v| v.rem_euclid(10.0) - 5.0);
            if a.hypot(b) < 2.0 {
                Reading::None(Validity::Masked)
            } else {
                Reading::Value(wave(p, 0) as f32)
            }
        };
        let holes = Grid2::over(&plane, [-x, -y], [x, y], GRID, read)?;
        let holes = self::layer(&data, &Arc::new(holes), HELD)?;
        writeln!(
            out,
            "{} triangles, {} samples in a frame of the field, {} in the volume",
            data.triangle_count(),
            GRID[0] * GRID[1],
            VOLUME.iter().product::<usize>(),
        )?;
        let view = Scene3dView::new(Arc::clone(&data));
        Ok(Self {
            data,
            grids,
            phasors,
            volume: Arc::new(volume),
            layer,
            holes,
            view,
        })
    }

    /// Shows the first frame of the field and nothing else.
    fn plain(&mut self) {
        let camera = self.view.camera;
        self.view.clip = None;
        self.view.hotspots.clear();
        self.view.profile = None;
        self.view.surroundings = Surroundings::Solid;
        self.view.set_sample_marks(Vec::new());
        self.view.set_field_planes(Vec::new());
        self.view.restore_camera(camera);
        self.show(self.layer.clone());
    }

    fn show(&mut self, layer: FieldLayer) {
        self.view.set_fields(vec![Arc::new(layer)]);
    }

    /// A scene that the GPU has not seen, in a view of its own.
    fn reopen(&mut self) {
        let data = Arc::new(self.data.filtered(|_| true));
        self.view = Scene3dView::new(data);
        self.show(self.layer.clone());
    }

    fn scale(&mut self, scale: ColorScale) {
        self.show(self.layer.clone().with_scale(scale));
    }
}

/// What one frame of a step changes.
type Change = fn(&mut Rig, usize) -> Result<(), Failed>;

struct Step {
    name: &'static str,
    frames: usize,
    change: Change,
}

const NOTHING: Change = |_, _| Ok(());

/// A change that is made in the first frame of a step only.
macro_rules! once {
    ($change:expr) => {
        |rig, i| {
            let change: fn(&mut Rig) -> Result<(), Failed> = $change;
            if i == 0 { change(rig) } else { Ok(()) }
        }
    };
}

/// Every step in its order. Each starts from what the one before it left.
const STEPS: &[Step] = &[
    Step {
        name: "no field",
        frames: 25,
        change: NOTHING,
    },
    Step {
        name: "no field, the camera turns",
        frames: 25,
        change: |rig, _| {
            rig.view.camera.yaw += 2.0;
            Ok(())
        },
    },
    Step {
        name: "a field",
        frames: 25,
        change: once!(|rig| {
            rig.plain();
            Ok(())
        }),
    },
    Step {
        name: "another frame of the field each time",
        frames: 240,
        change: |rig, i| {
            let frame = i % HELD;
            let grid = rig.grids.get(frame).ok_or(FieldError::Size)?;
            let layer = layer(&rig.data, grid, frame)?;
            rig.show(layer);
            Ok(())
        },
    },
    Step {
        name: "another range each time",
        frames: 25,
        change: |rig, i| {
            let most = 1.0 + i as f32 * 0.01;
            rig.scale(ColorScale::linear(-most, most)?);
            Ok(())
        },
    },
    Step {
        name: "another palette each time",
        frames: 25,
        change: |rig, i| {
            let palettes = [Palette::Viridis, Palette::Magma, Palette::Diverging];
            let palette = palettes[i % palettes.len()];
            rig.scale(rig.layer.scale().clone().with_palette(palette));
            Ok(())
        },
    },
    Step {
        name: "another phase each time",
        frames: 25,
        change: |rig, i| {
            let vectors = instant(&rig.phasors, TimeSign::Plus, i as f64 * 9.0);
            let first = rig.grids.first().ok_or(FieldError::Size)?;
            let grid = first.with_samples(component(&vectors, Component::X))?;
            let layer = layer(&rig.data, &Arc::new(grid), 100 + i)?;
            rig.show(layer);
            Ok(())
        },
    },
    Step {
        name: "the clip moves each time",
        frames: 25,
        change: |rig, i| {
            if i == 0 {
                rig.plain();
            }
            let plane = Plane::across([0.0, f64::from(i as u16) - 20.0, 0.0], [0.0, 1.0, 0.0])?;
            rig.view.clip = Some(Clip::new(plane));
            Ok(())
        },
    },
    Step {
        name: "a plane through the volume moves each time",
        frames: 25,
        change: |rig, i| {
            if i == 0 {
                rig.plain();
            }
            let plane = Plane::across([0.0, 0.0, 1.0 + i as f64 * 0.05], [0.0, 0.0, 1.0])?;
            let scale = rig.layer.scale().clone();
            let made =
                FieldPlane::slice(&rig.data, info(0), scale, &rig.volume, &plane, 256, &|| {
                    true
                })?;
            rig.view
                .set_field_planes(made.into_iter().map(Arc::new).collect());
            Ok(())
        },
    },
    Step {
        name: "edges of the triangles",
        frames: 25,
        change: once!(|rig| {
            rig.plain();
            let mut layer = rig.layer.clone();
            layer.inspect = Inspect {
                edges: true,
                only_gaps: false,
            };
            rig.show(layer);
            Ok(())
        }),
    },
    Step {
        name: "marks of 20 000 samples",
        frames: 25,
        change: once!(|rig| {
            rig.plain();
            let marks = SampleMarks::of_layer(&rig.data, &rig.layer, &MarkChoice::default());
            rig.view.set_sample_marks(vec![Arc::new(marks)]);
            Ok(())
        }),
    },
    Step {
        name: "list of the places without a value",
        frames: WARM + 1,
        change: once!(|rig| {
            rig.plain();
            let gaps = rig.holes.gaps(&rig.data, 20);
            if gaps.regions.is_empty() {
                Err("the holes were not found".into())
            } else {
                Ok(())
            }
        }),
    },
    Step {
        name: "five hotspots",
        frames: 25,
        change: once!(|rig| {
            let found = (rig.layer).hotspots(&rig.data, Extreme::Highest, 5, 5.0)?;
            let pin = |probe| Pin {
                probe,
                label: String::new(),
            };
            rig.view.hotspots = found.into_iter().map(pin).collect();
            Ok(())
        }),
    },
    Step {
        name: "a profile of 1000 places",
        frames: 25,
        change: once!(|rig| {
            rig.plain();
            let path = [[-70.0, -50.0, 0.8], [70.0, 50.0, 0.8]];
            let up = [0.0, 0.0, 1.0];
            let count = Spacing::Count(1000);
            let line = (rig.layer).profile(&rig.data, None, &path, count, up, 0.5)?;
            rig.view.profile = Some(ProfileMark {
                profile: Arc::new(line),
                at: None,
            });
            Ok(())
        }),
    },
    Step {
        name: "closed and opened again each time",
        frames: 20,
        change: |rig, _| {
            rig.reopen();
            Ok(())
        },
    },
    Step {
        name: "and 20 times more",
        frames: 20,
        change: |rig, _| {
            rig.reopen();
            Ok(())
        },
    },
];

/// Runs the steps in a window and closes it.
pub struct Bench {
    rig: Rig,
    out: String,
    step: usize,
    frame: usize,
    /// When the last frame began, and what the frames and the changes of this step took.
    last: Instant,
    whole: Vec<f64>,
    changes: Vec<f64>,
    done: Sender<Result<String, String>>,
}

/// The middle one, or 0 of none.
fn middle(times: &mut [f64]) -> f64 {
    times.sort_by(f64::total_cmp);
    times.get(times.len() / 2).copied().unwrap_or_default()
}

impl Bench {
    /// Builds the board and the fields. The table is sent as the window closes.
    pub fn new() -> Result<(Self, Receiver<Result<String, String>>), String> {
        let mut out = String::new();
        let rig = Rig::new(&mut out).map_err(|e| e.to_string())?;
        let (done, table) = channel();
        let bench = Self {
            rig,
            out,
            step: 0,
            frame: 0,
            last: Instant::now(),
            whole: Vec::new(),
            changes: Vec::new(),
            done,
        };
        Ok((bench, table))
    }

    fn head(&mut self, frame: &eframe::Frame) -> std::fmt::Result {
        use eframe::glow::HasContext as _;
        let version = frame.gl().map(|gl| gl.version().vendor_info.clone());
        let software = std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some();
        let kind = if software {
            "SOFTWARE renderer, no graphics card: compare these times with each other only"
        } else {
            "the renderer of this machine"
        };
        let version = version.unwrap_or_default();
        writeln!(self.out, "\n{kind}\nOpenGL {version}")?;
        writeln!(
            self.out,
            "times are the middle ones of the frames of a step, in ms; memory in MB\n\n\
             {:<44} {:>6} {:>8} {:>8} {:>7} {:>7} {:>7} {:>8}",
            "step", "frames", "frame", "change", "scene", "fields", "vectors", "process"
        )
    }

    fn row(&mut self, step: &Step) -> std::fmt::Result {
        let GpuMemory {
            scene,
            fields,
            vectors,
        } = self.rig.view.gpu_memory();
        // A change of the first frame only counts by itself.
        let change = self.changes.iter().copied().fold(0.0, f64::max);
        let later = middle(self.changes.get_mut(1..).unwrap_or_default());
        let (change, note) = if change > 1.0 && later < change * 0.05 {
            (change, " once")
        } else {
            (later, "")
        };
        writeln!(
            self.out,
            "{:<44} {:>6} {:>8.1} {:>8.1} {:>7.1} {:>7.1} {:>7.1} {:>8.0}{note}",
            step.name,
            step.frames,
            middle(&mut self.whole),
            change,
            megabytes(scene),
            megabytes(fields),
            megabytes(vectors),
            resident().map_or(f64::NAN, megabytes),
        )
    }

    /// Makes the change of a frame. Says whether there is another one.
    fn advance(&mut self, frame: &eframe::Frame) -> Result<bool, Failed> {
        if self.step == 0 && self.frame == 0 {
            self.head(frame)?;
        } else if self.frame > WARM {
            self.whole.push(millis(self.last));
        }
        self.last = Instant::now();
        let Some(mut step) = STEPS.get(self.step) else {
            return Ok(false);
        };
        if self.frame == step.frames {
            self.row(step)?;
            self.whole.clear();
            self.changes.clear();
            self.step += 1;
            self.frame = 0;
            match STEPS.get(self.step) {
                Some(next) => step = next,
                None => return Ok(false),
            }
        }
        let begun = Instant::now();
        (step.change)(&mut self.rig, self.frame)?;
        self.changes.push(millis(begun));
        self.frame += 1;
        Ok(true)
    }
}

impl eframe::App for Bench {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let outcome = match self.advance(frame) {
            Ok(true) => {
                self.rig.view.show(ui, &BTreeSet::new());
                ui.ctx().request_repaint();
                return;
            }
            Ok(false) => Ok(std::mem::take(&mut self.out)),
            Err(e) => Err(e.to_string()),
        };
        // Without a receiver nobody waits for the table.
        let _ = self.done.send(outcome);
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_board_is_large_and_every_step_can_be_taken() {
        let mut out = String::new();
        let mut rig = Rig::new(&mut out).unwrap();
        assert!(rig.data.triangle_count() > 200_000, "{out}");
        for step in STEPS {
            for i in 0..2 {
                let done = (step.change)(&mut rig, i);
                assert!(done.is_ok(), "{}: {done:?}", step.name);
            }
        }
    }
}
