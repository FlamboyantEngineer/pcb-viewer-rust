//! Fields in the 3D view: what is drawn, what is probed and where the pins are.

use std::collections::HashSet;
use std::sync::Arc;

use ecad_field::V3;
use egui::{Painter, Pos2, Rect};

use super::clip::Clip;
use super::cut::CutFrame;
use super::materials::MaterialFrame;
use super::{Filter, OrbitCamera, PARALLEL_BACK, PickKey, Projection, Scene3dData, Scene3dView};
use crate::field::gpu::FieldDraw;
use crate::field::pick::{Bound, Candidate, Picker, bind, bind_planes, read};
use crate::field::pins;
use crate::field::{FieldLayer, FieldPlane, Pin, Probe, Surroundings};

/// The layers of a view and what follows from them, kept until it changes.
#[derive(Default)]
pub(super) struct Fields {
    layers: Vec<Arc<FieldLayer>>,
    planes: Vec<Arc<FieldPlane>>,
    /// Rises with each change of the layers or the scene.
    serial: u64,
    bound: Option<Arc<Vec<Bound>>>,
    picker: Picker,
    /// The serials for which `picker` was last swept.
    picked_for: (u64, u64),
    last_probe: Option<(PickKey, Setting, Option<Probe>)>,
    pins: Option<PinsSeen>,
}

/// Which pins are seen, and what that depends on.
type PinsSeen = (OrbitCamera, Filter, Setting, Vec<Pin>, Vec<bool>);

/// What a probe depends on beside the camera and the scene: the fields, the cut, what is seen
/// through, and whether there are arrows or lines.
pub(super) type Setting = (u64, u64, Surroundings, bool);

impl Fields {
    pub fn scene_changed(&mut self) {
        self.changed();
    }

    fn changed(&mut self) {
        self.serial += 1;
        self.bound = None;
        self.last_probe = None;
        self.pins = None;
    }

    fn bound(&mut self, scene: &Scene3dData) -> Arc<Vec<Bound>> {
        let bound = self.bound.get_or_insert_with(|| {
            let mut bound = bind(scene, &self.layers);
            // The planes come last: they lie over what is in the same place.
            bound.extend(bind_planes(scene, &self.planes));
            Arc::new(bound)
        });
        Arc::clone(bound)
    }

    /// The picker without the surfaces that are gone. A moving plane brings new ones every frame.
    fn picker(&mut self, scene: &Scene3dData, cut: &CutFrame, cut_serial: u64) -> &mut Picker {
        let now = (self.serial, cut_serial);
        if self.picked_for != now {
            self.picked_for = now;
            let layers = self
                .layers
                .iter()
                .chain(self.planes.iter().map(|p| p.layer()));
            let own = layers.flat_map(|l| l.own_surfaces());
            let faces = cut.caps.iter().filter_map(|c| c.mesh());
            self.picker
                .retain(scene.meshes.iter().chain(own).chain(faces));
        }
        &mut self.picker
    }
}

/// The fields of one frame, for the paint callback.
pub(super) struct FieldFrame {
    bound: Arc<Vec<Bound>>,
    /// The meshes that have a field.
    covered: HashSet<usize>,
    pub surroundings: Surroundings,
    pub cut: CutFrame,
    /// Physical pixels for each point.
    pub density: f32,
    /// The materials that are shown in place of the fields.
    pub materials: Option<Arc<MaterialFrame>>,
}

