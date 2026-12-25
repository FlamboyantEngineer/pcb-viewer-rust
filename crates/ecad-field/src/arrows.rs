//! From vectors at points to the arrows a renderer draws.

use std::collections::HashMap;

use crate::geometry::{V3, add, dot, length, scaled, sub, unit};
use crate::{FieldError, Grid2, Plane, Reading, Samples, Transform, Value};

/// The axes a vector's components run along.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Basis {
    /// The axes of the scene.
    #[default]
    World,
    /// The axes of something placed by this transform. It turns directions; the magnitude stays
    /// the one given, also when the transform scales.
    Local(Transform),
}

impl Basis {
    /// Components along the plane's `u`, its `v` and its normal: the tangent basis of a flat
    /// surface.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when the plane's axes are not usable.
    pub fn of_plane(plane: &Plane) -> Result<Self, FieldError> {
        let [u, v, n] = [plane.u(), plane.v(), plane.normal()];
        Transform::new([
            u[0], u[1], u[2], 0.0, v[0], v[1], v[2], 0.0, n[0], n[1], n[2], 0.0, 0.0, 0.0, 0.0, 1.0,
        ])
        .map(Self::Local)
    }

    /// The vector along the axes of the scene.
    #[must_use]
    pub fn world(&self, v: [f32; 3]) -> V3 {
        let v = v.map(f64::from);
        match self {
            Self::World => v,
            Self::Local(t) => unit(t.direction(v)).map_or([0.0; 3], |to| scaled(to, length(v))),
        }
    }
}

/// How long an arrow is for a magnitude.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ArrowLength {
    /// All as long as the longest: only the direction is shown.
    Direction,
    /// In proportion, up to the longest.
    Proportional {
        /// Millimetres per unit of the field.
        mm_per_unit: f64,
    },
    /// By the logarithm, from [`SHORTEST`] of the longest at `lowest` and below, to the longest
    /// at `highest` and above.
    Log {
        /// The magnitude of the shortest arrows, above 0.
        lowest: f32,
        /// The magnitude of the longest arrows.
        highest: f32,
    },
}

/// The shortest arrow of [`ArrowLength::Log`] as a part of the longest. It still shows a
/// direction.
pub const SHORTEST: f64 = 0.1;

/// Which arrows are made and how large they are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ArrowStyle {
    /// The length for a magnitude.
    pub length: ArrowLength,
    /// The longest an arrow gets, in millimetres.
    pub longest_mm: f64,
    /// Least distance between arrows in millimetres. 0 gives every sample one.
    pub spacing_mm: f64,
    /// The head's part of an arrow's length, from 0 to 1.
    pub head: f64,
    /// Most arrows and dots made together.
    pub most: usize,
}

impl ArrowStyle {
    /// A style with a head of 0.3 and at most 20 000 arrows.
    #[must_use]
    pub fn new(length: ArrowLength, longest_mm: f64, spacing_mm: f64) -> Self {
        Self {
            length,
            longest_mm,
            spacing_mm,
            head: 0.3,
            most: 20_000,
        }
    }

    fn check(&self) -> Result<(), FieldError> {
        let above_zero = |v: f64| v.is_finite() && v > 0.0;
        let length = match self.length {
            ArrowLength::Direction => true,
            ArrowLength::Proportional { mm_per_unit } => above_zero(mm_per_unit),
            ArrowLength::Log { lowest, highest } => {
                above_zero(lowest.into()) && highest.is_finite() && highest > lowest
            }
        };
        let spacing = self.spacing_mm == 0.0 || above_zero(self.spacing_mm);
        if length && spacing && above_zero(self.longest_mm) && (0.0..=1.0).contains(&self.head) {
            Ok(())
        } else {
            Err(FieldError::Range)
        }
    }

