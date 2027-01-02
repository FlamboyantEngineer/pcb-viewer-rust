//! Interactive [egui] viewers for [`ecad_model`] designs.
//!
//! - [`canvas::DrawingView`] shows an [`ecad_draw::Drawing`] (a board seen from either side, or
//!   a schematic sheet) with pan, zoom, layer visibility, picking, box selection, net
//!   highlighting and review-marker overlays.
//! - `legend::layer_legend` (feature `legend`) lists a view's layers with visibility toggles, in
//!   the `rusty-components` design system.
//! - `item::ItemView` (feature `legend`) shows the symbol, footprint and 3D model of a library part
//!   beside each other.
//! - `form::parameter_form` (feature `generate`) shows the parameters of an `ecad_generate::Generator` as a form.
//! - [`scene3d::Scene3dView`] shows a board in 3D with its component models, using OpenGL
//!   natively and WebGL 2 on the web.
//!
//! - [`field`] puts sampled fields on the surfaces of both views and reads them back.
//! - [`section`] cuts a scene open with a plane and shows what lies in it.
//! - [`contact`] lists what touches, nearly touches or overlaps in an assembly, and shows it.
//! - [`material`] colours a scene by the materials a host gives and shows its interfaces.
//! - [`review`] plays frames, compares two fields and keeps a view for later.
//! - [`assembly`] places boards and parts, by hand in the 3D view or by calculation.
//! - [`measure`] measures distances, clearances, angles, radii and areas in a 3D scene.
//! - [`fonts`] adds outline fonts metric-compatible with Arial and Times New Roman.
//!
//! A host keeps a view and shows it every frame:
//!
//! ```
//! use std::sync::Arc;
//! use ecad_egui::{DrawingView, Highlight};
//!
//! let board = ecad_model::Board::default();
//! let drawing = ecad_draw::board::board_drawing(&board, &Default::default());
//! let mut view = DrawingView::new(Arc::new(drawing));
//!
//! let ctx = egui::Context::default();
//! let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
//!     let events = view.show(ui, &Highlight::default(), &[]);
//!     assert!(events.clicked.is_none());
//! });
//! # output.textures_delta.clear();
//! ```
//!
//! Specifications: [2D view](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/VIEW-2D.md), [3D view](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/VIEW-3D.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

/// Placing the boards and parts of an assembly: [`ecad_scene::assembly`].
pub mod assembly {
    pub use ecad_scene::assembly::*;
    pub(crate) use ecad_scene::internal::{Drawn, is_body, trimmed};
}
mod background {
    pub(crate) use ecad_scene::internal::{Background, Wake, WorkProgress as Progress};
}
pub mod camera;
pub mod canvas;
pub mod contact;
pub mod field;
pub mod fonts;
#[cfg(feature = "generate")]
pub mod form;
mod glsl;
#[cfg(feature = "legend")]
pub mod item;
#[cfg(feature = "legend")]
pub mod legend;
pub mod material;
/// Measuring in a 3D scene: [`ecad_scene::measure`].
pub mod measure {
    pub(crate) use ecad_scene::internal::{REST, stretch};
    pub use ecad_scene::measure::*;
}
pub mod navigation;
mod offscreen;
mod plate;
pub mod review;
mod route;
pub mod scene3d;
pub mod section;
/// Clearance and creepage in a 3D scene: [`ecad_scene::spacing`].
pub mod spacing {
    pub use ecad_scene::spacing::*;
}
mod words;

/// The scene, the camera, alignment and measuring without a window. Its types are here under their old paths
/// too.
pub use ecad_scene;

