//! The native window, and pictures of it without anyone at the screen.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use ecad_egui::material::{Group, Others};
use ecad_field::FieldError;
use eframe::egui::{self, ColorImage, Ui, ViewportCommand};

use crate::app::{App, SHOTS};

const USAGE: &str = "\
material-viewer [STATE]
    opens a window
material-viewer --capture DIR
    saves a picture of each state in DIR and closes the window
material-viewer --verify
    goes in and out of the materials and compares pictures and uploads";

/// Frames before a picture: the first ones fit the camera and place the texts.
const FRAMES: u32 = 6;

/// Opens the window, or takes the pictures.
///
/// # Errors
/// A message for the terminal.
pub fn run(args: impl Iterator<Item = String>) -> Result<(), String> {
    let args: Vec<String> = args.collect();
    let mut app = App::new().map_err(|e| e.to_string())?;
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Materials of an assembly")
            .with_inner_size([1280.0, 760.0]),
        depth_buffer: 24,
        renderer: eframe::Renderer::Glow,
        ..eframe::NativeOptions::default()
    };
    let shown: Box<dyn eframe::App> = match words[..] {
        [] => Box::new(app),
        ["--capture", folder] => {
            let folder = PathBuf::from(folder);
            std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
            return pictures(native, app, Job::Save(folder));
        }
        ["--verify"] => {
            app.show_state("field").map_err(|e| e.to_string())?;
            return pictures(native, app, Job::Compare(Vec::new()));
        }
        [state] if app.show_state(state).map_err(|e| e.to_string())? => Box::new(app),
        _ => return Err(format!("{USAGE}\n\nstates: {}", SHOTS.join(" "))),
    };
    open(native, shown)
}

fn open(options: eframe::NativeOptions, app: Box<dyn eframe::App>) -> Result<(), String> {
    eframe::run_native("material-viewer", options, Box::new(|_| Ok(app))).map_err(|e| e.to_string())
}

fn pictures(options: eframe::NativeOptions, app: App, job: Job) -> Result<(), String> {
    let (done, result) = channel();
    let capture = Capture {
        app,
        job,
        next: 0,
        frames: 0,
        done,
        pictures: channel(),
    };
    open(options, Box::new(capture))?;
    result
        .try_recv()
        .map_err(|_| "the window closed before every picture was taken".to_owned())?
}

