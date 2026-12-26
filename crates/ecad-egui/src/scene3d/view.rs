//! The 3D view: its settings, one frame of it and what is under the pointer.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use ecad_model::layer::Side;
use egui::{Color32, Pos2, Rect, Sense, Ui, pos2};

use super::draw::{Eye, Frame};
use super::layers::{Filter, Looks};
use super::look::{Look, NET_COLOR};
use super::{
    AssemblyEvent, AssemblySettings, Clip, CpuMesh, Hit, LayerVisibility, MeasureEvent,
    MeasureSettings, MeshHighlight, NET_FADE, OrbitCamera, Overlay3d, PlaneEvent, PlaneHandle,
    Projection, Scene3dData, Scene3dLook, SceneContext, ViewCube, cube, cut, edit, fields, gl,
    handle, hover, marks, materials, measure, press, turn, vectors,
};
use crate::assembly::LengthUnit;
use crate::field::vectors::VectorProbe;
use crate::field::{MarkProbe, Pin, Probe, ProfileMark, Surroundings};

/// What happened in the 3D view this frame.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Scene3dEvents {
    /// What was clicked: a component, a body or the board; `Some(None)` for a click on empty space.
    pub clicked: Option<Option<Hit>>,
    /// The same for a double click.
    pub double_clicked: Option<Hit>,
    /// The same under the pointer; none while the pointer drags the view.
    pub hovered: Option<Hit>,
    /// Shift, Ctrl or Cmd held on the click.
    pub additive: bool,
    /// The visible surface under the pointer and what the fields say there
    /// ([`Scene3dView::set_fields`]). Only while there are fields.
    pub probe: Option<Probe>,
    /// The same where the view was clicked.
    pub probe_clicked: Option<Probe>,
    /// The pin that was clicked, by its place in [`Scene3dView::pins`].
    pub pin_clicked: Option<usize>,
    /// The arrow or line under the pointer ([`Scene3dView::set_vectors`]).
    pub vector: Option<VectorProbe>,
    /// The same where the view was clicked.
    pub vector_clicked: Option<VectorProbe>,
    /// The mark of a sample under the pointer ([`Scene3dView::set_sample_marks`]).
    pub mark: Option<MarkProbe>,
    /// What the handles of [`Scene3dView::plane_handle`] did with the plane, in order.
    pub plane: Vec<PlaneEvent>,
    /// What was selected and moved in assembly editing, in order
    /// ([`Scene3dView::set_assembly_editing`]).
    pub assembly: Vec<AssemblyEvent>,
    /// What was picked and measured in Measure mode, in order ([`Scene3dView::set_measuring`]).
    pub measure: Vec<MeasureEvent>,
    /// The marker under the pointer, by its index in the list given to
    /// [`Scene3dView::show_with`]: the last one there, which is on top. A click on a marker is
    /// reported as [`Self::clicked`] too, with what is behind it.
    pub overlay: Option<usize>,
    /// The region under the pointer, while materials are shown ([`Scene3dView::material_view`]).
    pub region_hovered: Option<crate::material::RegionId>,
    /// The region clicked, `Some(None)` for a click beside them all. [`Self::clicked`] has its
    /// component.
    pub region_clicked: Option<Option<crate::material::RegionId>>,
    /// The number of the interface whose contact patch is under the pointer. There is no
    /// [`Self::region_hovered`] then.
    pub interface_hovered: Option<u64>,
    /// The same where the view was clicked.
    pub interface_clicked: Option<u64>,
    /// The board point under the pointer, see [`Scene3dView::board_point_at`].
    pub pointer: Option<(ecad_draw::Pt, Side)>,
    /// A secondary click, for a context menu.
    pub context: Option<SceneContext>,
    /// The view's own response, for a context menu, a tooltip or
    /// [`takes_keys`](crate::takes_keys). `None` only in a value that no view made.
    pub response: Option<egui::Response>,
}

/// Bytes of buffers and textures, as they were given to the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuMemory {
    /// The meshes of the scene, of a highlighted net and of cut faces.
    pub scene: usize,
    /// The samples of fields and planes, and triangles kept apart for them.
    pub fields: usize,
    /// Arrows, lines and marks.
    pub vectors: usize,
}

/// The parts of the scene a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Shown {
    pub(super) components: bool,
    pub(super) board: bool,
    pub(super) copper: bool,
}

impl Shown {
    pub(super) fn has(self, m: &CpuMesh) -> bool {
        if m.is_model() {
            self.components
        } else if m.surface.is_copper() {
            self.copper
        } else {
            self.board
        }
    }
}

