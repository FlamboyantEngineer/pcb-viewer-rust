//! Arrows and lines in the 2D view, seen straight from above or below as in the 3D view.

use std::sync::{Arc, Mutex};

use ecad_field::SnapshotKey;
use egui::{Pos2, Rect};

use super::DrawingView;
use super::field::{drawing_layer, view_proj};
use crate::camera::Camera2d;
use crate::field::vectors::gpu::VectorGpu;
use crate::field::vectors::pick::{Sight, pick};
use crate::field::vectors::{self, Drawn, VectorLayer, VectorProbe};
use crate::scene3d::{Remembered, Scene3dData};

/// The arrows and lines of a 2D view.
pub(super) struct CanvasVectors {
    scene: Arc<Scene3dData>,
    layers: Arc<Vec<vectors::Shown>>,
    /// How far from the faces of the board something is still shown.
    reach: f32,
    gpu: Arc<Mutex<VectorGpu>>,
    /// The last answer of [`DrawingView::vector_at`].
    last: Remembered<Asked, Option<VectorProbe>>,
}

/// What the answer depends on beside the layers given: the place, the camera, where the view is and
/// which layers are shown.
type Asked = (Pos2, Camera2d, Rect, Vec<usize>);

impl DrawingView {
    /// Shows arrows and lines over the fields, the last on top, under the selection and the
    /// overlays. `scene` is the board's scene, as the 3D view has it. A layer that belongs to
    /// meshes follows this view's switches of their layers. Only what is in the board or less than
    /// `reach` millimetres from its faces is shown: a line that leaves the board ends there.
    ///
    /// Each layer comes with the snapshot its field shows now, as in
    /// [`Scene3dView::set_vectors`](crate::Scene3dView::set_vectors). Needs egui's `glow` renderer.
    /// An empty list shows none, and keeps what is on the GPU for as long as the host holds the layers.
    pub fn set_vectors(
        &mut self,
        scene: &Arc<Scene3dData>,
        layers: Vec<(Arc<VectorLayer>, SnapshotKey)>,
        reach: f32,
    ) {
        if self.vectors.is_none() && layers.is_empty() {
            return;
        }
        let old = self.vectors.take();
        let same = old.as_ref().filter(|v| vectors::same(&v.layers, &layers));
        self.vectors = Some(CanvasVectors {
            scene: Arc::clone(scene),
            layers: same.map_or_else(|| Arc::new(layers), |v| Arc::clone(&v.layers)),
            reach,
            gpu: old.map(|v| v.gpu).unwrap_or_default(),
            last: Remembered::default(),
        });
    }

    /// Whether arrows and lines cannot be drawn on this machine. Known after the first frame with
    /// one.
    pub fn vectors_unavailable(&self) -> bool {
        let gpu = self.vectors.as_ref().and_then(|v| v.gpu.lock().ok());
        gpu.is_some_and(|g| g.is_unavailable())
    }

    fn vector_sight(&self, v: &CanvasVectors, rect: Rect) -> Sight {
        let side = if self.camera.mirrored { -1.0 } else { 1.0 };
        let half = v.scene.thickness / 2.0 + v.reach.max(0.0);
        Sight {
            vp: view_proj(&self.camera, rect, v.scene.origin),
            rect,
            eye: [0.0, 0.0, side, 0.0],
            // Nothing hides anything here.
            lift: 0.0,
            clip: [[0.0, 0.0, 1.0, half], [0.0, 0.0, -1.0, half]],
            flat: true,
        }
    }

    fn shown_vectors(&self, v: &CanvasVectors) -> Vec<usize> {
        let on_shown_layer = |id: &crate::MeshId| {
            let mesh = v.scene.mesh(*id);
            mesh.is_some_and(|m| drawing_layer(m).is_none_or(|k| self.is_visible(&k)))
        };
        let shows = |(layer, now): &vectors::Shown| {
            layer.visible
                && layer.is_current(now, &v.scene)
                && (layer.meshes().is_empty() || layer.meshes().iter().any(on_shown_layer))
        };
        let all = v.layers.iter().enumerate();
        all.filter(|(_, l)| shows(l)).map(|(i, _)| i).collect()
    }

    /// The arrow or line at a screen position of the last frame, also without the pointer there. The
    /// board hides none.
    pub fn vector_at(&mut self, at: Pos2) -> Option<VectorProbe> {
        let v = self.vectors.as_ref()?;
        let shown = self.shown_vectors(v);
        let key = (at, self.camera, self.last_rect, shown);
        if let Some(known) = v.last.get(&key) {
            return known;
        }
        let sight = self.vector_sight(v, self.last_rect);
        let layers = key.3.iter().map(|i| (*i, Drawn::from(&*v.layers[*i].0)));
        let probe = pick(&sight, layers, at, |_, _| true).map(|p| p.0);
        let v = self.vectors.as_mut()?;
        v.last.put(key, probe)
    }

    pub(super) fn paint_vectors(&self, painter: &egui::Painter, rect: Rect) {
        let Some(v) = &self.vectors else {
            return;
        };
        let shown = self.shown_vectors(v);
        let sight = self.vector_sight(v, rect);
        let (layers, gpu) = (Arc::clone(&v.layers), Arc::clone(&v.gpu));
        let ctx = painter.ctx().clone();
        let density = ctx.pixels_per_point();
        let paint = egui_glow::CallbackFn::new(move |_, painter| {
            let Ok(mut gpu) = gpu.lock() else {
                return;
            };
            crate::scene3d::free_orphans(painter.gl());
            let drawn: Vec<&VectorLayer> = shown.iter().map(|i| &*layers[*i].0).collect();
            let before = gpu.is_unavailable();
            gpu.begin(painter.gl(), &drawn);
            let drawn: Vec<Drawn<'_>> = drawn.into_iter().map(Drawn::from).collect();
            gpu.paint(painter.gl(), &drawn, &sight, density);
            if gpu.is_unavailable() != before {
                ctx.request_repaint();
            }
        });
        painter.add(egui::PaintCallback {
            rect,
            callback: Arc::new(paint),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::vectors::VectorPaint;
    use crate::field::vectors::pick::ASKED;
    use ecad_draw::board::{BoardOptions, board_drawing};
    use ecad_field::arrows::{ArrowLength, ArrowStyle, at_points};
    use ecad_field::{Basis, FieldInfo, Samples};

    #[test]
    fn a_pointer_at_rest_is_not_looked_up_again() {
        let drawing = board_drawing(&ecad_model::Board::default(), &BoardOptions::default());
        let mut view = DrawingView::new(Arc::new(drawing));
        let scene = Arc::new(Scene3dData::default());
        let style = ArrowStyle::new(ArrowLength::Direction, 2.0, 0.0);
        let vectors = Samples::new(vec![[1.0_f32, 0.0, 0.0]]);
        let made = at_points(&[[0.0; 3]], &vectors, &Basis::World, &style, None).unwrap();
        let now = SnapshotKey::default();
        let paint = VectorPaint::Flat([0; 3]);
        let layer = VectorLayer::arrows(&scene, FieldInfo::default(), now, made, paint);
        view.set_vectors(&scene, vec![(Arc::new(layer), now)], 1.0);
        view.last_rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let [x, y, _] = scene.to_board([0.5, 0.0, 0.0]);
        let at = view.camera.to_screen(view.last_rect, [x, y]);
        ASKED.set(0);
        let probe = view.vector_at(at);
        assert!(probe.is_some());
        let asked = ASKED.get();
        assert!(asked > 0);
        assert_eq!(view.vector_at(at), probe);
        assert_eq!(ASKED.get(), asked);
    }
}
