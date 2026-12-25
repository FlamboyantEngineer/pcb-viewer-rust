//! The native window, and pictures of it without anyone at the screen.

use std::io::Write as _;
use std::path::PathBuf;

use ecad_egui::material::{Group, Others};
use ecad_field::FieldError;
use eframe::egui::{self, ColorImage, Ui};
use viewer_shell::{Outcome, Pictures, Script};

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

/// Opens the window, or takes the pictures. Nothing is left to print then.
///
/// # Errors
/// A message for the terminal.
pub fn run(args: impl Iterator<Item = String>) -> Outcome {
    let args: Vec<String> = args.collect();
    let mut app = App::new().map_err(|e| e.to_string())?;
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let native = viewer_shell::options("Materials of an assembly", [1280.0, 760.0]);
    let job = match words[..] {
        [] => None,
        ["--capture", folder] => Some(Job::Save(viewer_shell::folder(folder)?)),
        ["--verify"] => {
            app.show_state("field").map_err(|e| e.to_string())?;
            Some(Job::Compare(Vec::new()))
        }
        [state] if app.show_state(state).map_err(|e| e.to_string())? => None,
        _ => return Err(format!("{USAGE}\n\nstates: {}", SHOTS.join(" "))),
    };
    let Some(job) = job else {
        viewer_shell::open("material-viewer", native, app)?;
        return Ok(String::new());
    };
    let capture = Capture {
        app,
        job,
        next: 0,
        frames: 0,
        pictures: Pictures::default(),
    };
    viewer_shell::run("material-viewer", native, capture)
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
    pictures: Pictures,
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
    fn advance(&mut self, ctx: &egui::Context) -> Result<bool, String> {
        if self.frames == 0 && !self.begin()? {
            return Ok(false);
        }
        self.frames += 1;
        if self.frames == FRAMES {
            self.pictures.request(ctx);
        }
        if let Some(image) = self.pictures.take()? {
            match &mut self.job {
                Job::Save(folder) => {
                    let name = SHOTS.get(self.next).copied().unwrap_or_default();
                    viewer_shell::save(folder, name, &image)?;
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

impl Script for Capture {
    fn step(&mut self, ui: &mut Ui, _: &mut eframe::Frame) -> Result<Option<String>, String> {
        let ctx = ui.ctx().clone();
        let has_more = self.advance(&ctx)?;
        self.app.show(ui);
        Ok((!has_more).then(String::new))
    }
}
