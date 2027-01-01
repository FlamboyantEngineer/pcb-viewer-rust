//! A field bound to surfaces.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, OnceLock};

use ecad_field::{
    ColorScale, FieldError, FieldInfo, FrameId, Grid2, Reading, Samples, Stats, Transform, V3,
    Validity, blend,
};

use super::{Inspect, ResultSurface, SampleId, SurfaceMesh};
use crate::scene3d::instance::turned;
use crate::scene3d::picking::padded;
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// Samples and how they belong to the surface they are on.
#[derive(Debug, Clone)]
pub enum SurfaceSamples {
    /// One value per vertex, in the order of [`CpuMesh::positions`], mixed over each triangle. A
    /// triangle with a corner without a value has none anywhere.
    Vertices(Samples),
    /// One value per triangle, the same all over it.
    Triangles(Samples),
    /// The value of the cell each triangle belongs to.
    Cells {
        /// One value per cell.
        values: Samples,
        /// The cell of each triangle.
        of_triangle: Arc<[u32]>,
    },
    /// The grid where the surface comes within `reach` millimetres of it.
    Grid {
        /// The values, placed in the scene as it is when the layer gets them. They go along when the
        /// instance of a mesh that they were put on moves.
        grid: Arc<Grid2>,
        /// How far the surface may lie from the plane of the grid.
        reach: f64,
    },
}

impl SurfaceSamples {
    /// The values.
    pub fn samples(&self) -> &Samples {
        match self {
            Self::Vertices(s) | Self::Triangles(s) | Self::Cells { values: s, .. } => s,
            Self::Grid { grid, .. } => grid.samples(),
        }
    }

    pub(super) fn check(&self, mesh: &CpuMesh) -> Result<(), FieldError> {
        let length = FieldError::check_length;
        let triangles = mesh.indices.len() / 3;
        match self {
            Self::Vertices(s) => length(mesh.positions().len(), s.len()),
            Self::Triangles(s) => length(triangles, s.len()),
            Self::Cells {
                values,
                of_triangle,
            } => {
                length(triangles, of_triangle.len())?;
                match of_triangle.iter().find(|c| **c as usize >= values.len()) {
                    Some(&cell) => Err(FieldError::Index {
                        index: cell as usize,
                        len: values.len(),
                    }),
                    None => Ok(()),
                }
            }
            Self::Grid { reach, .. } => (reach.is_finite() && *reach >= 0.0)
                .then_some(())
                .ok_or(FieldError::Range),
        }
    }

    /// What the samples say at a place of triangle `primitive`: its corners' weights and the
    /// scene point.
    #[doc(hidden)]
    pub fn read(
        &self,
        mesh: &CpuMesh,
        primitive: usize,
        weights: [f64; 3],
        at: V3,
        scale: &ColorScale,
    ) -> (Reading, Option<SampleId>, bool) {
        match self {
            Self::Vertices(s) => {
                let corners = mesh.indices.as_chunks::<3>().0.get(primitive);
                let corners = corners.copied().unwrap_or([u32::MAX; 3]);
                let mut parts = [(Reading::None(Validity::Missing), 0.0); 3];
                let mut nearest = 0;
                for k in 0..3 {
                    // Within rounding of a corner or an edge, the others do not count.
                    let w = if weights[k] < 1e-6 { 0.0 } else { weights[k] };
                    parts[k] = (s.get(corners[k] as usize), w as f32);
                    if weights[k] > weights[nearest] {
                        nearest = k;
                    }
                }
                let mixed = parts.iter().filter(|(_, w)| *w > 0.0).count() > 1;
                (
                    blend(&parts),
                    Some(SampleId::Vertex(corners[nearest])),
                    mixed,
                )
            }
            Self::Triangles(s) => (
                s.get(primitive),
                Some(SampleId::Triangle(primitive as u32)),
                false,
            ),
            Self::Cells {
                values,
                of_triangle,
            } => {
                let cell = of_triangle.get(primitive).copied().unwrap_or(u32::MAX);
                (values.get(cell as usize), Some(SampleId::Cell(cell)), false)
            }
            Self::Grid { grid, reach } => {
                let hit = if scale.coefficients().wrap {
                    grid.sample_cyclic(at, *reach, scale.range().into())
                } else {
                    grid.sample(at, *reach)
                };
                (
                    hit.reading,
                    hit.sample.map(SampleId::Grid),
                    hit.interpolated,
                )
            }
        }
    }
}

