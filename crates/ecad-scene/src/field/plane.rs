//! Values on a plane of its own, through or beside the bodies of a scene.

use std::sync::{Arc, OnceLock};

use ecad_field::geometry::{add, around, scaled, sub};
use ecad_field::{
    ColorScale, Contours, FieldError, FieldInfo, FrameId, Grid2, Interpolation, Plane, Reading,
    Samples, Stats, Transform, V3, Validity, Volume, contours, plane_box, slice,
};

use super::Inspect;
use super::layer::{FieldLayer, SurfaceSamples};
use super::surface::{ResultSurface, local_origin};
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
    /// Traced when they are first asked for. Clones with the same scale share them.
    contours: Arc<OnceLock<Option<Contours>>>,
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
        let corners = (grid.outline()).map(|c| plane.point(plane.project(c)));
        // Around a point of its own, so that it is as precise far from the origin.
        let origin = local_origin(corners[0]);
        let place = Transform::of_axes(Transform::IDENTITY.axes(), origin)?;
        let positions = corners.map(|c| sub(c, origin).map(|v| v as f32));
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
        Ok(Self {
            layer: Arc::new(layer),
            plane: *plane,
            volume: None,
            grid: Some(Arc::clone(grid)),
            contours: Arc::default(),
            is_clipped: false,
        })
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
            contours: Arc::default(),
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
        self.contours = Arc::default();
        self
    }

    /// The same places with other values, such as those of another moment or in another unit. Its
    /// geometry is neither made nor uploaded again. `samples` are as many and in the same order as those
    /// drawn; a probe reads them, also where those before were taken from a volume.
    ///
    /// # Errors
    /// [`FieldError::Length`] for another number of samples.
    pub fn with_samples(
        &self,
        info: FieldInfo,
        scale: ColorScale,
        samples: &Samples,
    ) -> Result<Self, FieldError> {
        let layer = self.layer.changed(info, |_| Ok(samples.clone()))?;
        Ok(self.of_layer(layer.with_scale(scale)))
    }

    /// The plane at another moment of the [`Cycle`](ecad_field::Cycle) its samples are of, as
    /// [`FieldLayer::turned`].
    ///
    /// # Errors
    /// [`FieldError::Phase`] when `frame` has no phase or the samples are not of a cycle.
    pub fn turned(&self, frame: &FrameId) -> Result<Self, FieldError> {
        Ok(self.of_layer(self.layer.turned(frame)?))
    }

    /// The plane with a layer that has other samples on the same surface.
    pub(super) fn of_layer(&self, layer: FieldLayer) -> Self {
        let grid = layer.parts().iter().find_map(|p| match &p.samples {
            SurfaceSamples::Grid { grid, .. } => Some(Arc::clone(grid)),
            SurfaceSamples::Vertices(_)
            | SurfaceSamples::Triangles(_)
            | SurfaceSamples::Cells { .. } => None,
        });
        Self {
            layer: Arc::new(layer),
            plane: self.plane,
            volume: None,
            grid,
            contours: Arc::default(),
            is_clipped: self.is_clipped,
        }
    }

    /// Finds the lines of equal value that the scale asks for.
    fn trace(&self) -> Option<Contours> {
        let scale = self.scale();
        let mut levels = scale.isoline_levels(MOST_LEVELS);
        let (start, end) = scale.range();
        let period = (scale.coefficients().wrap).then_some(end - start);
        if period.is_some() {
            // The end of the turn is its start.
            levels.retain(|v| *v < end);
        }
        let grid = self.grid.as_ref().filter(|_| !levels.is_empty())?;
        let found = contours(grid, &self.plane, &levels, period, MOST_PIECES, &|| true);
        found.ok().flatten()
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

    /// The lines of equal value, when the scale has some and the samples are a grid. The first call
    /// finds them, and the section view of `ecad-egui` makes it when it shows the plane.
    /// For a large grid, make it on the thread that makes the plane. The 3D view needs none of them.
    pub fn contours(&self) -> Option<&Contours> {
        self.contours.get_or_init(|| self.trace()).as_ref()
    }

    #[doc(hidden)]
    pub fn layer(&self) -> &Arc<FieldLayer> {
        &self.layer
    }

    #[doc(hidden)]
    pub fn is_clipped(&self) -> bool {
        self.is_clipped
    }

    /// Whether the values lie in `plane`, whichever way that faces.
    #[doc(hidden)]
    pub fn lies_in(&self, plane: &Plane) -> bool {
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

    /// The part that has something to say, in coordinates of `plane`.
    #[doc(hidden)]
    pub fn extent(&self, plane: &Plane) -> ([f64; 2], [f64; 2]) {
        let meshes = self.layer.own_surfaces();
        let points = meshes.flat_map(|m| {
            let place = Transform::new(m.transform.map(f64::from)).unwrap_or_default();
            m.positions().map(move |p| place.point(p.map(f64::from)))
        });
        let [low, high] = around(points.map(|p| plane.project(p)));
        (low, high)
    }
}

/// Places for each cell of a volume where a plane runs across the cells, whose borders then are no
/// rows of the slice.
const PER_CELL: f64 = 4.0;

/// A slice in steps of the volume's own along each side, or in larger ones to stay within `side` samples.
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
    let along = [plane.u(), plane.v()];
    let steps = [0, 1].map(|k| (to[k] - from[k]) / volume.spacing_along(middle, along[k]));
    let places = match volume.interpolation() {
        Interpolation::Linear => steps.map(|n| (n - 1e-6).ceil() + 1.0),
        // Along the cells there is a whole number of them, and one place shows each as it is.
        Interpolation::Nearest if steps.iter().all(|n| (n - n.round()).abs() < 1e-6) => {
            steps.map(f64::round)
        }
        Interpolation::Nearest => steps.map(|n| (n * PER_CELL).ceil()),
    };
    let count = places.map(|n| (n as usize).clamp(2, side));
    slice(volume, plane, from, to, count, keep_going)
}

