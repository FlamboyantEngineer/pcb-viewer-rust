//! 3D scenes of boards and models without a window: what is there, where it is and what follows from
//! it. `ecad-egui` shows these scenes and works on them with the same calculations, so a program, a
//! service or an agent gets the numbers that a person sees.
//!
//! - [`Scene3dData`] holds the meshes of a board, a model or an assembly of them, with names that stay.
//! - [`OrbitCamera`], [`Clip`] and [`section::SectionPlane`] say how a scene is looked at and cut open.
//! - [`Raycaster`] tells what a click meets.
//! - [`ModelCache`], [`MemoryModels`] and [`ModelStream`] load the models of a board.
//! - [`assembly`] finds faces and edges and places parts by them.
//! - [`measure`] measures distances, clearances, angles, radii and areas.
//! - [`contact`] gives the bodies of a scene and the clearances between its instances.
//! - [`spacing`] finds the shortest clearance and creepage between nets, packages and housings.
//! - [`material`] names the solids of a scene and checks the materials that a host gives them.
//! - [`field`] puts sampled fields on surfaces and planes and finds hot spots, gaps, profiles and
//!   differences.
//! - [`SceneSnapshot`] is a scene as plain data, to be saved and restored without its files.
//! - `Scene3dData::to_glb` writes a scene for other programs and `Scene3dData::picture` draws it, with the
//!   features `glb` and `picture`.
//!
//! The [README](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/crates/ecad-scene/README.md)
//! aligns two parts and measures between them.
//!
//! Specifications: [assemblies](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/ASSEMBLY.md),
//! [measurement](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/MEASURE.md),
//! [3D view](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/VIEW-3D.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod assembly;
mod background;
pub mod contact;
pub mod field;
#[doc(hidden)]
pub mod internal;
pub mod material;
pub mod measure;
mod name;
mod scene3d;
pub mod section;
pub mod spacing;
/// The parts of a [`SceneSnapshot`].
pub mod snapshot {
    pub use crate::scene3d::snapshot::{
        SavedGeometry, SavedInstance, SavedMesh, SavedMissing, SavedPart, SavedRest, SceneSnapshot,
    };
    pub use pcb_scene3d::SnapshotError;
}

pub use background::Wake;
pub use name::ParseNameError;
pub use pcb_scene3d::SceneLayer;
pub use scene3d::{
    Clip, CpuMesh, CubeArrow, CubePlace, Hit, InstanceLook, LayerVisibility, MemoryModels, MeshId,
    ModelCache, ModelStream, NetHighlighter, NetOverlay, OrbitCamera, PreparedModel, Projection,
    Raycaster, Scene3dData, SceneSnapshot, SceneState, Surface, ViewPreset, ray_box,
    triangles_text,
};

/// The example of the README.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
