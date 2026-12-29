//! The scene, the camera and what cuts, shows and picks it.

mod cache;
pub(crate) mod camera;
pub(crate) mod clip;
mod coats;
pub(crate) mod cut;
pub(crate) mod data;
#[cfg(any(feature = "glb", feature = "picture"))]
mod export;
pub(crate) mod grid;
pub(crate) mod instance;
pub(crate) mod layers;
mod net;
pub(crate) mod picking;
mod progressive;
pub(crate) mod raycast;
mod replace;
pub mod snapshot;
mod stream;
mod surface;
pub(crate) mod wire;

pub use cache::{ModelCache, PreparedModel};
pub use camera::{CubeArrow, CubePlace, OrbitCamera, Projection, ViewPreset, ray_box};
pub use clip::Clip;
pub use data::{CpuMesh, MeshId, Scene3dData, triangles_text};
pub use layers::{InstanceLook, LayerVisibility, SceneState};
pub use net::{NetHighlighter, NetOverlay};
pub use pcb_scene3d::SceneLayer;
pub use pcb_scene3d::loaders::MemoryModels;
pub use progressive::ComponentBatches;
pub use raycast::{Hit, Raycaster};
pub use snapshot::SceneSnapshot;
pub use stream::ModelStream;
pub use surface::Surface;

pub(crate) use data::{EMPTY_BOX, grow, m32, next_generation};
pub(crate) use picking::{BufferKey, Buffers};
