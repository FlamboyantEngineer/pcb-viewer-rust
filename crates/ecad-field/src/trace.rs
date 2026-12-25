//! Lines that follow a vector field.
//!
//! A traced line is a snapshot: it belongs to one field, one frame and one phase, and
//! [`SnapshotKey`] says which. How densely lines lie comes from where the seeds were put. Neither
//! a line nor the density of lines shows a path that energy, current or coupling takes.
//!
//! Vectors that oscillate have no direction to follow until a moment is chosen: use
//! [`crate::phasor::instant`] first.

use crate::geometry::{V3, add, dot, length, scaled, sub, unit};
use crate::{
    FieldError, FrameId, Grid2, Plane, Reading, Samples, Stretch, Validity, Value, Volume,
    VolumeHit,
};

/// A [`Volume`] from a function. See [`from_fn`].
#[derive(Debug, Clone, Copy)]
pub struct FnSource<F> {
    bounds: (V3, V3),
    spacing: f64,
    f: F,
}

/// A volume that asks `f` within the box `bounds`, as if sampled every `spacing` millimetres. Only
/// points can be asked for, so a line may cut a corner of a gap, see [`trace`]. Samples on a grid are
/// a volume themselves, such as a [`crate::Grid3`] or a [`crate::PlaneStack`].
pub fn from_fn<T: Value, F: Fn(V3) -> Reading<T> + Send + Sync>(
    bounds: (V3, V3),
    spacing: f64,
    f: F,
) -> FnSource<F> {
    FnSource { bounds, spacing, f }
}

impl<T: Value, F: Fn(V3) -> Reading<T> + Send + Sync> Volume<T> for FnSource<F> {
    fn bounds(&self) -> [V3; 2] {
        self.bounds.into()
    }

    fn sample(&self, p: V3) -> VolumeHit<T> {
        VolumeHit {
            reading: (self.f)(p),
            sample: None,
            interpolated: false,
        }
    }

    fn spacing(&self, _: V3) -> f64 {
        self.spacing
    }
}

/// Which way lines run from their seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Direction {
    /// Along the vectors.
    Forward,
    /// Against the vectors.
    Backward,
    /// Both, as one line through the seed.
    #[default]
    Both,
}

/// Why a line ends where it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum End {
    /// It starts at its seed and was traced the other way only.
    Seed,
    /// The box that holds the field ends, or the samples do.
    Boundary,
    /// There is no value, or no usable spacing, beyond.
    Gap(Validity),
    /// The magnitude is no greater than [`Tracing::near_zero`].
    NearZero,
    /// The vectors turn by more than a right angle within the smallest step: a sink, a source or
    /// a jump of the field.
    Reversal,
    /// The line came back to its seed. Its last point is the seed.
    Loop,
    /// The limit of steps, or that of points of all lines, was reached.
    StepLimit,
    /// The limit of length was reached.
    LengthLimit,
    /// The caller stopped the work.
    Cancelled,
}

/// How lines are traced. The limits hold each way from the seed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tracing {
    /// Which way from the seeds.
    pub direction: Direction,
    /// Longest step as a part of the local spacing, above 0 and up to 0.5.
    pub step: f64,
    /// A magnitude up to this counts as no field.
    pub near_zero: f32,
    /// Most steps from a seed.
    pub most_steps: usize,
    /// Greatest length from a seed, in millimetres.
    pub longest_mm: f64,
    /// Most lines.
    pub most_lines: usize,
    /// Most points of all lines together.
    pub most_points: usize,
}

impl Default for Tracing {
    fn default() -> Self {
        Self {
            direction: Direction::Both,
            step: 0.25,
            near_zero: 0.0,
            most_steps: 4_000,
            longest_mm: 1_000.0,
            most_lines: 1_000,
            most_points: 500_000,
        }
    }
}

/// What lines or arrows were made from. When the key differs from that of what is shown, they are
/// out of date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SnapshotKey {
    /// [`Samples::version`] of the field, or the host's own number for a supplied path.
    pub field: u64,
    /// The frame, with the angle of the cycle in its phase for a field that oscillates.
    pub frame: FrameId,
}

/// Where lines come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    /// [`trace`] followed a vector field.
    Traced,
    /// The host gave them, and knows what they mean.
    Supplied,
}

/// One line.
#[derive(Debug, Clone)]
pub struct FieldLine {
    /// Its points in order, along the vectors when it was traced. Empty when the seed has no
    /// value, one point when nothing leads away from it.
    pub points: Vec<V3>,
    /// The magnitude at each point, for the colour. Always there for a traced line.
    pub magnitudes: Option<Samples<f32>>,
    /// Why it ends at its first and at its last point. `None` for a supplied line.
    pub ends: Option<[End; 2]>,
}

/// Lines to draw.
#[derive(Debug, Clone)]
pub struct StreamLines {
    /// The lines. Traced ones are in the order of their seeds, one each.
    pub lines: Vec<FieldLine>,
    /// Who made them.
    pub origin: Origin,
    /// What they were made from.
    pub snapshot: SnapshotKey,
    /// Seeds at the end of the list that a limit or the caller left without a line.
    pub untraced: usize,
}