/// Bytes that a [`Scene3dView`] has uploaded since it was opened, to see that a change costs what it
/// should. Arrows and lines are not counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Uploads {
    /// Positions and triangles: of the scene, of cut faces and of the surfaces of fields.
    pub geometry: u64,
    /// Samples of fields.
    pub values: u64,
}

/// A point of the view with all that decides what is seen there ([`Scene3dView::pick_key`]).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PickKey {
    at: Pos2,
    rect: Rect,
    camera: OrbitCamera,
    filter: Filter,
    generation: u64,
    /// [`cut::Cuts::serial`].
    cut: u64,
    /// Which materials are shown, if any are.
    materials: Option<u64>,
    /// How often the highlight was changed.
    highlight: u64,
    /// `None` for what is found in the scene as if all of it were solid.
    setting: Option<fields::Setting>,
}

/// The last answer to a question that is asked again in every frame, and what it depends on.
#[derive(Debug)]
pub(crate) struct Remembered<K, T>(Option<(K, T)>);

impl<K, T> Default for Remembered<K, T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K: PartialEq, T: Clone> Remembered<K, T> {
    pub(crate) fn get(&self, key: &K) -> Option<T> {
        let last = self.0.as_ref().filter(|(last, _)| last == key);
        last.map(|(_, answer)| answer.clone())
    }

    /// Keeps an answer in place of the last one, and gives it back.
    pub(crate) fn put(&mut self, key: K, answer: T) -> T {
        self.0 = Some((key, answer.clone()));
        answer
    }

    pub(crate) fn forget(&mut self) {
        self.0 = None;
    }
}

/// An interactive 3D view of a board. Keep it between frames.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches a host binds to checkboxes"
)]
pub struct Scene3dView {
    pub(super) data: Arc<Scene3dData>,
    pub(super) gpu: Arc<Mutex<gl::Gpu>>,
    /// Camera.
    pub camera: OrbitCamera,
    /// What the mouse buttons and the wheel do.
    pub navigation: crate::NavigationScheme,
    /// Show component models and other bodies that are no layer of a board ([`CpuMesh::is_model`]).
    pub show_components: bool,
    /// Show the board without its copper: laminate, mask, paste and silkscreen.
    pub show_board: bool,
    /// Show the copper: lands, tracks, planes, plated holes and highlighted nets.
    pub show_copper: bool,
    /// The layers shown and hidden, of the board and of a highlighted net alike. Changing them
    /// uploads nothing. [`Self::layer_rows`] lists the ones the scene has.
    pub layers: LayerVisibility,
    /// Draw the models and other bodies as the edges of their triangles, seen through, and a board as
    /// the edges of its outline. A highlighted net keeps its faces.
    pub wireframe: bool,
    pub(super) looks: Looks,
    /// Background colour.
    pub background: Color32,
    /// Colour of a highlighted net's copper ([`Self::set_net_overlay`]).
    pub net_color: Color32,
    /// While a net is highlighted, how far everything else fades toward the background:
    /// 0 leaves it as it is, 1 hides it. [`NET_FADE`] by default; hosts may change it.
    pub dim: f32,
    pub(super) net: Option<Arc<Scene3dData>>,
    /// What cuts the scene open. The rest of it, its fields, highlights, wireframe and pins follow,
    /// and picks and probes go through the opening. The camera and the buffers of the scene stay.
    pub clip: Option<Clip>,
    pub(super) cuts: cut::Cuts,
    /// A plane shown as a frame with handles. Dragging them gives [`Scene3dEvents::plane`]; it is the host
    /// that moves the plane, and what else goes with it.
    pub plane_handle: Option<PlaneHandle>,
    pub(super) plane_state: handle::PlaneState,
    pub(super) hand: press::Hand,
    /// The cube in a corner that turns with the view. A click on a side, an edge or a corner turns the camera
    /// there. The axes X, Y and Z are beside it, or arrows when the view is straight at a side. `None` at
    /// first.
    pub view_cube: Option<ViewCube>,
    pub(super) cube: cube::Pointing,
    /// How long a turn of the camera takes, in seconds: by [`Self::view_cube`] and [`Self::glide_to`]. With 0,
    /// or an `animation_time` of 0 in the style, the camera is there at once.
    pub turn_seconds: f32,
    pub(super) turn: turn::Turn,
    /// The unit of the lengths that are written over the scene, and of the step of a drag
    /// ([`LengthStep::Unit`](crate::assembly::LengthStep::Unit)). Poses, values and events are in millimetres whatever it is.
    pub unit: LengthUnit,
    /// Colours, sizes and words of the cube, the handles, the picks and the dimensions.
    pub look: Scene3dLook,
    /// Steps and locks of assembly editing.
    pub assembly: AssemblySettings,
    pub(super) editing: Option<Box<edit::Editing>>,
    /// What Measure mode measures.
    pub measure: MeasureSettings,
    pub(super) measuring: Box<measure::Measuring>,
    pub(super) finder: hover::Finder,
    /// What [`Scene3dEvents::assembly`] of the next frame tells.
    pub(super) assembly_events: Vec<AssemblyEvent>,
    /// How meshes without a field are shown while a field is.
    pub surroundings: Surroundings,
    /// Probes that stay on the picture.
    pub pins: Vec<Pin>,
    /// The samples that stand out ([`FieldLayer::hotspots`](crate::FieldLayer::hotspots)), marked
    /// with a diamond. As with pins, one that something hides is an empty outline, and one on a
    /// hidden layer or in front of the clip is not shown.
    pub hotspots: Vec<Pin>,
    /// A line along which values were read, with the place looked at.
    pub profile: Option<ProfileMark>,
    /// Shows a bar of a round length in the lower right corner. Only a parallel view has one length
    /// for all depths, so in perspective there is none.
    pub scale_bar: bool,
    /// Whether and how the materials given to [`Self::set_materials`] are shown.
    pub material_view: crate::material::MaterialView,
    pub(super) materials: materials::Materials,
    pub(super) highlight: Option<Arc<MeshHighlight>>,
    /// Rises with each change of `highlight`.
    pub(super) highlight_serial: u64,
    pub(super) fields: fields::Fields,
    pub(super) vectors: vectors::Vectors,
    pub(super) not_fitted: Option<Arc<BTreeSet<usize>>>,
    pub(super) fitted: bool,
    pub(super) last: (Rect, [f32; 16]),
    /// The components that the last frame was asked to highlight.
    pub(super) selected: Arc<BTreeSet<usize>>,
    /// What is under a point, so that a resting pointer is picked once.
    last_pick: Remembered<PickKey, Option<Hit>>,
    #[cfg(test)]
    picks: u64,
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "the scene and the GPU state would drown the rest"
)]
impl std::fmt::Debug for Scene3dView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scene3dView")
            .field("camera", &self.camera)
            .field("meshes", &self.data.meshes.len())
            .finish()
    }
}

