//! Works through the example with a pointer of its own: selecting, all six handles, cancelling, typing
//! and aligning, in both projections. Every step is checked in numbers, and none may upload geometry.

use std::cell::Cell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use ecad_egui::assembly::{AlignStep, Axis, FeatureFilter, Handle, LengthUnit, Pose, Shape};
use ecad_egui::scene3d::Projection;
use ecad_field::V3;
use ecad_field::geometry::{length, sub};
use eframe::egui::{
    self, ColorImage, Event, Key, Modifiers, PointerButton, Pos2, Ui, Vec2, ViewportCommand,
};

use crate::parts::{BOARD_1, BOARD_2, ENCLOSURE, STANDOFF};
use crate::viewer::Viewer;

/// Pixels of the pictures for each point.
pub const DENSITY: f32 = 2.0;
/// Frames that a step has to settle before the next one.
const SETTLE: u32 = 3;
/// Positions are kept in single precision, less than 100 mm away.
const NEAR: f64 = 2e-5;
/// The mounting hole of a board that goes over the standoff, in the frame of the board.
const HOLE: [f64; 2] = [14.15, 7.7];

type Check = Result<(), String>;
/// Something that is worked out from the view when it is its turn.
type Seen<T> = Box<dyn FnOnce(&Viewer) -> Option<T>>;

enum Act {
    Do(Box<dyn FnOnce(&mut Viewer) -> Check>),
    /// Moves the pointer to a place.
    To(Seen<Pos2>),
    /// Moves it on from where it is.
    By(Seen<Vec2>),
    Button(bool),
    Press(Key),
    Shot(&'static str),
}

/// What is printed at the end, or the step that failed.
pub type Outcome = Result<String, String>;

/// The example, led through the tour.
pub struct Tour {
    viewer: Viewer,
    folder: PathBuf,
    acts: VecDeque<Act>,
    count: usize,
    frames: u32,
    pointer: Pos2,
    waiting: Option<&'static str>,
    saved: Vec<PathBuf>,
    done: Sender<Outcome>,
    pictures: (Sender<Arc<ColorImage>>, Receiver<Arc<ColorImage>>),
}

fn seen(viewer: &Viewer, p: V3) -> Option<Pos2> {
    viewer.view.project(p.map(|v| v as f32))
}

fn pose(viewer: &Viewer, instance: u32) -> Pose {
    let shown = viewer.view.data().instance_pose(instance);
    shown.unwrap_or_default()
}

fn expect(is_so: bool, what: impl FnOnce() -> String) -> Check {
    is_so.then_some(()).ok_or_else(what)
}

fn same(name: &str, is: V3, wanted: V3) -> Check {
    expect(length(sub(is, wanted)) < NEAR, || {
        format!("{name} is {is:?}, not {wanted:?}")
    })
}

/// The way on the screen of `mm` along an axis from the pivot of the selected part.
fn way(viewer: &Viewer, axis: Axis, mm: f64) -> Option<Vec2> {
    let pivot = viewer.view.pivot(viewer.view.selected_instance()?)?;
    let mut to = pivot;
    to[axis.index()] += mm;
    Some(seen(viewer, to)? - seen(viewer, pivot)?)
}

/// The way on the screen from a handle to a place farther around the pivot.
fn around(viewer: &Viewer, handle: Handle) -> Option<Vec2> {
    let pivot = viewer.view.pivot(viewer.view.selected_instance()?)?;
    let out = viewer.view.handle_position(handle)? - seen(viewer, pivot)?;
    Some(egui::emath::Rot2::from_angle(0.4) * out - out)
}

/// The acts, written down one after the other.
#[derive(Default)]
struct Script(VecDeque<Act>);

impl Script {
    fn run(&mut self, act: impl FnOnce(&mut Viewer) -> Check + 'static) {
        self.0.push_back(Act::Do(Box::new(act)));
    }

    fn to(&mut self, place: impl FnOnce(&Viewer) -> Option<Pos2> + 'static) {
        self.0.push_back(Act::To(Box::new(place)));
    }

    fn by(&mut self, way: impl FnOnce(&Viewer) -> Option<Vec2> + 'static) {
        self.0.push_back(Act::By(Box::new(way)));
    }

