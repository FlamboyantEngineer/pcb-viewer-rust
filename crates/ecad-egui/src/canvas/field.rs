//! Fields in the 2D view: the surfaces of the 3D scene seen straight from above or below, so
//! holes, clearances and values are those of the 3D view.

use std::sync::{Arc, Mutex};

use ecad_draw::Pt;
use egui::Rect;

use super::DrawingView;
use crate::camera::Camera2d;
use crate::field::gpu::{FieldGpu, paint_flat};
use crate::field::pick::{Bound, Candidate, Picker, bind, probe};
use crate::field::{FieldLayer, Probe, same_layers};
use crate::scene3d::{CpuMesh, Scene3dData, SceneLayer};

/// The fields of a 2D view.
pub(super) struct CanvasFields {
    scene: Arc<Scene3dData>,
    layers: Vec<Arc<FieldLayer>>,
    bound: Arc<Vec<Bound>>,
    gpu: Arc<Mutex<FieldGpu>>,
    picker: Picker,
    /// Whether the picker has none of the surfaces of layers or scenes that are gone.
    swept: bool,
}

impl CanvasFields {
    /// The picker without the surfaces that are gone. Frames that play bring new ones each time.
    fn picker(&mut self) -> &mut Picker {
        if !self.swept {
            self.swept = true;
            let own = self.layers.iter().flat_map(|l| l.own_surfaces());
            self.picker.retain(self.scene.meshes.iter().chain(own));
        }
        &mut self.picker
    }
}

/// The key of the drawing's layer that a mesh belongs to. `None` for the laminate and the hole
/// walls, which a drawing does not have.
pub(super) fn drawing_layer(mesh: &CpuMesh) -> Option<String> {
    let id = mesh.requires_layer().or_else(|| mesh.layer_id())?;
    Some(SceneLayer::from_id(id)?.layer()?.key())
}

impl DrawingView {
    /// Shows fields on the board drawn, the last on top, under the selection and the overlays.
    /// `scene` is the board's scene, as the 3D view has it. Its layers follow this view's own
    /// switches; components and added bodies are not shown. Needs egui's `glow` renderer; without
    /// it ([`Self::fields_unavailable`]) the probes still work. An empty list shows none, and keeps
    /// what is on the GPU for as long as the host holds the samples.
    pub fn set_fields(&mut self, scene: &Arc<Scene3dData>, layers: Vec<Arc<FieldLayer>>) {
        let Some(f) = &mut self.fields else {
            self.fields = (!layers.is_empty()).then(|| CanvasFields {
                scene: Arc::clone(scene),
                bound: Arc::new(bind(scene, &layers)),
                layers,
                gpu: Arc::default(),
                picker: Picker::default(),
                swept: true,
            });
            return;
        };
        if Arc::ptr_eq(&f.scene, scene) && same_layers(&f.layers, &layers) {
            return;
        }
        f.bound = Arc::new(bind(scene, &layers));
        f.scene = Arc::clone(scene);
        f.layers = layers;
        f.swept = false;
    }

    /// Whether fields cannot be drawn on this machine. Known after the first frame with one.
    pub fn fields_unavailable(&self) -> bool {
        let gpu = self.fields.as_ref().and_then(|f| f.gpu.lock().ok());
        gpu.is_some_and(|g| g.is_unavailable())
    }

    /// The parts shown, in drawing order: from the far side of the board to the near one, and the
    /// active layer last.
    fn field_order(&self, f: &CanvasFields) -> Vec<usize> {
        let from_below = self.camera.mirrored;
        let mut order: Vec<(bool, f32, usize)> = Vec::new();
        for (i, b) in f.bound.iter().enumerate() {
            let on = b.mesh.and_then(|m| f.scene.meshes.get(m));
            let (key, body) = match on {
                Some(m) => (
                    drawing_layer(m),
                    m.id.component.is_some()
                        || m.layer_id() == Some("board") && !m.name.starts_with("board_"),
                ),
                None => (None, false),
            };
            if body || key.as_ref().is_some_and(|k| !self.is_visible(k)) {
                continue;
            }
            let Some(surface) = b.surface(&f.scene) else {
                continue;
            };
            let z = f32::midpoint(surface.bounds.0[2], surface.bounds.1[2]);
            let active = key.is_some() && key == self.active_layer;
            order.push((active, if from_below { -z } else { z }, i));
        }
        order.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        order.into_iter().map(|(_, _, i)| i).collect()
    }

