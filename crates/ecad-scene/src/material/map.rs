//! What a host says about the materials of a scene.

use std::sync::Arc;

use super::{GeometryRevision, Interface, Region, RegionId};

/// A material as the host names it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct Material {
    /// What assignments refer to.
    pub id: Arc<str>,
    /// Rises when the host changes the material. An assignment made for another revision is stale.
    pub revision: u64,
    /// The name shown.
    pub name: Arc<str>,
    /// The host's own colour for it, sRGB, such as for `ecad_egui::material::Coloring::Given`.
    pub color: Option<[u8; 3]>,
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

/// How sure the host is of an assignment, the surest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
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

/// All that a host says about the materials of a scene. The feature `serde` saves and reads it; what of
/// a saved one no longer fits the scene is told by [`Self::check`].
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase", default)
)]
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
