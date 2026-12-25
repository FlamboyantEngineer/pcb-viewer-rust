//! Looking at the data of a field itself: where its samples lie, where it has none and which stand
//! out.

use std::collections::HashMap;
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
use super::places::Places;
use super::vectors::{Dot, VectorLayer};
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

/// Half the width of a mark in points, at least and at most.
const SMALLEST: f32 = 0.8;
pub(crate) const LARGEST: f32 = 3.0;

/// The marks on one mesh.
#[derive(Debug, Clone)]
struct Group {
    /// The mesh of the scene they lie on.
    mesh: Option<MeshId>,
    dots: VectorLayer,
    /// About how far one lies from the next, millimetres.
    apart: f64,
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
    info: FieldInfo,
    revision: u64,
    /// Where the instances of that scene were: the marks stay in place when one moves.
    arrangement: u64,
    groups: Vec<Group>,
    shown: usize,
    left_out: usize,
    /// Whether they are drawn and picked.
    pub visible: bool,
}

/// The mark under a point of a view.
#[derive(Debug, Clone, PartialEq)]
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

impl SampleMarks {
    /// The marks of a layer on the meshes that `scene` has. Give the scene shown
    /// ([`Scene3dView::data`](crate::Scene3dView::data)) for those of the layers shown.
    pub fn of_layer(scene: &Scene3dData, layer: &FieldLayer, choice: &MarkChoice) -> Self {
        let bound = bind(scene, &[layer.switched_on()]);
        Self::new(scene, layer.info(), layer.scale(), &bound, choice)
    }

    /// The marks of a plane with values: the samples given, or for a slice the places where the
    /// volume was asked ([`FieldPlane::is_resampled`]).
    pub fn of_plane(scene: &Scene3dData, plane: &Arc<FieldPlane>, choice: &MarkChoice) -> Self {
        let bound = bind_planes(scene, std::slice::from_ref(plane));
        Self::new(scene, plane.info(), plane.scale(), &bound, choice)
    }