impl Scene3dView {
    /// A view of `data`.
    pub fn new(data: Arc<Scene3dData>) -> Self {
        Self {
            data,
            gpu: Arc::new(Mutex::new(gl::Gpu::default())),
            camera: OrbitCamera::default(),
            navigation: crate::NavigationScheme::default(),
            show_components: true,
            show_board: true,
            show_copper: true,
            layers: LayerVisibility::default(),
            wireframe: false,
            looks: Looks::default(),
            background: Color32::from_rgb(0x1b, 0x1e, 0x24),
            net_color: NET_COLOR,
            dim: NET_FADE,
            net: None,
            clip: None,
            cuts: cut::Cuts::default(),
            plane_handle: None,
            plane_state: handle::PlaneState::default(),
            hand: press::Hand::default(),
            view_cube: None,
            cube: cube::Pointing::default(),
            turn_seconds: turn::SECONDS,
            turn: turn::Turn::default(),
            unit: LengthUnit::default(),
            look: Scene3dLook::default(),
            assembly: AssemblySettings::default(),
            editing: None,
            measure: MeasureSettings::default(),
            measuring: Box::default(),
            finder: hover::Finder::default(),
            assembly_events: Vec::new(),
            surroundings: Surroundings::default(),
            pins: Vec::new(),
            hotspots: Vec::new(),
            profile: None,
            scale_bar: false,
            material_view: crate::material::MaterialView::default(),
            materials: materials::Materials::default(),
            highlight: None,
            highlight_serial: 0,
            fields: fields::Fields::default(),
            vectors: vectors::Vectors::default(),
            not_fitted: None,
            fitted: false,
            last: (Rect::NOTHING, [0.0; 16]),
            selected: Arc::default(),
            last_pick: Remembered::default(),
            #[cfg(test)]
            picks: 0,
        }
    }

    /// Replaces the scene while retaining the current fit, camera and GL resources.
    /// This is for other geometry: use [`Self::layers`] and [`Self::set_instance_looks`] to show and hide
    /// what is there, [`Self::set_instance_pose`] to move it and [`Self::fit`] to reframe.
    /// Instances are where `data` has them: a host that moved some starts from [`Self::data`]. A drag goes
    /// on when its instance has the same geometry in `data` and is where the drag began or where it was
    /// shown. Otherwise it ends as cancelled ([`AssemblyEvent::Cancelled`]). A selected instance that is gone
    /// is told as [`AssemblyEvent::SelectionGone`].
    pub fn set_data(&mut self, data: Arc<Scene3dData>) {
        let is_other = !Arc::ptr_eq(&self.data, &data);
        self.data = data;
        self.scene_changed();
        if is_other {
            self.scene_replaced();
        }
    }

