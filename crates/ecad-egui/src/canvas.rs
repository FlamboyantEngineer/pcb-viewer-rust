//! An interactive view of a [`Drawing`]: pan, zoom, layer visibility, picking, selection and
//! net highlighting, with overlays for review markers.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use ecad_draw::board::RatsnestLines;
use ecad_draw::emphasis::{is_area, net_coats};
use ecad_draw::tess::Mesh2;
use ecad_draw::{
    Bounds, DrawLayer, Drawing, Grid, Item, ItemBounds, Owner, OwnerKinds, Prim, Pt, Rgba, TextFont,
};
use ecad_model::geometry::{HAlign, VAlign};
use egui::epaint::{Mesh, TextShape, Vertex};
use egui::{
    Align2, Color32, FontId, InputState, PointerButton, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use crate::assembly::LengthUnit;
use crate::camera::Camera2d;
use crate::navigation::{self, Motion, ViewKind};
pub use crate::navigation::{Gestures, NavigationScheme};
use crate::route::Route;
use crate::scene3d::Remembered;

mod field;
mod framing;
pub(crate) mod gpu;
mod labels;
mod look;
mod net;
mod overlay;
#[cfg(feature = "images")]
mod picture;
mod prepare;
mod ratsnest;
mod ruler;
mod selection;
mod side;
mod state;
mod vectors;
pub use framing::FitArea;
pub use labels::ViewPadLabels;
pub use look::DrawingLook;
pub use overlay::{Overlay, OverlayKind, OverlayLook};
pub use ruler::{Dimension, KeptDimensions, Ruler, RulerPrompt, RulerState};
pub use selection::SelectionLook;
pub use state::ViewState;

pub use net::{LayerStyle, NET_DIM};
use net::{NetCache, Tint};

/// Length of each arm of the cross at [`DrawingView::origin`], in screen points.
const ORIGIN_ARM: f32 = 10.0;
/// Opacity of a sheet's artwork that is not selected under [`Highlight::dim_others`].
const SHEET_DIM: f32 = 0.35;
/// From this many copper layers on [`GpuLayers::Auto`] leaves the layers to the CPU.
const MANY_COPPER_LAYERS: usize = 6;
/// The strong lines of a grid that has no colour of its own, on white paper.
const GRID_INK: Rgba = Rgba([92, 99, 112, 38]);
/// Opacity of the other lines of a grid, as a share of that.
const GRID_FINE: f32 = 0.45;
/// Boxes a [`BoxList`] tests one by one; past this many it answers by their common box, so
/// that a sheet with many items is not compared pair by pair.
const MAX_BOXES: usize = 1024;
/// Device-pixel em of the middle rung of the text layout ladder ([`DrawingView::text_shape`]).
const TEXT_RUNG_BASE: f32 = 10.0;

/// What the camera does once the view has a rectangle; the last request wins.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pending {
    Nothing,
    /// Fit the drawing.
    Fit,
    /// [`DrawingView::fit_to`].
    Area(Bounds),
    /// Fit, then [`DrawingView::focus`].
    Focus(Bounds),
    /// Fit, then [`DrawingView::set_zoom_factor`].
    Factor(f32),
}

/// Which layers a view keeps on the GPU ([`DrawingView::set_gpu`]). `false` is `Off` and `true` is `On`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum GpuLayers {
    /// None: egui gets their triangles.
    #[default]
    Off,
    /// All of them.
    On,
    /// All of them on a board with fewer than six copper layers, shown or hidden. Each costs a pass over the
    /// whole view in every frame, which many graphics processors cannot do smoothly for more, and the CPU
    /// merges the copper of a layer only once.
    Auto,
}

impl From<bool> for GpuLayers {
    fn from(on: bool) -> Self {
        if on { Self::On } else { Self::Off }
    }
}

/// Boxes to test others against (see [`MAX_BOXES`]).
struct BoxList {
    union: Bounds,
    boxes: Vec<Bounds>,
}

impl BoxList {
    fn new() -> Self {
        Self {
            union: Bounds::EMPTY,
            boxes: Vec::new(),
        }
    }

    fn push(&mut self, b: Bounds) {
        self.union.union(&b);
        if self.boxes.len() <= MAX_BOXES {
            self.boxes.push(b);
        }
    }

    /// Whether `b` meets one of the boxes; may also say so when there are very many.
    fn meets(&self, b: &Bounds) -> bool {
        self.union.intersects(b)
            && (self.boxes.len() > MAX_BOXES || self.boxes.iter().any(|o| o.intersects(b)))
    }
}

fn is_stroke_text(it: &Item) -> bool {
    matches!(
        it.prim,
        Prim::Text {
            font: TextFont::Stroke,
            ..
        }
    )
}

/// What the view should emphasise.
#[derive(Debug, Clone, Default)]
pub struct Highlight {
    /// Selected owners, drawn in the selection colour.
    pub selected: BTreeSet<Owner>,
    /// Board nets to highlight. Their tracks, pads, vias and zones keep their layer colours
    /// and everything else is drawn at [`NET_DIM`] brightness (see [`LayerStyle`]), whatever `dim_others` says
    /// (`dim_others: true` is the usual pairing). Empty highlights no net.
    pub nets: BTreeSet<usize>,
    /// Dim everything that is not selected or on the net.
    pub dim_others: bool,
}

/// A finished selection box. In many programs one drawn to the right takes only what lies wholly inside:
///
/// ```
/// # let drawing = ecad_draw::board::board_drawing(&Default::default(), &Default::default());
/// # let mut view = ecad_egui::DrawingView::new(drawing.into());
/// # let events = ecad_egui::ViewEvents::default();
/// let mut boxed = events.boxed.unwrap_or_default();
/// if let Some(area) = events.box_area.filter(|area| !area.to_left) {
///     let drawing = view.drawing().clone();
///     let inside = drawing.enclosed_in(view.owner_bounds(), &area.bounds);
///     boxed.retain(|owner| inside.contains(owner));
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct BoxArea {
    /// The box in the drawing.
    pub bounds: Bounds,
    /// Whether it ended to the left of where it began, on the screen.
    pub to_left: bool,
}

/// What happened in the view this frame.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ViewEvents {
    /// Owners under the pointer at a click, most specific first. Empty when the click hit
    /// nothing.
    pub clicked: Option<Vec<Owner>>,
    /// Owners under the pointer at a double click.
    pub double_clicked: Option<Vec<Owner>>,
    /// Owners that a finished selection box touches.
    pub boxed: Option<Vec<Owner>>,
    /// The box itself, whenever there is [`boxed`](Self::boxed).
    pub box_area: Option<BoxArea>,
    /// Owner under the pointer: the first of those that a click there would report.
    pub hovered: Option<Owner>,
    /// World point under the pointer.
    pub pointer: Option<Pt>,
    /// World point of a secondary click (for context menus).
    pub context: Option<(Pt, Vec<Owner>)>,
    /// The overlay under the pointer or at the click, as an index into the overlays given to
    /// [`DrawingView::show`]: of several the last, which is drawn on top. What lies under it is
    /// still reported in the other fields.
    pub overlay: Option<usize>,
    /// The overlay at a secondary click.
    pub context_overlay: Option<usize>,
    /// Whether Shift, Ctrl or Cmd was held on the click or box release (add to selection).
    pub additive: bool,
    /// What the fields say under the pointer ([`DrawingView::set_fields`]).
    pub probe: Option<crate::field::Probe>,
    /// The same where the view was clicked.
    pub probe_clicked: Option<crate::field::Probe>,
    /// The arrow or line under the pointer ([`DrawingView::set_vectors`]).
    pub vector: Option<crate::field::vectors::VectorProbe>,
    /// The same where the view was clicked.
    pub vector_clicked: Option<crate::field::vectors::VectorProbe>,
    /// The dimension that a click completed while measuring ([`DrawingView::set_measuring`]), by its number in
    /// [`DrawingView::dimensions`].
    pub measured: Option<u64>,
    /// The view's own response, for a context menu, a tooltip or
    /// [`takes_keys`](crate::takes_keys). `None` only in a value that no view made.
    pub response: Option<Response>,
}

/// A world-space mesh with its vertex colours converted to egui's once.
struct Tess {
    mesh: Mesh2,
    colors: Vec<Color32>,
}

impl From<Mesh2> for Tess {
    fn from(mesh: Mesh2) -> Self {
        let colors = mesh.colors.iter().map(|c| c32(*c)).collect();
        Self { mesh, colors }
    }
}

/// World point bits, tolerance bits, visibility key and pickable owners of a hover query.
type HoverKey = ([u32; 2], u32, u64, OwnerKinds);

struct LayerMesh {
    batches: Vec<Batch>,
    /// The coats of highlighted nets, made the first time each net is shown.
    nets: NetCache,
}

/// A stretch of vector artwork followed by any pictures at this point in the
/// paint order. Keeps indexing the original layer for picking and highlighting.
struct Batch {
    /// The layer's items in this batch.
    items: std::ops::Range<usize>,
    mesh: Tess,
    /// Stroke-font text of the layer, tessellated with its true pen width.
    text_mesh: Tess,
    /// The same text as polylines, for drawing it with a pen of at least one pixel.
    texts: Vec<TextLines>,
    /// Thinnest pen among `texts`.
    min_pen: f32,
    /// Items that become hairlines when thinner than a pixel: strokes of two or more points
    /// and outlined circles, in drawing order.
    lines: Vec<usize>,
    /// Thinnest width among `lines`.
    min_line: f32,
    /// Outline-font text items, in drawing order.
    outline_texts: Vec<usize>,
    /// Embedded images, in drawing order. With the `images` feature each is decoded once
    /// and drawn as a texture; without it, or when it cannot be decoded, it is drawn as a
    /// framed placeholder naming its type, so the picture's place stays visible.
    images: Vec<usize>,
    /// With [`DrawingView::set_gpu`]: the layer's artwork kept on the GPU, in place of
    /// `mesh` (left empty), unmerged even on a layer drawn as one coat.
    gpu: Option<Arc<gpu::GpuMesh>>,
    /// With [`DrawingView::set_gpu`]: the stroke-font text of a layer not drawn as one coat,
    /// in place of `text_mesh`.
    gpu_text: Option<Arc<gpu::GpuMesh>>,
}

struct TextLines {
    item: usize,
    bounds: Bounds,
    height: f32,
    pen: f32,
    strokes: Vec<Vec<Pt>>,
}

/// Prepares layer `l`, whose items have the bounds `bounds`.
fn layer_mesh(l: &DrawLayer, bounds: &[Bounds], on_gpu: bool) -> LayerMesh {
    // A sheet picture can be behind wires or between symbol graphics and pins.
    // End a batch only after the last picture in a run. Text and lines thinner than a pixel
    // are drawn over the fills of their batch, so end one too before a fill that lies over
    // them (PV-DRAW-1.2). Never split a PCB film: clear polarity and net coats apply to the
    // whole layer.
    let mut batches = Vec::with_capacity(1);
    let mut start = 0;
    if l.kind == ecad_draw::LayerKind::Schematic {
        let image = |i: usize| matches!(l.items[i].prim, Prim::Image { .. });
        let mut over_fills = BoxList::new();
        for (i, (it, b)) in l.items.iter().zip(bounds).enumerate() {
            let area = is_area(&it.prim);
            if i > start && (image(i - 1) && !image(i) || area && over_fills.meets(b)) {
                batches.push(batch(l, start..i, on_gpu));
                start = i;
                over_fills = BoxList::new();
            }
            if !area && !image(i) {
                over_fills.push(*b);
            }
        }
    }
    batches.push(batch(l, start..l.items.len(), on_gpu));
    LayerMesh {
        batches,
        nets: NetCache::default(),
    }
}

fn batch(l: &DrawLayer, range: std::ops::Range<usize>, on_gpu: bool) -> Batch {
    let items = &l.items[range.clone()];
    let indexed = || range.clone().zip(items);
    // A PCB layer is a single physical film. Merge its coverage once while the
    // drawing is prepared. Keep the display list unchanged for selection and hits.
    // Schematic items retain their individual paint and z-order.
    let planar = l.needs_coverage_mesh();
    let (gpu, gpu_text) = if on_gpu {
        // No merging: the GPU resolves overlaps and cut-outs while it draws (see `gpu`).
        let ink = gpu::GpuMesh::layer(items, l.color, planar, |it| {
            gpu::on_gpu(it) && (planar || !is_stroke_text(it))
        });
        let text = (!planar).then(|| {
            gpu::GpuMesh::layer(items, l.color, false, |it| !it.clear && is_stroke_text(it))
        });
        (Some(Arc::new(ink)), text.map(Arc::new))
    } else {
        (None, None)
    };
    let mesh = if on_gpu {
        Mesh2::default()
    } else if planar {
        Mesh2::board_layer(l)
    } else {
        tessellate(
            l,
            indexed()
                .filter(|(_, it)| !is_stroke_text(it))
                .map(|(i, it)| (i, it.color.unwrap_or(l.color))),
        )
    };
    let mut text_mesh = Mesh2::default();
    let mut texts = Vec::new();
    for (i, it) in indexed() {
        // A layer with clear items is always planar: its coverage mesh has erased them.
        if it.clear || !is_stroke_text(it) || planar {
            continue;
        }
        let Some(t) = it.prim.stroke_text() else {
            continue;
        };
        if !on_gpu {
            let color = it.color.unwrap_or(l.color);
            for s in &t.strokes {
                text_mesh.polyline(s, t.pen, false, color);
            }
        }
        let Prim::Text { height, .. } = it.prim else {
            continue;
        };
        texts.push(TextLines {
            item: i,
            bounds: t.bounds,
            height,
            pen: t.pen,
            strokes: t.strokes,
        });
    }
    let min_pen = texts.iter().map(|t| t.pen).fold(f32::INFINITY, f32::min);
    let mut lines = Vec::new();
    let mut min_line = f32::INFINITY;
    let mut outline_texts = Vec::new();
    let mut images = Vec::new();
    // A second pass would paint back over cutouts or authored transparent ink.
    let allow_hairlines = !planar
        || (l.color.0[3] == 255
            && !l
                .items
                .iter()
                .any(|it| it.clear || it.color.is_some_and(|c| c.0[3] < 255)));
    for (i, it) in indexed() {
        if planar && it.clear {
            continue;
        }
        match &it.prim {
            Prim::Stroke { points, width, .. } if allow_hairlines && points.len() >= 2 => {
                lines.push(i);
                min_line = min_line.min(*width);
            }
            Prim::Circle { width, .. } if allow_hairlines && *width > 0.0 => {
                lines.push(i);
                min_line = min_line.min(*width);
            }
            Prim::Text { font, .. } if !matches!(font, TextFont::Stroke) => outline_texts.push(i),
            Prim::Image { opacity, .. } if *opacity > 0.0 || !opacity.is_finite() => images.push(i),
            _ => {}
        }
    }
    Batch {
        items: range,
        lines,
        min_line,
        outline_texts,
        images,
        mesh: mesh.into(),
        text_mesh: text_mesh.into(),
        texts,
        min_pen,
        gpu,
        gpu_text,
    }
}