    fn new(
        scene: &Scene3dData,
        info: &FieldInfo,
        scale: &ColorScale,
        bound: &[Bound],
        choice: &MarkChoice,
    ) -> Self {
        let mut all: Vec<(&Bound, Places<'_>, Vec<u32>)> = Vec::new();
        for b in bound {
            let samples = &b.part().samples;
            let Some(places) = b.surface(scene).and_then(|m| Places::of(m, samples)) else {
                continue;
            };
            let values = samples.samples();
            let wanted = |i: &u32| {
                let i = *i as usize;
                (!choice.only_gaps || values.get(i).value().is_none())
                    && places.place(i).is_some_and(|p| {
                        let far = |(at, reach): (V3, f64)| length(sub(p, at)) > reach;
                        !choice.near.is_some_and(far)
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
            let of = |(b, _, list): &(&Bound, Places<'_>, Vec<u32>)| {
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
        let mut left = choice.most;
        let mut groups = Vec::new();
        for (b, places, list) in &all {
            let samples = &b.part().samples;
            let list = list.iter().enumerate();
            let dots: Vec<Dot> = (list.filter(|(k, s)| kept(b, *k, **s, every)))
                .filter_map(|(_, sample)| {
                    let sample = *sample as usize;
                    Some(Dot {
                        at: places.place(sample)?,
                        reading: samples.samples().get(sample),
                        sample,
                    })
                })
                .take(left)
                .collect();
            if dots.is_empty() {
                continue;
            }
            left -= dots.len();
            let mut steps: Vec<f64> = dots
                .windows(2)
                .map(|w| length(sub(w[1].at, w[0].at)))
                .collect();
            let middle = steps.len() / 2;
            let apart = if steps.is_empty() {
                f64::INFINITY
            } else {
                *steps.select_nth_unstable_by(middle, f64::total_cmp).1
            };
            let mesh = b.mesh.and_then(|i| Some(scene.meshes.get(i)?.id));
            let dots = VectorLayer::dots(scene, info.clone(), dots, scale.clone());
            groups.push(Group {
                mesh,
                dots: dots.on_meshes(mesh.into_iter().collect::<Vec<_>>()),
                apart,
                name: naming(samples),
            });
        }
        let shown = choice.most - left;
        Self {
            info: info.clone(),
            revision: scene.revision(),
            arrangement: scene.arrangement(),
            groups,
            shown,
            left_out: total - shown,
            visible: true,
        }
    }

    /// The same marks in other colours. Nothing is uploaded again.
    #[must_use]
    pub fn with_scale(mut self, scale: &ColorScale) -> Self {
        for group in &mut self.groups {
            let paint = super::vectors::VectorPaint::Magnitude(scale.clone());
            group.dots = group.dots.clone().with_paint(paint);
        }
        self
    }

    /// The field they are of. A view shows them only together with a layer or a plane of the same
    /// field and frame.
    pub fn info(&self) -> &FieldInfo {
        &self.info
    }

    /// The scene they were made for.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Whether they were made for this scene with its instances where they are.
    pub(crate) fn is_of(&self, scene: &Scene3dData) -> bool {
        (self.revision, self.arrangement) == (scene.revision(), scene.arrangement())
    }

    /// How many marks there are.
    pub fn shown(&self) -> usize {
        self.shown
    }

    /// How many samples of those asked for have no mark, because there would be too many.
    pub fn left_out(&self) -> usize {
        self.left_out
    }

    /// `1200 samples`, or `20000 of 150000 samples` when some have no mark.
    pub fn note(&self) -> String {
        if self.left_out == 0 {
            format!("{} samples", self.shown)
        } else {
            format!("{} of {} samples", self.shown, self.shown + self.left_out)
        }
    }

    /// The meshes with their marks.
    pub(crate) fn meshes(&self) -> impl Iterator<Item = Option<MeshId>> {
        self.groups.iter().map(|g| g.mesh)
    }

    /// The marks of a mesh, small enough to stay apart where a point of the screen is as wide as
    /// this in millimetres.
    pub(crate) fn dots(&self, group: usize, point: f32) -> Option<VectorLayer> {
        let group = self.groups.get(group)?;
        let mut dots = group.dots.clone();
        dots.dot = (group.apart as f32 * 0.38 / point).clamp(SMALLEST, LARGEST);
        Some(dots)
    }

    pub(crate) fn name(&self, group: usize, sample: usize) -> SampleId {
        self.groups
            .get(group)
            .map_or(SampleId::Vertex(sample as u32), |g| (g.name)(sample))
    }
}

/// A region without a value and the surface it is on.
#[derive(Debug, Clone, PartialEq)]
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
pub struct LayerGaps {
    /// Those with the most samples.
    pub regions: Vec<LayerGap>,
    /// How many more there are.
    pub left_out: usize,
}

fn gaps(scene: &Scene3dData, bound: &[Bound], most: usize) -> LayerGaps {
    let mut out = LayerGaps::default();
    for b in bound {
        let samples = &b.part().samples;
        if samples.samples().iter().all(|r| r.value().is_some()) {
            continue;
        }
        let Some(mesh) = b.surface(scene) else {
            continue;
        };
        let Some(places) = Places::of(mesh, samples) else {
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
    extreme: Extreme,
    count: usize,
    separation: f64,
) -> Result<Vec<Probe>, FieldError> {
    let parts: Vec<_> = (bound.iter())
        .filter_map(|b| Some((b, Places::of(b.surface(scene)?, &b.part().samples)?)))
        .collect();
    let (mut from, mut points, mut readings) = (Vec::new(), Vec::new(), Vec::new());
    // Of a grid on several surfaces each sample counts once.
    let mut taken: HashMap<u64, Vec<bool>> = HashMap::new();
    for (k, (b, places)) in parts.iter().enumerate() {
        let samples = b.part().samples.samples();
        let mut seen = matches!(b.part().samples, SurfaceSamples::Grid { .. }).then(|| {
            let seen = taken.entry(samples.version());
            seen.or_insert_with(|| vec![false; samples.len()])
        });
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
        gaps(scene, &bind(scene, &[self.switched_on()]), most)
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
        extremes(scene, &bound, extreme, count, separation)
    }
}

impl FieldPlane {
    /// As [`FieldLayer::gaps`], of the samples drawn.
    pub fn gaps(self: &Arc<Self>, scene: &Scene3dData, most: usize) -> LayerGaps {
        gaps(scene, &bind_planes(scene, std::slice::from_ref(self)), most)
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
        extremes(scene, &bound, extreme, count, separation)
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