    /// The length in millimetres, and whether the longest cut it short.
    fn millimetres(&self, magnitude: f64) -> (f64, bool) {
        let part = match self.length {
            ArrowLength::Direction => return (self.longest_mm, false),
            ArrowLength::Proportional { mm_per_unit } => magnitude * mm_per_unit / self.longest_mm,
            ArrowLength::Log { lowest, highest } => {
                let [m, low, high] = [magnitude, lowest.into(), highest.into()].map(f64::ln);
                SHORTEST + (1.0 - SHORTEST) * ((m - low) / (high - low)).max(0.0)
            }
        };
        // Reaching the end of the scale is not beyond it, whatever rounding says.
        (self.longest_mm * part.min(1.0), part > 1.0 + 1e-6)
    }
}

/// One arrow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrow {
    /// Where its tail is: the place of the sample, unless [`Arrows::within`] slid it.
    pub from: V3,
    /// From tail to tip, in millimetres of the scene. Never without a direction.
    pub vector: V3,
    /// The magnitude of the vector shown, in the field's unit, for its colour.
    pub magnitude: f32,
    /// Index of the sample.
    pub sample: usize,
    /// The place of the sample, where the vector holds.
    pub at: V3,
    /// Whether it is shorter than its magnitude asks for.
    pub shortened: bool,
}

/// A sample whose vector is 0 and so has no direction. A renderer draws a dot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Still {
    /// The place of the sample.
    pub at: V3,
    /// Index of the sample.
    pub sample: usize,
}

/// The arrows of a field.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Arrows {
    /// The arrows, by sample.
    pub items: Vec<Arrow>,
    /// Samples with a vector of 0, by sample.
    pub zero: Vec<Still>,
    /// Chosen samples that have no value, or no usable place or normal.
    pub skipped: usize,
    /// Arrows that are [`Arrow::shortened`]: by the longest allowed or by [`Self::within`].
    pub shortened: usize,
    /// Whether arrows lie farther apart than asked, because there would be too many.
    pub truncated: bool,
    /// Vectors that lost a greater part than allowed when only their part along the surface was
    /// kept.
    pub off_surface: usize,
    /// The greatest part lost that way: from 0, along the surface, to 1, across it.
    pub most_removed: f64,
    /// The head's part of an arrow's length.
    pub head: f64,
}

/// Parts of an arrow's length that are looked at to keep it in a region.
const PARTS: u32 = 16;

impl Arrows {
    /// Keeps the arrows within a region, such as the copper a current flows in. An arrow that
    /// would leave it slides back along itself until it fits, still over its sample. One longer
    /// than the region is there gets cut and counts as [`Self::shortened`]; one that has no room
    /// at all counts as [`Self::skipped`].
    ///
    /// `inside` is asked at every 1/16 of an arrow, so a narrower gap can be missed.
    #[must_use]
    pub fn within(mut self, inside: impl Fn(V3) -> bool) -> Self {
        self.zero.retain(|s| inside(s.at));
        let mut kept = Vec::with_capacity(self.items.len());
        for arrow in self.items {
            let step = scaled(arrow.vector, 1.0 / f64::from(PARTS));
            let run = |sign: f64, most: u32| {
                let free = |n: &u32| inside(add(arrow.at, scaled(step, sign * f64::from(*n))));
                (1..=most).take_while(free).count() as u32
            };
            let ahead = if inside(arrow.at) { run(1.0, PARTS) } else { 0 };
            let back = if inside(arrow.at) {
                run(-1.0, PARTS - ahead)
            } else {
                0
            };
            let parts = ahead + back;
            if parts == 0 {
                self.skipped += 1;
                continue;
            }
            kept.push(Arrow {
                from: sub(arrow.at, scaled(step, f64::from(back))),
                vector: scaled(step, f64::from(parts)),
                shortened: arrow.shortened || parts < PARTS,
                ..arrow
            });
        }
        self.shortened = kept.iter().filter(|a| a.shortened).count();
        self.items = kept;
        self
    }
}

/// Keeps only the part of each vector along a surface, as for a surface current.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Surface<'a> {
    /// The surface's normal at each point, of any length.
    pub normals: &'a [V3],
    /// The part of a vector's length, from 0 to 1, that may point off the surface before
    /// [`Arrows::off_surface`] counts it.
    pub allowed: f64,
}

