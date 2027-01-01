//! The parent's inverse map, not the painter's triangle interpolation, answers
//! a probe. Keep f64 corners for reconstruction at thin, distant layers.
use super::{
    CellTag, FieldLayer, FieldPlane, Mode, Options, Polygons, Probe, Scene3dData, SurfaceSamples,
    identity,
};
use crate::field::cells::check_unit;
use ecad_field::{
    ColorScale, FieldError, FieldInfo, Plane, Reading, Samples, Stats, V3, Validity, Volume,
    cells::MAX_TRIANGLES,
    elements::{Association, ElementField, ElementMesh, Location, Side},
};
use std::sync::Arc;

/// A visible location in the source field, including its parent coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElementHit {
    /// Original parent element, physical region and reference coordinates.
    pub location: Location,
    /// Index into the parent's outward rings, or none on a section.
    pub face: Option<u8>,
    /// Point on the actual element in millimetres.
    pub world_mm: V3,
    /// Shape-function evaluation at the point. Ambiguous traces have no value.
    pub reading: Reading,
}

#[derive(Debug)]
struct Span {
    first: usize,
    corner: usize,
    parent: usize,
    face: Option<u8>,
}

#[derive(Debug, Default)]
struct Sources {
    corners: Vec<V3>,
    spans: Vec<Span>,
}

impl Sources {
    fn point(&self, primitive: u32, weights: V3) -> Option<(&Span, V3)> {
        let primitive = primitive as usize;
        let next = self.spans.partition_point(|s| s.first <= primitive);
        let span = self.spans.get(next.checked_sub(1)?)?;
        let end = self
            .spans
            .get(next)
            .map_or(self.corners.len(), |s| s.corner);
        let (a, ring) = self.corners[span.corner..end].split_first()?;
        let [b, c, ..] = ring.get(primitive - span.first..)? else {
            return None;
        };
        // Interpolate offsets so a constant coordinate stays on the face at any distance.
        let p = [0, 1, 2].map(|k| a[k] + ((b[k] - a[k]) * weights[1] + (c[k] - a[k]) * weights[2]));
        Some((span, p))
    }
}

/// The displayed triangles approximate a parent field. Retain the exact
/// sampler with the layer so the view and numerical inspector give the same
/// answer, even at a discontinuity or across a bilinear face.
#[derive(Debug)]
pub(in crate::field) struct ElementSource {
    sources: Sources,
    field: ElementField,
    tags: Arc<[CellTag]>,
    results: bool,
}

impl ElementSource {
    pub(in crate::field) fn hit(&self, primitive: u32, weights: V3) -> Option<(ElementHit, bool)> {
        let (span, world_mm) = self.sources.point(primitive, weights)?;
        let location = self.field.mesh().locate(span.parent, world_mm)?;
        let hit = if self.results {
            self.field
                .sample_visible(world_mm, |i| self.tags[i].visible)
        } else {
            self.field.sample_on(world_mm, Side::Element(span.parent))
        };
        Some((
            ElementHit {
                location,
                face: span.face,
                world_mm,
                reading: hit.reading,
            },
            hit.interpolated,
        ))
    }
}

struct Drawing {
    polygons: Polygons,
    sources: Sources,
    values: Vec<Reading>,
}

impl Drawing {
    fn new(polygons: Polygons) -> Self {
        Self {
            polygons,
            sources: Sources::default(),
            values: Vec::new(),
        }
    }

    fn add(
        &mut self,
        view: &ElementInspection,
        i: usize,
        face: Option<u8>,
        points: &[V3],
        ink: bool,
        selected: bool,
    ) {
        self.sources.spans.push(Span {
            first: self.polygons.cells.len(),
            corner: self.sources.corners.len(),
            parent: i,
            face,
        });
        self.sources.corners.extend_from_slice(points);
        self.polygons.add(i, points, ink, selected);
        // Where the cut coincides with independent traces, do not silently
        // display the first region's temperature. Visibility can select a side.
        let ambiguous = face.is_none() && view.results && {
            let centroid = [0, 1, 2].map(|k| {
                let base = points[0][k];
                base + points.iter().map(|p| p[k] - base).sum::<f64>() / points.len() as f64
            });
            view.read(centroid).sample.is_none()
        };
        // A constant element has one sample for the whole polygon. Only
        // nodal results need the inverse map at each clipped corner.
        if ambiguous || view.field.association() == Association::Element {
            let reading = if ambiguous {
                Reading::None(Validity::Missing)
            } else {
                view.field.samples().get(i)
            };
            self.values
                .extend(std::iter::repeat_n(reading, points.len()));
        } else {
            self.values.extend(
                points
                    .iter()
                    .map(|&p| view.field.sample_on(p, Side::Element(i)).reading),
            );
        }
    }