impl StreamLines {
    /// Paths the host has, each with a magnitude per point or without.
    ///
    /// # Errors
    /// [`FieldError::Length`] when magnitudes are not one per point, [`FieldError::Range`] when a
    /// coordinate is not finite.
    pub fn supplied(
        paths: Vec<(Vec<V3>, Option<Samples<f32>>)>,
        snapshot: SnapshotKey,
    ) -> Result<Self, FieldError> {
        let lines = paths
            .into_iter()
            .map(|(points, magnitudes)| {
                if let Some(m) = magnitudes.as_ref().filter(|m| m.len() != points.len()) {
                    return Err(FieldError::Length {
                        expected: points.len(),
                        got: m.len(),
                    });
                }
                if !points.as_flattened().iter().all(|v| v.is_finite()) {
                    return Err(FieldError::Range);
                }
                Ok(FieldLine {
                    points,
                    magnitudes,
                    ends: None,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            lines,
            origin: Origin::Supplied,
            snapshot,
            untraced: 0,
        })
    }

    /// Whether the lines still belong to what is shown.
    #[must_use]
    pub fn matches(&self, shown: &SnapshotKey) -> bool {
        self.snapshot == *shown
    }
}

/// Most seeds [`line_seeds`], [`plane_seeds`] and [`grid_seeds`] make.
pub const MOST_SEEDS: usize = 100_000;

fn check_seeds(count: Option<usize>, numbers: &[f64]) -> Result<(), FieldError> {
    if count.is_none_or(|n| n == 0 || n > MOST_SEEDS) {
        Err(FieldError::Size)
    } else if numbers.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(FieldError::Range)
    }
}

/// `count` numbers from `a` to `b`, both included. A single one lies in the middle.
fn spread(a: f64, b: f64, count: usize) -> impl Iterator<Item = f64> {
    (0..count).map(move |i| {
        let t = if count == 1 {
            0.5
        } else {
            i as f64 / (count - 1) as f64
        };
        a * (1.0 - t) + b * t
    })
}

/// `count` seeds from `a` to `b`, both included. A single one lies in the middle.
///
/// # Errors
/// [`FieldError::Size`] for no seeds or more than [`MOST_SEEDS`], [`FieldError::Range`] when a
/// coordinate is not finite.
pub fn line_seeds(a: V3, b: V3, count: usize) -> Result<Vec<V3>, FieldError> {
    check_seeds(Some(count), [a, b].as_flattened())?;
    Ok(spread(0.0, 1.0, count)
        .map(|t| add(scaled(a, 1.0 - t), scaled(b, t)))
        .collect())
}

/// Seeds on a grid of `count` over the box `from` to `to` of a plane's coordinates, the edges
/// included.
///
/// # Errors
/// As [`line_seeds`].
pub fn plane_seeds(
    plane: &Plane,
    from: [f64; 2],
    to: [f64; 2],
    count: [usize; 2],
) -> Result<Vec<V3>, FieldError> {
    check_seeds(count[0].checked_mul(count[1]), [from, to].as_flattened())?;
    Ok(spread(from[1], to[1], count[1])
        .flat_map(|b| spread(from[0], to[0], count[0]).map(move |a| plane.point([a, b])))
        .collect())
}

/// Seeds at every so many samples of a grid along each side, those without a value left out.
///
/// # Errors
/// [`FieldError::Size`] when `every` holds a 0 or there would be more than [`MOST_SEEDS`].
pub fn grid_seeds<T: Value>(grid: &Grid2<T>, every: [usize; 2]) -> Result<Vec<V3>, FieldError> {
    let size = grid.size();
    if every.contains(&0) {
        return Err(FieldError::Size);
    }
    let count = [0, 1].map(|k| size[k].div_ceil(every[k]));
    check_seeds(count[0].checked_mul(count[1]), &[])?;
    let places = (0..size[1])
        .step_by(every[1])
        .flat_map(|j| (0..size[0]).step_by(every[0]).map(move |i| (i, j)));
    Ok(places
        .filter(|(i, j)| grid.samples().get(j * size[0] + i).value().is_some())
        .map(|(i, j)| grid.position(i, j))
        .collect())
}

/// Traces a line along the vectors of a volume from each seed, as a [`TraceJob`] does it at one go.
///
/// Each step is one of RK4 along the direction of the vectors, so steps are lengths and a weak
/// field is followed as well as a strong one. The step halves, down to 1/64, where the line
/// bends or something ends it.
///
/// A line ends before the first place without a value. A source that knows its cells is asked for
/// each straight piece of the line ([`Volume::stretch`]), so no piece passes over such a
/// place. Any other source is asked for points only, at every stage of a step and along it every
/// 1/16 of the local spacing. A line may then pass through less than that of a gap, as at the
/// corner of a cell.
///
/// A line is a loop when it has turned round and passes its seed again, within 1/100 of the
/// local spacing beside it. A spiral whose turns lie farther apart than that is none.
///
/// `keep_going` is asked before every step. Once it says no, the line at hand ends as
/// [`End::Cancelled`] and the rest is not traced. A time limit is a `keep_going` that looks at a
/// clock.
///
/// # Errors
/// [`FieldError::Range`] when a number of `how` or the source's bounds are not usable.
pub fn trace<S: Volume<[f32; 3]> + ?Sized>(
    source: &S,
    seeds: &[V3],
    how: &Tracing,
    snapshot: SnapshotKey,
    keep_going: &dyn Fn() -> bool,
) -> Result<StreamLines, FieldError> {
    let mut job = TraceJob::new(source, seeds.to_vec(), *how, snapshot)?;
    while job.step(keep_going) {}
    Ok(job.finish())
}

/// Lines being traced, one at a time. It holds all it needs, so it can go to another thread, or
/// be stepped a little in each frame where there is one thread only.
#[derive(Debug, Clone)]
pub struct TraceJob<S> {
    source: S,
    how: Tracing,
    seeds: Vec<V3>,
    low: V3,
    high: V3,
    room: usize,
    cancelled: bool,
    made: StreamLines,
}

impl<S: Volume<[f32; 3]>> TraceJob<S> {
    /// Checks the numbers and traces nothing yet.
    ///
    /// # Errors
    /// As [`trace`].
    pub fn new(
        source: S,
        seeds: Vec<V3>,
        how: Tracing,
        snapshot: SnapshotKey,
    ) -> Result<Self, FieldError> {
        let [low, high] = source.bounds();
        let bounds = (0..3).all(|k| low[k].is_finite() && high[k].is_finite() && low[k] <= high[k]);
        let step = how.step > 0.0 && how.step <= 0.5;
        let near_zero = how.near_zero.is_finite() && how.near_zero >= 0.0;
        if !(bounds && step && near_zero && how.longest_mm > 0.0) {
            return Err(FieldError::Range);
        }
        Ok(Self {
            source,
            seeds,
            low,
            high,
            room: how.most_points,
            how,
            cancelled: false,
            made: StreamLines {
                lines: Vec::new(),
                origin: Origin::Traced,
                snapshot,
                untraced: 0,
            },
        })
    }

