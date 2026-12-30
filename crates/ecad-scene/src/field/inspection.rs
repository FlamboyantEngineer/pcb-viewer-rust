//! Display numerical cells on the existing field layers. Cell IDs always index the
//! source mesh, including across visibility changes and edge sampling.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use ecad_field::geometry::{around, sub};
use ecad_field::{
    CellMesh, ColorScale, Cuboid, FieldError, FieldInfo, Mapping, Palette, Plane, Reading, Samples,
    Stats, Transform, V3, Validity,
};

use super::{
    FieldLayer, FieldPlane, Probe, ResultSurface, SampleId, SurfaceSamples, cells::cell_origin,
    surface::local_origin,
};
use crate::Scene3dData;

mod elements;
pub(super) use elements::ElementSource;
pub use elements::{ElementHit, ElementInspection};

#[cfg(test)]
mod tests;

/// Associations in the host's immutable mesh, one per cell.
#[derive(Clone, Copy, Debug)]
pub struct CellTag {
    /// Host's stable physical region ID.
    pub body: usize,
    /// Host's stable material ID. A cell without one uses the masked pattern.
    pub material: Option<usize>,
    /// Exterior sides of this region, low bit first. Cuboids use -X, +X,
    /// -Y, +Y, -Z, +Z in local axes. Mixed elements index the outward rings
    /// of [their connectivity](ecad_field::elements::Connectivity::faces).
    pub sides: u8,
    /// False for hidden cells and those outside an isolated region.
    pub visible: bool,
}

/// Only the two dimensions with physical meaning have continuous legends.
#[derive(Clone, Copy, Debug, Default)]
pub enum Mode {
    /// Neutral edges without a colour wash.
    #[default]
    Wire,
    /// Material IDs index the host's swatches, repeating across the table.
    Material(&'static [[u8; 3]]),
    /// Physical region IDs index the host's swatches, repeating across the table.
    Region(&'static [[u8; 3]]),
    /// Longest cell edge in mm.
    Size,
    /// Longest edge divided by shortest edge, including thin layers.
    Aspect,
}

/// Host choices. Rebuild on changes to geometry, visibility, selection or style.
/// Use [`Inspection::section`] alone while moving the cut.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// What the colours represent.
    pub mode: Mode,
    /// A cell or a particular side of it. Side numbering follows [`CellTag::sides`].
    pub selected: Option<(usize, Option<u8>)>,
    /// Maximum number of ordinary side outlines. The selection and the section
    /// remain complete. The unsampled faces still hide the cells behind them.
    pub limit: usize,
    /// Section through the mesh, shared with the scene clipping controls.
    pub plane: Option<Plane>,
    /// Opacity of filled regions and scalar maps, from zero through one.
    pub opacity: f32,
    /// Edge ink from the host theme in sRGB.
    pub ink: [u8; 3],
    /// Selection ink from the host theme in sRGB.
    pub accent: [u8; 3],
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Wire,
            selected: None,
            limit: 5_000,
            plane: None,
            opacity: 1.,
            ink: [132; 3],
            accent: [248, 177, 23],
        }
    }
}

/// The visible numerical side or interior point under a pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// Physical region.
    pub body: usize,
    /// Source mesh index.
    pub cell: usize,
    /// Together with the cell, identifies a side. None inside a section.
    /// A contact on part of a side needs the host's patch data.
    pub side: Option<u8>,
    /// Point on the actual triangle in scene coordinates.
    pub world_mm: V3,
}

/// Prepared geometry for one revision. Keep the layers across camera changes.
pub struct Inspection {
    /// Give to the scene's `set_fields`.
    pub layers: Vec<Arc<FieldLayer>>,
    /// Give to `set_field_planes` and use the first entry for the section view.
    pub planes: Vec<Arc<FieldPlane>>,
    /// Number of outlined exterior sides, including exterior selections.
    pub shown_sides: usize,
    /// Visible exterior sides before sampling.
    pub total_sides: usize,
    mesh: CellMesh,
    tags: Vec<CellTag>,
    options: Options,
    info: FieldInfo,
    scale: ColorScale,
    samples: Samples,
    stats: Stats,
    sides: Vec<u8>,
    arrangement: u64,
    section_id: String,
}

