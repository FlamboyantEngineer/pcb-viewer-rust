//! Looking at the data of a field itself: where its samples lie, where it has none and which stand
//! out.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use ecad_field::geometry::{length, sub};
use ecad_field::{
    ColorScale, Extreme, FieldError, FieldInfo, GapRegion, Reading, Samples, V3, Validity,
    gap_regions, hotspots,
};
use egui::{Sense, Ui, vec2};

use super::layer::SurfaceSamples;
use super::legend::Sign;
use super::pick::{Bound, bind, bind_planes, read};
use super::places::{Places, frame};
use super::vectors::{Dot, Ground, VectorLayer, usable};
use super::{FieldLayer, FieldPlane, Probe, SampleId};
use crate::scene3d::{MeshId, Scene3dData};

/// How a layer shows its data. Neither changes what a probe reads, and nothing is computed or
/// uploaded again but the triangles of the edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Inspect {
    /// Draws the edges of the triangles that carry the values, equally wide near and far.
    pub edges: bool,
    /// Leaves out every value, so that only the places without one are coloured, each by its reason.
    /// A place without data, which is otherwise not drawn, is striped blue.
    pub only_gaps: bool,
}

/// Which samples get a mark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkChoice {
    /// Only those without a value.
    pub only_gaps: bool,
    /// Only those within so many millimetres of a place.
    pub near: Option<(V3, f64)>,
    /// How many marks there are at most. Where there are more samples, evenly spread ones get a
    /// mark and [`SampleMarks::left_out`] says how many got none.
    pub most: usize,
}

impl Default for MarkChoice {
    /// All samples, in at most 20 000 marks.
    fn default() -> Self {
        Self {
            only_gaps: false,
            near: None,
            most: 20_000,
        }
    }
}

/// The marks on one surface.
#[derive(Debug, Clone)]
struct Group {
    /// The mesh of the scene they lie on.
    mesh: Option<MeshId>,
    /// Which of the marks.
    marks: Range<usize>,
    name: fn(usize) -> SampleId,
}

/// Marks at the places of samples, each in the colour of its value or with the sign of the reason
/// to have none: vertices, the middles of triangles and cells, and the points of a grid that count
/// on the surface. A sample that two meshes share has a mark on each.
///
/// Making them needs no view and can be done on another thread. A view shows them with
/// [`Scene3dView::set_sample_marks`](crate::Scene3dView::set_sample_marks).
#[derive(Debug, Clone)]
pub struct SampleMarks {
    /// All of them, one group after the other.
    dots: VectorLayer,
    /// The sample of each.
    samples: Vec<u32>,
    groups: Vec<Group>,
    /// The scene and where its instances were: the marks stay in place when one moves.
    made_for: (u64, u64),
    left_out: usize,
    /// Whether they are drawn and picked.
    pub visible: bool,
}

/// The mark under a point of a view.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MarkProbe {
    /// The mesh of the scene it lies on.
    pub mesh: Option<MeshId>,
    /// The field.
    pub field: FieldInfo,
    /// Which sample.
    pub sample: SampleId,
    /// Where it lies in the scene, millimetres.
    pub world: V3,
    /// Its value as the host gave it, or why there is none.
    pub reading: Reading,
}

fn triangle_id(i: usize) -> SampleId {
    SampleId::Triangle(i as u32)
}

fn vertex_id(i: usize) -> SampleId {
    SampleId::Vertex(i as u32)
}

fn cell_id(i: usize) -> SampleId {
    SampleId::Cell(i as u32)
}

/// How the samples of a part are named.
pub(crate) fn naming(samples: &SurfaceSamples) -> fn(usize) -> SampleId {
    match samples {
        SurfaceSamples::Vertices(_) => vertex_id,
        SurfaceSamples::Triangles(_) => triangle_id,
        SurfaceSamples::Cells { .. } => cell_id,
        SurfaceSamples::Grid { .. } => SampleId::Grid,
    }
}

