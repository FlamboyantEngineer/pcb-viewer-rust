//! Interactive [egui] viewers for [`ecad_model`] designs.
//!
//! - [`canvas::DrawingView`] shows an [`ecad_draw::Drawing`] (a board seen from either side, or
//!   a schematic sheet) with pan, zoom, layer visibility, picking, box selection, net
//!   highlighting and review-marker overlays.
//! - `legend::layer_legend` (feature `legend`) lists a view's layers with visibility toggles, in
//!   the `rusty-components` design system.
//! - [`scene3d::Scene3dView`] shows a board in 3D with its component models, using OpenGL
//!   natively and WebGL 2 on the web.
//!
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

pub mod camera;
pub mod canvas;
pub mod fonts;
mod glsl;
#[cfg(feature = "legend")]
pub mod legend;
pub mod scene3d;

pub use camera::Camera2d;
pub use canvas::{
    DrawingView, Highlight, LayerStyle, NET_DIM, NavigationScheme, Overlay, OverlayKind,
    SelectionLook, ViewEvents,
};
#[cfg(feature = "legend")]
pub use legend::layer_legend;
#[cfg(feature = "legend")]
pub use scene3d::scene_legend;
pub use scene3d::{
    ComponentBatches, MemoryModels, NET_FADE, NetHighlighter, NetOverlay, OrbitCamera, Projection,
    Scene3dData, Scene3dEvents, Scene3dView, ViewPreset,
};
pub use scene3d::{
    LayerRow, LayerVisibility, ModelCache, ModelStream, Overlay3d, PreparedModel, SceneContext,
    SceneLayer, SceneState, triangles_text,
};

/// Whether a view takes the keys pressed: the one under the pointer and the one that has the
/// keyboard focus do, never what is typed in a text field or meant as a shortcut of the
/// application.
fn takes_keys(view: &egui::Response) -> bool {
    let shortcut = view
        .ctx
        .input(|i| i.modifiers.ctrl || i.modifiers.command || i.modifiers.alt);
    (view.hovered() || view.has_focus()) && !shortcut && !view.ctx.text_edit_focused()
}