/// Shared between scene and section shaders. One byte per triangle, in draw order.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct Outlines {
    /// Low three bits name the polygon edges opposite each corner. Bit 3 selects.
    pub mask: Arc<[u8]>,
    /// Ordinary stroke colour.
    pub ink: [u8; 3],
    /// Selected stroke colour.
    pub accent: [u8; 3],
}

impl FieldLayer {
    /// Numerical polygon edges for the renderer.
    #[doc(hidden)]
    pub fn outlines(&self) -> Option<&Outlines> {
        self.outlines.as_ref()
    }
}

fn identity() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    format!("cell-inspection-{}", NEXT.fetch_add(1, Ordering::Relaxed))
}

impl Options {
    // Keep every face for depth and hits, even when there is no stroke.
    // Carry the remainder so the requested outline count is exact.
    fn exterior(
        &self,
        tags: &[CellTag],
        count: impl Fn(usize) -> u8,
        mut emit: impl FnMut(usize, u8, bool, bool) -> Result<(), FieldError>,
    ) -> Result<(usize, usize), FieldError> {
        let total = tags
            .iter()
            .filter(|t| t.visible)
            .map(|t| t.sides.count_ones() as usize)
            .sum();
        let (mut offset, mut shown) = (0, 0);
        for (i, tag) in tags.iter().enumerate().filter(|(_, t)| t.visible) {
            for side in 0..count(i) {
                let selected = self
                    .selected
                    .is_some_and(|(cell, target)| cell == i && target.is_none_or(|s| s == side));
                let exterior = tag.sides & (1 << side) != 0;
                if !selected && !exterior {
                    continue;
                }
                let mut drawn = false;
                if exterior {
                    offset += self.limit.min(total);
                    if offset >= total {
                        drawn = true;
                        offset -= total;
                    }
                    shown += usize::from(drawn || selected);
                }
                emit(i, side, drawn, selected)?;
            }
        }
        Ok((shown, total))
    }
}

impl Mode {
    fn samples(
        self,
        tags: &[CellTag],
        edges: impl Fn(usize) -> Option<[f64; 2]>,
    ) -> Result<Samples, FieldError> {
        if matches!(self, Self::Region([]) | Self::Material([])) {
            return Err(FieldError::Range);
        }
        let mut samples = Vec::with_capacity(tags.len());
        for (i, tag) in tags.iter().enumerate() {
            samples.push(if tag.visible {
                match self {
                    Self::Wire => Reading::Value(0.),
                    Self::Material(colors) => match tag.material {
                        Some(id) => Reading::Value((id % colors.len()) as f32),
                        None => Reading::None(Validity::Masked),
                    },
                    Self::Region(colors) => Reading::Value((tag.body % colors.len()) as f32),
                    Self::Size | Self::Aspect => {
                        let [lo, hi] = edges(i).ok_or(FieldError::Index {
                            index: i,
                            len: tags.len(),
                        })?;
                        let value = if matches!(self, Self::Size) {
                            hi
                        } else {
                            hi / lo
                        };
                        Reading::Value(value as f32)
                    }
                }
            } else {
                Reading::None(Validity::Missing)
            });
        }
        Ok(Samples::from_readings(samples))
    }

    fn scale(self, stats: &Stats, opacity: f32) -> Result<(FieldInfo, ColorScale), FieldError> {
        let (name, unit) = match self {
            Self::Wire => ("Mesh", ""),
            Self::Material(_) => ("Material", ""),
            Self::Region(_) => ("Physical region", ""),
            Self::Size => ("Longest edge", "mm"),
            Self::Aspect => ("Aspect ratio", ""),
        };
        let info = FieldInfo {
            id: identity(),
            name: name.into(),
            unit: unit.into(),
            ..FieldInfo::default()
        };
        let scale = match self {
            Self::Wire => ColorScale::linear(0., 1.)?.with_opacity(0.)?,
            Self::Size | Self::Aspect => {
                if stats.not_finite > 0 {
                    return Err(FieldError::Range);
                }
                ColorScale::automatic(Mapping::Linear, stats)?
                    .unwrap_or(ColorScale::linear(0., 1.)?)
                    .with_unit(unit)
                    .with_opacity(opacity)?
            }
            Self::Material(colors) | Self::Region(colors) => {
                ColorScale::linear(0., (colors.len() - 1).max(1) as f32)?
                    .with_palette(Palette::Custom(colors))
                    .with_opacity(opacity)?
            }
        };
        Ok((info, scale))
    }
}