/// Where a part of a layer is drawn.
#[derive(Debug, Clone)]
pub enum Place {
    /// On a mesh of the scene.
    Mesh(MeshId),
    /// On a surface of its own, shown as long as the named mesh is.
    Own {
        mesh: Arc<CpuMesh>,
        on: Option<MeshId>,
        /// Whether it is the surface of that mesh in smaller triangles, which goes where the mesh goes.
        follows: bool,
    },
}

impl Place {
    /// The surface that a layer brings.
    pub fn own(&self) -> Option<&CpuMesh> {
        match self {
            Self::Own { mesh, .. } => Some(mesh),
            Self::Mesh(_) => None,
        }
    }

    /// The mesh of the scene it is on or belongs to.
    pub fn on(&self) -> Option<MeshId> {
        match self {
            Self::Mesh(id) => Some(*id),
            Self::Own { on, .. } => *on,
        }
    }
}

/// Where the instance of a surface was when something was made for it in coordinates of the scene.
#[derive(Debug, Clone, Copy)]
pub struct Placed {
    instance: u32,
    arrangement: u64,
    placement: Transform,
}

impl Placed {
    /// That of a mesh of the scene, or of none, which never moves.
    pub(super) fn of(scene: &Scene3dData, mesh: Option<MeshId>) -> Self {
        let instance = mesh.map_or(0, |id| id.instance);
        Self {
            instance,
            arrangement: scene.arrangement(),
            placement: scene.instance_transform(instance),
        }
    }

    /// Whether all instances were where they were for `other`.
    pub(super) fn is_arranged_as(&self, other: &Self) -> bool {
        self.arrangement == other.arrangement
    }

    /// Whether the instance was where it was for `other`, whatever the other instances did. A turn and
    /// its undo can give the matrix other last bits.
    pub(super) fn is_at(&self, other: &Self) -> bool {
        let pairs = || self.placement.matrix().iter().zip(other.placement.matrix());
        let same = |a: f64, b: f64| (a - b).abs() <= 1e-12 * a.abs().max(1.0);
        self.is_arranged_as(other) || pairs().all(|(a, b)| same(*a, *b))
    }

    /// What takes a point there to where it is now. `None` when nothing moved.
    pub(super) fn travel(&self, scene: &Scene3dData) -> Option<Transform> {
        let now = Self {
            arrangement: scene.arrangement(),
            placement: scene.instance_transform(self.instance),
            ..*self
        };
        (!self.is_at(&now)).then(|| now.placement.after(&self.placement.inverse()))
    }
}

#[derive(Debug, Clone)]
pub struct Part {
    pub place: Place,
    pub samples: SurfaceSamples,
    /// Where the instance was when the part was made.
    pub placed: Placed,
}

impl Part {
    /// The part with what goes along where the instance is now: its grid and its divided surface. Samples on
    /// a mesh of the scene do not know where they are, and triangles of a host stay. `None` when it is right
    /// as it is.
    pub(super) fn moved(&self, scene: &Scene3dData) -> Option<Result<Self, FieldError>> {
        let has_grid = matches!(self.samples, SurfaceSamples::Grid { .. });
        if !has_grid && !matches!(self.place, Place::Own { follows: true, .. }) {
            return None;
        }
        let travel = self.placed.travel(scene)?;
        Some(self.taken(&travel, scene))
    }

    fn taken(&self, travel: &Transform, scene: &Scene3dData) -> Result<Self, FieldError> {
        let mut part = self.clone();
        part.placed = Placed::of(scene, self.place.on());
        if let SurfaceSamples::Grid { grid, .. } = &mut part.samples {
            *grid = Arc::new(grid.placed(travel)?);
        }
        if let Place::Own {
            mesh,
            on,
            follows: true,
        } = &mut part.place
        {
            let mut there = CpuMesh::clone(mesh);
            there.transform = on
                .and_then(|id| scene.mesh(id))
                .map_or_else(|| after(travel, &mesh.transform), |m| m.transform);
            // A box that is a little too large does, and a step of a drag does not read every vertex.
            let travel = travel.matrix().map(|v| v as f32);
            there.bounds = padded(&turned(&mesh.bounds, &travel));
            *mesh = Arc::new(there);
        }
        Ok(part)
    }
}

