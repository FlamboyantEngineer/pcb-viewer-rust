//! Many changes of a board at once.
//!
//! An agent or a router works on a [`Snapshot`] and hands in a list of [`Change`]s. By then the
//! board may be another one. [`merge()`] keeps what still fits and says what does not, and
//! [`run`] does the whole round through a [`Target`]: read, merge, plan the misfits again, apply
//! in one step.
//!
//! ```
//! use ecad_edit::{BoardIds, Change, Rules, Snapshot, merge};
//! use ecad_model::board::{Board, Component};
//! use ecad_model::geometry::Point;
//!
//! let part = Component { designator: "R1".into(), ..Component::default() };
//! let board = Board { components: vec![part], ..Board::default() };
//! let ids = BoardIds { components: vec![Some("a1".into())], stable: true, ..BoardIds::default() };
//! let read = Snapshot::new(board, ids, Rules::default());
//!
//! let plan = [Change::MoveComponent {
//!     id: "a1".into(),
//!     position: Point::from_mm(5.0, 0.0),
//!     rotation: 90.0,
//! }];
//! // Nobody touched the board meanwhile.
//! assert_eq!(merge(&read, &read, &plan).changes, plan);
//!
//! // Someone moved the part: their version stays.
//! let mut now = read.clone();
//! now.board.components[0].position = Point::from_mm(1.0, 1.0);
//! assert_eq!(merge(&read, &now, &plan).conflicts[0].component.as_deref(), Some("R1"));
//! ```
//!
//! Specification: [EDIT](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/EDIT.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod after;
mod change;
mod check;
pub mod fields;
#[cfg(not(target_family = "wasm"))]
pub mod file;
mod merge;
mod plan;
mod snapshot;
mod target;

pub use change::{Change, ChangeError, ViaFinish, copper};
pub use check::{Obstacle, Violation, ViolationKind};
pub use ecad_model::rules::{NetRule, PairRule, Rules};
pub use merge::{Conflict, Detached, Merge, Reason, merge};
pub use plan::{Plan, PlanError, Planned};
pub use snapshot::{Area, BoardIds, Content, Difference, ItemId, Snapshot};
pub use target::{
    Access, Applied, ApplyError, Options, Report, RunError, Target, ToolCheck, preview, run,
    run_with,
};