#[derive(Default)]
struct Polygons {
    origin: Option<V3>,
    vertices: Vec<[f32; 3]>,
    triangles: Vec<u32>,
    cells: Vec<u32>,
    mask: Vec<u8>,
}

impl Polygons {
    fn exterior(bounds: [V3; 2]) -> Self {
        Self {
            origin: Some(cell_origin(bounds)),
            ..Self::default()
        }
    }

    fn add(&mut self, cell: usize, polygon: &[V3], outline: bool, selected: bool) {
        let base = self.vertices.len() as u32;
        // Anchor a section at its first piece. Cells outside the plane can put
        // the exterior origin far from a thin cut in any of the three axes.
        let origin = *self.origin.get_or_insert_with(|| local_origin(polygon[0]));
        self.vertices
            .extend(polygon.iter().map(|&p| sub(p, origin).map(|v| v as f32)));
        for k in 1..polygon.len() - 1 {
            self.triangles
                .extend([base, base + k as u32, base + k as u32 + 1]);
            self.cells.push(cell as u32);
            // Only the fan's first and last triangles have an exterior radial edge.
            let edges = 1 | (u8::from(k == 1) << 2) | (u8::from(k + 2 == polygon.len()) << 1);
            self.mask.push(if selected {
                edges | 8
            } else if outline {
                edges
            } else {
                0
            });
        }
    }

    fn surface(&self) -> Result<ResultSurface<'_>, FieldError> {
        let origin = self.origin.ok_or(FieldError::Size)?;
        Ok(ResultSurface {
            name: "Numerical mesh",
            positions: &self.vertices,
            indices: &self.triangles,
            transform: Transform::of_axes(Transform::IDENTITY.axes(), origin)?,
            on: None,
        })
    }

    fn samples(&mut self, values: &Samples) -> SurfaceSamples {
        SurfaceSamples::Cells {
            values: values.clone(),
            of_triangle: std::mem::take(&mut self.cells).into(),
        }
    }

    fn outlines(self, options: Options, layer: &mut FieldLayer) {
        layer.inspect.edges = true;
        layer.outlines = Some(Outlines {
            mask: self.mask.into(),
            ink: options.ink,
            accent: options.accent,
        });
    }
}

fn corners(cell: &Cuboid, side: u8) -> [V3; 4] {
    let axis = usize::from(side / 2);
    let sign = if side.is_multiple_of(2) { -1. } else { 1. };
    [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[u, v]| {
        let offsets = [sign, u, v * sign];
        std::array::from_fn(|k| {
            cell.center_mm[k]
                + 0.5
                    * (0..3)
                        .map(|i| {
                            let j = (axis + i) % 3;
                            offsets[i] * cell.axes[j][k] * cell.size_mm[j]
                        })
                        .sum::<f64>()
        })
    })
}

impl Inspection {
    /// Prepare the exact side geometry and, optionally, a section. A selected interior
    /// side can be exposed by clipping. No changes are made to scene visibility.
    ///
    /// # Errors
    /// A stale mesh, invalid tag count, side or selection, unusable scale, or errors
    /// from [`FieldLayer::on_surface`] or [`Self::section`].
    pub fn new(
        scene: &Scene3dData,
        mesh: &CellMesh,
        tags: &[CellTag],
        options: &Options,
    ) -> Result<Self, FieldError> {
        if mesh.revision() != scene.revision() {
            return Err(FieldError::Revision);
        }
        FieldError::check_length(mesh.cells().len(), tags.len())?;
        if tags.iter().any(|t| t.sides >= 64)
            || options
                .selected
                .is_some_and(|(i, side)| i >= tags.len() || side.is_some_and(|s| s >= 6))
        {
            return Err(FieldError::Range);
        }
        let samples = options.mode.samples(tags, |i| {
            let edges = mesh.cells().get(i)?.size_mm;
            Some([
                edges.into_iter().fold(f64::INFINITY, f64::min),
                edges.into_iter().fold(0., f64::max),
            ])
        })?;
        let stats = Stats::of(samples.iter());
        let (info, scale) = options.mode.scale(&stats, options.opacity)?;
        let mut inspection = Self {
            layers: Vec::new(),
            planes: Vec::new(),
            shown_sides: 0,
            total_sides: 0,
            mesh: mesh.clone(),
            tags: tags.to_vec(),
            options: *options,
            info,
            scale,
            samples,
            stats,
            sides: Vec::new(),
            arrangement: scene.arrangement(),
            section_id: String::new(),
        };
        inspection.exterior(scene)?;
        if options.plane.is_some() {
            inspection.section(scene, options.plane)?;
        }
        Ok(inspection)
    }

