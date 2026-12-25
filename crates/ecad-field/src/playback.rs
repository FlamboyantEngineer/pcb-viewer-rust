//! Stepping through frames and keeping the ones near the current one. Nothing here has a clock, a
//! timer or a thread: the host says how much time went by, loads frames and brings them.

use std::collections::BTreeSet;

use crate::sample::next_version;
use crate::{FieldError, FrameId};

/// What follows the last frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LoopMode {
    /// Nothing: playing stops there.
    Once,
    /// The first frame.
    #[default]
    Repeat,
    /// The frames in reverse, then forward again.
    Bounce,
}

/// Which frame of a sequence is shown, and whether time moves it on.
#[derive(Debug, Clone, PartialEq)]
pub struct Playback {
    frames: usize,
    current: usize,
    backward: bool,
    playing: bool,
    rate: f64,
    speed: f64,
    /// The part of the current frame's time that has gone by, in 0..1.
    elapsed: f64,
    /// What follows the last frame.
    pub mode: LoopMode,
    /// Whether the host can show any instant between two frames, which [`Self::moment`] then names.
    /// Without it a frame stands still until the next.
    pub smooth: bool,
}

impl Playback {
    /// Paused at the first of `frames`, at `rate` frames per second.
    ///
    /// # Errors
    /// [`FieldError::Size`] without a frame, [`FieldError::Range`] for a rate that is not a number
    /// above 0.
    pub fn new(frames: usize, rate: f64) -> Result<Self, FieldError> {
        if frames == 0 {
            return Err(FieldError::Size);
        }
        let mut playback = Self {
            frames,
            current: 0,
            backward: false,
            playing: false,
            rate: 1.0,
            speed: 1.0,
            elapsed: 0.0,
            mode: LoopMode::default(),
            smooth: false,
        };
        playback.set_rate(rate)?;
        Ok(playback)
    }

    /// Number of frames.
    #[must_use]
    pub fn frames(&self) -> usize {
        self.frames
    }

    /// The frame to show.
    #[must_use]
    pub fn current(&self) -> usize {
        self.current
    }

    /// Whether [`Self::advance`] moves on. A host asks for repaints only then.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Frames per second at a [`Self::speed`] of 1.
    #[must_use]
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Changes the speed.
    ///
    /// # Errors
    /// [`FieldError::Range`] for a rate that is not a number above 0.
    pub fn set_rate(&mut self, rate: f64) -> Result<(), FieldError> {
        if !(rate.is_finite() && rate > 0.0) {
            return Err(FieldError::Range);
        }
        self.rate = rate;
        Ok(())
    }

    /// How fast time passes: 1 as it does, 0.1 for slow motion.
    #[must_use]
    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// Slows time down or speeds it up. The frame shown stays, and so does what has gone by of it.
    ///
    /// # Errors
    /// [`FieldError::Range`] for a speed that is not a number above 0.
    pub fn set_speed(&mut self, speed: f64) -> Result<(), FieldError> {
        if !(speed.is_finite() && speed > 0.0) {
            return Err(FieldError::Range);
        }
        self.speed = speed;
        Ok(())
    }

    /// The name of what to show now: the current one of `frames`, or while [`Self::smooth`] the
    /// instant that is as far on the way to the next frame as its time has gone by. That has the index
    /// and the frequency of the current frame, and its own time and phase. A phase goes the shorter
    /// way round, so the last frame of a turn leads into the first, and may leave 0 to 360 on it. Half a
    /// turn goes up, or back the way it came. A time never runs back to the first frame.
    #[must_use]
    pub fn moment(&self, frames: &[FrameId]) -> FrameId {
        let now = frames.get(self.current).copied().unwrap_or_default();
        if !self.smooth || self.elapsed <= 0.0 {
            return now;
        }
        let next = self.wanted(2).get(1).and_then(|i| frames.get(*i));
        let Some(next) = next.filter(|n| n.frequency == now.frequency) else {
            return now;
        };
        let back = self.mode == LoopMode::Repeat && next.index < now.index;
        let time = match (now.time, next.time) {
            (Some(a), Some(b)) if !back => Some(a + (b - a) * self.elapsed),
            (time, _) => time,
        };
        let phase = match (now.phase, next.phase) {
            (Some(a), Some(b)) => Some(a + self.way(a, b) * self.elapsed),
            (phase, _) => phase,
        };
        FrameId { time, phase, ..now }
    }

