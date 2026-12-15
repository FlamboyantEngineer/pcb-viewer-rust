//! Renders [`ecad_model`] boards and schematic sheets to standalone SVG documents.
//!
//! The SVG output is meant for previews, thumbnails and visual checks of the readers. The
//! interactive viewers draw the same model with egui.

pub mod pcb;
pub mod sch;
pub mod writer;

pub use pcb::{PcbOptions, View, render_board};
pub use sch::{SchTheme, render_sheet};