/// An interactive viewer of one [`Drawing`]. Keep it between frames.
#[expect(
    clippy::struct_excessive_bools,
    reason = "the switches of a host and what is known of the machine do not depend on each other"
)]
pub struct DrawingView {
    drawing: Arc<Drawing>,
    /// Tessellated layers, by layer index; a layer is prepared the first time it is shown.
    meshes: Vec<Option<LayerMesh>>,
    /// The substrate fill, tessellated once per drawing.
    substrate: Option<Tess>,
    /// Whether layers are kept on the GPU ([`DrawingView::set_gpu`]).
    gpu: bool,
    /// What the host chose for this view, over the default of the context.
    gpu_choice: Option<GpuLayers>,
    /// The driver refused the layer shaders or targets for this view.
    gpu_refused: bool,
    /// The substrate on the GPU, when layers are.
    gpu_substrate: Option<Arc<gpu::GpuMesh>>,
    /// The highlighted nets as the GPU looks them up.
    net_mask: Option<Arc<gpu::NetMask>>,
    /// The layers from the top face down, for the drawing at hand.
    #[cfg(feature = "legend")]
    physical_order: Option<Vec<usize>>,
    /// Set by a paint callback when the layer shaders cannot be built on the context.
    gpu_failed: Arc<std::sync::atomic::AtomicBool>,
    /// Camera.
    pub camera: Camera2d,
    /// What a fit shows.
    pub fit_area: FitArea,
    fields: Option<field::CanvasFields>,
    vectors: Option<vectors::CanvasVectors>,
    /// Layer visibility by key.
    pub visible: BTreeMap<String, bool>,
    /// The layers that were switched when the board was turned over, as they were left: what a
    /// person chose can be the default of the other side.
    switched: BTreeMap<String, bool>,
    /// Active layer key: drawn last and at full opacity.
    pub active_layer: Option<String>,
    /// Pointer scheme.
    pub navigation: NavigationScheme,
    /// What can be hovered, clicked and boxed. The pointer goes through everything else, to the
    /// owners under it. Everything by default.
    pub pickable: OwnerKinds,
    /// Pad numbers and net names to write on the pads, for a board. `None` (the default) writes
    /// nothing.
    pub pad_labels: Option<Arc<ViewPadLabels>>,
    /// How overlays are drawn.
    pub overlay_look: OverlayLook,
    /// Layer opacity and the fading of artwork off a highlighted net.
    pub style: LayerStyle,
    /// The colours of the selection, the pointer and the marks.
    pub look: DrawingLook,
    /// How selected objects are drawn ([`SelectionLook::for_format`] matches the source tool).
    pub selection_look: SelectionLook,
    /// The world point marked with a cross of constant screen size, for the origin of a library
    /// symbol or footprint. `None` (the default) marks nothing.
    pub origin: Option<Pt>,
    /// How missing connections are drawn, for a drawing that has them
    /// ([`BoardOptions::ratsnest`](ecad_draw::board::BoardOptions::ratsnest)). `None` (the default)
    /// leaves the lines as the drawing has them. A preference of the host, like
    /// [`style`](Self::style): [`ViewState`] does not keep it.
    pub ratsnest_lines: Option<RatsnestLines>,
    /// Whether a view that was fitted ([`Self::fit`], [`Self::fit_to`], the Home key) and not moved since is
    /// fitted again when its size changes, for a small picture beside other things. `false` by default: the
    /// view keeps its centre and its zoom.
    pub keep_fit: bool,
    /// Which gestures move the view.
    pub gestures: Gestures,
    /// What is measured while measuring is on ([`Self::set_measuring`]).
    pub ruler: Ruler,
    /// Ways drawn over the board, such as the shortest creepage path between two nets. Later ones lie on top.
    pub routes: Vec<Route>,
    /// The unit that dimensions are written in.
    pub unit: LengthUnit,
    measuring: ruler::Measuring,
    pending: Pending,
    /// The last fit and the camera that it gave.
    fitted: Option<(Pending, Camera2d)>,
    screen: Option<(u64, Vec<Shape>)>,
    /// The font atlas fill ratio at the end of the last [`DrawingView::show`]. egui clears
    /// the atlas when it passes 80 %, which leaves the glyphs of cached text pointing at
    /// texels that now hold other glyphs; a lower ratio than this one tells that it happened.
    atlas_fill: f32,
    highlight_cache: Option<(u64, Vec<Shape>)>,
    /// The world-space mesh of the selection feedback, keyed by what it depends on (not the
    /// camera position), projected again for each new view.
    selection_tess: Option<(u64, Tess)>,
    /// Times the selection feedback was tessellated (for tests that count work).
    selection_tessellations: u64,
    hover_cache: Option<(u64, Owner, Option<Shape>)>,
    drag_box: Option<Pos2>,
    /// egui's number of the last pass that showed the view: a selection box does not
    /// outlive a pass without the view, which may have missed the release.
    last_pass: u64,
    /// What a selection repaints in the artwork of a sheet.
    repaint: Option<selection::SheetRepaint>,
    /// The largest net id of the drawing.
    max_net: Option<usize>,
    last_rect: Rect,
    fonts_ready: bool,
    /// Bounds of every item, computed once per drawing for picking.
    item_bounds: ItemBounds,
    /// Owner bounds over the visible layers, keyed by the visibility they were built for.
    pick_owners: Option<(u64, HashMap<Owner, Bounds>)>,
    /// What is seen of each part on the other side of the board: its pads that reach this side. Made with
    /// [`Self::pick_owners`](field@Self::pick_owners).
    through: HashMap<Owner, Bounds>,
    /// The last hover query (world point and tolerance bits, visibility key) and its answer.
    last_hover: Remembered<HoverKey, Option<Owner>>,
    /// Pointer queries run over the whole drawing (for tests that count work).
    hit_scans: u64,
    /// Decoded embedded images, by index in [`Drawing::images`], decoded the first time
    /// they are in view.
    #[cfg(feature = "images")]
    pictures: Vec<Picture>,
}

/// An embedded image on its way to the screen.
#[cfg(feature = "images")]
enum Picture {
    /// Not decoded yet.
    Pending,
    /// Uploaded as a texture.
    Ready(egui::TextureHandle),
    /// Not a PNG, JPEG or BMP, corrupt, or larger than the decode bounds: drawn as the
    /// placeholder.
    Failed,
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "the caches and textures would drown the rest"
)]
impl std::fmt::Debug for DrawingView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrawingView")
            .field("camera", &self.camera)
            .field("layers", &self.drawing.layers.len())
            .finish()
    }
}

/// How full egui's font atlas is (for [`DrawingView::show`]'s text cache).
fn atlas_fill_ratio(fonts: &egui::epaint::FontsView<'_>) -> f32 {
    fonts.font_atlas_fill_ratio()
}