    /// From one phase to the next, the shorter way round.
    fn way(&self, from: f64, to: f64) -> f64 {
        let way = (to - from + 180.0).rem_euclid(360.0) - 180.0;
        let back = self.mode == LoopMode::Bounce && self.backward;
        if way <= -180.0 && !back { 180.0 } else { way }
    }

    /// The [`FrameId::label`] of [`Self::moment`]. While [`Self::smooth`] it has tenths of a degree,
    /// and of a time as many digits as tell a hundredth of the way to the next frame. It is never
    /// longer than [`Self::widest_label`].
    #[must_use]
    pub fn moment_label(&self, frames: &[FrameId]) -> String {
        let moment = self.moment(frames);
        if !self.smooth {
            return moment.label();
        }
        let tenths = |v: f64| (v * 10.0).round() / 10.0;
        let ends: Vec<Option<f64>> = (self.wanted(2).iter())
            .map(|i| frames.get(*i).and_then(|f| f.time))
            .collect();
        let time = match (moment.time, ends.as_slice()) {
            // A frame has its own name, as has one from which no time leads on.
            (Some(v), &[Some(now), Some(next)]) if v.to_bits() != now.to_bits() => {
                let unit = 10_f64.powf((next - now).abs().log10().floor() - 2.0);
                Some((v / unit).round() * unit).filter(|v| v.is_finite())
            }
            (time, _) => time,
        };
        FrameId {
            time,
            phase: moment.phase.map(tenths),
            ..moment
        }
        .label()
    }

    /// The most characters that [`Self::moment_label`] has for any of these frames and, when
    /// `smooth`, for any instant between them, in every loop mode. A label with that much room moves
    /// nothing beside it.
    #[must_use]
    pub fn widest_label(frames: &[FrameId], smooth: bool) -> usize {
        let width = |f: &FrameId| f.label().chars().count();
        let own = frames.iter().map(width).max().unwrap_or(0);
        if !smooth {
            return own;
        }
        let any = |f: fn(&FrameId) -> bool| frames.iter().any(f);
        // A sign, six digits with a point, a space and a unit with its prefix.
        let time = 10 + usize::from(any(|f| f.time.is_some_and(|t| t < 0.0)));
        let largest = |sign: f64| {
            let phases = frames.iter().filter_map(|f| f.phase);
            phases.map(|p| p * sign).fold(0.0, f64::max)
        };
        // The way to the next frame is half a turn at most, and tenths take two more.
        let whole = |v: f64| format!("{:.0}", v.floor()).len();
        let above = whole(largest(1.0) + 180.0);
        let below = 1 + whole(largest(-1.0) + 180.0);
        let phase = above.max(below) + 3;
        let between = frames.iter().map(|f| {
            let rest = FrameId {
                time: None,
                phase: None,
                ..*f
            };
            let time = f.time.map_or(0, |_| 2 + time);
            width(&rest) + time + f.phase.map_or(0, |_| 2 + phase)
        });
        between.max().unwrap_or(0).max(own)
    }

    /// Shows a frame, playing or not. It gets its full time.
    ///
    /// # Errors
    /// [`FieldError::Index`] when there is no such frame.
    pub fn select(&mut self, index: usize) -> Result<(), FieldError> {
        if index >= self.frames {
            return Err(FieldError::Index {
                index,
                len: self.frames,
            });
        }
        self.current = index;
        self.elapsed = 0.0;
        Ok(())
    }

    /// Starts. From the last frame of [`LoopMode::Once`] it starts over at the first.
    pub fn play(&mut self) {
        if self.mode == LoopMode::Once && self.current + 1 == self.frames {
            self.current = 0;
            self.elapsed = 0.0;
        }
        self.playing = true;
    }

    /// Stops at the current frame.
    pub fn pause(&mut self) {
        self.playing = false;
    }

    /// Pauses at the frame after this one, or before it. Past an end it goes on at the other one, and
    /// stays there with [`LoopMode::Once`].
    pub fn step(&mut self, forward: bool) {
        let last = self.frames - 1;
        let around = self.mode != LoopMode::Once;
        self.current = match (forward, self.current) {
            (true, i) if i < last => i + 1,
            (true, i) => {
                if around {
                    0
                } else {
                    i
                }
            }
            (false, 0) => {
                if around {
                    last
                } else {
                    0
                }
            }
            (false, i) => i - 1,
        };
        self.elapsed = 0.0;
        self.playing = false;
    }