    fn shot(&mut self, name: &'static str) {
        self.0.push_back(Act::Shot(name));
    }

    fn press(&mut self) {
        self.0.push_back(Act::Button(true));
    }

    fn release(&mut self) {
        self.0.push_back(Act::Button(false));
    }

    /// A click on a point given in the frame of an instance.
    fn click(&mut self, instance: u32, own: V3) {
        self.to(move |v| {
            let place = pose(v, instance).transform().ok()?;
            seen(v, place.point(own))
        });
        self.press();
        self.release();
    }

    fn select(&mut self, instance: u32) {
        self.run(move |v| {
            let done = v.view.select_instance(Some(instance));
            done.map_err(|e| e.to_string())
        });
    }

    fn take(&mut self, handle: Handle) {
        self.to(move |v| v.view.handle_position(handle));
        self.press();
    }

    /// Drags an arrow until the part has moved by `mm`.
    fn drag(&mut self, axis: Axis, mm: f64) {
        self.take(Handle::Move(axis));
        self.by(move |v| way(v, axis, mm));
    }

    /// Every handle moves the part a little, Escape puts it back, and a second drag stays.
    fn handles(&mut self, instance: u32) {
        for handle in Handle::ALL {
            for is_kept in [false, true] {
                self.take(handle);
                self.by(move |v| match handle {
                    Handle::Move(axis) => way(v, axis, 3.0),
                    Handle::Turn(_) => around(v, handle),
                });
                self.run(move |v| {
                    let drag = v.view.drag_state();
                    let moved = drag.filter(|d| d.handle == handle && d.travel != 0.0);
                    expect(moved.is_some(), || format!("{handle:?} gave {drag:?}"))
                });
                if !is_kept {
                    self.0.push_back(Act::Press(Key::Escape));
                }
                self.release();
                self.run(move |v| {
                    let known = v.document.part(instance).map(|p| p.pose);
                    let shown = pose(v, instance);
                    expect(known == Some(shown), || {
                        format!("after {handle:?} the document has {known:?}, the view {shown:?}")
                    })?;
                    expect((v.document.undoable() == 1) == is_kept, || {
                        format!("{handle:?} made {} steps", v.document.undoable())
                    })?;
                    v.undo();
                    Ok(())
                });
            }
        }
    }

