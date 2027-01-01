//! One field on surfaces less another.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ecad_field::{
    ColorScale, CompareError, Compatible, Coverage, FieldError, FieldInfo, FrameId, Grid2,
    Interpolation, Mapping, Reading, Registered, Samples, Stated, Validity,
};

use super::layer::{Part, Place};
use super::pick::locate;
use super::{FieldLayer, Probe, SurfaceSamples};
use crate::scene3d::{CpuMesh, MeshId, Scene3dData};

/// Why two layers have no difference. Its text can be shown.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum DifferenceError {
    /// The fields failed a check of [`Compatible`].
    Fields(CompareError),
    /// A field has a cyclic scale. Phases differ by a part of a turn, not by their numbers: take the
    /// difference of the phasors.
    Phase,
    /// A layer was made for another revision of the scene, or the surfaces of the two for other places of
    /// its instances.
    Revision,
    /// The samples belong to this mesh in different ways, such as to its vertices and to its
    /// triangles, or to different cells or surfaces.
    Association(String),
    /// A layer has several sets of samples on this mesh, so that it is not told which one counts.
    Several(String),
}

impl std::fmt::Display for DifferenceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fields(e) => e.fmt(f),
            Self::Phase => write!(f, "phases are not compared by subtraction"),
            Self::Revision => write!(f, "the fields are not both of the geometry shown"),
            Self::Association(mesh) => {
                write!(f, "the samples on '{mesh}' belong to it in different ways")
            }
            Self::Several(mesh) => write!(f, "a field has several sets of samples on '{mesh}'"),
        }
    }
}

impl std::error::Error for DifferenceError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Fields(e) => Some(e),
            Self::Phase | Self::Revision | Self::Association(_) | Self::Several(_) => None,
        }
    }
}

impl From<CompareError> for DifferenceError {
    fn from(e: CompareError) -> Self {
        Self::Fields(e)
    }
}

/// Both fields and their difference at one place.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Compared {
    /// The first field.
    pub a: Reading,
    /// The second field.
    pub b: Reading,
    /// The first less the second, as it is drawn. Without a value where either has none.
    pub difference: Reading,
}

/// A field less another, on the surfaces that both are on. Making one passes over all samples and
/// can be done on another thread.
///
/// The colours are symmetric about 0. A place where either field has no value has none.
///
/// For values on planes, give [`Compatible::grids`] the samples of both and
/// [`FieldPlane::grid`](super::FieldPlane::grid) the difference.
#[derive(Debug, Clone)]
pub struct Difference {
    fields: [Arc<FieldLayer>; 2],
    layer: Arc<FieldLayer>,
    coverage: Coverage,
    apart: usize,
}

/// Samples of both fields on one surface, less each other, and where they overlap. The coverage is
/// `None` when that of the same two grids was given before.
type Made = Result<(SurfaceSamples, Option<Coverage>), DifferenceError>;

/// Where a grid lies and how it is read, by every bit.
type GridPlace = ([usize; 2], [[u64; 3]; 3], Interpolation);

fn place(grid: &Grid2) -> GridPlace {
    let [u, v] = grid.step();
    let bits = [grid.origin(), u, v].map(|p| p.map(f64::to_bits));
    (grid.size(), bits, grid.interpolation)
}

/// The samples of both fields.
type Pair = (u64, u64);

/// The differences made so far. Only what follows from the samples alone is kept by the samples:
/// where they lie is another matter on every surface.
struct Subtraction<'a> {
    infos: [&'a FieldInfo; 2],
    stated: Stated,
    tolerance: f64,
    values: HashMap<Pair, Result<(Samples, Coverage), CompareError>>,
    /// One grid lies on many meshes. It counts once, and stays one texture.
    grids: HashMap<(Pair, [GridPlace; 2]), Arc<Grid2>>,
}