    /// The seconds until there is something else to show: what the current frame has left, or 0 while
    /// [`Self::smooth`], when every picture is another one. `None` when nothing follows by itself, so
    /// a host has no reason to wake up.
    #[must_use]
    pub fn until_next(&self) -> Option<f64> {
        let left = if self.smooth {
            0.0
        } else {
            (1.0 - self.elapsed) / (self.rate * self.speed)
        };
        (self.playing && self.frames > 1).then_some(left)
    }

    /// Lets time pass and gives the new frame when it is another one. A long time skips frames, so
    /// the speed holds when painting is slow. A time that is not a number above 0 does nothing.
    pub fn advance(&mut self, seconds: f64) -> Option<usize> {
        let total = self.elapsed + seconds * self.rate * self.speed;
        if !(self.playing && seconds > 0.0 && total.is_finite()) {
            return None;
        }
        // Sixty sixtieths of a second add up to a little less than one.
        let steps = (total + 1e-9).floor();
        self.elapsed = (total - steps).max(0.0);
        let before = self.current;
        let last = self.frames - 1;
        // The remainder comes before the cast, which cuts numbers beyond the integers.
        let within = |period: usize| (steps % period as f64) as usize;
        match self.mode {
            LoopMode::Once => {
                if steps >= (last - self.current) as f64 {
                    self.current = last;
                    self.elapsed = 0.0;
                    self.playing = false;
                } else {
                    self.current += steps as usize;
                }
            }
            LoopMode::Repeat => {
                self.current = (self.current + within(self.frames)) % self.frames;
            }
            LoopMode::Bounce if last > 0 => {
                // One period is the way up and the way down as a single line.
                let period = 2 * last;
                let on_line = if self.backward {
                    period - self.current
                } else {
                    self.current
                };
                let next = (on_line + within(period)) % period;
                self.backward = next >= last;
                self.current = if self.backward { period - next } else { next };
            }
            LoopMode::Bounce => {}
        }
        (self.current != before).then_some(self.current)
    }

    /// The frames worth having: the current one, then those that come next, each once and `limit`
    /// at most. The same while paused, so that playing starts without a wait.
    #[must_use]
    pub fn wanted(&self, limit: usize) -> Vec<usize> {
        let (current, frames) = (self.current, self.frames);
        match self.mode {
            LoopMode::Once => (current..frames).take(limit).collect(),
            LoopMode::Repeat => (current..frames).chain(0..current).take(limit).collect(),
            LoopMode::Bounce if self.backward => (0..=current)
                .rev()
                .chain(current + 1..frames)
                .take(limit)
                .collect(),
            LoopMode::Bounce => (current..frames)
                .chain((0..current).rev())
                .take(limit)
                .collect(),
        }
    }
}

/// Permission to bring one frame. Only the newest ticket of a frame counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ticket {
    index: usize,
    serial: u64,
}

impl Ticket {
    /// The frame asked for.
    #[must_use]
    pub fn index(&self) -> usize {
        self.index
    }
}

#[derive(Debug, Clone)]
struct Entry<T> {
    index: usize,
    value: T,
    bytes: usize,
    used: u64,
}

/// Loaded frames of one field, never more than a number of them and a number of bytes.
///
/// The host calls [`Self::plan`] with [`Playback::wanted`] when the frame changes, loads what the
/// tickets say in any way it likes, and hands each result to [`Self::accept`]. When room is short
/// the least recently used frame goes first, then the wanted one that is needed last. The current
/// frame stays. A frame that failed or is larger than all that fits is refused until
/// [`Self::retry`].
#[derive(Debug, Clone)]
pub struct FrameCache<T> {
    max_frames: usize,
    max_bytes: usize,
    entries: Vec<Entry<T>>,
    pending: Vec<Ticket>,
    wanted: Vec<usize>,
    /// Those of `wanted` that an answer came for.
    answered: Vec<usize>,
    refused: BTreeSet<usize>,
    uses: u64,
}

