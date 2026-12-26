//! What `ecad-egui` needs of this crate and no host does. It can change with every version.

pub use crate::assembly::aligning::{Session, Stage};
pub use crate::assembly::feature::{Drawn, is_body};
pub use crate::assembly::pose::trimmed;
pub use crate::background::{Background, Progress as WorkProgress, Wake};
pub use crate::material::region::{Fingerprints, area_in_scene, own_name, own_regions};
pub use crate::measure::desk::REST;
pub use crate::measure::solid::stretch;
pub use crate::measure::tool::{Site, Tool};
pub use crate::scene3d::camera::{Angles, Direction, PARALLEL_BACK};
pub use crate::scene3d::clip::Equations;
pub use crate::scene3d::cut::cutter::Cutter;
pub use crate::scene3d::cut::{Cap, CutFrame, Cuts, Placed, Rank, SHADING, muted};
pub use crate::scene3d::data::{EMPTY_BOX, grow, m32, normal_matrix, place_key};
pub use crate::scene3d::instance::{corners, join, joined};
pub use crate::scene3d::layers::Looks;
pub use crate::scene3d::picking::{BufferKey, Candidate, Picker, Spot, slack};
pub use crate::scene3d::progressive::{Limit, Progress, Snapshot};
pub use crate::scene3d::wire::{edges, ink, outline, shared_edges};