fn c32(c: Rgba) -> Color32 {
    let [r, g, b, a] = c.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn tessellate(layer: &DrawLayer, items: impl Iterator<Item = (usize, Rgba)>) -> Mesh2 {
    let mut m = Mesh2::default();
    for (i, color) in items {
        m.add(&layer.items[i].prim, color);
    }
    m
}

/// What a view holds before it has its drawing.
fn no_drawing() -> Drawing {
    Drawing {
        targets: ecad_draw::SelectionTargets::default(),
        layers: Vec::new(),
        frame: Bounds::EMPTY,
        background: Rgba::hex(0),
        substrate: None,
        substrate_regions: Vec::new(),
        mirrored: false,
        images: Vec::new(),
    }
}

impl DrawingView {
    /// A view of `drawing`, fitted on first show.
    pub fn new(drawing: Arc<Drawing>) -> Self {
        let visible = drawing
            .layers
            .iter()
            .map(|l| (l.key.clone(), l.visible))
            .collect();
        let mut v = Self {
            drawing: Arc::new(no_drawing()),
            meshes: Vec::new(),
            substrate: None,
            gpu: false,
            gpu_choice: None,
            gpu_refused: false,
            gpu_substrate: None,
            net_mask: None,
            #[cfg(feature = "legend")]
            physical_order: None,
            gpu_failed: Arc::default(),
            fields: None,
            vectors: None,
            camera: Camera2d::default(),
            fit_area: FitArea::default(),
            visible,
            switched: BTreeMap::new(),
            active_layer: None,
            navigation: NavigationScheme::default(),
            pickable: OwnerKinds::ALL,
            pad_labels: None,
            overlay_look: OverlayLook::default(),
            style: LayerStyle::default(),
            keep_fit: false,
            gestures: Gestures::default(),
            ruler: Ruler::default(),
            routes: Vec::new(),
            unit: LengthUnit::default(),
            measuring: ruler::Measuring::default(),
            pending: Pending::Fit,
            fitted: None,
            screen: None,
            atlas_fill: 0.0,
            look: DrawingLook::default(),
            selection_look: SelectionLook::default(),
            origin: None,
            ratsnest_lines: None,
            highlight_cache: None,
            selection_tess: None,
            selection_tessellations: 0,
            hover_cache: None,
            drag_box: None,
            last_pass: 0,
            repaint: None,
            max_net: None,
            last_rect: Rect::NOTHING,
            fonts_ready: false,
            item_bounds: ItemBounds::default(),
            pick_owners: None,
            through: HashMap::new(),
            last_hover: Remembered::default(),
            hit_scans: 0,
            #[cfg(feature = "images")]
            pictures: Vec::new(),
        };
        v.set_drawing(drawing);
        v
    }

    /// Replaces the drawing, keeping the camera and the visibility of layers that still exist.
    pub fn set_drawing(&mut self, drawing: Arc<Drawing>) {
        let meshes = drawing.layers.iter().map(|_| None).collect();
        let bounds = drawing.item_bounds();
        self.replace_drawing(drawing, meshes, bounds);
    }

    /// Takes over `drawing` with what is prepared of its layers and the bounds of its items.
    fn replace_drawing(
        &mut self,
        drawing: Arc<Drawing>,
        meshes: Vec<Option<LayerMesh>>,
        item_bounds: ItemBounds,
    ) {
        // A pending marquee belongs to the old drawing. A missing active layer
        // would otherwise dim every copper layer in its replacement.
        self.drag_box = None;
        if self
            .active_layer
            .as_ref()
            .is_some_and(|key| drawing.layer(key).is_none())
        {
            self.active_layer = None;
        }
        for l in &drawing.layers {
            self.visible.entry(l.key.clone()).or_insert(l.visible);
        }
        self.meshes = meshes;
        self.substrate = drawing.substrate.as_ref().map(|(rings, color)| {
            let mut m = Mesh2::default();
            m.fill_even_odd(rings, *color);
            for (shape, tint) in &drawing.substrate_regions {
                m.fill(shape, *tint);
            }
            m.into()
        });
        self.gpu_substrate = self.gpu_substrate_mesh();
        self.camera.mirrored = drawing.mirrored;
        #[cfg(feature = "images")]
        {
            self.pictures = drawing.images.iter().map(|_| Picture::Pending).collect();
        }
        self.drawing = drawing;
        self.screen = None;
        self.highlight_cache = None;
        self.selection_tess = None;
        self.repaint = None;
        self.net_mask = None;
        #[cfg(feature = "legend")]
        {
            self.physical_order = None;
        }
        self.max_net = (self.drawing.layers.iter())
            .flat_map(|l| l.items.iter().filter_map(|it| it.net))
            .max();
        self.hover_cache = None;
        self.item_bounds = item_bounds;
        self.pick_owners = None;
        self.last_hover.forget();
        self.check_dimensions();
    }

    /// Keeps the layers on the GPU (`true`) instead of handing egui new triangles every
    /// frame. Needs the glow backend (eframe's default renderer, also on the web): the layers
    /// are drawn by `egui_glow` paint callbacks, which other backends skip. Off by default.
    ///
    /// Each layer is uploaded once in world coordinates. Panning, zooming, hovering and
    /// highlighting then change shader uniforms only, and layers drawn as one coat (copper,
    /// translucent or cut-out layers) are composited on the GPU instead of being merged on
    /// the CPU, so a board also opens faster. Text, hairlines, images and feedback are still
    /// drawn by egui.
    ///
    /// The layer shaders need GLSL 1.30 or ES 3.00 (desktop GL 3, WebGL 2). Where they
    /// cannot be built the view goes back to egui triangles by itself on the next frame, and
    /// [`DrawingView::gpu`] reports `false`. It stays there however often this is called;
    /// [`DrawingView::retry_gpu`] tries again.
    ///
    /// A choice made here overrides the default of the context ([`use_gpu`](crate::use_gpu)).
    ///
    /// `true` is [`GpuLayers::On`]. [`GpuLayers::Auto`] leaves a board with many copper layers to the CPU.
    pub fn set_gpu(&mut self, layers: impl Into<GpuLayers>) {
        let layers = layers.into();
        self.gpu_choice = Some(layers);
        self.turn_gpu(layers);
    }

    /// Forgets that the driver refused the GPU path, for example after the host has made a new
    /// OpenGL context. The next [`DrawingView::set_gpu`] or frame can use it again.
    pub fn retry_gpu(&mut self) {
        self.gpu_refused = false;
    }

    fn turn_gpu(&mut self, layers: GpuLayers) {
        let on = match layers {
            GpuLayers::Off => false,
            GpuLayers::On => true,
            GpuLayers::Auto => {
                // Hidden layers count, so that a switch of one does not prepare all of the others again.
                let copper = self.drawing.layers.iter();
                let copper = copper.filter(|l| l.kind == ecad_draw::LayerKind::Copper);
                copper.count() < MANY_COPPER_LAYERS
            }
        };
        let on = on && !self.gpu_refused;
        if self.gpu == on {
            return;
        }
        self.gpu = on;
        // Leave the shared layer target and ignore failures from pending old callbacks.
        self.gpu_failed = Arc::default();
        self.meshes = self.drawing.layers.iter().map(|_| None).collect();
        self.gpu_substrate = self.gpu_substrate_mesh();
        self.net_mask = None;
        self.repaint = None;
        self.screen = None;
    }

    /// Whether layers are kept on the GPU now: asked for with [`DrawingView::set_gpu`], not too many for
    /// [`GpuLayers::Auto`] and not refused by the driver.
    pub fn gpu(&self) -> bool {
        self.gpu
    }

    fn gpu_substrate_mesh(&self) -> Option<Arc<gpu::GpuMesh>> {
        let m = self.substrate.as_ref().filter(|_| self.gpu)?;
        Some(Arc::new(gpu::GpuMesh::plain(&m.mesh)))
    }

    /// The drawing of `mesh` on the GPU with the current camera, when it has triangles.
    fn gpu_shape(
        &self,
        rect: Rect,
        mesh: &Arc<gpu::GpuMesh>,
        tint: impl Into<Tint>,
        only: Option<&Arc<gpu::NetMask>>,
    ) -> Option<gpu::Art> {
        (!mesh.is_empty() && only.is_none_or(|o| mesh.has_any(o))).then(|| {
            gpu::Art::Layer(gpu::Draw::new(
                Arc::clone(mesh),
                &self.camera,
                rect,
                tint.into(),
                only.cloned(),
                Arc::clone(&self.gpu_failed),
            ))
        })
    }

    /// The drawing shown.
    pub fn drawing(&self) -> &Arc<Drawing> {
        &self.drawing
    }

    /// [`Drawing::physical_order`], found once for a drawing: it goes through all objects of `board`.
    #[cfg(feature = "legend")]
    pub(crate) fn physical_order(&mut self, board: &ecad_model::Board) -> &[usize] {
        (self.physical_order).get_or_insert_with(|| self.drawing.physical_order(board))
    }

    /// Whether a layer is shown.
    pub fn is_visible(&self, key: &str) -> bool {
        self.visible.get(key).copied().unwrap_or(true)
    }

    /// Fits the whole drawing on the next frame, or its visible layers with
    /// [`FitArea::Visible`].
    pub fn fit(&mut self) {
        self.pending = Pending::Fit;
    }

    /// Restore an existing camera without refitting on the next frame.
    pub fn restore_camera(&mut self, camera: Camera2d) {
        self.camera = camera;
        self.pending = Pending::Nothing;
        self.screen = None;
    }

    /// Carries out the pending camera request in `rect`. A drawing without a frame cannot be
    /// fitted: the request then waits for one that has a frame.
    fn settle(&mut self, rect: Rect) {
        let request = self.pending;
        if request == Pending::Nothing {
            return;
        }
        if !self.drawing.frame.is_empty() {
            self.fit_in(rect);
            self.pending = Pending::Nothing;
        }
        match request {
            Pending::Nothing | Pending::Fit => {}
            Pending::Area(area) => {
                self.camera.fit(rect, &area);
                self.fitted = Some((request, self.camera));
                self.pending = Pending::Nothing;
            }
            Pending::Focus(b) => {
                self.focus_in(rect, &b);
                self.pending = Pending::Nothing;
            }
            Pending::Factor(z) => self.scale_to(rect, z),
        }
        self.screen = None;
    }

    /// Zoom as a factor of the fitted zoom; 1 before the first frame.
    pub fn zoom_factor(&self) -> f32 {
        if self.last_rect == Rect::NOTHING {
            return 1.0;
        }
        let mut fit = Camera2d::default();
        fit.fit(self.last_rect, &self.fit_frame());
        self.camera.scale / fit.scale.max(1e-6)
    }

    /// Sets the zoom as a factor of the fitted zoom, around the view centre. Before the first
    /// frame the view does so when it is shown. A factor that is not finite is ignored.
    pub fn set_zoom_factor(&mut self, z: f32) {
        if !z.is_finite() {
            return;
        }
        if self.last_rect == Rect::NOTHING {
            self.pending = Pending::Factor(z);
            return;
        }
        self.settle(self.last_rect);
        self.scale_to(self.last_rect, z);
        self.screen = None;
    }

    fn scale_to(&mut self, rect: Rect, z: f32) {
        let mut fit = Camera2d::default();
        fit.fit(rect, &self.fit_frame());
        self.camera.scale = (fit.scale * z).clamp(Camera2d::MIN_SCALE, Camera2d::MAX_SCALE);
    }

    /// Draws the view filling the available space.
    pub fn show(&mut self, ui: &mut Ui, highlight: &Highlight, overlays: &[Overlay]) -> ViewEvents {
        let fonts_ready = crate::fonts::is_installed(ui.ctx());
        // Without the bundled fonts nothing is added: asking for a repaint then would
        // repaint an idle view every frame.
        if !fonts_ready && crate::fonts::install(ui.ctx()) {
            ui.ctx().request_repaint();
        }
        if self.fonts_ready != fonts_ready {
            self.fonts_ready = fonts_ready;
            self.screen = None;
            // Boxes around text were measured in the other font.
            self.highlight_cache = None;
            self.hover_cache = None;
        }
        // The GPU path could not build its shaders: draw the layers as egui triangles.
        if self.gpu && self.gpu_failed.load(std::sync::atomic::Ordering::Relaxed) {
            self.gpu_refused = true;
            ui.ctx().request_repaint();
        }
        let gpu = self
            .gpu_choice
            .unwrap_or_else(|| crate::gpu_default(ui.ctx()));
        self.turn_gpu(gpu);
        let (rect, mut response) =
            ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        navigation::drop_click_of_drag(&mut response);
        let mut ev = ViewEvents {
            response: Some(response.clone()),
            ..ViewEvents::default()
        };
        let pass = ui.ctx().cumulative_pass_nr();
        let tiny = rect.width() < 2.0 || rect.height() < 2.0;
        if tiny || pass.abs_diff(self.last_pass) > 1 {
            self.drag_box = None;
        }
        self.last_pass = pass;
        if tiny {
            return ev;
        }
        if self.last_rect.size() != rect.size() {
            self.fit_again();
        }
        self.settle(rect);
        if self.last_rect != rect && self.last_rect != Rect::NOTHING {
            // Keep the centre when the panel resizes.
            self.screen = None;
        }
        self.last_rect = rect;

        let (modifiers, hover_pos) = ui.input(|i| (i.modifiers, i.pointer.hover_pos()));
        // Only when the view is the widget under the pointer: a window, menu or popup over
        // it takes the wheel and the hover (D4-9).
        let hovering = response.contains_pointer() && hover_pos.is_some_and(|p| rect.contains(p));
        let over = hover_pos.filter(|_| hovering);
        self.navigate(rect, &response, over);
        let vis_key = self.prepare_picking();
        ev.measured = self.measure_input(ui, rect, &response, over, vis_key);
        let is_measuring = self.is_measuring();
        let tol = 3.0 / self.camera.scale;
        if let Some(p) = hover_pos.filter(|_| hovering) {
            let w = self.camera.to_world(rect, p);
            ev.pointer = Some(w);
            ev.overlay = (self.overlay_at(rect, overlays, p)).filter(|_| !is_measuring);
            if !response.dragged() && !is_measuring {
                ev.probe = self.probe_at(w);
                ev.vector = self.vector_at(p);
                // The answer only changes with the point, the zoom or the visible layers.
                let key = (
                    [w[0].to_bits(), w[1].to_bits()],
                    tol.to_bits(),
                    vis_key,
                    self.pickable,
                );
                ev.hovered = self.last_hover.get(&key).unwrap_or_else(|| {
                    let hovered = self.hit_at(w, tol).into_iter().next();
                    self.last_hover.put(key, hovered)
                });
            }
        }
        let additive = modifiers.command || modifiers.ctrl || modifiers.shift;
        if response.clicked() {
            response.request_focus();
            if !is_measuring
                && let Some(p) = navigation::let_go_at(&response, PointerButton::Primary)
            {
                ev.clicked = Some(self.hit_at(self.camera.to_world(rect, p), tol));
                ev.probe_clicked = self.probe_at(self.camera.to_world(rect, p));
                ev.vector_clicked = self.vector_at(p);
                ev.overlay = self.overlay_at(rect, overlays, p);
                ev.additive = additive;
            }
        }
        if response.double_clicked()
            && !is_measuring
            && let Some(p) = navigation::let_go_at(&response, PointerButton::Primary)
        {
            ev.double_clicked = Some(self.hit_at(self.camera.to_world(rect, p), tol));
        }
        if response.secondary_clicked()
            && let Some(p) = navigation::let_go_at(&response, PointerButton::Secondary)
        {
            let w = self.camera.to_world(rect, p);
            ev.context = Some((w, self.hit_at(w, tol)));
            ev.context_overlay = self.overlay_at(rect, overlays, p);
        }
        let mut box_rect = None;
        if let Some(start) = self.drag_box {
            let let_go = |i: &InputState| navigation::releases(i, PointerButton::Primary).next();
            if let Some(cur) = ui.input(|i| let_go(i).or(i.pointer.latest_pos())) {
                box_rect = Some((Rect::from_two_pos(start, cur), cur.x < start.x));
            }
            if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
                if let Some((r, to_left)) = box_rect {
                    let b = Bounds::of([r.min, r.max].map(|p| self.camera.to_world(rect, p)));
                    let mut owners = self.drawing.intersecting_in(self.pick_owners(), &b);
                    owners.retain(|o| self.pickable.allow(*o));
                    ev.boxed = Some(owners);
                    ev.box_area = Some(BoxArea { bounds: b, to_left });
                    ev.additive = additive;
                }
                self.drag_box = None;
                box_rect = None;
            }
        }

        // Paint.
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, c32(self.drawing.background));
        let key = self.view_key(ui, rect, highlight);
        self.drop_text_after_atlas_reset(ui.ctx());
        if self.screen.as_ref().is_none_or(|(k, _)| *k != key) {
            let shapes = self.build_shapes(ui, rect, highlight);
            self.screen = Some((key, shapes));
        }
        if let Some((_, shapes)) = &self.screen {
            painter.extend(shapes.iter().cloned());
        }
        self.paint_fields(&painter, rect);
        self.paint_vectors(&painter, rect);
        self.paint_feedback(&painter, rect, key, highlight, ev.hovered);
        self.paint_pad_labels(&painter, rect);
        self.paint_origin(&painter, rect);
        for o in overlays {
            self.paint_overlay(&painter, rect, o);
        }
        self.paint_routes(&painter, rect);
        self.paint_ruler(&painter, rect);
        if let Some((r, _)) = box_rect {
            painter.rect(
                r,
                0.0,
                c32(look::veil(self.look.marquee, 48)),
                Stroke::new(1.0, self.look.marquee),
                StrokeKind::Inside,
            );
        }
        self.atlas_fill = ui.ctx().fonts(atlas_fill_ratio);
        ev
    }

    /// Moves the camera by this frame's wheel, pinch, keys and drag, and starts a selection
    /// box. `pointer` is where the pointer is when it is over the view.
    fn navigate(&mut self, rect: Rect, response: &Response, pointer: Option<Pos2>) {
        let before = self.camera;
        let ctx = &response.ctx;
        if let Some(anchor) = pointer.filter(|_| self.gestures.wheel) {
            navigation::wheel_flat(&mut self.camera, rect, (ctx, anchor), self.navigation);
        }
        if !self.gestures.keys {
            navigation::hold_arrows(response);
        } else if let Some(keys) = navigation::keys(response) {
            if keys.fit {
                self.fit_in(rect);
            }
            self.camera.pan(keys.pan);
            navigation::zoom_flat(&mut self.camera, rect, rect.center(), keys.zoom);
        }
        if navigation::pinching(response) || !self.gestures.drag {
            self.drag_box = None;
            if self.camera != before {
                self.screen = None;
            }
            return;
        }
        let press = ctx.input(|i| i.pointer.press_origin());
        let modifiers = ctx.input(|i| i.modifiers);
        if response.drag_started_by(PointerButton::Primary)
            && !self.is_measuring()
            && self
                .navigation
                .drag(ViewKind::Drawing, PointerButton::Primary, modifiers)
                == Some(Motion::Select)
        {
            // egui recognizes a drag only after the pointer has moved a few pixels.
            // Include the movement between the press and this frame in the marquee.
            self.drag_box = press.or_else(|| response.interact_pointer_pos());
        }
        // Keep the gesture chosen at drag start even if Shift changes.
        if self.drag_box.is_none() {
            navigation::drag_flat(&mut self.camera, rect, response, self.navigation);
        }
        if self.camera != before {
            self.screen = None;
        }
    }

    /// Drops the cached screen shapes when egui has cleared its font atlas since they were
    /// built: their galleys hold glyph positions in the old atlas.
    fn drop_text_after_atlas_reset(&mut self, ctx: &egui::Context) {
        /// egui clears the atlas at the start of a pass once it is fuller than this
        /// (`epaint::text::Fonts::begin_pass`).
        const ATLAS_RESET_FILL: f32 = 0.8;
        let fill = ctx.fonts(atlas_fill_ratio);
        if fill < self.atlas_fill || self.atlas_fill > ATLAS_RESET_FILL {
            self.screen = None;
            self.highlight_cache = None;
            self.hover_cache = None;
        }
    }

    /// Builds the owner bounds over the visible layers when visibility changed; returns the
    /// visibility key.
    fn prepare_picking(&mut self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        self.visible.hash(&mut s);
        let key = s.finish();
        if self.pick_owners.as_ref().is_none_or(|(k, _)| *k != key) {
            let vis = &self.visible;
            let owners = self
                .drawing
                .owner_bounds_in(&self.item_bounds, &|l: &DrawLayer| {
                    vis.get(&l.key).copied().unwrap_or(true)
                });
            self.through.clear();
            let targets = &self.drawing.targets;
            for (pad, part) in &targets.members {
                if targets.opposite.contains(part)
                    && !targets.opposite.contains(pad)
                    && let Some(bounds) = owners.get(pad)
                {
                    let seen = self.through.entry(*part).or_insert(Bounds::EMPTY);
                    seen.union(bounds);
                }
            }
            self.pick_owners = Some((key, owners));
        }
        key
    }

    fn pick_owners(&self) -> &HashMap<Owner, Bounds> {
        static EMPTY: std::sync::LazyLock<HashMap<Owner, Bounds>> =
            std::sync::LazyLock::new(HashMap::new);
        self.pick_owners.as_ref().map_or(&EMPTY, |(_, o)| o)
    }

    /// The pickable owners under world point `w`, most specific first, over the visible layers.
    fn hit_at(&mut self, w: Pt, tol: f32) -> Vec<Owner> {
        self.hit_scans += 1;
        let vis = &self.visible;
        let mut owners = self.drawing.hit_in(
            &self.item_bounds,
            self.pick_owners(),
            w,
            tol,
            &|l: &DrawLayer| vis.get(&l.key).copied().unwrap_or(true),
        );
        owners.retain(|o| self.pickable.allow(*o));
        owners
    }

    fn view_key(&self, ui: &Ui, rect: Rect, h: &Highlight) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut s = std::collections::hash_map::DefaultHasher::new();
        for v in [
            rect.min.x,
            rect.min.y,
            rect.max.x,
            rect.max.y,
            self.camera.center[0],
            self.camera.center[1],
            self.camera.scale,
        ] {
            v.to_bits().hash(&mut s);
        }
        self.camera.mirrored.hash(&mut s);
        self.visible.hash(&mut s);
        self.active_layer.hash(&mut s);
        self.style.hash(&mut s);
        self.ratsnest_lines.hash(&mut s);
        // Changing selection alone does not change the document artwork; a highlighted
        // net does.
        let nets = self.board_nets(h);
        let dim = h.dim_others && !h.selected.is_empty() && nets.is_none();
        dim.hash(&mut s);
        nets.hash(&mut s);
        // On a sheet the selection stays bright among dimmed artwork, and KiCad's look lights
        // the bodies of the selection in their place.
        if self.is_sheet() && (dim || self.selection_look == SelectionLook::KiCad) {
            self.selection_look.hash(&mut s);
            h.selected.hash(&mut s);
        }
        // Laid-out text belongs to the fonts of the current style and scale.
        ui.visuals().dark_mode.hash(&mut s);
        ui.ctx().pixels_per_point().to_bits().hash(&mut s);
        s.finish()
    }

    /// The highlighted nets, when there are some and this is a board drawing (net ids are
    /// board nets).
    fn board_nets<'h>(&self, h: &'h Highlight) -> Option<&'h BTreeSet<usize>> {
        Some(&h.nets).filter(|n| !n.is_empty()).filter(|_| {
            self.drawing
                .layers
                .iter()
                .any(|l| l.kind != ecad_draw::LayerKind::Schematic)
        })
    }

    fn is_sheet(&self) -> bool {
        self.drawing
            .layers
            .iter()
            .any(|l| l.kind == ecad_draw::LayerKind::Schematic)
    }

    /// Screen rectangle of a world box.
    pub fn screen_rect(&self, rect: Rect, b: &Bounds) -> Rect {
        Rect::from_two_pos(
            self.camera.to_screen(rect, b.min),
            self.camera.to_screen(rect, b.max),
        )
    }

    fn mesh_shape(&self, rect: Rect, t: &Tess, tint: impl Into<Tint>) -> Option<Shape> {
        if t.mesh.indices.is_empty() {
            return None;
        }
        let tint = tint.into();
        let mut mesh = Mesh::default();
        mesh.indices.clone_from(&t.mesh.indices);
        let full = tint.is_identity();
        mesh.vertices = t
            .mesh
            .positions
            .iter()
            .zip(&t.colors)
            .map(|(p, c)| Vertex {
                pos: self.camera.to_screen(rect, *p),
                uv: egui::epaint::WHITE_UV,
                color: if full { *c } else { tint.apply(*c) },
            })
            .collect();
        Some(Shape::mesh(mesh))
    }

    fn layer_order(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.drawing.layers.len()).collect();
        if let Some(a) = &self.active_layer
            && let Some(pos) = order.iter().position(|&i| &self.drawing.layers[i].key == a)
        {
            let i = order.remove(pos);
            // Keep holes on top.
            let holes = order
                .iter()
                .position(|&i| self.drawing.layers[i].key == "holes")
                .unwrap_or(order.len());
            order.insert(holes, i);
        }
        order
    }

    /// The visible grid is clipped to paper, independent of picking, and cached
    /// with the projected drawing. Never enumerate the entire grid at extreme zoom.
    fn paper_grid(&self, rect: Rect, grid: Grid, shapes: &mut Vec<Shape>) {
        let step = grid.pitch * self.camera.scale;
        if !step.is_finite() || step < 3.5 {
            return;
        }
        let paper = self.screen_rect(rect, &self.drawing.frame);
        let clip = rect.intersect(paper);
        if !clip.is_positive() {
            return;
        }
        // Draw one hairline per row and column instead of a quad at each
        // intersection. Count from the grid's origin so major lines stay put.
        let origin = grid.origin.filter(|p| p.iter().all(|v| v.is_finite()));
        let origin = origin.map_or(paper.min, |p| self.camera.to_screen(rect, p));
        let ink = grid.color.unwrap_or(GRID_INK);
        let fine = (f32::from(ink.0[3]) * GRID_FINE).round() as u8;
        let mut lines = Mesh::default();
        for axis in 0..2 {
            let first = ((clip.min[axis] - origin[axis]) / step).ceil() as i64;
            let last = ((clip.max[axis] - origin[axis]) / step).floor() as i64;
            if last.saturating_sub(first) > 16_384 {
                continue;
            }
            for index in first..=last {
                let at = origin[axis] + index as f32 * step;
                let mut line = clip;
                line.min[axis] = at - 0.5;
                line.max[axis] = at + 0.5;
                let ink = if index % 10 == 0 {
                    ink
                } else {
                    ink.with_alpha(fine)
                };
                lines.add_colored_rect(line.intersect(clip), c32(ink));
            }
        }
        if !lines.is_empty() {
            shapes.push(Shape::mesh(lines));
        }
    }

    /// Prepares the visible layers that are not prepared yet, on several threads. The first
    /// [`Self::show`] does so otherwise, which can take a second for a large board drawn on the CPU. A host
    /// that makes its view in a background job calls this there, after [`Self::set_gpu`] and the choice of
    /// layers. Hidden layers cost nothing until they are shown.
    pub fn prepare(&mut self) {
        let missing: Vec<usize> = (0..self.drawing.layers.len())
            .filter(|&i| {
                self.meshes.get(i).is_some_and(Option::is_none)
                    && !ratsnest::is_ratsnest(&self.drawing.layers[i])
                    && self.is_visible(&self.drawing.layers[i].key)
            })
            .collect();
        if missing.is_empty() {
            return;
        }
        let drawing = Arc::clone(&self.drawing);
        let layers: Vec<&DrawLayer> = missing.iter().map(|&i| &drawing.layers[i]).collect();
        let on_gpu = self.gpu;
        let bounds = &self.item_bounds.0;
        let made = prepare::indexed(&layers, |j, l| layer_mesh(l, &bounds[missing[j]], on_gpu));
        for (i, m) in missing.into_iter().zip(made) {
            self.meshes[i] = Some(m);
        }
    }

    /// Makes the coats of the nets in `n` on the prepared layers that do not have them yet.
    /// Only each net's own items are tessellated; the layer meshes are reused.
    fn prepare_nets(&mut self, n: &BTreeSet<usize>) {
        let missing: Vec<(usize, Vec<usize>)> = (0..self.drawing.layers.len())
            .filter(|&i| self.is_visible(&self.drawing.layers[i].key))
            .filter_map(|i| {
                let m = self.meshes.get(i)?.as_ref()?;
                let nets: Vec<usize> = n.iter().copied().filter(|&k| !m.nets.has(k)).collect();
                (!nets.is_empty()).then_some((i, nets))
            })
            .collect();
        if missing.is_empty() {
            return;
        }
        let drawing = Arc::clone(&self.drawing);
        let layers: Vec<&DrawLayer> = missing.iter().map(|(i, _)| &drawing.layers[*i]).collect();
        let made = prepare::indexed(&layers, |j, l| {
            let coats = net_coats(l, &missing[j].1).into_iter();
            let coats = coats.map(|(net, coat)| (net, coat.map(Tess::from)));
            coats.collect::<Vec<_>>()
        });
        for ((i, _), coats) in missing.into_iter().zip(made) {
            if let Some(m) = self.meshes[i].as_mut() {
                m.nets.insert(n, coats);
            }
        }
    }

    /// Decodes and uploads the embedded images of the visible layers that are in view and
    /// not decoded yet.
    #[cfg(feature = "images")]
    fn load_pictures(&mut self, ctx: &egui::Context, view: Bounds) {
        let max_side = ctx.input(|i| i.max_texture_side);
        let drawing = Arc::clone(&self.drawing);
        for (li, layer) in drawing.layers.iter().enumerate() {
            if !self.is_visible(&layer.key) {
                continue;
            }
            let Some(m) = self.meshes.get(li).and_then(Option::as_ref) else {
                continue;
            };
            for &i in m.batches.iter().flat_map(|batch| &batch.images) {
                if !self.item_bounds.0[li][i].intersects(&view) {
                    continue;
                }
                let Prim::Image { image, .. } = layer.items[i].prim else {
                    continue;
                };
                if !matches!(self.pictures.get(image), Some(Picture::Pending)) {
                    continue;
                }
                let Some(source) = drawing.images.get(image) else {
                    continue;
                };
                self.pictures[image] = match picture::pixels(source, max_side) {
                    Some(pixels) => Picture::Ready(ctx.load_texture(
                        format!("ecad-image-{image}"),
                        pixels,
                        egui::TextureOptions::LINEAR,
                    )),
                    None => Picture::Failed,
                };
            }
        }
    }

    /// The texture of a decoded embedded image.
    #[cfg(feature = "images")]
    fn texture(&self, image: usize) -> Option<egui::TextureId> {
        match self.pictures.get(image) {
            Some(Picture::Ready(t)) => Some(t.id()),
            _ => None,
        }
    }

    #[cfg(not(feature = "images"))]
    #[expect(
        clippy::unused_self,
        reason = "the same call as with the images feature"
    )]
    fn texture(&self, _image: usize) -> Option<egui::TextureId> {
        None
    }

    fn build_shapes(&mut self, ui: &Ui, rect: Rect, h: &Highlight) -> Vec<Shape> {
        gpu::shapes(self.build_art(ui, rect, h), rect)
    }

    /// What is drawn from back to front.
    fn build_art(&mut self, ui: &Ui, rect: Rect, h: &Highlight) -> Vec<gpu::Art> {
        self.prepare();
        #[cfg(feature = "images")]
        self.load_pictures(ui.ctx(), self.camera.visible(rect));
        let cam = self.camera;
        let mut shapes: Vec<gpu::Art> = Vec::new();
        let egui = gpu::Art::from;
        let to = |p: Pt| cam.to_screen(rect, p);
        if let Some(m) = &self.gpu_substrate {
            shapes.extend(self.gpu_shape(rect, m, 1.0, None));
        } else if let Some(m) = &self.substrate {
            shapes.extend(self.mesh_shape(rect, m, 1.0).map(egui));
        }
        // A highlighted net fades every other coat layer by layer, so the net keeps its
        // colours and its place in the stack. A selection alone veils the scene once.
        let net = self.board_nets(h);
        if let Some(n) = net {
            if self.gpu {
                if self.net_mask.as_ref().is_none_or(|m| !m.is_for(n)) {
                    self.net_mask = Some(Arc::new(gpu::NetMask::new(n, self.max_net)));
                }
            } else {
                self.prepare_nets(n);
            }
        }
        let net_dim = Tint {
            alpha: 1.0,
            dim: net.map(|_| (c32(self.drawing.fade_color()), self.style.others_brightness)),
        };
        // Net ids are board nets: they light nothing on a sheet, so they dim nothing there.
        let dim = h.dim_others && !h.selected.is_empty() && net.is_none();
        let dim_board = dim
            && self
                .drawing
                .layers
                .iter()
                .any(|l| l.kind != ecad_draw::LayerKind::Schematic);
        let dim_sheet = dim && !dim_board;
        self.prepare_repaint(h, dim_sheet);
        let mask = net.and(self.net_mask.as_ref());
        let order = self.layer_order();
        let selected = self.selected(h);
        let view = cam.visible(rect);
        // With room for a line at the border that is drawn wider than it is.
        let near = view.expand(4.0 / cam.scale);
        let min_text_px = 3.5;
        // With `nets_on_top`, the highlighted nets' copper goes above every other layer;
        // only the drill holes are drawn over it.
        let mut lit = Vec::new();
        for &li in &order {
            let layer = &self.drawing.layers[li];
            if layer.key == "holes" {
                shapes.append(&mut lit);
            }
            if !self.visible.get(&layer.key).copied().unwrap_or(true) {
                continue;
            }
            if ratsnest::is_ratsnest(layer) {
                let mut lines = Vec::new();
                self.ratsnest_shapes(rect, layer, net, &mut lines);
                shapes.extend(lines.into_iter().map(egui));
                continue;
            }
            if let Some(grid) = layer.grid {
                let mut lines = Vec::new();
                self.paper_grid(rect, grid, &mut lines);
                shapes.extend(lines.into_iter().map(egui));
            }
            let alpha = if self
                .active_layer
                .as_ref()
                .is_some_and(|a| a != &layer.key && layer.kind == ecad_draw::LayerKind::Copper)
            {
                0.6
            } else if dim_sheet {
                SHEET_DIM
            } else {
                1.0
            };
            let copper = layer.kind == ecad_draw::LayerKind::Copper;
            let alpha = if copper {
                alpha * self.style.copper_opacity
            } else {
                alpha
            };
            // A translucent mesh already contains the complete trace. A second
            // hairline or text pass would reapply its alpha at subpixel zoom, so only
            // ink drawn opaque gets one (copper, at `copper_opacity`, never does).
            let schematic = layer.kind == ecad_draw::LayerKind::Schematic;
            let hairlines = schematic || alpha >= 1.0;
            let planar = layer.needs_coverage_mesh();
            let rest = Tint {
                alpha: if planar && net.is_some() {
                    alpha * self.style.others_opacity
                } else {
                    alpha
                },
                ..net_dim
            };
            let ink = |it: &Item| {
                if net.is_some_and(|n| it.net.is_some_and(|i| n.contains(&i))) {
                    Tint::from(alpha)
                } else if dim_sheet && it.owner.is_some_and(|o| selected.covers(o, true)) {
                    Tint::from(1.0)
                } else {
                    rest
                }
            };
            let second_pass = |it: &Item| schematic || ink(it).alpha >= 1.0;
            let Some(prepared) = self.meshes.get(li).and_then(Option::as_ref) else {
                continue;
            };
            let repaint = self.repaint.as_ref();
            if let Some(paper) = repaint.and_then(|r| r.paper(li)) {
                shapes.extend(self.mesh_shape(rect, paper, 1.0).map(egui));
            }
            for (bi, m) in prepared.batches.iter().enumerate() {
                let repaint = repaint.and_then(|r| r.batch(li, bi));
                // The whole layer dimmed, then each highlighted net's coat over it.
                let mut coats = Vec::new();
                if let Some(g) = &m.gpu {
                    // Drawn by the GPU: the layer, then the nets' own items again.
                    shapes.extend(self.gpu_shape(rect, g, rest, None));
                    coats.extend(mask.and_then(|o| self.gpu_shape(rect, g, alpha, Some(o))));
                } else {
                    shapes.extend(self.mesh_shape(rect, &m.mesh, rest).map(egui));
                    // Board coats are stored once per layer.
                    if !schematic {
                        for coat in net
                            .into_iter()
                            .flatten()
                            .filter_map(|&n| prepared.nets.get(n))
                        {
                            coats.extend(self.mesh_shape(rect, coat, alpha).map(egui));
                        }
                    }
                }
                if self.style.nets_on_top {
                    lit.extend(coats);
                } else {
                    shapes.extend(coats);
                }
                if let Some(r) = repaint {
                    shapes.extend(self.mesh_shape(rect, &r.art, 1.0).map(egui));
                }
                if m.min_pen * cam.scale >= 1.5 {
                    if let Some(t) = &m.gpu_text {
                        shapes.extend(self.gpu_shape(rect, t, rest, None));
                    } else {
                        shapes.extend(self.mesh_shape(rect, &m.text_mesh, rest).map(egui));
                    }
                    if let Some(r) = repaint {
                        shapes.extend(self.mesh_shape(rect, &r.text, 1.0).map(egui));
                    }
                } else if hairlines {
                    // Pens thinner than a pixel and a half would break up in an unsmoothed
                    // mesh: draw the glyphs as anti-aliased lines at least a pixel wide.
                    for t in &m.texts {
                        // Plotter text stays legible smaller than outline text does.
                        if t.height * cam.scale < 1.5 || !t.bounds.intersects(&view) {
                            continue;
                        }
                        let it = &layer.items[t.item];
                        if !second_pass(it) {
                            continue;
                        }
                        let color = ink(it).apply(c32(it.color.unwrap_or(layer.color)));
                        // egui fades lines thinner than a pixel, much as KiCad's
                        // anti-aliasing does.
                        let stroke = Stroke::new((t.pen * cam.scale).max(0.6), color);
                        for s in &t.strokes {
                            let line = s.iter().map(|p| to(*p)).collect();
                            shapes.push(egui(Shape::line(line, stroke)));
                        }
                    }
                }
                // Strokes thinner than a pixel vanish from an unsmoothed mesh: draw them as
                // anti-aliased hairlines so outlines such as Edge.Cuts stay visible.
                let lines = if hairlines && m.min_line * cam.scale < 1.0 {
                    &m.lines[..]
                } else {
                    &[]
                };
                for it in lines
                    .iter()
                    .filter(|&&i| self.item_bounds.0[li][i].intersects(&near))
                    .map(|&i| &layer.items[i])
                    .filter(|it| second_pass(it))
                {
                    let color = || ink(it).apply(c32(it.color.unwrap_or(layer.color)));
                    match &it.prim {
                        Prim::Stroke {
                            points,
                            width,
                            closed,
                        } if *width * cam.scale < 1.0 && points.len() >= 2 => {
                            let pts: Vec<Pos2> = points.iter().map(|p| to(*p)).collect();
                            let stroke = Stroke::new(1.0, color());
                            shapes.push(egui(if *closed {
                                Shape::closed_line(pts, stroke)
                            } else {
                                Shape::line(pts, stroke)
                            }));
                        }
                        Prim::Circle {
                            center,
                            radius,
                            width,
                        } if *width > 0.0 && *width * cam.scale < 1.0 => {
                            shapes.push(egui(Shape::circle_stroke(
                                to(*center),
                                radius * cam.scale,
                                Stroke::new(1.0, color()),
                            )));
                        }
                        _ => {}
                    }
                }
                for &i in &m.outline_texts {
                    let it = &layer.items[i];
                    let bounds = self.item_bounds.0[li][i];
                    if let Some(s) = self.text_shape(
                        ui.painter(),
                        rect,
                        it,
                        bounds,
                        layer,
                        view,
                        min_text_px,
                        ink(it),
                    ) {
                        shapes.push(egui(s));
                    }
                }
                for &i in &m.images {
                    let it = &layer.items[i];
                    if let Prim::Image {
                        min,
                        max,
                        image,
                        rotation,
                        opacity,
                    } = it.prim
                        && self.item_bounds.0[li][i].intersects(&view)
                    {
                        let opacity = if opacity.is_finite() {
                            opacity.clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        // World corners are lower-left first. Restore the picture's
                        // own left-to-right direction after reflecting its placement,
                        // as in the SVG writer, for upright and turned pictures alike.
                        let mut corners = ecad_draw::image_corners(min, max, rotation).map(to);
                        if cam.mirrored {
                            corners.swap(0, 1);
                            corners.swap(2, 3);
                        }
                        if let Some(texture) = self.texture(image) {
                            let color = ink(it).image().gamma_multiply(opacity);
                            let mut mesh = Mesh::with_texture(texture);
                            for (pos, (u, v)) in corners.into_iter().zip([
                                (0.0, 1.0),
                                (1.0, 1.0),
                                (1.0, 0.0),
                                (0.0, 0.0),
                            ]) {
                                mesh.vertices.push(Vertex {
                                    pos,
                                    uv: pos2(u, v),
                                    color,
                                });
                            }
                            mesh.add_triangle(0, 1, 2);
                            mesh.add_triangle(0, 2, 3);
                            shapes.push(egui(Shape::mesh(mesh)));
                            continue;
                        }
                        let color = ink(it)
                            .apply(c32(it.color.unwrap_or(layer.color)))
                            .gamma_multiply(opacity);
                        let mime = self
                            .drawing
                            .images
                            .get(image)
                            .map_or("", |m| m.mime.as_str());
                        let mut lines = Vec::new();
                        image_placeholder(ui, &mut lines, corners, mime, color);
                        shapes.extend(lines.into_iter().map(egui));
                    }
                }
            }
        }
        shapes.append(&mut lit);
        // Dim the composed scene once, before selection feedback. Fading every
        // triangle separately would expose joins even on otherwise opaque ink.
        if dim_board {
            shapes.push(egui(Shape::rect_filled(
                rect,
                0.0,
                c32(self.drawing.background).gamma_multiply(0.65),
            )));
        }
        shapes
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the item, where it is drawn and its look"
    )]
    fn text_shape(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        it: &Item,
        bounds: Bounds,
        layer: &DrawLayer,
        view: Bounds,
        min_px: f32,
        tint: Tint,
    ) -> Option<Shape> {
        let Prim::Text {
            text,
            position,
            height,
            bold,
            italic,
            font,
            ..
        } = &it.prim
        else {
            return None;
        };
        // One layout shared with the SVG writer and the text bounds.
        let layout = it.prim.outline_layout(self.camera.mirrored)?;
        // egui sizes fonts by their em; the model gives the cap height.
        let px = layout.em * self.camera.scale;
        // The layout stops growing at the top of the ladder, so large text costs no more.
        if !px.is_finite() || px < min_px || !bounds.expand(*height).intersects(&view) {
            return None;
        }
        let color = tint.apply(c32(it.color.unwrap_or(layer.color)));
        // egui snaps glyph origins and line spacing to pixels at layout. Laying text
        // out at its screen size would move every glyph by up to half a pixel on
        // each zoom step, so words wiggle against their anchors (pin names against
        // the symbol body). Lay text out on a ladder of reference sizes instead and
        // scale that mesh continuously with the drawing; the layout changes only
        // when zoom crosses a rung. Monospaced Altium tables use a grid where both
        // 0.6 em columns and 1.15 em rows have integral pixel sizes.
        let table = *font == TextFont::Mono && layout.baseline_on_anchor;
        let ppp = painter.ctx().pixels_per_point();
        let device = px * ppp;
        let grid = if table {
            let mut grid = 20.0;
            while device > grid * 1.25 && grid < 320.0 {
                grid *= 2.0;
            }
            grid
        } else {
            // Rungs a half octave apart keep the atlas within 19 % of the drawn size.
            let rung = (2.0 * (device / TEXT_RUNG_BASE).log2())
                .round()
                .clamp(-4.0, 10.0);
            TEXT_RUNG_BASE * 2f32.powf(rung * 0.5)
        };
        let (size, zoom) = (grid / ppp, device / grid);
        let (plain, bars) = ecad_draw::font::overbars(text, layout.net_bars);
        let family = if table {
            crate::fonts::table_family(painter.ctx())
        } else {
            crate::fonts::family(self.fonts_ready, *font)
        };
        let mut job =
            egui::text::LayoutJob::simple(plain, FontId::new(size, family), color, f32::INFINITY);
        job.sections[0].format.italics = *italic;
        // Baseline pitch in ems: the shared outline pitch times the text's line spacing.
        let pitch = layout.line_pitch / layout.em;
        job.round_output_to_gui = false;
        if table || (pitch - ecad_draw::OUTLINE_LINE_PITCH).abs() > 1e-4 {
            job.sections[0].format.line_height = Some(size * pitch);
        }
        let galley = painter.layout_job(job);
        let h_align = match layout.h {
            HAlign::Left => egui::Align::Min,
            HAlign::Center => egui::Align::Center,
            HAlign::Right => egui::Align::Max,
        };
        let v_align = match layout.v {
            VAlign::Top => egui::Align::Min,
            VAlign::Middle => egui::Align::Center,
            VAlign::Bottom => egui::Align::Max,
        };
        let angle = layout.angle;
        // The galley's origin is its top-left corner. Offset the requested anchor
        // before rotating, including an Altium baseline measured from the first line.
        let mut pivot = Align2([h_align, v_align]).pos_in_rect(&galley.rect);
        // Every row has the same height and baseline, so any glyph tells where the first
        // baseline is, also when the first line is empty. Without a glyph nothing is drawn.
        let glyph = galley.rows.iter().find_map(|r| r.glyphs.first())?;
        let baseline = galley.rows.first()?.pos.y + glyph.pos.y;
        if let Some(first) = layout.first_baseline {
            // KiCad: the first baseline lies `first` below the anchor, at the galley's em.
            pivot.y = baseline - first / layout.em * size;
        } else if layout.baseline_on_anchor {
            match layout.v {
                VAlign::Bottom => pivot.y = baseline,
                VAlign::Middle if galley.rows.len() == 1 => {
                    pivot.y = baseline - height * self.camera.scale * 0.5 / zoom;
                }
                _ => {}
            }
        }
        let rotation = egui::emath::Rot2::from_angle(angle.to_radians());
        let pos = self.camera.to_screen(rect, *position) - rotation * (pivot.to_vec2() * zoom);
        let mut shape = TextShape::new(pos, galley.clone(), color).with_angle(angle.to_radians());
        // The tessellator rounds the text origin but leaves row offsets alone.
        // Put the subpixel remainder there, in the rotated text's local frame.
        shape.transform(egui::emath::TSTransform::from_scaling(zoom));
        shape.pos = (pos * ppp).round() / ppp;
        let residual = rotation.inverse() * (pos - shape.pos);
        // egui scales rows and meshes but not glyph metrics; scale those too, so
        // the galley describes what is drawn.
        let scaled = Arc::make_mut(&mut shape.galley);
        scaled.mesh_bounds = scaled.mesh_bounds.translate(residual);
        scaled.rect = scaled.rect.translate(residual);
        for row in &mut scaled.rows {
            row.pos += residual;
            for g in &mut Arc::make_mut(&mut row.row).glyphs {
                g.pos = (g.pos.to_vec2() * zoom).to_pos2();
                g.advance_width *= zoom;
                g.line_height *= zoom;
                g.font_ascent *= zoom;
                g.font_height *= zoom;
                g.font_face_ascent *= zoom;
                g.font_face_height *= zoom;
            }
        }
        // Mirrored text: turn the galley over inside its own box, which already lies on the
        // side of the anchor it is drawn on.
        let left_right = |r: Rect| r.min.x + r.max.x;
        if layout.reflected {
            let sum = left_right(scaled.rect);
            scaled.mesh_bounds = reflect_x(scaled.mesh_bounds, sum);
            for row in &mut scaled.rows {
                let width = row.row.size.x;
                row.pos.x = sum - row.pos.x - width;
                let ink = Arc::make_mut(&mut row.row);
                for g in &mut ink.glyphs {
                    g.pos.x = width - g.pos.x - g.advance_width;
                }
                ink.visuals.mesh_bounds = reflect_x(ink.visuals.mesh_bounds, width);
                for v in &mut ink.visuals.mesh.vertices {
                    v.pos.x = width - v.pos.x;
                }
            }
        }
        // Overlapping impressions of translucent ink would blend twice where they overlap.
        let bold = *bold && color.is_opaque();
        if !bold && !bars.contains(&true) {
            return Some(Shape::Text(shape));
        }
        let mut out = vec![Shape::Text(shape.clone())];
        if bold {
            // Thicken the regular face along its local baseline, keeping its advances.
            // Multiple impressions prevent visible gaps even at high magnification.
            let offset = (size * zoom * 0.038).max(0.45);
            let along = if layout.reflected { -offset } else { offset };
            let steps = offset.ceil().clamp(1.0, 4.0) as usize;
            for n in 1..=steps {
                let mut ink = shape.clone();
                ink.pos += rotation * vec2(along * n as f32 / steps as f32, 0.0);
                out.push(Shape::Text(ink));
            }
        }
        // Overbars over the barred characters, in the galley's frame.
        let (sin, cos) = angle.to_radians().sin_cos();
        let origin = pos;
        let rot = |mut p: Pos2| {
            if layout.reflected {
                p.x = left_right(galley.rect) - p.x;
            }
            let p = p * zoom;
            pos2(
                origin.x + p.x * cos - p.y * sin,
                origin.y + p.x * sin + p.y * cos,
            )
        };
        let stroke = Stroke::new((size * zoom / 14.0).max(1.0), color);
        let mut i = 0;
        for row in &galley.rows {
            for g in &row.glyphs {
                if bars.get(i).copied().unwrap_or(false) {
                    let y = row.pos.y + g.font_ascent * 0.08;
                    out.push(Shape::line_segment(
                        [
                            rot(pos2(row.pos.x + g.pos.x, y)),
                            rot(pos2(row.pos.x + g.pos.x + g.advance_width, y)),
                        ],
                        stroke,
                    ));
                }
                i += 1;
            }
            // `bars` has a flag for the newline, which has no glyph.
            if row.ends_with_newline {
                i += 1;
            }
        }
        Some(Shape::Vec(out))
    }

    /// The cross at [`DrawingView::origin`], edged in the background colour so that it reads on
    /// copper and on lines of any colour.
    fn paint_origin(&self, painter: &egui::Painter, rect: Rect) {
        let Some(origin) = self.origin.filter(|p| p.iter().all(|v| v.is_finite())) else {
            return;
        };
        let at = self.camera.to_screen(rect, origin);
        let edge = c32(self.drawing.background);
        for (reach, width, color) in [
            (ORIGIN_ARM + 1.0, 3.5, edge),
            (ORIGIN_ARM, 1.5, self.look.origin),
        ] {
            let stroke = Stroke::new(width, color);
            painter.line_segment([at - vec2(reach, 0.0), at + vec2(reach, 0.0)], stroke);
            painter.line_segment([at - vec2(0.0, reach), at + vec2(0.0, reach)], stroke);
        }
    }
}