impl<T> FrameCache<T> {
    /// An empty cache for at most `max_frames` frames of together at most `max_bytes`.
    ///
    /// # Errors
    /// [`FieldError::Size`] when one of them is 0.
    pub fn new(max_frames: usize, max_bytes: usize) -> Result<Self, FieldError> {
        if max_frames == 0 || max_bytes == 0 {
            return Err(FieldError::Size);
        }
        Ok(Self {
            max_frames,
            max_bytes,
            entries: Vec::new(),
            pending: Vec::new(),
            wanted: Vec::new(),
            answered: Vec::new(),
            refused: BTreeSet::new(),
            uses: 0,
        })
    }

    /// Says which frames are wanted, the current one first, and gives a ticket for each that is
    /// neither here nor on its way. Tickets of frames no longer wanted become void. A frame that
    /// found no room is not asked for again until it is current or newly wanted. Refused frames, and
    /// those beyond the number that fits, are ignored.
    pub fn plan(&mut self, wanted: &[usize]) -> Vec<Ticket> {
        let usable = wanted.iter().copied().filter(|i| !self.is_refused(*i));
        self.wanted = usable.take(self.max_frames).collect();
        let wanted = self.wanted.clone();
        self.pending.retain(|t| wanted.contains(&t.index));
        self.answered.retain(|i| wanted.contains(i));
        let mut tickets = Vec::new();
        for (place, &index) in wanted.iter().enumerate() {
            let here = self.contains(index) || self.pending.iter().any(|t| t.index == index);
            let no_use = place > 0 && self.answered.contains(&index);
            if !here && !no_use {
                tickets.push(self.request(index));
            }
        }
        tickets
    }

    /// A ticket for one frame, also when it is here already, as after its data changed. An earlier
    /// ticket for it becomes void.
    pub fn request(&mut self, index: usize) -> Ticket {
        self.cancel(index);
        let ticket = Ticket {
            index,
            serial: next_version(),
        };
        self.pending.push(ticket);
        ticket
    }

    /// Voids the ticket of a frame. The next [`Self::plan`] may ask for it again.
    pub fn cancel(&mut self, index: usize) {
        self.pending.retain(|t| t.index != index);
    }

    /// Says that a ticket cannot be answered. Its frame is refused. A void ticket changes nothing.
    pub fn fail(&mut self, ticket: Ticket) {
        if self.is_open(ticket) {
            self.cancel(ticket.index);
            self.refused.insert(ticket.index);
        }
    }

    /// Whether a frame failed or was too large, so that [`Self::plan`] does not ask for it.
    #[must_use]
    pub fn is_refused(&self, index: usize) -> bool {
        self.refused.contains(&index)
    }

    /// Lets [`Self::plan`] ask again for the frames that were refused.
    pub fn retry(&mut self) {
        self.refused.clear();
    }

    /// Whether an answer to this ticket would still be used. A worker can ask before it starts.
    #[must_use]
    pub fn is_open(&self, ticket: Ticket) -> bool {
        self.pending.contains(&ticket)
    }

    /// Stores what was loaded for a ticket. `bytes` is its size. `false` when it was dropped: the
    /// ticket is void, or there is no room for it beside frames needed sooner.
    pub fn accept(&mut self, ticket: Ticket, value: T, bytes: usize) -> bool {
        if !self.is_open(ticket) {
            return false;
        }
        let index = ticket.index;
        self.cancel(index);
        self.entries.retain(|e| e.index != index);
        self.answered.retain(|i| *i != index);
        if bytes > self.max_bytes {
            self.refused.insert(index);
            return false;
        }
        self.refused.remove(&index);
        if self.wanted.contains(&index) {
            self.answered.push(index);
        }
        self.uses += 1;
        self.entries.push(Entry {
            index,
            value,
            bytes,
            used: self.uses,
        });
        while self.entries.len() > self.max_frames || self.bytes() > self.max_bytes {
            self.drop_least_needed();
        }
        self.contains(index)
    }

    fn drop_least_needed(&mut self) {
        let place = |index| self.wanted.iter().position(|w| *w == index);
        let least = (0..self.entries.len()).max_by_key(|&i| {
            let e = &self.entries[i];
            let place = place(e.index);
            // Wanted frames go by their place, the others before them by their age.
            (
                place.unwrap_or(usize::MAX),
                std::cmp::Reverse(place.map_or(e.used, |_| 0)),
            )
        });
        if let Some(i) = least {
            self.entries.remove(i);
        }
    }