    fn exterior(&mut self, scene: &Scene3dData) -> Result<(), FieldError> {
        let bounds = around(self.mesh.cells().iter().map(|cell| cell.center_mm));
        let mut faces = Polygons::exterior(bounds);
        (self.shown_sides, self.total_sides) = self.options.exterior(
            &self.tags,
            |_| 6,
            |i, side, drawn, selected| {
                faces.add(i, &corners(&self.mesh.cells()[i], side), drawn, selected);
                self.sides.push(side);
                Ok(())
            },
        )?;
        if !faces.cells.is_empty() {
            let mut layer = FieldLayer::new(scene, self.info.clone(), self.scale.clone());
            let samples = faces.samples(&self.samples);
            layer.on_surface(scene, &faces.surface()?, samples)?;
            faces.outlines(self.options, &mut layer);
            self.layers.push(Arc::new(layer));
        }
        Ok(())
    }

    /// Change only the cut. A plane through a void removes the previous section.
    ///
    /// # Errors
    /// [`FieldError::Revision`] for a moved scene and as [`CellMesh::sections`] and
    /// [`FieldPlane::mesh`] for invalid geometry or excessive work.
    pub fn section(&mut self, scene: &Scene3dData, plane: Option<Plane>) -> Result<(), FieldError> {
        self.planes.clear();
        self.section_id = identity();
        if self.mesh.revision() != scene.revision() || self.arrangement != scene.arrangement() {
            return Err(FieldError::Revision);
        }
        let Some(plane) = plane else {
            return Ok(());
        };
        let mut polygons = Polygons::default();
        self.mesh.sections(
            &plane,
            |i| self.tags[i].visible,
            |i, polygon| {
                let selected = self.options.selected.is_some_and(|(cell, _)| cell == i);
                polygons.add(i, polygon, true, selected);
            },
        )?;
        if polygons.cells.is_empty() {
            return Ok(());
        }
        let info = FieldInfo {
            id: self.section_id.clone(),
            ..self.info.clone()
        };
        let samples = polygons.samples(&self.samples);
        let cut = FieldPlane::mesh(
            scene,
            info,
            self.scale.clone(),
            &plane,
            &polygons.surface()?,
            samples,
        )?;
        let mut layer = cut.layer().as_ref().clone();
        polygons.outlines(self.options, &mut layer);
        self.planes.push(Arc::new(cut.of_layer(layer)));
        Ok(())
    }

    /// Decode only a visible probe of this inspection. Physical geometry in front
    /// of the cells, other fields, voids and expired sections yield no numerical hit.
    pub fn hit(&self, probe: &Probe) -> Option<Hit> {
        let SampleId::Cell(cell) = probe.sample? else {
            return None;
        };
        let cell = cell as usize;
        let tag = self.tags.get(cell)?;
        let id = &probe.field.as_ref()?.id;
        let side = if id == &self.info.id {
            Some(*self.sides.get(probe.primitive as usize / 2)?)
        } else if id == &self.section_id && !self.planes.is_empty() {
            None
        } else {
            return None;
        };
        tag.visible.then_some(Hit {
            body: tag.body,
            cell,
            side,
            world_mm: probe.world,
        })
    }

    /// Title, scale and counts for the existing colour legend, including all
    /// visible cells even when only some of the exterior edges are drawn.
    pub fn legend(&self) -> Option<(&str, &ColorScale, Stats)> {
        matches!(self.options.mode, Mode::Size | Mode::Aspect)
            .then(|| (self.info.name.as_str(), &self.scale, self.stats))
            .filter(|(_, _, s)| s.valid > 0)
    }
}