    fn walk(&self, keep_going: &dyn Fn() -> bool, sign: f64, room: usize) -> (Path, End) {
        let walk = Walk {
            source: &self.source,
            how: &self.how,
            keep_going,
            low: self.low,
            high: self.high,
            sign,
        };
        // Only asked for with a seed at hand.
        let seed = self.seeds.get(self.made.lines.len());
        seed.map_or((Path::new(), End::Seed), |s| walk.from(*s, room))
    }

    /// Traces the line of the next seed. False once nothing is left to trace, a limit is reached
    /// or `keep_going` said no.
    pub fn step(&mut self, keep_going: &dyn Fn() -> bool) -> bool {
        let next = self.made.lines.len();
        let left = next < self.seeds.len() && next < self.how.most_lines && self.room > 0;
        self.cancelled = self.cancelled || left && !keep_going();
        if self.cancelled || !left {
            return false;
        }
        let (path, ends) = match self.how.direction {
            Direction::Forward => {
                let (path, end) = self.walk(keep_going, 1.0, self.room);
                (path, [End::Seed, end])
            }
            Direction::Backward => {
                let (mut path, end) = self.walk(keep_going, -1.0, self.room);
                path.reverse();
                (path, [end, End::Seed])
            }
            Direction::Both => {
                let (ahead, last) = self.walk(keep_going, 1.0, self.room);
                if ahead.is_empty() || matches!(last, End::Loop | End::Cancelled) {
                    let first = if last == End::Cancelled {
                        End::Seed
                    } else {
                        last
                    };
                    (ahead, [first, last])
                } else {
                    // Both ways hold the seed, which stays once.
                    let room = self.room - ahead.len() + 1;
                    let (mut path, first) = self.walk(keep_going, -1.0, room);
                    path.reverse();
                    path.pop();
                    path.extend(ahead);
                    (path, [first, last])
                }
            }
        };
        self.cancelled = ends.contains(&End::Cancelled);
        self.room = self.room.saturating_sub(path.len());
        let (points, magnitudes): (Vec<V3>, Vec<f32>) = path.into_iter().unzip();
        self.made.lines.push(FieldLine {
            points,
            magnitudes: Some(Samples::new(magnitudes)),
            ends: Some(ends),
        });
        true
    }

    /// The lines traced so far.
    #[must_use]
    pub fn finish(self) -> StreamLines {
        StreamLines {
            untraced: self.seeds.len() - self.made.lines.len(),
            ..self.made
        }
    }
}

/// Places on a line with the magnitude at each.
type Path = Vec<(V3, f32)>;

/// The smallest step as a part of the longest.
const SMALLEST: f64 = 1.0 / 64.0;
/// How often the field is asked per local spacing along a step.
const LOOKS: f64 = 16.0;
/// How far beside its seed a loop may close, per local spacing.
const CLOSES: f64 = 0.01;
/// The cosine of the greatest turn within a step that a smaller step could follow better:
/// about 18°.
const SMOOTH: f64 = 0.95;

/// A place on a line: the direction the line takes there and the field's magnitude.
#[derive(Clone, Copy)]
struct Spot {
    at: V3,
    along: V3,
    magnitude: f32,
}

/// One way along the field from a seed.
struct Walk<'a, S: ?Sized> {
    source: &'a S,
    how: &'a Tracing,
    keep_going: &'a dyn Fn() -> bool,
    low: V3,
    high: V3,
    /// 1 along the vectors, -1 against them.
    sign: f64,
}

