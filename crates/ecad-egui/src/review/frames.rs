//! A sequence of frames: which one is shown, which are loaded, and the controls for it.

use std::sync::Arc;
use std::time::Duration;

use ecad_field::{FieldError, FrameCache, FrameId, LoopMode, Playback, Ticket};
use egui::cache::ComputerMut;
use egui::{Align2, Color32, ComboBox, FontId, Rect, Slider, Ui, vec2};

use crate::words::{PlayWord as Word, say};

/// How much of a sequence is loaded ahead and kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefetch {
    /// Frames asked for after the current one, in the order playing reaches them.
    pub ahead: usize,
    /// Most frames kept. More than `ahead + 1` also keeps some that were shown before.
    pub frames: usize,
    /// Most bytes kept, as the host counts them.
    pub bytes: usize,
}

impl Default for Prefetch {
    /// 4 frames ahead, 64 frames and 256 MiB at most, so that a short sequence is loaded once.
    fn default() -> Self {
        Self {
            ahead: 4,
            frames: 64,
            bytes: 256 << 20,
        }
    }
}

/// A frame to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameRequest {
    /// Goes back with the answer.
    pub ticket: Ticket,
    /// The frame.
    pub frame: FrameId,
}

/// What there is of the current frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameState<'a, T> {
    /// It is here.
    Ready(&'a T),
    /// It is on its way. There is nothing to show under its name yet.
    Loading,
    /// It could not be loaded or is larger than all that may be kept.
    Unavailable,
}

/// What makes the value of any instant.
type Make<T> = dyn Fn(&FrameId) -> Option<T> + Send + Sync;

/// A field that is known at every instant, so that nothing more is loaded.
#[derive(Clone)]
struct Turning<T> {
    make: Arc<Make<T>>,
    /// The last instant asked for, made once however long it stands still.
    now: Option<(FrameId, T)>,
}

impl<T: std::fmt::Debug> std::fmt::Debug for Turning<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Turning")
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

/// The frames of a field, or of several that go together, played and loaded around the current one.
/// `T` is what the host shows for one frame, such as an `Arc<FieldLayer>`.
///
/// The name of the current frame and its values always go together. While playing, a frame stays
/// until the next is here. One that is chosen by hand is current at once, and
/// [`FrameState::Loading`] until it is here.
///
/// Of a field that swings one frame is enough: [`Self::accept_cycle`] and [`Self::of_cycle`] take what
/// makes any instant of it, and [`Self::state`] then has the value of [`Self::moment`].
///
/// ```
/// use ecad_egui::review::{FrameSequence, FrameState, Prefetch};
/// use ecad_field::FrameId;
///
/// let ctx = egui::Context::default();
/// let frames: Vec<_> = (0..8)
///     .map(|index| FrameId { index, phase: Some(index as f64 * 45.0), ..FrameId::default() })
///     .collect();
/// let mut sequence = FrameSequence::new(frames, 10.0, Prefetch::default())?;
/// // In every frame of the window, with the loading on a thread:
/// for wanted in sequence.update(&ctx) {
///     let values = vec![wanted.frame.index as f32; 100];
///     sequence.accept(wanted.ticket, values, 400);
/// }
/// assert!(matches!(sequence.state(), FrameState::Ready(v) if v[0] == 0.0));
/// sequence.select(&FrameId { index: 6, phase: Some(270.0), ..FrameId::default() })?;
/// assert_eq!(sequence.state(), FrameState::Loading);
/// # Ok::<(), ecad_field::FieldError>(())
/// ```
#[derive(Debug, Clone)]
pub struct FrameSequence<T> {
    frames: Arc<[FrameId]>,
    playback: Playback,
    /// Where playing goes as soon as that frame is here.
    next: Option<Playback>,
    /// When time last passed, on the clock of [`Self::advance`].
    last: Option<f64>,
    ahead: usize,
    cache: FrameCache<T>,
    /// In place of the cache, once it is known.
    cycle: Option<Turning<T>>,
    /// Since when a view has seen it wait, on the clock of egui.
    waits_since: Option<f64>,
}

