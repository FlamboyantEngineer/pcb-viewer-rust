//! Works the window with a pointer of its own and saves pictures, without anyone at the screen.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ecad_egui::Projection;
use ecad_egui::assembly::LengthUnit;
use ecad_egui::measure::{PickFilter, Quantity};
use ecad_field::geometry::V3;
use eframe::egui::{
    self, ColorImage, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Ui, ViewportCommand,
};

use crate::parts::{HOLE, HOLE_AT, PLATE, TIPPED};
use crate::viewer::Viewer;

/// Long enough between two steps that two clicks are no double click.
const PAUSE: Duration = Duration::from_millis(450);
/// How long all of it may take, for a window system that draws nothing.
const PATIENCE: Duration = Duration::from_mins(3);

enum Step {
    /// Changes something as the panel would.
    Set(fn(&mut Viewer)),
    /// Moves the pointer to a point of the scene.
    Hover(V3),
    /// Clicks there.
    Click(V3),
    Press(Key),
    /// Saves a picture under this name.
    Shot(&'static str),
}

/// The pictures saved, one path in each line, or what went wrong.
pub type Outcome = Result<String, String>;

/// Runs the viewer through the steps, then closes the window.
pub struct Capture {
    viewer: Viewer,
    folder: PathBuf,
    steps: VecDeque<Step>,
    begun: Instant,
    last: Instant,
    events: Vec<Event>,
    waiting: Option<&'static str>,
    saved: String,
    done: Sender<Outcome>,
    pictures: (Sender<Arc<ColorImage>>, Receiver<Arc<ColorImage>>),
}

/// The middle of the hole of the plate, on its upper side, and a point of its rim.
fn hole() -> [V3; 2] {
    let middle = [30.0 + HOLE_AT[0], HOLE_AT[1], -2.0];
    [middle, [middle[0], middle[1] + HOLE / 2.0, middle[2]]]
}

fn steps() -> VecDeque<Step> {
    use Step::{Click, Hover, Press, Set, Shot};
    let (top_a, top_b) = ([-15.0, -5.0, 5.0], [5.0, -5.0, 5.0]);
    let front = |x: f64| [x, -5.0, 0.0];
    let [_, rim] = hole();
    let plate = [22.0, -4.0, -2.0];
    VecDeque::from([
        Hover(top_a),
        Shot("1-hover"),
        Click(top_a),
        Hover(top_b),
        Shot("2-preview"),
        Click(top_b),
        Click(top_a),
        Press(Key::Escape),
        Shot("3-cancelled"),
        Set(|v| v.scene.measure.quantity = Quantity::Clearance),
        Set(|v| v.scene.measure.filter = PickFilter::Bodies),
        Click(front(-20.0)),
        Click(front(0.0)),
        Click(front(-18.0)),
        Click([-20.0, 0.0, 14.0]),
        Click([0.0, 16.0, -1.0]),
        Click(front(3.0)),
        Set(|v| v.scene.measure.filter = PickFilter::Auto),
        Set(|v| v.scene.measure.quantity = Quantity::Radius),
        Click(rim),
        Set(|v| v.scene.measure.quantity = Quantity::Angle),
        Set(|v| v.scene.measure.filter = PickFilter::Faces),
        Click([0.0, 0.0, 5.0]),
        Click(front(0.0)),
        Set(|v| v.scene.measure.quantity = Quantity::Area),
        Click(plate),
        Press(Key::Enter),
        Shot("4-many"),
        Set(|v| v.scene.measure.unit = LengthUnit::Mil),
        Set(|v| v.scene.camera.projection = Projection::Parallel),
        Shot("5-orthographic-mil"),
        Set(|v| v.scene.measure.unit = LengthUnit::Mm),
        Set(|v| v.hide(TIPPED, true)),
        Set(|v| v.shift(6.0)),
        Shot("6-hidden-and-moved"),
        Set(|v| v.scene.measure.quantity = Quantity::Radius),
        Click([-20.0, 20.0, 1.0]),
        Shot("7-unsupported"),
        Hover([-18.94, 17.44, -2.0]),
        Shot("8-ambiguous"),
        Set(|v| v.hide(PLATE, false)),
        Set(Viewer::replace),
        Shot("9-stale"),
    ])
}

impl Capture {
    /// A capture into `folder`, which has to exist. The outcome is sent as the window closes.
    pub fn new(viewer: Viewer, folder: PathBuf) -> (Self, Receiver<Outcome>) {
        let (done, outcome) = channel();
        let now = Instant::now();
        let capture = Self {
            viewer,
            folder,
            steps: steps(),
            begun: now,
            last: now,
            events: Vec::new(),
            waiting: None,
            saved: String::new(),
            done,
            pictures: channel(),
        };
        (capture, outcome)
    }