/// The transform of a mesh that goes along.
pub(super) fn after(travel: &Transform, transform: &[f32; 16]) -> [f32; 16] {
    pcb_scene3d::math::mul(travel.matrix(), &transform.map(f64::from)).map(|v| v as f32)
}

/// One field on some surfaces of one scene, with its colour scale. Making one copies no geometry
/// and no samples, so a new frame is a new layer.
#[derive(Debug, Clone)]
pub struct FieldLayer {
    info: FieldInfo,
    scale: ColorScale,
    revision: u64,
    /// Where the instances of that scene were.
    arrangement: u64,
    parts: Vec<Part>,
    /// Counted when they are first asked for. Clones share them.
    stats: Arc<OnceLock<Stats>>,
    /// Whether it is drawn and probed.
    pub visible: bool,
    /// What of its data is shown beside or in place of the values.
    pub inspect: Inspect,
    pub(super) outlines: Option<super::inspection::Outlines>,
    pub(super) elements: Option<Arc<super::inspection::ElementSource>>,
}

impl FieldLayer {
    /// A layer without values for `scene`. A view with a scene of another
    /// [revision](Scene3dData::revision) does not show it.
    pub fn new(scene: &Scene3dData, info: FieldInfo, scale: ColorScale) -> Self {
        Self {
            info,
            scale,
            revision: scene.revision(),
            arrangement: scene.arrangement(),
            parts: Vec::new(),
            stats: Arc::default(),
            visible: true,
            inspect: Inspect::default(),
            outlines: None,
            elements: None,
        }
    }

    /// What the field is.
    pub fn info(&self) -> &FieldInfo {
        &self.info
    }

    /// Its colours and bounds.
    pub fn scale(&self) -> &ColorScale {
        &self.scale
    }

    /// The same values in other colours. Nothing is uploaded again.
    #[must_use]
    pub fn with_scale(mut self, scale: ColorScale) -> Self {
        self.scale = scale;
        self
    }

    /// The same values under another name.
    #[must_use]
    pub(crate) fn with_info(mut self, info: FieldInfo) -> Self {
        self.info = info;
        self
    }

    /// The layer as if it was visible.
    pub(crate) fn switched_on(&self) -> Arc<Self> {
        let mut layer = self.clone();
        layer.visible = true;
        Arc::new(layer)
    }

    /// The surfaces it brings itself.
    #[doc(hidden)]
    pub fn own_surfaces(&self) -> impl Iterator<Item = &CpuMesh> {
        self.parts.iter().filter_map(|p| p.place.own())
    }

    /// The scene it was made for.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Where the instances of that scene were.
    #[doc(hidden)]
    pub fn arrangement(&self) -> u64 {
        self.arrangement
    }

    /// The same values as if the layer was made while the instances were elsewhere.
    pub(super) fn arranged(mut self, arrangement: u64) -> Self {
        self.arrangement = arrangement;
        self
    }

    pub(super) fn parts(&self) -> &[Part] {
        &self.parts
    }

    pub(super) fn add(&mut self, part: Part) {
        self.elements = None;
        self.parts.push(part);
        self.stats = Arc::default();
    }

    /// Counts and bounds of all samples given. The first call reads the samples; later ones, those of
    /// clones and those of the layer in other colours do not. Of the moment of a [`Cycle`](ecad_field::Cycle)
    /// those of the whole cycle, so that one scale fits every moment.
    pub fn stats(&self) -> Stats {
        *self.stats.get_or_init(|| self.count())
    }

    fn count(&self) -> Stats {
        let mut seen = std::collections::BTreeSet::new();
        let sets = self.parts.iter().map(|p| p.samples.samples());
        sets.filter(|s| seen.insert(s.stamp().number()))
            .map(|s| match s.cycle() {
                Some((cycle, _)) => cycle.stats(),
                None => Stats::of(s.iter()),
            })
            .reduce(Stats::union)
            .unwrap_or_else(|| Stats::of([]))
    }