/// A frame with both diagonals and the image type, where an embedded image is placed.
fn image_placeholder(
    ui: &Ui,
    shapes: &mut Vec<Shape>,
    corners: [Pos2; 4],
    mime: &str,
    color: Color32,
) {
    let [bl, br, tr, tl] = corners;
    let stroke = Stroke::new(1.0, color);
    shapes.push(Shape::closed_line(corners.to_vec(), stroke));
    shapes.push(Shape::line_segment([tl, br], stroke));
    shapes.push(Shape::line_segment([tr, bl], stroke));
    if tl.distance(tr) > 60.0 && tl.distance(bl) > 16.0 && !mime.is_empty() {
        let galley =
            ui.painter()
                .layout_no_wrap(mime.to_owned(), FontId::proportional(11.0), color);
        let right = (tr - tl).normalized();
        let at = tl + right * 3.0 + (bl - tl).normalized() * 2.0;
        shapes.push(Shape::Text(
            TextShape::new(at, galley, color).with_angle(right.angle()),
        ));
    }
}

/// `r` with every x replaced by `sum - x`.
fn reflect_x(r: Rect, sum: f32) -> Rect {
    Rect::from_min_max(pos2(sum - r.max.x, r.min.y), pos2(sum - r.min.x, r.max.y))
}

