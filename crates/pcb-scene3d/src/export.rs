//! Boards and models as one STEP file (AP214 or AP242) for CAD programs.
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

/// The application protocol of ISO 10303 that a file is written for. The entities are the same, for all that is written
/// here is in both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Protocol {
    /// AP214, automotive design, which every CAD program reads.
    #[default]
    Ap214,
    /// AP242, managed model based 3D engineering, which took the place of AP203 and AP214.
    Ap242,
}

impl Protocol {
    /// What the header of a file has.
    pub(crate) fn schema(self) -> &'static str {
        match self {
            Self::Ap214 => "AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }",
            Self::Ap242 => {
                "AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }"
            }
        }
    }

    /// Its name in the data, that of its schema there, and the year.
    pub(crate) fn context(self) -> (&'static str, &'static str, u32) {
        match self {
            Self::Ap214 => ("automotive design", "automotive_design", 2000),
            Self::Ap242 => (
                "managed model based 3d engineering",
                "ap242_managed_model_based_3d_engineering",
                2014,
            ),
        }
    }
}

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