/// A change of the view, and what it may cost.
type Step = (&'static str, fn(&mut App) -> Result<(), FieldError>, Expect);

/// What a step has to give.
#[derive(Debug, Clone, Copy)]
struct Expect {
    /// The earlier step whose picture it has to have.
    like: Option<usize>,
    /// The most bytes of geometry it may upload.
    bytes: u64,
}

const NOTHING: Expect = Expect {
    like: None,
    bytes: 0,
};
/// The most for two meshes that are divided: four bytes for each corner of their triangles.
const TRIANGLES: u64 = 20_000;

/// Starts with a field shown. The map must be as it was after every step but the assignment.
const STEPS: [Step; 10] = [
    (
        "the field",
        |_| Ok(()),
        Expect {
            like: None,
            bytes: u64::MAX,
        },
    ),
    (
        "materials",
        |app| {
            app.view.material_view.active = true;
            Ok(())
        },
        Expect {
            like: None,
            bytes: TRIANGLES,
        },
    ),
    (
        "isolated",
        |app| {
            app.view.material_view.isolated = [Group::Material("al-6061".into())].into();
            Ok(())
        },
        NOTHING,
    ),
    (
        "hidden",
        |app| {
            app.view.material_view.others = Others::Hidden;
            Ok(())
        },
        NOTHING,
    ),
    (
        "all again",
        |app| {
            app.view.material_view.isolated.clear();
            Ok(())
        },
        Expect {
            like: Some(1),
            bytes: 0,
        },
    ),
    (
        "the field again",
        |app| {
            app.view.material_view.active = false;
            Ok(())
        },
        Expect {
            like: Some(0),
            bytes: 0,
        },
    ),
    (
        "materials again",
        |app| {
            app.view.material_view.active = true;
            Ok(())
        },
        Expect {
            like: Some(1),
            bytes: 0,
        },
    ),
    (
        "another lid",
        App::replace_lid,
        Expect {
            like: None,
            bytes: 2_000,
        },
    ),
    (
        "assigned again",
        |app| {
            app.assign();
            Ok(())
        },
        NOTHING,
    ),
    (
        "without materials",
        |app| {
            app.view.set_materials(None);
            app.view.set_fields(Vec::new());
            Ok(())
        },
        NOTHING,
    ),
];

/// What the pictures are for.
enum Job {
    /// One file for each of [`SHOTS`], in this folder.
    Save(PathBuf),
    /// Goes through [`STEPS`] in one view and keeps the scene of each picture and the geometry
    /// uploaded so far.
    Compare(Vec<(ColorImage, u64)>),
}

/// Takes pictures of the window one after the other.
struct Capture {
    app: App,
    job: Job,
    next: usize,
    frames: u32,
    done: Sender<Result<(), String>>,
    pictures: (Sender<Arc<ColorImage>>, Receiver<Arc<ColorImage>>),
}

impl Capture {
    /// Goes to the next state. Gives whether there is one.
    fn begin(&mut self) -> Result<bool, String> {
        let done = match self.job {
            Job::Save(_) => SHOTS.get(self.next).map(|name| self.app.show_state(name)),
            Job::Compare(_) => STEPS
                .get(self.next)
                .map(|(_, go, _)| go(&mut self.app).map(|()| true)),
        };
        done.transpose()
            .map_err(|e| e.to_string())
            .map(|d| d.is_some())
    }

    /// Gives whether there is more to do.
    fn step(&mut self, ctx: &egui::Context) -> Result<bool, String> {
        if self.frames == 0 && !self.begin()? {
            return Ok(false);
        }
        self.frames += 1;
        if self.frames == FRAMES {
            let taken = self.pictures.0.clone();
            ctx.request_screenshot(move |image| {
                // The window was closed meanwhile, and nobody waits for the picture.
                let _ = taken.send(image);
            });
        }
        if let Ok(image) = self.pictures.1.try_recv() {
            match &mut self.job {
                Job::Save(folder) => {
                    let name = SHOTS.get(self.next).copied().unwrap_or_default();
                    save(&folder.join(name).with_extension("png"), &image)?;
                }
                Job::Compare(before) => {
                    let scale = ctx.pixels_per_point();
                    let scene = image.region(&self.app.scene, Some(scale));
                    compare(before, scene, self.app.view.uploads().geometry)?;
                }
            }
            self.next += 1;
            self.frames = 0;
        }
        Ok(true)
    }
}

/// Holds a picture and the uploads until then against what the step may give.
fn compare(
    before: &mut Vec<(ColorImage, u64)>,
    scene: ColorImage,
    bytes: u64,
) -> Result<(), String> {
    let Some((name, _, expect)) = STEPS.get(before.len()) else {
        return Ok(());
    };
    let last = before.last();
    let cost = bytes - last.map_or(0, |l| l.1);
    if cost > expect.bytes {
        return Err(format!(
            "{name}: {cost} bytes of geometry, {} allowed",
            expect.bytes
        ));
    }
    let like = expect
        .like
        .and_then(|i| Some((STEPS.get(i)?.0, before.get(i)?)));
    let differ = |a: &ColorImage, b: &ColorImage| {
        a.pixels()
            .iter()
            .zip(b.pixels())
            .filter(|(a, b)| a != b)
            .count()
    };
    let said = match like {
        Some((other, (image, _))) => match differ(image, &scene) {
            0 => format!("the same pixels as {other}"),
            n => return Err(format!("{name}: {n} pixels are not as in {other}")),
        },
        None => match last.map(|(image, _)| differ(image, &scene)) {
            Some(0) => return Err(format!("{name}: nothing changed")),
            Some(n) => format!("{n} pixels changed"),
            None => "the first picture".to_owned(),
        },
    };
    let line = format!("{name}: {said}, {cost} bytes of geometry uploaded");
    writeln!(std::io::stdout(), "{line}").map_err(|e| e.to_string())?;
    before.push((scene, bytes));
    Ok(())
}

fn save(path: &Path, image: &ColorImage) -> Result<(), String> {
    let [width, height] = image.resolution().map(|v| v as u32);
    let picture = ecad_raster::Image {
        width,
        height,
        rgba: image.as_raw().to_vec(),
    };
    let bytes = picture.to_png().map_err(|e| e.to_string())?;
    std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))
}

impl eframe::App for Capture {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let more = self.step(&ctx);
        self.app.show(ui);
        ctx.request_repaint();
        if more != Ok(true) {
            // Without a receiver nobody waits for the outcome.
            let _ = self.done.send(more.map(|_| ()));
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}