    /// The layer at another moment of the cycles it was made of, the phase of `frame`. No sample is
    /// read or copied, and a view that has shown any moment uploads nothing for this one.
    ///
    /// # Errors
    /// [`FieldError::Phase`] when `frame` has no phase or some of the samples are not of a
    /// [`Cycle`](ecad_field::Cycle).
    pub fn turned(&self, frame: &FrameId) -> Result<Self, FieldError> {
        let degrees = frame.phase.ok_or(FieldError::Phase)?;
        let info = FieldInfo {
            frame: *frame,
            ..self.info.clone()
        };
        self.changed(info, |s| s.turned(degrees).ok_or(FieldError::Phase))
    }

    /// The same surfaces with what `change` gives in place of their samples, as many as there were.
    pub(super) fn changed(
        &self,
        info: FieldInfo,
        change: impl Fn(&Samples) -> Result<Samples, FieldError>,
    ) -> Result<Self, FieldError> {
        let change = |old: &Samples| {
            let new = change(old)?;
            FieldError::check_length(old.len(), new.len())?;
            Ok(new)
        };
        // One grid lies on many meshes, and stays one.
        let mut grids: HashMap<*const Grid2, Arc<Grid2>> = HashMap::new();
        let mut parts = Vec::with_capacity(self.parts.len());
        for part in &self.parts {
            let samples = match &part.samples {
                SurfaceSamples::Vertices(s) => SurfaceSamples::Vertices(change(s)?),
                SurfaceSamples::Triangles(s) => SurfaceSamples::Triangles(change(s)?),
                SurfaceSamples::Cells {
                    values,
                    of_triangle,
                } => SurfaceSamples::Cells {
                    values: change(values)?,
                    of_triangle: Arc::clone(of_triangle),
                },
                SurfaceSamples::Grid { grid, reach } => {
                    let grid = match grids.entry(Arc::as_ptr(grid)) {
                        Entry::Occupied(made) => Arc::clone(made.get()),
                        Entry::Vacant(place) => {
                            let made = grid.with_samples(change(grid.samples())?)?;
                            Arc::clone(place.insert(Arc::new(made)))
                        }
                    };
                    SurfaceSamples::Grid {
                        grid,
                        reach: *reach,
                    }
                }
            };
            parts.push(Part {
                place: part.place.clone(),
                samples,
                placed: part.placed,
            });
        }
        Ok(Self {
            info,
            scale: self.scale.clone(),
            parts,
            stats: Arc::default(),
            outlines: self.outlines.clone(),
            elements: None,
            ..*self
        })
    }

    fn put(
        &mut self,
        scene: &Scene3dData,
        id: MeshId,
        samples: SurfaceSamples,
    ) -> Result<(), FieldError> {
        if scene.revision() != self.revision {
            return Err(FieldError::Revision);
        }
        let mesh = scene.mesh(id).ok_or(FieldError::Index {
            index: id.index as usize,
            len: scene.meshes.len(),
        })?;
        samples.check(mesh)?;
        self.add(Part {
            place: Place::Mesh(id),
            samples,
            placed: Placed::of(scene, Some(id)),
        });
        Ok(())
    }

    /// Puts one value on every vertex of a mesh of the scene.
    ///
    /// # Errors
    /// [`FieldError::Revision`] for another scene, [`FieldError::Index`] when it has no such mesh,
    /// [`FieldError::Length`] when there is not one value per vertex.
    pub fn on_vertices(
        &mut self,
        scene: &Scene3dData,
        mesh: MeshId,
        values: Samples,
    ) -> Result<(), FieldError> {
        self.put(scene, mesh, SurfaceSamples::Vertices(values))
    }

    /// Puts one value on every triangle of a mesh of the scene.
    ///
    /// # Errors
    /// As [`Self::on_vertices`], with one value per triangle.
    pub fn on_triangles(
        &mut self,
        scene: &Scene3dData,
        mesh: MeshId,
        values: Samples,
    ) -> Result<(), FieldError> {
        self.put(scene, mesh, SurfaceSamples::Triangles(values))
    }