impl<S: Volume<[f32; 3]> + ?Sized> Walk<'_, S> {
    fn held(&self, p: V3) -> V3 {
        std::array::from_fn(|k| p[k].clamp(self.low[k], self.high[k]))
    }

    /// Whether a straight piece of a line may be drawn, as far as the source knows.
    fn passes(&self, from: V3, to: V3) -> Result<(), End> {
        match self.source.stretch(self.held(from), self.held(to)) {
            Stretch::Unknown | Stretch::Valid => Ok(()),
            Stretch::Gap { why, .. } => Err(End::Gap(why)),
            Stretch::Ends { .. } => Err(End::Boundary),
        }
    }

    fn look(&self, p: V3) -> Result<Spot, End> {
        // Rounding may carry a line that runs in a face of the box just outside it.
        let slack = length(sub(self.high, self.low)) * 1e-12;
        let inside = (0..3).all(|k| p[k] >= self.low[k] - slack && p[k] <= self.high[k] + slack);
        if !inside {
            return Err(End::Boundary);
        }
        let held = self.held(p);
        let v = match self.source.sample(held).reading {
            Reading::Value(v) => v.map(f64::from),
            Reading::None(why) => {
                return Err(match self.source.stretch(held, held) {
                    Stretch::Ends { .. } => End::Boundary,
                    Stretch::Unknown | Stretch::Valid | Stretch::Gap { .. } => End::Gap(why),
                });
            }
        };
        let size = length(v);
        if !size.is_finite() {
            return Err(End::Gap(Validity::NotFinite));
        }
        if size <= f64::from(self.how.near_zero) {
            return Err(End::NearZero);
        }
        let along = unit(v).ok_or(End::NearZero)?;
        Ok(Spot {
            at: p,
            along: scaled(along, self.sign),
            magnitude: size as f32,
        })
    }

    /// Where RK4 goes from `s` in one step of length `h`, and the least cosine between the
    /// direction at `s` and those met.
    fn rk4(&self, s: &Spot, h: f64) -> Result<(V3, f64), End> {
        let a = s.along;
        let b = self.look(add(s.at, scaled(a, h / 2.0)))?.along;
        let c = self.look(add(s.at, scaled(b, h / 2.0)))?.along;
        let d = self.look(add(s.at, scaled(c, h)))?.along;
        let sum = add(add(a, d), scaled(add(b, c), 2.0));
        let turn = dot(a, b).min(dot(a, c)).min(dot(a, d));
        Ok((add(s.at, scaled(sum, h / 6.0)), turn))
    }

    /// One step of length `h`, looking along it as well. `least` is the least cosine of a turn
    /// that is taken.
    fn step(&self, s: &Spot, h: f64, spacing: f64, least: f64) -> Result<Spot, End> {
        let (to, mut turn) = self.rk4(s, h)?;
        let looks = (h / spacing * LOOKS).ceil().max(1.0);
        let mut last = *s;
        // `h` is at most half the spacing, so there are at most 8.
        for i in 1..=looks as u32 {
            let t = f64::from(i) / looks;
            last = self.look(add(scaled(s.at, 1.0 - t), scaled(to, t)))?;
            turn = turn.min(dot(s.along, last.along));
        }
        self.passes(s.at, to)?;
        if turn < least {
            Err(End::Reversal)
        } else {
            Ok(last)
        }
    }

    /// Whether the step of length `h` from `s` to `next` passes `seed` closely enough.
    fn closes(&self, seed: &Spot, s: &Spot, next: &Spot, h: f64, spacing: f64) -> bool {
        let chord = sub(next.at, s.at);
        let t = dot(sub(seed.at, s.at), chord) / dot(chord, chord);
        // A little over, so rounding cannot put the seed between two steps.
        if !(-0.01..=1.01).contains(&t) || dot(seed.along, next.along) <= 0.5 {
            return false;
        }
        if length(sub(seed.at, add(s.at, scaled(chord, t)))) > spacing * self.how.step {
            return false;
        }
        // The chord cuts the bend, so the line itself is asked how far beside the seed it runs.
        let Ok((there, _)) = self.rk4(s, h * t) else {
            return false;
        };
        let off = sub(there, seed.at);
        length(sub(off, scaled(seed.along, dot(off, seed.along)))) <= spacing * CLOSES
    }

    fn from(&self, seed: V3, room: usize) -> (Path, End) {
        let seed = match self.look(seed) {
            Ok(spot) => spot,
            Err(End::NearZero) => {
                let size = self
                    .source
                    .sample(seed)
                    .reading
                    .value()
                    .map_or(0.0, |v| length(v.map(f64::from)) as f32);
                return (vec![(seed, size)], End::NearZero);
            }
            Err(end) => return (Vec::new(), end),
        };
        let mut path = vec![(seed.at, seed.magnitude)];
        let end = self.follow(&seed, room, &mut path);
        (path, end)
    }

    fn follow(&self, seed: &Spot, room: usize, path: &mut Path) -> End {
        let mut spot = *seed;
        let mut left = self.how.longest_mm;
        let mut h = f64::INFINITY;
        // A closed line runs against its first direction somewhere.
        let mut turned = false;
        for _ in 0..self.how.most_steps {
            if !(self.keep_going)() {
                return End::Cancelled;
            }
            if path.len() >= room {
                return End::StepLimit;
            }
            let spacing = self.source.spacing_along(spot.at, spot.along);
            if !(spacing.is_finite() && spacing > 0.0) {
                return End::Gap(Validity::NotFinite);
            }
            let longest = spacing * self.how.step;
            h = (h * 2.0).min(longest).min(left);
            let next = loop {
                let smallest = h <= longest * SMALLEST;
                let least = if smallest { 0.0 } else { SMOOTH };
                match self.step(&spot, h, spacing, least) {
                    Ok(next) => break next,
                    Err(end) if smallest => return end,
                    Err(_) => h /= 2.0,
                }
            };
            if turned && self.closes(seed, &spot, &next, h, spacing) {
                // The last piece runs to the seed, not to where the step went.
                if let Err(end) = self.passes(spot.at, seed.at) {
                    return end;
                }
                path.push((seed.at, seed.magnitude));
                return End::Loop;
            }
            turned = turned || dot(next.along, seed.along) < 0.0;
            path.push((next.at, next.magnitude));
            spot = next;
            left -= h;
            if left <= longest * 1e-9 {
                return End::LengthLimit;
            }
        }
        End::StepLimit
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::f64::consts::TAU;

    use super::*;
    use crate::{Grid3, Interpolation, PlaneStack};

    const BOX: (V3, V3) = ([-10.0; 3], [10.0; 3]);

    fn field(f: impl Fn(V3) -> V3 + Send + Sync) -> impl Volume<[f32; 3]> {
        from_fn(BOX, 1.0, move |p| Reading::Value(f(p).map(|v| v as f32)))
    }

    fn run(source: &dyn Volume<[f32; 3]>, seed: V3, how: Tracing) -> FieldLine {
        let key = SnapshotKey::default();
        let mut made = trace(source, &[seed], &how, key, &|| true).unwrap();
        assert_eq!((made.lines.len(), made.untraced), (1, 0));
        made.lines.remove(0)
    }

    fn forward() -> Tracing {
        Tracing {
            direction: Direction::Forward,
            ..Tracing::default()
        }
    }

    fn last(line: &FieldLine) -> V3 {
        *line.points.last().unwrap()
    }

    fn travelled(line: &FieldLine) -> f64 {
        let steps = line.points.windows(2);
        steps.map(|w| length(sub(w[1], w[0]))).sum()
    }

    #[test]
    fn a_constant_field_gives_straight_lines_to_both_faces() {
        let v = [3.0, 1.0, -0.5];
        let seed = [0.5, 0.0, 1.0];
        let line = run(&field(|_| v), seed, Tracing::default());
        assert_eq!(line.ends, Some([End::Boundary; 2]));
        let d = unit(v).unwrap();
        for p in &line.points {
            let off = sub(*p, seed);
            assert!(length(sub(off, scaled(d, dot(off, d)))) < 1e-5, "{p:?}");
        }
        assert!((line.points[0][0] + 10.0).abs() < 0.01);
        assert!((last(&line)[0] - 10.0).abs() < 0.01);
        let sizes = line.magnitudes.unwrap();
        assert_eq!(sizes.len(), line.points.len());
        assert!((sizes.get(3).value().unwrap() - length(v) as f32).abs() < 1e-6);
    }

    #[test]
    fn a_rotational_field_gives_circles_that_close() {
        for (radius, direction) in [
            (0.7, Direction::Forward),
            (2.0, Direction::Both),
            (3.3, Direction::Backward),
            (9.0, Direction::Forward),
        ] {
            let how = Tracing {
                direction,
                ..Tracing::default()
            };
            let line = run(&field(|p| [-p[1], p[0], 0.0]), [radius, 0.0, 2.0], how);
            assert!(line.ends.unwrap().contains(&End::Loop), "{radius}");
            assert_eq!(line.points[0], last(&line));
            let drift = line
                .points
                .iter()
                .map(|p| (p[0].hypot(p[1]) - radius).abs())
                .fold(0.0, f64::max);
            assert!(drift < 1e-3, "{radius}: {drift}");
            let round = travelled(&line);
            assert!((round / (TAU * radius) - 1.0).abs() < 0.01, "{round}");
            // Seen from above it runs counter-clockwise, whichever way it was traced.
            let [a, b] = [line.points[0], line.points[1]];
            assert!(a[0] * b[1] - a[1] * b[0] > 0.0);
        }
    }

    #[test]
    fn a_spiral_is_no_loop() {
        // Turns 1/40 of a spacing apart at the seed, and wider farther out.
        let growth = 0.025 / (TAU * 2.0);
        let spiral = field(|p| [-p[1] + growth * p[0], p[0] + growth * p[1], 0.0]);
        let how = Tracing {
            longest_mm: TAU * 2.0 * 5.0,
            ..forward()
        };
        let line = run(&spiral, [2.0, 0.0, 0.0], how);
        assert_eq!(line.ends, Some([End::Seed, End::LengthLimit]));
        let end = last(&line);
        assert!((end[0].hypot(end[1]) - 2.125).abs() < 5e-3, "{end:?}");
    }

    #[test]
    fn no_field_gives_no_line() {
        let line = run(&field(|_| [0.0; 3]), [1.0; 3], Tracing::default());
        assert_eq!(line.points, [[1.0; 3]]);
        assert_eq!(line.ends, Some([End::NearZero; 2]));
        let weak = Tracing {
            near_zero: 0.5,
            ..forward()
        };
        let fades = field(|p| [p[0].abs(), 0.0, 0.0]);
        let line = run(&fades, [-3.0, 0.0, 0.0], weak);
        assert_eq!(line.ends, Some([End::Seed, End::NearZero]));
        assert!(last(&line)[0] <= -0.5 && last(&line)[0] > -0.51);
    }

    #[test]
    fn a_masked_slab_thinner_than_a_step_is_not_crossed() {
        for start in 0..50 {
            let from = -3.0 - 0.013 * f64::from(start);
            let slab = from_fn(BOX, 1.0, |p| {
                if (0.0..0.07).contains(&p[0]) {
                    Reading::None(Validity::Masked)
                } else {
                    Reading::Value([1.0, 0.2, 0.0])
                }
            });
            let how = Tracing {
                step: 0.5,
                ..forward()
            };
            let line = run(&slab, [from, 0.0, 0.0], how);
            let masked = End::Gap(Validity::Masked);
            assert_eq!(line.ends, Some([End::Seed, masked]), "{from}");
            assert!(last(&line)[0] < 0.0 && last(&line)[0] > -0.02);
            let inside = run(&slab, [0.03, 0.0, 0.0], how);
            assert_eq!(inside.points.len(), 0);
        }
    }

    /// Samples 1 mm apart from (0, 0, 0) to (3, 3, 2), those listed masked.
    fn cells(v: [f32; 3], masked: &[[usize; 3]]) -> Grid3<[f32; 3]> {
        let size = [4, 4, 3];
        let readings = (0..48).map(|i| {
            if masked.contains(&[i % 4, i / 4 % 4, i / 16]) {
                Reading::None(Validity::Masked)
            } else {
                Reading::Value(v)
            }
        });
        let samples = Samples::from_readings(readings);
        let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let grid = Grid3::new(size, [0.0; 3], step, samples).unwrap();
        grid.with_interpolation(Interpolation::Nearest)
    }

    #[test]
    fn a_line_does_not_cut_the_corner_of_a_masked_cell() {
        let grid = cells([1.0, -1.0, 0.0], &[[1, 1, 1]]);
        let seed = [0.485, 0.525, 1.0];
        let masked = End::Gap(Validity::Masked);
        let line = run(&grid, seed, forward());
        assert_eq!(line.ends, Some([End::Seed, masked]), "{:?}", line.points);
        // It would enter the cell at x = 0.505.
        assert!(last(&line)[0] < 0.505 && last(&line)[0] > 0.495, "{line:?}");
        let how = Tracing {
            direction: Direction::Backward,
            ..Tracing::default()
        };
        let back = cells([-1.0, 1.0, 0.0], &[[1, 1, 1]]);
        let line = run(&back, seed, how);
        assert_eq!(line.ends, Some([masked, End::Seed]), "{:?}", line.points);
        // Beside the corner nothing is in the way.
        let line = run(&grid, [0.485, 0.505, 1.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Boundary]));
        assert!((last(&line)[1] + 0.5).abs() < 0.01, "{:?}", last(&line));
    }

    #[test]
    fn a_line_does_not_cut_a_corner_in_space() {
        let grid = cells([1.0, -1.0, 0.5], &[[1, 1, 1]]);
        // Into the cell through its face at z = 0.5 and out again at y = 0.5.
        let line = run(&grid, [0.7, 0.70, 0.39], forward());
        let masked = Some([End::Seed, End::Gap(Validity::Masked)]);
        assert_eq!(
            line.ends,
            Some([End::Seed, End::Boundary]),
            "not at y = 0.5"
        );
        let line = run(&grid, [0.7, 0.62, 0.45], forward());
        assert_eq!(line.ends, masked, "{:?}", line.points);
        assert!(last(&line)[2] < 0.5, "{:?}", last(&line));
    }

    /// Fails when a point on a line, not only one that was looked at, has no value.
    fn stays_in(volume: &dyn Volume<[f32; 3]>, line: &FieldLine) {
        for w in line.points.windows(2) {
            for i in 0..=100 {
                let t = f64::from(i) / 100.0;
                let p = add(scaled(w[0], 1.0 - t), scaled(w[1], t));
                assert!(volume.sample(p).reading.value().is_some(), "{p:?}");
            }
        }
    }

    #[test]
    fn lines_stay_out_of_gaps_in_any_grid() {
        // Slanted, turned about Z and X, with steps of 1, 0.3 and 2 mm, and one of 0.02 mm.
        let steps = [
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            [[0.8, 0.6, 0.0], [-0.18, 0.24, 0.0], [0.1, 0.0, 2.0]],
            [[0.7, 0.7, 0.1], [-0.7, 0.7, 0.0], [0.0, -0.02, 0.02]],
        ];
        for step in steps {
            for interpolation in [Interpolation::Nearest, Interpolation::Linear] {
                let mut place = Grid3::new([15; 3], [0.0; 3], step, Samples::new(vec![0.0; 3375]));
                let middle = place.as_mut().unwrap().position(1687).unwrap();
                let place = place.unwrap();
                // It turns about the middle and leaves out every 23rd sample.
                let readings = (0..3375).map(|i| {
                    let p = sub(place.position(i).unwrap(), middle);
                    if i % 23 == 0 {
                        return Reading::None(Validity::Missing);
                    }
                    Reading::Value([-p[1], p[0], 0.2 * p[0]].map(|v| v as f32 + 0.01))
                });
                let grid = place.with_samples(Samples::from_readings(readings));
                let grid = grid.unwrap().with_interpolation(interpolation);
                let seeds: Vec<_> = (0..20)
                    .filter_map(|i| place.position(1600 + 14 * i))
                    .collect();
                let how = Tracing {
                    step: 0.5,
                    ..Tracing::default()
                };
                let key = SnapshotKey::default();
                let made = trace(&grid, &seeds, &how, key, &|| true).unwrap();
                let mut stopped = 0;
                for line in &made.lines {
                    stays_in(&grid, line);
                    let ends = line.ends.unwrap();
                    stopped += usize::from(ends.contains(&End::Gap(Validity::Missing)));
                }
                assert!(stopped > 5, "{stopped} lines met a gap");
            }
        }
    }

    /// 1 mm between samples in the plane and `high` mm across it.
    fn layers(size: [usize; 3], high: f64, f: impl Fn(V3) -> V3) -> Grid3<[f32; 3]> {
        let half = size.map(|n| (n - 1) as f64 / 2.0);
        let count = size.iter().product();
        let place = Grid3::new(
            size,
            [-half[0], -half[1], -half[2] * high],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, high]],
            Samples::new(vec![0.0_f32; count]),
        );
        let place = place.unwrap();
        let vectors = (0..count).map(|i| f(place.position(i).unwrap()).map(|v| v as f32));
        let vectors = Samples::new(vectors.collect::<Vec<_>>());
        place.with_samples(vectors).unwrap()
    }

    /// PV-FIELD-32.1
    #[test]
    fn thin_layers_do_not_shorten_the_steps_along_them() {
        let grid = layers([101, 101, 21], 0.05, |_| [1.0, 0.3, 0.0]);
        let seeds = line_seeds([-40.0, -45.0, 0.31], [40.0, 45.0, -0.2], 200).unwrap();
        let how = Tracing::default();
        let made = trace(&grid, &seeds, &how, SnapshotKey::default(), &|| true).unwrap();
        assert_eq!(made.untraced, 0);
        let ends = made.lines.iter().map(|l| l.ends.unwrap());
        assert!(ends.into_iter().all(|e| e == [End::Boundary; 2]));
        let points: usize = made.lines.iter().map(|l| l.points.len()).sum();
        assert!(points < 150_000, "{points}");
    }

    /// PV-FIELD-32.1, PV-FIELD-32.2
    #[test]
    fn lines_through_thin_layers_are_as_exact_as_others() {
        let circles = layers([21, 21, 21], 0.05, |p| [-p[1], p[0], 0.0]);
        for radius in [0.7, 3.3, 9.0] {
            let line = run(&circles, [radius, 0.0, 0.13], forward());
            assert_eq!(line.ends, Some([End::Seed, End::Loop]), "{radius}");
            let radii = line.points.iter().map(|p| p[0].hypot(p[1]));
            let drift = radii.map(|r| (r - radius).abs()).fold(0.0, f64::max);
            assert!(drift < 1e-3, "{radius}: {drift}");
        }
        // Upright circles pass from one direction to the other. The field is linear, so exact.
        let upright = layers([9, 5, 121], 0.05, |p| [-p[2], 0.0, p[0]]);
        let line = run(&upright, [2.0, 0.3, 0.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Loop]));
        let radii = line.points.iter().map(|p| p[0].hypot(p[2]));
        let drift = radii.map(|r| (r - 2.0).abs()).fold(0.0, f64::max);
        assert!(drift < 1e-3, "{drift}");
        // A wall between samples that a line comes down on at a low angle is not passed.
        let mut walled = layers([21, 21, 21], 0.05, |_| [1.0, 0.1, -0.02]);
        let readings = walled.samples().iter().enumerate().map(|(i, r)| {
            if i / 441 == 6 && i % 21 > 12 {
                Reading::None(Validity::Masked)
            } else {
                r
            }
        });
        walled = walled
            .with_samples(Samples::from_readings(readings))
            .unwrap();
        let line = run(&walled, [-8.0, -2.0, 0.05], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Gap(Validity::Masked)]));
        stays_in(&walled, &line);
    }

    #[test]
    fn a_line_passes_a_gap_as_closely_as_its_cells_allow() {
        let grid = cells([1.0, 0.0, 0.0], &[[1, 1, 1], [2, 2, 1]]);
        // Between the two masked cells, 0.001 mm beside one.
        let line = run(&grid, [0.0, 0.499, 1.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Boundary]));
        assert!((last(&line)[0] - 3.5).abs() < 0.01, "{:?}", last(&line));
        let line = run(&grid, [0.0, 0.501, 1.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Gap(Validity::Masked)]));
        assert!((0.49..0.5).contains(&last(&line)[0]), "{:?}", last(&line));
    }

    #[test]
    fn a_loop_does_not_close_over_a_gap() {
        // A host that knows of a sliver just before the seed, which no point finds.
        struct Sliver;
        impl Volume<[f32; 3]> for Sliver {
            fn sample(&self, p: V3) -> VolumeHit<[f32; 3]> {
                VolumeHit {
                    reading: Reading::Value([-p[1] as f32, p[0] as f32, 0.0]),
                    ..VolumeHit::OUTSIDE
                }
            }
            fn spacing(&self, _: V3) -> f64 {
                1.0
            }
            fn bounds(&self) -> [V3; 2] {
                BOX.into()
            }
            fn stretch(&self, from: V3, to: V3) -> Stretch {
                if from[1] < -1e-3 && to[1] > -1e-3 && to[0] > 0.0 {
                    Stretch::Gap {
                        at: 0.5,
                        why: Validity::Masked,
                    }
                } else {
                    Stretch::Valid
                }
            }
        }
        let line = run(&Sliver, [2.0, 0.0, 0.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Gap(Validity::Masked)]));
        assert!(last(&line)[1] < -1e-3, "{:?}", last(&line));
        let same: Box<dyn Volume<[f32; 3]>> = Box::new(Sliver);
        let again = run(&same, [2.0, 0.0, 0.0], forward());
        assert_eq!(again.points, line.points);
    }

    #[test]
    fn samples_on_a_grid_are_followed_as_well_as_a_formula() {
        let place = Grid3::new(
            [21, 21, 3],
            [-10.0, -10.0, -1.0],
            [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            Samples::new(vec![0.0_f32; 1323]),
        );
        let place = place.unwrap();
        let turning = (0..1323).map(|i| {
            let p = place.position(i).unwrap();
            [-p[1] as f32, p[0] as f32, 0.0]
        });
        let grid = place.with_samples(Samples::new(turning.collect::<Vec<_>>()));
        let grid = grid.unwrap();
        let known = run(&grid, [3.3, 0.0, 0.5], forward());
        let points = from_fn(BOX, 1.0, |p| grid.sample(p).reading);
        let asked = run(&points, [3.3, 0.0, 0.5], forward());
        assert_eq!(known.points, asked.points, "looking at cells moves nothing");
        assert_eq!(known.ends, Some([End::Seed, End::Loop]));
        let radius = known.points.iter().map(|p| p[0].hypot(p[1]));
        let drift = radius.map(|r| (r - 3.3).abs()).fold(0.0, f64::max);
        assert!(drift < 1e-3, "{drift}");
    }

    #[test]
    fn a_line_in_a_sheet_ends_with_the_sheet() {
        // A turned sheet does not fill the box around it.
        let step = [[0.8, 0.6, 0.0], [-0.6, 0.8, 0.0]];
        let samples = Samples::new(vec![[1.0_f32, 0.0, 0.0]; 36]);
        let sheet = Grid2::new([6, 6], [0.0; 3], step, samples).unwrap();
        let stack = PlaneStack::new(vec![sheet], 0.01).unwrap();
        let line = run(&stack, [0.5, 3.0, 0.0], Tracing::default());
        assert_eq!(line.ends, Some([End::Boundary; 2]));
        stays_in(&stack, &line);
    }

    #[test]
    fn a_line_stops_where_the_field_turns_against_itself() {
        let jump = field(|p| [if p[0] < 0.1 { 1.0 } else { -1.0 }, 0.0, 0.0]);
        let line = run(&jump, [-2.0, 0.0, 0.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Reversal]));
        assert!((last(&line)[0] - 0.1).abs() < 0.01);
        // At a boundary between materials a line may bend sharply and go on.
        let bend = field(|p| {
            if p[0] < 0.1 {
                [1.0, 0.0, 0.0]
            } else {
                [0.2, 1.0, 0.0]
            }
        });
        let line = run(&bend, [-2.0, 0.0, 0.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Boundary]));
        assert!((last(&line)[1] - 10.0).abs() < 0.01);
    }

    #[test]
    fn limits_and_cancelling_end_the_work() {
        let along = field(|_| [1.0, 0.0, 0.0]);
        let few = Tracing {
            most_steps: 7,
            ..forward()
        };
        let line = run(&along, [0.0; 3], few);
        assert_eq!(line.points.len(), 8);
        assert_eq!(line.ends, Some([End::Seed, End::StepLimit]));
        let short = Tracing {
            longest_mm: 1.6,
            ..Tracing::default()
        };
        let line = run(&along, [0.0; 3], short);
        assert_eq!(line.ends, Some([End::LengthLimit; 2]));
        assert!((travelled(&line) - 3.2).abs() < 1e-9);

        let seeds = line_seeds([0.0; 3], [0.0, 5.0, 0.0], 6).unwrap();
        let key = SnapshotKey::default();
        let points = |how: Tracing, go: &dyn Fn() -> bool| {
            let made = trace(&along, &seeds, &how, key, go).unwrap();
            let n: usize = made.lines.iter().map(|l| l.points.len()).sum();
            (n, made)
        };
        let how = Tracing {
            most_lines: 2,
            ..Tracing::default()
        };
        assert_eq!(points(how, &|| true).1.untraced, 4);
        for most_points in [0, 1, 50, 100, 101] {
            let how = Tracing {
                most_points,
                ..Tracing::default()
            };
            let (n, made) = points(how, &|| true);
            assert_eq!(n, most_points);
            assert!(made.untraced >= 4);
        }
        let calls = Cell::new(0);
        let (n, made) = points(Tracing::default(), &|| {
            calls.set(calls.get() + 1);
            calls.get() <= 10
        });
        assert_eq!((n, made.untraced, calls.get()), (10, 5, 11));
        assert_eq!(made.lines[0].ends, Some([End::Seed, End::Cancelled]));
    }

    #[test]
    fn numbers_that_are_not_usable_end_or_refuse_without_a_panic() {
        let along = field(|_| [1.0, 0.0, 0.0]);
        let line = run(&along, [f64::NAN, 0.0, 0.0], forward());
        assert_eq!(line.ends, Some([End::Seed, End::Boundary]));
        let nan = field(|_| [f64::NAN, 0.0, 0.0]);
        let gap = End::Gap(Validity::NotFinite);
        assert_eq!(run(&nan, [0.0; 3], forward()).ends, Some([End::Seed, gap]));
        for spacing in [0.0, f64::NAN, -1.0] {
            let source = from_fn(BOX, spacing, |_| Reading::Value([1.0, 0.0, 0.0]));
            assert_eq!(
                run(&source, [0.0; 3], forward()).ends,
                Some([End::Seed, gap])
            );
        }
        let key = SnapshotKey::default();
        for how in [
            Tracing {
                step: 0.6,
                ..forward()
            },
            Tracing {
                longest_mm: f64::NAN,
                ..forward()
            },
            Tracing {
                near_zero: -1.0,
                ..forward()
            },
        ] {
            assert!(trace(&along, &[], &how, key, &|| true).is_err());
        }
    }

    #[test]
    fn seeds_lie_evenly_and_come_out_the_same_each_time() {
        let line = line_seeds([0.0; 3], [2.0, 4.0, 0.0], 3).unwrap();
        assert_eq!(line, [[0.0; 3], [1.0, 2.0, 0.0], [2.0, 4.0, 0.0]]);
        let one = line_seeds([0.0; 3], [2.0, 4.0, 0.0], 1).unwrap();
        assert_eq!(one, [[1.0, 2.0, 0.0]]);
        let plane = Plane::across([0.0, 0.0, 3.0], [0.0, 0.0, 1.0]).unwrap();
        let grid = plane_seeds(&plane, [0.0, 0.0], [2.0, 1.0], [3, 2]).unwrap();
        assert_eq!(grid.len(), 6);
        assert_eq!((grid[1], grid[5]), ([1.0, 0.0, 3.0], [2.0, 1.0, 3.0]));
        let far = plane_seeds(&plane, [0.0; 2], [1.0; 2], [usize::MAX, 2]);
        assert_eq!(far, Err(FieldError::Size));
        assert_eq!(
            line_seeds([0.0; 3], [f64::NAN; 3], 2),
            Err(FieldError::Range)
        );
    }

    #[test]
    fn a_job_done_in_steps_gives_what_one_go_gives() {
        let source = field(|p| [-p[1], p[0], 0.2]);
        let seeds = line_seeds([1.0, 0.0, 0.0], [4.0, 0.0, 0.0], 4).unwrap();
        let (how, key) = (Tracing::default(), SnapshotKey::default());
        let whole = trace(&source, &seeds, &how, key, &|| true).unwrap();
        let mut job = TraceJob::new(&source, seeds, how, key).unwrap();
        assert!(job.step(&|| true));
        assert_eq!(job.clone().finish().untraced, 3);
        while job.step(&|| true) {}
        let made = job.finish();
        assert_eq!(made.untraced, 0);
        for (a, b) in made.lines.iter().zip(&whole.lines) {
            assert_eq!((&a.points, a.ends), (&b.points, b.ends));
        }
    }

    #[test]
    fn grid_seeds_stand_where_there_are_values() {
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        let grid = Grid2::over(&plane, [0.0; 2], [4.0, 2.0], [5, 3], |p| {
            if p[0] > 3.0 {
                Reading::None(Validity::Masked)
            } else {
                Reading::Value(1.0_f32)
            }
        });
        let grid = grid.unwrap();
        let seeds = grid_seeds(&grid, [2, 2]).unwrap();
        assert_eq!(
            seeds,
            [[0.0; 3], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [2.0, 2.0, 0.0]]
        );
        assert_eq!(grid_seeds(&grid, [0, 1]), Err(FieldError::Size));
    }

    #[test]
    fn supplied_paths_are_told_apart_and_go_out_of_date() {
        let key = SnapshotKey {
            field: 4,
            frame: FrameId {
                index: 2,
                phase: Some(90.0),
                ..FrameId::default()
            },
        };
        let path = vec![[0.0; 3], [1.0; 3]];
        let made = StreamLines::supplied(vec![(path.clone(), None)], key).unwrap();
        assert_eq!(made.origin, Origin::Supplied);
        assert!(made.lines[0].ends.is_none());
        assert!(made.matches(&key));
        for other in [
            SnapshotKey { field: 5, ..key },
            SnapshotKey {
                frame: FrameId::default(),
                ..key
            },
            SnapshotKey {
                frame: FrameId {
                    phase: Some(91.0),
                    ..key.frame
                },
                ..key
            },
        ] {
            assert!(!made.matches(&other));
        }
        let one = Some(Samples::new(vec![1.0]));
        assert!(StreamLines::supplied(vec![(path, one)], key).is_err());
        let bad = vec![[f64::INFINITY; 3]];
        assert!(StreamLines::supplied(vec![(bad, None)], key).is_err());
    }
}
