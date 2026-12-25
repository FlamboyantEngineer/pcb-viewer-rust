//! Values in space, and what a plane through them shows.

use std::sync::Arc;

use crate::geometry::{V3, add, cross, dot, length, scaled, sub};
use crate::grid::{Cell, Stretch, frame, stretch};
use crate::{
    FieldError, Grid2, Interpolation, Plane, Reading, Samples, Transform, Validity, Value, blend,
};

/// Most samples in one volume: 1 GiB of scalars.
pub const MAX_SAMPLES: usize = 1 << 28;

/// Most samples [`slice()`] takes: a square of 4096.
pub const MAX_SLICE: usize = 1 << 24;

/// What a volume says about a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeHit<T = f32> {
    /// The value there, or why there is none.
    pub reading: Reading<T>,
    /// Index of the nearest sample. `None` outside what the volume covers.
    pub sample: Option<usize>,
    /// Whether the value is mixed from several samples, not one of the values given.
    pub interpolated: bool,
}

impl<T> VolumeHit<T> {
    /// The answer where the volume says nothing.
    pub const OUTSIDE: Self = Self {
        reading: Reading::None(Validity::Missing),
        sample: None,
        interpolated: false,
    };
}

/// Values that can be asked for at any point, vectors along the axes of the scene. A host implements
/// this for its own layout, so a plane or a [line](crate::trace) can move through data that is not in
/// memory as a whole. It is asked from worker threads. What points at a volume is one too.
pub trait Volume<T: Value>: Send + Sync {
    /// The lowest and the highest corner of a scene box outside which nothing is known.
    fn bounds(&self) -> [V3; 2];

    /// What is known at a point of the scene.
    fn sample(&self, p: V3) -> VolumeHit<T>;

    /// The smallest distance between samples near `p`, above 0 also outside the bounds: that of its
    /// cell and of the cells beside it. Smaller steps than this find nothing new. A step of a line
    /// reaches up to half of it, so a wide cell that hid a thin neighbour would let the line jump over
    /// that one.
    fn spacing(&self, p: V3) -> f64;

    /// The distance between samples near `p` in the direction `along`, which is one long. It is more
    /// than [`Self::spacing`] where the samples lie farther apart that way, as in thin layers, and
    /// never less. Lines step by it, and the places of a slice follow it.
    fn spacing_along(&self, p: V3, _along: V3) -> f64 {
        self.spacing(p)
    }

    /// What is known of the straight stretch between two points of the scene. A volume that knows
    /// its cells looks at each on the way, so nothing without a value is passed over. The answer
    /// for one point, given twice, is that of [`Self::sample`]. A line that is traced ends by it.
    fn stretch(&self, _from: V3, _to: V3) -> Stretch {
        Stretch::Unknown
    }

    /// The samples given that lie in `plane`, when there are such. They are shown as they are, and
    /// no slice is taken.
    fn given_on(&self, _plane: &Plane) -> Option<&Grid2<T>> {
        None
    }

    /// How a slice of this volume is to be read between its places. [`Interpolation::Nearest`]
    /// for values that jump from one cell to the next.
    fn interpolation(&self) -> Interpolation {
        Interpolation::Linear
    }
}

impl<T: Value> std::fmt::Debug for dyn Volume<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Volume")
            .field("bounds", &self.bounds())
            .finish_non_exhaustive()
    }
}

macro_rules! forward {
    ($($pointer:ty),*) => {$(
        impl<T: Value, V: Volume<T> + ?Sized> Volume<T> for $pointer {
            fn bounds(&self) -> [V3; 2] {
                (**self).bounds()
            }

            fn sample(&self, p: V3) -> VolumeHit<T> {
                (**self).sample(p)
            }

            fn spacing(&self, p: V3) -> f64 {
                (**self).spacing(p)
            }

            fn spacing_along(&self, p: V3, along: V3) -> f64 {
                (**self).spacing_along(p, along)
            }

            fn stretch(&self, from: V3, to: V3) -> Stretch {
                (**self).stretch(from, to)
            }

            fn given_on(&self, plane: &Plane) -> Option<&Grid2<T>> {
                (**self).given_on(plane)
            }

            fn interpolation(&self) -> Interpolation {
                (**self).interpolation()
            }
        }
    )*};
}

forward!(&V, Box<V>, Arc<V>);

/// The box around points.
fn hull(points: impl IntoIterator<Item = V3>) -> [V3; 2] {
    let none = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
    points.into_iter().fold(none, |[low, high], p| {
        [
            std::array::from_fn(|k| low[k].min(p[k])),
            std::array::from_fn(|k| high[k].max(p[k])),
        ]
    })
}

/// Up to this part of the gap between two planes from one of them, a point lies on that plane.
const ON_PLANE: f64 = 1e-6;

/// How far the outermost cells reach past their samples, in steps.
fn margin(interpolation: Interpolation) -> f64 {
    match interpolation {
        Interpolation::Nearest => 0.5,
        Interpolation::Linear => 0.0,
    }
}

/// Samples at `origin + i * step[0] + j * step[1] + k * step[2]`, `i` running first and `k`
/// last. The steps need not be perpendicular or equal.
#[derive(Debug, Clone)]
pub struct Grid3<T = f32> {
    size: [usize; 3],
    /// From sample numbers to the scene.
    place: Transform,
    back: Transform,
    /// The least and the greatest distance from one plane of samples to the next.
    spacing: [f64; 2],
    samples: Samples<T>,
    /// How values between samples are found.
    pub interpolation: Interpolation,
}