/// The least distance between two places of the lattice that `a` and `b` span.
fn closest(mut a: V3, mut b: V3) -> f64 {
    loop {
        if length(b) < length(a) {
            (a, b) = (b, a);
        }
        let rest = sub(b, scaled(a, (dot(a, b) / dot(a, a)).round()));
        // Written so that a NaN ends it too.
        if !(length(rest) < length(b) * (1.0 - 1e-12)) {
            return length(a);
        }
        b = rest;
    }
}

/// Arrows at the samples of a grid. They stand at every so many samples along each side, the
/// same ones each time.
///
/// With `along`, vectors keep only their part in the grid's plane; its value is
/// [`Surface::allowed`]. No arrow stands at a sample without a value. The tip of one beside a
/// boundary can still reach over it, so keep the longest arrow near the spacing.
///
/// # Errors
/// [`FieldError::Range`] when the style or `along` holds a number that is not usable.
pub fn on_grid(
    grid: &Grid2<[f32; 3]>,
    basis: &Basis,
    style: &ArrowStyle,
    along: Option<f64>,
) -> Result<Arrows, FieldError> {
    let mut maker = Maker::new(basis, style, along)?;
    let size = grid.size();
    let mut stride = grid.step().map(|s| {
        // The cast saturates; no side has that many samples.
        ((style.spacing_mm / length(s) - 1e-9).ceil() as usize).clamp(1, crate::grid::MAX_SIDE)
    });
    let count = |stride: [usize; 2]| size[0].div_ceil(stride[0]) * size[1].div_ceil(stride[1]);
    if style.most == 0 {
        maker.out.truncated = true;
        return Ok(maker.out);
    }
    let too_close = |stride: [usize; 2]| {
        let [a, b] = [0, 1].map(|k| scaled(grid.step()[k], stride[k] as f64));
        // In a single row or column only its own stride counts, which is long enough from the start.
        let is_grid = stride[0] < size[0] && stride[1] < size[1];
        is_grid && closest(a, b) < style.spacing_mm * (1.0 - 1e-8)
    };
    loop {
        let too_many = count(stride) > style.most;
        maker.out.truncated |= too_many;
        if !too_many && !too_close(stride) {
            break;
        }
        // The denser side gives way first, so the arrows stay evenly spread.
        let gap = [0, 1].map(|k| {
            if stride[k] >= size[k] {
                f64::INFINITY
            } else {
                length(grid.step()[k]) * stride[k] as f64
            }
        });
        stride[usize::from(gap[1] < gap[0])] += 1;
    }
    let normal = grid.normal();
    let first = [0, 1].map(|k| (size[k] - 1) % stride[k] / 2);
    for j in (first[1]..size[1]).step_by(stride[1]) {
        for i in (first[0]..size[0]).step_by(stride[0]) {
            let sample = j * size[0] + i;
            let reading = grid.samples().get(sample);
            maker.put(sample, grid.position(i, j), reading, normal);
        }
    }
    Ok(maker.out)
}