    /// Forgets what was worked out for the scene as it was.
    fn scene_changed(&mut self) {
        self.materials.scene_changed(&self.data);
        self.instances_moved();
    }

    /// Forgets what depends on where the instances of the scene are.
    pub(super) fn instances_moved(&mut self) {
        self.last_pick.forget();
        self.cuts.scene_changed();
        self.fields.scene_changed();
        self.materials.scene_moved(&self.data);
        self.vectors.changed();
    }

    /// Highlights a net: `overlay` is its copper from [`NetHighlighter`](super::NetHighlighter), drawn over the
    /// board in [`Self::net_color`] while the rest fades by [`Self::dim`]. It follows
    /// [`Self::layers`] like the board. `None` ends the highlight.
    pub fn set_net_overlay(&mut self, overlay: Option<Arc<Scene3dData>>) {
        self.net = overlay;
        self.cuts.scene_changed();
    }

    /// The highlighted net's copper.
    pub fn net_overlay(&self) -> Option<&Arc<Scene3dData>> {
        self.net.as_ref()
    }

    /// The scene shown.
    pub fn data(&self) -> &Arc<Scene3dData> {
        &self.data
    }

    /// Bytes that the view uses on the GPU. Views of one scene in one window share its meshes, and each
    /// counts them. All of it is let go when the view is dropped, by the next
    /// view painted in the same context.
    pub fn gpu_memory(&self) -> GpuMemory {
        self.gpu.lock().map_or_else(
            |_| GpuMemory::default(),
            |g| GpuMemory {
                scene: g.scene_size(),
                fields: g.fields.size(),
                vectors: g.vectors.size(),
            },
        )
    }

    /// The components that are seen as selected in the last frame: of those given to
    /// [`Self::show`], the ones that have a model on a layer that is shown.
    pub fn shown_selection(&self) -> BTreeSet<usize> {
        self.shown_meshes()
            .filter_map(|m| m.component)
            .filter(|part| self.selected.contains(part))
            .collect()
    }

    /// The meshes of [`Self::data`] that the switches and [`Self::layers`] leave shown, wherever
    /// the camera looks.
    pub fn shown_meshes(&self) -> impl Iterator<Item = &CpuMesh> {
        let filter = self.filter();
        self.data.meshes.iter().filter(move |m| filter.has(m))
    }

    /// Whether 3D cannot be drawn on this machine: the shaders need GLSL 1.40 or ES 3.00
    /// (desktop GL 3.1, WebGL 2). Known after the first frame was painted; the view then stays
    /// empty, so show a message instead.
    pub fn unavailable(&self) -> bool {
        self.gpu.lock().is_ok_and(|g| g.is_refused())
    }

    /// Frames the scene on the next frame, without the instances that are hidden.
    pub fn fit(&mut self) {
        self.fitted = false;
    }

    /// Restore an existing camera without refitting on the next frame.
    pub fn restore_camera(&mut self, camera: OrbitCamera) {
        self.turn = turn::Turn::default();
        self.camera = camera;
        self.fitted = true;
    }

    /// Whether the camera is where it is to stay, not about to be fitted.
    pub(crate) fn is_fitted(&self) -> bool {
        self.fitted
    }

    /// What the paints of this view have given to the graphics memory so far.
    pub fn uploads(&self) -> Uploads {
        self.gpu.lock().map_or_else(
            |_| Uploads::default(),
            |g| Uploads {
                geometry: g.uploaded + g.fields.uploaded.geometry,
                values: g.fields.uploaded.values,
            },
        )
    }

    /// Centres on a component.
    /// Centres on a component, from the side it is mounted on.
    /// [`Self::focus_components`] with one component.
    pub fn focus_component(&mut self, c: usize) {
        self.focus_components([c]);
    }

    /// Frames the scene for a viewport's aspect ratio. Without meshes there is nothing to
    /// frame yet, so the scene that follows is.
    pub(super) fn frame(&mut self, aspect: f32) {
        self.fitted = !self.data.meshes.is_empty();
        if self.fitted {
            self.camera.fit_aspect(self.shown_bounds(), aspect);
        }
    }

    /// Colours of this frame. A highlighted net without copper to draw fades the rest too.
    pub(super) fn frame_look(&self) -> Look {
        let dim = self.net.is_some().then_some(self.dim);
        let look = Look {
            wireframe: self.wireframe,
            ..Look::new(self.net_color, self.background, dim)
        };
        look.with_instance(self.tinted_instance(), self.look.accent)
    }

