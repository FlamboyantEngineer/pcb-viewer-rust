//! The 3D view: its settings, one frame of it and what is under the pointer.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use ecad_field::V3;
use ecad_model::Board;
use ecad_model::board::NetId;
use ecad_model::layer::Side;
use egui::{Color32, PointerButton, Pos2, Rect, Response, Sense, Ui, pos2};

use super::draw::{Eye, Frame};
use super::highlight::Lit;
use super::look::{Look, NET_COLOR};
use super::painting::Painting;
use super::pointed::{LastLit, Pointed};
use super::tool::Tools;
use super::{
    AssemblyEvent, AssemblySettings, Clip, CpuMesh, Filter, Hit, LayerVisibility, Looks,
    MeasureEvent, MeasureSettings, NET_FADE, NetHighlighter, NetOverlay, OrbitCamera, Overlay3d,
    PlaneEvent, PlaneHandle, Projection, Scene3dData, Scene3dLook, SceneContext, ViewCube, cut,
    fields, gl, marks, materials, setup, turn, vectors,
};
use crate::assembly::LengthUnit;
use crate::field::vectors::VectorProbe;
use crate::field::{MarkProbe, Pin, Probe, ProfileMark, Surroundings};
use crate::navigation::{drop_click_of_drag, let_go_at};
use crate::section::SectionTool;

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
    /// The host ID of the setup marker clicked. No body or field is selected with it.
    pub setup_clicked: Option<String>,
    /// A valid placement under the pointer. Nothing has been added to the scene.
    pub preview: Option<setup::SetupAnchor>,
    /// The placement that was clicked. The host decides whether to keep it.
    pub candidate: Option<setup::SetupAnchor>,
    /// Escape ended placement. There is no candidate in this frame.
    pub cancelled: bool,
    /// Host IDs with no matching geometry, or a point outside the range of the view's numbers.
    pub unresolved: Vec<String>,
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
    pub response: Option<Response>,
}

/// Bytes of buffers and textures, as they were given to the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct GpuMemory {
    /// The meshes of the scene, of a highlighted net and of cut faces.
    pub scene: usize,
    /// The samples of fields and planes, and triangles kept apart for them.
    pub fields: usize,
    /// Arrows, lines and marks.
    pub vectors: usize,
}

/// Bytes that a [`Scene3dView`] has uploaded since it was opened, to see that a change costs what it
/// should. Arrows and lines are not counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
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

/// Whether what the host gives is what it gave before.
pub(super) fn is_same<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    a.map(Arc::as_ptr) == b.map(Arc::as_ptr)
}

/// What the host has given beside the scene, and how the parts of the scene look by it.
#[derive(Default)]
pub(super) struct Given {
    pub looks: Looks,
    pub net: Option<Arc<Scene3dData>>,
    pub not_fitted: Option<Arc<BTreeSet<usize>>>,
    pub highlight: Option<Arc<Lit>>,
    /// Rises with each change of `highlight`.
    pub highlight_serial: u64,
}

/// What is shown on the surfaces of the scene and around it.
#[derive(Default)]
pub(super) struct Values {
    pub fields: fields::Fields,
    pub vectors: vectors::Vectors,
    pub materials: materials::Materials,
}

/// The picture on the screen: how the last frame was drawn and what is known of it.
pub(super) struct Picture {
    /// Whether the camera is where it is to stay, not about to be fitted.
    pub fitted: bool,
    /// Where the view is, and the matrix of its camera.
    pub last: (Rect, [f32; 16]),
    pub cuts: cut::Cuts,
    pub painting: Painting,
    /// What lights up under the pointer.
    pub pointed: Option<Arc<Pointed>>,
    /// The components that the last frame was asked to highlight.
    pub selected: Arc<BTreeSet<usize>>,
    /// What is under a point, so that a resting pointer is picked once.
    pub last_pick: Remembered<PickKey, Option<Hit>>,
    /// The same for the instance that a click hits.
    pub last_instance: Remembered<PickKey, Option<u32>>,
    /// The meshes that were lit last, which a resting pointer lights again.
    pub last_lit: LastLit,
    #[cfg(test)]
    picks: u64,
}

