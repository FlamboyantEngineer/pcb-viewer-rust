//! A 3D board viewer drawn with OpenGL (native) or WebGL 2 (web) inside egui.
//!
//! The app must run eframe with the glow renderer and a depth buffer
//! (`NativeOptions::depth_buffer = 24`, `WebOptions::depth_buffer = 24`).

mod align;
mod chunks;
pub(crate) mod clicks;
mod cube;
mod draw;
mod edit;
mod fields;
#[cfg(test)]
mod fixture;
mod flat;
mod gizmo;
#[expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]
mod gl;
mod handle;
mod hidden;
mod highlight;
mod hold;
mod hover;
mod layers;
#[cfg(feature = "legend")]
mod legend;
mod look;
mod marks;
mod materials;
mod measure;
mod motion;
mod order;
mod painting;
pub(crate) mod picking;
mod pointed;
mod press;
mod profile;
mod samples;
mod screen;
mod setup;
#[expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]
mod store;
mod stream;
mod tool;
mod tool_look;
mod turn;
mod vectors;
mod view;

/// What this crate needs of [`ecad_scene`] beyond its public types, by the names of its modules.
mod camera {
    pub(super) use ecad_scene::internal::{Angles, Direction, PARALLEL_BACK};
}
mod clip {
    pub(super) use ecad_scene::Clip;
    pub(super) use ecad_scene::internal::Equations;
}
pub(crate) mod cut {
    pub(crate) use ecad_scene::internal::{
        Cap, CutFrame, Cuts, Cutter, Placed, Rank, SHADING, muted,
    };
}
mod instance {
    pub(super) use ecad_scene::internal::{join, joined};
}
pub(crate) mod wire {
    pub(crate) use ecad_scene::internal::{edges, ink, outline, shared_edges};
}

pub use cube::{CubeNames, ViewCube};
pub use handle::{PlaneGrip, PlaneHandle};
pub use highlight::{HighlightedMesh, HighlightedSurface, MeshHighlight};
pub use layers::LayerRow;
#[cfg(feature = "legend")]
pub use legend::{scene_controls, scene_legend, scene_legend_with_overlays, scene_legend_within};
pub use look::NET_FADE;
pub use marks::{Overlay3d, SceneContext};
pub use painting::run_unpainted;
pub use setup::{Placement, SetupAnchor, SetupMarker};
pub use tool::{HandlesOf, NoHandles};
pub use tool_look::{Scene3dLook, SceneWord};
pub use view::{GpuMemory, Scene3dEvents, Scene3dView, Uploads};

pub use crate::section::PlaneEvent;
pub use ecad_scene::{
    Clip, CpuMesh, CubeArrow, CubePlace, Hit, InstanceLook, LayerVisibility, MemoryModels, MeshId,
    ModelCache, ModelStream, NetHighlighter, NetOverlay, OrbitCamera, PreparedModel, Projection,
    Scene3dData, SceneLayer, SceneState, Surface, ViewPreset, triangles_text,
};

pub use crate::assembly::{
    AlignPicks, AlignState, AlignStep, AssemblyEvent, AssemblySettings, Axis, DragState,
    FeatureFilter, Handle, MovingPick,
};
pub use crate::measure::{
    Annotation, MeasureEvent, MeasurePrompt, MeasureSettings, MeasureState, PickFilter,
};

pub(crate) use draw::out_of_view;
#[cfg(test)]
use ecad_scene::internal::m32;
use ecad_scene::internal::normal_matrix;
pub(crate) use ecad_scene::internal::{BufferKey, EMPTY_BOX, Looks, extent, grow};
pub(crate) use store::{Orphan, Resident, abandon, bytes_of, free_orphans};
pub(crate) use view::Remembered;

use ecad_scene::internal::{Filter, Shown};
use look::is_drawn_as_lines;
use view::PickKey;
