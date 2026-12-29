//! Works the window with a pointer of its own and saves pictures, without anyone at the screen.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ecad_egui::Projection;
use ecad_egui::assembly::LengthUnit;
use ecad_egui::measure::{PickFilter, Quantity};
use ecad_field::geometry::V3;
use eframe::egui::{self, Event, Key, Pos2, Ui};
use viewer_shell::{Pictures, Script};

use crate::parts::{HOLE, HOLE_AT, PLATE, TIPPED};
use crate::viewer::Viewer;

/// Long enough between two steps that two clicks are no double click.
const PAUSE: Duration = Duration::from_millis(450);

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

/// Runs the viewer through the steps, then closes the window.
pub struct Capture {
    viewer: Viewer,
    folder: PathBuf,
    steps: VecDeque<Step>,
    last: Instant,
    events: Vec<Event>,
    waiting: Option<&'static str>,
    saved: Vec<PathBuf>,
    pictures: Pictures,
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
        Click(rim),
        Shot("10-one-round-pick"),
        Press(Key::Escape),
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
        Set(|v| v.scene.unit = LengthUnit::Mil),
        Set(|v| v.scene.camera.projection = Projection::Parallel),
        Shot("5-orthographic-mil"),
        Set(|v| v.scene.unit = LengthUnit::Mm),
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
    /// A capture into `folder`, which has to exist.
    pub fn new(viewer: Viewer, folder: PathBuf) -> Self {
        Self {
            viewer,
            folder,
            steps: steps(),
            last: Instant::now(),
            events: Vec::new(),
            waiting: None,
            saved: Vec::new(),
            pictures: Pictures::default(),
        }
    }

    fn seen(&self, p: V3) -> Result<Pos2, String> {
        let at = self.viewer.scene.project(p.map(|v| v as f32));
        at.ok_or_else(|| format!("{p:?} is behind the camera"))
    }

    /// Does the next step when it is time. Tells whether there are more.
    fn next(&mut self, ctx: &egui::Context) -> Result<bool, String> {
        if let Some(name) = self.waiting {
            if let Some(image) = self.pictures.take()? {
                let path = viewer_shell::save(&self.folder, name, &image)?;
                self.saved.push(path);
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
                let click = [true, false].map(|pressed| viewer_shell::primary(pos, pressed));
                self.events.extend(click);
            }
            Some(Step::Press(key)) => self.events.extend(viewer_shell::key(key)),
            Some(Step::Shot(name)) => {
                self.waiting = Some(name);
                self.pictures.request(ctx);
            }
        }
        Ok(true)
    }
}

impl Script for Capture {
    fn events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn step(&mut self, ui: &mut Ui, _: &mut eframe::Frame) -> Result<Option<String>, String> {
        self.viewer.show(ui);
        let has_more = self.next(ui.ctx())?;
        Ok((!has_more).then(|| viewer_shell::lines(&self.saved)))
    }
}
