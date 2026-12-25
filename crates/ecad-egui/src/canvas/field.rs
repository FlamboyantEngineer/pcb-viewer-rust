//! Fields in the 2D view: the surfaces of the 3D scene seen straight from above or below, so
//! holes, clearances and values are those of the 3D view.

use std::sync::{Arc, Mutex};

use ecad_draw::Pt;
use egui::Rect;

use super::DrawingView;
use crate::camera::Camera2d;
use crate::field::gpu::{FieldDraw, FieldGpu};
use crate::field::pick::{Bound, Candidate, Picker, bind};
use crate::field::{FieldLayer, Probe};
use crate::scene3d::{CpuMesh, Scene3dData};

/// The fields of a 2D view.
pub(super) struct CanvasFields {
    scene: Arc<Scene3dData>,
    layers: Vec<Arc<FieldLayer>>,
    bound: Arc<Vec<Bound>>,
    gpu: Arc<Mutex<FieldGpu>>,
    picker: Picker,
}

/// The key of the drawing's layer that a mesh belongs to. `None` for the laminate and the hole
/// walls, which a drawing does not have.
pub(super) fn drawing_layer(mesh: &CpuMesh) -> Option<String> {
    let id = mesh.requires_layer().or_else(|| mesh.layer_id())?;
    Some(match id {
        "board" | "vias" => return None,
        "top_soldermask" => "top_solder_mask".into(),
        "bottom_soldermask" => "bottom_solder_mask".into(),
        "top_paste" => "top_solder_paste".into(),
        "bottom_paste" => "bottom_solder_paste".into(),
        id => match id.strip_prefix("inner_copper_") {
            Some(n) => format!("inner{n}_copper"),
            None => id.into(),
        },
    })
}

impl DrawingView {
    /// Shows fields on the board drawn, the last on top, under the selection and the overlays.
    /// `scene` is the board's scene, as the 3D view has it. Its layers follow this view's own
    /// switches; components and added bodies are not shown. Needs egui's `glow` renderer; without
    /// it ([`Self::fields_unavailable`]) the probes still work. An empty list ends it.
    pub fn set_fields(&mut self, scene: &Arc<Scene3dData>, layers: Vec<Arc<FieldLayer>>) {
        if layers.is_empty() {
            self.fields = None;
            return;
        }
        if let Some(f) = &mut self.fields {
            let same_scene = Arc::ptr_eq(&f.scene, scene);
            let same = f.layers.len() == layers.len()
                && f.layers.iter().zip(&layers).all(|(a, b)| Arc::ptr_eq(a, b));
            if same_scene && same {
                return;
            }
            if !same_scene {
                f.picker.retain(&scene.meshes);
                f.scene = Arc::clone(scene);
            }
            f.bound = Arc::new(bind(scene, &layers));
            f.layers = layers;
            return;
        }
        self.fields = Some(CanvasFields {
            scene: Arc::clone(scene),
            bound: Arc::new(bind(scene, &layers)),
            layers,
            gpu: Arc::default(),
            picker: Picker::default(),
        });
    }

    /// Whether fields cannot be drawn on this machine. Known after the first frame with one.
    pub fn fields_unavailable(&self) -> bool {
        let gpu = self.fields.as_ref().and_then(|f| f.gpu.lock().ok());
        gpu.is_some_and(|g| g.failed || g.refused > 0)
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
            if let Some((_, probe)) = f.picker.probe([candidate], origin, dir) {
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
        let (scene, bound, gpu) = (f.scene.clone(), f.bound.clone(), f.gpu.clone());
        let ctx = painter.ctx().clone();
        let density = ctx.pixels_per_point();
        let paint = egui_glow::CallbackFn::new(move |_, painter| {
            let Ok(mut gpu) = gpu.lock() else {
                return;
            };
            crate::scene3d::free_orphans(painter.gl());
            let draws: Vec<_> = (order.iter())
                .filter_map(|&i| {
                    let b = &bound[i];
                    Some(FieldDraw {
                        mesh: b.surface(&scene)?,
                        samples: &b.part().samples,
                        scale: b.layer.scale(),
                        lift: (0.0, 0.0),
                        first: false,
                        clip: None,
                        inspect: b.layer.inspect,
                    })
                })
                .collect();
            let failed = gpu.failed;
            gpu.paint(painter.gl(), &draws, &vp, density, |_| None);
            if gpu.failed != failed {
                ctx.request_repaint();
            }
        });
        painter.add(egui::PaintCallback {
            rect,
            callback: Arc::new(paint),
        });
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