/// Arrows at any points, as on a curved surface or in a volume. In the order given, each point with a
/// value gets one, unless it lies nearer than the spacing to a point that has one.
///
/// # Errors
/// [`FieldError::Length`] when the vectors or normals are not one per point,
/// [`FieldError::Range`] when a number of the style or the surface is not usable.
pub fn at_points(
    points: &[V3],
    vectors: &Samples<[f32; 3]>,
    basis: &Basis,
    style: &ArrowStyle,
    surface: Option<Surface<'_>>,
) -> Result<Arrows, FieldError> {
    let mut maker = Maker::new(basis, style, surface.map(|s| s.allowed))?;
    let normals = surface.map(|s| s.normals);
    for got in [Some(vectors.len()), normals.map(<[V3]>::len)] {
        if let Some(got) = got.filter(|n| *n != points.len()) {
            return Err(FieldError::Length {
                expected: points.len(),
                got,
            });
        }
    }
    // The chosen points by the cube they lie in, which is as wide as the spacing.
    let mut cubes: HashMap<[i64; 3], Vec<V3>> = HashMap::new();
    let mut is_free = |p: V3| {
        if style.spacing_mm == 0.0 {
            return true;
        }
        let near = |q: &V3| length(sub(*q, p)) < style.spacing_mm * (1.0 - 1e-9);
        let cube = p.map(|v| (v / style.spacing_mm).floor() as i64);
        // Its own cube first, where most points are turned away.
        let beside = [0, -1, 1];
        let taken = (beside.iter())
            .flat_map(|x| beside.iter().map(move |y| [*x, *y]))
            .flat_map(|[x, y]| beside.iter().map(move |z| [x, y, *z]))
            .map(|by| std::array::from_fn(|k| cube[k].saturating_add(by[k])))
            .any(|cube: [i64; 3]| cubes.get(&cube).is_some_and(|c| c.iter().any(near)));
        if !taken {
            cubes.entry(cube).or_default().push(p);
        }
        !taken
    };
    let mut chosen = Vec::new();
    for (i, p) in points.iter().enumerate() {
        if vectors.get(i).value().is_none() || !p.iter().all(|v| v.is_finite()) {
            maker.out.skipped += 1;
        } else if is_free(*p) {
            chosen.push(i);
        }
    }
    maker.out.truncated = chosen.len() > style.most;
    let stride = chosen.len().div_ceil(style.most.max(1)).max(1);
    for &i in chosen.iter().step_by(stride).take(style.most) {
        let normal = normals.map_or([0.0; 3], |n| n[i]);
        maker.put(i, points[i], vectors.get(i), normal);
    }
    Ok(maker.out)
}

struct Maker<'a> {
    basis: &'a Basis,
    style: &'a ArrowStyle,
    along: Option<f64>,
    out: Arrows,
}

impl<'a> Maker<'a> {
    fn new(
        basis: &'a Basis,
        style: &'a ArrowStyle,
        along: Option<f64>,
    ) -> Result<Self, FieldError> {
        style.check()?;
        if along.is_some_and(|a| !(0.0..=1.0).contains(&a)) {
            return Err(FieldError::Range);
        }
        Ok(Self {
            basis,
            style,
            along,
            out: Arrows {
                head: style.head,
                ..Arrows::default()
            },
        })
    }

    fn put(&mut self, sample: usize, from: V3, reading: Reading<[f32; 3]>, normal: V3) {
        let Some(given) = reading.value().filter(Value::is_finite) else {
            self.out.skipped += 1;
            return;
        };
        let mut v = self.basis.world(given);
        if let Some(allowed) = self.along {
            let Some(n) = unit(normal) else {
                self.out.skipped += 1;
                return;
            };
            let (whole, across) = (length(v), dot(v, n));
            v = sub(v, scaled(n, across));
            if whole > 0.0 {
                let removed = (across.abs() / whole).min(1.0);
                self.out.most_removed = self.out.most_removed.max(removed);
                // Rounding tilts a vector in the surface by far less.
                self.out.off_surface += usize::from(removed > allowed + 1e-6);
            }
            // What rounding leaves of a vector across the surface has no direction.
            if length(v) <= whole * 1e-9 {
                v = [0.0; 3];
            }
        }
        let magnitude = length(v);
        let Some(direction) = unit(v) else {
            self.out.zero.push(Still { at: from, sample });
            return;
        };
        let (mm, cut) = self.style.millimetres(magnitude);
        self.out.shortened += usize::from(cut);
        self.out.items.push(Arrow {
            from,
            vector: scaled(direction, mm),
            magnitude: magnitude as f32,
            sample,
            at: from,
            shortened: cut,
        });
    }
}

