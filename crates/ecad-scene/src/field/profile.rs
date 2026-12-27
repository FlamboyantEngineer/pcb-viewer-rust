//! Values along a line.

use std::sync::Arc;

use ecad_field::geometry::{add, scaled, unit};
use ecad_field::profile::profile_with;
use ecad_field::{
    FieldError, FieldInfo, ProfilePoint, Spacing, Stats, V3, Volume, VolumeHit, profile,
};

use super::pick::{Bound, Candidate, bind, bind_planes, probe, read};
use super::places::is_same_surface;
use super::{FieldLayer, FieldPlane, Probe, SampleId};
use crate::scene3d::picking::{Picker, Spot};
use crate::scene3d::{Clip, CpuMesh, MeshId, Scene3dData};

/// The values of one field along a line, as plain data.
#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    /// The field with its unit and its frame.
    pub info: FieldInfo,
    /// The places in order, with the distance along the line, the value or why there is none, and
    /// the sample.
    pub points: Vec<ProfilePoint>,
    /// The mesh that each place reads. `None` where there is none, on a plane and in a volume.
    pub on: Vec<Option<MeshId>>,
}

/// How far beside a surface a line on it is looked for, so that rounding does not lose it.
const BESIDE: f64 = 1e-3;

fn hit(probe: &Probe) -> VolumeHit {
    VolumeHit {
        reading: probe.reading,
        sample: probe.sample.map(|s| match s {
            SampleId::Vertex(i) | SampleId::Triangle(i) | SampleId::Cell(i) => i as usize,
            SampleId::Grid(i) | SampleId::Volume(i) => i,
        }),
        interpolated: probe.interpolated,
    }
}

impl Profile {
    /// The values of a volume along `path`, as [`profile()`] gives them.
    ///
    /// # Errors
    /// As [`profile()`].
    pub fn of_volume(
        info: FieldInfo,
        volume: &dyn Volume<f32>,
        path: &[V3],
        spacing: Spacing,
    ) -> Result<Self, FieldError> {
        let points = profile(volume, path, spacing)?;
        let on = vec![None; points.len()];
        Ok(Self { info, points, on })
    }

    fn read(
        info: &FieldInfo,
        path: &[V3],
        spacing: Spacing,
        mut read: impl FnMut(V3) -> Option<Probe>,
    ) -> Result<Self, FieldError> {
        let mut on = Vec::new();
        let points = profile_with(path, spacing, |p| {
            let probe = read(p);
            on.push(probe.as_ref().and_then(|p| p.mesh));
            probe.as_ref().map_or(VolumeHit::OUTSIDE, hit)
        })?;
        Ok(Self {
            info: info.clone(),
            points,
            on,
        })
    }

    /// Counts and bounds of the values.
    pub fn stats(&self) -> Stats {
        Stats::of(self.points.iter().map(ProfilePoint::reading))
    }

    /// The length of the line in millimetres.
    pub fn length(&self) -> f64 {
        self.points.last().map_or(0.0, |p| p.distance)
    }

    /// The index of the place nearest to a distance along the line.
    pub fn nearest(&self, distance: f64) -> Option<usize> {
        let after = self.points.partition_point(|p| p.distance < distance);
        let near = [after.checked_sub(1), Some(after)].into_iter().flatten();
        let away = |i: &usize| Some((self.points.get(*i)?.distance - distance).abs());
        near.filter_map(|i| Some((away(&i)?, i)))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, i)| i)
    }
}

impl FieldLayer {
    /// The values on the surfaces along `path`, a line between two points clicked for instance. At
    /// each place the nearest surface of the layer that lies within `reach` millimetres up or down
    /// `across` is read, by the rules of the probes. Where there is none the profile has a gap, and
    /// so it has where the surface has no value. A gap narrower than the spacing can fall between
    /// two places.
    ///
    /// Meshes that `scene` does not have are not read: give the scene shown. Neither is what `clip`
    /// takes away. It needs no view and can be done on another thread.
    ///
    /// # Errors
    /// As [`profile()`], and [`FieldError::Range`] when `across` has no direction or `reach` is not a
    /// number of at least 0.
    pub fn profile(
        &self,
        scene: &Scene3dData,
        clip: Option<&Clip>,
        path: &[V3],
        spacing: Spacing,
        across: V3,
        reach: f64,
    ) -> Result<Profile, FieldError> {
        let places = self.profile_places(scene, clip, path, spacing, across, reach)?;
        places.read(scene, self)
    }