impl<T> FrameSequence<T> {
    /// Paused at the first of `frames`, at `rate` frames per second.
    ///
    /// # Errors
    /// [`FieldError::Size`] without a frame or without room for one, [`FieldError::Index`] when the
    /// index of a frame is not its place in the list, [`FieldError::Range`] for a rate that is not a
    /// number above 0.
    pub fn new(
        frames: impl Into<Arc<[FrameId]>>,
        rate: f64,
        prefetch: Prefetch,
    ) -> Result<Self, FieldError> {
        let frames = frames.into();
        if let Some((_, wrong)) = frames.iter().enumerate().find(|(i, f)| f.index != *i) {
            return Err(FieldError::Index {
                index: wrong.index,
                len: frames.len(),
            });
        }
        Ok(Self {
            playback: Playback::new(frames.len(), rate)?,
            waits_since: None,
            frames,
            next: None,
            last: None,
            ahead: prefetch.ahead,
            cache: FrameCache::new(prefetch.frames, prefetch.bytes)?,
            cycle: None,
        })
    }

    /// A sequence that loads nothing: `make` gives the value of any instant, as from a
    /// [`Cycle`](ecad_field::Cycle), and `None` for one that cannot be had. The playback is smooth.
    ///
    /// # Errors
    /// As [`Self::new`].
    pub fn of_cycle(
        frames: impl Into<Arc<[FrameId]>>,
        rate: f64,
        make: impl Fn(&FrameId) -> Option<T> + Send + Sync + 'static,
    ) -> Result<Self, FieldError> {
        let mut made = Self::new(frames, rate, Prefetch::default())?;
        made.cycle = Some(Turning {
            make: Arc::new(make),
            now: None,
        });
        made.playback.smooth = true;
        Ok(made)
    }

    /// Every frame.
    pub fn frames(&self) -> &[FrameId] {
        &self.frames
    }

    /// The frame shown. It belongs in the [`SnapshotKey`](ecad_field::SnapshotKey) that arrows and
    /// lines are given to a view with, so that those of another frame are left out.
    pub fn current(&self) -> FrameId {
        self.frames
            .get(self.playback.current())
            .copied()
            .unwrap_or_default()
    }

    /// The instant to show, by [`Playback::moment`]: [`Self::current`] unless the playback is smooth.
    /// [`Self::state`] has the value of it after [`Self::accept_cycle`]. A host that makes the instants
    /// itself makes this one.
    pub fn moment(&self) -> FrameId {
        self.playback.moment(&self.frames)
    }

