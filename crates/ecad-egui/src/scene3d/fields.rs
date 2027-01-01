//! Fields in the 3D view: what is drawn, what is probed and where the pins are.

use std::collections::HashSet;
use std::sync::Arc;

use ecad_field::V3;
use egui::{Painter, Pos2, Rect};

use super::camera::PARALLEL_BACK;
use super::clip::Clip;
use super::cut::CutFrame;
use super::highlight::Lit;
use super::materials::MaterialFrame;
use super::pointed::Pointed;
use super::{Filter, Looks, PickKey, Projection, Remembered, Scene3dData, Scene3dView};
use crate::field::gpu::FieldDraw;
use crate::field::pick::{Bound, Candidate, Picker, bind, bind_planes, locate, probe, read};
use crate::field::pins;
use crate::field::{FieldLayer, FieldPlane, Pin, Probe, Surroundings, same_layers};

/// The layers of a view and what follows from them, kept until it changes.
#[derive(Default)]
pub(super) struct Fields {
    layers: Vec<Arc<FieldLayer>>,
    planes: Vec<Arc<FieldPlane>>,
    /// Rises with each change of the layers or the scene.
    serial: u64,
    bound: Option<Surfaces>,
    picker: Picker,
    /// The serials for which `picker` was last swept.
    picked_for: (u64, u64),
    last_probe: Remembered<PickKey, Option<Probe>>,
    last_solid: Remembered<PickKey, Option<Probe>>,
    /// Which pins and hotspots are seen, which setup markers, and the place of a profile looked at.
    pins: PlacesSeen,
    pub markers: PlacesSeen,
    pub on_profile: PlacesSeen,
}

/// The surfaces with a field, and which meshes of the scene they are on.
#[derive(Clone, Default)]
struct Surfaces {
    bound: Arc<Vec<Bound>>,
    covered: Arc<HashSet<usize>>,
}

/// Which of some places are seen ([`Scene3dView::places_seen`]).
pub(super) type PlacesSeen = Remembered<(PickKey, Vec<Option<V3>>), Vec<bool>>;

/// What is seen of the fields and through what is around them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Setting {
    /// [`Fields::serial`].
    fields: u64,
    surroundings: Surroundings,
    /// Whether there are arrows or lines.
    vectors: bool,
    wireframe: bool,
}

impl Fields {
    /// Whether there are values on surfaces or planes of the scene.
    pub fn is_shown(&self) -> bool {
        !(self.layers.is_empty() && self.planes.is_empty())
    }

    pub fn scene_changed(&mut self) {
        self.changed();
    }

    /// Whether there are surfaces that are not those of the scene.
    pub fn reach_beyond(&self) -> bool {
        let own = |l: &Arc<FieldLayer>| l.own_surfaces().next().is_some();
        !self.planes.is_empty() || self.layers.iter().any(own)
    }

    fn changed(&mut self) {
        self.serial += 1;
        self.bound = None;
        self.last_probe.forget();
        self.last_solid.forget();
        self.pins.forget();
        self.markers.forget();
    }

