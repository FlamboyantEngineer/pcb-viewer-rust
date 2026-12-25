//! Values on a flat grid that lies at a known place.

use crate::geometry::{V3, add, cross, dot, length, scaled, sub};
use crate::{FieldError, Plane, Reading, Samples, Transform, Validity, Value, blend};

/// How values between samples are found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Interpolation {
    /// The value of the nearest sample, so each sample colours a cell around itself.
    Nearest,
    /// Between the four samples around the point. All that count must have a value.
    #[default]
    Linear,
}

/// Samples at `origin + i * step_u + j * step_v`, `i` running first. The steps need not be
/// perpendicular or equal.
#[derive(Debug, Clone)]
pub struct Grid2<T = f32> {
    size: [usize; 2],
    origin: V3,
    step: [V3; 2],
    samples: Samples<T>,
    /// How values between samples are found.
    pub interpolation: Interpolation,
}

/// What a grid says about a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridHit<T = f32> {
    /// The value there, or why there is none.
    pub reading: Reading<T>,
    /// Index of the nearest sample.
    pub sample: usize,
    /// Whether the value is mixed from several samples, not one of the values given.
    pub interpolated: bool,
}

/// Most samples along one side: what every WebGL 2 and OpenGL 3 driver takes as a texture is
/// 2048, and most take this.
pub const MAX_SIDE: usize = 16_384;

/// The samples around a point of a regular grid of any dimension.
pub(crate) struct Cell<const N: usize> {
    /// The sample nearest to the point, also when the point lies outside.
    pub nearest: [usize; N],
    /// Whether the grid says anything there.
    pub inside: bool,
    /// Along each side the samples before and after the point and how far it is between them.
    pub between: [(usize, usize, f32); N],
}

impl<const N: usize> Cell<N> {
    /// Around grid coordinates, whole numbers being samples. No side of `size` is 0.
    pub fn at(at: [f64; N], size: [usize; N], interpolation: Interpolation) -> Self {
        let far = size.map(|n| (n - 1) as f64);
        let reach = match interpolation {
            Interpolation::Nearest => 0.5 + TIE,
            // What rounding moves a point on the edge by.
            Interpolation::Linear => 1e-6,
        };
        Self {
            nearest: std::array::from_fn(|k| at[k].clamp(0.0, far[k]).round() as usize),
            inside: (0..N).all(|k| at[k] >= -reach && at[k] <= far[k] + reach),
            between: std::array::from_fn(|k| {
                let v = at[k].clamp(0.0, far[k]);
                // On a sample, to within rounding, that sample alone counts.
                let v = if (v - v.round()).abs() < 1e-6 {
                    v.round()
                } else {
                    v
                };
                let low = v.floor() as usize;
                (low, (low + 1).min(size[k] - 1), (v - v.floor()) as f32)
            }),
        }
    }
}

/// What is known of the values along a straight stretch between two points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Stretch {
    /// Only points can be asked for.
    Unknown,
    /// Every point has a value.
    Valid,
    /// There is a point without a value. The first one lies the part `at` of the way, from 0 to 1.
    Gap {
        /// The part of the way before it.
        at: f64,
        /// Why there is no value.
        why: Validity,
    },
    /// The samples end the part `at` of the way, from 0 to 1.
    Ends {
        /// The part of the way before that.
        at: f64,
    },
}

/// A point on the border of two cells belongs to the one after it, also when rounding put it this
/// far before the border.
const TIE: f64 = 1e-9;

/// The samples along one side that count between `from` and `to`, no border of the cell `cell`
/// lying between them. `None` where the grid says nothing.
fn stencil(
    [from, to]: [f64; 2],
    cell: f64,
    size: usize,
    interpolation: Interpolation,
) -> Option<[usize; 2]> {
    let far = (size - 1) as f64;
    let [low, high] = match interpolation {
        // The upper edge of the last cell is still in it.
        Interpolation::Nearest if from.max(to) <= far + 1.0 + 2.0 * TIE => [cell.min(far); 2],
        Interpolation::Nearest => [cell; 2],
        Interpolation::Linear => {
            let on = from.round();
            // As in `Cell::at`.
            if (from - on).abs() < 1e-6 && (to - on).abs() < 1e-6 {
                [on; 2]
            } else {
                [cell, cell + 1.0]
            }
        }
    };
    (low >= 0.0 && high <= far).then_some([low as usize, high as usize])
}

