//! Fields in the 3D view: what is drawn, what is probed and where the pins are.

use std::collections::HashSet;
use std::sync::Arc;

use ecad_field::V3;
use egui::{Painter, Pos2, Rect};

use super::{OrbitCamera, PARALLEL_BACK, PickKey, Projection, Scene3dData, Scene3dView, Shown};
use crate::field::gpu::FieldDraw;
use crate::field::pick::{Bound, Candidate, Picker, bind, read};
use crate::field::pins;
use crate::field::{FieldLayer, Pin, Probe, Surroundings};

/// The layers of a view and what follows from them, kept until it changes.
#[derive(Default)]
pub(super) struct Fields {
    layers: Vec<Arc<FieldLayer>>,
    /// Rises with each change of the layers or the scene.
    serial: u64,
    bound: Option<Arc<Vec<Bound>>>,
    picker: Picker,
    last_probe: Option<(PickKey, Setting, Option<Probe>)>,
    pins: Option<SeenPins>,
}

/// The pins last looked for, what that depended on and which are seen.
type SeenPins = (OrbitCamera, Shown, Setting, Vec<Pin>, Vec<bool>);

/// What a probe depends on beside the camera and the scene.
pub(super) type Setting = (u64, Surroundings, bool);

impl Fields {
    pub fn scene_changed(&mut self, scene: &Scene3dData) {
        self.picker.retain(scene);
        self.changed();
    }

    fn changed(&mut self) {
        self.serial += 1;
        self.bound = None;
        self.last_probe = None;
        self.pins = None;
    }

    fn bound(&mut self, scene: &Scene3dData) -> Arc<Vec<Bound>> {
        let layers = &self.layers;
        let bound = self
            .bound
            .get_or_insert_with(|| Arc::new(bind(scene, layers)));
        Arc::clone(bound)
    }
}

/// The fields of one frame, for the paint callback.
pub(super) struct FieldFrame {
    bound: Arc<Vec<Bound>>,
    /// The meshes that have a field.
    covered: HashSet<usize>,
    pub surroundings: Surroundings,
    /// Physical pixels for each point.
    pub density: f32,
}

impl FieldFrame {
    fn new(
        bound: Arc<Vec<Bound>>,
        surroundings: Surroundings,
        vectors: bool,
        density: f32,
    ) -> Self {
        let covered = bound.iter().filter_map(|b| b.mesh).collect();
        Self {
            surroundings: if bound.is_empty() && !vectors {
                Surroundings::Solid
            } else {
                surroundings
            },
            covered,
            bound,
            density,
        }
    }

    /// How much of a mesh is seen, by its index in the scene.
    pub fn presence(&self, mesh: usize) -> f32 {
        match self.surroundings {
            _ if self.covered.contains(&mesh) => 1.0,
            Surroundings::Solid | Surroundings::Through => 1.0,
            Surroundings::Ghost(opacity) if opacity >= 1.0 => 1.0,
            // Not a number shows nothing, as 0 does.
            Surroundings::Ghost(opacity) => opacity.max(0.0),
            Surroundings::Hidden => 0.0,
        }
    }

    /// The width in pixels of the stripes in which a highlight leaves a field to be seen.
    pub fn gaps(&self) -> f32 {
        if self.bound.is_empty() {
            0.0
        } else {
            2.0 * self.density
        }
    }

    /// Whether the surface of `b` is seen with these parts of the scene.
    fn shows(b: &Bound, data: &Scene3dData, shown: Shown) -> bool {
        b.mesh
            .is_none_or(|i| data.meshes.get(i).is_some_and(|m| shown.has(m)))
    }

    pub fn draws<'a>(&'a self, data: &'a Scene3dData, shown: Shown) -> Vec<FieldDraw<'a>> {
        (self.bound.iter())
            .filter(|b| Self::shows(b, data, shown))
            .filter_map(|b| {
                Some(FieldDraw {
                    mesh: b.surface(data)?,
                    samples: &b.part().samples,
                    scale: b.layer.scale(),
                    lifted: b.is_own(),
                })
            })
            .collect()
    }

