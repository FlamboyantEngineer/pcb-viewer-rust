//! The frames of the field on their way to the views, and the view kept as text.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use ecad_egui::field::FieldLayer;
use ecad_egui::review::{
    Difference, FrameRequest, FrameSequence, FrameState, NotRestored, Prefetch, ReviewState, Seeds,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dView};
use ecad_egui::section::SectionPlane;
use ecad_field::{FieldError, FrameId, FrameMatch, Stated, Ticket};
use eframe::egui;

use crate::fields::Field;
use crate::heatmap::{Bodies, heatmap, limit_of_all_frames};
use crate::state::{Compare, Covered, Cuts, Sampled, State};
use crate::vectors;

/// Frames for each second.
const RATE: f64 = 12.0;

/// What a frame is made from, beside its place in the sequence.
#[derive(Debug, Clone, PartialEq)]
struct From {
    field: Field,
    on: Covered,
    gaps: bool,
    isolines: bool,
    range: Option<[f32; 2]>,
    compare: Compare,
}

/// What the views get for one frame.
#[derive(Debug)]
pub(crate) struct Loaded {
    pub a: Arc<FieldLayer>,
    /// The echo, while it is compared.
    pub b: Option<Arc<FieldLayer>>,
    /// The field less the echo, or why there is none.
    pub difference: Option<Result<Difference, String>>,
}

impl Loaded {
    /// The same in another frame, from the cycles of the field and the echo. `None` for a field that
    /// does not swing.
    fn turned(&self, frame: &FrameId) -> Option<Self> {
        let turn = |l: &FieldLayer| l.turned(frame).ok().map(Arc::new);
        if let Some(Ok(difference)) = &self.difference {
            let made = difference.turned(frame).ok()?;
            let [a, b] = made.fields().clone();
            return Some(Self {
                a,
                b: Some(b),
                difference: Some(Ok(made)),
            });
        }
        Some(Self {
            a: turn(&self.a)?,
            b: match &self.b {
                Some(b) => Some(turn(b)?),
                None => None,
            },
            difference: match &self.difference {
                Some(Err(why)) => Some(Err(why.clone())),
                Some(Ok(_)) | None => None,
            },
        })
    }

    /// The layer of the first 3D view and the 2D view.
    pub fn first(&self, compare: Compare) -> Option<Arc<FieldLayer>> {
        match (compare, &self.difference) {
            (Compare::Difference, Some(made)) => made.as_ref().ok().map(|d| Arc::clone(d.layer())),
            _ => Some(Arc::clone(&self.a)),
        }
    }

    fn bytes(&self) -> usize {
        let layers = [Some(&self.a), self.b.as_ref()].into_iter().flatten();
        // A number and its validity for each sample, once more for the difference.
        let samples: usize = layers.map(|l| l.stats().valid * 5).sum();
        samples + samples / 2
    }
}

/// Makes the layers of one frame. It runs beside the drawing.
fn load(scene: &Scene3dData, state: &State, bodies: &Bodies) -> Result<Loaded, FieldError> {
    let a = Arc::new(heatmap(scene, state, bodies)?.ok_or(FieldError::Size)?);
    if state.compare == Compare::Off {
        return Ok(Loaded {
            a,
            b: None,
            difference: None,
        });
    }
    let echo = State {
        field: Some(Field::Echo),
        ..state.clone()
    };
    let b = Arc::new(heatmap(scene, &echo, bodies)?.ok_or(FieldError::Size)?);
    // The host knows these. A formula of millimetres or degrees is another quantity than the echo.
    let stated = Stated {
        same_quantity: matches!(state.field, Some(Field::Wave | Field::Echo)),
        registered: true,
        frames: FrameMatch::default(),
    };
    let made = Difference::new(scene, &a, &b, stated, 1e-9).map_err(|e| e.to_string());
    // The same bounds in every frame.
    let made = made.and_then(|d| d.with_limit(1.0).map_err(|e| e.to_string()));
    Ok(Loaded {
        a,
        b: Some(b),
        difference: Some(made),
    })
}

/// Whether a field goes through [`Frames`]: one that has several, or is compared.
pub(crate) fn has_frames(state: &State) -> bool {
    let several = matches!(state.field, Some(Field::Wave | Field::Echo));
    several || state.field.is_some() && state.compare != Compare::Off
}

type Answer = Result<Loaded, FieldError>;