/// Where the samples of a layer lie on its surfaces. Working that out takes most of the time of
/// [`SampleMarks::of_layer`], [`FieldLayer::gaps`] and [`FieldLayer::hotspots`]. Keep it while a field
/// plays: it holds for each frame that has its samples at the same places, as those of
/// [`FieldLayer::turned`] and of new values on the same surfaces have.
///
/// ```
/// use ecad_egui::field::{FieldLayer, LayerPlaces, MarkChoice, SampleMarks};
/// use ecad_egui::scene3d::Scene3dData;
/// use ecad_field::{ColorScale, FieldInfo};
///
/// let scene = Scene3dData::default();
/// let frame = || FieldLayer::new(&scene, FieldInfo::default(), ColorScale::linear(0.0, 1.0).unwrap());
/// let places = LayerPlaces::of(&scene, &frame());
/// for layer in [frame(), frame()] {
///     let marks = places.marks(&scene, &layer, &MarkChoice::default())?;
///     assert_eq!(marks.shown(), 0);
/// }
/// # Ok::<(), ecad_field::FieldError>(())
/// ```
#[derive(Debug, Clone)]
pub struct LayerPlaces {
    surfaces: Vec<Option<Places>>,
}

impl LayerPlaces {
    /// Those on the meshes that `scene` has.
    pub fn of(scene: &Scene3dData, layer: &FieldLayer) -> Self {
        Self::on(scene, &bind(scene, &[layer.switched_on()]))
    }

    fn on(scene: &Scene3dData, bound: &[Bound]) -> Self {
        let of = |b: &Bound| Places::of(b.surface(scene)?, &b.part().samples);
        Self {
            surfaces: bound.iter().map(of).collect(),
        }
    }

    /// The surfaces of a layer, when its samples lie at these places.
    fn bind(&self, scene: &Scene3dData, layer: &FieldLayer) -> Result<Vec<Bound>, FieldError> {
        let bound = bind(scene, &[layer.switched_on()]);
        let fits = |(b, places): (&Bound, &Option<Places>)| {
            let places = places.as_ref().zip(b.surface(scene));
            places.is_none_or(|(p, mesh)| p.fits(mesh, &b.part().samples))
        };
        let same = bound.len() == self.surfaces.len() && bound.iter().zip(&self.surfaces).all(fits);
        same.then_some(bound).ok_or(FieldError::Revision)
    }

    /// Whether they hold for a layer on the meshes that `scene` has.
    pub fn fits(&self, scene: &Scene3dData, layer: &FieldLayer) -> bool {
        self.bind(scene, layer).is_ok()
    }

    /// As [`SampleMarks::of_layer`].
    ///
    /// # Errors
    /// [`FieldError::Revision`] when the samples of the layer lie elsewhere.
    pub fn marks(
        &self,
        scene: &Scene3dData,
        layer: &FieldLayer,
        choice: &MarkChoice,
    ) -> Result<SampleMarks, FieldError> {
        let bound = self.bind(scene, layer)?;
        let (info, scale) = (layer.info(), layer.scale());
        Ok(SampleMarks::new(scene, info, scale, &bound, self, choice))
    }

    /// As [`FieldLayer::gaps`].
    ///
    /// # Errors
    /// As [`Self::marks`].
    pub fn gaps(
        &self,
        scene: &Scene3dData,
        layer: &FieldLayer,
        most: usize,
    ) -> Result<LayerGaps, FieldError> {
        Ok(gaps(scene, &self.bind(scene, layer)?, self, most))
    }

    /// As [`FieldLayer::hotspots`].
    ///
    /// # Errors
    /// As [`Self::marks`] and [`FieldLayer::hotspots`].
    pub fn hotspots(
        &self,
        scene: &Scene3dData,
        layer: &FieldLayer,
        extreme: Extreme,
        count: usize,
        separation: f64,
    ) -> Result<Vec<Probe>, FieldError> {
        let bound = self.bind(scene, layer)?;
        extremes(scene, &bound, self, extreme, count, separation)
    }
}

/// How far one place lies from the next, mostly. `None` for one place alone.
fn apart(places: &[Dot]) -> Option<f64> {
    let pairs = places.windows(2);
    let mut steps: Vec<f64> = pairs.map(|w| length(sub(w[1].at, w[0].at))).collect();
    let middle = steps.len() / 2;
    (!steps.is_empty()).then(|| *steps.select_nth_unstable_by(middle, f64::total_cmp).1)
}

/// The distance to the next mark of a mark that has none: it is as large as marks get.
const ALONE: f64 = 1e6;

impl SampleMarks {
    /// The marks of a layer on the meshes that `scene` has. Give the scene shown
    /// ([`Scene3dView::data`](crate::Scene3dView::data)) for those of the layers shown.
    pub fn of_layer(scene: &Scene3dData, layer: &FieldLayer, choice: &MarkChoice) -> Self {
        let bound = bind(scene, &[layer.switched_on()]);
        let places = LayerPlaces::on(scene, &bound);
        Self::new(scene, layer.info(), layer.scale(), &bound, &places, choice)
    }