impl FieldFrame {
    fn new(
        bound: Arc<Vec<Bound>>,
        surroundings: Surroundings,
        vectors: bool,
        cut: CutFrame,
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
            cut,
            density,
            materials: None,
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
    fn shows(b: &Bound, data: &Scene3dData, shown: &Filter) -> bool {
        b.mesh
            .is_none_or(|i| data.meshes.get(i).is_some_and(|m| shown.has(m)))
    }

    /// Whether a part is a plane with values in the opening of a clip that cuts everything, seen
    /// from outside. All that is left is behind it then. It is not compared with that by depth:
    /// with several samples in a pixel, those of a face that ends in the plane can lie before it.
    fn closes(&self, bound: &Bound, eye: V3) -> bool {
        let clip = self.cut.clip.as_ref().filter(|c| c.cuts_everything());
        let mut planes = clip.into_iter().flat_map(Clip::planes);
        bound.plane.as_ref().is_some_and(|field| {
            planes.any(|plane| plane.distance(eye) > 0.0 && field.lies_in(plane))
        })
    }

    pub fn draws<'a>(
        &'a self,
        data: &'a Scene3dData,
        shown: &Filter,
        eye: [f32; 3],
    ) -> Vec<FieldDraw<'a>> {
        let eye = eye.map(f64::from);
        let mut draws: Vec<_> = (self.bound.iter())
            .filter(|b| Self::shows(b, data, shown))
            .filter_map(|b| {
                Some(FieldDraw {
                    mesh: b.surface(data)?,
                    samples: &b.part().samples,
                    scale: b.layer.scale(),
                    lift: if b.plane.is_some() {
                        // Planes are seen edge-on, where a larger factor would pull them through
                        // what is before them.
                        (-0.12, -8.0)
                    } else if b.is_own() {
                        (-1.0, -4.0)
                    } else {
                        (0.0, 0.0)
                    },
                    first: self.closes(b, eye),
                    clip: b.clip(data, self.cut.clip.as_ref()),
                    inspect: b.layer.inspect,
                })
            })
            .collect();
        draws.sort_by_key(|d| !d.first);
        draws
    }

    /// The surfaces a ray can meet: those that hide what is behind them, and those with a field.
    pub fn candidates<'a>(&'a self, data: &'a Scene3dData, shown: &Filter) -> Vec<Candidate<'a>> {
        let own = self.surroundings == Surroundings::Solid;
        // What the materials show see-through hides nothing either.
        let materials = self.materials.as_ref();
        let solid = |mesh: usize| materials.is_none_or(|m| m.is_solid(mesh));
        let mut parts: Vec<Vec<&Bound>> = vec![Vec::new(); data.meshes.len()];
        for b in self.bound.iter().filter(|b| !b.is_own()) {
            if let Some(list) = b.mesh.and_then(|i| parts.get_mut(i)) {
                list.push(b);
            }
        }
        let scene = data.meshes.iter().zip(parts).enumerate();
        let scene = scene.filter(|(i, _)| solid(*i)).map(|(_, m)| m);
        // Before the scene, whose own surfaces win where they lie in the plane.
        let faces = self
            .cut
            .caps
            .iter()
            .filter(|c| own && !c.on_net && solid(c.of));
        let faces = faces.filter_map(|c| c.mesh()).filter(|m| shown.has(m));
        let faces = faces.map(|mesh| Candidate {
            mesh,
            clip: self.cut.of(mesh),
            cut_face: true,
            parts: Vec::new(),
        });
        // A fully transparent model has no pixels to hide anything with.
        let scene = scene
            .filter(|(m, parts)| shown.has(m) && (!parts.is_empty() || own && m.color[3] > 0.0))
            .map(|(mesh, parts)| Candidate {
                mesh,
                clip: self.cut.of(mesh),
                cut_face: false,
                parts,
            });
        (faces.chain(scene))
            .chain(
                (self.bound.iter())
                    .filter(|b| b.is_own() && Self::shows(b, data, shown))
                    .filter_map(|b| {
                        let mesh = b.surface(data)?;
                        Some(Candidate {
                            mesh,
                            clip: b.clip(data, self.cut.clip.as_ref()),
                            cut_face: false,
                            parts: vec![b],
                        })
                    }),
            )
            .collect()
    }
}