    /// The surfaces a ray can meet: those that hide what is behind them, and those with a field.
    pub fn candidates<'a>(&'a self, data: &'a Scene3dData, shown: Shown) -> Vec<Candidate<'a>> {
        let own = self.surroundings == Surroundings::Solid;
        let mut parts: Vec<Vec<&Bound>> = vec![Vec::new(); data.meshes.len()];
        for b in self.bound.iter().filter(|b| !b.is_own()) {
            if let Some(list) = b.mesh.and_then(|i| parts.get_mut(i)) {
                list.push(b);
            }
        }
        let scene = data.meshes.iter().zip(parts);
        // A fully transparent model has no pixels to hide anything with.
        scene
            .filter(|(m, parts)| shown.has(m) && (!parts.is_empty() || own && m.color[3] > 0.0))
            .map(|(mesh, parts)| Candidate { mesh, parts })
            .chain(
                (self.bound.iter())
                    .filter(|b| b.is_own() && Self::shows(b, data, shown))
                    .filter_map(|b| {
                        let mesh = b.surface(data)?;
                        Some(Candidate {
                            mesh,
                            parts: vec![b],
                        })
                    }),
            )
            .collect()
    }
}

/// A pin on a surface seen at a low angle is hit a little beside its place.
const NEAR: f64 = 0.02;