    fn samples(&self) -> SurfaceSamples {
        SurfaceSamples::Vertices(Samples::from_readings(self.values.iter().copied()))
    }
}

/// Mixed first-order elements on the same exterior and movable section layers
/// as [cuboid inspection](super::Inspection). Clone the Arc layers into the view.
pub struct ElementInspection {
    /// Numerical surface layers to give the scene.
    pub layers: Vec<Arc<FieldLayer>>,
    /// Sections for the scene or its section view.
    pub planes: Vec<Arc<FieldPlane>>,
    /// Number of outlined exterior faces, including exterior selections.
    pub shown_sides: usize,
    /// Visible exterior faces before the outline limit.
    pub total_sides: usize,
    field: ElementField,
    tags: Arc<[CellTag]>,
    options: Options,
    info: FieldInfo,
    section_id: String,
    scale: ColorScale,
    stats: Stats,
    results: bool,
    arrangement: u64,
}

impl ElementInspection {
    /// Display a scalar result. The supplied scale takes precedence over
    /// the geometry colour mode. The outline cap never removes geometry.
    /// The tag body must be the parent's region. Side bits index its local rings.
    ///
    /// # Errors
    /// [`FieldError::Range`] for a scale in another unit than the field. Also a mismatched scene or tag,
    /// unusable geometry or excessive clipping work.
    pub fn new(
        scene: &Scene3dData,
        field: &ElementField,
        tags: &[CellTag],
        options: &Options,
        scale: &ColorScale,
    ) -> Result<Self, FieldError> {
        check_unit(field.info(), scale)?;
        FieldError::check_length(field.mesh().elements().len(), tags.len())?;
        let mut visible = vec![false; field.samples().len()];
        for (i, tag) in tags.iter().enumerate().filter(|(_, t)| t.visible) {
            match field.association() {
                Association::Element => visible[i] = true,
                Association::Vertex => {
                    for &node in field.mesh().elements()[i].connectivity.nodes() {
                        visible[node as usize] = tag.visible;
                    }
                }
            }
        }
        let stats = Stats::of(
            field
                .samples()
                .iter()
                .zip(visible)
                .filter_map(|(r, shown)| shown.then_some(r)),
        );
        Self::build(
            scene,
            field.clone(),
            tags,
            options,
            scale.clone(),
            stats,
            true,
        )
    }

    /// Display the source mesh without a result. Size is the longest edge
    /// and aspect is the longest edge divided by the shortest edge.
    ///
    /// # Errors
    /// As [`Self::new`], also for invalid swatches or an unusable numeric range.
    pub fn mesh(
        scene: &Scene3dData,
        mesh: &ElementMesh,
        tags: &[CellTag],
        options: &Options,
    ) -> Result<Self, FieldError> {
        FieldError::check_length(mesh.elements().len(), tags.len())?;
        let samples = options.mode.samples(tags, |i| mesh.edge_range(i))?;
        let stats = Stats::of(samples.iter());
        let (info, scale) = options.mode.scale(&stats, options.opacity)?;
        let field = mesh.field(scene.revision(), info, Association::Element, samples)?;
        Self::build(scene, field, tags, options, scale, stats, false)
    }

