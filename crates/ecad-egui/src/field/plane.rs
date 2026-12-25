//! Values on a plane of its own, through or beside the bodies of a scene.

use std::sync::Arc;

use ecad_field::geometry::{add, scaled, sub};
use ecad_field::{
    ColorScale, Contours, FieldError, FieldInfo, Grid2, Interpolation, Plane, Reading, Samples,
    Stats, Transform, V3, Validity, Volume, contours, plane_box, slice,
};

use super::Inspect;
use super::layer::{FieldLayer, ResultSurface, SurfaceSamples};
use crate::scene3d::Scene3dData;

/// How far the values of a flat mesh may lie from the plane it is given for, in millimetres.
const FLAT: f64 = 1e-3;
/// More lines of equal value than this hide the colours.
const MOST_LEVELS: usize = 60;
/// Most pieces of lines of equal value in one plane.
const MOST_PIECES: usize = 200_000;

/// A plane that shows what a field has there: a slice of a volume, a grid or a flat mesh of the
/// host. It is no part of the scene, so it needs no clip to be shown, and a clip leaves it whole
/// unless [`Self::clipped`] asks for it.
///
/// Making one does the sampling. It needs no view and can be done on another thread. A view that
/// gets another plane uploads its samples only.
#[derive(Clone)]
pub struct FieldPlane {
    layer: Arc<FieldLayer>,
    plane: Plane,
    /// What a probe asks, when the samples drawn were taken from it.
    volume: Option<Arc<dyn Volume<f32>>>,
    grid: Option<Arc<Grid2>>,
    contours: Option<Arc<Contours>>,
    is_clipped: bool,
}

impl std::fmt::Debug for FieldPlane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FieldPlane")
            .field("info", self.info())
            .field("plane", &self.plane)
            .finish_non_exhaustive()
    }
}

/// The corners of what a grid covers, in turning order, moved into `plane`.
fn outline(grid: &Grid2, plane: &Plane) -> [V3; 4] {
    let more = match grid.interpolation {
        Interpolation::Nearest => 0.5,
        Interpolation::Linear => 0.0,
    };
    let [w, h] = grid.size().map(|n| (n - 1) as f64 + more);
    [[-more, -more], [w, -more], [w, h], [-more, h]].map(|c| plane.point(plane.project(grid.at(c))))
}

impl FieldPlane {
    /// The part of `plane` inside a volume, in at most `side` samples along each side. Where the
    /// volume has samples in the plane itself they are shown as they are and nothing is
    /// interpolated between planes. A probe asks the volume, so its value is exact for any `side`.
    ///
    /// `keep_going` is asked before each row. The answer is `None` when it says no, and when the
    /// plane misses the volume.
    ///
    /// Samples of a phase cannot be interpolated between planes, where the numbers jump at the end
    /// of a turn. Make a volume of the phasor and take the phase of what it gives.
    ///
    /// # Errors
    /// [`FieldError::Size`] when `side` is below 2 or too large.
    pub fn slice(
        scene: &Scene3dData,
        info: FieldInfo,
        scale: ColorScale,
        volume: &Arc<dyn Volume<f32>>,
        plane: &Plane,
        side: usize,
        keep_going: &dyn Fn() -> bool,
    ) -> Result<Option<Self>, FieldError> {
        if side < 2 {
            return Err(FieldError::Size);
        }
        let given = volume.given_on(plane).cloned();
        let is_given = given.is_some();
        let grid = match given {
            Some(grid) => Some(grid),
            None => sample(&**volume, plane, side, keep_going)?,
        };
        let Some(grid) = grid else {
            return Ok(None);
        };
        let mut made = Self::of_grid(scene, info, scale, &Arc::new(grid), plane)?;
        made.volume = (!is_given).then(|| Arc::clone(volume));
        Ok(Some(made))
    }

    /// A grid of the host, in the plane it lies in.
    ///
    /// # Errors
    /// [`FieldError::Size`] for a grid of one row or column, which has no area.
    pub fn grid(
        scene: &Scene3dData,
        info: FieldInfo,
        scale: ColorScale,
        grid: &Arc<Grid2>,
    ) -> Result<Self, FieldError> {
        let plane = grid.plane().ok_or(FieldError::Transform)?;
        Self::of_grid(scene, info, scale, grid, &plane)
    }