    /// Puts the value of a cell on each triangle of a mesh of the scene. `of_triangle` names the
    /// cell of every triangle.
    ///
    /// # Errors
    /// As [`Self::on_vertices`], and [`FieldError::Index`] for a cell that has no value.
    pub fn on_cells(
        &mut self,
        scene: &Scene3dData,
        mesh: MeshId,
        values: Samples,
        of_triangle: impl Into<Arc<[u32]>>,
    ) -> Result<(), FieldError> {
        let of_triangle = of_triangle.into();
        let samples = SurfaceSamples::Cells {
            values,
            of_triangle,
        };
        self.put(scene, mesh, samples)
    }

    /// Puts a grid on every part of a mesh within `reach` millimetres of it. The mesh's holes and
    /// clearances stay open. This is the way for a field that bends within a large triangle, as
    /// those of a copper plane are. The grid lies where it is right for `scene` and goes along when the
    /// instance of the mesh moves.
    ///
    /// # Errors
    /// As [`Self::on_vertices`], and [`FieldError::Range`] when `reach` is not usable.
    pub fn on_grid(
        &mut self,
        scene: &Scene3dData,
        mesh: MeshId,
        grid: &Arc<Grid2>,
        reach: f64,
    ) -> Result<(), FieldError> {
        let grid = Arc::clone(grid);
        self.put(scene, mesh, SurfaceSamples::Grid { grid, reach })
    }

    /// Puts samples on a [`SurfaceMesh`]. Layers that use one share its triangles, so new samples
    /// upload themselves only. It lies a trace nearer to the eye than a surface of the scene at the
    /// same place. One that belongs to a mesh is shown, hidden and cut with it, and its probes name
    /// that mesh. Triangles of the host are not shown while the instances are elsewhere than they were. Those
    /// of [`SurfaceMesh::divided`] go along.
    ///
    /// # Errors
    /// [`FieldError::Revision`] for another scene, and what [`Self::on_vertices`],
    /// [`Self::on_cells`] or [`Self::on_grid`] refuses for samples of that kind.
    pub fn on(
        &mut self,
        scene: &Scene3dData,
        surface: &SurfaceMesh,
        samples: SurfaceSamples,
    ) -> Result<(), FieldError> {
        if [surface.revision, scene.revision()] != [self.revision; 2] {
            return Err(FieldError::Revision);
        }
        samples.check(&surface.mesh)?;
        let surface = surface.in_scene(scene);
        self.add(Part {
            place: Place::Own {
                mesh: Arc::clone(&surface.mesh),
                on: surface.on,
                follows: surface.divides,
            },
            samples,
            placed: Placed::of(scene, surface.on),
        });
        Ok(())
    }

    /// Puts samples on a surface that is used once: [`SurfaceMesh::new`] and [`Self::on`].
    ///
    /// # Errors
    /// As those two.
    pub fn on_surface(
        &mut self,
        scene: &Scene3dData,
        surface: &ResultSurface<'_>,
        samples: SurfaceSamples,
    ) -> Result<(), FieldError> {
        self.on(scene, &SurfaceMesh::new(scene, surface)?, samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_field::Transform;

    /// PV-FIELD-3.9
    #[test]
    fn samples_are_counted_once_until_there_are_more_of_them() {
        let scene = Scene3dData::default();
        let surface = ResultSurface {
            name: "a",
            positions: &[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            indices: &[0, 1, 2],
            transform: Transform::IDENTITY,
            on: None,
        };
        let scale = |high| ColorScale::linear(0.0, high).unwrap();
        let mut layer = FieldLayer::new(&scene, FieldInfo::default(), scale(1.0));
        let put = |layer: &mut FieldLayer, value: f32| {
            let samples = SurfaceSamples::Triangles(Samples::new(vec![value]));
            layer.on_surface(&scene, &surface, samples).unwrap();
        };
        put(&mut layer, 1.0);
        let other = layer.clone().with_scale(scale(2.0));
        assert_eq!(layer.stats.get(), None);
        assert_eq!(layer.stats().bounds, Some((1.0, 1.0)));
        assert_eq!(other.stats.get(), Some(&layer.stats()));
        assert!(layer.switched_on().stats.get().is_some());

        put(&mut layer, 3.0);
        assert_eq!(layer.stats().bounds, Some((1.0, 3.0)));
        assert_eq!(other.stats().bounds, Some((1.0, 1.0)));
    }
}