    /// A frame, when it is here. It counts as used now.
    pub fn get(&mut self, index: usize) -> Option<&T> {
        let entry = self.entries.iter_mut().find(|e| e.index == index)?;
        self.uses += 1;
        entry.used = self.uses;
        Some(&entry.value)
    }

    /// Whether a frame is here. It does not count as a use.
    #[must_use]
    pub fn contains(&self, index: usize) -> bool {
        self.entries.iter().any(|e| e.index == index)
    }

    /// Number of frames here.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no frame is here.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The size of all frames here, as the host gave it.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.entries
            .iter()
            .fold(0, |sum, e| sum.saturating_add(e.bytes))
    }

    /// Drops every frame and voids every ticket, as when the field changes.
    pub fn invalidate(&mut self) {
        self.entries.clear();
        self.pending.clear();
        self.answered.clear();
        self.refused.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing(frames: usize, rate: f64, mode: LoopMode) -> Playback {
        let mut p = Playback::new(frames, rate).unwrap();
        p.mode = mode;
        p.play();
        p
    }

    /// The bounce sequence walked one step at a time, as the truth for long jumps.
    fn bounce_at(frames: usize, step: usize) -> usize {
        let (mut at, mut up) = (0, true);
        for _ in 0..step {
            if at + 1 == frames {
                up = false;
            } else if at == 0 {
                up = true;
            }
            at = if up { at + 1 } else { at - 1 };
        }
        at
    }

    #[test]
    fn uneven_steps_show_the_frame_of_the_time_gone_by() {
        let odd = [0.013, 0.031, 0.0007, 0.21, 0.0166, 1.37, 0.05];
        for mode in [LoopMode::Repeat, LoopMode::Bounce, LoopMode::Once] {
            let mut p = playing(7, 24.0, mode);
            let mut time = 0.0;
            for i in 0..500 {
                let dt = odd[i % odd.len()];
                let before = p.current();
                let moved = p.advance(dt);
                time += dt;
                let steps = (time * 24.0_f64 + 1e-7).floor() as usize;
                let expected = match mode {
                    LoopMode::Repeat => steps % 7,
                    LoopMode::Bounce => bounce_at(7, steps),
                    LoopMode::Once => steps.min(6),
                };
                assert_eq!(p.current(), expected, "{mode:?} at {time}");
                assert_eq!(moved, (expected != before).then_some(expected));
            }
            assert_eq!(p.is_playing(), mode != LoopMode::Once);
        }
    }

    #[test]
    fn sixty_paints_make_one_second() {
        let mut p = playing(10, 1.0, LoopMode::Repeat);
        let moves: Vec<_> = (0..120).filter_map(|_| p.advance(1.0 / 60.0)).collect();
        assert_eq!(moves, [1, 2]);
    }

    #[test]
    fn a_step_pauses_and_goes_round_unless_played_once() {
        for (mode, back) in [
            (LoopMode::Repeat, 2),
            (LoopMode::Bounce, 2),
            (LoopMode::Once, 0),
        ] {
            let mut p = playing(3, 1.0, mode);
            p.step(false);
            assert_eq!((p.current(), p.is_playing()), (back, false), "{mode:?}");
            p.select(2).unwrap();
            p.step(false);
            assert_eq!(p.current(), 1);
            p.step(true);
            p.step(true);
            let end = if mode == LoopMode::Once { 2 } else { 0 };
            assert_eq!(p.current(), end, "{mode:?}");
        }
    }

    #[test]
    fn the_time_left_is_that_of_the_current_frame() {
        let mut p = playing(3, 4.0, LoopMode::Repeat);
        assert_eq!(p.until_next(), Some(0.25));
        p.advance(0.0625);
        assert_eq!(p.until_next(), Some(0.1875));
        assert_eq!(p.advance(0.1875), Some(1));
        p.pause();
        assert_eq!(p.until_next(), None);
        assert_eq!(playing(1, 4.0, LoopMode::Repeat).until_next(), None);
    }

    /// PV-FIELD-40.12
    #[test]
    fn a_smooth_playback_names_every_instant_between_two_frames() {
        let frames: Vec<_> = (0..24)
            .map(|index| FrameId {
                index,
                frequency: Some(1e3),
                phase: Some(index as f64 * 15.0),
                ..FrameId::default()
            })
            .collect();
        let mut p = playing(24, 12.0, LoopMode::Repeat);
        p.advance(0.6 / 12.0);
        assert_eq!(p.moment(&frames), frames[0], "a frame stands still");
        p.smooth = true;
        assert_eq!(p.until_next(), Some(0.0));
        let mut before = p.moment(&frames).phase.unwrap();
        assert!((before - 9.0).abs() < 1e-9);
        // Two turns, in pictures that no frame is a multiple of.
        for _ in 0..290 {
            p.advance(1.0 / 144.0);
            let now = p.moment(&frames);
            let phase = now.phase.unwrap();
            assert_eq!(now.index, (phase / 15.0 + 1e-9).floor() as usize % 24);
            let way = (phase - before).rem_euclid(360.0);
            assert!((way - 1.25).abs() < 1e-6, "{before} to {phase}");
            before = phase;
        }
        p.pause();
        assert_eq!(p.moment(&frames).phase, Some(before), "it stays there");
        assert_eq!(p.until_next(), None);
        p.step(true);
        assert_eq!(p.moment(&frames), frames[p.current()]);

        let mut p = playing(3, 1.0, LoopMode::Bounce);
        p.smooth = true;
        p.advance(3.25);
        assert_eq!(p.moment(&frames).phase, Some(11.25), "on the way back");
        assert_eq!(p.moment_label(&frames), "#1, 1 kHz, 11.3°");
    }

    /// PV-FIELD-40.12
    #[test]
    fn a_time_runs_between_frames_but_not_back_to_the_first() {
        let frames = [0.0, 2.0].map(|time| FrameId {
            index: usize::from(time > 0.0),
            time: Some(time),
            ..FrameId::default()
        });
        let mut p = playing(2, 1.0, LoopMode::Repeat);
        p.smooth = true;
        p.advance(0.5);
        assert_eq!(p.moment(&frames).time, Some(1.0));
        p.advance(1.0);
        assert_eq!(p.moment(&frames), frames[1]);
        assert_eq!(p.moment(&[]), FrameId::default());
    }

    fn phases(list: &[f64]) -> Vec<FrameId> {
        let frame = |(index, phase): (usize, &f64)| FrameId {
            index,
            phase: Some(*phase),
            ..FrameId::default()
        };
        list.iter().enumerate().map(frame).collect()
    }

    /// PV-FIELD-40.12
    #[test]
    fn two_frames_half_a_turn_apart_go_round_forward() {
        let frames = phases(&[0.0, 180.0]);
        let mut p = playing(2, 1.0, LoopMode::Repeat);
        p.smooth = true;
        for i in 1..20 {
            p.advance(0.25);
            let phase = p.moment(&frames).phase.unwrap();
            let want = f64::from(i) * 45.0;
            assert_eq!((phase - want).rem_euclid(360.0), 0.0, "{phase}, not {want}");
        }
        // Back the way it came.
        let mut p = playing(2, 1.0, LoopMode::Bounce);
        p.smooth = true;
        let mut seen = |seconds| {
            p.advance(seconds);
            p.moment(&frames).phase.unwrap()
        };
        assert_eq!([1.0, 0.25, 0.5].map(&mut seen), [180.0, 135.0, 45.0]);
    }

    /// PV-FIELD-40.5, PV-FIELD-40.12
    #[test]
    fn a_phase_runs_on_from_the_number_of_its_frame() {
        let frames = phases(&[-180.0, -90.0, 0.0, 90.0]);
        let mut p = playing(4, 1.0, LoopMode::Repeat);
        p.smooth = true;
        let mut labels = vec![p.moment_label(&frames)];
        for _ in 0..2 {
            p.advance(0.5);
            labels.push(p.moment_label(&frames));
        }
        assert_eq!(labels, ["#0, -180°", "#0, -135°", "#1, -90°"]);
    }

    /// PV-FIELD-40.5
    #[test]
    fn no_instant_has_a_longer_name_than_the_room_for_it() {
        let times = |list: &[f64]| -> Vec<FrameId> {
            let frame = |(index, time): (usize, &f64)| FrameId {
                index,
                time: Some(*time),
                ..FrameId::default()
            };
            list.iter().enumerate().map(frame).collect()
        };
        let mut both = phases(&[-10.0, 0.0, 95.0, 300.0]);
        for (frame, time) in both.iter_mut().zip([-1e-9, 0.0, 3e-7, 1.0]) {
            frame.time = Some(time);
        }
        for frames in [
            times(&[0.0, 1e-9, 2e-9]),
            times(&[-2.5e-6, 1.0 / 3.0, 7.0]),
            phases(&[0.0, 120.0, 240.0]),
            phases(&[300.0, 200.0, 100.0, 0.0]),
            phases(&[0.0, 185.0]),
            both,
        ] {
            let most = Playback::widest_label(&frames, true);
            for mode in [LoopMode::Repeat, LoopMode::Bounce] {
                let mut p = playing(frames.len(), 1.0, mode);
                p.smooth = true;
                for _ in 0..600 {
                    let label = p.moment_label(&frames);
                    assert!(label.chars().count() <= most, "{label}: {most}");
                    p.advance(1.0 / 60.0);
                }
            }
        }
        let frames = times(&[0.0, 1e-9, 2e-9]);
        let mut p = playing(3, 1.0, LoopMode::Repeat);
        p.smooth = true;
        p.advance(0.137_123);
        assert_eq!(p.moment_label(&frames), "#0, 140 ps");
        assert_eq!(Playback::widest_label(&frames, false), "#1, 1 ns".len());
    }

    /// PV-FIELD-40.13
    #[test]
    fn slow_motion_takes_longer_for_the_same_frames() {
        let mut p = playing(10, 10.0, LoopMode::Repeat);
        p.advance(0.05);
        p.set_speed(0.1).unwrap();
        assert_eq!((p.current(), p.speed(), p.rate()), (0, 0.1, 10.0));
        assert!((p.until_next().unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(p.advance(0.4), None);
        assert_eq!(p.advance(0.2), Some(1));
        for speed in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(p.set_speed(speed), Err(FieldError::Range));
        }
        assert_eq!(p.speed(), 0.1);
    }

    #[test]
    fn unusable_times_and_pauses_change_nothing() {
        let mut p = playing(5, 10.0, LoopMode::Repeat);
        for dt in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            assert_eq!(p.advance(dt), None);
        }
        // Far more steps than an integer holds still end on a frame.
        p.advance(1e300);
        assert!(p.current() < 5);
        p.pause();
        let before = p.current();
        assert_eq!(p.advance(0.15), None);
        assert_eq!(p.current(), before);
        assert_eq!(Playback::new(0, 1.0), Err(FieldError::Size));
        for rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Playback::new(3, rate), Err(FieldError::Range));
        }
        assert_eq!(p.select(5), Err(FieldError::Index { index: 5, len: 5 }));
        for mode in [LoopMode::Once, LoopMode::Repeat, LoopMode::Bounce] {
            assert_eq!(playing(1, 10.0, mode).advance(3.0), None);
        }
    }

    #[test]
    fn once_stops_at_the_end_and_plays_again_from_the_start() {
        let mut p = playing(3, 1.0, LoopMode::Once);
        assert_eq!(p.advance(9.0), Some(2));
        assert!(!p.is_playing());
        assert_eq!(p.wanted(4), [2]);
        p.play();
        assert_eq!((p.current(), p.is_playing()), (0, true));
    }

    #[test]
    fn wanted_frames_are_the_ones_playing_reaches_next() {
        for mode in [LoopMode::Once, LoopMode::Repeat, LoopMode::Bounce] {
            for ahead in 0..12 {
                let mut p = playing(5, 1.0, mode);
                p.advance(f64::from(ahead));
                let wanted = p.wanted(9);
                assert_eq!(p.wanted(2), wanted[..wanted.len().min(2)]);
                let mut seen = vec![p.current()];
                for _ in 0..10 {
                    if let Some(i) = p.advance(1.0).filter(|i| !seen.contains(i)) {
                        seen.push(i);
                    }
                }
                assert_eq!(wanted, seen, "{mode:?} after {ahead}");
            }
        }
        assert_eq!(playing(5, 1.0, LoopMode::Repeat).wanted(0), [0_usize; 0]);
    }

    #[test]
    fn bounds_hold_and_the_current_frame_stays_under_random_use() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = move |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let mut cache = FrameCache::new(5, 1000).unwrap();
        let mut open: Vec<Ticket> = Vec::new();
        let mut current = 0;
        let (mut stored, mut late) = (0, 0);
        for _ in 0..20_000 {
            let had = cache.contains(current);
            match random(5) {
                0 => {
                    current = random(30);
                    let wanted: Vec<_> = (0..=random(8)).map(|k| (current + k) % 30).collect();
                    open.extend(cache.plan(&wanted));
                }
                1 => open.push(cache.request(random(30))),
                2 => {
                    let i = random(30);
                    assert_eq!(cache.get(i).copied().unwrap_or(i), i);
                }
                _ if !open.is_empty() => {
                    // Mostly recent tickets, some of them void by now.
                    let back = random(open.len().min(8)) + 1;
                    let t = open.remove(open.len() - back);
                    let is_open = cache.is_open(t);
                    let kept = cache.accept(t, t.index(), random(500));
                    assert!(is_open || !kept);
                    stored += usize::from(kept);
                    late += usize::from(!is_open);
                    assert!(!had || cache.contains(current));
                    assert!(t.index() != current || !is_open || kept);
                }
                _ => {}
            }
            assert!(cache.len() <= 5 && cache.bytes() <= 1000);
        }
        assert!(stored > 1000 && late > 1000, "{stored} stored, {late} late");
    }

    #[test]
    fn late_answers_are_dropped() {
        let mut cache = FrameCache::new(4, 100).unwrap();
        let first = cache.plan(&[0, 1]);
        assert_eq!(first.iter().map(Ticket::index).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(cache.plan(&[0, 1]), [], "both are on their way");
        let second = cache.plan(&[1, 2]);
        assert_eq!(second.iter().map(Ticket::index).collect::<Vec<_>>(), [2]);
        assert!(!cache.accept(first[0], "gone by", 1));
        assert!(cache.accept(first[1], "still wanted", 1));
        assert!(!cache.accept(first[1], "twice", 1));
        assert_eq!(cache.get(1), Some(&"still wanted"));

        let newer = cache.request(2);
        assert!(!cache.accept(second[0], "replaced", 1));
        assert!(cache.accept(newer, "newer", 1));

        let old_field = cache.request(3);
        cache.invalidate();
        assert!(cache.is_empty());
        let new_field = cache.request(3);
        assert!(!cache.accept(old_field, "other field", 1));
        assert!(cache.accept(new_field, "this field", 1));
        // A ticket of another cache, as of the other side of a comparison, is no use here.
        let other = FrameCache::<()>::new(1, 1).unwrap().request(3);
        cache.request(3);
        assert!(!cache.accept(other, "other cache", 1));
    }

    #[test]
    fn the_least_recently_used_frame_goes_first() {
        let mut cache = FrameCache::new(3, 100).unwrap();
        for i in 0..3 {
            let t = cache.request(i);
            assert!(cache.accept(t, i, 10));
        }
        cache.get(0);
        let t = cache.request(3);
        assert!(cache.accept(t, 3, 10));
        assert_eq!(
            [0, 1, 2, 3].map(|i| cache.contains(i)),
            [true, false, true, true]
        );
    }

    #[test]
    fn what_found_no_room_is_not_loaded_over_and_over() {
        let mut cache = FrameCache::new(8, 100).unwrap();
        let wanted = [0, 1, 2];
        let kept: Vec<_> = cache
            .plan(&wanted)
            .into_iter()
            .map(|t| cache.accept(t, (), 50))
            .collect();
        assert_eq!(kept, [true, true, false]);
        assert_eq!(cache.plan(&wanted), []);
        let next = cache.plan(&[2, 3]);
        assert_eq!(next.iter().map(Ticket::index).collect::<Vec<_>>(), [2, 3]);
        // Larger than the cache: dropped, and not asked for again although it is current.
        assert!(!cache.accept(next[0], (), 101));
        assert_eq!(cache.plan(&[2, 3]), []);
        assert!(cache.is_refused(2));

        // One that was called off may be tried again, one that failed only after a retry.
        cache.cancel(3);
        let again = cache.plan(&[2, 3]);
        assert_eq!(again.len(), 1);
        cache.fail(again[0]);
        assert_eq!(cache.plan(&[2, 3]), []);
        cache.retry();
        assert_eq!(cache.plan(&[2, 3]).len(), 2);
    }
}
