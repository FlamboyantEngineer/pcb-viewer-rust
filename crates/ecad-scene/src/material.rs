//! What a scene is made of, as a host says it: materials of solids and faces, and the interfaces
//! between them, held against the scene.
//!
//! The host owns every assignment. Nothing here guesses a material from a colour or a name, and
//! nothing here changes an assignment.
//!
//! ```
//! use ecad_scene::Scene3dData;
//! use ecad_scene::material::{Assignment, Material, MaterialMap, RegionState};
//! # let mut mesh = pcb_scene3d::mesh::Mesh::new("shield", 0);
//! # mesh.triangle([0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]);
//! # let built = pcb_scene3d::Scene { meshes: vec![mesh], ..Default::default() };
//!
//! let scene = Scene3dData::board_only(&built);
//! let steel = Material::new("steel-304", "Stainless steel 304");
//! let mut map = MaterialMap {
//!     assignments: vec![Assignment::new(&scene.regions()[0], &steel)],
//!     materials: vec![steel],
//!     ..MaterialMap::default()
//! };
//! assert_eq!(map.check(&scene).regions()[0].state, RegionState::Assigned);
//!
//! // Without its assignment the solid is still listed, as one that lacks a material.
//! map.assignments.clear();
//! assert_eq!(map.check(&scene).regions()[0].state, RegionState::Missing);
//! ```

pub(crate) mod check;
mod interface;
mod map;
pub(crate) mod region;

pub use check::{Checked, CheckedInterface, CheckedRegion, Group, Problem, RegionState};
pub use interface::{ContactPatch, Interface, InterfaceSide, Link};
pub use map::{Assignment, Basis, Material, MaterialMap};
pub use region::{Feature, GeometryRevision, Part, Region, RegionId};