    /// The marks of a plane with values: the samples given, or for a slice the places where the
    /// volume was asked ([`FieldPlane::is_resampled`]).
    pub fn of_plane(scene: &Scene3dData, plane: &Arc<FieldPlane>, choice: &MarkChoice) -> Self {
        let bound = bind_planes(scene, std::slice::from_ref(plane));
        let places = LayerPlaces::on(scene, &bound);
        Self::new(scene, plane.info(), plane.scale(), &bound, &places, choice)
    }

    fn new(
        scene: &Scene3dData,
        info: &FieldInfo,
        scale: &ColorScale,
        bound: &[Bound],
        places: &LayerPlaces,
        choice: &MarkChoice,
    ) -> Self {
        let mut all: Vec<(&Bound, &Places, Vec<u32>)> = Vec::new();
        for (b, places) in bound.iter().zip(&places.surfaces) {
            let Some(places) = places else {
                continue;
            };
            let values = b.part().samples.samples();
            let wanted = |i: &u32| {
                let i = *i as usize;
                (!choice.only_gaps || values.get(i).value().is_none())
                    && places.place(i).is_some_and(|p| {
                        let far = |(at, reach): (V3, f64)| length(sub(p, at)) > reach;
                        usable(p) && !choice.near.is_some_and(far)
                    })
            };
            let chosen: Vec<u32> = (0..values.len() as u32).filter(wanted).collect();
            all.push((b, places, chosen));
        }
        let total: usize = all.iter().map(|(_, _, list)| list.len()).sum();
        // One in so many is shown: of a grid every so many rows and columns, to keep its pattern.
        let mut every = total.div_ceil(choice.most.max(1)).max(1);
        let kept = |b: &Bound, k: usize, sample: u32, every: usize| match &b.part().samples {
            SurfaceSamples::Grid { grid, .. } => {
                let (width, step) = (grid.size()[0], every.isqrt().max(1));
                let step = if step * step < every { step + 1 } else { step };
                let (i, j) = (sample as usize % width, sample as usize / width);
                i.is_multiple_of(step) && j.is_multiple_of(step)
            }
            _ => k.is_multiple_of(every),
        };
        let count = |every: usize| -> usize {
            let of = |(b, _, list): &(&Bound, &Places, Vec<u32>)| {
                let list = list.iter().enumerate();
                list.filter(|(k, s)| kept(b, *k, **s, every)).count()
            };
            all.iter().map(of).sum()
        };
        // Every surface keeps its first sample, so with very few marks some surfaces get none.
        let mut shown = count(every);
        while shown > choice.most && every <= total {
            every += every.div_ceil(4);
            shown = count(every);
        }
        let (mut dots, mut numbers, mut groups) = (Vec::new(), Vec::new(), Vec::new());
        for (b, places, list) in &all {
            let samples = &b.part().samples;
            let first = dots.len();
            let list = list.iter().enumerate();
            let list = list.filter(|(k, s)| kept(b, *k, **s, every));
            for (_, sample) in list.take(choice.most - first) {
                let i = *sample as usize;
                let Some(at) = places.place(i) else {
                    continue;
                };
                dots.push(Dot {
                    at,
                    reading: samples.samples().get(i),
                    sample: dots.len(),
                    on: Some(Ground {
                        normal: places.normal(i),
                        apart: ALONE,
                    }),
                });
                numbers.push(*sample);
            }
            let made = dots.get_mut(first..).unwrap_or_default();
            if made.is_empty() {
                continue;
            }
            if let Some(apart) = apart(made) {
                for on in made.iter_mut().filter_map(|d| d.on.as_mut()) {
                    on.apart = apart;
                }
            }
            groups.push(Group {
                mesh: b.mesh.and_then(|i| Some(scene.meshes.get(i)?.id)),
                marks: first..dots.len(),
                name: naming(samples),
            });
        }
        Self {
            left_out: total - dots.len(),
            dots: VectorLayer::dots(scene, info.clone(), dots, scale.clone()),
            samples: numbers,
            groups,
            made_for: (scene.revision(), scene.arrangement()),
            visible: true,
        }
    }

    /// The field they are of. A view shows them only together with a layer or a plane of the same
    /// field and frame.
    pub fn info(&self) -> &FieldInfo {
        self.dots.info()
    }

    /// Whether they were made for this scene with its instances where they are.
    pub(crate) fn is_of(&self, scene: &Scene3dData) -> bool {
        self.made_for == (scene.revision(), scene.arrangement())
    }

    /// How many marks there are.
    pub fn shown(&self) -> usize {
        self.samples.len()
    }