    fn all() -> VecDeque<Act> {
        let mut s = Self::default();
        let first = Rc::new(Cell::new(0));
        let uploaded = Rc::clone(&first);
        s.shot("start");
        s.run(move |v| {
            first.set(v.view.uploads().geometry);
            Ok(())
        });
        s.click(BOARD_2, [-5.0, 8.0, 0.8]);
        s.run(|v| {
            let selected = v.view.selected_instance();
            expect(selected == Some(BOARD_2), || {
                format!("{selected:?} was selected")
            })
        });
        s.shot("selected");
        for projection in [Projection::Perspective, Projection::Parallel] {
            s.run(move |v| {
                v.view.camera.projection = projection;
                Ok(())
            });
            s.handles(BOARD_2);
        }
        s.shot("orthographic");
        // Along X, so that its arrow points at the eye.
        let before = Rc::new(Cell::new(None));
        let camera = Rc::clone(&before);
        s.run(move |v| {
            before.set(Some(v.view.camera));
            v.view.camera.projection = Projection::Perspective;
            v.view.camera.yaw = 4.0;
            v.view.camera.pitch = 3.0;
            Ok(())
        });
        s.shot("end-on");
        s.run(move |v| {
            v.view.camera = camera.take().unwrap_or(v.view.camera);
            v.view.camera.projection = Projection::Perspective;
            v.set_pose(BOARD_2, Pose::at([12.7, 20.0, 0.0]));
            v.view.assembly.unit = LengthUnit::Mil;
            Ok(())
        });
        s.drag(Axis::X, 2.54);
        s.run(|v| {
            let x = pose(v, BOARD_2).position[0];
            let text = v.view.assembly.unit.text(x);
            expect(text == "600 mil", || format!("one step gives {text}"))
        });
        s.shot("dragging");
        s.release();
        s.run(|v| {
            let first = pose(v, BOARD_1).position;
            same("the other copy", first, [-20.0, 20.0, 0.0])?;
            v.view.assembly.unit = LengthUnit::Mm;
            v.lock(ENCLOSURE, true);
            v.set_pose(BOARD_2, Pose::at([24.0, 20.0, 0.0]));
            Ok(())
        });
        // The standoff goes where a hole of the board will be: by hand along X, then typed.
        s.select(STANDOFF);
        s.drag(Axis::X, -18.0);
        s.release();
        s.run(|v| {
            let mut to = pose(v, STANDOFF);
            // Whole steps from where it was, about as many as the pointer went.
            let x = to.position[0];
            expect(x.fract() == 0.0 && (x - 14.0).abs() < 3.0, || {
                format!("the standoff was dragged to {x}")
            })?;
            to.position = [HOLE[0], -16.0 + HOLE[1], 0.0];
            v.set_pose(STANDOFF, to);
            Ok(())
        });
        // The board is taken out of its plane first, so that aligning has something to do.
        s.select(BOARD_1);
        s.run(|v| {
            v.set_pose(
                BOARD_1,
                Pose {
                    position: [-20.0, 20.0, 12.0],
                    rotation: [205.0, 0.0, 0.0],
                },
            );
            v.view.assembly.filter = FeatureFilter::Faces;
            v.view.begin_align().map_err(|e| e.to_string())
        });
        s.click(BOARD_1, [-8.0, -5.0, -0.8]);
        s.run(|v| step(v, AlignStep::Target));
        // On the ring between the bore and the outside.
        s.to(|v| {
            let place = pose(v, STANDOFF).transform().ok()?;
            seen(v, place.point([-1.3, -1.3, 5.0]))
        });
        s.shot("choosing");
        s.press();
        s.release();
        s.run(|v| step(v, AlignStep::Ready));
        s.shot("proposed");
        s.run(|v| {
            v.view.apply_align().map_err(|e| e.to_string())?;
            Ok(())
        });
        s.run(|v| {
            let bottom = pose(v, BOARD_1).transform().map_err(|e| e.to_string())?;
            let normal = bottom.direction([0.0, 0.0, -1.0]);
            same("the way the bottom faces", normal, [0.0, 0.0, -1.0])?;
            let z = bottom.point([0.0, 0.0, -0.8])[2];
            same("the height of the bottom", [0.0, 0.0, z], [0.0, 0.0, 5.0])?;
            v.view.assembly.filter = FeatureFilter::Edges;
            v.view.begin_align().map_err(|e| e.to_string())
        });
        s.click(BOARD_1, [HOLE[0] - 1.1, HOLE[1], 0.8]);
        s.run(|v| step(v, AlignStep::Target));
        s.click(STANDOFF, [0.0, -1.1, 5.0]);
        s.run(|v| {
            step(v, AlignStep::Ready)?;
            let state = v.view.align_state();
            let target = state.and_then(|s| s.target).map(|t| t.shape);
            expect(matches!(target, Some(Shape::Circle { .. })), || {
                format!("the target is {target:?}")
            })
        });
        s.shot("hole");
        s.run(|v| {
            v.view.apply_align().map_err(|e| e.to_string())?;
            let place = pose(v, BOARD_1).transform().map_err(|e| e.to_string())?;
            let hole = place.point([HOLE[0], HOLE[1], -0.8]);
            let post = pose(v, STANDOFF).position;
            same("the hole", hole, [post[0], post[1], 5.0])
        });
        s.shot("seated");
        s.run(move |v| {
            let (before, now) = (uploaded.get(), v.view.uploads().geometry);
            expect(before > 0 && now == before, || {
                format!("{before} bytes of geometry were uploaded at first and {now} in the end")
            })
        });
        s.0
    }
}

fn step(viewer: &mut Viewer, wanted: AlignStep) -> Check {
    let state = viewer.view.align_state();
    expect(state.is_some_and(|s| s.step == wanted), || {
        format!("{wanted:?} was expected in {state:?}")
    })
}

fn write(path: &Path, image: &ColorImage) -> Result<(), Box<dyn std::error::Error>> {
    let [width, height] = image.resolution();
    let picture = ecad_raster::Image {
        width: width.try_into()?,
        height: height.try_into()?,
        rgba: image.as_raw().to_vec(),
    };
    Ok(std::fs::write(path, picture.to_png()?)?)
}

impl Tour {
    /// A tour that saves into `folder`, which has to exist. The outcome is sent as the window closes.
    pub fn new(viewer: Viewer, folder: PathBuf) -> (Self, Receiver<Outcome>) {
        let (done, outcome) = channel();
        let acts = Script::all();
        let tour = Self {
            viewer,
            folder,
            count: acts.len(),
            acts,
            frames: 0,
            pointer: Pos2::ZERO,
            waiting: None,
            saved: Vec::new(),
            done,
            pictures: channel(),
        };
        (tour, outcome)
    }