    fn surfaces(&mut self, scene: &Scene3dData) -> &Surfaces {
        self.bound.get_or_insert_with(|| {
            let mut bound = bind(scene, &self.layers);
            // The planes come last: they lie over what is in the same place.
            bound.extend(bind_planes(scene, &self.planes));
            Surfaces {
                covered: Arc::new(bound.iter().filter_map(|b| b.mesh).collect()),
                bound: Arc::new(bound),
            }
        })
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

/// What is seen in one frame, for painting and for picking alike: the fields, what is around them and
/// how the scene is cut. A mesh of the scene is named by its index, a cut face by that of its body.
pub(super) struct FieldFrame {
    fields: Surfaces,
    pub surroundings: Surroundings,
    /// [`Scene3dView::wireframe`].
    pub wireframe: bool,
    pub cut: CutFrame,
    /// Physical pixels for each point.
    pub density: f32,
    /// The materials that are shown in place of the fields.
    pub materials: Option<Arc<MaterialFrame>>,
    /// [`Scene3dView::set_highlight`].
    pub highlight: Option<Arc<Lit>>,
    /// What lights up under the pointer.
    pub pointed: Option<Arc<Pointed>>,
    /// [`Scene3dView::set_instance_looks`].
    pub looks: Looks,
}

impl FieldFrame {
    /// The scene as it is without fields, all of it solid.
    pub fn plain(cut: CutFrame) -> Self {
        Self {
            fields: Surfaces::default(),
            surroundings: Surroundings::Solid,
            wireframe: false,
            cut,
            density: 1.0,
            materials: None,
            highlight: None,
            pointed: None,
            looks: Looks::default(),
        }
    }

    /// Whether a mesh has a field on it.
    pub fn is_covered(&self, mesh: usize) -> bool {
        self.fields.covered.contains(&mesh)
    }

    /// How much of a mesh, or of the cut face in it, the fields leave to be seen.
    pub fn surrounded(&self, mesh: usize) -> f32 {
        match self.surroundings {
            _ if self.is_covered(mesh) => 1.0,
            Surroundings::Solid | Surroundings::Through => 1.0,
            Surroundings::Ghost(opacity) if opacity >= 1.0 => 1.0,
            // Not a number shows nothing, as 0 does.
            Surroundings::Ghost(opacity) => opacity.max(0.0),
            Surroundings::Hidden => 0.0,
        }
    }

    /// Whether the fields are seen through everything.
    pub fn shows_through(&self) -> bool {
        self.surroundings == Surroundings::Through
    }

    /// Whether the fields are painted before what is see-through, at the depth of the mesh they are
    /// on. Drawn after its field, such a mesh must leave it as it is.
    pub fn is_under(&self, mesh: usize) -> bool {
        self.materials.is_none() && !self.shows_through() && self.is_covered(mesh)
    }

    /// Whether a field on a surface of its own is shown, which is pulled toward the eye over the mesh that it may
    /// lie in.
    pub fn has_lifted(&self) -> bool {
        let is_lifted = |b: &Bound| b.is_own() && b.plane.is_none();
        self.materials.is_none() && self.fields.bound.iter().any(is_lifted)
    }

    /// The width in pixels of the stripes in which a highlight leaves a field to be seen.
    pub fn gaps(&self) -> f32 {
        if self.fields.bound.is_empty() {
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

    /// Which plane of a clip that cuts everything, seen from outside, a plane with values lies in. All
    /// that is left is behind it then. It is not compared with that by depth: with several samples in
    /// a pixel, those of a face that ends in the plane can lie before it.
    fn closes(&self, bound: &Bound, eye: V3) -> Option<usize> {
        let clip = self.cut.clip.as_ref().filter(|c| c.cuts_everything());
        let mut planes = clip.into_iter().flat_map(Clip::planes);
        let field = bound.plane.as_ref()?;
        planes.position(|plane| plane.distance(eye) > 0.0 && field.lies_in(plane))
    }

    pub fn draws<'a>(
        &'a self,
        data: &'a Scene3dData,
        shown: &Filter,
        eye: [f32; 3],
    ) -> Vec<FieldDraw<'a>> {
        let eye = eye.map(f64::from);
        // Of two planes that both close the opening, neither lies behind all of the other. The second
        // is compared by depth.
        let mut closing = None;
        let mut draws: Vec<_> = (self.fields.bound.iter())
            .filter(|b| Self::shows(b, data, shown))
            .filter_map(|b| {
                let mesh = b.surface(data)?;
                let closes = self.closes(b, eye);
                closing = closing.or(closes);
                Some(FieldDraw {
                    mesh,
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
                    first: closes.is_some() && closes == closing,
                    clip: b.clip(data, self.cut.clip.as_ref()),
                    inspect: b.layer.inspect,
                    outlines: b.layer.outlines(),
                })
            })
            .collect();
        draws.sort_by_key(|d| !d.first);
        draws
    }

    /// The surfaces a ray can meet: those that hide what is behind them, and those with a field. The
    /// list holds for all rays of the frame, so make it once.
    pub fn candidates<'a>(&'a self, data: &'a Scene3dData, shown: &Filter) -> Vec<Candidate<'a>> {
        #[cfg(test)]
        LISTS.with(|n| n.set(n.get() + 1));
        let mut parts: Vec<Vec<&Bound>> = vec![Vec::new(); data.meshes.len()];
        for b in self.fields.bound.iter().filter(|b| !b.is_own()) {
            if let Some(list) = b.mesh.and_then(|i| parts.get_mut(i)) {
                list.push(b);
            }
        }
        // Before the scene, whose own surfaces win where they lie in the plane.
        let faces = self.cut.caps.iter().filter(|c| !c.on_net);
        let faces = faces.filter_map(|c| {
            c.mesh()
                .filter(|m| shown.takes_pointer(m) && self.blocks(c.of, m))
        });
        let faces = faces.map(|mesh| Candidate {
            mesh,
            clip: self.cut.of(mesh),
            cut_face: true,
            parts: Vec::new(),
        });
        let scene = data.meshes.iter().zip(parts).enumerate();
        let scene = scene
            .filter(|(i, (m, parts))| {
                shown.takes_pointer(m) && (!parts.is_empty() || self.blocks(*i, m))
            })
            .map(|(_, (mesh, parts))| Candidate {
                mesh,
                clip: self.cut.of(mesh),
                cut_face: false,
                parts,
            });
        let own = self.fields.bound.iter().filter(|b| b.is_own());
        let own = own.filter(|b| Self::shows(b, data, shown));
        let own = own.filter_map(|b| b.candidate(data, self.cut.clip.as_ref()));
        faces.chain(scene).chain(own).collect()
    }
}

#[cfg(test)]
thread_local! {
    /// How often a list of candidates was made.
    pub(super) static LISTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// A pin on a surface seen at a low angle is hit a little beside its place, in millimetres.
pub(super) const NEAR: f64 = 0.02;

impl Scene3dView {
    /// Shows fields on the scene, the last on top. Buffers of layers that are given again, or whose
    /// samples are, stay on the GPU. Layers made for a scene of another revision wait until it is
    /// shown ([`Self::field_is_current`]).
    pub fn set_fields(&mut self, layers: Vec<Arc<FieldLayer>>) {
        if !same_layers(&layers, &self.values.fields.layers) {
            self.values.fields.layers = layers;
            self.values.fields.changed();
        }
    }

    /// Shows values on planes of their own, over the fields of the surfaces where both are. It takes
    /// a view neither its camera nor its buffers, so a plane can move with every frame.
    pub fn set_field_planes(&mut self, planes: Vec<Arc<FieldPlane>>) {
        if !same_layers(&planes, &self.values.fields.planes) {
            self.values.fields.planes = planes;
            self.values.fields.changed();
        }
    }

    /// The planes given.
    pub fn field_planes(&self) -> &[Arc<FieldPlane>] {
        &self.values.fields.planes
    }

    /// The fields given.
    pub fn fields(&self) -> &[Arc<FieldLayer>] {
        &self.values.fields.layers
    }

    /// Whether a layer was made for the scene shown.
    pub fn field_is_current(&self, layer: &FieldLayer) -> bool {
        layer.revision() == self.data.revision()
    }

    /// Whether fields cannot be drawn on this machine while the scene can. Probes and pins still
    /// give the numbers. Known after the first frame with a field.
    pub fn fields_unavailable(&self) -> bool {
        self.gpu.lock().is_ok_and(|g| g.fields.is_unavailable())
    }

    /// Reads the place of a probe again, as after the fields changed to another frame, also when the
    /// layers divide the surface into other triangles now. A place on an instance that was moved went
    /// along. `None` when nothing of its mesh is at the place, as when it is not in the scene shown, or
    /// for a cut face when the cut has moved on. A probe on a plane reads the same point of the scene,
    /// also when the plane has moved on, as long as there is a plane with that name. Without one it is
    /// read on a plane through that point.
    pub fn read_again(&mut self, probe: &Probe) -> Option<Probe> {
        let at = probe.place(&self.data)?;
        let known = (probe.primitive, probe.weights);
        if probe.cut_face {
            let faces = self.picture.cuts.frame.caps.iter().filter(|c| !c.on_net);
            let mut faces = faces.filter_map(|c| c.mesh().filter(|m| Some(m.id) == probe.mesh));
            let mut again = faces.find_map(|m| {
                let (primitive, weights) = locate(m, at, known)?;
                read(m, &[], primitive, weights)
            })?;
            again.cut_face = true;
            return Some(again.within(&self.data));
        }
        let bound = Arc::clone(&self.values.fields.surfaces(&self.data).bound);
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
        let index = probe.mesh.and_then(|id| self.data.mesh_index(id));
        // A probe on a surface of a layer names that surface, not the mesh it belongs to.
        let own = bound.iter().rev().filter(|b| b.is_own()).filter_map(|b| {
            let mesh = b.surface(&self.data)?;
            (mesh.name == probe.name && b.mesh == index).then(|| (mesh, vec![b]))
        });
        let scene = index.and_then(|i| self.data.meshes.get(i)).map(|mesh| {
            let parts = bound.iter().filter(|b| !b.is_own() && b.mesh == index);
            (mesh, parts.collect())
        });
        let again = own.chain(scene).find_map(|(mesh, parts)| {
            let (primitive, weights) = locate(mesh, at, known)?;
            read(mesh, &parts, primitive, weights)
        });
        again.map(|probe| probe.within(&self.data))
    }

    /// What a probe at a screen position of the last frame gives, also without the pointer there.
    pub fn probe_at(&mut self, at: Pos2) -> Option<Probe> {
        let (rect, shown) = self.last_at(at)?;
        self.probe(rect, &shown, at)
    }

    /// The visible surface at a screen position of the last frame, also when the view has no field:
    /// a place to trace from, for instance.
    pub fn surface_at(&mut self, at: Pos2) -> Option<Probe> {
        let (rect, shown) = self.last_at(at)?;
        self.surface(rect, &shown, at)
    }

    /// Whether a scene point is in the last picture with nothing before it, by the rules of
    /// [`Self::surface_at`]: through an opening it is, behind a body it is not. With or without
    /// fields. A point nearer or farther than what the camera draws is not in it. Says nothing about a
    /// surface at the point itself, which may be on a hidden layer.
    pub fn is_visible(&mut self, p: V3) -> bool {
        if self.position_drawn(p).is_none() {
            return false;
        }
        let (frame, shown) = (self.field_frame(1.0), self.filter());
        let data = Arc::clone(&self.data);
        self.sees(&frame.candidates(&data, &shown), p, NEAR)
    }

    /// Where a scene point is in the last picture, whatever is before it. One nearer or farther than
    /// what the camera draws is not in it.
    pub(super) fn position_drawn(&self, p: V3) -> Option<Pos2> {
        let (rect, m) = self.picture.last;
        let at = p.map(|v| v as f32);
        let row = |r: usize| m[r] * at[0] + m[4 + r] * at[1] + m[8 + r] * at[2] + m[12 + r];
        self.project(at)
            .filter(|q| row(2).abs() <= row(3) && rect.contains(*q))
    }

    pub(super) fn field_frame(&mut self, density: f32) -> FieldFrame {
        let plain = FieldFrame {
            density,
            highlight: self.given.highlight.clone(),
            pointed: self.picture.pointed.clone(),
            looks: self.given.looks.clone(),
            ..FieldFrame::plain(self.picture.cuts.frame.clone())
        };
        if let Some(materials) = self.material_frame() {
            return FieldFrame {
                materials: Some(materials),
                ..plain
            };
        }
        let fields = self.values.fields.surfaces(&self.data).clone();
        FieldFrame {
            surroundings: if fields.bound.is_empty() && !self.values.vectors.any() {
                Surroundings::Solid
            } else {
                self.surroundings
            },
            wireframe: self.wireframe,
            fields,
            ..plain
        }
    }

    /// The picker with the surfaces that this frame can meet.
    pub(super) fn picker(&mut self) -> &mut Picker {
        let cuts = &self.picture.cuts;
        self.values
            .fields
            .picker(&self.data, &cuts.frame, cuts.serial)
    }

    /// What is seen at a point of the view, while there are fields.
    pub(super) fn probe(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Probe> {
        if self.shows_materials() || self.values.fields.surfaces(&self.data).bound.is_empty() {
            return None;
        }
        self.surface(rect, shown, at)
    }

    fn surface(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Probe> {
        let key = self.pick_key(rect, shown, at);
        if let Some(probe) = self.values.fields.last_probe.get(&key) {
            return probe;
        }
        let frame = self.field_frame(1.0);
        let probe = self.first(&frame, rect, shown, at);
        self.values.fields.last_probe.put(key, probe)
    }

    /// The first surface of a frame at a point of the view.
    fn first(&mut self, frame: &FieldFrame, rect: Rect, shown: &Filter, at: Pos2) -> Option<Probe> {
        let data = Arc::clone(&self.data);
        self.first_of(&frame.candidates(&data, shown), rect, at)
    }

    /// The first of the surfaces of a frame ([`FieldFrame::candidates`]) at a point of the view.
    pub(super) fn first_of(
        &mut self,
        surfaces: &[Candidate<'_>],
        rect: Rect,
        at: Pos2,
    ) -> Option<Probe> {
        let (origin, dir) = self.ray_at(rect, at);
        let (origin, dir) = (origin.map(f64::from), dir.map(f64::from));
        let (_, probe) = probe(self.picker(), surfaces, origin, dir)?;
        Some(probe.within(&self.data))
    }

    /// The scene without its fields, as if all of it were solid: for picking bodies, by the triangles
    /// of their own meshes. What the materials show see-through is.
    pub(super) fn solid_frame(&mut self) -> FieldFrame {
        FieldFrame {
            materials: self.material_frame(),
            highlight: self.given.highlight.clone(),
            looks: self.given.looks.clone(),
            ..FieldFrame::plain(self.picture.cuts.frame.clone())
        }
    }

    /// The surface that is seen first at a point of the view when all of the scene is solid.
    pub(super) fn solid(&mut self, rect: Rect, shown: &Filter, at: Pos2) -> Option<Probe> {
        let key = self.solid_key(rect, shown, at);
        if let Some(probe) = self.values.fields.last_solid.get(&key) {
            return probe;
        }
        let frame = self.solid_frame();
        let probe = self.first(&frame, rect, shown, at);
        self.values.fields.last_solid.put(key, probe)
    }

    pub(super) fn setting(&self) -> Setting {
        Setting {
            fields: self.values.fields.serial,
            surroundings: self.surroundings,
            vectors: self.values.vectors.any(),
            wireframe: self.wireframe,
        }
    }

    /// Whether none of the surfaces of a frame ([`FieldFrame::candidates`]) hides a scene point from
    /// the eye. One less than `near` millimetres before it does not.
    pub(super) fn sees(&mut self, surfaces: &[Candidate<'_>], p: V3, near: f64) -> bool {
        let (origin, dir, far) = self.sight(p);
        !(self.picker()).hides(surfaces, origin, dir, far - near)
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

    /// Whether each of some scene points is seen: nothing nearer to the eye than `near` millimetres before
    /// it hides it. `None` is not. `kept` has the last answer to the same question.
    pub(super) fn places_seen(
        &mut self,
        shown: &Filter,
        places: Vec<Option<V3>>,
        near: f64,
        kept: fn(&mut Fields) -> &mut PlacesSeen,
    ) -> Vec<bool> {
        if places.iter().all(Option::is_none) {
            return vec![false; places.len()];
        }
        // Wherever on the screen they are.
        let key = (self.pick_key(Rect::ZERO, shown, Pos2::ZERO), places);
        if let Some(seen) = kept(&mut self.values.fields).get(&key) {
            return seen;
        }
        let frame = self.field_frame(1.0);
        let data = Arc::clone(&self.data);
        let surfaces = frame.candidates(&data, shown);
        let seen = (key.1.iter())
            .map(|p| p.is_some_and(|p| self.sees(&surfaces, p, near)))
            .collect();
        kept(&mut self.values.fields).put(key, seen)
    }

    /// Where a pin is, while the surface it is on is part of the picture.
    fn pin_place(&self, pin: &Pin, shown: &Filter) -> Option<V3> {
        let probe = &pin.probe;
        let place = probe.place(&self.data)?;
        let is_there = if let Some(id) = probe.mesh {
            let mesh = self.data.mesh(id)?;
            let clip = self.picture.cuts.frame.of(mesh);
            shown.has(mesh) && clip.is_none_or(|c| !c.removes(place))
        } else {
            // A plane made while the instances were elsewhere is not shown, and neither are its pins.
            let planes = self.values.fields.planes.iter().map(|p| p.layer());
            let mut planes = planes.filter(|l| *l.info().name == *probe.name).peekable();
            planes.peek().is_none() || planes.any(|l| l.arrangement() == self.data.arrangement())
        };
        is_there.then_some(place)
    }

    /// Where a pin at a scene point is painted.
    fn pin_on_screen(&self, place: V3, rect: Rect) -> Option<Pos2> {
        let at = self.seen(place)?;
        rect.contains(at).then_some(at)
    }

    pub(super) fn paint_pins(&mut self, painter: &Painter, rect: Rect, shown: &Filter) {
        if self.shows_materials() || self.pins.is_empty() && self.hotspots.is_empty() {
            return;
        }
        let all = self.pins.iter().chain(&self.hotspots);
        let places: Vec<_> = all.map(|p| self.pin_place(p, shown)).collect();
        let seen = self.places_seen(shown, places.clone(), NEAR, |f| &mut f.pins);
        let pins = self.pins.iter().map(|p| (p, pins::Look::Pin));
        let hotspots = self.hotspots.iter().map(|p| (p, pins::Look::Hotspot));
        for (((pin, look), seen), place) in pins.chain(hotspots).zip(seen).zip(places) {
            let Some(at) = place.and_then(|p| self.pin_on_screen(p, rect)) else {
                continue;
            };
            let field = pin.probe.field.as_ref();
            let planes = self.values.fields.planes.iter().map(|p| p.layer());
            let mut layers = self.values.fields.layers.iter().chain(planes);
            let layer = layers.find(|l| Some(l.info()) == field);
            let pin = (pin, pins::text(pin, self.look.translate));
            pins::paint(painter, rect, at, pin, layer.map(|l| l.scale()), seen, look);
        }
    }

    /// The pin within reach of a click, the last drawn first. One that is not painted is not found.
    pub(super) fn pin_at(&self, at: Pos2, rect: Rect, shown: &Filter) -> Option<usize> {
        if self.shows_materials() {
            return None;
        }
        self.pins.iter().rposition(|pin| {
            let place = self.pin_place(pin, shown);
            let place = place.and_then(|p| self.pin_on_screen(p, rect));
            place.is_some_and(|p| p.distance(at) <= 8.0)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use ecad_field::arrows::{Arrow, Arrows};
    use ecad_field::{ColorScale, Extreme, FieldInfo, Grid2, Plane, Reading, SnapshotKey, Spacing};
    use pcb_scene3d::math::IDENTITY;
    use pcb_scene3d::mesh::Mesh;

    use super::super::fixture::frame;
    use super::super::{Placement, SetupAnchor, SetupMarker, ViewPreset, m32};
    use super::*;
    use crate::canvas::fixture::Harness;
    use crate::field::ProfileMark;
    use crate::field::vectors::{VectorLayer, VectorPaint};

    /// A board of 20 mm that hides what is below it.
    fn scene() -> Arc<Scene3dData> {
        let mut data = Scene3dData::default();
        let mut mesh = Mesh::new("board_faces", 0);
        mesh.prism(
            &[vec![
                [-10.0, -10.0],
                [10.0, -10.0],
                [10.0, 10.0],
                [-10.0, 10.0],
            ]],
            -1.0,
            0.0,
        );
        data.push(&mesh, &[], m32(&IDENTITY), None);
        Arc::new(data)
    }

    fn scale() -> ColorScale {
        ColorScale::linear(0.0, 10.0).unwrap()
    }

    fn values_on(scene: &Scene3dData, plane: Plane) -> Arc<FieldPlane> {
        let grid = Grid2::over(&plane, [-9.0; 2], [9.0; 2], [3, 3], |p| {
            Reading::Value((p[0] + 10.0) as f32 / 3.0)
        });
        let grid = Arc::new(grid.unwrap());
        Arc::new(FieldPlane::grid(scene, FieldInfo::default(), scale(), &grid).unwrap())
    }

    /// PV-FIELD-25.6
    #[test]
    fn of_two_planes_that_close_an_opening_one_is_compared_by_depth() {
        let data = scene();
        let across = |n: V3| Plane::across([0.0; 3], n).unwrap();
        let (x, y) = (across([1.0, 0.0, 0.0]), across([0.0, 1.0, 0.0]));
        let mut view = Scene3dView::new(Arc::clone(&data));
        let planes = [x, y, x].map(|p| values_on(&data, p));
        view.set_field_planes(planes.to_vec());
        view.picture.cuts.frame.clip = Some(Clip::new(x).and(y));
        let (frame, shown) = (view.field_frame(1.0), view.filter());
        let first = |eye: [f32; 3]| {
            let draws = frame.draws(&data, &shown, eye);
            draws.iter().map(|d| d.first).collect::<Vec<_>>()
        };
        // Two in one plane are painted over each other, the one in the other plane is not.
        assert_eq!(first([5.0, 5.0, 3.0]), [true, true, false]);
        assert_eq!(first([-5.0, 5.0, 3.0]), [true, false, false]);
        assert_eq!(first([-5.0, -5.0, 3.0]), [false; 3]);
    }

    /// PV-FIELD-5.4, PV-FIELD-5.6
    #[test]
    fn the_surfaces_of_a_frame_are_listed_once_for_all_points() {
        let data = scene();
        let mut view = Scene3dView::new(Arc::clone(&data));
        view.camera.preset(ViewPreset::Top);
        let level = Plane::across([0.0, 0.0, 2.0], [0.0, 0.0, 1.0]).unwrap();
        let plane = values_on(&data, level);
        view.set_field_planes(vec![Arc::clone(&plane)]);
        // Below the board, so that each is asked for and none is seen.
        let items = (0..50).map(|sample| {
            let at = [0.0, 0.0, -2.0 - 0.01 * sample as f64];
            let (from, vector, magnitude) = (at, [0.0, 0.0, 1.0], 1.0);
            Arrow {
                from,
                vector,
                magnitude,
                sample,
                at,
                shortened: false,
            }
        });
        let arrows = Arrows {
            items: items.collect(),
            ..Arrows::default()
        };
        let (info, key) = (FieldInfo::default(), SnapshotKey::default());
        let paint = VectorPaint::Magnitude(scale());
        let arrows = VectorLayer::arrows(&data, info, key, arrows, paint);
        view.set_vectors(vec![(Arc::new(arrows), key)]);
        let mut harness = Harness::new();
        let mut frame = |view: &mut Scene3dView| {
            let before = LISTS.with(std::cell::Cell::get);
            harness.frame_only(|ui| {
                view.show(ui, &BTreeSet::new());
            });
            LISTS.with(std::cell::Cell::get) - before
        };
        assert_eq!(frame(&mut view), 0, "nothing is asked");
        let at = view.project([0.0, 0.0, -2.0]).unwrap();
        let before = LISTS.with(std::cell::Cell::get);
        assert_eq!(view.vector_at(at), None);
        assert_eq!(LISTS.with(std::cell::Cell::get) - before, 1);

        view.pins = plane
            .hotspots(&data, Extreme::Highest, 5, 1.0)
            .unwrap()
            .into_iter()
            .map(|probe| Pin {
                probe,
                label: String::new(),
            })
            .collect();
        assert_eq!(view.pins.len(), 5);
        view.camera.yaw += 1.0;
        assert_eq!(frame(&mut view), 1);
        assert_eq!(frame(&mut view), 0);

        view.pins.clear();
        let path = [[-5.0, 0.0, 2.0], [5.0, 0.0, 2.0]];
        let profile = plane.profile(&data, &path, Spacing::Count(9)).unwrap();
        view.profile = Some(ProfileMark {
            profile: Arc::new(profile),
            at: Some(4),
        });
        assert_eq!(frame(&mut view), 1);
        assert_eq!(frame(&mut view), 0);

        view.setup = (0..5_u8)
            .map(|i| SetupMarker {
                id: i.to_string(),
                label: String::new(),
                anchor: SetupAnchor::World([f64::from(i), 0.0, 0.0]),
                color: egui::Color32::RED,
                enabled: true,
                selected: false,
            })
            .collect();
        assert_eq!(frame(&mut view), 1);
        assert_eq!(frame(&mut view), 0);
        view.camera.yaw += 1.0;
        assert_eq!(frame(&mut view), 2, "the profile and all markers");
    }

    /// PV-V3D-10.1
    #[test]
    fn a_placement_looks_once_at_what_is_under_the_pointer() {
        let mut view = Scene3dView::new(scene());
        view.camera.preset(ViewPreset::Top);
        view.placement = Some(Placement::Surface);
        let mut harness = Harness::new();
        frame(&mut harness, &mut view);
        let at = view.project([1.0, 2.0, 0.0]).unwrap();
        harness.hover(at.x, at.y);
        let before = LISTS.with(std::cell::Cell::get);
        for _ in 0..3 {
            assert!(frame(&mut harness, &mut view).preview.is_some());
        }
        assert_eq!(LISTS.with(std::cell::Cell::get) - before, 1);
    }
}
