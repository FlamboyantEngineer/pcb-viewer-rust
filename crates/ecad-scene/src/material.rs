//! Names for the solids and faces of a scene, which materials can be given to, and which geometry they
//! had. `ecad-egui` has the materials themselves.

pub(crate) mod region;

pub use region::{Feature, GeometryRevision, Part, Region, RegionId};