/// The straight stretch between two places in grid coordinates, cell by cell. Every sample that a
/// point on it is read from has to be valid. No side of `size` is 0. There is one step for each
/// border that is crossed, so at most as many as `size` has in sum, and no list is made.
pub(crate) fn stretch<const N: usize>(
    from: [f64; N],
    to: [f64; N],
    size: [usize; N],
    interpolation: Interpolation,
    validity: impl Fn([usize; N]) -> Validity,
) -> Stretch {
    let shift = match interpolation {
        Interpolation::Nearest => 0.5 + TIE,
        Interpolation::Linear => 0.0,
    };
    // Borders are whole numbers from here on.
    let start = from.map(|v| v + shift);
    let along: [f64; N] = std::array::from_fn(|k| to[k] - from[k]);
    if !start.iter().chain(&along).all(|v| v.is_finite()) {
        return Stretch::Ends { at: 0.0 };
    }
    let mut cell: [f64; N] = std::array::from_fn(|k| {
        if along[k] < 0.0 {
            start[k].ceil() - 1.0
        } else {
            start[k].floor()
        }
    });
    let mut at = 0.0;
    loop {
        let mut next = 1.0;
        let mut crossed = None;
        for k in 0..N {
            let border = if along[k] > 0.0 {
                cell[k] + 1.0
            } else {
                cell[k]
            };
            let there = (border - start[k]) / along[k];
            // Not a number, or endless, along a side that the stretch does not follow.
            if along[k] != 0.0 && there < next {
                (next, crossed) = (there, Some(k));
            }
        }
        let next = next.max(at);
        let mut samples = [[0; 2]; N];
        for k in 0..N {
            let ends = [at, next].map(|t| start[k] + along[k] * t);
            let Some(some) = stencil(ends, cell[k], size[k], interpolation) else {
                return Stretch::Ends { at };
            };
            samples[k] = some;
        }
        let corners = (0..1_usize << N).map(|corner| {
            let index = std::array::from_fn(|k| samples[k][corner >> k & 1]);
            validity(index)
        });
        // In the order of `blend`.
        let gap = corners
            .filter(|v| *v != Validity::Valid)
            .min_by_key(|v| *v as u8);
        if let Some(why) = gap {
            return Stretch::Gap { at, why };
        }
        let Some(k) = crossed else {
            return Stretch::Valid;
        };
        cell[k] += along[k].signum();
        at = next;
    }
}

/// Where the samples of a grid go that covers the box `from` to `to` of a plane: the first
/// sample and the steps.
pub(crate) fn frame(
    plane: &Plane,
    from: [f64; 2],
    to: [f64; 2],
    size: [usize; 2],
) -> Result<(V3, [V3; 2]), FieldError> {
    let finite = from.iter().chain(&to).all(|v| v.is_finite());
    if !finite || to[0] <= from[0] || to[1] <= from[1] {
        return Err(FieldError::Range);
    }
    if size.iter().any(|n| *n < 2 || *n > MAX_SIDE) {
        return Err(FieldError::Size);
    }
    let step = [
        scaled(plane.u(), (to[0] - from[0]) / (size[0] - 1) as f64),
        scaled(plane.v(), (to[1] - from[1]) / (size[1] - 1) as f64),
    ];
    Ok((plane.point(from), step))
}

impl Grid2 {
    /// The grid with its samples at another angle of their [`Cycle`](crate::Cycle), in degrees.
    /// `None` when they are not of one.
    #[must_use]
    pub fn turned(&self, degrees: f64) -> Option<Self> {
        Some(Self {
            samples: self.samples.turned(degrees)?,
            ..self.clone()
        })
    }
}

impl<T: Value> Grid2<T> {
    /// A grid of `size[0]` by `size[1]` samples.
    ///
    /// # Errors
    /// [`FieldError::Size`] for a side of 0 or above [`MAX_SIDE`], [`FieldError::Length`] when the
    /// samples do not fill the grid, [`FieldError::Transform`] when the steps span no area.
    pub fn new(
        size: [usize; 2],
        origin: V3,
        step: [V3; 2],
        samples: Samples<T>,
    ) -> Result<Self, FieldError> {
        if size.iter().any(|n| *n == 0 || *n > MAX_SIDE) {
            return Err(FieldError::Size);
        }
        let expected = size[0] * size[1];
        if samples.len() != expected {
            return Err(FieldError::Length {
                expected,
                got: samples.len(),
            });
        }
        let area = length(cross(step[0], step[1]));
        let sides = length(step[0]) * length(step[1]);
        // Written so that a NaN is refused too.
        let spans = area > sides * 1e-9 && sides > 0.0 && sides.is_finite();
        if !spans || !origin.iter().all(|v| v.is_finite()) {
            return Err(FieldError::Transform);
        }
        Ok(Self {
            size,
            origin,
            step,
            samples,
            interpolation: Interpolation::default(),
        })
    }