    /// What there is of [`Self::current`], or of [`Self::moment`] when any instant can be made. That is
    /// done here, once for each moment.
    pub fn state(&mut self) -> FrameState<'_, T> {
        if let Some(cycle) = &mut self.cycle {
            let moment = self.playback.moment(&self.frames);
            if cycle.now.as_ref().is_none_or(|(made, _)| *made != moment) {
                cycle.now = (cycle.make)(&moment).map(|value| (moment, value));
            }
            let now = cycle.now.as_ref();
            return now.map_or(FrameState::Unavailable, |(_, v)| FrameState::Ready(v));
        }
        let index = self.playback.current();
        let refused = self.cache.is_refused(index);
        match self.cache.get(index) {
            Some(value) => FrameState::Ready(value),
            None if refused => FrameState::Unavailable,
            None => FrameState::Loading,
        }
    }

    /// The speed, the loop mode and whether it plays.
    pub fn playback(&self) -> &Playback {
        &self.playback
    }

    /// Changes the frame, the speed, the loop mode or whether it plays.
    pub fn control<R>(&mut self, change: impl FnOnce(&mut Playback) -> R) -> R {
        let before = self.playback.clone();
        let result = change(&mut self.playback);
        if self.playback != before {
            // Where it was going follows from what it was.
            self.next = None;
        }
        result
    }

    /// Shows the frame with exactly these parts.
    ///
    /// # Errors
    /// [`FieldError::Index`] when the sequence has no such frame.
    pub fn select(&mut self, frame: &FrameId) -> Result<(), FieldError> {
        if self.frames.get(frame.index) != Some(frame) {
            return Err(FieldError::Index {
                index: frame.index,
                len: self.frames.len(),
            });
        }
        self.control(|p| p.select(frame.index))
    }

    /// Lets time pass while playing and says what to load now, the most urgent first. Call it in
    /// every frame of the window. Only while playing it asks for another one, at the time the next
    /// frame is due, or at once when the playback is smooth; while playing waits for a frame it asks for none.
    pub fn update(&mut self, ctx: &egui::Context) -> Vec<FrameRequest> {
        let (requests, next) = self.advance(ctx.input(|i| i.time));
        if let Some(left) = next {
            ctx.request_repaint_after(left);
        }
        requests
    }

    /// [`Self::update`] on a clock of the host, for one without egui or without a window: `now` is in seconds from any
    /// start. Gives what to load, and how long from now the next frame is due, which is `None` while nothing plays
    /// or playing waits for a frame.
    pub fn advance(&mut self, now: f64) -> (Vec<FrameRequest>, Option<Duration>) {
        self.pass(now);
        let left = self.last.and_then(|_| self.playback.until_next());
        let due = left.map(|left| Duration::try_from_secs_f64(left).unwrap_or(Duration::MAX));
        (self.wanted(), due)
    }

    fn wanted(&mut self) -> Vec<FrameRequest> {
        if self.cycle.is_some() {
            return Vec::new();
        }
        let current = self.playback.current();
        let aim = self.next.as_ref().unwrap_or(&self.playback);
        let mut wanted = aim.wanted(self.ahead.saturating_add(1));
        if self.next.is_some() {
            // Still shown.
            wanted.retain(|i| *i != current);
            wanted.insert(1.min(wanted.len()), current);
        }
        let frames = &self.frames;
        let tickets = self.cache.plan(&wanted).into_iter();
        let requests = tickets.filter_map(|ticket| {
            Some(FrameRequest {
                ticket,
                frame: *frames.get(ticket.index())?,
            })
        });
        requests.collect()
    }

    fn is_answered(&self, index: usize) -> bool {
        self.cycle.is_some() || self.cache.contains(index) || self.cache.is_refused(index)
    }

    fn pass(&mut self, now: f64) {
        let last = self.last.take();
        if !self.playback.is_playing() {
            self.next = None;
            return;
        }
        let next = match self.next.take() {
            Some(waiting) => waiting,
            // A frame that is still loading has not been seen, so its time has not begun.
            None if !self.is_answered(self.playback.current()) => return,
            None => {
                let mut next = self.playback.clone();
                next.advance(now - last.unwrap_or(now));
                next
            }
        };
        if self.is_answered(next.current()) {
            self.playback = next;
            self.last = Some(now);
        } else {
            self.next = Some(next);
        }
    }

    /// Whether playing stands still until a frame is here.
    pub fn is_waiting(&self) -> bool {
        let current = self.playback.current();
        self.next.is_some() || self.playback.is_playing() && !self.is_answered(current)
    }

    /// Whether the answer to a request would still be used. Ask before the loading starts, and while
    /// it takes long: requests for frames that playing or a choice has left behind are void.
    pub fn is_open(&self, ticket: Ticket) -> bool {
        self.cache.is_open(ticket)
    }

    /// Takes what was loaded, `bytes` large. Gives `false` when it was dropped: it came too late, or
    /// there is no room for it. Then ask for a repaint, as nothing here watches the loading.
    pub fn accept(&mut self, ticket: Ticket, value: T, bytes: usize) -> bool {
        self.cache.accept(ticket, value, bytes)
    }

    /// Takes the answer to a request for all frames at once, when what was loaded swings: `make` gives
    /// its value at any instant, as [`FieldLayer::turned`](crate::field::FieldLayer::turned) or
    /// [`Difference::turned`](super::Difference::turned) of it does. Every other request is void, no more
    /// are made, and the playback is smooth.
    ///
    /// Gives `false` and changes nothing when the request is void, when `make` has nothing for its
    /// frame, or when the frames are of several frequencies, as a cycle has one. The value is then one for
    /// [`Self::accept`].
    ///
    /// ```
    /// # use std::sync::Arc;
    /// # use ecad_egui::field::FieldLayer;
    /// # use ecad_egui::review::{FrameRequest, FrameSequence};
    /// fn loaded(
    ///     frames: &mut FrameSequence<Arc<FieldLayer>>,
    ///     request: FrameRequest,
    ///     layer: Arc<FieldLayer>,
    ///     bytes: usize,
    /// ) {
    ///     let first = Arc::clone(&layer);
    ///     let turned = move |frame: &_| first.turned(frame).ok().map(Arc::new);
    ///     if !frames.accept_cycle(request.ticket, turned) {
    ///         frames.accept(request.ticket, layer, bytes);
    ///     }
    /// }
    /// ```
    pub fn accept_cycle(
        &mut self,
        ticket: Ticket,
        make: impl Fn(&FrameId) -> Option<T> + Send + Sync + 'static,
    ) -> bool {
        let Some(frame) = self.frames.get(ticket.index()).copied() else {
            return false;
        };
        let one = |f: &FrameId| f.frequency == frame.frequency;
        if !self.cache.is_open(ticket) || !self.frames.iter().all(one) {
            return false;
        }
        let Some(value) = make(&frame) else {
            return false;
        };
        self.invalidate();
        self.cycle = Some(Turning {
            make: Arc::new(make),
            now: Some((frame, value)),
        });
        self.playback.smooth = true;
        true
    }

    /// Says that a request cannot be answered. Its frame is [`FrameState::Unavailable`], playing
    /// passes over it, and it is not asked for again until [`Self::retry`].
    pub fn fail(&mut self, ticket: Ticket) {
        self.cache.fail(ticket);
    }

    /// Asks again for the frames that could not be loaded.
    pub fn retry(&mut self) {
        self.cache.retry();
    }

    /// Drops every value and voids every request, as when the field is another one.
    pub fn invalidate(&mut self) {
        self.cache.invalidate();
        if self.cycle.take().is_some() {
            // Frames that are loaded one by one have nothing between them.
            self.playback.smooth = false;
        }
        self.next = None;
    }

    /// The frames kept and their size, never more than [`Prefetch`] says. None of a cycle.
    pub fn kept(&self) -> (usize, usize) {
        (self.cache.len(), self.cache.bytes())
    }

    /// [`frame_controls`] for this sequence. Returns whether something changed.
    pub fn controls(&mut self, ui: &mut Ui) -> bool {
        let frames = Arc::clone(&self.frames);
        self.control(|p| frame_controls(ui, p, &frames))
    }

    /// Writes in a corner of `view` that the frame is loading, once that takes longer than a moment,
    /// or that it is not available. It is painted over what is there, without a background, and takes
    /// no room. Returns where it is.
    pub fn paint_loading(
        &mut self,
        ui: &Ui,
        view: Rect,
        corner: Align2,
        color: Color32,
    ) -> Option<Rect> {
        let waits = self.is_waiting();
        let word = match self.state() {
            FrameState::Unavailable => {
                self.waits_since = None;
                Word::NotAvailable
            }
            FrameState::Ready(_) if !waits => {
                self.waits_since = None;
                return None;
            }
            FrameState::Ready(_) | FrameState::Loading => {
                let now = ui.input(|i| i.time);
                let left = PATIENCE - (now - *self.waits_since.get_or_insert(now));
                if left > 0.0 {
                    (ui.ctx()).request_repaint_after(Duration::from_secs_f64(left));
                    return None;
                }
                Word::Loading
            }
        };
        let at = corner.pos_in_rect(&view.shrink2(vec2(10.0, 8.0)));
        let font = FontId::proportional(14.0);
        let text = say(ui.ctx(), word);
        Some((ui.painter_at(view)).text(at, corner, text, font, color))
    }
}

