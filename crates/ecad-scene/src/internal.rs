//! What `ecad-egui` needs of this crate and no host does. It can change with every version.

pub use crate::assembly::feature::{Drawn, is_body};
pub use crate::assembly::pose::trimmed;
pub use crate::background::{Background, Progress as WorkProgress, Wake};
pub use crate::material::region::{Fingerprints, area_in_scene, own_name, own_region, own_regions};
pub use crate::measure::desk::REST;
pub use crate::measure::solid::stretch;
pub use crate::scene3d::camera::{Angles, Direction, PARALLEL_BACK};
pub use crate::scene3d::clip::Equations;
pub use crate::scene3d::cut::cutter::Cutter;
pub use crate::scene3d::cut::{Cap, CutFrame, Cuts, Placed, Rank, SHADING, muted};
pub use crate::scene3d::data::{EMPTY_BOX, grow, m32, normal_matrix, place_key};
pub use crate::scene3d::instance::{corners, extent, join, joined};
pub use crate::scene3d::layers::{Filter, Looks, Shown};
pub use crate::scene3d::picking::{BufferKey, Candidate, Picker, Spot};
pub use crate::scene3d::raycast::{Seen, pick};
pub use crate::scene3d::wire::{edges, ink, outline, shared_edges};

/// How the layers of a field are held against a scene and read under a ray.
pub mod field {
    pub use crate::field::pick::{Bound, Candidate, bind, bind_planes, locate, probe, read};
}

/// The glyphs of arrows, lines and marks.
pub mod vectors {
    pub use crate::field::vectors::glyphs::*;
}

/// What a check of materials leaves for a view.
pub mod material {
    pub use crate::material::check::{Cover, Memory, interface_of};
}
