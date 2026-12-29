//! What a scene is made of, as a host says it: materials of solids and faces, and the interfaces
//! between them, shown in the 3D view.
//!
//! The host owns every assignment. Nothing here guesses a material from a colour or a name, and
//! nothing here changes an assignment: showing, hiding and selecting are kept in a [`MaterialView`],
//! apart from the [`MaterialMap`].
//!
//! ```
//! use ecad_egui::material::{Assignment, Material, MaterialMap, RegionState};
//! use ecad_egui::scene3d::Scene3dData;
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
//!
//! A host gives the map to [`Scene3dView::set_materials`](crate::Scene3dView::set_materials), turns
//! [`Scene3dView::material_view`](crate::Scene3dView::material_view) on and shows a
//! [`material_legend`] beside the view.

mod legend;
pub(crate) mod look;
mod view;

pub(crate) use ecad_scene::internal::area_in_scene;
pub(crate) use ecad_scene::internal::material::{Cover, Memory, interface_of};
pub use ecad_scene::material::*;
pub use legend::{material_legend, material_sign};
pub(crate) use look::{Mark, Sign, colors, paint_sign, patch_step, period};
pub use look::{material_slots, region_colors};
pub use view::{Channel, Coloring, MaterialEvent, MaterialView, Others};