impl Scene3dView {
    /// Shows fields on the scene, the last on top. Buffers of layers that are given again, or whose
    /// samples are, stay on the GPU. Layers made for a scene of another revision wait until it is
    /// shown ([`Self::field_is_current`]).
    pub fn set_fields(&mut self, layers: Vec<Arc<FieldLayer>>) {
        let same = layers.len() == self.fields.layers.len()
            && layers
                .iter()
                .zip(&self.fields.layers)
                .all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            self.fields.layers = layers;
            self.fields.changed();
        }
    }

    /// The fields given.
    pub fn fields(&self) -> &[Arc<FieldLayer>] {
        &self.fields.layers
    }

    /// Whether a layer was made for the scene shown.
    pub fn field_is_current(&self, layer: &FieldLayer) -> bool {
        layer.revision() == self.data.revision()
    }

    /// Whether fields cannot be drawn on this machine while the scene can. Probes and pins still
    /// give the numbers. Known after the first frame with a field.
    pub fn fields_unavailable(&self) -> bool {
        self.gpu
            .lock()
            .is_ok_and(|g| g.fields.failed || g.fields.refused > 0)
    }

    /// Reads the place of a probe again, as after the fields changed to another frame. `None` when
    /// its mesh is not in the scene shown.
    pub fn read_again(&mut self, probe: &Probe) -> Option<Probe> {
        let bound = self.fields.bound(&self.data);
        let index = probe.mesh.and_then(|id| {
            let mut meshes = self.data.meshes.iter();
            meshes.position(|m| m.id == id)
        });
        // A probe on a surface of a layer names that surface, not the mesh it belongs to.
        let own = bound.iter().rev().filter(|b| b.is_own()).find_map(|b| {
            let mesh = b.surface(&self.data)?;
            (mesh.name == probe.name && b.mesh == index).then_some((mesh, vec![b]))
        });
        let (mesh, parts) = if let Some(found) = own {
            found
        } else {
            let mesh = self.data.meshes.get(index?)?;
            let parts = bound.iter().filter(|b| !b.is_own() && b.mesh == index);
            (mesh, parts.collect())
        };
        Some(read(mesh, &parts, probe.primitive, probe.weights))
    }

    /// What a probe at a screen position of the last frame gives, also without the pointer there.
    pub fn probe_at(&mut self, at: Pos2) -> Option<Probe> {
        let (rect, _) = self.last;
        let shown = self.shown();
        rect.contains(at).then(|| self.probe(rect, shown, at))?
    }

    /// The visible surface at a screen position of the last frame, also when the view has no field:
    /// a place to trace from, for instance.
    pub fn surface_at(&mut self, at: Pos2) -> Option<Probe> {
        let (rect, _) = self.last;
        let shown = self.shown();
        rect.contains(at).then(|| self.surface(rect, shown, at))?
    }

    pub(super) fn shown(&self) -> Shown {
        Shown {
            components: self.show_components,
            board: self.show_board,
            copper: self.show_copper,
        }
    }

    pub(super) fn field_frame(&mut self, density: f32) -> FieldFrame {
        let bound = self.fields.bound(&self.data);
        FieldFrame::new(bound, self.surroundings, self.vectors.any(), density)
    }

    /// What is seen at a point of the view, while there are fields.
    pub(super) fn probe(&mut self, rect: Rect, shown: Shown, at: Pos2) -> Option<Probe> {
        if self.fields.bound(&self.data).is_empty() {
            return None;
        }
        self.surface(rect, shown, at)
    }

    fn surface(&mut self, rect: Rect, shown: Shown, at: Pos2) -> Option<Probe> {
        let frame = self.field_frame(1.0);
        let key = PickKey {
            at,
            rect,
            camera: self.camera,
            shown,
            generation: self.data.generation,
        };
        let setting = self.setting();
        if let Some((last, with, probe)) = &self.fields.last_probe
            && (last, with) == (&key, &setting)
        {
            return probe.clone();
        }
        let ndc = [
            (at.x - rect.center().x) / (rect.width() / 2.0),
            (rect.center().y - at.y) / (rect.height() / 2.0),
        ];
        let (o, d) = self.camera.ray(ndc, rect.width() / rect.height());
        let candidates = frame.candidates(&self.data, shown);
        let hit = (self.fields.picker).probe(candidates, o.map(f64::from), d.map(f64::from));
        let probe = hit.map(|(_, probe)| probe);
        self.fields.last_probe = Some((key, setting, probe.clone()));
        probe
    }

    pub(super) fn setting(&self) -> Setting {
        (self.fields.serial, self.surroundings, self.vectors.any())
    }

    /// Whether no surface hides a scene point from the eye. One less than `near` millimetres before
    /// it does not.
    pub(super) fn sees(&mut self, frame: &FieldFrame, shown: Shown, p: V3, near: f64) -> bool {
        let (origin, dir, far) = self.sight(p);
        let candidates = frame.candidates(&self.data, shown);
        let hit = self.fields.picker.probe(candidates, origin, dir);
        hit.is_none_or(|(distance, _)| distance >= far - near)
    }

    /// The ray from the eye to a scene point, and how far along it the point lies.
    fn sight(&self, p: V3) -> (V3, V3, f64) {
        use ecad_field::geometry::{length, scaled, sub};
        let (eye, forward, _, _) = self.camera.basis();
        let back = match self.camera.projection {
            Projection::Perspective => sub(p, eye.map(f64::from)),
            Projection::Parallel => scaled(forward.map(f64::from), f64::from(PARALLEL_BACK)),
        };
        let far = length(back).max(1e-9);
        (sub(p, back), scaled(back, 1.0 / far), far)
    }

    /// Whether each pin is seen: nothing nearer to the eye hides its place.
    fn pins_seen(&mut self, shown: Shown) -> Vec<bool> {
        let setting = self.setting();
        if let Some((camera, last, with, pins, seen)) = &self.fields.pins
            && (camera, last, with, pins) == (&self.camera, &shown, &setting, &self.pins)
        {
            return seen.clone();
        }
        let frame = self.field_frame(1.0);
        let places: Vec<V3> = self.pins.iter().map(|p| p.probe.world).collect();
        let places = places.into_iter();
        let seen: Vec<bool> = places.map(|p| self.sees(&frame, shown, p, NEAR)).collect();
        let key = (self.camera, shown, setting, self.pins.clone(), seen.clone());
        self.fields.pins = Some(key);
        seen
    }

    /// Whether the surface a pin is on is part of the picture.
    fn has_surface(&self, pin: &Pin, shown: Shown) -> bool {
        (pin.probe.mesh).is_none_or(|id| self.data.mesh(id).is_some_and(|m| shown.has(m)))
    }

    pub(super) fn paint_pins(&mut self, painter: &Painter, rect: Rect, shown: Shown) {
        if self.pins.is_empty() {
            return;
        }
        let seen = self.pins_seen(shown);
        for (pin, seen) in self.pins.iter().zip(seen) {
            let Some(at) = self.project(pin.probe.world.map(|v| v as f32)) else {
                continue;
            };
            if !rect.contains(at) || !self.has_surface(pin, shown) {
                continue;
            }
            let field = pin.probe.field.as_ref();
            let layer = (self.fields.layers.iter()).find(|l| Some(l.info()) == field);
            pins::paint(painter, rect, at, pin, layer.map(|l| l.scale()), seen);
        }
    }

    /// The pin within reach of a click, the last drawn first.
    pub(super) fn pin_at(&self, at: Pos2) -> Option<usize> {
        self.pins.iter().rposition(|pin| {
            let place = self.project(pin.probe.world.map(|v| v as f32));
            place.is_some_and(|p| p.distance(at) <= 8.0)
        })
    }
}
