//! The marks of samples in the 3D view.

use std::cell::LazyCell;
use std::ops::Range;
use std::sync::Arc;

use ecad_field::V3;
use egui::{Pos2, Rect};

use super::{Clip, Filter, PickKey, Remembered, Scene3dView};
use crate::field::vectors::pick::{Sight, pick};
use crate::field::vectors::{Drawn, VectorItem, VectorLayer};
use crate::field::{MarkProbe, SampleMarks, same_layers};

/// The marks of a view.
#[derive(Default)]
pub(super) struct Marks {
    pub list: Vec<Arc<SampleMarks>>,
    pub last: Remembered<PickKey, Option<MarkProbe>>,
}

/// Some marks by their place in the list of the view, and which of them.
type Chosen = (usize, Vec<Range<usize>>);

/// The marks of one frame: those on meshes that the clip leaves whole, then those it cuts.
pub(super) struct MarkFrame {
    list: Vec<Arc<SampleMarks>>,
    whole: Vec<Chosen>,
    cut: Vec<Chosen>,
    sights: [Sight; 2],
}

impl MarkFrame {
    /// What to draw and how it is seen, with the places in the list of the view.
    fn seen(&self) -> impl Iterator<Item = (Vec<(usize, Drawn<'_>)>, &Sight)> {
        let [whole, cut] = &self.sights;
        [(&self.whole, whole), (&self.cut, cut)]
            .into_iter()
            .filter(|(some, _)| !some.is_empty())
            .map(|(some, sight)| {
                let drawn = some.iter().filter_map(|(i, only)| {
                    let layer = self.list.get(*i)?.dots();
                    let only = Some(only.as_slice());
                    Some((*i, Drawn { layer, only }))
                });
                (drawn.collect(), sight)
            })
    }

    pub fn layers(&self) -> impl Iterator<Item = &VectorLayer> {
        let all = self.whole.iter().chain(&self.cut);
        all.filter_map(|(i, _)| self.list.get(*i).map(|m| m.dots()))
    }

    /// What to draw and how it is seen.
    pub fn parts(&self) -> impl Iterator<Item = (Vec<Drawn<'_>>, &Sight)> {
        self.seen()
            .map(|(drawn, sight)| (drawn.into_iter().map(|(_, d)| d).collect(), sight))
    }
}

/// Adds marks to those before them, as one range where nothing is between.
fn put(ranges: &mut Vec<Range<usize>>, next: Range<usize>) {
    match ranges.last_mut() {
        Some(last) if last.end == next.start => last.end = next.end,
        _ => ranges.push(next),
    }
}

impl Scene3dView {
    /// Shows marks at the places of samples. They are hidden by what is before them and go with the
    /// mesh they lie on: with its layer, and with a clip that cuts it. Marks of a field or a frame
    /// that no layer and no plane of the view has, also when switched off, are not shown. Buffers of
    /// marks given again stay on the GPU.
    pub fn set_sample_marks(&mut self, marks: Vec<Arc<SampleMarks>>) {
        if !same_layers(&marks, &self.values.vectors.marks.list) {
            self.values.vectors.marks.list = marks;
            self.values.vectors.changed();
        }
    }

    /// The marks given.
    pub fn sample_marks(&self) -> &[Arc<SampleMarks>] {
        &self.values.vectors.marks.list
    }

    /// The mark at a screen position of the last frame, also without the pointer there.
    pub fn mark_at(&mut self, at: Pos2) -> Option<MarkProbe> {
        let (rect, _) = self.picture.last;
        let shown = self.filter();
        rect.contains(at).then(|| self.mark(rect, &shown, at))?
    }

    /// Whether marks belong to a field that the view has now.
    fn is_of_a_field(&self, marks: &SampleMarks) -> bool {
        let planes = self.field_planes().iter().map(|p| p.info());
        let mut fields = self.fields().iter().map(|l| l.info()).chain(planes);
        marks.is_of(&self.data) && fields.any(|f| f == marks.info())
    }