impl<T: Value> Grid3<T> {
    /// A grid of `size[0]` by `size[1]` by `size[2]` samples.
    ///
    /// # Errors
    /// [`FieldError::Size`] for a side of 0 or more than [`MAX_SAMPLES`] in all,
    /// [`FieldError::Length`] when the samples do not fill the grid, [`FieldError::Transform`]
    /// when the steps span no volume.
    pub fn new(
        size: [usize; 3],
        origin: V3,
        step: [V3; 3],
        samples: Samples<T>,
    ) -> Result<Self, FieldError> {
        let expected = size
            .iter()
            .try_fold(1_usize, |n, side| n.checked_mul(*side))
            .filter(|n| (1..=MAX_SAMPLES).contains(n))
            .ok_or(FieldError::Size)?;
        if samples.len() != expected {
            return Err(FieldError::Length {
                expected,
                got: samples.len(),
            });
        }
        let [a, b, c] = step;
        let place = Transform::new([
            a[0], a[1], a[2], 0.0, b[0], b[1], b[2], 0.0, c[0], c[1], c[2], 0.0, origin[0],
            origin[1], origin[2], 1.0,
        ])?;
        let volume = dot(a, cross(b, c)).abs();
        let spans = volume > length(a) * length(b) * length(c) * 1e-9;
        // From one plane of samples to the next, which in a slanted grid is less than a step.
        let between = [cross(b, c), cross(c, a), cross(a, b)].map(|n| volume / length(n));
        let spacing = [
            between.into_iter().fold(f64::INFINITY, f64::min),
            between.into_iter().fold(0.0, f64::max),
        ];
        if !(spans && spacing[1].is_finite() && spacing[0] > 0.0) {
            return Err(FieldError::Transform);
        }
        Ok(Self {
            size,
            place,
            back: place.inverse(),
            spacing,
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
    pub fn with_samples<U: Value>(&self, samples: Samples<U>) -> Result<Grid3<U>, FieldError> {
        let grid = Grid3::new(self.size, self.origin(), self.step(), samples)?;
        Ok(grid.with_interpolation(self.interpolation))
    }

    /// The grid moved as a whole. The numbers are shared. A vector keeps the axes it is given in.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when the grid would span no volume or leave the finite numbers.
    pub fn placed(&self, by: &Transform) -> Result<Self, FieldError> {
        let step = self.step().map(|s| by.direction(s));
        let grid = Self::new(
            self.size,
            by.point(self.origin()),
            step,
            self.samples.clone(),
        )?;
        Ok(grid.with_interpolation(self.interpolation))
    }

    /// Samples along each side.
    #[must_use]
    pub fn size(&self) -> [usize; 3] {
        self.size
    }

    /// Where the first sample lies.
    #[must_use]
    pub fn origin(&self) -> V3 {
        self.place.point([0.0; 3])
    }

    /// From one sample to the next along each side.
    #[must_use]
    pub fn step(&self) -> [V3; 3] {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| self.place.direction(e))
    }

    /// The values.
    #[must_use]
    pub fn samples(&self) -> &Samples<T> {
        &self.samples
    }

    /// Where the sample of an index lies.
    #[must_use]
    pub fn position(&self, sample: usize) -> Option<V3> {
        let [w, h, _] = self.size;
        (sample < self.samples.len()).then(|| {
            let at = [sample % w, sample / w % h, sample / (w * h)];
            self.place.point(at.map(|v| v as f64))
        })
    }
}

impl<T: Value> Volume<T> for Grid3<T> {
    fn bounds(&self) -> [V3; 2] {
        let m = margin(self.interpolation);
        hull((0..8_u8).map(|corner| {
            self.place.point(std::array::from_fn(|k| {
                if corner >> k & 1 == 0 {
                    -m
                } else {
                    (self.size[k] - 1) as f64 + m
                }
            }))
        }))
    }

    fn sample(&self, p: V3) -> VolumeHit<T> {
        let cell = Cell::at(self.back.point(p), self.size, self.interpolation);
        cell.read(self.size, self.interpolation, |i| self.samples.get(i))
    }

    fn spacing(&self, _: V3) -> f64 {
        self.spacing[0]
    }

    fn spacing_along(&self, _: V3, along: V3) -> f64 {
        let [least, most] = self.spacing;
        // The length in steps of the grid. A step as long as one of them is one sample on.
        (1.0 / length(self.back.direction(along))).clamp(least, most)
    }

    fn stretch(&self, from: V3, to: V3) -> Stretch {
        let [from, to] = [from, to].map(|p| self.back.point(p));
        let [w, h, _] = self.size;
        stretch(from, to, self.size, self.interpolation, |[i, j, k]| {
            self.samples.get((k * h + j) * w + i).validity()
        })
    }

    fn interpolation(&self) -> Interpolation {
        self.interpolation
    }
}

/// Parallel grids one above the other, each at its own place, such as one per board layer.
/// Between them nothing is known unless the host says that it may be interpolated.
#[derive(Debug, Clone)]
pub struct PlaneStack<T = f32> {
    planes: Vec<Grid2<T>>,
    /// Heights along `normal`, above the first plane.
    offsets: Vec<f64>,
    /// Index of the first sample of each plane.
    starts: Vec<usize>,
    normal: V3,
    tolerance: f64,
    max_gap: Option<f64>,
}

impl<T: Value> PlaneStack<T> {
    /// Grids in the order of their normal. A point no farther than `tolerance` millimetres from
    /// a plane reads that plane. The nearest plane counts. Samples are numbered through all
    /// planes in order.
    ///
    /// # Errors
    /// [`FieldError::Size`] without a plane or with more than [`MAX_SAMPLES`] in all,
    /// [`FieldError::Transform`] when a grid is not parallel to the first or faces the other way,
    /// [`FieldError::Range`] when the heights do not rise or `tolerance` is not above 0.
    pub fn new(planes: Vec<Grid2<T>>, tolerance: f64) -> Result<Self, FieldError> {
        let first = planes.first().ok_or(FieldError::Size)?;
        let (origin, normal) = (first.origin(), first.normal());
        if !(tolerance.is_finite() && tolerance > 0.0) {
            return Err(FieldError::Range);
        }
        let mut offsets: Vec<f64> = Vec::with_capacity(planes.len());
        let mut starts = Vec::with_capacity(planes.len());
        let mut count = 0_usize;
        for grid in &planes {
            let n = grid.normal();
            if dot(n, normal) <= 0.0 || length(cross(n, normal)) > 1e-6 {
                return Err(FieldError::Transform);
            }
            let offset = dot(sub(grid.origin(), origin), normal);
            if !offset.is_finite() || offsets.last().is_some_and(|below| offset <= *below) {
                return Err(FieldError::Range);
            }
            offsets.push(offset);
            starts.push(count);
            count = count
                .checked_add(grid.samples().len())
                .filter(|n| *n <= MAX_SAMPLES)
                .ok_or(FieldError::Size)?;
        }
        Ok(Self {
            planes,
            offsets,
            starts,
            normal,
            tolerance,
            max_gap: None,
        })
    }

    /// Permits values between two neighbouring planes that are at most `gap` millimetres apart,
    /// in proportion to the height. Both planes must have a value there.
    ///
    /// # Errors
    /// [`FieldError::Range`] when `gap` is not above 0.
    pub fn with_max_gap(mut self, gap: f64) -> Result<Self, FieldError> {
        if !(gap.is_finite() && gap > 0.0) {
            return Err(FieldError::Range);
        }
        self.max_gap = Some(gap);
        Ok(self)
    }

    /// The widest gap that is interpolated. `None` when none is.
    #[must_use]
    pub fn max_gap(&self) -> Option<f64> {
        self.max_gap
    }

    /// How far from a plane its values still count.
    #[must_use]
    pub fn tolerance(&self) -> f64 {
        self.tolerance
    }

    /// The planes as given.
    #[must_use]
    pub fn planes(&self) -> &[Grid2<T>] {
        &self.planes
    }

    /// The exact height of each plane above the first.
    #[must_use]
    pub fn offsets(&self) -> &[f64] {
        &self.offsets
    }

    /// The grid that lies in `plane`, with the values and places as given. A slice through it
    /// needs no new samples. Which way `plane` faces does not count.
    #[must_use]
    pub fn plane_at(&self, plane: &Plane) -> Option<&Grid2<T>> {
        let away = |g: &Grid2<T>| {
            let far = g.corners().map(|c| plane.distance(c).abs());
            far.into_iter().fold(0.0, f64::max)
        };
        self.planes
            .iter()
            .map(|g| (away(g), g))
            .filter(|(d, _)| *d <= self.tolerance)
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .map(|(_, g)| g)
    }

    /// Where the sample of an index lies.
    #[must_use]
    pub fn position(&self, sample: usize) -> Option<V3> {
        let k = self
            .starts
            .partition_point(|s| *s <= sample)
            .checked_sub(1)?;
        let grid = self.planes.get(k)?;
        let i = sample - self.starts[k];
        let width = grid.size()[0];
        (i < grid.samples().len()).then(|| grid.position(i % width, i / width))
    }

    fn height(&self, p: V3) -> f64 {
        self.planes
            .first()
            .map_or(f64::NAN, |g| dot(sub(p, g.origin()), self.normal))
    }

    /// The planes just below and just above a height. At a plane that plane is below.
    fn around(&self, height: f64) -> (Option<usize>, Option<usize>) {
        let above = self.offsets.partition_point(|o| *o <= height);
        (
            above.checked_sub(1),
            (above < self.offsets.len()).then_some(above),
        )
    }

    /// The planes that are read at a height, the one below and the one above it. With both, the
    /// value is mixed from them.
    fn read_at(&self, height: f64) -> [Option<usize>; 2] {
        let (below, above) = self.around(height);
        let far = |k: usize| (height - self.offsets[k]).abs();
        if let (Some(a), Some(b), Some(most)) = (below, above, self.max_gap) {
            let gap = self.offsets[b] - self.offsets[a];
            let t = far(a) / gap;
            // At a plane, to within rounding, that plane alone counts.
            if gap <= most && t > ON_PLANE && t < 1.0 - ON_PLANE {
                return [Some(a), Some(b)];
            }
        }
        let near = |k: &usize| far(*k) <= self.tolerance;
        match (below.filter(near), above.filter(near)) {
            (Some(a), Some(b)) if far(b) < far(a) => [None, Some(b)],
            (Some(a), _) => [Some(a), None],
            (None, b) => [None, b],
        }
    }

    /// The first height after `from`, before `to` is reached, at which other planes may be read.
    fn next_height(&self, from: f64, to: f64) -> Option<f64> {
        let (below, above) = self.around(from);
        // Just below a plane other rules hold than just above it.
        let first = below.or(above).unwrap_or(0).saturating_sub(1);
        let some = self.offsets.iter().enumerate().skip(first).take(4);
        let heights = some.flat_map(|(k, o)| {
            let gap = self.offsets.get(k + 1).map_or(0.0, |above| above - o);
            let rounding = gap * ON_PLANE;
            let (low, high) = (o - self.tolerance, o + self.tolerance);
            let middle = o + gap / 2.0;
            [low, *o, high, o + rounding, middle, o + gap - rounding]
        });
        if to > from {
            let on_the_way = heights.filter(|h| *h > from && *h < to);
            on_the_way.min_by(f64::total_cmp)
        } else {
            let on_the_way = heights.filter(|h| *h < from && *h > to);
            on_the_way.max_by(f64::total_cmp)
        }
    }

    fn gap(&self, around: (Option<usize>, Option<usize>)) -> Option<f64> {
        Some(self.offsets[around.1?] - self.offsets[around.0?])
    }

    /// The least and the greatest distance from one row of samples or one plane to the next.
    fn spacings(&self, p: V3) -> [f64; 2] {
        let around = self.around(self.height(p));
        let rows = [around.0, around.1].into_iter().flatten().flat_map(|k| {
            let [u, v] = self.planes[k].step();
            // Less than a step in a slanted grid.
            [u, v].map(|side| length(cross(u, v)) / length(side))
        });
        let all = rows.chain(self.gap(around));
        all.fold([f64::INFINITY, 0.0], |[least, most], v| {
            [least.min(v), most.max(v)]
        })
    }

    fn read(&self, k: usize, p: V3) -> VolumeHit<T> {
        let grid = &self.planes[k];
        let hit = grid.read(grid.locate(p).0);
        VolumeHit {
            sample: hit.sample.map(|i| self.starts[k] + i),
            ..hit
        }
    }
}

impl<T: Value> Volume<T> for PlaneStack<T> {
    fn bounds(&self) -> [V3; 2] {
        let corners = self.planes.iter().flat_map(|g| {
            let m = margin(g.interpolation);
            let [w, h] = g.size().map(|n| (n - 1) as f64 + m);
            [[-m, -m], [w, -m], [w, h], [-m, h]].map(|c| g.at(c))
        });
        let [low, high] = hull(corners);
        // Only along the normal does a plane say something beside itself.
        let room = self.normal.map(|n| self.tolerance * n.abs());
        [sub(low, room), add(high, room)]
    }

    fn sample(&self, p: V3) -> VolumeHit<T> {
        let height = self.height(p);
        match self.read_at(height) {
            [Some(a), Some(b)] => {
                let t = (height - self.offsets[a]) / (self.offsets[b] - self.offsets[a]);
                let (low, high) = (self.read(a, p), self.read(b, p));
                let near = if t < 0.5 { low } else { high };
                VolumeHit {
                    reading: blend(&[(low.reading, (1.0 - t) as f32), (high.reading, t as f32)]),
                    sample: near.sample,
                    interpolated: true,
                }
            }
            [Some(k), None] | [None, Some(k)] => self.read(k, p),
            [None, None] => VolumeHit::OUTSIDE,
        }
    }

    fn stretch(&self, from: V3, to: V3) -> Stretch {
        let (start, end) = (self.height(from), self.height(to));
        let point = |t: f64| add(scaled(from, 1.0 - t), scaled(to, t));
        let (mut at, mut height) = (0.0, start);
        if !(start.is_finite() && end.is_finite()) {
            return Stretch::Ends { at };
        }
        loop {
            // Up to there the same planes are read.
            let border = self.next_height(height, end);
            let next = border.map_or(1.0, |h| ((h - start) / (end - start)).clamp(at, 1.0));
            let middle = f64::midpoint(height, border.unwrap_or(end));
            let planes = self.read_at(middle);
            let ends = [at, next].map(point);
            let whole = |t: f64| at + (next - at) * t;
            let found = planes.into_iter().flatten().map(|k| {
                let grid = &self.planes[k];
                let [a, b] = ends.map(|p| grid.locate(p).0);
                match grid.stretch(a, b) {
                    Stretch::Gap { at, why } => (whole(at), Some(why)),
                    Stretch::Ends { at } => (whole(at), None),
                    Stretch::Valid | Stretch::Unknown => (f64::INFINITY, None),
                }
            });
            let first = found.min_by(|(a, _), (b, _)| a.total_cmp(b));
            match first {
                Some((at, Some(why))) => return Stretch::Gap { at, why },
                Some((at, None)) if at.is_finite() => return Stretch::Ends { at },
                Some(_) => {}
                // Between planes there is no value. Below and above all of them the samples end.
                None => {
                    return match self.around(middle) {
                        (Some(_), Some(_)) => Stretch::Gap {
                            at,
                            why: Validity::Missing,
                        },
                        _ => Stretch::Ends { at },
                    };
                }
            }
            let Some(border) = border else {
                return Stretch::Valid;
            };
            (at, height) = (next, border);
        }
    }

    fn spacing(&self, p: V3) -> f64 {
        self.spacings(p)[0]
    }

    fn spacing_along(&self, p: V3, along: V3) -> f64 {
        let around = self.around(self.height(p));
        // The length in steps of the grids and in gaps between them, as for a `Grid3`.
        let rise = (self.gap(around)).map_or(0.0, |gap| dot(along, self.normal) / gap);
        let steps = [around.0, around.1].into_iter().flatten().map(|k| {
            let [a, b, _] = (self.planes[k].rows()).map(|r| dot([r[0], r[1], r[2]], along));
            length([a, b, rise])
        });
        let [least, most] = self.spacings(p);
        (1.0 / steps.fold(0.0, f64::max)).clamp(least, most)
    }

    fn given_on(&self, plane: &Plane) -> Option<&Grid2<T>> {
        self.plane_at(plane)
    }

    fn interpolation(&self) -> Interpolation {
        let cells = |g: &Grid2<T>| g.interpolation == Interpolation::Nearest;
        if self.planes.iter().all(cells) {
            Interpolation::Nearest
        } else {
            Interpolation::Linear
        }
    }
}

/// The values of a volume on the box `from` to `to` of a plane, at `size` places. `keep_going`
/// is asked before each row. When it says no, the work ends and the answer is `None`.
///
/// The outer places lie on the edge of the box. For a volume of cells
/// ([`Interpolation::Nearest`]) each place is the middle of one of `size` equal parts instead, and
/// stands for that part. One part for each cell then shows the cells as they are.
///
/// A gap narrower than the distance between two places can fall between them, so choose `size`
/// by [`Volume::spacing`]. A plane of a [`PlaneStack`] needs no slice, see
/// [`PlaneStack::plane_at`].
///
/// # Errors
/// [`FieldError::Range`] when the box is empty or not finite, [`FieldError::Size`] when a side of
/// `size` is below 2 or above [`crate::grid::MAX_SIDE`] or there are more than [`MAX_SLICE`]
/// places, [`FieldError::Transform`] when the places are too close to tell apart.
pub fn slice<T: Value, S: Volume<T> + ?Sized>(
    volume: &S,
    plane: &Plane,
    from: [f64; 2],
    to: [f64; 2],
    size: [usize; 2],
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<Grid2<T>>, FieldError> {
    let interpolation = volume.interpolation();
    let (from, to) = match interpolation {
        Interpolation::Linear => (from, to),
        Interpolation::Nearest => {
            let half = [0, 1].map(|k| (to[k] - from[k]) / (2 * size[k].max(1)) as f64);
            let inner = |at: [f64; 2], sign: f64| [0, 1].map(|k| at[k] + sign * half[k]);
            (inner(from, 1.0), inner(to, -1.0))
        }
    };
    let (origin, step) = frame(plane, from, to, size)?;
    let count = size[0] * size[1];
    if count > MAX_SLICE {
        return Err(FieldError::Size);
    }
    let mut readings = Vec::with_capacity(count);
    for j in 0..size[1] {
        if !keep_going() {
            return Ok(None);
        }
        let row = add(origin, scaled(step[1], j as f64));
        readings.extend((0..size[0]).map(|i| {
            let p = add(row, scaled(step[0], i as f64));
            volume.sample(p).reading
        }));
    }
    let grid = Grid2::new(size, origin, step, Samples::from_readings(readings))?;
    Ok(Some(grid.with_interpolation(interpolation)))
}

/// The lowest and the highest plane coordinates of the part of `plane` inside a scene box, as
/// [`slice()`] takes them. `None` when the plane misses the box or only touches it.
#[must_use]
pub fn plane_box([low, high]: [V3; 2], plane: &Plane) -> Option<([f64; 2], [f64; 2])> {
    let corner = |i: usize| -> V3 {
        std::array::from_fn(|k| if i >> k & 1 == 0 { low[k] } else { high[k] })
    };
    // A plane on a face of the box is not to miss it by rounding.
    let distance = |p: V3| {
        Some(plane.distance(p))
            .filter(|d| d.abs() > 1e-9)
            .unwrap_or(0.0)
    };
    let mut from = [f64::INFINITY; 2];
    let mut to = [f64::NEG_INFINITY; 2];
    let edges = (0..8).flat_map(|i| (0..3).map(move |k| (i, i | 1 << k)));
    for (a, b) in edges.filter(|(i, j)| i != j) {
        let (p, q) = (corner(a), corner(b));
        let (dp, dq) = (distance(p), distance(q));
        let ends = if dp == 0.0 && dq == 0.0 {
            [p, q]
        } else if (dp <= 0.0) != (dq <= 0.0) || dp == 0.0 || dq == 0.0 {
            [add(p, scaled(sub(q, p), dp / (dp - dq))); 2]
        } else {
            continue;
        };
        for at in ends.map(|e| plane.project(e)) {
            from = [from[0].min(at[0]), from[1].min(at[1])];
            to = [to[0].max(at[0]), to[1].max(at[1])];
        }
    }
    let real = from.iter().chain(&to).all(|v| v.is_finite());
    (real && to[0] - from[0] > 1e-9 && to[1] - from[1] > 1e-9).then_some((from, to))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell as Count;

    use super::*;
    use crate::{ColorScale, Ink, Mapping, Stats};

    fn linear(p: V3) -> f32 {
        (p[0] + 2.0 * p[1] - 3.0 * p[2]) as f32
    }

    /// 9 by 7 by 5 samples, turned 30° about Z and 20° about X, stretched and moved. The values
    /// are those of `linear` in the scene.
    fn turned() -> Grid3 {
        let (s, c) = 30_f64.to_radians().sin_cos();
        let (t, d) = 20_f64.to_radians().sin_cos();
        let turn = Transform::new([
            c, s, 0.0, 0.0, -s, c, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 12.0, -7.0, 3.0, 1.0,
        ])
        .unwrap()
        .after(
            &Transform::new([
                1.0, 0.0, 0.0, 0.0, 0.0, d, t, 0.0, 0.0, -t, d, 0.0, 0.0, 0.0, 0.0, 1.0,
            ])
            .unwrap(),
        );
        let flat = Grid3::new(
            [9, 7, 5],
            [-4.0, -4.5, -1.0],
            [[1.0, 0.0, 0.0], [0.0, 1.5, 0.0], [0.0, 0.0, 0.5]],
            Samples::new(vec![0.0_f32; 315]),
        )
        .unwrap()
        .placed(&turn)
        .unwrap();
        let values: Vec<f32> = (0..315)
            .map(|i| linear(flat.position(i).unwrap()))
            .collect();
        flat.with_samples(Samples::new(values)).unwrap()
    }

    #[test]
    fn a_linear_field_is_exact_on_sections_through_a_turned_grid() {
        let grid = turned();
        assert!((grid.spacing([0.0; 3]) - 0.5).abs() < 1e-12);
        // The steps are 1, 1.5 and 0.5 mm.
        for (step, long) in grid.step().into_iter().zip([1.0, 1.5, 0.5]) {
            let along = scaled(step, 1.0 / length(step));
            assert!((grid.spacing_along([0.0; 3], along) - long).abs() < 1e-12);
        }
        let middle = [12.0, -7.0, 3.0];
        for normal in [
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.4, -0.7, 0.5],
        ] {
            let plane = Plane::across(middle, normal).unwrap();
            let (from, to) = plane_box(grid.bounds(), &plane).unwrap();
            let cut = slice(&grid, &plane, from, to, [41, 37], &|| true)
                .unwrap()
                .unwrap();
            let mut inside = 0;
            for (k, reading) in cut.samples().iter().enumerate() {
                let p = cut.position(k % 41, k / 41);
                assert!(plane.distance(p).abs() < 1e-9);
                let at = grid.back.point(p);
                let covered = (0..3).all(|k| at[k] >= 0.0 && at[k] <= (grid.size[k] - 1) as f64);
                match reading {
                    Reading::Value(v) => {
                        inside += 1;
                        assert!((v - linear(p)).abs() < 2e-5, "{normal:?} {p:?}: {v}");
                    }
                    Reading::None(why) => {
                        assert!(!covered, "{normal:?} {p:?}");
                        assert_eq!(why, Validity::Missing);
                    }
                }
            }
            assert!(inside > 200, "{normal:?}: {inside}");
        }
        // The samples themselves are given back as they are.
        for i in [0, 100, 314] {
            let hit = grid.sample(grid.position(i).unwrap());
            assert_eq!(hit.sample, Some(i));
            assert!(!hit.interpolated);
            assert_eq!(hit.reading, grid.samples().get(i));
        }
        assert_eq!(grid.position(315), None);
        assert_eq!(grid.sample([f64::NAN; 3]), VolumeHit::OUTSIDE);
    }

    #[test]
    fn a_masked_block_takes_the_cells_that_touch_it() {
        let n = 6_usize;
        let blocked = |i: usize| {
            [i % n, i / n % n, i / (n * n)]
                .iter()
                .all(|v| (2..4).contains(v))
        };
        let validity: Vec<Validity> = (0..n * n * n)
            .map(|i| {
                if blocked(i) {
                    Validity::Masked
                } else {
                    Validity::Valid
                }
            })
            .collect();
        let samples = Samples::with_validity(vec![1.0_f32; n * n * n], validity).unwrap();
        let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let grid = Grid3::new([n; 3], [0.0; 3], step, samples).unwrap();
        let masked = Reading::None(Validity::Masked);
        for p in [[2.5; 3], [1.5; 3], [3.9, 2.0, 2.0], [4.5, 3.0, 3.0]] {
            let expected = if p[0] > 4.0 {
                Reading::Value(1.0)
            } else {
                masked
            };
            assert_eq!(grid.sample(p).reading, expected, "{p:?}");
        }
        assert_eq!(grid.sample([1.0, 2.5, 2.5]).reading, Reading::Value(1.0));
        assert_eq!(grid.sample([5.1, 0.0, 0.0]), VolumeHit::OUTSIDE);

        let cells = grid.with_interpolation(Interpolation::Nearest);
        assert_eq!(cells.sample([1.51, 2.0, 2.0]).reading, masked);
        assert_eq!(cells.sample([1.49, 2.0, 2.0]).reading, Reading::Value(1.0));
        assert_eq!(cells.sample([5.4, 0.0, 0.0]).sample, Some(5));
        assert_eq!(cells.bounds(), [[-0.5; 3], [5.5; 3]]);
    }

    fn layer(z: f64, value: impl Fn(V3) -> f32) -> Grid2 {
        let plane = Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap();
        Grid2::over(&plane, [0.0; 2], [4.0, 3.0], [5, 4], |p| {
            Reading::Value(value(p))
        })
        .unwrap()
    }

    #[test]
    fn a_stack_reads_its_planes_and_between_them_only_when_allowed() {
        let heights = [-0.8, -0.1, 0.1, 0.8];
        let planes: Vec<_> = heights.iter().map(|z| layer(*z, linear)).collect();
        let stack = PlaneStack::new(planes, 0.001).unwrap();
        for (offset, z) in stack.offsets().iter().zip(heights) {
            assert!((offset - (z + 0.8)).abs() < 1e-12);
        }
        let hit = stack.sample([1.5, 2.0, 0.1005]);
        assert_eq!(hit.reading, Reading::Value(linear([1.5, 2.0, 0.1])));
        assert_eq!(
            hit.sample.and_then(|s| stack.position(s)),
            Some([2.0, 2.0, 0.1])
        );
        assert_eq!(stack.sample([1.5, 2.0, 0.0]), VolumeHit::OUTSIDE);
        assert_eq!(stack.sample([4.5, 2.0, 0.1]), VolumeHit::OUTSIDE);
        assert_eq!(stack.position(80), None);
        assert!((stack.spacing([1.0, 1.0, 0.0]) - 0.2).abs() < 1e-12);
        assert!((stack.spacing([1.0, 1.0, 9.0]) - 1.0).abs() < 1e-12);
        let middle = [1.0, 1.0, 0.0];
        assert!((stack.spacing_along(middle, [1.0, 0.0, 0.0]) - 1.0).abs() < 1e-12);
        assert!((stack.spacing_along(middle, [0.0, 0.0, 1.0]) - 0.2).abs() < 1e-12);
        for along in [[0.0, 0.0, 1.0], [0.01, 0.0, 1.0]] {
            let beyond = stack.spacing_along([1.0, 1.0, 9.0], along);
            assert!((beyond - 1.0).abs() < 1e-12);
        }

        let joined = stack.with_max_gap(0.3).unwrap();
        let p = [1.5, 2.25, 0.03];
        let hit = joined.sample(p);
        assert!(hit.interpolated);
        assert!((hit.reading.value().unwrap() - linear(p)).abs() < 1e-5);
        assert_eq!(joined.sample([1.5, 2.0, 0.4]), VolumeHit::OUTSIDE);
        assert!(!joined.sample([1.0, 2.0, 0.1]).interpolated);
        assert_eq!(joined.sample([1.0, 2.0, 0.81]), VolumeHit::OUTSIDE);
    }

    #[test]
    fn a_plane_of_a_stack_is_given_as_it_is() {
        let stack = PlaneStack::new(vec![layer(0.0, linear), layer(0.5, linear)], 0.01).unwrap();
        let facing_down = Plane::across([9.0, 9.0, 0.5], [0.0, 0.0, -1.0]).unwrap();
        let own = stack.plane_at(&facing_down).unwrap();
        assert_eq!(
            own.samples().version(),
            stack.planes()[1].samples().version()
        );
        assert!(stack.plane_at(&facing_down.moved(0.1)).is_none());
        let slanted = Plane::across([0.0, 0.0, 0.5], [0.1, 0.0, 1.0]).unwrap();
        assert!(stack.plane_at(&slanted).is_none());
    }

    #[test]
    fn a_slice_stops_when_it_is_told_to() {
        let grid = turned();
        let plane = Plane::across([12.0, -7.0, 3.0], [0.0, 0.0, 1.0]).unwrap();
        let asked = Count::new(0);
        let go = || {
            asked.set(asked.get() + 1);
            asked.get() < 4
        };
        let got = slice(&grid, &plane, [-1.0; 2], [1.0; 2], [8, 100], &go).unwrap();
        assert!(got.is_none());
        assert_eq!(asked.get(), 4);
    }

    #[test]
    fn sizes_and_places_that_cannot_be_are_refused() {
        let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let new = |size, step, n: usize| {
            Grid3::new(size, [0.0; 3], step, Samples::new(vec![0.0_f32; n])).err()
        };
        assert_eq!(new([2; 3], step, 8), None);
        for size in [[0, 2, 2], [usize::MAX, 2, 2], [MAX_SAMPLES, 2, 1]] {
            assert_eq!(new(size, step, 8), Some(FieldError::Size));
        }
        let short = FieldError::Length {
            expected: 8,
            got: 7,
        };
        assert_eq!(new([2; 3], step, 7), Some(short));
        let flat = [step[0], step[1], [1.0, 1.0, 0.0]];
        let nan = [step[0], step[1], [0.0, 0.0, f64::NAN]];
        for step in [flat, nan] {
            assert_eq!(new([2; 3], step, 8), Some(FieldError::Transform));
        }

        let (low, high) = (layer(0.0, linear), layer(1.0, linear));
        let stack = |planes, tolerance| PlaneStack::new(planes, tolerance).err();
        assert_eq!(stack(vec![], 0.1), Some(FieldError::Size));
        for planes in [vec![high, low.clone()], vec![low.clone(), low.clone()]] {
            assert_eq!(stack(planes, 0.1), Some(FieldError::Range));
        }
        assert_eq!(stack(vec![low.clone()], f64::NAN), Some(FieldError::Range));
        let across = Plane::across([0.0, 0.0, 2.0], [1.0, 0.0, 0.0]).unwrap();
        let wall =
            Grid2::over(&across, [0.0; 2], [1.0; 2], [2, 2], |_| Reading::Value(0.0)).unwrap();
        assert_eq!(stack(vec![low, wall], 0.1), Some(FieldError::Transform));

        let grid = turned();
        let err = |from, to, size| slice(&grid, &across, from, to, size, &|| true).err();
        assert_eq!(err([0.0; 2], [0.0, 1.0], [4, 4]), Some(FieldError::Range));
        let endless = [f64::INFINITY, 1.0];
        assert_eq!(err([0.0; 2], endless, [4, 4]), Some(FieldError::Range));
        assert_eq!(err([0.0; 2], [1.0; 2], [1, 4]), Some(FieldError::Size));
        assert_eq!(err([0.0; 2], [1.0; 2], [8192; 2]), Some(FieldError::Size));
    }

    #[test]
    fn the_part_of_a_plane_in_a_box_is_as_large_as_the_box_there() {
        let bounds = [[0.0; 3], [4.0, 3.0, 2.0]];
        for z in [0.0, 1.0, 2.0] {
            let plane = Plane::across([1.0, 1.0, z], [0.0, 0.0, 1.0]).unwrap();
            assert_eq!(
                plane_box(bounds, &plane),
                Some(([-1.0, -1.0], [3.0, 2.0])),
                "{z}"
            );
        }
        // The diagonal plane through a cube, along two edges and two face diagonals.
        let slanted = Plane::across([0.0; 3], [0.0, -1.0, 1.0]).unwrap();
        let (from, to) = plane_box([[0.0; 3], [1.0; 3]], &slanted).unwrap();
        assert!((to[0] - from[0] - 1.0).abs() < 1e-9);
        assert!((to[1] - from[1] - 2_f64.sqrt()).abs() < 1e-9);
        let beside = Plane::across([0.0, 0.0, 2.1], [0.0, 0.0, 1.0]).unwrap();
        assert_eq!(plane_box(bounds, &beside), None);
        let corner = Plane::across([0.0; 3], [1.0, 1.0, 1.0]).unwrap();
        assert_eq!(plane_box(bounds, &corner), None);
    }

    /// Numbers from 0 to 1 that are the same in each run.
    struct Dice(u64);

    impl Dice {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(0x5851_f42d_4c95_7f2d)
                .wrapping_add(0x1405_7b7e_f767_814f);
            (self.0 >> 40) as f64 / (1_u64 << 24) as f64
        }

        fn point(&mut self, [low, high]: [V3; 2]) -> V3 {
            std::array::from_fn(|k| low[k] + (high[k] - low[k]) * self.next())
        }

        fn readings(&mut self, n: usize, gaps: f64) -> Samples {
            Samples::from_readings((0..n).map(|_| {
                let v = self.next();
                if v < gaps / 2.0 {
                    Reading::None(Validity::Masked)
                } else if v < gaps {
                    Reading::None(Validity::Missing)
                } else {
                    Reading::Value(1.0)
                }
            }))
        }
    }

    /// Compares stretches with many points on each. Gives how many were valid, had a gap and left
    /// the samples.
    fn compare_with_points(volume: &dyn Volume<f32>, dice: &mut Dice) -> [usize; 3] {
        const POINTS: usize = 400;
        let mut seen = [0; 3];
        let mut touched = 0;
        for _ in 0..400 {
            let (from, far) = (dice.point(volume.bounds()), dice.point(volume.bounds()));
            let to = add(from, scaled(sub(far, from), dice.next() * 0.5));
            let point = |t: f64| volume.sample(add(scaled(from, 1.0 - t), scaled(to, t)));
            let (kind, first) = match volume.stretch(from, to) {
                Stretch::Valid => (0, 1.0),
                Stretch::Gap { at, .. } => (1, at),
                Stretch::Ends { at } => (2, at),
                Stretch::Unknown => panic!("the cells are known"),
            };
            seen[kind] += 1;
            for i in 0..=POINTS {
                let t = i as f64 / POINTS as f64;
                let has = point(t).reading.value().is_some();
                assert!(has || t > first - 1e-6, "{t} is before {first}");
            }
            // Just after it a point finds the same, unless only a corner was touched.
            let after = |i: i32| point(first + 1e-5 * f64::from(i)).reading;
            if kind > 0 && (1..=50).all(|i| after(i).value().is_some()) {
                touched += 1;
            }
        }
        assert!(touched <= 4, "{touched} have no gap that points find");
        seen
    }

    #[test]
    fn a_stretch_through_a_grid_finds_every_cell_that_points_would() {
        let mut dice = Dice(7);
        // Slanted, turned and with other steps along each side.
        let step = [[1.0, 0.3, 0.0], [-0.2, 0.4, 0.1], [0.05, 0.0, 2.0]];
        for interpolation in [Interpolation::Nearest, Interpolation::Linear] {
            for gaps in [0.02, 0.1] {
                let samples = dice.readings(9 * 8 * 7, gaps);
                let grid = Grid3::new([9, 8, 7], [3.0, -2.0, 1.0], step, samples).unwrap();
                let grid = grid.with_interpolation(interpolation);
                let seen = compare_with_points(&grid, &mut dice);
                assert!(seen.iter().all(|n| *n > 10), "{seen:?}");
            }
        }
    }

    #[test]
    fn a_stretch_through_planes_finds_every_cell_that_points_would() {
        let mut dice = Dice(11);
        let mut planes = |interpolation| -> Vec<Grid2> {
            let heights = [0.0, 0.5, 2.0, 2.2];
            let of = |z| {
                let samples = dice.readings(9 * 8, 0.04);
                let step = [[1.0, 0.0, 0.1], [0.0, 0.7, 0.0]];
                let grid = Grid2::new([9, 8], [0.0, 0.0, z], step, samples).unwrap();
                grid.with_interpolation(interpolation)
            };
            heights.map(of).to_vec()
        };
        let nearest = planes(Interpolation::Nearest);
        let linear = planes(Interpolation::Linear);
        for (planes, tolerance, gap) in [
            (nearest.clone(), 0.2, None),
            (nearest, 0.8, None),
            (linear.clone(), 0.2, Some(1.0)),
            (linear, 0.05, Some(9.0)),
        ] {
            let mut stack = PlaneStack::new(planes, tolerance).unwrap();
            if let Some(gap) = gap {
                stack = stack.with_max_gap(gap).unwrap();
            }
            let seen = compare_with_points(&stack, &mut dice);
            assert!(seen.iter().all(|n| *n > 5), "{tolerance} {gap:?}: {seen:?}");
        }
    }

    /// PV-FIELD-2.3, PV-FIELD-20.2
    #[test]
    fn a_flat_area_keeps_its_value_between_samples() {
        let mut dice = Dice(3);
        let step = [[1.0, 0.0, 0.0], [0.0, 0.7, 0.0], [0.0, 0.0, 0.3]];
        for value in [85.3_f32, 0.1, -1.7, 1234.5] {
            let grid = Grid3::new([5; 3], [0.0; 3], step, Samples::new(vec![value; 125])).unwrap();
            for _ in 0..1000 {
                let p = dice.point(grid.bounds());
                assert_eq!(grid.sample(p).reading, Reading::Value(value), "{p:?}");
            }
            let plane = Plane::across([2.0, 1.0, 0.5], [0.3, 0.2, 1.0]).unwrap();
            let (from, to) = plane_box(grid.bounds(), &plane).unwrap();
            let cut = slice(&grid, &plane, from, to, [40, 37], &|| true);
            let stats = Stats::of(cut.unwrap().unwrap().samples().iter());
            assert_eq!(stats.bounds, Some((value, value)));
        }
        // Rising up to a flat area at the end of the scale.
        let samples = (0..125).map(|i| (10.0 * (i % 5) as f32).min(25.3));
        let grid = Grid3::new(
            [5; 3],
            [0.0; 3],
            step,
            Samples::new(samples.collect::<Vec<_>>()),
        );
        let grid = grid.unwrap();
        let of_samples = Stats::of(grid.samples().iter());
        let scale = ColorScale::automatic(Mapping::Linear, &of_samples);
        let scale = scale.unwrap().unwrap();
        for _ in 0..3000 {
            let reading = grid.sample(dice.point(grid.bounds())).reading;
            assert!(matches!(scale.paint(reading), Ink::Color(_)), "{reading:?}");
        }
    }

    /// PV-FIELD-20.6
    #[test]
    fn places_in_a_slice_of_cells_are_the_middles_of_equal_parts() {
        for (origin, step) in [(0.3, 0.7), (0.1, 0.1), (5.0, 0.05)] {
            let steps = [[step, 0.0, 0.0], [0.0, step, 0.0], [0.0, 0.0, step]];
            let values = Samples::new((0..1000).map(|i| i as f32).collect::<Vec<_>>());
            let grid = Grid3::new([10; 3], [origin; 3], steps, values).unwrap();
            let grid = grid.with_interpolation(Interpolation::Nearest);
            let plane = Plane::across([origin; 3], [0.0, 0.0, 1.0]).unwrap();
            let (from, to) = plane_box(grid.bounds(), &plane).unwrap();
            let cut = slice(&grid, &plane, from, to, [10; 2], &|| true);
            let cut = cut.unwrap().unwrap();
            assert!(cut.samples().iter().eq(grid.samples().iter().take(100)));
            for (k, reading) in cut.samples().iter().enumerate() {
                let there = grid.position(k).unwrap();
                assert!(length(sub(cut.position(k % 10, k / 10), there)) < 1e-9);
                assert_eq!(reading, grid.samples().get(k));
            }
            // The corners of the box are in the outer cells, whatever rounding does to them.
            let [low, high] = grid.bounds();
            assert_eq!(grid.sample(low).sample, Some(0), "{origin}");
            assert_eq!(grid.sample(high).sample, Some(999), "{origin}");
        }
    }

    /// PV-FIELD-20.5
    #[test]
    fn a_stack_is_no_larger_than_its_planes() {
        let at = |z: f64| {
            let plane = Plane::across([0.0, 0.0, z], [0.0, 0.0, 1.0]).unwrap();
            let value = |p: V3| Reading::Value(linear(p));
            Grid2::over(&plane, [-9.0, -6.0], [9.0, 6.0], [19, 13], value).unwrap()
        };
        let stack = PlaneStack::new(vec![at(0.0), at(1.0)], 0.005).unwrap();
        let stack = stack.with_max_gap(1.0).unwrap();
        assert_eq!(stack.bounds(), [[-9.0, -6.0, -0.005], [9.0, 6.0, 1.005]]);
        let half = Plane::across([0.0, 0.0, 0.5], [0.0, 0.0, 1.0]).unwrap();
        let (from, to) = plane_box(stack.bounds(), &half).unwrap();
        let cut = slice(&stack, &half, from, to, [37, 25], &|| true);
        let cut = cut.unwrap().unwrap();
        assert!(cut.samples().iter().all(|r| r.value().is_some()));
    }

    #[test]
    fn borders_belong_to_the_cell_a_point_there_is_read_from() {
        let masked = |cell: [usize; 2], interpolation| {
            let readings = (0..9).map(|i| {
                if [i % 3, i / 3] == cell {
                    Reading::None(Validity::Masked)
                } else {
                    Reading::Value(1.0_f32)
                }
            });
            let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
            let grid = Grid2::new([3, 3], [0.0; 3], step, Samples::from_readings(readings));
            grid.unwrap().with_interpolation(interpolation)
        };
        let cells = masked([1, 1], Interpolation::Nearest);
        let gap = |at| Stretch::Gap {
            at,
            why: Validity::Masked,
        };
        let close = |a: Stretch, b: Stretch| match (a, b) {
            (Stretch::Gap { at: a, why: w }, Stretch::Gap { at: b, why: v }) => {
                w == v && (a - b).abs() < 1e-8
            }
            (Stretch::Ends { at: a }, Stretch::Ends { at: b }) => (a - b).abs() < 1e-8,
            (a, b) => a == b,
        };
        for (from, to, want) in [
            // Along the lower edges of the cell, which are its own, and along the upper ones.
            ([0.5, 0.0], [0.5, 1.0], gap(0.5)),
            ([1.5, 0.0], [1.5, 2.0], Stretch::Valid),
            // Through its corners. Only the lowest one is its own.
            ([0.0, 1.0], [1.0, 0.0], gap(0.5)),
            ([1.0, 0.0], [0.0, 1.0], gap(0.5)),
            ([1.0, 2.0], [2.0, 1.0], Stretch::Valid),
            ([0.0, 2.0], [0.499, 1.501], Stretch::Valid),
            // Up to an edge, and a single point.
            ([0.0, 1.0], [0.5, 1.0], gap(1.0)),
            ([2.0, 1.0], [1.5, 1.0], Stretch::Valid),
            ([1.0, 1.0], [1.0, 1.0], gap(0.0)),
            ([2.0, 1.0], [2.0, 1.0], Stretch::Valid),
            // The outer cells are whole.
            ([2.0, 0.0], [2.5, 0.0], Stretch::Valid),
            ([2.0, 0.0], [3.0, 0.0], Stretch::Ends { at: 0.5 }),
            ([0.0, 0.0], [-1.0, 0.0], Stretch::Ends { at: 0.5 }),
            ([5.0, 0.0], [6.0, 0.0], Stretch::Ends { at: 0.0 }),
            ([f64::NAN, 0.0], [1.0, 0.0], Stretch::Ends { at: 0.0 }),
            ([-1e300, 0.0], [1e300, 0.0], Stretch::Ends { at: 0.0 }),
        ] {
            let got = cells.stretch(from, to);
            assert!(close(got, want), "{from:?} {to:?}: {got:?}, not {want:?}");
        }
        // Between samples a value needs all of them, and on a row that row alone.
        let mixed = masked([1, 2], Interpolation::Linear);
        for (from, to, want) in [
            ([0.0, 1.0], [2.0, 1.0], Stretch::Valid),
            ([0.0, 0.5], [1.5, 0.75], Stretch::Valid),
            ([0.5, 0.5], [0.5, 1.5], gap(0.5)),
            ([0.0, 1.5], [0.0, 2.0], Stretch::Valid),
            ([0.0, 2.0], [0.5, 2.0], gap(0.0)),
            ([0.0, 0.0], [2.0, 0.0], Stretch::Valid),
            ([1.0, 0.0], [1.0, -0.1], Stretch::Ends { at: 0.0 }),
        ] {
            let got = mixed.stretch(from, to);
            assert!(close(got, want), "{from:?} {to:?}: {got:?}, not {want:?}");
        }
    }
}
