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

mod check;
mod interface;
mod legend;
mod look;
mod region;
mod view;

pub use check::{Checked, CheckedInterface, CheckedRegion, Group, Problem, RegionState};
pub(crate) use check::{Cover, Memory, interface_of};
pub(crate) use interface::Mark;
pub use interface::{ContactPatch, Interface, InterfaceSide, Link};
pub use legend::material_legend;
pub(crate) use look::{Sign, colors, paint_sign, period};
pub(crate) use region::area_in_scene;
pub use region::{Feature, GeometryRevision, Part, Region, RegionId};
pub use view::{Channel, Coloring, MaterialEvent, MaterialView, Others};

use std::sync::Arc;

use egui::Color32;

/// A material as the host names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Material {
    /// What assignments refer to.
    pub id: Arc<str>,
    /// Rises when the host changes the material. An assignment made for another revision is stale.
    pub revision: u64,
    /// The name shown.
    pub name: Arc<str>,
    /// The host's own colour for it, used with [`Coloring::Given`].
    pub color: Option<Color32>,
}

impl Material {
    /// A material of revision 0 without a colour of its own.
    pub fn new(id: &str, name: &str) -> Self {
        Self {
            id: id.into(),
            revision: 0,
            name: name.into(),
            color: None,
        }
    }
}

/// How sure the host is of an assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Basis {
    /// Known.
    #[default]
    Confirmed,
    /// Taken to be so, and to be looked at.
    Estimated,
    /// The host's sources disagree.
    Conflicting,
}

/// The material of one solid or face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assignment {
    /// What it is of.
    pub region: RegionId,
    /// The geometry it was made for ([`Region::geometry`]).
    pub geometry: GeometryRevision,
    /// [`Material::id`].
    pub material: Arc<str>,
    /// The [`Material::revision`] it was made for.
    pub material_revision: u64,
    /// How sure it is.
    pub basis: Basis,
    /// Where it comes from, for a person.
    pub provenance: Option<Arc<str>>,
}

impl Assignment {
    /// A confirmed assignment for the geometry that `region` has now.
    pub fn new(region: &Region, material: &Material) -> Self {
        Self {
            region: region.id,
            geometry: region.geometry,
            material: Arc::clone(&material.id),
            material_revision: material.revision,
            basis: Basis::Confirmed,
            provenance: None,
        }
    }
}

/// All that a host says about the materials of a scene.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaterialMap {
    /// The materials. Appending one changes no colour of the others.
    pub materials: Vec<Material>,
    /// Solids and faces that the meshes of the scene do not show by themselves, such as two solids
    /// in one mesh or one solid of several. What no solid here covers keeps the regions of
    /// [`Scene3dData::regions`](crate::Scene3dData::regions).
    pub regions: Vec<Region>,
    /// Which region has which material.
    pub assignments: Vec<Assignment>,
    /// Where regions meet, and what the host decided there.
    pub interfaces: Vec<Interface>,
}