#[cfg(test)]
#[path = "../tests/fixture/mod.rs"]
pub(crate) mod fixture;

#[cfg(test)]
mod tests {
    use super::fixture::{Harness, arc, board_view_drawing};
    use super::{DrawingView, GpuLayers, Highlight};
    use ecad_model::layer::Side;

    fn show(h: &mut Harness, v: &mut DrawingView) {
        h.frame_only(|ui| {
            v.show(ui, &Highlight::default(), &[]);
        });
    }

    #[test]
    fn overlay_picking_tracks_the_pin_and_screen_left_tag_at_any_zoom_or_side() {
        use super::{Bounds, Camera2d, Overlay, OverlayKind};
        use egui::{Color32, vec2};

        let mut h = Harness::new();
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let anchor = [18.0, 8.0];
        let pin = Overlay {
            kind: OverlayKind::Point(anchor),
            color: Color32::RED,
            label: Some("42".into()),
            active: false,
        };
        assert!(!view.hit_overlay(&pin, anchor));
        let bounds = Bounds {
            min: [10.0, 5.0],
            max: [30.0, 15.0],
        };
        let zone = Overlay {
            kind: OverlayKind::Zone(bounds),
            ..pin.clone()
        };
        for (mirrored, scale) in [(false, 2.0), (false, 15.0), (true, 2.0), (true, 15.0)] {
            let camera = Camera2d {
                center: [20.0, 10.0],
                scale,
                mirrored,
            };
            view.restore_camera(camera);
            h.frame_only(|ui| {
                view.show(ui, &Highlight::default(), &[pin.clone(), zone.clone()]);
            });
            let rect = view.last_rect;
            let offset =
                |from, x, y| camera.to_world(rect, camera.to_screen(rect, from) + vec2(x, y));
            for (x, y) in [
                (0.0, -18.0),
                (7.0, -18.0),
                (2.0, -6.0),
                (0.0, 0.0),
                (0.0, 4.0),
            ] {
                assert!(view.hit_overlay(&pin, offset(anchor, x, y)));
            }
            assert!(!view.hit_overlay(&pin, offset(anchor, 7.0, -5.0)));
            assert!(!view.hit_overlay(&pin, offset(anchor, 0.0, -32.0)));
            let outer = offset(anchor, 11.5, -18.0);
            assert!(!view.hit_overlay(&pin, outer));
            assert!(view.hit_overlay(
                &Overlay {
                    active: true,
                    ..pin.clone()
                },
                outer
            ));

            let left_top = [if mirrored { 30.0 } else { 10.0 }, 15.0];
            let label = offset(left_top, 11.0, -10.0);
            assert!(view.hit_overlay(&zone, label));
            assert!(!view.hit_overlay(
                &Overlay {
                    label: None,
                    ..zone.clone()
                },
                label
            ));
            assert!(!view.hit_overlay(&zone, offset(left_top, 30.0, -10.0)));
            assert!(view.hit_overlay(&zone, bounds.center()));
            assert!(view.hit_overlay(&zone, offset(left_top, -2.0, 8.0)));
            assert!(!view.hit_overlay(&zone, offset(left_top, -8.0, 8.0)));
        }
    }