    fn seen(&self, p: V3) -> Result<Pos2, String> {
        let at = self.viewer.scene.project(p.map(|v| v as f32));
        at.ok_or_else(|| format!("{p:?} is behind the camera"))
    }

    fn write_picture(
        &mut self,
        name: &str,
        image: &ColorImage,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let [width, height] = image.resolution();
        let picture = ecad_raster::Image {
            width: width.try_into()?,
            height: height.try_into()?,
            rgba: image.as_raw().to_vec(),
        };
        let path = self.folder.join(name).with_extension("png");
        std::fs::write(&path, picture.to_png()?)?;
        self.saved += &path.display().to_string();
        self.saved.push('\n');
        Ok(())
    }

    /// Does the next step when it is time. Tells whether there are more.
    fn next(&mut self, ctx: &egui::Context) -> Result<bool, String> {
        if self.begun.elapsed() > PATIENCE {
            return Err("the pictures took too long".to_owned());
        }
        if let Some(name) = self.waiting {
            if let Ok(image) = self.pictures.1.try_recv() {
                self.write_picture(name, &image)
                    .map_err(|e| format!("{name}: {e}"))?;
                self.waiting = None;
            }
            return Ok(true);
        }
        if self.last.elapsed() < PAUSE {
            return Ok(true);
        }
        self.last = Instant::now();
        match self.steps.pop_front() {
            None => return Ok(false),
            Some(Step::Set(change)) => change(&mut self.viewer),
            Some(Step::Hover(p)) => self.events.push(Event::PointerMoved(self.seen(p)?)),
            Some(Step::Click(p)) => {
                let pos = self.seen(p)?;
                self.events.push(Event::PointerMoved(pos));
                for pressed in [true, false] {
                    self.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            Some(Step::Press(key)) => {
                for pressed in [true, false] {
                    self.events.push(Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: Modifiers::NONE,
                    });
                }
            }
            Some(Step::Shot(name)) => {
                self.waiting = Some(name);
                let taken = self.pictures.0.clone();
                ctx.request_screenshot(move |image| {
                    // The capture is gone when the window was closed meanwhile.
                    let _ = taken.send(image);
                });
            }
        }
        Ok(true)
    }
}

impl eframe::App for Capture {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut RawInput) {
        // The pointer of the screen has no say.
        raw_input.events.retain(|e| {
            !matches!(
                e,
                Event::PointerMoved(_) | Event::PointerGone | Event::PointerButton { .. }
            )
        });
        raw_input.events.append(&mut self.events);
        // Without a window manager nothing gives the window the keys.
        raw_input.focused = true;
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.viewer.show(ui);
        let ctx = ui.ctx().clone();
        let outcome = match self.next(&ctx) {
            Ok(true) => {
                ctx.request_repaint();
                return;
            }
            Ok(false) => Ok(std::mem::take(&mut self.saved)),
            Err(e) => Err(e),
        };
        // Without a receiver nobody waits for the outcome.
        let _ = self.done.send(outcome);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}