pub use camera::Camera2d;
pub use canvas::{
    BoxArea, Dimension, DrawingLook, DrawingView, FitArea, GpuLayers, Highlight, KeptDimensions,
    LayerStyle, NET_DIM, Overlay, OverlayKind, OverlayLook, Ruler, RulerPrompt, RulerState,
    SelectionLook, ViewEvents, ViewPadLabels, ViewState,
};
/// What [`DrawingView::pickable`] is made of.
pub use ecad_draw::{OwnerKind, OwnerKinds};
pub use field::{FieldLayer, FieldPlane, Pin, Probe, SurfaceMesh, Surroundings, color_legend};
#[cfg(feature = "legend")]
pub use item::{FootprintControls, ItemEvents, ItemModel, ItemPanes, ItemView};
#[cfg(feature = "legend")]
pub use legend::{NavigationLegend, drawing_controls, layer_legend, navigation_legend};
pub use material::{MaterialMap, MaterialView, material_legend, material_sign};
pub use navigation::{Gesture, GestureInput, Gestures, NavigationScheme, ViewKind};
pub use route::Route;
pub use scene3d::{
    Clip, GpuMemory, HighlightedMesh, HighlightedSurface, MemoryModels, MeshHighlight, MeshId,
    NET_FADE, NetHighlighter, NetOverlay, OrbitCamera, PlaneEvent, PlaneGrip, PlaneHandle,
    Projection, Scene3dData, Scene3dEvents, Scene3dLook, Scene3dView, SceneWord, Uploads,
    ViewPreset,
};
pub use scene3d::{CubeArrow, CubeNames, CubePlace, ViewCube};
pub use scene3d::{
    HandlesOf, Hit, InstanceLook, LayerRow, LayerVisibility, ModelCache, ModelStream, NoHandles,
    Overlay3d, PreparedModel, SceneContext, SceneLayer, SceneState, run_unpainted, triangles_text,
};
#[cfg(feature = "legend")]
pub use scene3d::{scene_controls, scene_legend, scene_legend_with_overlays, scene_legend_within};
pub use section::{
    AxisSection, Section, SectionEvents, SectionPlane, SectionView, section_controls,
};
pub use words::{
    ContactWord, FieldWord, FormWord, MaterialWord, PlayWord, SectionWord, Translation, ViewWord,
    translate,
};

/// Whether a view takes the keys pressed: the one under the pointer and the one that has the
/// keyboard focus do, never what is typed in a text field or meant as a shortcut of the
/// application.
///
/// The views decide by it over their own keys (Home, the arrows, plus and minus). A host uses it
/// for the keys that it adds to a view, with the response the view reported. It must not ask
/// whether *any* widget has the focus, because a click gives the focus to the view itself:
///
/// ```
/// # let ctx = egui::Context::default();
/// # let drawing = ecad_draw::board::board_drawing(&Default::default(), &Default::default());
/// # let mut view = ecad_egui::DrawingView::new(drawing.into());
/// # let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
/// let events = view.show(ui, &Default::default(), &[]);
/// let ours = events.response.as_ref().is_some_and(ecad_egui::takes_keys);
/// if ours && ui.input(|i| i.key_pressed(egui::Key::F)) {
///     view.fit();
/// }
/// # });
/// # output.textures_delta.clear();
/// ```
pub fn takes_keys(view: &egui::Response) -> bool {
    let shortcut = view
        .ctx
        .input(|i| i.modifiers.ctrl || i.modifiers.command || i.modifiers.alt);
    (view.hovered() || view.has_focus()) && !shortcut && !view.ctx.text_edit_focused()
}

fn gpu_default_id() -> egui::Id {
    egui::Id::unique("ecad-egui gpu default")
}

/// Whether 2D views shown in `ctx` keep their layers on the GPU when their host does not say
/// otherwise with [`DrawingView::set_gpu`]. Off until this is called. Call it with `true`
/// ([`GpuLayers::On`]) once the application paints with egui's `glow` renderer; the views draw
/// nothing on another one.
pub fn use_gpu(ctx: &egui::Context, layers: impl Into<GpuLayers>) {
    let layers = layers.into();
    ctx.data_mut(|d| d.insert_temp(gpu_default_id(), layers));
}

fn gpu_default(ctx: &egui::Context) -> GpuLayers {
    ctx.data(|d| d.get_temp(gpu_default_id()))
        .unwrap_or_default()
}

/// Frees the buffers and textures that dropped 2D and 3D views left in `gl`. A paint of any of
/// these views does so by itself; call this, on the thread that paints, when the last one was
/// closed and only other content is shown. The context must be current. A host that has no access
/// to it calls [`free_dropped_on_paint`].
pub fn free_dropped(gl: &std::sync::Arc<egui_glow::glow::Context>) {
    canvas::gpu::sweep(gl);
    scene3d::free_orphans(gl);
}

/// [`free_dropped`] with the next paint of `ctx`, when egui has made the OpenGL context current.
/// Call it once in the frame after the last view was closed.
pub fn free_dropped_on_paint(ctx: &egui::Context) {
    let sweep = egui_glow::CallbackFn::new(|_, painter| free_dropped(painter.gl()));
    let painter = ctx.layer_painter(egui::LayerId::background());
    painter.add(egui::PaintCallback {
        // egui leaves out a callback without an area.
        rect: egui::Rect::from_min_size(ctx.content_rect().min, egui::Vec2::splat(1.0)),
        callback: std::sync::Arc::new(sweep),
    });
}