impl Subtraction<'_> {
    fn samples(&mut self, x: &Samples, y: &Samples) -> Result<(Samples, Coverage), CompareError> {
        let [a, b] = self.infos;
        let stated = self.stated;
        let made = self.values.entry((x.version(), y.version()));
        let made = made.or_insert_with(|| {
            let pair = Compatible::samples((a, x), (b, y), stated)?;
            Ok((pair.difference(), pair.coverage()))
        });
        made.clone()
    }

    fn grid(
        &mut self,
        x: &Grid2,
        y: &Grid2,
    ) -> Result<(Arc<Grid2>, Option<Coverage>), CompareError> {
        let [a, b] = self.infos;
        let pair = Registered::new((a, x), (b, y), self.stated, self.tolerance)?;
        let versions = (x.samples().version(), y.samples().version());
        let key = (versions, [place(x), place(y)]);
        if let Some(known) = self.grids.get(&key) {
            return Ok((Arc::clone(known), None));
        }
        let (values, coverage) = self.samples(x.samples(), y.samples())?;
        let made = pair.with_samples(values);
        let made = Arc::new(made.map_err(|_| CompareError::Registration)?);
        self.grids.insert(key, Arc::clone(&made));
        Ok((made, Some(coverage)))
    }

    fn surface(
        &mut self,
        name: &dyn Fn() -> String,
        a: &SurfaceSamples,
        b: &SurfaceSamples,
    ) -> Made {
        Ok(match (a, b) {
            (SurfaceSamples::Vertices(x), SurfaceSamples::Vertices(y)) => {
                let (made, coverage) = self.samples(x, y)?;
                (SurfaceSamples::Vertices(made), Some(coverage))
            }
            (SurfaceSamples::Triangles(x), SurfaceSamples::Triangles(y)) => {
                let (made, coverage) = self.samples(x, y)?;
                (SurfaceSamples::Triangles(made), Some(coverage))
            }
            (
                SurfaceSamples::Cells {
                    values: x,
                    of_triangle,
                },
                SurfaceSamples::Cells {
                    values: y,
                    of_triangle: other,
                },
            ) if of_triangle == other => {
                let (values, coverage) = self.samples(x, y)?;
                let of_triangle = Arc::clone(of_triangle);
                let made = SurfaceSamples::Cells {
                    values,
                    of_triangle,
                };
                (made, Some(coverage))
            }
            (
                SurfaceSamples::Grid { grid: x, reach },
                SurfaceSamples::Grid {
                    grid: y,
                    reach: other,
                },
            ) => {
                let (grid, coverage) = self.grid(x, y)?;
                let made = SurfaceSamples::Grid {
                    grid,
                    // Beyond the reach of either, that one has no value.
                    reach: reach.min(*other),
                };
                (made, coverage)
            }
            _ => return Err(DifferenceError::Association(name())),
        })
    }
}

fn same_surface(a: Option<&CpuMesh>, b: Option<&CpuMesh>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            let place = |m: &CpuMesh| m.transform.map(f32::to_bits);
            // Fields on one surface share its lists, which can be large.
            let shared =
                Arc::ptr_eq(&a.vertices, &b.vertices) && Arc::ptr_eq(&a.indices, &b.indices);
            place(a) == place(b) && (shared || a.vertices == b.vertices && a.indices == b.indices)
        }
        (None, None) => true,
        _ => false,
    }
}

/// Whether two parts on one mesh were made for the same place of its instance. Equal places in the scene are
/// other places of a board that has moved between them. Samples on a mesh of the scene belong to the mesh
/// wherever it is. Triangles of a host are shown in one arrangement of all instances only.
fn is_for_one_place(x: &Part, y: &Part) -> bool {
    let has_grid = |p: &Part| matches!(p.samples, SurfaceSamples::Grid { .. });
    match x.place {
        Place::Mesh(_) => !(has_grid(x) || has_grid(y)) || x.placed.is_at(&y.placed),
        Place::Own {
            on: Some(_),
            follows,
            ..
        } => x.placed.is_arranged_as(&y.placed) || follows && x.placed.is_at(&y.placed),
        Place::Own { on: None, .. } => true,
    }
}

/// What the difference of two fields is called. Each has its frame beside its name when they differ.
fn info_of(x: &FieldInfo, y: &FieldInfo) -> FieldInfo {
    let name = |of: &FieldInfo| {
        if x.frame == y.frame {
            of.name.clone()
        } else {
            format!("{} ({})", of.name, of.frame.label())
        }
    };
    FieldInfo {
        id: format!("{} − {}", x.id, y.id),
        name: format!("{} − {}", name(x), name(y)),
        unit: x.unit.clone(),
        frame: x.frame,
    }
}