    fn build(
        scene: &Scene3dData,
        field: ElementField,
        tags: &[CellTag],
        options: &Options,
        scale: ColorScale,
        stats: Stats,
        results: bool,
    ) -> Result<Self, FieldError> {
        let mesh = field.mesh();
        if scene.revision() != mesh.revision() {
            return Err(FieldError::Revision);
        }
        for (tag, e) in tags.iter().zip(mesh.elements()) {
            if tag.body != e.region || tag.sides >> e.connectivity.faces().len() != 0 {
                return Err(FieldError::Range);
            }
        }
        if let Some((i, face)) = options.selected
            && mesh.elements().get(i).is_none_or(|e| {
                face.is_some_and(|s| usize::from(s) >= e.connectivity.faces().len())
            })
        {
            return Err(FieldError::Range);
        }
        let mut view = Self {
            layers: Vec::new(),
            planes: Vec::new(),
            shown_sides: 0,
            total_sides: 0,
            info: FieldInfo {
                id: identity(),
                ..field.info().clone()
            },
            section_id: String::new(),
            field,
            tags: Arc::from(tags),
            options: *options,
            scale,
            stats,
            results,
            arrangement: scene.arrangement(),
        };
        let mut drawing = Drawing::new(Polygons::exterior(view.field.bounds()));
        (view.shown_sides, view.total_sides) = options.exterior(
            tags,
            |i| view.field.mesh().elements()[i].connectivity.faces().len() as u8,
            |i, face, ink, selected| {
                let points =
                    view.field
                        .mesh()
                        .face(i, usize::from(face))
                        .ok_or(FieldError::Index {
                            index: i,
                            len: tags.len(),
                        })?;
                if drawing.polygons.cells.len() + points.len() - 2 > MAX_TRIANGLES {
                    return Err(FieldError::Size);
                }
                drawing.add(&view, i, Some(face), &points, ink, selected);
                Ok(())
            },
        )?;
        if !drawing.polygons.cells.is_empty() {
            let mut layer = FieldLayer::new(scene, view.info.clone(), view.scale.clone());
            layer.on_surface(scene, &drawing.polygons.surface()?, drawing.samples())?;
            drawing.polygons.outlines(*options, &mut layer);
            layer.elements = Some(view.source(drawing.sources));
            view.layers.push(Arc::new(layer));
        }
        if options.plane.is_some() {
            view.section(scene, options.plane)?;
        }
        Ok(view)
    }

    /// Change only the cut. Stale probes from its previous position no longer resolve.
    ///
    /// # Errors
    /// A mismatched scene, excessive clipping work or a rejected plane.
    pub fn section(&mut self, scene: &Scene3dData, plane: Option<Plane>) -> Result<(), FieldError> {
        self.planes.clear();
        self.section_id = identity();
        if scene.revision() != self.field.mesh().revision()
            || scene.arrangement() != self.arrangement
        {
            return Err(FieldError::Revision);
        }
        let Some(plane) = plane else { return Ok(()) };
        let mut drawing = Drawing::new(Polygons::default());
        self.field.mesh().sections(
            &plane,
            |i| self.tags[i].visible,
            |i, p| {
                drawing.add(
                    self,
                    i,
                    None,
                    p,
                    true,
                    self.options.selected.is_some_and(|(id, _)| id == i),
                );
            },
        )?;
        if !drawing.polygons.cells.is_empty() {
            let info = FieldInfo {
                id: self.section_id.clone(),
                ..self.info.clone()
            };
            let cut = FieldPlane::mesh(
                scene,
                info,
                self.scale.clone(),
                &plane,
                &drawing.polygons.surface()?,
                drawing.samples(),
            )?;
            let mut layer = cut.layer().as_ref().clone();
            drawing.polygons.outlines(self.options, &mut layer);
            layer.elements = Some(self.source(drawing.sources));
            self.planes.push(Arc::new(cut.of_layer(layer)));
        }
        Ok(())
    }

    fn source(&self, sources: Sources) -> Arc<ElementSource> {
        Arc::new(ElementSource {
            sources,
            field: self.field.clone(),
            tags: Arc::clone(&self.tags),
            results: self.results,
        })
    }

    fn read(&self, p: V3) -> ecad_field::VolumeHit {
        self.field.sample_visible(p, |i| self.tags[i].visible)
    }

    /// Resolve a probe from this view only. Use the original point with its
    /// parent shape functions, even for a nonaffine mapped hex.
    pub fn hit(&self, probe: &Probe) -> Option<ElementHit> {
        let id = &probe.field.as_ref()?.id;
        let layer = if *id == self.info.id {
            self.layers.first()?
        } else if *id == self.section_id {
            self.planes.first()?.layer()
        } else {
            return None;
        };
        layer
            .elements
            .as_ref()?
            .hit(probe.primitive, probe.weights)
            .map(|(hit, _)| hit)
    }

    /// Visible source sample statistics for the normal field legend. Repeated
    /// vertices in clipped polygons do not bias counts or ranges.
    pub fn legend(&self) -> Option<(&str, &ColorScale, Stats)> {
        (self.results || matches!(self.options.mode, Mode::Size | Mode::Aspect))
            .then_some((self.info.name.as_str(), &self.scale, self.stats))
            .filter(|(_, _, s)| s.valid > 0)
    }
}