    /// Screen position of a scene point in the last frame, when in front of the camera.
    pub fn project(&self, p: [f32; 3]) -> Option<Pos2> {
        let (rect, m) = self.last;
        let x = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12];
        let y = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13];
        let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
        if w <= 1e-6 {
            return None;
        }
        Some(pos2(
            rect.center().x + x / w * rect.width() / 2.0,
            rect.center().y - y / w * rect.height() / 2.0,
        ))
    }

    /// The matrix of the camera with depths that hold the scene.
    pub(super) fn view_proj(&self, aspect: f32) -> [f32; 16] {
        let (low, high) = self.data.bounds;
        let size = (0..3).fold(1.0, |size: f32, i| size.max(high[i] - low[i]));
        let (near, far) = self.camera.depths(size);
        self.camera
            .view_proj(aspect, self.nearest(near).min(far / 2.0), far)
    }

    /// The near depth of a picture whose camera asks for `near`. Seen from outside, half of the way to
    /// the scene is left out: depths are finest close behind the near plane, and a large board needs them
    /// to tell its print from its mask.
    fn nearest(&self, near: f32) -> f32 {
        let is_parallel = self.camera.projection == Projection::Parallel;
        // Planes with values, arrows and lines may reach far beyond the scene.
        if is_parallel || self.vectors.any() || self.fields.reach_beyond() {
            return near;
        }
        let (eye, forward, _, _) = self.camera.basis();
        let (low, high) = self.data.bounds;
        let along = |k: usize| forward[k] * (if forward[k] > 0.0 { low } else { high }[k] - eye[k]);
        let ahead = along(0) + along(1) + along(2);
        // An empty scene has no box.
        if ahead.is_finite() {
            near.max(ahead / 2.0)
        } else {
            near
        }
    }

    /// What is visible at a point of the view.
    fn pick(&mut self, rect: Rect, filter: &Filter, at: Pos2) -> Option<Hit> {
        if self.shows_materials() {
            return self.hit_of_region(rect, filter, at);
        }
        let key = if self.surroundings == Surroundings::Solid {
            // The next frame of a field changes nothing then.
            self.solid_key(rect, filter, at)
        } else {
            self.pick_key(rect, filter, at)
        };
        if let Some(hit) = self.last_pick.get(&key) {
            return hit;
        }
        #[cfg(test)]
        {
            self.picks += 1;
        }
        let (o, d) = self.ray_at(rect, at);
        let (o, d) = (o.map(f64::from), d.map(f64::from));
        let (frame, data) = (self.field_frame(1.0), Arc::clone(&self.data));
        let hit = frame.pick(&data, filter, self.picker(), o, d);
        self.last_pick.put(key, hit)
    }

    /// What an answer about a point of the view depends on.
    pub(super) fn pick_key(&mut self, rect: Rect, filter: &Filter, at: Pos2) -> PickKey {
        PickKey {
            setting: Some(self.setting()),
            ..self.solid_key(rect, filter, at)
        }
    }

    /// The same for what is found as if all of the scene were solid ([`Self::solid`]).
    pub(super) fn solid_key(&mut self, rect: Rect, filter: &Filter, at: Pos2) -> PickKey {
        PickKey {
            at,
            rect,
            camera: self.camera,
            filter: filter.clone(),
            generation: self.data.generation,
            cut: self.cuts.serial,
            materials: self.material_serial(),
            highlight: self.highlight_serial,
            setting: None,
        }
    }

    /// The ray of a point of the view, which lies in `rect`.
    pub(super) fn ray_at(&self, rect: Rect, at: Pos2) -> ([f32; 3], [f32; 3]) {
        let ndc = [
            (at.x - rect.center().x) / (rect.width() / 2.0),
            (rect.center().y - at.y) / (rect.height() / 2.0),
        ];
        self.camera.ray(ndc, rect.width() / rect.height())
    }

    /// Draws the view filling the available space, highlighting `selected` components.
    pub fn show(&mut self, ui: &mut Ui, selected: &BTreeSet<usize>) -> Scene3dEvents {
        self.show_with(ui, selected, &[])
    }

    /// [`Self::show`] with markers over the scene. Later ones lie over earlier ones.
    pub fn show_with(
        &mut self,
        ui: &mut Ui,
        selected: &BTreeSet<usize>,
        overlays: &[Overlay3d],
    ) -> Scene3dEvents {
        let (rect, whole) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let mut ev = Scene3dEvents {
            response: Some(whole.clone()),
            ..Scene3dEvents::default()
        };
        if rect.width() < 2.0 || rect.height() < 2.0 {
            return ev;
        }
        let mut response = self.click_cube(rect, &whole);
        let aspect = rect.width() / rect.height();
        if !self.fitted {
            self.frame(aspect);
        }
        // Before the turn goes on: the handles are taken where the last picture had them.
        let is_captured = self.hand_input(ui, rect, &response);
        self.align_input(ui);
        ev.plane = std::mem::take(&mut self.plane_state.events);
        self.follow_turn(ui);
        if self.is_turning() {
            // What passes under the pointer is not meant.
            cube::leave(&mut response);
        }
        ev.response = Some(response.clone());
        if response.clicked() {
            response.request_focus();
        }
        if !is_captured {
            // The wheel and a drag move the view also over the cube.
            self.navigate(rect, &whole);
        }
        // Faces and edges are chosen then, and no components.
        let is_choosing = self.is_aligning() || self.is_measuring();
        if (self.cuts).update(self.clip.as_ref(), &self.data, self.net.as_deref()) {
            // The rest of a large scene is cut in the next frames.
            ui.ctx().request_repaint();
        }
        let filter = self.filter();
        // Not while the view turns or moves under the pointer, as in the 2D view.
        if let Some(p) = response.hover_pos()
            && !response.dragged()
            && !is_captured
            && !is_choosing
        {
            ev.hovered = self.pick(rect, &filter, p);
            ev.probe = self.probe(rect, &filter, p);
            ev.vector = self.vector(rect, &filter, p);
            ev.mark = self.mark(rect, &filter, p);
        }
        if let Some(p) = response.interact_pointer_pos()
            && !is_captured
            && !is_choosing
        {
            if response.clicked() {
                ev.clicked = Some(self.pick(rect, &filter, p));
                ev.probe_clicked = self.probe(rect, &filter, p);
                ev.vector_clicked = self.vector(rect, &filter, p);
                ev.additive =
                    ui.input(|i| i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift);
            }
            if response.double_clicked() {
                ev.double_clicked = self.pick(rect, &filter, p);
            }
        }

        let vp = self.view_proj(aspect);
        self.last = (rect, vp);
        self.begin_work(ui.ctx());
        if !is_captured && !is_choosing {
            let pointer = response.hover_pos().filter(|_| !response.dragged());
            let click = (response.interact_pointer_pos()).filter(|_| response.clicked());
            self.material_events(rect, &filter, pointer, click, &mut ev);
        }
        if !is_captured && (self.is_aligning() || !self.is_measuring()) {
            self.edit_pointer(rect, &filter, &response);
        }
        // Also while a part is dragged, so that its dimensions follow it.
        self.sort_out();
        if !is_captured {
            self.measure_pointer(ui, rect, &filter, &response);
        }
        self.end_work(ui.ctx());
        ui.painter().rect_filled(rect, 0.0, self.background);
        if response.clicked()
            && !is_captured
            && !is_choosing
            && let Some(p) = response.interact_pointer_pos()
        {
            ev.pin_clicked = self.pin_at(p, rect, &filter);
        }
        self.selected = Arc::new(selected.clone());
        let fields = self.field_frame(ui.ctx().pixels_per_point());
        let vectors = self.vector_frame(rect, &filter);
        let data = self.data.clone();
        let net = self.net.clone().filter(|n| !n.meshes.is_empty());
        let look = self.frame_look();
        let gpu = self.gpu.clone();
        let selected = Arc::clone(&self.selected);
        let eye = Eye {
            vp,
            at: self.camera.viewpoint(),
            forward: self.camera.basis().1,
        };
        let ctx = ui.ctx().clone();
        let drawn = filter.clone();
        let cb = egui_glow::CallbackFn::new(move |_info, painter| {
            if let Ok(mut g) = gpu.lock() {
                let failed = g.is_refused();
                let before = (g.fields.is_unavailable(), g.vectors.is_unavailable());
                let frame = Frame {
                    data: &data,
                    net: net.as_deref(),
                    look,
                    eye,
                    selected: &selected,
                    filter: &drawn,
                    fields: &fields,
                    vectors: &vectors,
                };
                g.paint(painter.gl(), &frame);
                let after = (g.fields.is_unavailable(), g.vectors.is_unavailable());
                if g.is_refused() != failed || after != before || g.is_waiting() {
                    // Let the host see [`Self::unavailable`] on an idle screen too, and the rest of a
                    // large scene come.
                    ctx.request_repaint();
                }
            }
        });
        ui.painter().add(egui::PaintCallback {
            rect,
            callback: Arc::new(cb),
        });
        self.paint_handle(&ui.painter_at(rect), rect);
        self.paint_profile(&ui.painter_at(rect), &filter);
        self.paint_pins(&ui.painter_at(rect), rect, &filter);
        self.paint_interfaces(&ui.painter_at(rect), &filter);
        self.paint_scale_bar(&ui.painter_at(rect), rect);
        self.paint_editing(&ui.painter_at(rect), rect);
        ev.assembly = std::mem::take(&mut self.assembly_events);
        self.paint_measurements(&ui.painter_at(rect), rect);
        ev.measure = std::mem::take(&mut self.measuring.tool.events);
        let placed: Vec<_> = overlays.iter().map(|o| self.place_overlay(o)).collect();
        let top_at = |p: Pos2| {
            let hit = |o: &Option<marks::Placed>| o.as_ref().is_some_and(|o| o.is_hit(p));
            placed.iter().rposition(hit)
        };
        // A finger is gone from the view in the frame in which its tap ends.
        let tapped = || {
            response
                .interact_pointer_pos()
                .filter(|_| response.clicked())
        };
        if let Some(p) = response.hover_pos().or_else(tapped) {
            ev.overlay = top_at(p);
            ev.pointer = self.board_point_at(p);
        }
        if response.secondary_clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            ev.context = Some(SceneContext {
                point: self.board_point_at(p),
                hit: self.pick(rect, &filter, p),
                overlay: top_at(p),
            });
        }
        let painter = ui.painter_at(rect);
        for (i, (overlay, placed)) in overlays.iter().zip(&placed).enumerate() {
            if let Some(placed) = placed {
                placed.paint(&painter, overlay, ev.overlay == Some(i));
            }
        }
        self.paint_cube(ui, rect);
        ev
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::fixture::Harness;
    use crate::scene3d::data::tests::mesh;
    use crate::scene3d::{Surface, ViewPreset, m32};
    use pcb_scene3d::mesh::Mesh;

    #[test]
    fn replacing_layers_preserves_fit_camera_and_gpu_handle() {
        let original = Arc::new(Scene3dData::default());
        let mut view = Scene3dView::new(original.clone());
        let gpu = view.gpu.clone();
        view.fitted = true;
        view.camera.yaw = 72.0;
        view.camera.distance = 5.0;
        let next = Arc::new(original.filtered(|_| false));
        view.set_data(next.clone());
        assert!(Arc::ptr_eq(&next, view.data()));
        assert!(Arc::ptr_eq(&gpu, &view.gpu));
        assert!(view.fitted);
        assert!((view.camera.yaw - 72.0).abs() < f32::EPSILON);
        assert!((view.camera.distance - 5.0).abs() < f32::EPSILON);
    }

    /// PV-V3D-4.14
    #[test]
    fn print_is_seen_over_the_mask_on_a_board_of_any_size() {
        // The place of a point in a depth buffer of 24 bits.
        let depth = |m: &[f32; 16], p: [f32; 3]| {
            let row = |r: usize| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
            let z = f64::from(row(2) / row(3));
            ((z * 0.5 + 0.5) * f64::from((1_u32 << 24) - 1)).round() as i64
        };
        for size in [100.0_f32, 600.0, 1000.0, 2000.0] {
            let half = size / 2.0;
            let mut view = Scene3dView::new(Arc::new(Scene3dData {
                meshes: vec![mesh(None, 0.0)],
                bounds: ([-half, -half, -0.85], [half, half, 0.85]),
                ..Scene3dData::default()
            }));
            view.frame(1.0);
            let m = view.view_proj(1.0);
            let places = (0..2500).map(|i| {
                let at = |v: i32| (v as f32 / 50.0 - 0.5) * size + 0.0137;
                [at(i % 50), at(i / 50)]
            });
            let hidden =
                places.filter(|[x, y]| depth(&m, [*x, *y, 0.841]) > depth(&m, [*x, *y, 0.835]));
            assert_eq!(hidden.count(), 0, "{size} mm");
            // Close to a part, or inside a housing, nothing is cut away.
            let (near, _) = view.camera.depths(size);
            view.camera.distance = 1.0;
            view.camera.target = [0.0; 3];
            let (closer, _) = view.camera.depths(size);
            assert!(closer < near && view.nearest(closer) <= 1.0, "{size} mm");
        }
    }

    #[test]
    fn a_view_whose_shaders_do_not_build_is_unavailable() {
        let view = Scene3dView::new(Arc::default());
        assert!(!view.unavailable());
        // What the paint callback leaves behind.
        view.gpu.lock().unwrap().refuse();
        assert!(view.unavailable());
    }

    #[test]
    fn the_copper_shows_without_the_board() {
        let board = |surface| CpuMesh {
            surface,
            ..mesh(None, 0.0)
        };
        let copper = [Surface::Copper, Surface::Gold, Surface::Tin].map(board);
        let rest = [
            Surface::Laminate,
            Surface::FlexLaminate,
            Surface::Mask,
            Surface::CoveredCopper,
            Surface::Silkscreen,
            Surface::SolderPaste,
        ]
        .map(board);
        // A model with a copper colour is still a component.
        let part = CpuMesh {
            surface: Surface::Copper,
            ..mesh(Some(1), 0.0)
        };
        for (components, board, copper_shown) in [
            (true, false, true),
            (false, true, false),
            (false, false, true),
        ] {
            let shown = Shown {
                components,
                board,
                copper: copper_shown,
            };
            assert!(copper.iter().all(|m| shown.has(m) == copper_shown));
            assert!(rest.iter().all(|m| shown.has(m) == board));
            assert_eq!(shown.has(&part), components);
        }
    }

    /// A square board with part 1 above its left half and part 2 below its right half.
    fn scene() -> Arc<Scene3dData> {
        let identity = m32(&pcb_scene3d::math::IDENTITY);
        let mut data = Scene3dData::default();
        for (name, x, half, z, part) in [
            ("board_faces", 0.0, 10.0, 0.0f64, None),
            ("above", -5.0, 2.0, 1.0, Some(1)),
            ("below", 5.0, 2.0, -1.0, Some(2)),
        ] {
            let mut m = Mesh::new(name, 0);
            let at = |dx: f64, dy: f64| [x + dx * half, dy * half, z];
            m.triangle(at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0));
            m.triangle(at(-1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0));
            data.push(&m, &[], identity, part);
        }
        Arc::new(data)
    }

    fn part(hit: Option<Hit>) -> Option<usize> {
        hit?.component
    }

    fn frame(h: &mut Harness, view: &mut Scene3dView) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        h.frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    /// A view from the top, and where the middles of parts 1 and 2 are on the screen.
    fn view(h: &mut Harness) -> (Scene3dView, [Pos2; 2]) {
        let mut view = Scene3dView::new(scene());
        view.camera.preset(ViewPreset::Top);
        frame(h, &mut view);
        let at = [[-5.0, 0.3, 1.0], [5.0, 0.3, -1.0]].map(|p| view.project(p).unwrap());
        (view, at)
    }

    #[test]
    fn a_resting_pointer_is_picked_once_and_a_drag_not_at_all() {
        let mut h = Harness::new();
        let (mut view, [above, below]) = view(&mut h);
        h.hover(above.x, above.y);
        for _ in 0..10 {
            assert_eq!(part(frame(&mut h, &mut view).hovered), Some(1));
        }
        assert_eq!(view.picks, 1);
        // A click where the pointer rests takes the answer there is.
        h.click(above.x, above.y);
        assert_eq!(part(frame(&mut h, &mut view).clicked.flatten()), Some(1));
        assert_eq!(view.picks, 1);
        h.hover(below.x, below.y);
        frame(&mut h, &mut view);
        assert_eq!(view.picks, 2, "a moved pointer picks again");
        view.set_data(scene());
        frame(&mut h, &mut view);
        assert_eq!(view.picks, 3, "another scene picks again");

        h.hover(above.x, above.y);
        frame(&mut h, &mut view);
        h.primary(above.x, above.y, true);
        frame(&mut h, &mut view);
        let (before, yaw) = (view.picks, view.camera.yaw);
        for i in 1..5_u8 {
            h.hover(above.x + 10.0 * f32::from(i), above.y);
            assert_eq!(part(frame(&mut h, &mut view).hovered), None);
        }
        assert!(
            (view.camera.yaw - yaw).abs() > 1.0,
            "the drag turns the view"
        );
        assert_eq!(view.picks, before);
    }

    #[test]
    fn a_part_seen_through_a_hidden_board_is_hovered_and_clicked() {
        let mut h = Harness::new();
        let (mut view, [_, below]) = view(&mut h);
        h.hover(below.x, below.y);
        assert_eq!(
            part(frame(&mut h, &mut view).hovered),
            None,
            "behind the board"
        );
        view.show_board = false;
        assert_eq!(part(frame(&mut h, &mut view).hovered), Some(2));
        h.click(below.x, below.y);
        assert_eq!(part(frame(&mut h, &mut view).clicked.flatten()), Some(2));
        view.show_board = true;
        assert_eq!(part(frame(&mut h, &mut view).hovered), None);
    }
}