    /// The grid with its values found another way between samples.
    #[must_use]
    pub fn with_interpolation(mut self, interpolation: Interpolation) -> Self {
        self.interpolation = interpolation;
        self
    }

    /// The same places with other values, as for another frame.
    ///
    /// # Errors
    /// [`FieldError::Length`] when the samples do not fill the grid.
    pub fn with_samples<U: Value>(&self, samples: Samples<U>) -> Result<Grid2<U>, FieldError> {
        let grid = Grid2::new(self.size, self.origin, self.step, samples)?;
        Ok(grid.with_interpolation(self.interpolation))
    }

    /// The grid in another place, as where the frame it was sampled in stands in the scene. The
    /// values stay as they are.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when the steps span no area there.
    pub fn placed(&self, by: &Transform) -> Result<Self, FieldError> {
        let step = self.step.map(|s| by.direction(s));
        let grid = Self::new(self.size, by.point(self.origin), step, self.samples.clone())?;
        Ok(grid.with_interpolation(self.interpolation))
    }

    /// Samples along each side.
    #[must_use]
    pub fn size(&self) -> [usize; 2] {
        self.size
    }

    /// Where the first sample lies.
    #[must_use]
    pub fn origin(&self) -> V3 {
        self.origin
    }

    /// From one sample to the next along each side.
    #[must_use]
    pub fn step(&self) -> [V3; 2] {
        self.step
    }

    /// The values.
    #[must_use]
    pub fn samples(&self) -> &Samples<T> {
        &self.samples
    }

    /// Where sample `i`, `j` lies.
    #[must_use]
    pub fn position(&self, i: usize, j: usize) -> V3 {
        self.at([i as f64, j as f64])
    }

    /// The point at grid coordinates, whole numbers being samples.
    #[must_use]
    pub fn at(&self, [a, b]: [f64; 2]) -> V3 {
        add(
            self.origin,
            add(scaled(self.step[0], a), scaled(self.step[1], b)),
        )
    }

    /// The direction the grid faces: `step_u` × `step_v`.
    #[must_use]
    pub fn normal(&self) -> V3 {
        let n = cross(self.step[0], self.step[1]);
        scaled(n, 1.0 / length(n))
    }

    /// The rows that turn a point into grid coordinates and its height above the grid,
    /// each `[x, y, z, 1]`.
    #[must_use]
    pub fn rows(&self) -> [[f64; 4]; 3] {
        let [u, v] = self.step;
        let n = self.normal();
        let k = 1.0 / dot(cross(u, v), n);
        [scaled(cross(v, n), k), scaled(cross(n, u), k), n]
            .map(|r| [r[0], r[1], r[2], -dot(r, self.origin)])
    }

    /// Grid coordinates of the point of the grid's plane nearest to `p`, and the height of `p`
    /// above it.
    #[must_use]
    pub fn locate(&self, p: V3) -> ([f64; 2], f64) {
        let [a, b, h] = self.rows().map(|r| dot([r[0], r[1], r[2]], p) + r[3]);
        ([a, b], h)
    }

    /// What the grid says at grid coordinates. Outside the outermost samples there is nothing,
    /// except that with [`Interpolation::Nearest`] the outer cells are whole.
    #[must_use]
    pub fn read(&self, at: [f64; 2]) -> GridHit<T> {
        let cell = Cell::at(at, self.size, self.interpolation);
        let sample = cell.nearest[1] * self.size[0] + cell.nearest[0];
        if !cell.inside || self.interpolation == Interpolation::Nearest {
            return GridHit {
                reading: if cell.inside {
                    self.samples.get(sample)
                } else {
                    Reading::None(Validity::Missing)
                },
                sample,
                interpolated: false,
            };
        }
        let [(i, i1, s), (j, j1, t)] = cell.between;
        let read = |i: usize, j: usize| self.samples.get(j * self.size[0] + i);
        GridHit {
            reading: blend(&[
                (read(i, j), (1.0 - s) * (1.0 - t)),
                (read(i1, j), s * (1.0 - t)),
                (read(i, j1), (1.0 - s) * t),
                (read(i1, j1), s * t),
            ]),
            sample,
            interpolated: s > 0.0 || t > 0.0,
        }
    }

