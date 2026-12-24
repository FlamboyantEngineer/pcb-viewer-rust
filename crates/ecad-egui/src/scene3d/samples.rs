//! The marks of samples in the 3D view.

use std::sync::Arc;

use ecad_field::V3;
use egui::{Pos2, Rect};

use super::fields::Setting;
use super::{Clip, Filter, PickKey, Scene3dView};
use crate::field::diagnostics::LARGEST;
use crate::field::vectors::pick::{Sight, pick};
use crate::field::vectors::{VectorItem, VectorLayer};
use crate::field::{MarkProbe, SampleMarks};

/// Most millimetres by which marks are drawn nearer to the eye than they are.
const MOST_LIFT: f32 = 0.5;

/// The marks of a view.
#[derive(Default)]
pub(super) struct Marks {
    pub list: Vec<Arc<SampleMarks>>,
    pub last: Option<(PickKey, Setting, Option<MarkProbe>)>,
}

/// The place of some marks in the list of the view, of their group in them, and the marks.
type Dots = (usize, usize, VectorLayer);

/// The marks of one frame: those on meshes that the clip leaves whole, then those it cuts.
pub(super) struct MarkFrame {
    whole: Vec<Dots>,
    cut: Vec<Dots>,
    sights: [Sight; 2],
}

impl MarkFrame {
    fn lists(&self) -> [(&[Dots], &Sight); 2] {
        let [whole, cut] = &self.sights;
        [(&self.whole, whole), (&self.cut, cut)]
    }

    pub fn layers(&self) -> impl Iterator<Item = &VectorLayer> {
        self.whole.iter().chain(&self.cut).map(|(_, _, l)| l)
    }

    /// What to draw and how it is seen.
    pub fn parts(&self) -> impl Iterator<Item = (Vec<&VectorLayer>, &Sight)> {
        let some = self.lists().into_iter().filter(|(l, _)| !l.is_empty());
        some.map(|(list, sight)| (list.iter().map(|(_, _, l)| l).collect(), sight))
    }
}

impl Scene3dView {
    /// Shows marks at the places of samples. They are hidden by what is before them and go with the
    /// mesh they lie on: with its layer, and with a clip that cuts it. Marks of a field or a frame
    /// that no layer and no plane of the view has, also when switched off, are not shown. Buffers of
    /// marks given again stay on the GPU.
    pub fn set_sample_marks(&mut self, marks: Vec<Arc<SampleMarks>>) {
        let now = &self.vectors.marks.list;
        let same =
            marks.len() == now.len() && marks.iter().zip(now).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            self.vectors.marks.list = marks;
            self.vectors.changed();
        }
    }

    /// The marks given.
    pub fn sample_marks(&self) -> &[Arc<SampleMarks>] {
        &self.vectors.marks.list
    }

    /// The mark at a screen position of the last frame, also without the pointer there.
    pub fn mark_at(&mut self, at: Pos2) -> Option<MarkProbe> {
        let (rect, _) = self.last;
        let shown = self.filter();
        rect.contains(at).then(|| self.mark(rect, &shown, at))?
    }

    /// Whether marks belong to a field that the view has now.
    fn is_of_a_field(&self, marks: &SampleMarks) -> bool {
        let planes = self.field_planes().iter().map(|p| p.info());
        let mut fields = self.fields().iter().map(|l| l.info()).chain(planes);
        marks.revision() == self.data.revision() && fields.any(|f| f == marks.info())
    }

    pub(super) fn mark_frame(&self, sight: &Sight, shown: &Filter) -> MarkFrame {
        // A disc stands upright on the screen. Seen at a low angle half of it would be below its
        // surface when it was not lifted by its own size.
        let pixel = sight.pixel(sight.rect.height());
        let depth = match self.camera.projection {
            super::Projection::Perspective => self.camera.distance,
            super::Projection::Parallel => 1.0,
        };
        let point = pixel * depth;
        let lift = (point * LARGEST).clamp(sight.lift, MOST_LIFT.max(sight.lift));
        let clip = self.clip.as_ref();
        let with = |clip| Sight {
            lift,
            clip: Clip::kept(clip),
            ..*sight
        };
        let mut frame = MarkFrame {
            whole: Vec::new(),
            cut: Vec::new(),
            sights: [with(None), with(clip)],
        };
        for (i, marks) in self.vectors.marks.list.iter().enumerate() {
            if self.shows_materials() || !marks.visible || !self.is_of_a_field(marks) {
                continue;
            }
            for (k, mesh) in marks.meshes().enumerate() {
                let is_cut = match mesh {
                    Some(id) => {
                        if !self.data.mesh(id).is_some_and(|m| shown.has(m)) {
                            continue;
                        }
                        clip.is_some_and(|c| c.cuts(id))
                    }
                    None => clip.is_some_and(Clip::cuts_everything) && !self.is_whole_plane(marks),
                };
                let list = if is_cut {
                    &mut frame.cut
                } else {
                    &mut frame.whole
                };
                list.extend(marks.dots(k, point).map(|dots| (i, k, dots)));
            }
        }
        frame
    }

    /// Whether marks are those of a plane with values that a clip leaves whole.
    fn is_whole_plane(&self, marks: &SampleMarks) -> bool {
        let mut planes = self.field_planes().iter();
        planes.any(|p| p.info() == marks.info() && !p.is_clipped())
    }

    pub(super) fn mark(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<MarkProbe> {
        if self.shows_materials() || self.vectors.marks.list.is_empty() {
            return None;
        }
        let key = PickKey {
            at,
            rect,
            camera: self.camera,
            filter: shown.clone(),
            generation: self.data.generation,
            cut: self.cuts.serial,
        };
        let setting = self.setting();
        if let Some((last, with, probe)) = &self.vectors.marks.last
            && (last, with) == (&key, &setting)
        {
            return probe.clone();
        }
        let marks = self.vector_frame(rect, shown).marks;
        let fields = self.field_frame(1.0);
        let mut best: Option<(f64, MarkProbe)> = None;
        for (list, sight) in marks.lists() {
            let lift = f64::from(sight.lift);
            let seen = |p: V3, front: f64| self.sees(&fields, shown, p, lift + front);
            let layers = list.iter().enumerate().map(|(k, (_, _, l))| (k, l));
            let Some((found, depth)) = pick(sight, layers, at, seen) else {
                continue;
            };
            let (Some((i, group, _)), VectorItem::Arrow { sample }) =
                (list.get(found.layer), found.item)
            else {
                continue;
            };
            let of = &self.vectors.marks.list[*i];
            if best.as_ref().is_none_or(|(far, _)| depth < *far) {
                let probe = MarkProbe {
                    mesh: of.meshes().nth(*group).flatten(),
                    field: found.field,
                    sample: of.name(*group, sample),
                    world: found.world,
                    reading: found.magnitude,
                };
                best = Some((depth, probe));
            }
        }
        let probe = best.map(|(_, probe)| probe);
        self.vectors.marks.last = Some((key, setting, probe.clone()));
        probe
    }
}
