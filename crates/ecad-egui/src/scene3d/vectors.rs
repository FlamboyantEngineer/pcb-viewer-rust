//! Arrows and lines in the 3D view: which are drawn, and which one is under the pointer.

use std::sync::Arc;

use ecad_field::{SnapshotKey, V3};
use egui::{Pos2, Rect};

use super::fields::Setting;
use super::samples::{MarkFrame, Marks};
use super::{Clip, Filter, PickKey, Projection, Scene3dData, Scene3dView};
use crate::field::vectors::pick::{Sight, pick};
use crate::field::vectors::{self, VectorLayer, VectorProbe};

/// Millimetres by which arrows and lines are drawn nearer to the eye than they are, so that those
/// on copper are seen through its coating. Far less than a layer of laminate is thick.
const LIFT: f32 = 0.05;

/// The layers of a view.
#[derive(Default)]
pub(super) struct Vectors {
    layers: Arc<Vec<vectors::Shown>>,
    last: Option<(PickKey, Setting, Option<VectorProbe>)>,
    pub marks: Marks,
}

impl Vectors {
    pub fn changed(&mut self) {
        self.last = None;
        self.marks.last = None;
    }

    /// Whether the host gave any, drawn or not.
    pub fn any(&self) -> bool {
        !self.layers.is_empty() || !self.marks.list.is_empty()
    }
}

/// The arrows and lines of one frame, for the paint callback.
pub(super) struct VectorFrame {
    layers: Arc<Vec<vectors::Shown>>,
    /// The places of those that are shown.
    drawn: Vec<usize>,
    pub sight: Sight,
    pub marks: MarkFrame,
}

impl VectorFrame {
    fn drawn(&self) -> impl Iterator<Item = (usize, &vectors::Shown)> {
        self.drawn.iter().map(|i| (*i, &self.layers[*i]))
    }

    pub fn all(&self) -> Vec<&VectorLayer> {
        let own = self.drawn().map(|(_, l)| &*l.0);
        own.chain(self.marks.layers()).collect()
    }

    /// Those over everything, or those that are hidden by what is before them.
    pub fn layers(&self, on_top: bool) -> Vec<&VectorLayer> {
        let all = self.drawn().map(|(_, l)| &*l.0);
        all.filter(|l| l.on_top == on_top).collect()
    }
}

/// Whether a layer is part of the picture.
fn shows((layer, now): &vectors::Shown, data: &Scene3dData, shown: &Filter) -> bool {
    let on = layer.meshes();
    layer.visible
        && layer.is_current(now, data.revision())
        && (on.is_empty()
            || on
                .iter()
                .any(|id| data.mesh(*id).is_some_and(|m| shown.has(m))))
}

impl Scene3dView {
    /// Shows arrows and lines, the last on top of those at the same place. Each comes with the
    /// snapshot that its field shows now: a layer made of another field, frame or phase is neither
    /// drawn nor probed ([`Self::outdated_vectors`]), and neither is one for a scene of another
    /// revision. [`Self::surroundings`] holds for them as for fields. A [`Self::clip`] of all bodies cuts
    /// them too; one of chosen meshes leaves them whole.
    pub fn set_vectors(&mut self, layers: Vec<(Arc<VectorLayer>, SnapshotKey)>) {
        if !vectors::same(&self.vectors.layers, &layers) {
            self.vectors.layers = Arc::new(layers);
            self.vectors.changed();
        }
    }

    /// The arrows and lines given.
    pub fn vectors(&self) -> &[(Arc<VectorLayer>, SnapshotKey)] {
        &self.vectors.layers
    }

    /// The layers left out because they belong to another snapshot or scene than what is shown. Their
    /// places are those in [`Self::vectors`].
    pub fn outdated_vectors(&self) -> impl Iterator<Item = usize> {
        let revision = self.data.revision();
        let all = self.vectors.layers.iter().enumerate();
        all.filter(move |(_, (l, now))| !l.is_current(now, revision))
            .map(|(i, _)| i)
    }

    /// Whether arrows and lines cannot be drawn on this machine: they need OpenGL 3.3 or WebGL 2.
    /// They can still be probed. Known after the first frame with one.
    pub fn vectors_unavailable(&self) -> bool {
        self.gpu.lock().is_ok_and(|g| g.vectors.failed)
    }

    /// The arrow or line at a screen position of the last frame, also without the pointer there.
    pub fn vector_at(&mut self, at: Pos2) -> Option<VectorProbe> {
        let (rect, _) = self.last;
        let shown = self.filter();
        rect.contains(at).then(|| self.vector(rect, &shown, at))?
    }

    pub(super) fn vector_frame(&self, rect: Rect, shown: &Filter) -> VectorFrame {
        let (_, forward, _, _) = self.camera.basis();
        let eye = match self.camera.projection {
            Projection::Perspective => (self.camera.viewpoint(), 1.0),
            Projection::Parallel => (forward.map(|v| -v), 0.0),
        };
        // They wait with the fields while the scene is coloured by material.
        let waits = self.shows_materials();
        let layers = Arc::clone(&self.vectors.layers);
        let all = layers.iter().enumerate();
        let sight = Sight {
            vp: self.view_proj(rect.width() / rect.height()),
            rect,
            eye: [eye.0[0], eye.0[1], eye.0[2], eye.1],
            lift: LIFT,
            clip: Clip::kept(self.clip.as_ref().filter(|c| c.cuts_everything())),
        };
        VectorFrame {
            marks: self.mark_frame(&sight, shown),
            drawn: all
                .filter(|(_, l)| !waits && shows(l, &self.data, shown))
                .map(|(i, _)| i)
                .collect(),
            layers,
            sight,
        }
    }

    pub(super) fn vector(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<VectorProbe> {
        if self.shows_materials() || !self.vectors.any() {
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
        if let Some((last, with, probe)) = &self.vectors.last
            && (last, with) == (&key, &setting)
        {
            return probe.clone();
        }
        let vectors = self.vector_frame(rect, shown);
        let fields = self.field_frame(1.0);
        let seen = |p: V3, front: f64| self.sees(&fields, shown, p, f64::from(LIFT) + front);
        let drawn = vectors.drawn().map(|(i, l)| (i, &*l.0));
        let probe = pick(&vectors.sight, drawn, at, seen);
        self.vectors.last = Some((key, setting, probe.as_ref().map(|p| p.0.clone())));
        probe.map(|p| p.0)
    }
}
