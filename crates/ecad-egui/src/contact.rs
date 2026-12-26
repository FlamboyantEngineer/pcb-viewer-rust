//! Contacts, gaps and overlaps of the bodies in a 3D scene: a list to go through, and the pair picked
//! in it shown in the scene.
//!
//! The checks are in [`pcb_scene3d::contact`] and need no view. Here [`bodies_of`] and
//! [`geometry_of`] take the geometry of bodies from a scene, [`ContactPanel`] lists a [`Report`](pcb_scene3d::contact::Report),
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

pub use ecad_scene::contact::*;
pub use look::PairLook;
pub use panel::{ContactEvents, ContactFilter, ContactPanel, class_name, describe};