impl Default for Picture {
    fn default() -> Self {
        Self {
            fitted: false,
            last: (Rect::NOTHING, [0.0; 16]),
            cuts: cut::Cuts::default(),
            painting: Painting::default(),
            pointed: None,
            selected: Arc::default(),
            last_pick: Remembered::default(),
            last_instance: Remembered::default(),
            last_lit: LastLit::default(),
            #[cfg(test)]
            picks: 0,
        }
    }
}

/// One frame, once the camera is where it stays.
pub(super) struct Pass<'a> {
    pub ui: &'a Ui,
    pub rect: Rect,
    /// Without what the view cube has.
    pub response: Response,
    /// Whether a handle has the pointer.
    pub is_captured: bool,
    pub filter: Filter,
}

impl Pass<'_> {
    /// Where the pointer is while it drags nothing.
    pub fn resting_at(&self) -> Option<Pos2> {
        (self.response.hover_pos()).filter(|_| !self.response.dragged())
    }

    /// Where the view was clicked in this frame. A finger is gone from it when its tap ends.
    pub fn clicked_at(&self) -> Option<Pos2> {
        let clicked = self.response.clicked();
        clicked.then(|| let_go_at(&self.response, PointerButton::Primary))?
    }
}

/// An interactive 3D view of a board. Keep it between frames.
///
/// One view is shown at one place. Two windows or panes with the same scene have a view each, which is cheap as
/// they share the scene: a drag in a view that is shown twice is cancelled.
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
    /// Background colour.
    pub background: Color32,
    /// Colour of a highlighted net's copper ([`Self::set_net_overlay`]).
    pub net_color: Color32,
    /// While a net is highlighted, how far everything else fades toward the background:
    /// 0 leaves it as it is, 1 hides it. [`NET_FADE`] by default; hosts may change it.
    pub dim: f32,
    /// What cuts the scene open. The rest of it, its fields, highlights, wireframe and pins follow,
    /// and picks and probes go through the opening. The camera and the buffers of the scene stay.
    pub clip: Option<Clip>,
    /// A plane shown as a frame with handles. Dragging them gives [`Scene3dEvents::plane`]; it is the host
    /// that moves the plane, and what else goes with it.
    pub plane_handle: Option<PlaneHandle>,
    /// The cube in a corner that turns with the view. A click on a side, an edge or a corner turns the camera
    /// there. The axes X, Y and Z are beside it, or arrows when the view is straight at a side. `None` at
    /// first.
    pub view_cube: Option<ViewCube>,
    /// How long a turn of the camera takes, in seconds: by [`Self::view_cube`] and [`Self::glide_to`]. With 0,
    /// or an `animation_time` of 0 in the style, the camera is there at once.
    pub turn_seconds: f32,
    /// The unit of the lengths that are written over the scene, and of the step of a drag
    /// ([`LengthStep::Unit`](crate::assembly::LengthStep::Unit)). Poses, values and events are in millimetres whatever it is.
    pub unit: LengthUnit,
    /// Colours, sizes and words of the cube, the handles, the picks and the dimensions.
    pub look: Scene3dLook,
    /// Steps and locks of assembly editing.
    pub assembly: AssemblySettings,
    /// What Measure mode measures.
    pub measure: MeasureSettings,
    /// How meshes without a field are shown while a field is.
    pub surroundings: Surroundings,
    /// Markers supplied by the host, independent of board overlays and field pins.
    pub setup: Vec<setup::SetupMarker>,
    /// Draw and pick selected setup markers through other surfaces, for example a probe
    /// inside a package. Hidden, clipped and unresolved targets still stay hidden.
    pub show_selected_setup_through_parts: bool,
    /// Which geometry clicks propose to the host. Align and Measure take priority.
    /// Clear it to end placement. Escape also clears it.
    pub placement: Option<setup::Placement>,
    /// Light up what a click would select while the pointer is over it, in the hover colour of
    /// [`Self::look`]. On at first. What `placement` would pick lights up in any case.
    pub highlight_hovered: bool,
    /// Probes that stay on the picture.
    pub pins: Vec<Pin>,
    /// The samples that stand out ([`FieldLayer::hotspots`](crate::FieldLayer::hotspots)), marked
    /// with a diamond. As with pins, one that something hides is an empty outline, and one on a
    /// hidden layer or in front of the clip is not shown.
    pub hotspots: Vec<Pin>,
    /// Ways on or around boards, such as the shortest creepage path between two nets. They are drawn over
    /// everything, later ones on top.
    pub routes: Vec<crate::Route>,
    /// A line along which values were read, with the place looked at.
    pub profile: Option<ProfileMark>,
    /// Shows a bar of a round length in the lower right corner. Only a parallel view has one length
    /// for all depths, so in perspective there is none.
    pub scale_bar: bool,
    /// Whether and how the materials given to [`Self::set_materials`] are shown.
    pub material_view: crate::material::MaterialView,
    pub(super) given: Given,
    pub(super) values: Values,
    pub(super) picture: Picture,
    pub(super) tools: Box<Tools>,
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
            background: Color32::from_rgb(0x1b, 0x1e, 0x24),
            net_color: NET_COLOR,
            dim: NET_FADE,
            clip: None,
            plane_handle: None,
            view_cube: None,
            turn_seconds: turn::SECONDS,
            unit: LengthUnit::default(),
            look: Scene3dLook::default(),
            assembly: AssemblySettings::default(),
            measure: MeasureSettings::default(),
            surroundings: Surroundings::default(),
            setup: Vec::new(),
            show_selected_setup_through_parts: false,
            placement: None,
            highlight_hovered: true,
            pins: Vec::new(),
            hotspots: Vec::new(),
            routes: Vec::new(),
            profile: None,
            scale_bar: false,
            material_view: crate::material::MaterialView::default(),
            given: Given::default(),
            values: Values::default(),
            picture: Picture::default(),
            tools: Box::default(),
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
            self.highlight_again();
            self.scene_replaced();
        }
    }

    /// Forgets what was worked out for the scene as it was.
    fn scene_changed(&mut self) {
        self.values.materials.scene_changed(&self.data);
        self.instances_moved();
    }

    /// Forgets what depends on where the instances of the scene are.
    pub(super) fn instances_moved(&mut self) {
        self.picture.last_pick.forget();
        self.picture.last_instance.forget();
        self.picture.last_lit.forget();
        self.picture.cuts.scene_changed();
        self.values.fields.scene_changed();
        self.values.materials.scene_moved(&self.data);
        self.values.vectors.changed();
    }

    /// Highlights a net: `overlay` is its copper from [`NetHighlighter`](super::NetHighlighter), drawn over the
    /// board in [`Self::net_color`] while the rest fades by [`Self::dim`]. It follows
    /// [`Self::layers`] like the board. `None` ends the highlight.
    pub fn set_net_overlay(&mut self, overlay: Option<Arc<Scene3dData>>) {
        // Hosts give it in every frame, and the cut and the picks hold for the same one.
        if !is_same(overlay.as_ref(), self.given.net.as_ref()) {
            self.given.net = overlay;
            self.picture.cuts.scene_changed();
        }
    }

    /// Highlights these nets of `board` with the copper that `highlighter` builds for them, none for an empty set.
    /// Call it in every frame: the copper of a large net comes some frames later, which are asked for here, and
    /// until then what was highlighted stays. [`Self::set_net_overlay`] is for copper of the host.
    pub fn show_nets(
        &mut self,
        ctx: &egui::Context,
        highlighter: &mut NetHighlighter,
        board: &Board,
        nets: &BTreeSet<NetId>,
    ) {
        match highlighter.update(board, nets) {
            NetOverlay::None => self.set_net_overlay(None),
            NetOverlay::Ready(copper) => self.set_net_overlay(Some(copper)),
            NetOverlay::Building { .. } => ctx.request_repaint(),
        }
    }

    /// Cuts the scene where `tool` says, in the middle of a drag too, and gives the plane its handles. Call it in
    /// every frame before the view is shown, and [`SectionTool::follow`] with [`Scene3dEvents::plane`] after. It
    /// takes the place of [`Self::clip`] and [`Self::plane_handle`].
    pub fn set_section(&mut self, tool: &SectionTool) {
        self.clip = tool.clip();
        let plane = tool.shown().filter(|_| tool.has_handles());
        self.plane_handle =
            plane.and_then(|section| section.plane().ok().map(PlaneHandle::turning));
    }

    /// The highlighted net's copper.
    pub fn net_overlay(&self) -> Option<&Arc<Scene3dData>> {
        self.given.net.as_ref()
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
    /// [`Self::show`], the ones with a model that has some opacity on a layer that is shown.
    pub fn shown_selection(&self) -> BTreeSet<usize> {
        self.shown_meshes()
            .filter(|m| m.has_pixels())
            .filter_map(|m| m.component)
            .filter(|part| self.picture.selected.contains(part))
            .collect()
    }

    /// The meshes of [`Self::data`] that the switches and [`Self::layers`] leave shown, wherever
    /// the camera looks.
    pub fn shown_meshes(&self) -> impl Iterator<Item = &CpuMesh> {
        let filter = self.filter();
        self.data.meshes.iter().filter(move |m| filter.has(m))
    }

    /// Frames the scene on the next frame, without the instances that are hidden. Those that the pointer goes
    /// through ([`InstanceLook::pickable`](super::InstanceLook::pickable)) are only there for the others, and count when there is nothing else.
    pub fn fit(&mut self) {
        self.picture.fitted = false;
    }

    /// Restore an existing camera without refitting on the next frame.
    pub fn restore_camera(&mut self, camera: OrbitCamera) {
        self.tools.turn = turn::Turn::default();
        self.camera = camera;
        self.picture.fitted = true;
    }

    /// Whether the camera is where it is to stay, not about to be fitted.
    pub(crate) fn is_fitted(&self) -> bool {
        self.picture.fitted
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

    /// Centres on a component, from the side it is mounted on.
    /// [`Self::focus_components`] with one component.
    pub fn focus_component(&mut self, c: usize) {
        self.focus_components([c]);
    }

    /// Frames the scene for a viewport's aspect ratio. Without meshes there is nothing to
    /// frame yet, so the scene that follows is.
    pub(super) fn frame(&mut self, aspect: f32) {
        self.picture.fitted = !self.data.meshes.is_empty();
        if self.picture.fitted {
            self.camera.fit_aspect(self.shown_bounds(), aspect);
        }
    }

    /// Colours of this frame. A highlighted net without copper to draw fades the rest too.
    pub(super) fn frame_look(&self) -> Look {
        let dim = self.given.net.is_some().then_some(self.dim);
        let look = Look {
            wireframe: self.wireframe,
            selected: self.look.selected,
            ..Look::new(self.net_color, self.background, dim)
        };
        look.with_instance(self.tinted_instance(), self.look.accent)
    }

    /// Screen position of a scene point in the last frame, when in front of the camera.
    pub fn project(&self, p: [f32; 3]) -> Option<Pos2> {
        self.projected(p).map(|(at, _)| at)
    }

    /// [`Self::project`] for a point in the numbers of geometry.
    pub(super) fn seen(&self, p: V3) -> Option<Pos2> {
        self.project(p.map(|v| v as f32))
    }

    /// The same with the depth of the point.
    pub(super) fn projected(&self, p: [f32; 3]) -> Option<(Pos2, f32)> {
        let (rect, m) = self.picture.last;
        let x = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12];
        let y = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13];
        let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
        if w <= 1e-6 {
            return None;
        }
        let at = pos2(
            rect.center().x + x / w * rect.width() / 2.0,
            rect.center().y - y / w * rect.height() / 2.0,
        );
        Some((at, w))
    }

    /// The rectangle of the last frame and what is shown of the scene, for a question about a point of the
    /// screen. `None` for a point outside of it.
    pub(super) fn last_at(&self, at: Pos2) -> Option<(Rect, Filter)> {
        let (rect, _) = self.picture.last;
        rect.contains(at).then(|| (rect, self.filter()))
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
        if is_parallel || self.values.vectors.any() || self.values.fields.reach_beyond() {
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
        if let Some(hit) = self.picture.last_pick.get(&key) {
            return hit;
        }
        #[cfg(test)]
        {
            self.picture.picks += 1;
        }
        let (o, d) = self.ray_at(rect, at);
        let (o, d) = (o.map(f64::from), d.map(f64::from));
        let (frame, data) = (self.field_frame(1.0), Arc::clone(&self.data));
        let hit = frame.pick(&data, filter, self.picker(), o, d);
        self.picture.last_pick.put(key, hit)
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
            generation: self.data.generation(),
            cut: self.picture.cuts.serial,
            materials: self.material_serial(),
            highlight: self.given.highlight_serial,
            setting: None,
        }
    }

    /// The ray of a point of the screen as the view was last shown: where it begins and its direction, of
    /// length 1. `None` before the view was shown and outside of it. [`ecad_scene::ray_box`] tells whether it
    /// meets a box.
    pub fn ray(&self, at: Pos2) -> Option<([f32; 3], [f32; 3])> {
        let rect = self.picture.last.0;
        (rect.is_positive() && rect.contains(at)).then(|| self.ray_at(rect, at))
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
        let (rect, mut whole) =
            ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        drop_click_of_drag(&mut whole);
        let mut ev = Scene3dEvents::default();
        if rect.width() < 2.0 || rect.height() < 2.0 {
            ev.response = Some(whole);
            return ev;
        }
        let placing = self.placement.is_some();
        let (response, is_captured) = self.input(ui, &whole);
        ev.cancelled = placing && self.placement.is_none();
        let pass = Pass {
            ui,
            rect,
            response,
            is_captured,
            filter: self.filter(),
        };
        if *self.picture.selected != *selected {
            self.picture.selected = Arc::new(selected.clone());
        }
        let mut markers = setup::Markers::default();
        let overlays = self.pointer(&pass, overlays, &mut ev, &mut markers);
        self.paint(&pass, &overlays, ev.overlay, &markers);
        ev.plane = std::mem::take(&mut self.tools.plane_state.events);
        ev.assembly = std::mem::take(&mut self.tools.editor.events);
        ev.measure = self.tools.measuring.dimensions.take_events();
        ev.response = Some(pass.response);
        ev
    }

    /// What is under the pointer, and what a click there does. Returns where the overlays are.
    fn pointer<'a>(
        &mut self,
        pass: &Pass<'_>,
        overlays: &'a [Overlay3d],
        ev: &mut Scene3dEvents,
        markers: &mut setup::Markers,
    ) -> Vec<Option<(&'a Overlay3d, marks::Placed)>> {
        if (self.picture.cuts).update(self.clip.as_ref(), &self.data, self.given.net.as_deref()) {
            // The rest of a large scene is cut in the next frames.
            pass.ui.ctx().request_repaint();
        }
        self.picture.last = (pass.rect, self.view_proj(pass.rect.aspect_ratio()));
        self.begin_work(pass.ui.ctx());
        self.picture.pointed = None;
        let taken = self.setup_pointer(pass, markers, ev);
        if !taken && !pass.is_captured && !self.is_choosing() {
            self.scene_pointer(pass, ev);
            self.picture.pointed = self.pointed_part(pass, ev);
        }
        self.tool_pointer(pass, taken);
        self.end_work(pass.ui.ctx());
        let placed = overlays.iter().map(|o| Some((o, self.place_overlay(o)?)));
        let placed: Vec<_> = placed.collect();
        self.marker_pointer(pass, &placed, ev);
        placed
    }

    /// What of the scene is under the pointer and clicked. Not while the view turns or moves under the
    /// pointer, as in the 2D view.
    fn scene_pointer(&mut self, pass: &Pass<'_>, ev: &mut Scene3dEvents) {
        let (rect, filter, response) = (pass.rect, &pass.filter, &pass.response);
        let (resting, clicked) = (pass.resting_at(), pass.clicked_at());
        if let Some(p) = resting {
            ev.hovered = self.pick(rect, filter, p);
            ev.probe = self.probe(rect, filter, p);
            ev.vector = self.vector(rect, filter, p);
            ev.mark = self.mark(rect, filter, p);
        }
        if let Some(p) = clicked {
            ev.clicked = Some(self.pick(rect, filter, p));
            ev.probe_clicked = self.probe(rect, filter, p);
            ev.vector_clicked = self.vector(rect, filter, p);
            ev.additive =
                (pass.ui).input(|i| i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift);
            ev.pin_clicked = self.pin_at(p, rect, filter);
        }
        if let Some(p) = clicked
            && response.double_clicked()
        {
            ev.double_clicked = self.pick(rect, filter, p);
        }
        self.material_events(rect, filter, resting, clicked, ev);
    }

    /// Which overlay and which place of the board is under the pointer, whatever tool is on.
    fn marker_pointer(
        &mut self,
        pass: &Pass<'_>,
        overlays: &[Option<(&Overlay3d, marks::Placed)>],
        ev: &mut Scene3dEvents,
    ) {
        let response = &pass.response;
        let top_at = |p: Pos2| {
            let mut hit = overlays.iter();
            hit.rposition(|o| o.as_ref().is_some_and(|(_, placed)| placed.is_hit(p)))
        };
        if let Some(p) = response.hover_pos().or(pass.clicked_at()) {
            ev.overlay = top_at(p);
            ev.pointer = self.board_point_at(p);
        }
        if response.secondary_clicked()
            && let Some(p) = let_go_at(&pass.response, PointerButton::Secondary)
        {
            ev.context = Some(SceneContext {
                point: self.board_point_at(p),
                hit: self.pick(pass.rect, &pass.filter, p),
                overlay: top_at(p),
            });
        }
    }

    /// Draws the scene and over it what each part has, the last on top.
    fn paint(
        &mut self,
        pass: &Pass<'_>,
        overlays: &[Option<(&Overlay3d, marks::Placed)>],
        pointed: Option<usize>,
        markers: &setup::Markers,
    ) {
        let (rect, filter) = (pass.rect, &pass.filter);
        self.paint_scene(pass);
        let painter = pass.ui.painter_at(rect);
        self.paint_handle(&painter, rect);
        self.paint_profile(&painter, filter);
        self.paint_pins(&painter, rect, filter);
        self.paint_interfaces(&painter, filter);
        self.paint_scale_bar(&painter, rect);
        self.paint_editing(&painter, rect);
        self.paint_routes(&painter);
        self.paint_measurements(&painter, rect);
        for (i, overlay) in overlays.iter().enumerate() {
            if let Some((overlay, placed)) = overlay {
                placed.paint(&painter, overlay, pointed == Some(i));
            }
        }
        self.paint_setup(pass, markers);
        self.paint_cube(pass.ui, rect);
        self.paint_unavailable(&painter, rect);
    }

    /// Hands the scene to OpenGL, which draws it when egui comes to it.
    fn paint_scene(&mut self, pass: &Pass<'_>) {
        let (ui, rect, filter) = (pass.ui, pass.rect, pass.filter.clone());
        ui.painter().rect_filled(rect, 0.0, self.background);
        let fields = self.field_frame(ui.ctx().pixels_per_point());
        let vectors = self.vector_frame(rect, &filter);
        let data = self.data.clone();
        let net = self.given.net.clone().filter(|n| !n.meshes.is_empty());
        let look = self.frame_look();
        let gpu = self.gpu.clone();
        let selected = Arc::clone(&self.picture.selected);
        let eye = Eye {
            vp: self.picture.last.1,
            at: self.camera.viewpoint(),
            forward: self.camera.basis().1,
            height: rect.height() * ui.ctx().pixels_per_point(),
        };
        let ctx = ui.ctx().clone();
        let is_run = self.hand_over(ui, rect);
        let cb = egui_glow::CallbackFn::new(move |info, painter| {
            is_run();
            if let Ok(mut g) = gpu.lock() {
                let failed = g.is_refused();
                let before = (g.fields.is_unavailable(), g.vectors.is_unavailable());
                let frame = Frame {
                    data: &data,
                    net: net.as_deref(),
                    look,
                    eye,
                    selected: &selected,
                    filter: &filter,
                    fields: &fields,
                    vectors: &vectors,
                };
                g.paint(painter.gl(), &info.viewport_in_pixels(), &frame);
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::fixture::Harness;
    use crate::scene3d::fixture::{self, frame, mesh};
    use crate::scene3d::{Shown, Surface, ViewPreset, m32};
    use pcb_scene3d::mesh::Mesh;

    #[test]
    fn replacing_layers_preserves_fit_camera_and_gpu_handle() {
        let original = Arc::new(Scene3dData::default());
        let mut view = Scene3dView::new(original.clone());
        let gpu = view.gpu.clone();
        view.picture.fitted = true;
        view.camera.yaw = 72.0;
        view.camera.distance = 5.0;
        let next = Arc::new(original.filtered(|_| false));
        view.set_data(next.clone());
        assert!(Arc::ptr_eq(&next, view.data()));
        assert!(Arc::ptr_eq(&gpu, &view.gpu));
        assert!(view.picture.fitted);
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
            let mut view = Scene3dView::new(Arc::new(fixture::scene(
                vec![mesh(None, 0.0)],
                ([-half, -half, -0.85], [half, half, 0.85]),
            )));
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

    /// A cube of 2 mm around the origin.
    fn block() -> Scene3dData {
        let body = Mesh::block("block", [-1.0; 3], [1.0; 3]);
        let paint = pcb_scene3d::Material::from_srgb_f32("ink", [0.8; 4], 0.4, 0.2);
        Scene3dData::from_meshes([(body, paint)])
    }

    fn part(hit: Option<Hit>) -> Option<usize> {
        hit?.component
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
        assert_eq!(view.picture.picks, 1);
        // A click where the pointer rests takes the answer there is.
        h.click(above.x, above.y);
        assert_eq!(part(frame(&mut h, &mut view).clicked.flatten()), Some(1));
        assert_eq!(view.picture.picks, 1);
        h.hover(below.x, below.y);
        frame(&mut h, &mut view);
        assert_eq!(view.picture.picks, 2, "a moved pointer picks again");
        view.set_data(scene());
        frame(&mut h, &mut view);
        assert_eq!(view.picture.picks, 3, "another scene picks again");

        h.hover(above.x, above.y);
        frame(&mut h, &mut view);
        h.primary(above.x, above.y, true);
        frame(&mut h, &mut view);
        let (before, yaw) = (view.picture.picks, view.camera.yaw);
        for i in 1..5_u8 {
            h.hover(above.x + 10.0 * f32::from(i), above.y);
            assert_eq!(part(frame(&mut h, &mut view).hovered), None);
        }
        assert!(
            (view.camera.yaw - yaw).abs() > 1.0,
            "the drag turns the view"
        );
        assert_eq!(view.picture.picks, before);
    }

    #[test]
    fn a_net_that_is_given_in_every_frame_keeps_the_cut_and_the_picks() {
        let mut h = Harness::new();
        let mut view = Scene3dView::new(Arc::new(block()));
        view.camera.preset(ViewPreset::Top);
        let across = ecad_field::Plane::across([0.0; 3], [0.0, 0.0, 1.0]);
        view.clip = Some(Clip::new(across.unwrap()));
        frame(&mut h, &mut view);
        assert_eq!(view.picture.cuts.frame.caps.len(), 1);
        let at = view.project([0.5, 0.2, 0.0]).unwrap();
        h.hover(at.x, at.y);
        for net in [None, Some(Arc::new(block()))] {
            view.set_net_overlay(net.clone());
            frame(&mut h, &mut view);
            let before = (view.picture.picks, view.picture.cuts.serial);
            for _ in 0..3 {
                view.set_net_overlay(net.clone());
                assert!(frame(&mut h, &mut view).hovered.is_some());
            }
            assert_eq!((view.picture.picks, view.picture.cuts.serial), before);
        }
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