/// A pin on a surface seen at a low angle is hit a little beside its place, in millimetres.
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

    /// Shows values on planes of their own, over the fields of the surfaces where both are. It takes
    /// a view neither its camera nor its buffers, so a plane can move with every frame.
    pub fn set_field_planes(&mut self, planes: Vec<Arc<FieldPlane>>) {
        let now = &self.fields.planes;
        let same =
            planes.len() == now.len() && planes.iter().zip(now).all(|(a, b)| Arc::ptr_eq(a, b));
        if !same {
            self.fields.planes = planes;
            self.fields.changed();
        }
    }

    /// The planes given.
    pub fn field_planes(&self) -> &[Arc<FieldPlane>] {
        &self.fields.planes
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
    /// its mesh is not in the scene shown. A probe on a plane reads the same point of the scene, also
    /// when the plane has moved on, as long as there is a plane with that name. Without one it is
    /// read on a plane through that point.
    pub fn read_again(&mut self, probe: &Probe) -> Option<Probe> {
        let bound = self.fields.bound(&self.data);
        if probe.mesh.is_none() {
            let planes = || bound.iter().filter(|b| b.plane.is_some());
            let same = planes().find(|b| *b.layer.info().name == *probe.name);
            let through = || {
                planes().find(|b| {
                    let plane = b.plane.as_ref().map(|p| p.plane());
                    plane.is_some_and(|p| p.distance(probe.world).abs() < 1e-3)
                })
            };
            if let Some(plane) = same.or_else(through) {
                return plane.read_at(probe);
            }
        }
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
        let shown = self.filter();
        rect.contains(at).then(|| self.probe(rect, &shown, at))?
    }

    /// The visible surface at a screen position of the last frame, also when the view has no field:
    /// a place to trace from, for instance.
    pub fn surface_at(&mut self, at: Pos2) -> Option<Probe> {
        let (rect, _) = self.last;
        let shown = self.filter();
        rect.contains(at).then(|| self.surface(rect, &shown, at))?
    }

    /// Whether a scene point is in the last picture with nothing before it, by the rules of
    /// [`Self::surface_at`]: through an opening it is, behind a body it is not. With or without
    /// fields. Says nothing about a surface at the point itself, which may be on a hidden layer.
    pub fn is_visible(&mut self, p: V3) -> bool {
        let (rect, _) = self.last;
        let inside = (self.project(p.map(|v| v as f32))).is_some_and(|at| rect.contains(at));
        let (frame, shown) = (self.field_frame(1.0), self.filter());
        inside && self.sees(&frame, &shown, p, NEAR)
    }

    pub(super) fn field_frame(&mut self, density: f32) -> FieldFrame {
        let cut = self.cuts.frame.clone();
        if let Some(materials) = self.material_frame() {
            let none = Arc::default();
            return FieldFrame {
                materials: Some(materials),
                ..FieldFrame::new(none, Surroundings::Solid, false, cut, density)
            };
        }
        let bound = self.fields.bound(&self.data);
        FieldFrame::new(bound, self.surroundings, self.vectors.any(), cut, density)
    }

    /// What is seen at a point of the view, while there are fields.
    pub(super) fn probe(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Probe> {
        if self.shows_materials() || self.fields.bound(&self.data).is_empty() {
            return None;
        }
        self.surface(rect, shown, at)
    }

    fn surface(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Probe> {
        let frame = self.field_frame(1.0);
        let key = PickKey {
            at,
            rect,
            camera: self.camera,
            filter: shown.clone(),
            generation: self.data.generation,
            cut: self.cuts.serial,
        };
        let setting = self.setting();
        if let Some((last, with, probe)) = &self.fields.last_probe
            && (last, with) == (&key, &setting)
            && !self.shows_materials()
        {
            return probe.clone();
        }
        let (o, d) = self.ray_at(rect, at);
        let candidates = frame.candidates(&self.data, shown);
        let picker = (self.fields).picker(&self.data, &self.cuts.frame, self.cuts.serial);
        let hit = picker.probe(candidates, o.map(f64::from), d.map(f64::from));
        let probe = hit.map(|(_, probe)| probe);
        if frame.materials.is_none() {
            self.fields.last_probe = Some((key, setting, probe.clone()));
        }
        probe
    }

    /// The scene as if all of it were solid, also where a field lets it be seen through.
    pub(super) fn solid_frame(&mut self) -> FieldFrame {
        FieldFrame {
            surroundings: Surroundings::Solid,
            ..self.field_frame(1.0)
        }
    }

    /// The surface that is seen first at a point of the view when all of the scene is solid.
    pub(super) fn solid(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Probe> {
        let frame = self.solid_frame();
        let (o, d) = self.ray_at(rect, at);
        let candidates = frame.candidates(&self.data, shown);
        let picker = (self.fields).picker(&self.data, &self.cuts.frame, self.cuts.serial);
        let hit = picker.probe(candidates, o.map(f64::from), d.map(f64::from));
        hit.map(|(_, probe)| probe)
    }

    pub(super) fn setting(&self) -> Setting {
        let vectors = self.vectors.any();
        (
            self.fields.serial,
            self.cuts.serial,
            self.surroundings,
            vectors,
        )
    }

    /// Whether no surface hides a scene point from the eye. One less than `near` millimetres before
    /// it does not.
    pub(super) fn sees(&mut self, frame: &FieldFrame, shown: &Filter, p: V3, near: f64) -> bool {
        let (origin, dir, far) = self.sight(p);
        let candidates = frame.candidates(&self.data, shown);
        let picker = (self.fields).picker(&self.data, &self.cuts.frame, self.cuts.serial);
        let hit = picker.probe(candidates, origin, dir);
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

    /// Whether each pin and each hotspot is seen: nothing nearer to the eye hides its place.
    fn pins_seen(&mut self, shown: &Filter) -> Vec<bool> {
        let setting = self.setting();
        if let Some((camera, last, with, pins, seen)) = &self.fields.pins
            && (camera, last, with) == (&self.camera, shown, &setting)
            && pins.iter().eq(self.pins.iter().chain(&self.hotspots))
        {
            return seen.clone();
        }
        let frame = self.field_frame(1.0);
        let pins: Vec<Pin> = self.pins.iter().chain(&self.hotspots).cloned().collect();
        let places = pins.iter().map(|p| p.probe.world);
        let seen: Vec<bool> = places.map(|p| self.sees(&frame, shown, p, NEAR)).collect();
        let key = (self.camera, shown.clone(), setting, pins, seen.clone());
        self.fields.pins = Some(key);
        seen
    }

    /// Whether the surface a pin is on is part of the picture.
    fn has_surface(&self, pin: &Pin, shown: &Filter) -> bool {
        let there = |m: &super::CpuMesh| {
            let clip = self.cuts.frame.of(m);
            shown.has(m) && clip.is_none_or(|c| !c.removes(pin.probe.world))
        };
        (pin.probe.mesh).is_none_or(|id| self.data.mesh(id).is_some_and(there))
    }

    pub(super) fn paint_pins(&mut self, painter: &Painter, rect: Rect, shown: &Filter) {
        if self.shows_materials() || self.pins.is_empty() && self.hotspots.is_empty() {
            return;
        }
        let seen = self.pins_seen(shown);
        let pins = self.pins.iter().map(|p| (p, pins::Look::Pin));
        let hotspots = self.hotspots.iter().map(|p| (p, pins::Look::Hotspot));
        for ((pin, look), seen) in pins.chain(hotspots).zip(seen) {
            let Some(at) = self.project(pin.probe.world.map(|v| v as f32)) else {
                continue;
            };
            if !rect.contains(at) || !self.has_surface(pin, shown) {
                continue;
            }
            let field = pin.probe.field.as_ref();
            let planes = self.fields.planes.iter().map(|p| p.layer());
            let mut layers = self.fields.layers.iter().chain(planes);
            let layer = layers.find(|l| Some(l.info()) == field);
            pins::paint(painter, rect, at, pin, layer.map(|l| l.scale()), seen, look);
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