/// The sequence of the field shown and its loading, one frame at a time.
#[derive(Debug, Default)]
pub(crate) struct Frames {
    from: Option<From>,
    pub sequence: Option<FrameSequence<Arc<Loaded>>>,
    limit: Option<f32>,
    pub bodies: Bodies,
    waiting: Vec<FrameRequest>,
    busy: Option<(Ticket, Receiver<Answer>)>,
    /// The first frame that was made, which all others follow from when the field swings.
    first: Option<Arc<Loaded>>,
    /// The instant shown, when it lies between two frames.
    between: Option<Arc<Loaded>>,
}

impl Frames {
    /// Follows the state, takes in what was loaded and starts what is wanted next. The state follows
    /// the sequence while it plays.
    pub fn update(&mut self, ctx: &egui::Context, scene: &Arc<Scene3dData>, state: &mut State) {
        let Some(field) = state.field.filter(|_| has_frames(state)) else {
            *self = Self {
                limit: self.limit,
                bodies: self.bodies.clone(),
                ..Self::default()
            };
            state.play = false;
            return;
        };
        let from = From {
            field,
            on: state.on,
            gaps: state.gaps,
            isolines: state.isolines,
            range: state.range,
            compare: state.compare,
        };
        if self.from.as_ref() != Some(&from) {
            let made = FrameSequence::new(field.frames(), RATE, Prefetch::default());
            debug_assert!(made.is_ok(), "{made:?}");
            // What is still being made for the old field has no ticket in this one.
            self.sequence = made.ok();
            self.waiting.clear();
            (self.first, self.between) = (None, None);
            self.from = Some(from);
        }
        if self.limit.is_none() {
            self.limit = limit_of_all_frames(scene);
        }
        let Some(sequence) = &mut self.sequence else {
            return;
        };
        let last = sequence.frames().len() - 1;
        let wanted = sequence.frames().get(state.frame.min(last)).copied();
        if let Some(frame) = wanted.filter(|f| *f != sequence.current()) {
            let there = sequence.select(&frame);
            debug_assert!(there.is_ok(), "{there:?}");
        }
        if state.play != sequence.playback().is_playing() {
            sequence.control(|p| if state.play { p.play() } else { p.pause() });
        }

        if let Some((ticket, answer)) = &self.busy {
            let ticket = *ticket;
            match answer.try_recv() {
                Ok(made) => {
                    self.busy = None;
                    match made {
                        Ok(made) => {
                            let bytes = made.bytes();
                            let made = Arc::new(made);
                            if sequence.accept(ticket, Arc::clone(&made), bytes) {
                                let first = self.first.get_or_insert(made);
                                // What swings is known at every instant, not at its frames only.
                                let swings = first.turned(&crate::fields::frame(0)).is_some();
                                sequence.control(|p| p.smooth = swings);
                            }
                        }
                        Err(_) => sequence.fail(ticket),
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.busy = None;
                    sequence.fail(ticket);
                }
            }
        }
        let asked = sequence.update(ctx);
        self.waiting.extend(asked);
        self.waiting.retain(|w| sequence.is_open(w.ticket));
        if let Some(first) = &self.first {
            // Another moment costs no work and no memory of its own.
            self.waiting.retain(|w| match first.turned(&w.frame) {
                Some(made) => !sequence.accept(w.ticket, Arc::new(made), 0),
                None => true,
            });
        }
        let moment = sequence.moment();
        self.between = match &self.first {
            Some(_) if moment == sequence.current() => None,
            Some(first)
                if self
                    .between
                    .as_ref()
                    .is_none_or(|b| b.a.info().frame != moment) =>
            {
                first.turned(&moment).map(Arc::new)
            }
            _ => self.between.take(),
        };
        let current = sequence.current().index;
        state.frame = current;
        state.play = sequence.playback().is_playing();
        if let Some(phase) = moment.phase {
            // The arrows turn with the wave.
            state.phase = phase as f32;
        }
        if self.busy.is_none() {
            // The one that is needed first.
            let ahead = |w: &FrameRequest| (w.frame.index + last + 1 - current) % (last + 1);
            let next = (0..self.waiting.len()).min_by_key(|&i| ahead(&self.waiting[i]));
            if let Some(next) = next.map(|i| self.waiting.swap_remove(i)) {
                self.start(ctx, scene, state, next);
            }
        }
    }

    fn start(
        &mut self,
        ctx: &egui::Context,
        scene: &Arc<Scene3dData>,
        state: &State,
        next: FrameRequest,
    ) {
        let limit = self.limit.filter(|_| state.range.is_none());
        let of = State {
            frame: next.frame.index,
            // One scale for all frames and both fields, from their statistics together.
            range: match state.field {
                Some(Field::Wave | Field::Echo) => limit.map(|l| [-l, l]).or(state.range),
                _ => state.range,
            },
            ..state.clone()
        };
        let bodies = self.bodies.clone();
        let (done, answer) = channel();
        let (scene, waiting) = (Arc::clone(scene), ctx.clone());
        let run = Arc::new(move || {
            // The receiver is gone when the field was changed meanwhile.
            if done.send(load(&scene, &of, &bodies)).is_ok() {
                waiting.request_repaint();
            }
        });
        let beside = Arc::clone(&run);
        // The web has no threads and says so here. A frame is then made between two paints.
        let thread = std::thread::Builder::new().name("frames".into());
        if thread.spawn(move || beside()).is_err() {
            run();
        }
        self.busy = Some((next.ticket, answer));
    }

    /// The layers of the instant shown, once they are there.
    pub fn loaded(&mut self) -> Option<Arc<Loaded>> {
        if let Some(between) = &self.between {
            return Some(Arc::clone(between));
        }
        match self.sequence.as_mut()?.state() {
            FrameState::Ready(loaded) => Some(Arc::clone(loaded)),
            FrameState::Loading | FrameState::Unavailable => None,
        }
    }
}

/// The view as text: what it has, with the frame and the seeds.
pub(crate) fn save(view: &Scene3dView, frames: &Frames, state: &State) -> String {
    let mut saved = ReviewState::of(view);
    saved.frame = frames.sequence.as_ref().map(FrameSequence::current);
    if state.lines.is_some() {
        saved.seeds = vectors::saved_seeds(state).into_iter().collect();
    }
    saved.to_string()
}

/// Reads a text made by [`save`] into the state, which the layers are then made from. Gives what is
/// still to be applied to the view when they are there, and what was not understood.
pub(crate) fn read(text: &str, state: &mut State) -> (ReviewState, Vec<String>) {
    let (saved, unknown) = ReviewState::parse(text);
    let mut lost: Vec<String> = unknown;
    let shown = saved.layers.first().and_then(|layer| {
        let alone = Field::ALL.map(|f| (f, Compare::Off, f.key().to_owned()));
        let less = Field::ALL.map(|f| {
            let name = format!("{} − {}", f.key(), Field::Echo.key());
            (f, Compare::Difference, name)
        });
        let mut all = alone.into_iter().chain(less);
        all.find(|(.., name)| *name == layer.id)
    });
    match shown {
        // The pair is a matter of the window, which stays.
        Some((field, Compare::Off, _)) if state.compare == Compare::Pair => {
            state.field = Some(field);
        }
        Some((field, compare, _)) => (state.field, state.compare) = (Some(field), compare),
        None => state.field = None,
    }
    state.frame = saved.frame.map_or(0, |f| f.index);
    if let Some(frame) = saved.frame {
        let known = state.field.is_some_and(|f| f.frames().contains(&frame));
        if !known {
            lost.push(format!("there is no frame {}", frame.exact()));
        }
    }
    let clip = saved.clip.as_ref();
    let plane = |i: usize| clip.and_then(|c| c.planes.get(i));
    state.cut = plane(0).map(SectionPlane::of);
    state.slab = (plane(0).zip(plane(1))).map(|(a, b)| -a.distance(b.origin()));
    state.cuts = match clip.map(|c| c.only.is_some()) {
        Some(true) => Cuts::Lid,
        Some(false) | None => Cuts::All,
    };
    state.plane = match saved.planes.first() {
        None => Sampled::Off,
        Some(p) if plane(0) == Some(&p.plane) => Sampled::Linked,
        Some(p) => Sampled::Own(SectionPlane::of(&p.plane)),
    };
    state.around = saved.around;
    state.probe = saved.pins.first().map(|p| p.world);
    if let Some(seeds) = saved.seeds.first() {
        state.seeds = match seeds {
            Seeds::Points(points) => {
                state.probe = points.first().copied().or(state.probe);
                crate::Seeds::Click
            }
            Seeds::Line { .. } => crate::Seeds::Line,
            Seeds::Plane { .. } => crate::Seeds::Plane,
            Seeds::Grid { .. } => crate::Seeds::Copper,
        };
    }
    (saved, lost)
}

/// Messages about what a view did not have.
pub(crate) fn told(lost: &[NotRestored]) -> Vec<String> {
    lost.iter().map(ToString::to_string).collect()
}