    /// What the grid says of the straight stretch between two places in grid coordinates. It looks
    /// at each cell on the way, not at points, with the samples that [`Self::read`] takes there. On
    /// the border of two cells that is the one after it.
    #[must_use]
    pub fn stretch(&self, from: [f64; 2], to: [f64; 2]) -> Stretch {
        stretch(from, to, self.size, self.interpolation, |[i, j]| {
            self.samples.get(j * self.size[0] + i).validity()
        })
    }

    /// Whether grid coordinates lie within the grid, on a value or on a gap.
    #[must_use]
    pub fn covers(&self, at: [f64; 2]) -> bool {
        Cell::at(at, self.size, self.interpolation).inside
    }

    /// What the grid says at a point no farther than `reach` from its plane.
    #[must_use]
    pub fn sample(&self, p: V3, reach: f64) -> GridHit<T> {
        let (at, height) = self.locate(p);
        if height.abs() <= reach {
            self.read(at)
        } else {
            GridHit {
                reading: Reading::None(Validity::Missing),
                ..self.read(at)
            }
        }
    }
}

impl Grid2<f32> {
    /// What [`Self::sample`] says for values that go round, such as a phase: from the end of a
    /// `turn` to its start is no distance. Between samples the shorter way round is taken, where
    /// numbers alone would run back through the whole turn. An interpolated value lies in `turn`.
    #[must_use]
    pub fn sample_cyclic(&self, p: V3, reach: f64, turn: [f32; 2]) -> GridHit<f32> {
        let hit = self.sample(p, reach);
        let period = turn[1] - turn[0];
        if !hit.interpolated || hit.reading.value().is_none() || period.is_nan() || period <= 0.0 {
            return hit;
        }
        let cell = Cell::at(self.locate(p).0, self.size, self.interpolation);
        let [(i, i1, s), (j, j1, t)] = cell.between;
        let mut first = None;
        let mut read = |i: usize, j: usize, weight: f32| {
            let reading = self.samples.get(j * self.size[0] + i);
            let reading = reading.value().map_or(reading, |v| {
                let start = *first.get_or_insert(v);
                Reading::Value(v - period * ((v - start) / period).round())
            });
            (reading, weight)
        };
        let corners = [
            read(i, j, (1.0 - s) * (1.0 - t)),
            read(i1, j, s * (1.0 - t)),
            read(i, j1, (1.0 - s) * t),
            read(i1, j1, s * t),
        ];
        let reading = match blend(&corners) {
            Reading::Value(v) => Reading::Value(turn[0] + (v - turn[0]).rem_euclid(period)),
            none @ Reading::None(_) => none,
        };
        GridHit { reading, ..hit }
    }
}

impl<T: Value> Grid2<T> {
    /// A grid on `plane` that covers the box `from` to `to` of its coordinates, evaluated by
    /// `value` at each sample's place.
    ///
    /// # Errors
    /// As [`Self::new`], and [`FieldError::Range`] when the box is empty or not finite.
    pub fn over(
        plane: &Plane,
        from: [f64; 2],
        to: [f64; 2],
        size: [usize; 2],
        mut value: impl FnMut(V3) -> Reading<T>,
    ) -> Result<Self, FieldError> {
        let (origin, step) = frame(plane, from, to, size)?;
        let mut readings = Vec::with_capacity(size[0] * size[1]);
        for j in 0..size[1] {
            for i in 0..size[0] {
                let offset = add(scaled(step[0], i as f64), scaled(step[1], j as f64));
                readings.push(value(add(origin, offset)));
            }
        }
        Self::new(size, origin, step, Samples::from_readings(readings))
    }

    /// The plane the grid lies in, through its first sample with `u` along its first side.
    #[must_use]
    pub fn plane(&self) -> Option<Plane> {
        Plane::with_u(self.origin, self.normal(), self.step[0]).ok()
    }

