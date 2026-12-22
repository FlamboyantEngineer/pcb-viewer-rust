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
pub use scene3d::{
    ComponentBatches, MemoryModels, NET_FADE, NetHighlighter, NetOverlay, OrbitCamera, Projection,
    Scene3dData, Scene3dEvents, Scene3dView, ViewPreset,
};