    /// The places of [`Self::profile`] on the surfaces, to read them in frame after frame of a field.
    ///
    /// # Errors
    /// As [`Self::profile`].
    pub fn profile_places(
        &self,
        scene: &Scene3dData,
        clip: Option<&Clip>,
        path: &[V3],
        spacing: Spacing,
        across: V3,
        reach: f64,
    ) -> Result<ProfilePlaces, FieldError> {
        let up = unit(across).ok_or(FieldError::Range)?;
        if !(reach.is_finite() && reach >= 0.0) {
            return Err(FieldError::Range);
        }
        let bound = bind(scene, &[self.switched_on()]);
        let surfaces: Vec<_> = candidates(scene, clip, &bound).collect();
        let mut picker = Picker::default();
        let mut on = Vec::new();
        profile_with(path, spacing, |p| {
            let mut nearest: Option<(f64, Spot)> = None;
            for way in [scaled(up, -1.0), up] {
                let start = add(p, scaled(way, -BESIDE));
                let found = picker.place(&surfaces, start, way);
                let found = found.filter(|(far, _, _)| *far <= reach + 2.0 * BESIDE);
                if let Some((far, spot, _)) = found
                    && nearest.is_none_or(|(near, _)| far < near)
                {
                    nearest = Some((far, spot));
                }
            }
            on.push(nearest.map(|(_, spot)| spot));
            VolumeHit::<f32>::OUTSIDE
        })?;
        Ok(ProfilePlaces {
            path: path.to_vec(),
            spacing,
            surfaces: surfaces.iter().map(|c| c.mesh.clone()).collect(),
            on,
        })
    }
}

/// The places of a line on the surfaces of a layer. Finding them takes most of the time of
/// [`FieldLayer::profile`], and they hold for each frame on the same surfaces.
#[derive(Debug, Clone)]
pub struct ProfilePlaces {
    path: Vec<V3>,
    spacing: Spacing,
    surfaces: Vec<CpuMesh>,
    /// For each place of the profile where it is on them.
    on: Vec<Option<Spot>>,
}

impl ProfilePlaces {
    /// The values of `layer` at these places.
    ///
    /// # Errors
    /// [`FieldError::Revision`] when the layer is on other surfaces or they were moved.
    pub fn read(&self, scene: &Scene3dData, layer: &FieldLayer) -> Result<Profile, FieldError> {
        let bound = bind(scene, &[layer.switched_on()]);
        let parts: Vec<(&CpuMesh, &Bound)> = (bound.iter())
            .filter_map(|b| Some((b.surface(scene)?, b)))
            .collect();
        let mut pairs = parts.iter().zip(&self.surfaces);
        let same = pairs.all(|((now, _), then)| now.id == then.id && is_same_surface(now, then));
        if parts.len() != self.surfaces.len() || !same {
            return Err(FieldError::Revision);
        }
        let mut on = self.on.iter();
        Profile::read(layer.info(), &self.path, self.spacing, |_| {
            let spot = on.next().copied().flatten()?;
            let (mesh, bound) = parts.get(spot.surface)?;
            read(mesh, &[bound], spot.triangle, spot.weights)
        })
    }
}

/// The surfaces that carry the layer.
fn candidates<'a>(
    scene: &'a Scene3dData,
    clip: Option<&'a Clip>,
    bound: &'a [Bound],
) -> impl Iterator<Item = Candidate<'a>> {
    bound.iter().filter_map(move |b| {
        Some(Candidate {
            mesh: b.surface(scene)?,
            clip: b.clip(scene, clip),
            cut_face: false,
            parts: vec![b],
        })
    })
}

impl FieldPlane {
    /// The values along `path`, whose points are moved into the plane. A slice asks its volume, so
    /// the values do not depend on how finely it is drawn.
    ///
    /// # Errors
    /// As [`profile()`].
    pub fn profile(
        self: &Arc<Self>,
        scene: &Scene3dData,
        path: &[V3],
        spacing: Spacing,
    ) -> Result<Profile, FieldError> {
        let plane = *self.plane();
        let path: Vec<V3> = path
            .iter()
            .map(|p| plane.point(plane.project(*p)))
            .collect();
        let bound = bind_planes(scene, std::slice::from_ref(self));
        let mut picker = Picker::default();
        let down = scaled(plane.normal(), -1.0);
        Profile::read(self.info(), &path, spacing, |p| {
            let start = add(p, scaled(down, -1.0));
            let (_, probe) = probe(&mut picker, candidates(scene, None, &bound), start, down)?;
            Some(probe)
        })
    }
}
