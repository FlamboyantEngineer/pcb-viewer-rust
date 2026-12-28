//! Boards and models as one STEP file (AP214) for CAD programs.
//!
//! [`StepAssembly`] puts parts at their places, as an assembly in which a part that is used often is there once.
//! A STEP file goes in as it is, with its exact surfaces and colours. Other models go in as flat faces.
//! [`StepAssembly::board`] adds a board, from the plain shape to all of its copper, with the holes that
//! [`HoleFilter`] lets through. Arcs of outlines, holes and copper become exact arcs and cylinders.
//!
//! ```
//! use ecad_model::board::Board;
//! use ecad_model::geometry::{Contour, Point};
//! use pcb_scene3d::export::{BoardOptions, StepAssembly};
//! use pcb_scene3d::loaders::MemoryModels;
//! use pcb_scene3d::math::IDENTITY;
//!
//! let board = Board {
//!     outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
//!     ..Board::default()
//! };
//! let mut out = StepAssembly::new("panel");
//! let left_out = out.board("board", &IDENTITY, &board, &BoardOptions::default(), &MemoryModels::default());
//! assert!(left_out.is_empty());
//! assert!(out.finish().starts_with(b"ISO-10303-21;"));
//! ```
//!
//! Specification: [export](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/EXPORT.md).

mod assembly;
mod board;
mod facets;
mod holes;
mod outline;
mod prism;

use std::collections::BTreeSet;

use ecad_model::board::ComponentId;

use crate::loaders::ModelError;

pub use assembly::{GroupId, PartId, StepAssembly};
pub use holes::{HoleFilter, HoleKind, hole_kind};

/// How much copper a board has in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Copper {
    /// None: one body with the shape of the board.
    #[default]
    None,
    /// That on the two faces.
    Outer,
    /// That on every layer and in the holes, with the laminate around it.
    All,
}

/// What of a board goes into the file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BoardOptions {
    /// Its copper.
    pub copper: Copper,
    /// Its holes.
    pub holes: HoleFilter,
    /// Leaves the board itself out, so that only its components are there.
    pub is_bare_board_hidden: bool,
    /// Components to leave out.
    pub hidden_components: BTreeSet<ComponentId>,
}

/// A model that is not in the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The component whose model it is.
    pub component: String,
    /// The path or name of the model.
    pub model: String,
    /// Why.
    pub reason: ModelError,
}