    fn of_grid(
        scene: &Scene3dData,
        info: FieldInfo,
        scale: ColorScale,
        grid: &Arc<Grid2>,
        plane: &Plane,
    ) -> Result<Self, FieldError> {
        if grid.interpolation == Interpolation::Linear && grid.size().contains(&1) {
            return Err(FieldError::Size);
        }
        let corners = outline(grid, plane);
        // Around a point of its own, so that it is as precise far from the origin.
        let place = shift(corners[0])?;
        let positions = corners.map(|c| sub(c, corners[0]).map(|v| v as f32));
        let away = grid.corners().map(|c| plane.distance(c).abs());
        let reach = away.into_iter().fold(0.0, f64::max) + FLAT;
        let samples = SurfaceSamples::Grid {
            grid: Arc::clone(grid),
            reach,
        };
        let name = info.name.clone();
        let surface = ResultSurface {
            name: &name,
            positions: &positions,
            indices: &[0, 1, 2, 0, 2, 3],
            transform: place,
            on: None,
        };
        let mut layer = FieldLayer::new(scene, info, scale);
        layer.on_surface(scene, &surface, samples)?;
        let mut made = Self {
            layer: Arc::new(layer),
            plane: *plane,
            volume: None,
            grid: Some(Arc::clone(grid)),
            contours: None,
            is_clipped: false,
        };
        made.trace();
        Ok(made)
    }

    /// Triangles that the host has sliced already, with their samples. Triangles that are not there
    /// are holes.
    ///
    /// # Errors
    /// [`FieldError::Range`] when a corner lies more than 0.001 mm from `plane`, and as
    /// [`FieldLayer::on_surface`].
    pub fn mesh(
        scene: &Scene3dData,
        info: FieldInfo,
        scale: ColorScale,
        plane: &Plane,
        surface: &ResultSurface<'_>,
        samples: SurfaceSamples,
    ) -> Result<Self, FieldError> {
        let away = |p: &[f32; 3]| plane.distance(surface.transform.point(p.map(f64::from)));
        if surface.positions.iter().any(|p| away(p).abs() > FLAT) {
            return Err(FieldError::Range);
        }
        let mut layer = FieldLayer::new(scene, info, scale);
        layer.on_surface(scene, surface, samples)?;
        Ok(Self {
            layer: Arc::new(layer),
            plane: *plane,
            volume: None,
            grid: None,
            contours: None,
            is_clipped: false,
        })
    }

    /// The same plane, cut by the clip of the view when that cuts everything.
    #[must_use]
    pub fn clipped(mut self) -> Self {
        self.is_clipped = true;
        self
    }

    /// The same values, shown in this way.
    #[must_use]
    pub fn inspected(mut self, inspect: Inspect) -> Self {
        let mut layer = (*self.layer).clone();
        layer.inspect = inspect;
        self.layer = Arc::new(layer);
        self
    }

    /// Whether the samples drawn are places where a volume was asked, and not samples it has.
    pub fn is_resampled(&self) -> bool {
        self.volume.is_some()
    }

    /// The same values in other colours.
    #[must_use]
    pub fn with_scale(mut self, scale: ColorScale) -> Self {
        self.layer = Arc::new((*self.layer).clone().with_scale(scale));
        self.trace();
        self
    }

    /// Finds the lines of equal value that the scale asks for.
    fn trace(&mut self) {
        let scale = self.scale();
        let levels = scale.isoline_levels(MOST_LEVELS);
        let Some(grid) = self.grid.as_ref().filter(|_| !levels.is_empty()) else {
            self.contours = None;
            return;
        };
        let trace = |grid: &Grid2, levels: &[f32]| {
            contours(grid, &self.plane, levels, MOST_PIECES, &|| true)
        };
        let found = if scale.coefficients().wrap {
            let (start, end) = scale.range();
            let mut all = Contours::default();
            // The end of the turn is its start.
            for level in levels.into_iter().filter(|v| *v < end) {
                let near = near_level(grid, level, end - start);
                let some = near.and_then(|g| trace(&g, &[level])).ok().flatten();
                let some = some.unwrap_or_default();
                all.lines.extend(some.lines);
                all.truncated |= some.truncated;
            }
            Some(all)
        } else {
            trace(grid, &levels).ok().flatten()
        };
        self.contours = found.map(Arc::new);
    }

    /// Where it lies.
    pub fn plane(&self) -> &Plane {
        &self.plane
    }

    /// What the field is.
    pub fn info(&self) -> &FieldInfo {
        self.layer.info()
    }

    /// Its colours and bounds.
    pub fn scale(&self) -> &ColorScale {
        self.layer.scale()
    }

    /// Counts and bounds of the samples drawn.
    pub fn stats(&self) -> Stats {
        self.layer.stats()
    }