impl Arrow {
    /// Where its tip is.
    #[must_use]
    pub fn tip(&self) -> V3 {
        add(self.from, self.vector)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Validity;

    const STEPS: [V3; 2] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

    fn near(a: V3, b: V3) -> bool {
        length(sub(a, b)) < 1e-6
    }

    fn grid(size: [usize; 2], vectors: Samples<[f32; 3]>) -> Grid2<[f32; 3]> {
        Grid2::new(size, [0.0; 3], STEPS, vectors).unwrap()
    }

    fn style(length: ArrowLength) -> ArrowStyle {
        ArrowStyle::new(length, 2.0, 0.0)
    }

    #[test]
    fn arrows_slide_to_stay_in_their_region_and_keep_their_length() {
        let points = [
            [0.2, 0.0, 0.0],
            [2.8, 0.0, 0.0],
            [1.5, 0.0, 0.0],
            [9.0, 0.0, 0.0],
        ];
        let vectors = Samples::new(vec![[2.0, 0.0, 0.0]; 4]);
        let style = ArrowStyle::new(ArrowLength::Direction, 1.0, 0.0);
        let made = at_points(&points, &vectors, &Basis::World, &style, None).unwrap();
        // A strip from 0 to 3, then one too narrow for an arrow.
        let strip = |p: V3| (0.0..=3.0).contains(&p[0]);
        let kept = made.clone().within(strip);
        assert_eq!((kept.items.len(), kept.skipped, kept.shortened), (3, 1, 0));
        for a in &kept.items {
            assert!(strip(a.from) && strip(a.tip()), "{a:?}");
            assert!((length(a.vector) - 1.0).abs() < 1e-12);
            assert_eq!(a.at, points[a.sample]);
        }
        assert_eq!(kept.items[0].from, points[0], "moved without a need");
        let narrow = made.within(|p| (1.2..=1.8).contains(&p[0]));
        assert_eq!((narrow.items.len(), narrow.shortened), (1, 1));
        let cut = narrow.items[0];
        assert!(cut.from[0] >= 1.2 && cut.tip()[0] <= 1.8 && length(cut.vector) > 0.4);
    }

    #[test]
    fn lengths_follow_the_style_and_magnitudes_stay() {
        let row = grid(
            [4, 1],
            Samples::new(vec![
                [1.0, 0.0, 0.0],
                [0.0, 10.0, 0.0],
                [0.0, 0.0, 100.0],
                [1000.0, 0.0, 0.0],
            ]),
        );
        let lengths = |l| {
            let a = on_grid(&row, &Basis::World, &style(l), None).unwrap();
            let m: Vec<f32> = a.items.iter().map(|a| a.magnitude).collect();
            assert_eq!(m, [1.0, 10.0, 100.0, 1000.0]);
            let l: Vec<f64> = a.items.iter().map(|a| length(a.vector)).collect();
            (l, a.shortened)
        };
        let close = |(got, cut): (Vec<f64>, usize), want: [f64; 4], n| {
            assert_eq!(cut, n);
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 1e-6, "{got:?}");
            }
        };
        close(lengths(ArrowLength::Direction), [2.0; 4], 0);
        let by_size = ArrowLength::Proportional { mm_per_unit: 0.02 };
        close(lengths(by_size), [0.02, 0.2, 2.0, 2.0], 1);
        let log = ArrowLength::Log {
            lowest: 10.0,
            highest: 1000.0,
        };
        close(lengths(log), [0.2, 0.2, 1.1, 2.0], 0);
    }

    #[test]
    fn zero_and_masked_vectors_give_no_arrow() {
        let vectors = Samples::with_validity(
            vec![
                [0.0; 3],
                [1.0, 0.0, 0.0],
                [f32::NAN, 0.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
            vec![
                Validity::Valid,
                Validity::Masked,
                Validity::Valid,
                Validity::Valid,
            ],
        )
        .unwrap();
        let log = ArrowLength::Log {
            lowest: 1.0,
            highest: 2.0,
        };
        let places: Vec<V3> = (0..4).map(|i| [f64::from(i), 0.0, 0.0]).collect();
        let s = style(log);
        for a in [
            on_grid(&grid([4, 1], vectors.clone()), &Basis::World, &s, None).unwrap(),
            at_points(&places, &vectors, &Basis::World, &s, None).unwrap(),
        ] {
            let at = [0.0; 3];
            assert_eq!(a.zero, [Still { at, sample: 0 }]);
            assert_eq!(a.skipped, 2);
            assert_eq!(a.items.len(), 1);
            assert_eq!(a.items[0].sample, 3);
            assert!(near(a.items[0].tip(), [3.0, 0.2, 0.0]));
        }
    }

    #[test]
    fn local_vectors_turn_with_their_basis_and_keep_their_magnitude() {
        // A quarter turn about Z at three times the size.
        let t = Transform::new([
            0.0, 3.0, 0.0, 0.0, -3.0, 0.0, 0.0, 0.0, 0.0, 0.0, 3.0, 0.0, 7.0, 0.0, 0.0, 1.0,
        ])
        .unwrap();
        assert!(near(
            Basis::Local(t).world([5.0, 0.0, 0.0]),
            [0.0, 5.0, 0.0]
        ));
        let below = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap().reversed();
        let tangent = Basis::of_plane(&below).unwrap();
        assert!(near(tangent.world([1.0, 2.0, 3.0]), [-1.0, 2.0, -3.0]));
    }

    #[test]
    fn spacing_picks_a_regular_subset_and_the_limit_widens_it() {
        let g = grid([11, 11], Samples::new(vec![[1.0, 0.0, 0.0]; 121]));
        let mut s = ArrowStyle::new(ArrowLength::Direction, 1.0, 4.0);
        let made = |s: &ArrowStyle| on_grid(&g, &Basis::World, s, None).unwrap();
        let a = made(&s);
        let columns: Vec<usize> = a.items.iter().take(3).map(|a| a.sample).collect();
        assert_eq!((columns, a.items.len()), (vec![12, 16, 20], 9));
        assert!(!a.truncated);
        assert_eq!(a, made(&s));
        s.spacing_mm = 0.0;
        s.most = 30;
        let a = made(&s);
        assert!(a.truncated && a.items.len() <= 30 && a.items.len() >= 15);
        s.most = 0;
        assert_eq!((made(&s).items.len(), made(&s).truncated), (0, true));

        let places: Vec<V3> = (0..100).map(|i| [f64::from(i) * 0.1, 0.0, 0.0]).collect();
        let v = Samples::new(vec![[0.0, 1.0, 0.0]; 100]);
        let mut s = ArrowStyle::new(ArrowLength::Direction, 1.0, 2.5);
        let picked = |s: &ArrowStyle| {
            let a = at_points(&places, &v, &Basis::World, s, None).unwrap();
            let samples: Vec<usize> = a.items.iter().map(|a| a.sample).collect();
            (samples, a.truncated)
        };
        assert_eq!(picked(&s), (vec![0, 25, 50, 75], false));
        s.most = 2;
        assert_eq!(picked(&s), (vec![0, 50], true));
    }

    #[test]
    fn surface_vectors_lose_what_points_off_the_surface_and_say_so() {
        let v = Samples::new(vec![[3.0, 0.0, 4.0], [3.0, 0.0, 0.03], [0.0, 0.0, 2.0]]);
        let s = style(ArrowLength::Proportional { mm_per_unit: 0.1 });
        let a = on_grid(&grid([3, 1], v.clone()), &Basis::World, &s, Some(0.1)).unwrap();
        assert_eq!((a.items.len(), a.zero.len()), (2, 1));
        for arrow in &a.items {
            assert!(near(arrow.vector, [0.3, 0.0, 0.0]));
            assert!((arrow.magnitude - 3.0).abs() < 1e-6);
        }
        assert_eq!(a.off_surface, 2);
        assert!((a.most_removed - 1.0).abs() < 1e-12);

        let normals = [[0.0, 0.0, 2.0], [0.0; 3], [1.0, 0.0, 0.0]];
        let places = [[0.0; 3], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        let surface = |normals| {
            let allowed = 0.9;
            Some(Surface { normals, allowed })
        };
        let a = at_points(&places, &v, &Basis::World, &s, surface(&normals)).unwrap();
        assert_eq!((a.skipped, a.off_surface, a.items.len()), (1, 0, 2));
        assert!(near(a.items[1].vector, [0.0, 0.0, 0.2]));
        let short = at_points(&places, &v, &Basis::World, &s, surface(&normals[..2]));
        assert_eq!(
            short,
            Err(FieldError::Length {
                expected: 3,
                got: 2
            })
        );
    }

    /// PV-FIELD-31.3
    #[test]
    fn no_two_arrows_stand_nearer_than_the_spacing() {
        let mut state = 9_u64;
        let mut random = move || {
            state = (state.wrapping_mul(0x5851_f42d_4c95_7f2d)).wrapping_add(0x1405_7b7e_f767_814f);
            (state >> 40) as f64 / (1_u64 << 24) as f64
        };
        let apart = |made: &Arrows, least: f64| {
            for (i, a) in made.items.iter().enumerate() {
                for b in &made.items[..i] {
                    let far = length(sub(a.at, b.at));
                    assert!(far >= least - 1e-8, "{far}: {:?} {:?}", a.at, b.at);
                }
            }
        };
        let points: Vec<V3> = (0..3000)
            .map(|_| [random() * 10.0 - 5.0, random() * 10.0 - 5.0, random() * 0.5])
            .collect();
        let vectors = Samples::new(vec![[1.0, 0.0, 0.0]; points.len()]);
        let style = ArrowStyle::new(ArrowLength::Direction, 1.0, 1.0);
        let made = at_points(&points, &vectors, &Basis::World, &style, None).unwrap();
        apart(&made, 1.0);
        for p in &points {
            let near = |a: &Arrow| length(sub(a.at, *p)) <= 1.0;
            assert!(made.items.iter().any(near), "{p:?} has none beside it");
        }
        // Rhombic cells whose short diagonal is shorter than their sides.
        let vectors = Samples::new(vec![[1.0, 0.0, 0.0]; 400]);
        let (s, c) = 26_f64.to_radians().sin_cos();
        for step in [
            [[1.0, 0.0, 0.0], [c, s, 0.0]],
            [[1.0, 0.0, 0.0], [5.1, 0.3, 0.0]],
        ] {
            let grid = Grid2::new([20, 20], [0.0; 3], step, vectors.clone()).unwrap();
            for spacing in [1.0, 2.5] {
                let style = ArrowStyle::new(ArrowLength::Direction, 1.0, spacing);
                let made = on_grid(&grid, &Basis::World, &style, None).unwrap();
                assert!(made.items.len() > 10 && !made.truncated);
                apart(&made, spacing);
            }
        }
    }

    /// PV-FIELD-31.2, PV-FIELD-31.7
    #[test]
    fn an_arrow_cut_twice_counts_once() {
        let vectors = Samples::new(vec![[9.0, 0.0, 0.0]]);
        let long = style(ArrowLength::Proportional { mm_per_unit: 1.0 });
        let made = at_points(&[[0.0; 3]], &vectors, &Basis::World, &long, None).unwrap();
        assert_eq!(made.shortened, 1);
        assert_eq!(made.clone().within(|p| p[0].abs() < 0.5).shortened, 1);
        let none = made.within(|_| false);
        assert_eq!((none.shortened, none.skipped), (0, 1));
    }

    #[test]
    fn styles_that_cannot_be_drawn_are_refused() {
        let g = grid([1, 1], Samples::new(vec![[1.0, 0.0, 0.0]]));
        let good = style(ArrowLength::Direction);
        let log = |lowest, highest| style(ArrowLength::Log { lowest, highest });
        for bad in [
            log(0.0, 1.0),
            log(2.0, 1.0),
            log(1.0, f32::NAN),
            style(ArrowLength::Proportional { mm_per_unit: -1.0 }),
            ArrowStyle {
                longest_mm: f64::INFINITY,
                ..good
            },
            ArrowStyle {
                spacing_mm: f64::NAN,
                ..good
            },
            ArrowStyle { head: 1.5, ..good },
        ] {
            let made = on_grid(&g, &Basis::World, &bad, None);
            assert_eq!(made, Err(FieldError::Range), "{bad:?}");
        }
        assert!(on_grid(&g, &Basis::World, &good, Some(f64::NAN)).is_err());
    }
}