    #[test]
    fn marquee_starts_at_the_press_and_survives_releasing_shift() {
        use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, pos2, vec2};
        let ctx = egui::Context::default();
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let frame = |v: &mut DrawingView, modifiers, mut events: Vec<Event>| {
            events.insert(0, Event::ModifiersChanged(modifiers));
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..RawInput::default()
            };
            let mut result = None;
            let mut output = ctx.run_ui(input, |ui| {
                result = Some(v.show(ui, &Highlight::default(), &[]));
            });
            output.textures_delta.clear();
            result.unwrap()
        };
        let press = pos2(100.0, 150.0);
        let release = pos2(700.0, 450.0);
        let button = |pos, pressed, modifiers| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        frame(&mut view, Modifiers::NONE, vec![Event::PointerMoved(press)]);
        let camera = view.camera;
        frame(
            &mut view,
            Modifiers::SHIFT,
            vec![button(press, true, Modifiers::SHIFT)],
        );
        frame(
            &mut view,
            Modifiers::SHIFT,
            vec![Event::PointerMoved(pos2(420.0, 280.0))],
        );
        assert_eq!(view.drag_box, Some(press));
        frame(
            &mut view,
            Modifiers::NONE,
            vec![Event::PointerMoved(release)],
        );
        assert_eq!(view.camera, camera);
        let event = frame(
            &mut view,
            Modifiers::CTRL,
            vec![button(release, false, Modifiers::CTRL)],
        );
        assert!(event.boxed.is_some_and(|owners| !owners.is_empty()));
        assert!(event.additive);
        assert!(view.drag_box.is_none());
    }

    #[test]
    fn replacing_the_drawing_cancels_the_old_marquee_and_missing_active_layer() {
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        view.drag_box = Some(egui::pos2(40.0, 60.0));
        view.active_layer = Some("top_copper".into());
        let mut replacement = board_view_drawing(Side::Top);
        replacement.layers.retain(|l| l.key != "top_copper");
        view.set_drawing(arc(replacement));
        assert!(view.drag_box.is_none());
        assert!(view.active_layer.is_none());
    }

    #[test]
    fn restored_camera_survives_first_frame_then_fit_remains_available() {
        let mut h = Harness::new();
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let camera = super::Camera2d {
            center: [18.0, 12.0],
            scale: 7.0,
            mirrored: true,
        };
        view.restore_camera(camera);
        show(&mut h, &mut view);
        assert_eq!(view.camera, camera);
        view.fit();
        show(&mut h, &mut view);
        assert_ne!(view.camera, camera);
    }

    fn outline_view() -> (Harness, DrawingView, egui::Rect) {
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        view.camera.center = [0.0, 0.0];
        view.camera.scale = 24.0;
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        (Harness::new(), view, rect)
    }

    fn draw_text(
        view: &DrawingView,
        ui: &egui::Ui,
        rect: egui::Rect,
        item: &ecad_draw::Item,
        layer: &ecad_draw::DrawLayer,
        alpha: f32,
    ) -> egui::Shape {
        let bounds = item.bounds();
        view.text_shape(
            ui.painter(),
            rect,
            item,
            bounds,
            layer,
            bounds,
            0.0,
            alpha.into(),
        )
        .expect("text")
    }

    #[test]
    fn altium_table_columns_and_rows_scale_continuously_in_both_directions() {
        use ecad_draw::{Anchor, Item, text_prim};
        use ecad_model::geometry::{HAlign, Point, Text, TextMetrics, TextStyle, VAlign, mm};
        use egui::{Pos2, Rect, Shape, vec2};
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.6, 600.4));
        let label = Text {
            style: TextStyle {
                font: Some("Courier New".into()),
                height: mm(0.66),
                metrics: TextMetrics::Altium,
                ..Default::default()
            },
            ..Text::new(
                "BOOT1 | BOOT0 | Boot mode\n  X   |   0   | User Flash Memory",
                Point::new(0, 0),
            )
        };
        let item = Item::new(text_prim(
            &label,
            0.0,
            Anchor {
                h: HAlign::Left,
                v: VAlign::Top,
            },
            false,
        ));
        v.camera.center = [0.0, 0.0];
        h.frame_only(|ui| {
            let mut width_per_em = None;
            for scale in [
                8.0, 8.12, 8.13, 9.1, 12.0, 23.0, 25.01, 51.0, 24.99, 12.0, 8.13, 8.0,
            ] {
                v.camera.scale = scale;
                let Shape::Text(text) = draw_text(&v, ui, rect, &item, &v.drawing.layers[0], 1.0)
                else {
                    panic!("expected table");
                };
                let rows = &text.galley.rows;
                assert_eq!(rows.len(), 2);
                let origin = text.pos + rows[0].pos.to_vec2();
                assert!(origin.distance(rect.center()) < 0.001);
                assert!(
                    (rows[1].pos.y - rows[0].pos.y - scale * ecad_draw::OUTLINE_LINE_PITCH).abs()
                        < 0.001
                );
                let width = rows[1].size.x / scale;
                assert!((width - *width_per_em.get_or_insert(width)).abs() < 0.001);
            }
        });
    }

    /// Proportional text (Altium pin names) must not wiggle against its anchor while
    /// zooming: glyphs keep their places in ems between layout rungs.
    #[test]
    fn proportional_text_glyphs_scale_with_zoom_against_their_anchor() {
        use ecad_draw::{Anchor, Item, text_prim};
        use ecad_model::geometry::{HAlign, Point, Text, TextMetrics, TextStyle, VAlign, mm};
        use egui::{Pos2, Rect, Shape, vec2};
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.6, 600.4));
        let label = Text {
            style: TextStyle {
                font: Some("Arial".into()),
                height: mm(1.0),
                metrics: TextMetrics::Altium,
                ..Default::default()
            },
            ..Text::new("SPI1_MOSI", Point::new(0, 0))
        };
        let item = Item::new(text_prim(
            &label,
            0.0,
            Anchor {
                h: HAlign::Right,
                v: VAlign::Middle,
            },
            false,
        ));
        v.camera.center = [0.0, 0.0];
        h.frame_only(|ui| {
            // Glyph starts in ems, measured from the anchor, at each scale.
            let mut shot = |scale: f32| {
                v.camera.scale = scale;
                let Shape::Text(text) = draw_text(&v, ui, rect, &item, &v.drawing.layers[0], 1.0)
                else {
                    panic!("expected text");
                };
                let row = &text.galley.rows[0];
                let end = text.pos.x + row.pos.x + row.size.x;
                let starts: Vec<f32> = row
                    .glyphs
                    .iter()
                    .map(|g| (text.pos.x + row.pos.x + g.pos.x - rect.center().x) / scale)
                    .collect();
                (end - rect.center().x, starts)
            };
            let (_, first) = shot(9.0);
            // Fine zoom steps within one rung, as a wheel or pinch gives.
            for step in 1..12 {
                let scale = 9.0 + step as f32 * 0.05;
                let (end, starts) = shot(scale);
                assert!(
                    end.abs() < 0.01,
                    "right end {end} off the anchor at {scale}"
                );
                for (a, b) in first.iter().zip(&starts) {
                    assert!((a - b).abs() < 1e-4, "glyph moved {a} -> {b} at {scale}");
                }
            }
            // Across rungs the right end stays on the anchor.
            for scale in [4.0, 7.3, 13.0, 21.7, 40.0, 95.0] {
                let (end, _) = shot(scale);
                assert!(
                    end.abs() < 0.01,
                    "right end {end} off the anchor at {scale}"
                );
            }
        });
    }

    /// egui clears its font atlas once it is 80 % full; cached text must be laid
    /// out again then, or its glyphs are drawn from texels that now hold other glyphs.
    #[test]
    fn atlas_reset_rebuilds_cached_text() {
        use ecad_draw::{Anchor, DrawLayer, Item, LayerKind, Rgba, text_prim};
        use ecad_model::geometry::{HAlign, Point, Text, TextStyle, VAlign, mm};
        use egui::Shape;

        fn texts<'s>(shapes: &'s [Shape], out: &mut Vec<&'s egui::epaint::TextShape>) {
            for s in shapes {
                match s {
                    Shape::Text(t) => out.push(t),
                    Shape::Vec(v) => texts(v, out),
                    _ => {}
                }
            }
        }

        let mut d = board_view_drawing(Side::Top);
        let mut notes = DrawLayer::new(
            "notes",
            "Notes",
            LayerKind::Other,
            Rgba::hex(0xc0_c0c0),
            true,
        );
        let glyphs: Vec<char> = ('!'..='~').collect();
        for (i, chunk) in glyphs.chunks(24).cycle().take(20).enumerate() {
            let line = Text {
                text: chunk.iter().collect(),
                // Lines overlap so that many stay in view at the largest rungs.
                position: Point::new(0, mm(i as f64 * 0.2)),
                rotation: 0.0,
                style: TextStyle {
                    font: Some("Arial".into()),
                    height: mm(0.4),
                    ..Default::default()
                },
                visible: true,
            };
            let anchor = Anchor {
                h: HAlign::Left,
                v: VAlign::Bottom,
            };
            notes
                .items
                .push(Item::new(text_prim(&line, 0.0, anchor, false)));
        }
        d.layers.push(notes);
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(d));
        show(&mut h, &mut v);
        v.camera.center = [2.0, 2.0];
        let mut full = false;
        for i in 0..2000 {
            // Zooming in lays text out at ever larger rungs of the size ladder.
            v.camera.scale = 6.0 + i as f32 * 0.25;
            show(&mut h, &mut v);
            if h.ctx.fonts(super::atlas_fill_ratio) > 0.8 {
                full = true;
                break;
            }
        }
        assert!(full, "zooming over text fills the atlas");
        let before = h.ctx.fonts(super::atlas_fill_ratio);
        // An idle frame: egui clears the atlas, the camera has not moved.
        show(&mut h, &mut v);
        let after = h.ctx.fonts(super::atlas_fill_ratio);
        assert!(after < before, "the atlas was reset: {before} -> {after}");
        let mut cached = Vec::new();
        texts(&v.screen.as_ref().expect("screen shapes").1, &mut cached);
        assert!(cached.len() >= 10, "text in view: {}", cached.len());
        let (mut glyphs, mut stale) = (0, 0);
        for t in cached {
            let fresh = h.ctx.fonts_mut(|f| f.layout_job((*t.galley.job).clone()));
            for (a, b) in t.galley.rows.iter().zip(&fresh.rows) {
                for (ga, gb) in a.glyphs.iter().zip(&b.glyphs) {
                    glyphs += 1;
                    stale += usize::from(ga.uv_rect != gb.uv_rect);
                }
            }
        }
        assert!(glyphs > 100, "{glyphs} glyphs compared");
        assert_eq!(
            stale, 0,
            "{stale} of {glyphs} cached glyphs point into the old atlas"
        );
    }

    #[test]
    fn outline_text_is_positioned_by_its_rotated_anchor_and_first_baseline() {
        use ecad_draw::{Anchor, Item, text_prim};
        use ecad_model::geometry::{HAlign, Point, Text, TextMetrics, TextStyle, VAlign};
        use egui::{Shape, vec2};
        let (mut h, mut v, rect) = outline_view();
        let label = Text {
            style: TextStyle {
                font: Some("Times New Roman".into()),
                ..Default::default()
            },
            ..Text::new("Example", Point::new(0, 0))
        };
        h.frame_only(|ui| {
            for (angle, mirrored) in [(0.0, false), (90.0, false), (0.0, true)] {
                v.camera.mirrored = mirrored;
                let item = Item::new(text_prim(
                    &label,
                    angle,
                    Anchor {
                        h: HAlign::Right,
                        v: VAlign::Middle,
                    },
                    false,
                ));
                let shape = draw_text(&v, ui, rect, &item, &v.drawing.layers[0], 1.0);
                let Shape::Text(text) = shape else {
                    panic!("expected text");
                };
                // KiCad text: the first baseline sits where KiCad puts it below a middle
                // anchor, measured at the galley's em.
                let layout = item.prim.outline_layout(mirrored).unwrap();
                let first = layout.first_baseline.expect("KiCad text");
                let row = &text.galley.rows[0];
                let baseline = row.pos.y + row.glyphs[0].pos.y;
                let edges = text.galley.rect;
                let pivot = vec2(
                    if mirrored { edges.min.x } else { edges.max.x },
                    baseline - first * v.camera.scale,
                );
                let anchor = text.pos + egui::emath::Rot2::from_angle(text.angle) * pivot;
                assert!(
                    anchor.distance(rect.center()) < 0.01,
                    "{:.4} {:.4} at {angle} {mirrored}",
                    anchor.x,
                    anchor.y
                );
            }
            v.camera.mirrored = false;
            let mut lines = label.clone();
            lines.text = "One\nTwo".into();
            lines.style.metrics = TextMetrics::Altium;
            lines.style.bold = true;
            let item = Item::new(text_prim(
                &lines,
                0.0,
                Anchor {
                    h: HAlign::Left,
                    v: VAlign::Bottom,
                },
                false,
            ));
            let shape = draw_text(&v, ui, rect, &item, v.drawing.layer("extra").unwrap(), 1.0);
            let Shape::Vec(inks) = shape else {
                panic!("expected bold text");
            };
            assert!(inks.len() > 1);
            let Shape::Text(text) = &inks[0] else {
                panic!("expected text");
            };
            assert_eq!(text.galley.rows.len(), 2);
            let row = &text.galley.rows[0];
            let baseline = text.pos.y + row.pos.y + row.glyphs[0].pos.y;
            assert!((baseline - rect.center().y).abs() < 0.01);
        });
    }

    /// PV-CONV-5.3: mirrored outline text, and outline text in a mirrored view, is the picture
    /// of the plain text turned over about its anchor: glyphs, bold ink and overbars alike.
    #[test]
    fn reflected_outline_text_is_the_mirror_image_of_the_plain_text() {
        use ecad_draw::{Anchor, Item, text_prim};
        use ecad_model::geometry::{HAlign, Point, Text, TextStyle, VAlign};
        use egui::{Pos2, Shape};
        // Drawn points: glyph corners with their place in the font texture, and bar ends.
        fn points(shape: &Shape, out: &mut Vec<(Pos2, Pos2)>) {
            match shape {
                Shape::Vec(v) => v.iter().for_each(|s| points(s, out)),
                Shape::Text(t) => {
                    let turn = egui::emath::Rot2::from_angle(t.angle);
                    for row in &t.galley.rows {
                        for v in &row.visuals.mesh.vertices {
                            let at = t.pos + turn * (row.pos + v.pos.to_vec2()).to_vec2();
                            assert!(row.visuals.mesh_bounds.expand(0.01).contains(v.pos));
                            out.push((at, v.uv));
                        }
                    }
                }
                Shape::LineSegment { points, .. } => {
                    out.extend(points.map(|p| (p, Pos2::ZERO)));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        let (mut h, mut v, rect) = outline_view();
        let label = Text {
            style: TextStyle {
                font: Some("Arial".into()),
                bold: true,
                ..Default::default()
            },
            ..Text::new("Left~{R}", Point::new(0, 0))
        };
        h.frame_only(|ui| {
            for align in [HAlign::Left, HAlign::Center, HAlign::Right] {
                let mut draw = |angle: f32, text_mirrored: bool, view_mirrored: bool| {
                    v.camera.mirrored = view_mirrored;
                    let anchor = Anchor {
                        h: align,
                        v: VAlign::Middle,
                    };
                    let item = Item::new(text_prim(&label, angle, anchor, text_mirrored));
                    let layer = v.drawing.layer("extra").unwrap();
                    let shape = draw_text(&v, ui, rect, &item, layer, 1.0);
                    let mut out = Vec::new();
                    points(&shape, &mut out);
                    out
                };
                for angle in [0.0, 30.0, 90.0] {
                    let plain = draw(angle, false, false);
                    assert!(plain.len() > 40, "{}", plain.len());
                    for (what, turned) in [
                        ("text", draw(-angle, true, false)),
                        ("view", draw(angle, false, true)),
                    ] {
                        assert_eq!(plain.len(), turned.len());
                        for ((a, uv), (b, uv_b)) in plain.iter().zip(&turned) {
                            let want = Pos2::new(2.0 * rect.center().x - a.x, a.y);
                            assert!(
                                uv == uv_b && b.distance(want) < 0.02,
                                "{what} {align:?} {angle}: {b:?}, not {want:?}"
                            );
                        }
                    }
                    // Mirrored text in a mirrored view reads normally again.
                    let twice = draw(-angle, true, true);
                    for ((a, _), (b, _)) in plain.iter().zip(&twice) {
                        assert!(a.distance(*b) < 0.02, "{align:?} {angle}: {b:?}, not {a:?}");
                    }
                }
            }
        });
    }

    /// DR-4: overbars on the second line of outline text bar its own characters.
    #[test]
    fn overbars_on_later_lines_cover_their_characters() {
        use ecad_draw::{Anchor, Item, text_prim};
        use ecad_model::geometry::{HAlign, Point, Text, TextStyle, VAlign};
        use egui::Shape;
        let (mut h, v, rect) = outline_view();
        let label = Text {
            style: TextStyle {
                font: Some("Arial".into()),
                ..Default::default()
            },
            ..Text::new("AB\n~{CD}", Point::new(0, 0))
        };
        h.frame_only(|ui| {
            let anchor = Anchor {
                h: HAlign::Left,
                v: VAlign::Top,
            };
            let item = Item::new(text_prim(&label, 0.0, anchor, false));
            let shape = draw_text(&v, ui, rect, &item, &v.drawing.layers[0], 1.0);
            let Shape::Vec(out) = shape else {
                panic!("expected text with overbars");
            };
            let Shape::Text(text) = &out[0] else {
                panic!("expected text");
            };
            let row = &text.galley.rows[1];
            let want: Vec<(f32, f32)> = row
                .glyphs
                .iter()
                .map(|g| {
                    let x = text.pos.x + row.pos.x + g.pos.x;
                    (x, x + g.advance_width)
                })
                .collect();
            let bars: Vec<(f32, f32)> = out
                .iter()
                .filter_map(|s| match s {
                    Shape::LineSegment { points, .. } => Some((points[0].x, points[1].x)),
                    _ => None,
                })
                .collect();
            assert_eq!(bars.len(), want.len(), "{bars:?} vs {want:?}");
            for (b, w) in bars.iter().zip(&want) {
                assert!(
                    (b.0 - w.0).abs() < 0.01 && (b.1 - w.1).abs() < 0.01,
                    "{bars:?} vs {want:?}"
                );
            }
        });
    }

    /// DR-6: see-through ink (copper at `copper_opacity`, faded layers) gets no second
    /// hairline or bold pass, which would blend twice over its coverage mesh.
    #[test]
    fn translucent_ink_gets_no_second_pass() {
        use ecad_draw::{Anchor, Item, text_prim};
        use ecad_model::geometry::{HAlign, Point, Text, TextStyle, VAlign};
        use egui::{Pos2, Rect, Shape, vec2};
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let paths = |shapes: &[Shape]| -> Vec<egui::Color32> {
            let mut out = Vec::new();
            for s in shapes {
                match s {
                    Shape::Path(p) => {
                        if let egui::epaint::ColorMode::Solid(c) = p.stroke.color {
                            out.push(c);
                        }
                    }
                    Shape::Circle(c) => out.push(c.stroke.color),
                    _ => {}
                }
            }
            out
        };
        let mut lines = Vec::new();
        egui::__run_test_ui(|ui| {
            v.camera.fit(rect, &v.drawing.frame);
            // Far enough out that the 0.25 mm tracks are thinner than a pixel.
            v.camera.scale = 3.0;
            lines = paths(&v.build_shapes(ui, rect, &Highlight::default()));
            v.active_layer = Some("top_silkscreen".into());
            lines.extend(paths(&v.build_shapes(ui, rect, &Highlight::default())));
        });
        assert!(!lines.is_empty(), "the opaque hairlines are still drawn");
        let translucent: std::collections::BTreeSet<[u8; 4]> = lines
            .iter()
            .filter(|c| !c.is_opaque())
            .map(egui::Color32::to_array)
            .collect();
        assert!(
            translucent.is_empty(),
            "translucent hairlines: {translucent:?}"
        );

        let mut h = Harness::new();
        v.camera.center = [0.0, 0.0];
        v.camera.scale = 24.0;
        let label = Text {
            style: TextStyle {
                font: Some("Arial".into()),
                bold: true,
                ..Default::default()
            },
            ..Text::new("Bold", Point::new(0, 0))
        };
        h.frame_only(|ui| {
            let anchor = Anchor {
                h: HAlign::Left,
                v: VAlign::Top,
            };
            let item = Item::new(text_prim(&label, 0.0, anchor, false));
            let layer = v.drawing.layer("extra").unwrap();
            let impressions = |alpha: f32| match draw_text(&v, ui, rect, &item, layer, alpha) {
                Shape::Vec(out) => out.len(),
                Shape::Text(_) => 1,
                other => panic!("{other:?}"),
            };
            assert!(impressions(1.0) > 1);
            assert_eq!(impressions(0.8), 1);
        });
    }

    #[test]
    fn paper_grid_follows_the_view_but_omits_dense_or_invisible_lines() {
        use ecad_draw::Grid;
        use egui::{Pos2, Rect, vec2};
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        let mut shapes = Vec::new();
        v.camera.fit(rect, &v.drawing.frame);
        v.paper_grid(rect, Grid::new(0.000_001), &mut shapes);
        assert_eq!(shapes.len(), 0);
        for scale in [10.0, 20.0] {
            v.camera.scale = scale;
            shapes.clear();
            v.paper_grid(rect, Grid::new(2.54), &mut shapes);
            let [egui::Shape::Mesh(lines)] = shapes.as_slice() else {
                panic!("expected grid lines drawn as one mesh");
            };
            let pitch = lines.vertices[8].pos.x - lines.vertices[4].pos.x;
            assert!((pitch - scale * 2.54).abs() < 0.01);
        }
        shapes.clear();
        v.camera.center = [10_000.0, 10_000.0];
        v.paper_grid(rect, Grid::new(2.54), &mut shapes);
        assert_eq!(shapes.len(), 0);
    }

    /// PV-DRAW-1.14: a grid goes through the origin it is given, in its colour, on either side of a board.
    #[test]
    fn a_grid_goes_through_its_origin_in_its_colour() {
        use super::c32;
        use ecad_draw::{Grid, Rgba};
        use egui::epaint::Vertex;
        use egui::{Pos2, Rect, Shape, vec2};
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        v.camera.fit(rect, &v.drawing.frame);
        v.camera.scale = 20.0;
        let origin = [v.drawing.frame.min[0] + 3.17, v.camera.center[1]];
        v.camera.center[0] = origin[0] + 2.0;
        let mut grid = Grid::new(1.27);
        grid.origin = Some(origin);
        grid.color = Some(Rgba([130, 151, 172, 200]));
        for mirrored in [false, true] {
            v.camera.mirrored = mirrored;
            let mut shapes = Vec::new();
            v.paper_grid(rect, grid, &mut shapes);
            let [Shape::Mesh(lines)] = shapes.as_slice() else {
                panic!("expected grid lines drawn as one mesh");
            };
            let place = v.camera.to_screen(rect, origin);
            let colour = |x: f32| {
                let at = |q: &[Vertex]| (q[0].pos.x + 0.5 - x).abs() < 0.01 && q[0].pos.y < 1.0;
                (lines.vertices.chunks(4).find(|q| at(q))).map(|q| q[0].color)
            };
            assert_eq!(colour(place.x), Some(c32(Rgba([130, 151, 172, 200]))));
            let next = place.x + 1.27 * 20.0;
            assert_eq!(colour(next), Some(c32(Rgba([130, 151, 172, 90]))));
        }
    }

    /// A context where the layer shaders cannot be built (GL 2, WebGL 1) reports it through
    /// the paint callbacks; the view then draws its layers as egui triangles.
    #[test]
    fn gpu_failure_falls_back_to_cpu_layers() {
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        v.set_gpu(true);
        let none = Highlight::default();
        let callbacks = |prims: &[egui::ClippedPrimitive]| {
            prims
                .iter()
                .filter(|p| matches!(p.primitive, egui::epaint::Primitive::Callback(_)))
                .count()
        };
        assert!(
            callbacks(&h.frame(|ui| {
                v.show(ui, &none, &[]);
            })) > 0
        );
        // What a paint callback does when the shaders fail to build.
        v.gpu_failed
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let prims = h.frame(|ui| {
            v.show(ui, &none, &[]);
        });
        assert!(!v.gpu(), "fell back");
        assert_eq!(callbacks(&prims), 0);
        assert!(
            v.meshes
                .iter()
                .flatten()
                .flat_map(|l| &l.batches)
                .any(|b| !b.mesh.mesh.indices.is_empty()),
            "CPU layers"
        );
        // A host may ask for it on every frame; the layers stay drawn without the GPU.
        for _ in 0..3 {
            v.set_gpu(true);
            let prims = h.frame(|ui| {
                v.show(ui, &none, &[]);
            });
            assert!(!v.gpu());
            assert_eq!(callbacks(&prims), 0);
        }
        v.retry_gpu();
        v.set_gpu(true);
        assert!(v.gpu(), "a deliberate retry");
    }

    /// PV-V2D-4.1: with `true` many copper layers stay with the CPU, also when they are hidden, and the
    /// host can have them on the GPU all the same.
    #[test]
    fn many_copper_layers_are_left_to_the_cpu_when_the_host_asks() {
        use ecad_draw::LayerKind;
        let board = |copper: usize| {
            let mut d = board_view_drawing(Side::Top);
            let is_copper = |l: &ecad_draw::DrawLayer| l.kind == LayerKind::Copper;
            let layer = d.layers.iter().find(|l| is_copper(l)).unwrap().clone();
            d.layers.retain(|l| !is_copper(l));
            for i in 0..copper {
                let mut l = layer.clone();
                l.key = format!("copper{i}");
                l.visible = i < 2;
                d.layers.push(l);
            }
            DrawingView::new(arc(d))
        };
        let mut h = Harness::new();
        for (copper, choice, on) in [
            (5, GpuLayers::Auto, true),
            (6, GpuLayers::Auto, false),
            (8, true.into(), true),
            (2, false.into(), false),
        ] {
            let mut v = board(copper);
            v.set_gpu(choice);
            let prims = h.frame(|ui| {
                v.show(ui, &Highlight::default(), &[]);
            });
            let callback = |p: &egui::ClippedPrimitive| {
                matches!(p.primitive, egui::epaint::Primitive::Callback(_))
            };
            assert_eq!(v.gpu(), on, "{copper} {choice:?}");
            assert_eq!(prims.iter().any(callback), on, "{copper} {choice:?}");
        }
    }

    /// PV-V2D-4.7: what a job in the background has prepared is not made again by the first frame.
    #[test]
    fn a_view_prepared_in_the_background_has_nothing_left_to_make() {
        for gpu in [false, true] {
            let drawing = arc(board_view_drawing(Side::Top));
            let job = std::thread::spawn(move || {
                let mut v = DrawingView::new(drawing);
                v.set_gpu(gpu);
                v.prepare();
                v
            });
            let mut v = job.join().unwrap();
            let made = |v: &DrawingView| -> Vec<_> {
                let layers = v.drawing.layers.iter().zip(&v.meshes);
                let visible = layers.filter(|(l, _)| v.is_visible(&l.key));
                visible
                    .map(|(_, m)| m.as_ref().map(|m| m.batches.as_ptr()))
                    .collect()
            };
            let before = made(&v);
            assert!(before.len() > 3 && before.iter().all(Option::is_some));
            show(&mut Harness::new(), &mut v);
            assert_eq!(made(&v), before);
        }
    }

    #[test]
    fn a_new_view_follows_the_gpu_default_of_the_context() {
        let mut h = Harness::new();
        let gpu_after = |h: &mut Harness, v: &mut DrawingView| {
            show(h, v);
            v.gpu()
        };
        let view = || DrawingView::new(arc(board_view_drawing(Side::Top)));
        assert!(!gpu_after(&mut h, &mut view()));
        crate::use_gpu(&h.ctx, true);
        assert!(gpu_after(&mut h, &mut view()));
        let mut own = view();
        own.set_gpu(false);
        assert!(!gpu_after(&mut h, &mut own), "the view's own choice wins");
        let mut refused = view();
        assert!(gpu_after(&mut h, &mut refused));
        refused
            .gpu_failed
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for _ in 0..3 {
            assert!(
                !gpu_after(&mut h, &mut refused),
                "the default does not retry"
            );
        }
    }

    /// With `set_gpu`, layers reach the GPU as paint callbacks in world units: no union is
    /// computed, egui gets no layer triangles, and panning re-uploads nothing. A highlighted
    /// net adds a coat callback only on the layers that have that net.
    #[test]
    fn gpu_layers_are_paint_callbacks_without_unions() {
        let d = board_view_drawing(Side::Top);
        let mut h = Harness::new();
        let mut cpu = DrawingView::new(arc(d.clone()));
        let mut gpu = DrawingView::new(arc(d));
        gpu.set_gpu(true);
        assert!(gpu.gpu());
        let count = |prims: &[egui::ClippedPrimitive]| {
            let mut vertices = 0;
            let mut callbacks = 0;
            for p in prims {
                match &p.primitive {
                    egui::epaint::Primitive::Mesh(m) => vertices += m.vertices.len(),
                    egui::epaint::Primitive::Callback(_) => callbacks += 1,
                    egui::epaint::Primitive::Clear(_) => {}
                }
            }
            (vertices, callbacks)
        };
        let none = Highlight::default();
        let (cpu_vertices, cpu_callbacks) = count(&h.frame(|ui| {
            cpu.show(ui, &none, &[]);
        }));
        let (gpu_vertices, gpu_callbacks) = count(&h.frame(|ui| {
            gpu.show(ui, &none, &[]);
        }));
        assert_eq!(cpu_callbacks, 0);
        assert!(gpu_callbacks > 0);
        assert!(gpu_vertices < cpu_vertices, "{gpu_vertices} {cpu_vertices}");
        for m in gpu.meshes.iter().flatten().flat_map(|l| &l.batches) {
            assert!(m.mesh.mesh.indices.is_empty(), "no CPU coat");
            assert!(m.gpu.is_some());
        }
        // A net: one more pass per layer carrying it, and no coats tessellated.
        let net = gpu
            .drawing
            .layers
            .iter()
            .flat_map(|l| &l.items)
            .find_map(|it| it.net)
            .expect("a net");
        let layers_with_net = gpu
            .meshes
            .iter()
            .flatten()
            .flat_map(|l| &l.batches)
            .filter(|m| {
                m.gpu
                    .as_ref()
                    .is_some_and(|g| g.has_any(&super::gpu::NetMask::new(&[net].into(), Some(net))))
            })
            .count();
        let lit = Highlight {
            nets: [net].into(),
            ..Highlight::default()
        };
        let mut layers = |highlight: &Highlight| {
            let mut count = 0;
            h.frame(|ui| {
                let art = gpu.build_art(ui, ui.max_rect(), highlight);
                count = (art.iter())
                    .filter(|art| matches!(art, super::gpu::Art::Layer(_)))
                    .count();
            });
            count
        };
        let plain = layers(&none);
        assert!(
            plain > gpu_callbacks,
            "layers that follow each other are one"
        );
        assert_eq!(layers(&lit), plain + layers_with_net);
        assert!(gpu.meshes.iter().flatten().all(|m| !m.nets.has(net)));
        // Switching back prepares CPU coats again.
        gpu.set_gpu(false);
        let (vertices, callbacks) = count(&h.frame(|ui| {
            gpu.show(ui, &none, &[]);
        }));
        assert_eq!((vertices, callbacks), (cpu_vertices, 0));
    }

    /// DR23: hidden layers are tessellated only once they are shown.
    #[test]
    fn hidden_layers_are_prepared_when_first_shown() {
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let hidden: Vec<usize> = (0..v.drawing.layers.len())
            .filter(|&i| !v.drawing.layers[i].visible)
            .collect();
        assert!(!hidden.is_empty(), "no hidden layer to test");
        show(&mut h, &mut v);
        for &i in &hidden {
            assert!(v.meshes[i].is_none(), "{}", v.drawing.layers[i].key);
        }
        let key = v.drawing.layers[hidden[0]].key.clone();
        v.visible.insert(key, true);
        show(&mut h, &mut v);
        assert!(v.meshes[hidden[0]].is_some());
    }

    fn image_sheet(data: Vec<u8>, rotation: f32, opacity: f32) -> ecad_draw::Drawing {
        use ecad_draw::{DrawLayer, Drawing, Image, Item, LayerKind, Prim, Rgba};
        let mut l = DrawLayer::new("sheet", "s", LayerKind::Schematic, Rgba::hex(0), true);
        l.items.push(Item::new(Prim::Image {
            min: [10.0, 10.0],
            max: [90.0, 60.0],
            image: 0,
            rotation,
            opacity,
        }));
        Drawing {
            targets: ecad_draw::SelectionTargets::default(),
            layers: vec![l],
            frame: ecad_draw::Bounds {
                min: [0.0, 0.0],
                max: [100.0, 70.0],
            },
            background: Rgba::hex(0xff_ffff),
            substrate: None,
            substrate_regions: Vec::new(),
            mirrored: false,
            images: vec![Image {
                mime: "image/png".into(),
                data,
            }],
        }
    }

    #[test]
    fn transparent_pictures_have_no_placeholder() {
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(image_sheet(Vec::new(), 30.0, 0.0)));
        h.frame_only(|ui| {
            let rect = ui.max_rect();
            v.camera.fit(rect, &v.drawing.frame);
            let shapes = v.build_shapes(ui, rect, &Highlight::default());
            assert_eq!(shapes.len(), 0, "{shapes:?}");
            #[cfg(feature = "images")]
            assert!(matches!(v.pictures[0], super::Picture::Pending));
        });
    }

    #[cfg(feature = "images")]
    #[test]
    fn embedded_images_preserve_sheet_order_on_cpu_and_gpu() {
        use ecad_draw::{Item, Prim};
        use egui::Shape;
        let mut d = image_sheet(super::picture::tests::png(4, 2), 0.0, 1.0);
        let wire = Item::new(Prim::Stroke {
            points: vec![[0.0, 40.0], [100.0, 40.0]],
            width: 2.0,
            closed: false,
        });
        d.layers[0].items.insert(0, wire.clone());
        d.layers[0].items.push(wire);
        for gpu in [false, true] {
            let mut h = Harness::new();
            let mut v = DrawingView::new(arc(d.clone()));
            v.set_gpu(gpu);
            h.frame_only(|ui| {
                let rect = ui.max_rect();
                v.camera.fit(rect, &v.drawing.frame);
                let shapes = v.build_shapes(ui, rect, &Highlight::default());
                let order: Vec<_> = shapes
                    .iter()
                    .map(|shape| match shape {
                        Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => "picture",
                        Shape::Mesh(_) if !gpu => "wire",
                        Shape::Callback(_) if gpu => "wire",
                        _ => "unexpected",
                    })
                    .collect();
                assert_eq!(order, ["wire", "picture", "wire"]);
            });
        }
    }

    #[cfg(feature = "images")]
    #[test]
    fn rotated_picture_top_row_stays_readable_in_a_mirrored_view() {
        let mut d = image_sheet(super::picture::tests::png(4, 2), 30.0, 1.0);
        d.mirrored = true;
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(d));
        h.frame_only(|ui| {
            let rect = ui.max_rect();
            v.camera.fit(rect, &v.drawing.frame);
            let shapes = v.build_shapes(ui, rect, &Highlight::default());
            let egui::Shape::Mesh(m) = &shapes[0] else {
                panic!("picture mesh")
            };
            let top = |u| {
                m.vertices
                    .iter()
                    .find(|p| p.uv == egui::pos2(u, 0.0))
                    .unwrap()
                    .pos
            };
            // The same clockwise 30 degree turn as SVG in a mirrored view.
            let row = top(1.0) - top(0.0);
            assert!((row.angle().to_degrees() - 30.0).abs() < 0.01);
        });
    }

    /// DR11: an embedded image is not silently dropped: its frame is drawn.
    #[test]
    fn embedded_images_are_drawn_as_a_framed_placeholder() {
        let mut empty = image_sheet(Vec::new(), 0.0, 1.0);
        empty.layers[0].items.clear();
        let vertices = |d: ecad_draw::Drawing| {
            let mut h = Harness::new();
            let mut v = DrawingView::new(arc(d));
            let mut n = 0;
            for _ in 0..3 {
                n = h
                    .frame(|ui| {
                        v.show(ui, &Highlight::default(), &[]);
                    })
                    .iter()
                    .map(|p| match &p.primitive {
                        egui::epaint::Primitive::Mesh(m) => m.vertices.len(),
                        _ => 0,
                    })
                    .sum::<usize>();
            }
            n
        };
        assert!(vertices(image_sheet(vec![0; 8], 0.0, 1.0)) > vertices(empty) + 8);
    }

    /// DR11, R13: with the `images` feature an embedded PNG or BMP is drawn as a textured
    /// rectangle covering its box; an image that cannot be decoded keeps the placeholder.
    #[cfg(feature = "images")]
    #[test]
    fn embedded_images_are_decoded_into_textures() {
        use super::picture::tests::{bmp, png};
        let drawing = |data| image_sheet(data, 0.0, 1.0);
        // Textured meshes and the screen box they cover.
        let textured = |d: ecad_draw::Drawing| {
            let mut h = Harness::new();
            let mut v = DrawingView::new(arc(d));
            let mut out = Vec::new();
            for _ in 0..2 {
                out = h
                    .frame(|ui| {
                        v.show(ui, &Highlight::default(), &[]);
                    })
                    .into_iter()
                    .filter_map(|p| match p.primitive {
                        egui::epaint::Primitive::Mesh(m)
                            if m.texture_id != egui::TextureId::default() =>
                        {
                            Some(m)
                        }
                        _ => None,
                    })
                    .collect::<Vec<_>>();
            }
            (out, v)
        };
        for data in [png(4, 2), bmp()] {
            let (meshes, v) = textured(drawing(data));
            assert_eq!(meshes.len(), 1);
            let r = v.screen_rect(
                v.last_rect,
                &ecad_draw::Bounds {
                    min: [10.0, 10.0],
                    max: [90.0, 60.0],
                },
            );
            let mut got = egui::Rect::NOTHING;
            for vx in &meshes[0].vertices {
                got.extend_with(vx.pos);
            }
            assert!((got.min - r.min).length() < 0.5 && (got.max - r.max).length() < 0.5);
        }
        let (meshes, _) = textured(drawing(b"broken".to_vec()));
        assert!(meshes.is_empty(), "{meshes:?}");
    }

    #[test]
    fn harness_rail_width_scales_with_view_zoom() {
        use ecad_draw::sheet::{SheetTheme, sheet_drawing};
        use ecad_model::geometry::{Point, Stroke, mm};
        use ecad_model::schematic::{Sheet, Wire};
        use egui::{Pos2, Rect, Shape, vec2};
        let wire = Wire {
            points: vec![Point::ZERO, Point::new(mm(20.0), 0)],
            stroke: Stroke {
                width: mm(0.508),
                ..Default::default()
            },
        };
        let sheet = Sheet {
            harnesses: vec![wire],
            ..Default::default()
        };
        let mut v = DrawingView::new(arc(sheet_drawing(&sheet, &SheetTheme::altium())));
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0));
        v.camera.center = [10.0, 0.0];
        v.prepare();
        for scale in [5.0, 10.0, 20.0] {
            v.camera.scale = scale;
            let Some(Shape::Mesh(mesh)) =
                v.mesh_shape(rect, &v.meshes[0].as_ref().unwrap().batches[0].mesh, 1.0)
            else {
                panic!("expected a harness drawing");
            };
            let bounds = mesh
                .vertices
                .iter()
                .filter(|vertex| vertex.color.a() > 0)
                .fold(Rect::NOTHING, |mut bounds, vertex| {
                    bounds.extend_with(vertex.pos);
                    bounds
                });
            // The 50 mil band around the 20 mil line holds the marks too.
            assert!((bounds.height() - (0.508 + 1.016) * scale).abs() < 0.01);
        }
    }

    #[test]
    fn translucent_layers_keep_one_paint_pass_at_all_scales() {
        use ecad_draw::{DrawLayer, Item, LayerKind, Owner, Prim, Rgba};
        use egui::{Pos2, Rect, Shape, vec2};
        let mut h = Harness::new();
        let mut d = board_view_drawing(Side::Top);
        d.substrate = None;
        d.layers.clear();
        let inks = [Rgba([219, 98, 139, 170]), Rgba([15, 180, 70, 115])];
        for (i, kind) in [LayerKind::Copper, LayerKind::SolderMask]
            .into_iter()
            .enumerate()
        {
            let mut layer = DrawLayer::new(i.to_string(), "Test", kind, inks[i], true);
            for (n, x) in [0.0, 1.0].into_iter().enumerate() {
                layer.items.push(
                    Item::new(Prim::Stroke {
                        points: vec![[x, 0.0], [x + 1.0, 0.0]],
                        width: 0.2,
                        closed: false,
                    })
                    .owner(Some(Owner::Track(n))),
                );
            }
            d.layers.push(layer);
        }
        let mut view = DrawingView::new(arc(d));
        view.camera.center = [1.0, 0.0];
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));
        h.frame_only(|ui| {
            for scale in [1.0, 50.0] {
                view.camera.scale = scale;
                let draw = view.build_shapes(ui, rect, &Highlight::default());
                assert_eq!(
                    draw.len(),
                    2,
                    "a subpixel pass would draw the same ink twice"
                );
                for (i, shape) in draw.iter().enumerate() {
                    let Shape::Mesh(mesh) = shape else {
                        panic!("expected layer mesh")
                    };
                    let ink = if i == 0 {
                        // Copper is see-through at all times.
                        super::c32(inks[i]).gamma_multiply(view.style.copper_opacity)
                    } else {
                        super::c32(inks[i])
                    };
                    assert!(mesh.vertices.iter().all(|v| v.color == ink));
                }
            }
            view.visible.insert("1".into(), false);
            let draw = view.build_shapes(ui, rect, &Highlight::default());
            assert_eq!(draw.len(), 1);
            let hits = view.drawing.hit([1.0, 0.0], 0.01, |l| view.visible[&l.key]);
            assert!(hits.contains(&Owner::Track(0)) && hits.contains(&Owner::Track(1)));
        });
    }

    /// Thin lines are drawn once more, those out of the picture excepted.
    #[test]
    fn hairlines_are_made_for_what_is_in_view() {
        use ecad_draw::{DrawLayer, Item, LayerKind, Prim, Rgba};
        use egui::{Pos2, Rect, Shape, vec2};
        let mut h = Harness::new();
        let mut d = board_view_drawing(Side::Top);
        let ink = Rgba([200, 200, 200, 255]);
        let mut layer = DrawLayer::new("1", "thin", LayerKind::Other, ink, true);
        for x in [0.0, 9.99, 10.01, 200.0] {
            layer.items.push(Item::new(Prim::Stroke {
                points: vec![[x, -1.0], [x, 1.0]],
                width: 0.001,
                closed: false,
            }));
        }
        d.layers = vec![layer];
        d.substrate = None;
        let mut view = DrawingView::new(arc(d));
        view.camera.center = [0.0; 2];
        view.camera.scale = 30.0;
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0));
        h.frame_only(|ui| {
            let shapes = view.build_shapes(ui, rect, &Highlight::default());
            let lines = shapes.iter().filter(|s| !matches!(s, Shape::Mesh(_)));
            // The one just outside the border still reaches into the picture.
            assert_eq!(lines.count(), 3);
        });
    }

    #[test]
    fn a_resting_pointer_is_picked_once() {
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        show(&mut h, &mut v);
        h.hover(250.0, 220.0);
        show(&mut h, &mut v);
        assert_eq!(v.hit_scans, 1);
        for _ in 0..5 {
            show(&mut h, &mut v);
        }
        assert_eq!(
            v.hit_scans, 1,
            "idle frames with a resting pointer pick nothing again"
        );
        h.hover(260.0, 220.0);
        show(&mut h, &mut v);
        assert_eq!(v.hit_scans, 2, "a moved pointer picks again");
        let key = v.drawing().layers[0].key.clone();
        v.visible.insert(key, false);
        show(&mut h, &mut v);
        assert_eq!(v.hit_scans, 3, "hiding a layer picks again");
    }

    #[test]
    fn owner_bounds_for_picking_follow_visibility() {
        let mut h = Harness::new();
        let mut v = DrawingView::new(arc(board_view_drawing(Side::Top)));
        show(&mut h, &mut v);
        let first = v.pick_owners.as_ref().map(|(k, _)| *k);
        show(&mut h, &mut v);
        assert_eq!(v.pick_owners.as_ref().map(|(k, _)| *k), first);
        let key = v.drawing().layers[0].key.clone();
        v.visible.insert(key, false);
        show(&mut h, &mut v);
        assert_ne!(v.pick_owners.as_ref().map(|(k, _)| *k), first);
    }
}
