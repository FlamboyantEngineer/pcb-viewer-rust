//! Contacts, gaps and overlaps of the bodies in a 3D scene: a list to go through, and the pair picked
//! in it shown in the scene.
//!
//! The checks are in [`pcb_scene3d::contact`] and need no view. Here [`geometry_of`] takes the
//! geometry of a body from a scene, [`ContactPanel`] lists a [`Report`](pcb_scene3d::contact::Report),
//! and [`PairLook`] colours the two bodies of a pair and draws what lies between them.
//!
//! ```
//! use ecad_egui::contact::{ContactFilter, ContactPanel};
//! use pcb_scene3d::contact::{Assembly, Settings};
//!
//! let report = Assembly::new(Settings::default())?.check(&|_| true);
//! let mut panel = ContactPanel::default();
//! let ctx = egui::Context::default();
//! let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
//!     let events = panel.show(ui, &report, |body| format!("Body {body}"));
//!     assert!(events.focus.is_none());
//! });
//! # output.textures_delta.clear();
//! assert!(ContactFilter::default().list(&report).is_empty());
//! # Ok::<(), pcb_scene3d::contact::AssemblyError>(())
//! ```
//!
//! Specification: [contacts](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/CONTACTS.md).

mod look;
mod panel;

pub use look::PairLook;
pub use panel::{ContactEvents, ContactFilter, ContactPanel, class_name, describe};

use pcb_scene3d::contact::{Geometry, GeometryError};
use pcb_scene3d::math::{apply, normal_transform};

use crate::MeshId;
use crate::scene3d::Scene3dData;

/// The geometry of the body that some meshes of a scene are together, in the frame of the scene.
///
/// For a body that will be moved, take it from the scene that is added to the assembly, before
/// [`Scene3dData::append`], and give the placement to
/// [`Assembly::insert`](pcb_scene3d::contact::Assembly::insert). Layers that the view hides are part
/// of it as long as their meshes are named. The laminate of a board is a closed body; its copper and
/// solder mask are sheets, which are not.
///
/// # Errors
/// [`GeometryError::Empty`] also when the scene has none of the meshes.
pub fn geometry_of(
    scene: &Scene3dData,
    mut is_part: impl FnMut(MeshId) -> bool,
) -> Result<Geometry, GeometryError> {
    let (mut positions, mut indices) = (Vec::new(), Vec::new());
    for mesh in scene.meshes.iter().filter(|m| is_part(m.id)) {
        let first = positions.len() as u32;
        let placed = mesh.transform.map(f64::from);
        positions.extend(mesh.positions().map(|p| apply(&placed, p.map(f64::from))));
        let (_, mirrored) = normal_transform(&placed);
        for &[a, b, c] in mesh.indices.as_chunks::<3>().0 {
            let (b, c) = if mirrored { (c, b) } else { (b, c) };
            indices.extend([a, b, c].map(|i| first.saturating_add(i)));
        }
    }
    Geometry::new(&positions, &indices)
}