    /// The four outer samples' places, in turning order.
    #[must_use]
    pub fn corners(&self) -> [V3; 4] {
        let [w, h] = self.size.map(|n| (n - 1) as f64);
        [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]].map(|c| self.at(c))
    }

    /// The farthest a point of the grid lies from its first sample.
    #[must_use]
    pub fn extent(&self) -> f64 {
        let [o, a, b, c] = self.corners();
        [a, b, c]
            .into_iter()
            .map(|p| length(sub(p, o)))
            .fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phase_goes_the_short_way_round_between_samples() {
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        // 170 degrees, then 20 more for each millimetre.
        let phase = |x: f64| ((170.0 + 20.0 * x + 180.0).rem_euclid(360.0) - 180.0) as f32;
        let grid = Grid2::over(&plane, [0.0; 2], [3.0, 1.0], [4, 2], |p| {
            Reading::Value(phase(p[0]))
        });
        let grid = grid.unwrap();
        for k in 0..30 {
            let x = f64::from(k) * 0.1;
            let hit = grid.sample_cyclic([x, 0.3, 0.0], 0.1, [-180.0, 180.0]);
            let off = (hit.reading.value().unwrap() - phase(x)).abs();
            assert!(off < 1e-3 || (off - 360.0).abs() < 1e-3, "{x}: {hit:?}");
        }
        let plain = grid.sample([0.5, 0.3, 0.0], 0.1).reading.value().unwrap();
        assert!(
            plain.abs() < 20.0,
            "numbers alone run back through zero: {plain}"
        );
        let beside = grid.sample_cyclic([0.5, 0.3, 1.0], 0.1, [-180.0, 180.0]);
        assert_eq!(beside.reading, Reading::None(Validity::Missing));
    }

    fn linear(p: V3) -> f32 {
        (p[0] + 2.0 * p[1] - 3.0 * p[2]) as f32
    }

    #[test]
    fn a_linear_field_is_read_exactly_on_a_slanted_grid() {
        let plane = Plane::across([3.0, -1.0, 0.5], [0.2, 0.4, 0.9]).unwrap();
        let grid = Grid2::over(&plane, [-4.0, -2.0], [4.0, 2.0], [9, 5], |p| {
            Reading::Value(linear(p))
        })
        .unwrap();
        for at in [[-4.0, -2.0], [0.0, 0.0], [1.3, -0.7], [3.99, 1.99]] {
            let p = plane.point(at);
            let hit = grid.sample(p, 0.01);
            let v = hit.reading.value().unwrap();
            assert!((v - linear(p)).abs() < 1e-5, "{at:?}: {v}");
            assert!((plane.distance(p)).abs() < 1e-12);
        }
        assert!(!grid.sample(plane.point([1.0, 1.0]), 0.01).interpolated);
        let above = add(plane.point([0.0, 0.0]), scaled(plane.normal(), 0.02));
        assert_eq!(
            grid.sample(above, 0.01).reading,
            Reading::None(Validity::Missing)
        );
        let beside = plane.point([4.1, 0.0]);
        assert_eq!(
            grid.sample(beside, 0.01).reading,
            Reading::None(Validity::Missing)
        );
    }

    #[test]
    fn a_masked_sample_takes_the_cells_around_it_and_no_more() {
        let samples = Samples::with_validity(
            vec![1.0; 16],
            (0..16)
                .map(|i| {
                    if i == 5 {
                        Validity::Masked
                    } else {
                        Validity::Valid
                    }
                })
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let steps = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let grid = Grid2::new([4, 4], [0.0; 3], steps, samples).unwrap();
        let masked = Reading::None(Validity::Masked);
        for at in [[0.5, 0.5], [1.5, 1.5], [1.0, 1.0], [1.9, 1.0]] {
            assert_eq!(grid.read(at).reading, masked, "{at:?}");
        }
        for at in [[2.0, 1.0], [2.0, 1.5], [2.5, 0.5], [0.0, 1.0]] {
            assert_eq!(grid.read(at).reading, Reading::Value(1.0), "{at:?}");
        }
        let cells = grid.with_interpolation(Interpolation::Nearest);
        assert_eq!(cells.read([1.4, 0.6]).reading, masked);
        assert_eq!(cells.read([1.6, 1.0]).reading, Reading::Value(1.0));
        assert_eq!(cells.read([-0.4, 3.4]).sample, 12);
        assert_eq!(cells.read([-0.4, 3.4]).reading, Reading::Value(1.0));
        assert_eq!(
            cells.read([-0.6, 0.0]).reading,
            Reading::None(Validity::Missing)
        );
    }

    #[test]
    fn grids_that_do_not_fit_their_samples_or_span_nothing_are_refused() {
        let steps = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let new = |size, step, n: usize| {
            Grid2::new(size, [0.0; 3], step, Samples::new(vec![0.0_f32; n])).err()
        };
        assert_eq!(new([2, 2], steps, 4), None);
        assert_eq!(new([0, 2], steps, 0), Some(FieldError::Size));
        assert_eq!(new([usize::MAX, 2], steps, 4), Some(FieldError::Size));
        assert_eq!(
            new([2, 2], steps, 5),
            Some(FieldError::Length {
                expected: 4,
                got: 5
            })
        );
        let line = [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        let nan = [[f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0]];
        for step in [line, nan] {
            assert_eq!(new([2, 2], step, 4), Some(FieldError::Transform));
        }
    }
}