/// What a probe of a plane without a surface under it gives.
pub(crate) const NOTHING: Reading = Reading::None(Validity::Missing);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::pick;
    use ecad_field::phasor::Complex;
    use ecad_field::{Cycle, Grid3, TimeSign};

    /// PV-FIELD-25.1, PV-FIELD-25.4
    #[test]
    fn a_distant_grid_and_slice_are_probed_in_their_own_plane() {
        let scene = Scene3dData::default();
        // Rounding this height to a float moves the surface outside both the
        // grid's reach and the entire sampled volume.
        let z = 32_768.001_5;
        let plane = Plane::across([0., 0., z], [0., 0., 1.]).unwrap();
        let grid = Grid2::over(&plane, [0.; 2], [1.; 2], [2; 2], |_| Reading::Value(7.)).unwrap();
        let volume: Arc<dyn Volume<f32>> = Arc::new(
            Grid3::new(
                [2; 3],
                [0., 0., z - 0.0005],
                [[1., 0., 0.], [0., 1., 0.], [0., 0., 0.001]],
                Samples::new(vec![7.; 8]),
            )
            .unwrap(),
        );
        let scale = ColorScale::linear(0., 10.).unwrap();
        let given =
            FieldPlane::grid(&scene, FieldInfo::default(), scale.clone(), &Arc::new(grid)).unwrap();
        let cut = FieldPlane::slice(
            &scene,
            FieldInfo::default(),
            scale,
            &volume,
            &plane,
            4,
            &|| true,
        )
        .unwrap()
        .unwrap();
        for field in [given, cut] {
            let bound = pick::bind_planes(&scene, &[Arc::new(field)]);
            let mesh = bound[0].surface(&scene).unwrap();
            let hit = pick::read(mesh, &[&bound[0]], 0, [0.25, 0.25, 0.5]).unwrap();
            assert!((hit.world[2] - z).abs() < 1e-8);
            assert_eq!(hit.reading, Reading::Value(7.));
        }
    }

    /// PV-FIELD-21.6
    #[test]
    fn lines_are_found_when_they_are_asked_for_and_once_for_all_clones() {
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        let value = |p: V3| Reading::Value(p[0] as f32);
        let grid = Grid2::over(&plane, [0.0; 2], [4.0; 2], [5; 2], value).unwrap();
        let scale = ColorScale::linear(0.0, 4.0).unwrap();
        let scale = scale.with_isolines(Some(1.5)).unwrap();
        let scene = Scene3dData::default();
        let made = FieldPlane::grid(&scene, FieldInfo::default(), scale, &Arc::new(grid));
        let made = made.unwrap();
        let clone = made.clone().clipped();
        assert!(made.contours.get().is_none());
        assert_eq!(clone.contours().unwrap().lines.len(), 2);
        assert!(made.contours.get().is_some());
        let scale = made.scale().clone().with_isolines(None).unwrap();
        let other = made.with_scale(scale);
        assert!(other.contours.get().is_none() && other.contours().is_none());
    }

    /// PV-FIELD-25.11
    #[test]
    fn other_values_keep_the_surface_of_a_plane() {
        let scene = Scene3dData::default();
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        let surface = ResultSurface {
            name: "quarter",
            positions: &[[0.0; 3], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]],
            indices: &[0, 1, 2],
            transform: Transform::IDENTITY,
            on: None,
        };
        let scale = || ColorScale::linear(0.0, 4.0).unwrap();
        let values = |v: [f32; 3]| Samples::new(v.to_vec());
        let first = SurfaceSamples::Vertices(values([1.0, 2.0, 3.0]));
        let made = FieldPlane::mesh(
            &scene,
            FieldInfo::default(),
            scale(),
            &plane,
            &surface,
            first,
        );
        let made = made.unwrap().clipped();
        let info = FieldInfo {
            unit: "mV".into(),
            ..FieldInfo::default()
        };
        let wide = ColorScale::linear(0.0, 4000.0).unwrap();
        let next = values([1e3, 2e3, 3e3]);
        let other = made.with_samples(info.clone(), wide.clone(), &next);
        let other = other.unwrap();
        let vertices =
            |p: &FieldPlane| Arc::clone(&p.layer.own_surfaces().next().unwrap().vertices);
        assert!(Arc::ptr_eq(&vertices(&made), &vertices(&other)));
        assert_eq!((other.info(), other.scale()), (&info, &wide));
        assert_eq!(other.stats().bounds, Some((1e3, 3e3)));
        assert_eq!(made.stats().bounds, Some((1.0, 3.0)));
        assert!(other.is_clipped());
        let short = made.with_samples(info, wide, &Samples::new(vec![1.0]));
        let expected = FieldError::Length {
            expected: 3,
            got: 1,
        };
        assert_eq!(short.err(), Some(expected));
        let frame = FrameId {
            phase: Some(90.0),
            ..FrameId::default()
        };
        assert_eq!(made.turned(&frame).err(), Some(FieldError::Phase));
    }

    /// PV-FIELD-25.11
    #[test]
    fn a_plane_at_another_moment_has_its_values_and_lines() {
        let scene = Scene3dData::default();
        let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
        let at = |p: V3| Reading::Value(p[0] as f32);
        let grid = Grid2::over(&plane, [0.0; 2], [4.0; 2], [5; 2], at).unwrap();
        // The cosine goes with x, the sine with 3.
        let parts = grid.samples().iter().filter_map(Reading::value);
        let parts: Vec<_> = parts.map(|x| [x, 3.0]).collect();
        let cycle = Cycle::number(&Samples::<Complex>::new(parts), TimeSign::Minus);
        let grid = Arc::new(grid.with_samples(cycle.at(0.0)).unwrap());
        let scale = ColorScale::linear(-4.0, 4.0).unwrap();
        let scale = scale.with_isolines(Some(1.5)).unwrap();
        let made = FieldPlane::grid(&scene, FieldInfo::default(), scale, &grid).unwrap();
        assert!(made.contours().is_some_and(|c| !c.lines.is_empty()));
        let frame = FrameId {
            phase: Some(180.0),
            ..FrameId::default()
        };
        let turned = made.turned(&frame).unwrap();
        assert_eq!(turned.info().frame, frame);
        let value = turned.samples().unwrap().samples().get(3).value().unwrap();
        assert!((value + 3.0).abs() < 1e-6, "{value}");
        let levels = |p: &FieldPlane| {
            p.contours()
                .unwrap()
                .lines
                .iter()
                .map(|l| l.level)
                .fold(0.0, f32::min)
        };
        assert!(levels(&made) >= 0.0 && levels(&turned) < -1.0);
    }
}