impl Difference {
    /// The first field less the second. The host states what no number shows ([`Stated`]); units,
    /// frames, sizes and places are checked. Grids may lie `tolerance` millimetres apart.
    ///
    /// Samples are paired by the mesh they were put on, and those on surfaces of their own by equal
    /// triangles. Grids and surfaces are refused when the instance of their mesh was moved between the
    /// two fields, as their places are then others of the board. A surface that only one field is on has no difference ([`Self::apart`]).
    ///
    /// # Errors
    /// [`DifferenceError`], whose text says which check failed.
    pub fn new(
        scene: &Scene3dData,
        a: &Arc<FieldLayer>,
        b: &Arc<FieldLayer>,
        stated: Stated,
        tolerance: f64,
    ) -> Result<Self, DifferenceError> {
        if [a, b].iter().any(|l| l.revision() != scene.revision()) {
            return Err(DifferenceError::Revision);
        }
        if [a, b].iter().any(|l| l.scale().coefficients().wrap) {
            return Err(DifferenceError::Phase);
        }
        let mut of_b = places(scene, b)?;
        let mut made: Vec<(usize, SurfaceSamples)> = Vec::new();
        let mut coverage = Coverage::default();
        let mut apart = 0;
        let mut subtraction = Subtraction {
            infos: [a.info(), b.info()],
            stated,
            tolerance,
            values: HashMap::new(),
            grids: HashMap::new(),
        };
        for (key, i) in places(scene, a)? {
            let Some(j) = of_b.remove(&key) else {
                apart += 1;
                continue;
            };
            let (x, y) = (&a.parts()[i], &b.parts()[j]);
            if !is_for_one_place(x, y) {
                return Err(DifferenceError::Revision);
            }
            if !same_surface(x.place.own(), y.place.own()) {
                return Err(DifferenceError::Association(title(scene, &key)));
            }
            match subtraction.surface(&|| title(scene, &key), &x.samples, &y.samples) {
                Ok((samples, some)) => {
                    let some = some.unwrap_or_default();
                    coverage.both += some.both;
                    coverage.only_a += some.only_a;
                    coverage.only_b += some.only_b;
                    coverage.neither += some.neither;
                    made.push((i, samples));
                }
                // Other surfaces may still have one.
                Err(DifferenceError::Fields(CompareError::NoOverlap)) => {}
                Err(e) => return Err(e),
            }
        }
        if made.is_empty() {
            return Err(CompareError::NoOverlap.into());
        }
        apart += of_b.len();
        // In the order of the first field, whose later surfaces lie on top.
        made.sort_by_key(|(i, _)| *i);
        let layer = Self::layer_of(scene, a, b, made)?;
        Ok(Self {
            fields: [Arc::clone(a), Arc::clone(b)],
            layer: Arc::new(layer),
            coverage,
            apart,
        })
    }

    fn layer_of(
        scene: &Scene3dData,
        a: &FieldLayer,
        b: &FieldLayer,
        made: Vec<(usize, SurfaceSamples)>,
    ) -> Result<FieldLayer, DifferenceError> {
        let info = info_of(a.info(), b.info());
        let usable = |e: FieldError| match e {
            FieldError::Revision => DifferenceError::Revision,
            _ => DifferenceError::Association(info.name.clone()),
        };
        let scale = |limit| ColorScale::symmetric(limit).map(|s| s.with_unit(info.unit.as_str()));
        // Where the instances were when the fields were made, which may not be where they are.
        let layer = FieldLayer::new(scene, info.clone(), scale(1.0).map_err(usable)?);
        let mut layer = layer.arranged(a.arrangement());
        for (i, samples) in made {
            let Part { place, placed, .. } = a.parts()[i].clone();
            layer.add(Part {
                place,
                samples,
                placed,
            });
        }
        let range = layer.stats().range(Mapping::Symmetric);
        if let Some((_, limit)) = range {
            layer = layer.with_scale(scale(limit).map_err(usable)?);
        }
        Ok(layer)
    }

    /// With bounds of `-limit` and `limit`, such as those of all frames. Without this they hold the
    /// largest difference there is.
    ///
    /// # Errors
    /// [`FieldError::Range`] when the limit is not a usable number above 0.
    pub fn with_limit(mut self, limit: f32) -> Result<Self, FieldError> {
        let unit = self.layer.scale().unit();
        let scale = ColorScale::symmetric(limit)?.with_unit(unit);
        self.layer = Arc::new((*self.layer).clone().with_scale(scale));
        Ok(self)
    }

    /// The two fields and their difference at another moment of the cycles they were made of, as
    /// [`FieldLayer::turned`] gives it. Nothing is compared or subtracted again. When the frames of the
    /// fields differ, `frame` is that of the first and the second keeps all of its own but the phase.
    ///
    /// # Errors
    /// [`FieldError::Phase`] when `frame` has no phase or the samples are not all of a cycle. The
    /// difference of two lengths is not. Make it with [`Self::new`] then.
    pub fn turned(&self, frame: &FrameId) -> Result<Self, FieldError> {
        let [a, b] = &self.fields;
        let of_b = if a.info().frame == b.info().frame {
            *frame
        } else {
            FrameId {
                phase: frame.phase,
                ..b.info().frame
            }
        };
        let (a, b) = (a.turned(frame)?, b.turned(&of_b)?);
        let info = info_of(a.info(), b.info());
        Ok(Self {
            layer: Arc::new(self.layer.turned(frame)?.with_info(info)),
            fields: [Arc::new(a), Arc::new(b)],
            ..*self
        })
    }

    /// The difference as a layer, to be read or shown as any other.
    pub fn layer(&self) -> &Arc<FieldLayer> {
        &self.layer
    }

    /// The two fields.
    pub fn fields(&self) -> &[Arc<FieldLayer>; 2] {
        &self.fields
    }