    /// How many samples of those asked for have no mark, because there would be too many.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// `1200 samples`, or `20000 of 150000 samples` when some have no mark.
    pub fn note(&self) -> String {
        let shown = self.shown();
        if self.left_out == 0 {
            format!("{shown} samples")
        } else {
            format!("{shown} of {} samples", shown + self.left_out)
        }
    }

    /// The marks as they are drawn.
    pub(crate) fn dots(&self) -> &VectorLayer {
        &self.dots
    }

    /// Each surface with marks and which of them are on it, in order.
    pub(crate) fn surfaces(&self) -> impl Iterator<Item = (Option<MeshId>, Range<usize>)> {
        self.groups.iter().map(|g| (g.mesh, g.marks.clone()))
    }

    /// The mesh and the sample of a mark.
    pub(crate) fn named(&self, mark: usize) -> Option<(Option<MeshId>, SampleId)> {
        let after = self.groups.partition_point(|g| g.marks.end <= mark);
        let (group, sample) = (self.groups.get(after)?, *self.samples.get(mark)?);
        Some((group.mesh, (group.name)(sample as usize)))
    }
}

/// A region without a value and the surface it is on.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct LayerGap {
    /// The mesh of the scene. `None` for a plane.
    pub mesh: Option<MeshId>,
    /// Its layer, or its name when it is of no layer.
    pub on: String,
    /// The region, whose sample is one of the part of the layer on that mesh.
    pub region: GapRegion,
    /// The sample nearest to the middle.
    pub sample: SampleId,
}

/// The regions without a value of a layer or a plane, the largest first.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct LayerGaps {
    /// Those with the most samples.
    pub regions: Vec<LayerGap>,
    /// How many more there are.
    pub left_out: usize,
}

fn gaps(scene: &Scene3dData, bound: &[Bound], places: &LayerPlaces, most: usize) -> LayerGaps {
    let mut out = LayerGaps::default();
    for (b, places) in bound.iter().zip(&places.surfaces) {
        let samples = &b.part().samples;
        if samples.samples().iter().all(|r| r.value().is_some()) {
            continue;
        }
        let (Some(mesh), Some(places)) = (b.surface(scene), places) else {
            continue;
        };
        let place = |i| places.place(i);
        let found = gap_regions(samples.samples(), place, places.links(), most);
        let on = b.mesh.and_then(|i| scene.meshes.get(i));
        let name = on.map_or_else(
            || mesh.name.to_string(),
            |m| m.layer_id().unwrap_or(&m.name).to_owned(),
        );
        out.left_out += found.left_out;
        out.regions
            .extend(found.regions.into_iter().map(|region| LayerGap {
                mesh: on.map(|m| m.id),
                on: name.clone(),
                sample: naming(samples)(region.sample),
                region,
            }));
    }
    out.regions
        .sort_by_key(|g| std::cmp::Reverse(g.region.samples));
    out.left_out += out.regions.len().saturating_sub(most);
    out.regions.truncate(most);
    out
}

/// The samples that stand out among those that lie on the surfaces.
fn extremes(
    scene: &Scene3dData,
    bound: &[Bound],
    places: &LayerPlaces,
    extreme: Extreme,
    count: usize,
    separation: f64,
) -> Result<Vec<Probe>, FieldError> {
    let parts: Vec<_> = (bound.iter())
        .zip(&places.surfaces)
        .filter_map(|(b, places)| Some((b, places.as_ref()?)))
        .collect();
    let (mut from, mut points, mut readings) = (Vec::new(), Vec::new(), Vec::new());
    // Of a grid on several surfaces each sample counts once. The same samples can also be at several
    // places, in a grid for each.
    let mut taken: HashMap<(u64, [[u64; 3]; 3]), Vec<bool>> = HashMap::new();
    for (k, (b, places)) in parts.iter().enumerate() {
        let samples = b.part().samples.samples();
        let mut seen = match &b.part().samples {
            SurfaceSamples::Grid { grid, .. } => {
                let at = frame(grid).map(|p| p.map(f64::to_bits));
                let seen = taken.entry((samples.version(), at));
                Some(seen.or_insert_with(|| vec![false; samples.len()]))
            }
            _ => None,
        };
        for (i, reading) in samples.iter().enumerate() {
            if reading.value().is_none() || places.on_surface(i).is_none() {
                continue;
            }
            let before = seen.as_mut().and_then(|s| s.get_mut(i));
            if before.is_some_and(|before| std::mem::replace(before, true)) {
                continue;
            }
            if let Some(p) = places.place(i) {
                from.push((k as u32, i as u32));
                points.push(p);
                readings.push(reading);
            }
        }
    }
    let samples = Samples::from_readings(readings);
    let found = hotspots(&points, &samples, extreme, count, separation)?;
    let probe = |spot: ecad_field::Hotspot| {
        let (k, sample) = *from.get(spot.sample)?;
        let (b, places) = parts.get(k as usize)?;
        let (triangle, weights) = places.on_surface(sample as usize)?;
        let mut probe = read(b.surface(scene)?, &[b], triangle, weights)?;
        // The sample itself, not what is read at its place after rounding.
        probe.world = spot.point;
        probe.reading = Reading::Value(spot.value);
        probe.sample = Some(naming(&b.part().samples)(sample as usize));
        probe.interpolated = false;
        if b.plane.is_some() {
            probe.mesh = None;
        }
        Some(probe.within(scene))
    };
    Ok(found.into_iter().filter_map(probe).collect())
}