/// The speeds to choose from.
const SPEEDS: [f64; 6] = [0.1, 0.25, 0.5, 1.0, 2.0, 4.0];

/// Seconds that a frame may take before a view says that it is loading. Frames that keep
/// coming one by one would make the word flicker.
const PATIENCE: f64 = 0.4;

/// Counts the characters of the longest name, which takes long for many frames.
#[derive(Default)]
struct Widest;

impl ComputerMut<(&[FrameId], bool), usize> for Widest {
    fn compute(&mut self, (frames, smooth): (&[FrameId], bool)) -> usize {
        Playback::widest_label(frames, smooth)
    }
}

/// Controls for a sequence: one frame back, play or pause, one frame on, how fast time passes, what
/// follows the last one, a slider that stops at frames only, and the name of the current frame. Pointing at the name gives it
/// with every digit. Returns whether something changed. `frames` are the names, in order. The row
/// is as wide in every frame.
pub fn frame_controls(ui: &mut Ui, playback: &mut Playback, frames: &[FrameId]) -> bool {
    let before = playback.clone();
    let widest = ui.memory_mut(|m| {
        let cache = m.caches.cache::<egui::cache::FrameCache<usize, Widest>>();
        *cache.get((frames, before.smooth))
    });
    let last = playback.frames() - 1;
    let ctx = ui.ctx().clone();
    let word = |word: Word<'_>| say(&ctx, word);
    // The lists of two rows in one place are apart.
    let row = ui.next_auto_id();
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(last > 0, |ui| {
            if ui
                .button("<")
                .on_hover_text(word(Word::FrameBack))
                .clicked()
            {
                playback.step(false);
            }
            let playing = playback.is_playing();
            let text = word(if playing { Word::Pause } else { Word::Play });
            // As wide as the longer word, so that nothing moves.
            let button = egui::Button::new(text).min_size(vec2(48.0, 0.0));
            if ui.add(button).clicked() {
                if playing {
                    playback.pause();
                } else {
                    playback.play();
                }
            }
            if ui.button(">").on_hover_text(word(Word::FrameOn)).clicked() {
                playback.step(true);
            }
            let mut speed = playback.speed();
            ComboBox::from_id_salt((row, "speed"))
                .selected_text(format!("{speed}×"))
                .width(48.0)
                .show_ui(ui, |ui| {
                    for of in SPEEDS {
                        ui.selectable_value(&mut speed, of, format!("{of}×"));
                    }
                })
                .response
                .on_hover_text(word(Word::Speed));
            // All of them are above 0.
            playback.set_speed(speed).unwrap_or_default();
            let name = |mode| word(Word::Loop(mode));
            ComboBox::from_id_salt((row, "loop"))
                .selected_text(name(playback.mode))
                .width(60.0)
                .show_ui(ui, |ui| {
                    for mode in [LoopMode::Once, LoopMode::Repeat, LoopMode::Bounce] {
                        ui.selectable_value(&mut playback.mode, mode, name(mode));
                    }
                });
            let mut index = playback.current();
            let slider = Slider::new(&mut index, 0..=last).show_value(false);
            if ui.add(slider).changed() {
                // The range of the slider holds frames only.
                playback.select(index).unwrap_or_default();
            }
        });
        if playback.current() < frames.len() {
            let frame = playback.moment(frames);
            let label = playback.moment_label(frames);
            // Padded to the longest name, so that the row does not wrap in some frames only.
            let label = format!("{label:<widest$}");
            ui.monospace(label)
                .on_hover_text(word(Word::FrameOf(&frame.exact(), last + 1)));
        }
    });
    *playback != before
}