    /// Takes the next act, if it is one of the pointer or a key, and makes its events.
    fn events(&mut self) -> Result<Vec<Event>, String> {
        let is_input = |act: &mut Act| !matches!(act, Act::Do(_) | Act::Shot(_));
        if self.frames < SETTLE || self.waiting.is_some() {
            return Ok(Vec::new());
        }
        let Some(act) = self.acts.pop_front_if(is_input) else {
            return Ok(Vec::new());
        };
        self.frames = 0;
        let place = match act {
            Act::To(place) => place(&self.viewer),
            Act::By(way) => way(&self.viewer).map(|w| self.pointer + w),
            Act::Button(pressed) => {
                return Ok(vec![Event::PointerButton {
                    pos: self.pointer,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                }]);
            }
            Act::Press(key) => {
                let event = |pressed| Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                };
                return Ok(vec![event(true), event(false)]);
            }
            Act::Do(_) | Act::Shot(_) => return Ok(Vec::new()),
        };
        self.pointer = place.ok_or("there is no such place in the view")?;
        Ok(vec![Event::PointerMoved(self.pointer)])
    }

    /// Takes the next act when it is a call or a picture, and the picture that has arrived.
    fn act(&mut self, ctx: &egui::Context) -> Check {
        if let Ok(image) = self.pictures.1.try_recv()
            && let Some(name) = self.waiting.take()
        {
            let path = self.folder.join(name).with_extension("png");
            write(&path, &image).map_err(|e| format!("{}: {e}", path.display()))?;
            self.saved.push(path);
        }
        if self.frames < SETTLE || self.waiting.is_some() {
            self.frames += 1;
            return Ok(());
        }
        let is_call = |act: &mut Act| matches!(act, Act::Do(_) | Act::Shot(_));
        match self.acts.pop_front_if(is_call) {
            Some(Act::Do(call)) => {
                self.frames = 0;
                call(&mut self.viewer)
            }
            Some(Act::Shot(name)) => {
                self.waiting = Some(name);
                let taken = self.pictures.0.clone();
                ctx.request_screenshot(move |image| {
                    // The tour is gone when the window was closed meanwhile.
                    let _ = taken.send(image);
                });
                Ok(())
            }
            Some(Act::To(_) | Act::By(_) | Act::Button(_) | Act::Press(_)) | None => Ok(()),
        }
    }

    fn finish(&mut self, ctx: &egui::Context, outcome: Outcome) {
        self.acts.clear();
        // Without a receiver nobody waits for the outcome.
        let _ = self.done.send(outcome);
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn fail(&mut self, ctx: &egui::Context, error: &str) {
        let at = self.count - self.acts.len();
        self.finish(ctx, Err(format!("act {at} of {}: {error}", self.count)));
    }
}

impl eframe::App for Tour {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        // No other pointer than its own.
        input.events.clear();
        input.focused = true;
        match self.events() {
            Ok(events) => input.events.extend(events),
            Err(error) => self.fail(ctx, &error),
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ctx.set_pixels_per_point(DENSITY);
        self.viewer.show(ui);
        let was_busy = !self.acts.is_empty() || self.waiting.is_some();
        if let Err(error) = self.act(&ctx) {
            self.fail(&ctx, &error);
        } else if was_busy && self.acts.is_empty() && self.waiting.is_none() {
            let saved = self
                .saved
                .iter()
                .map(|path| format!("{}\n", path.display()));
            let report = format!(
                "{}{} acts, all as expected\n",
                saved.collect::<String>(),
                self.count
            );
            self.finish(&ctx, Ok(report));
        }
        ctx.request_repaint();
    }
}
