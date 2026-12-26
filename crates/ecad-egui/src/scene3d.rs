//! A 3D board viewer drawn with OpenGL (native) or WebGL 2 (web) inside egui.
//!
//! The app must run eframe with the glow renderer and a depth buffer
//! (`NativeOptions::depth_buffer = 24`, `WebOptions::depth_buffer = 24`).

mod align;
mod cache;
mod camera;
mod clicks;
mod clip;
mod coats;
mod cube;
pub(crate) mod cut;
mod data;
mod draw;
mod edit;
mod fields;
mod flat;
mod gizmo;
#[expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]
mod gl;
pub(crate) mod grid;
mod handle;
mod highlight;
mod hold;
mod hover;
mod instance;
mod layers;
#[cfg(feature = "legend")]
mod legend;
mod look;
mod marks;
mod materials;
mod measure;
mod models;
mod motion;
mod net;
mod order;
pub(crate) mod picking;
mod press;
mod profile;
mod progressive;
mod replace;
mod samples;
mod screen;
#[expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]
mod store;
mod stream;
mod surface;
mod tool;
mod tool_look;
mod turn;
mod vectors;
mod view;
pub(crate) mod wire;

pub use cache::{ModelCache, PreparedModel};
pub use camera::{CubeArrow, CubePlace, OrbitCamera, Projection, ViewPreset};
pub use clip::Clip;
pub use cube::{CubeNames, ViewCube};
pub use data::{CpuMesh, MeshId, Scene3dData, triangles_text};
pub use handle::{PlaneEvent, PlaneGrip, PlaneHandle};
pub use highlight::{HighlightedMesh, MeshHighlight};
pub use layers::{InstanceLook, LayerRow, LayerVisibility, SceneState};
#[cfg(feature = "legend")]
pub use legend::{scene_controls, scene_legend, scene_legend_within};
pub use look::NET_FADE;
pub use marks::{Overlay3d, SceneContext};
pub use models::MemoryModels;
pub use net::{NetHighlighter, NetOverlay};
pub use picking::Hit;
pub use progressive::ComponentBatches;
pub use stream::ModelStream;
pub use surface::Surface;
pub use tool::{HandlesOf, NoHandles};
pub use tool_look::{Scene3dLook, SceneWord};
pub use view::{GpuMemory, Scene3dEvents, Scene3dView, Uploads};

pub use crate::assembly::{
    AlignPicks, AlignState, AlignStep, AssemblyEvent, AssemblySettings, Axis, DragState,
    FeatureFilter, Handle, MovingPick,
};
pub use crate::measure::{
    Annotation, MeasureEvent, MeasurePrompt, MeasureSettings, MeasureState, PickFilter,
};
pub use pcb_scene3d::SceneLayer;

pub(crate) use camera::ray_box;
pub(crate) use data::{EMPTY_BOX, grow, place_key};
pub(crate) use draw::{BufferKey, out_of_view};
pub(crate) use store::{Orphan, abandon, free_orphans};
pub(crate) use tool_look::english;
pub(crate) use view::Remembered;

use data::{m32, next_generation, normal_matrix};
use layers::Filter;
use look::is_drawn_as_lines;
#[cfg(test)]
use look::material;
use view::{PickKey, Shown};