impl FieldLayer {
    /// Where the samples on the meshes of `scene` have no value: samples without one for the same
    /// reason that lie side by side, at most `most` regions. Of a grid only the samples that count
    /// on a surface are looked at. A surface that reaches out of its grid has no samples there and
    /// is not listed.
    pub fn gaps(&self, scene: &Scene3dData, most: usize) -> LayerGaps {
        let bound = bind(scene, &[self.switched_on()]);
        gaps(scene, &bound, &LayerPlaces::on(scene, &bound), most)
    }

    /// The samples that stand out among those on the meshes of `scene`, as [`hotspots`] picks them:
    /// their exact values, places and names. A sample of a grid counts only where the surface is.
    /// Give the scene shown to leave out what lies on hidden layers, and the result as
    /// [`Pin`](super::Pin)s to [`Scene3dView::hotspots`](crate::Scene3dView::hotspots).
    ///
    /// # Errors
    /// [`FieldError::Range`] when the separation is not a number of at least 0.
    pub fn hotspots(
        &self,
        scene: &Scene3dData,
        extreme: Extreme,
        count: usize,
        separation: f64,
    ) -> Result<Vec<Probe>, FieldError> {
        let bound = bind(scene, &[self.switched_on()]);
        let places = LayerPlaces::on(scene, &bound);
        extremes(scene, &bound, &places, extreme, count, separation)
    }
}

impl FieldPlane {
    /// As [`FieldLayer::gaps`], of the samples drawn.
    pub fn gaps(self: &Arc<Self>, scene: &Scene3dData, most: usize) -> LayerGaps {
        let bound = bind_planes(scene, std::slice::from_ref(self));
        gaps(scene, &bound, &LayerPlaces::on(scene, &bound), most)
    }

    /// As [`FieldLayer::hotspots`], of the samples drawn.
    ///
    /// # Errors
    /// As [`FieldLayer::hotspots`].
    pub fn hotspots(
        self: &Arc<Self>,
        scene: &Scene3dData,
        extreme: Extreme,
        count: usize,
        separation: f64,
    ) -> Result<Vec<Probe>, FieldError> {
        let bound = bind_planes(scene, std::slice::from_ref(self));
        let places = LayerPlaces::on(scene, &bound);
        extremes(scene, &bound, &places, extreme, count, separation)
    }
}

/// Lists regions without a value: the sign of the reason, how many samples and where. Gives the one
/// clicked, by its place in the list, so that a host can look there.
pub fn gap_list(ui: &mut Ui, gaps: &LayerGaps) -> Option<usize> {
    let mut clicked = None;
    if gaps.regions.is_empty() {
        ui.label("Every sample has a value.");
    }
    for (i, gap) in gaps.regions.iter().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 12.0), Sense::hover());
                let sign = match gap.region.why {
                    Validity::Masked => Sign::Masked,
                    Validity::NotFinite => Sign::NotFinite,
                    Validity::Missing | Validity::Valid => Sign::Missing,
                };
                sign.paint(&ui.painter().with_clip_rect(rect), rect);
                let [x, y, z] = gap.region.at;
                let text = format!(
                    "{}, {} samples on {} at {x:.2}, {y:.2}, {z:.2} mm",
                    super::pins::reason(gap.region.why),
                    gap.region.samples,
                    gap.on,
                );
                if ui.link(text).clicked() {
                    clicked = Some(i);
                }
            });
        });
    }
    if gaps.left_out > 0 {
        ui.label(format!("and {} smaller ones", gaps.left_out));
    }
    clicked
}
