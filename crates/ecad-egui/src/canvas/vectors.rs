//! Arrows and lines in the 2D view, seen straight from above or below as in the 3D view.

use std::sync::{Arc, Mutex};

use ecad_field::SnapshotKey;
use egui::{Pos2, Rect};

use super::DrawingView;
use super::field::{drawing_layer, view_proj};
use crate::field::vectors::gpu::VectorGpu;
use crate::field::vectors::pick::{Sight, pick};
use crate::field::vectors::{self, VectorLayer, VectorProbe};
use crate::scene3d::Scene3dData;

/// The arrows and lines of a 2D view.
pub(super) struct CanvasVectors {
    scene: Arc<Scene3dData>,
    layers: Arc<Vec<vectors::Shown>>,
    /// How far from the faces of the board something is still shown.
    reach: f32,
    gpu: Arc<Mutex<VectorGpu>>,
}

impl DrawingView {
    /// Shows arrows and lines over the fields, the last on top, under the selection and the
    /// overlays. `scene` is the board's scene, as the 3D view has it. A layer that belongs to
    /// meshes follows this view's switches of their layers. Only what is in the board or less than
    /// `reach` millimetres from its faces is shown: a line that leaves the board ends there.
    ///
    /// Each layer comes with the snapshot its field shows now, as in
    /// [`Scene3dView::set_vectors`](crate::Scene3dView::set_vectors). Needs egui's `glow` renderer.
    /// An empty list ends it.
    pub fn set_vectors(
        &mut self,
        scene: &Arc<Scene3dData>,
        layers: Vec<(Arc<VectorLayer>, SnapshotKey)>,
        reach: f32,
    ) {
        if layers.is_empty() {
            self.vectors = None;
            return;
        }
        let old = self.vectors.take();
        let same = old.as_ref().filter(|v| vectors::same(&v.layers, &layers));
        self.vectors = Some(CanvasVectors {
            scene: Arc::clone(scene),
            layers: same.map_or_else(|| Arc::new(layers), |v| Arc::clone(&v.layers)),
            reach,
            gpu: old.map(|v| v.gpu).unwrap_or_default(),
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
    pub fn vector_at(&self, at: Pos2) -> Option<VectorProbe> {
        let v = self.vectors.as_ref()?;
        let sight = self.vector_sight(v, self.last_rect);
        let shown = self.shown_vectors(v);
        let layers = shown.iter().map(|i| (*i, &*v.layers[*i].0));
        pick(&sight, layers, at, |_, _| true).map(|p| p.0)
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