    /// The samples drawn. `None` for a mesh of the host.
    pub fn samples(&self) -> Option<&Arc<Grid2>> {
        self.grid.as_ref()
    }

    /// The lines of equal value, when the scale has some and the samples are a grid.
    pub fn contours(&self) -> Option<&Contours> {
        self.contours.as_deref()
    }

    pub(crate) fn layer(&self) -> &Arc<FieldLayer> {
        &self.layer
    }

    pub(crate) fn is_clipped(&self) -> bool {
        self.is_clipped
    }

    /// Whether the values lie in `plane`, whichever way that faces.
    pub(crate) fn lies_in(&self, plane: &Plane) -> bool {
        let away = |p: V3| plane.distance(p).abs();
        let own = &self.plane;
        // A metre along either axis finds a turn of a thousandth of a millimetre.
        let along = |v: V3| away(add(own.origin(), scaled(v, 1e3)));
        away(own.origin()) < 1e-3 && along(own.u()) < 2e-3 && along(own.v()) < 2e-3
    }

    /// What the volume says at a point, when the samples drawn were taken from one.
    pub(crate) fn ask(&self, p: V3) -> Option<(Reading, Option<usize>, bool)> {
        let hit = self.volume.as_ref()?.sample(p);
        Some((hit.reading, hit.sample, hit.interpolated))
    }

    /// The part of the plane that has something to say, in its coordinates.
    pub(crate) fn extent(&self) -> ([f64; 2], [f64; 2]) {
        let none = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let meshes = self.layer.own_surfaces();
        let points = meshes.flat_map(|m| {
            let place = Transform::new(m.transform.map(f64::from)).unwrap_or_default();
            m.positions().map(move |p| place.point(p.map(f64::from)))
        });
        points.fold(none, |(low, high), p| {
            let at = self.plane.project(p);
            (
                [0, 1].map(|k| f64::min(low[k], at[k])),
                [0, 1].map(|k| f64::max(high[k], at[k])),
            )
        })
    }
}

/// Values that go round once in each `period`, as the ones nearest to `level`. Those farther than a
/// quarter turn from it are left out: between them the numbers jump, and no line runs there.
fn near_level(grid: &Grid2, level: f32, period: f32) -> Result<Grid2, FieldError> {
    let readings = grid.samples().iter().map(|r| match r {
        Reading::Value(v) => {
            let off = v - level;
            let off = off - period * (off / period).round();
            if off.abs() < period / 4.0 {
                Reading::Value(level + off)
            } else {
                NOTHING
            }
        }
        none @ Reading::None(_) => none,
    });
    grid.with_samples(Samples::from_readings(readings))
}

/// Places for each cell of a volume where a plane runs across the cells, whose borders then are no
/// rows of the slice.
const PER_CELL: f64 = 4.0;

/// A slice in steps of the volume's own, or in larger ones to stay within `side` samples.
fn sample(
    volume: &dyn Volume<f32>,
    plane: &Plane,
    side: usize,
    keep_going: &dyn Fn() -> bool,
) -> Result<Option<Grid2>, FieldError> {
    let Some((from, to)) = plane_box(volume.bounds(), plane) else {
        return Ok(None);
    };
    let middle = plane.point([0, 1].map(|k| f64::midpoint(from[k], to[k])));
    let steps = [0, 1].map(|k| (to[k] - from[k]) / volume.spacing(middle));
    let places = match volume.interpolation() {
        Interpolation::Linear => steps.map(|n| (n - 1e-6).ceil() + 1.0),
        // Along the cells there is a whole number of them, and one place shows each as it is.
        Interpolation::Nearest if steps.iter().all(|n| (n - n.round()).abs() < 1e-6) => {
            steps.map(f64::round)
        }
        Interpolation::Nearest => steps.map(|n| (n * PER_CELL).ceil()),
    };
    // The places lie as far apart along both sides when there are too many of them.
    let most = places[0].max(places[1]);
    let count = places.map(|n| {
        let part = (side as f64 / most).min(1.0);
        ((n * part).ceil() as usize).clamp(2, side)
    });
    slice(volume, plane, from, to, count, keep_going)
}

fn shift(to: V3) -> Result<Transform, FieldError> {
    let mut m = *Transform::IDENTITY.matrix();
    m[12..15].copy_from_slice(&to);
    Transform::new(m)
}

/// What a probe of a plane without a surface under it gives.
pub(crate) const NOTHING: Reading = Reading::None(Validity::Missing);