    pub(super) fn mark_frame(&self, sight: &Sight, shown: &Filter) -> MarkFrame {
        let clip = self.clip.as_ref();
        let with = |clip| Sight {
            clip: Clip::kept(clip),
            ..*sight
        };
        let mut frame = MarkFrame {
            list: self.values.vectors.marks.list.clone(),
            whole: Vec::new(),
            cut: Vec::new(),
            sights: [with(None), with(clip)],
        };
        for (i, marks) in self.values.vectors.marks.list.iter().enumerate() {
            if self.shows_materials() || !marks.visible || !self.is_of_a_field(marks) {
                continue;
            }
            let (mut whole, mut cut) = (Vec::new(), Vec::new());
            for (mesh, range) in marks.surfaces() {
                let is_cut = match mesh {
                    Some(id) => {
                        if !self.data.mesh(id).is_some_and(|m| shown.has(m)) {
                            continue;
                        }
                        clip.is_some_and(|c| c.cuts(id))
                    }
                    None => clip.is_some_and(Clip::cuts_everything) && !self.is_whole_plane(marks),
                };
                put(if is_cut { &mut cut } else { &mut whole }, range);
            }
            for (list, some) in [(&mut frame.whole, whole), (&mut frame.cut, cut)] {
                if !some.is_empty() {
                    list.push((i, some));
                }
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
        if self.shows_materials() || self.values.vectors.marks.list.is_empty() {
            return None;
        }
        let key = self.pick_key(rect, shown, at);
        if let Some(probe) = self.values.vectors.marks.last.get(&key) {
            return probe;
        }
        let marks = self.vector_frame(rect, shown).marks;
        let (fields, data) = (self.field_frame(1.0), Arc::clone(&self.data));
        let surfaces = LazyCell::new(|| fields.candidates(&data, shown));
        let mut best: Option<(f64, MarkProbe)> = None;
        for (drawn, sight) in marks.seen() {
            let lift = f64::from(sight.lift);
            let seen = |p: V3, front: f64| self.sees(&surfaces, p, lift + front);
            let Some((found, depth)) = pick(sight, drawn, at, seen) else {
                continue;
            };
            let VectorItem::Arrow { sample: mark } = found.item else {
                continue;
            };
            let of = marks.list.get(found.layer);
            let Some((mesh, sample)) = of.and_then(|m| m.named(mark)) else {
                continue;
            };
            if best.as_ref().is_none_or(|(far, _)| depth < *far) {
                let probe = MarkProbe {
                    mesh,
                    field: found.field,
                    sample,
                    world: found.world,
                    reading: found.magnitude,
                };
                best = Some((depth, probe));
            }
        }
        let probe = best.map(|(_, probe)| probe);
        self.values.vectors.marks.last.put(key, probe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{FieldLayer, MarkChoice};
    use crate::scene3d::{CpuMesh, MeshId, Scene3dData};
    use ecad_field::{ColorScale, FieldInfo, Samples, Transform};

    #[test]
    fn marks_on_many_bodies_are_drawn_at_once() {
        let mut data = Scene3dData::default();
        let corners = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        for index in 0..300_u32 {
            let id = MeshId {
                index,
                ..MeshId::default()
            };
            let mut place = Transform::IDENTITY.matrix().map(|v| v as f32);
            place[12] = index as f32;
            data.meshes
                .push(CpuMesh::plain(id, "body", &corners, &[0, 1, 2], place));
        }
        let data = Arc::new(data);
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        let mut layer = FieldLayer::new(&data, FieldInfo::default(), scale);
        for mesh in &data.meshes {
            let values = Samples::new(vec![0.5; 3]);
            layer.on_vertices(&data, mesh.id, values).unwrap();
        }
        let marks = SampleMarks::of_layer(&data, &layer, &MarkChoice::default());
        assert_eq!(
            marks.named(601),
            Some((Some(data.meshes[200].id), crate::field::SampleId::Vertex(1)))
        );
        let mut view = Scene3dView::new(Arc::clone(&data));
        view.set_fields(vec![Arc::new(layer)]);
        view.set_sample_marks(vec![Arc::new(marks)]);
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0));
        let ranges = |view: &Scene3dView, shown: &Filter| {
            let frame = view.vector_frame(rect, shown).marks;
            let of = |(drawn, _): (Vec<Drawn<'_>>, _)| {
                drawn
                    .iter()
                    .map(|d| d.only.unwrap().to_vec())
                    .collect::<Vec<_>>()
            };
            frame.parts().map(of).collect::<Vec<_>>()
        };
        let all = view.filter();
        let one = 0..900;
        assert_eq!(ranges(&view, &all), [[[one]]]);
        let plane = ecad_field::Plane::across([0.0; 3], [1.0, 0.0, 0.0]).unwrap();
        view.clip = Some(Clip::new(plane).only([data.meshes[100].id]));
        assert_eq!(
            ranges(&view, &all),
            [vec![vec![0..300, 303..900]], vec![vec![300..303]]]
        );
    }
}