    /// At how many samples both fields have a value, one of them or none, on the surfaces that have
    /// a difference.
    pub fn coverage(&self) -> Coverage {
        self.coverage
    }

    /// Surfaces that only one of the fields is on.
    pub fn apart(&self) -> usize {
        self.apart
    }

    /// Both fields and the difference at the place of a probe. `None` when the probe is not on a
    /// surface that has a difference.
    pub fn read(&self, scene: &Scene3dData, probe: &Probe) -> Option<Compared> {
        if probe.cut_face || scene.revision() != self.layer.revision() {
            return None;
        }
        let at = probe.place(scene)?;
        let read = |layer: &FieldLayer| {
            let own = |p: &&Part| {
                p.place.own().is_some_and(|m| m.name == probe.name) && p.place.on() == probe.mesh
            };
            let on = |p: &&Part| p.place.own().is_none() && p.place.on() == probe.mesh;
            let parts = || layer.parts().iter();
            let part = parts().find(own).or_else(|| parts().find(on))?;
            let moved = part.moved(scene).transpose().ok()?;
            let part = moved.as_ref().unwrap_or(part);
            let mesh = match part.place.own() {
                Some(mesh) => mesh,
                None => scene.mesh(probe.mesh?)?,
            };
            // Each layer may divide the surface into triangles of its own.
            let (primitive, weights) = locate(mesh, at, (probe.primitive, probe.weights))?;
            let (primitive, scale) = (primitive as usize, layer.scale());
            Some(part.samples.read(mesh, primitive, weights, at, scale).0)
        };
        let [a, b] = &self.fields;
        let difference = read(&self.layer)?;
        let none = Reading::None(Validity::Missing);
        Some(Compared {
            a: read(a).unwrap_or(none),
            b: read(b).unwrap_or(none),
            difference,
        })
    }
}

/// What names a surface in both layers: its mesh, and its own name when a layer brought it.
type PlaceKey = (Option<MeshId>, Option<Arc<str>>);

/// The name of a surface in a message.
fn title(scene: &Scene3dData, (on, own): &PlaceKey) -> String {
    let mesh = || scene.mesh((*on)?).map(|m| Arc::clone(&m.name));
    let name = own.clone().or_else(mesh);
    name.map_or_else(String::new, |n| (*n).to_owned())
}

/// The parts of a layer by where they are.
fn places(
    scene: &Scene3dData,
    layer: &FieldLayer,
) -> Result<BTreeMap<PlaceKey, usize>, DifferenceError> {
    let mut out = BTreeMap::new();
    for (i, part) in layer.parts().iter().enumerate() {
        let own = part.place.own().map(|m| Arc::clone(&m.name));
        let key = (part.place.on(), own);
        if out.contains_key(&key) {
            return Err(DifferenceError::Several(title(scene, &key)));
        }
        out.insert(key, i);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::Reading::Value;
    use super::*;
    use ecad_field::{FrameMatch, Transform};

    fn grid(first: f32) -> Grid2 {
        let values = (0_u8..12).map(|i| Value(first + f32::from(i)));
        let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        Grid2::new([4, 3], [0.0; 3], step, Samples::from_readings(values)).unwrap()
    }

    #[test]
    fn many_meshes_and_boards_cost_one_subtraction() {
        let info = FieldInfo::default();
        let mut made = Subtraction {
            infos: [&info, &info],
            stated: Stated {
                same_quantity: true,
                registered: true,
                frames: FrameMatch::ANY,
            },
            tolerance: 0.0,
            values: HashMap::new(),
            grids: HashMap::new(),
        };
        let (a, b) = (grid(5.0), grid(2.0));
        let (first, coverage) = made.grid(&a, &b).unwrap();
        assert_eq!(coverage.unwrap().both, 12);
        for _ in 0..1000 {
            // Each mesh may come with a grid of its own, as long as it is the same one.
            let (again, coverage) = made.grid(&a.clone(), &b.clone()).unwrap();
            assert!(Arc::ptr_eq(&first, &again));
            assert_eq!(coverage, None, "counted once");
        }
        for i in 1..=100 {
            let mut to = *Transform::IDENTITY.matrix();
            to[12] = 10.0 * f64::from(i);
            let to = Transform::new(to).unwrap();
            let (x, y) = (a.placed(&to).unwrap(), b.placed(&to).unwrap());
            let (there, coverage) = made.grid(&x, &y).unwrap();
            assert_eq!(there.origin(), x.origin());
            let version = there.samples().version();
            assert_eq!(version, first.samples().version(), "one set of numbers");
            assert_eq!(coverage.unwrap().both, 12, "another grid");
        }
        assert_eq!((made.values.len(), made.grids.len()), (1, 101));
    }
}