    /// What the topmost field with something to say says at a board point, millimetres. It asks the
    /// fields only: what the drawing has there does not matter.
    pub fn probe_at(&mut self, at: Pt) -> Option<Probe> {
        let mut f = self.fields.take()?;
        f.picker();
        let [x, y] = [at[0] - f.scene.origin[0], at[1] - f.scene.origin[1]].map(f64::from);
        // Outside of any board, looking at it.
        let side = if self.camera.mirrored { -1.0 } else { 1.0 };
        let (origin, dir) = ([x, y, side * 1e3], [0.0, 0.0, -side]);
        let order = self.field_order(&f);
        let mut found: Option<Probe> = None;
        for i in order.into_iter().rev() {
            let b = &f.bound[i];
            let Some(mesh) = b.surface(&f.scene) else {
                continue;
            };
            let candidate = Candidate {
                mesh,
                clip: None,
                cut_face: false,
                parts: vec![b],
            };
            if let Some((_, probe)) = probe(&mut f.picker, [candidate], origin, dir) {
                let probe = probe.within(&f.scene);
                let silent =
                    probe.reading == ecad_field::Reading::None(ecad_field::Validity::Missing);
                if !silent {
                    found = Some(probe);
                    break;
                }
                found.get_or_insert(probe);
            }
        }
        self.fields = Some(f);
        found
    }

    pub(super) fn paint_fields(&self, painter: &egui::Painter, rect: Rect) {
        let Some(f) = &self.fields else {
            return;
        };
        let order = self.field_order(f);
        let vp = view_proj(&self.camera, rect, f.scene.origin);
        paint_flat(painter, rect, &f.gpu, &f.scene, (&f.bound, order), None, vp);
    }
}

/// From the scene to normalised device coordinates as the 2D camera has them. Every height is at
/// the same depth: the order of drawing decides.
pub(super) fn view_proj(camera: &Camera2d, rect: Rect, origin: [f32; 2]) -> [f32; 16] {
    let sx = camera.scale * 2.0 / rect.width() * if camera.mirrored { -1.0 } else { 1.0 };
    let sy = camera.scale * 2.0 / rect.height();
    let mut m = [0.0; 16];
    m[0] = sx;
    m[5] = sy;
    m[12] = (origin[0] - camera.center[0]) * sx;
    m[13] = (origin[1] - camera.center[1]) * sy;
    m[15] = 1.0;
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{ResultSurface, SurfaceSamples};
    use ecad_draw::board::{BoardOptions, board_drawing};
    use ecad_field::{ColorScale, FieldInfo, Samples, Transform};

    fn frame(scene: &Scene3dData, value: f32) -> Arc<FieldLayer> {
        let scale = ColorScale::linear(0.0, 10.0).unwrap();
        let mut layer = FieldLayer::new(scene, FieldInfo::default(), scale);
        let surface = ResultSurface {
            name: "result",
            positions: &[[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]],
            indices: &[0, 1, 2],
            transform: Transform::default(),
            on: None,
        };
        let samples = SurfaceSamples::Triangles(Samples::new(vec![value]));
        layer.on_surface(scene, &surface, samples).unwrap();
        Arc::new(layer)
    }

    /// PV-FIELD-4.7: each layer of the scene follows the switch of the layer that the drawing has for it.
    #[test]
    fn the_layers_of_a_scene_are_those_of_the_drawing() {
        use crate::scene3d::MemoryModels;
        let mut board = super::super::fixture::board(4, 3);
        board.copper_layer_count = 4;
        for (i, pad) in board.pads.iter_mut().enumerate() {
            pad.paste = [i % 2 == 0, i % 2 == 1];
            pad.mask = pad.paste;
            pad.copper = Some(ecad_model::layer::LayerSpan::THROUGH);
        }
        let options = BoardOptions::default();
        let drawing = board_drawing(&board, &options);
        let scene = pcb_scene3d::SceneOptions::default();
        let scene = Scene3dData::build(&board, &scene, &mut MemoryModels::default());
        let mut found = std::collections::BTreeSet::new();
        for mesh in &scene.meshes {
            let Some(key) = drawing_layer(mesh) else {
                continue;
            };
            assert!(drawing.layer(&key).is_some(), "{}: {key}", mesh.name);
            found.insert(key);
        }
        for key in [
            "top_copper",
            "inner1_copper",
            "bottom_solder_mask",
            "top_solder_paste",
        ] {
            assert!(found.contains(key), "{key}: {found:?}");
        }
    }

    /// PV-FIELD-4.10
    #[test]
    fn surfaces_of_frames_that_are_gone_are_forgotten() {
        let board = ecad_model::Board::default();
        let drawing = board_drawing(&board, &BoardOptions::default());
        let mut view = DrawingView::new(Arc::new(drawing));
        let scene = Arc::new(Scene3dData::default());
        for value in [1.0, 2.0, 3.0, 4.0, 5.0] {
            view.set_fields(&scene, vec![frame(&scene, value)]);
            let probe = view.probe_at([1.0, 1.0]).unwrap();
            assert_eq!(probe.reading.value(), Some(value));
            assert_eq!(view.fields.as_mut().unwrap().picker().indexed(), 1);
        }
        let gpu = Arc::clone(&view.fields.as_ref().unwrap().gpu);
        view.set_fields(&scene, Vec::new());
        assert_eq!(view.probe_at([1.0, 1.0]), None);
        view.set_fields(&scene, vec![frame(&scene, 1.0)]);
        assert!(Arc::ptr_eq(&gpu, &view.fields.as_ref().unwrap().gpu));
    }
}
