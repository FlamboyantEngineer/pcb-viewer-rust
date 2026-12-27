//! The interface between programs and generators of parts that are drawn in copper: coils, planar transformers and
//! the like.
//!
//! A [`Generator`] lists its [`Parameter`]s and makes a footprint of their values. A program builds a form or the
//! description of a tool from the list and calls [`run`]. It needs no code for the single generator.
//!
//! # Examples
//!
//! ```
//! use ecad_generate::{About, Generated, Generator, Parameter, Values, run};
//! use ecad_model::board::{Board, Component, Pad};
//! use ecad_model::geometry::{Size, mm};
//! use ecad_model::Diagnostic;
//!
//! struct TestPoint;
//!
//! impl Generator for TestPoint {
//!     fn about(&self) -> About {
//!         About { id: "test-point", title: "Test point", summary: "One round pad." }
//!     }
//!
//!     fn parameters(&self) -> Vec<Parameter> {
//!         vec![Parameter::number("diameter", "Diameter", 1.0, "mm").range(0.1, 10.0)]
//!     }
//!
//!     fn generate(&self, values: &Values) -> Result<Generated, Vec<Diagnostic>> {
//!         let mut diameter = 1.0;
//!         values.read_number("diameter", &mut diameter);
//!         let side = mm(diameter);
//!         let pad = Pad { number: "1".into(), size: Size::new(side, side), component: Some(0), ..Pad::default() };
//!         let board = Board { components: vec![Component::default()], pads: vec![pad], ..Board::default() };
//!         Ok(Generated::new(board))
//!     }
//! }
//!
//! let mut values = Values::default();
//! values.set("diameter", 2.0);
//! let made = run(&TestPoint, &values).unwrap();
//! assert_eq!(made.board.pads[0].size.width, 2_000_000);
//!
//! values.set("diameter", 20.0);
//! let refused = run(&TestPoint, &values).unwrap_err();
//! assert_eq!(refused[0].code, "generate.out-of-range");
//! ```

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod parameter;
mod values;

pub use parameter::{Choice, Kind, Parameter, When, labels};
pub use values::{Value, Values};

use ecad_model::Diagnostic;
use ecad_model::board::Board;

/// What a program shows of a generator before it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct About {
    /// The name in files and tool calls, in lower case with dashes. It does not change.
    pub id: &'static str,
    /// The name people read.
    pub title: &'static str,
    /// What it makes and what for, in a sentence or two.
    pub summary: &'static str,
}

/// A generator of footprints.
pub trait Generator: Send + Sync {
    /// The name and purpose.
    fn about(&self) -> About;

    /// All parameters, in the order of a form.
    fn parameters(&self) -> Vec<Parameter>;

    /// Makes the footprint. Call [`run`] instead, which checks the values first: this gets a value of the right kind
    /// for each parameter.
    ///
    /// # Errors
    ///
    /// The reasons why these values make no part. [`Diagnostic::items`] names the parameters to change.
    fn generate(&self, values: &Values) -> Result<Generated, Vec<Diagnostic>>;

    /// What refused values look like as far as they can be drawn, to show where the fault is
    /// ([`Diagnostic::at`]). It is no part to use. Call [`draft`] instead, which checks the values first.
    fn draft(&self, values: &Values) -> Option<Board> {
        let _ = values;
        None
    }
}

/// What a generator made.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct Generated {
    /// The footprint: a board with one component at the origin, as the readers and writers of footprints have it. Its
    /// copper has nets, and [`net_ties`](ecad_model::board::Component::net_ties) says which pads it joins.
    pub board: Board,
    /// The ends to connect, in the order for a symbol.
    pub terminals: Vec<Terminal>,
    /// Electrical and mechanical figures of the part.
    pub figures: Vec<Figure>,
    /// What the maker of the part should know. None of it is an error.
    pub diagnostics: Vec<Diagnostic>,
}

impl Generated {
    /// A footprint without terminals and figures.
    pub fn new(board: Board) -> Self {
        Self {
            board,
            terminals: Vec::new(),
            figures: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}

/// One end of a winding.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Terminal {
    /// The number of its pads.
    pub pad: String,
    /// What it is, such as `Primary start`.
    pub name: String,
    /// The winding it belongs to. Terminals of one winding are joined by copper.
    pub winding: String,
}

/// A number that describes the part.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Figure {
    /// The name in files and tool calls. It does not change.
    pub id: String,
    /// What people read.
    pub label: String,
    /// The value in [`unit`](Self::unit).
    pub value: f64,
    /// The unit, empty without one.
    pub unit: &'static str,
    /// How far it can be trusted or what it leaves out, empty when there is nothing to say.
    pub note: String,
}

impl Figure {
    /// A figure without a note.
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        value: f64,
        unit: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            value,
            unit,
            note: String::new(),
        }
    }

    /// The same with a note.
    #[must_use]
    pub fn note(self, note: impl Into<String>) -> Self {
        Self {
            note: note.into(),
            ..self
        }
    }
}

/// Makes a footprint of the values a user or an agent `given`. The others have their defaults.
///
/// # Errors
///
/// One diagnostic for each value that does not fit its parameter, else those of [`Generator::generate`].
pub fn run(generator: &dyn Generator, given: &Values) -> Result<Generated, Vec<Diagnostic>> {
    let values = resolve(&generator.parameters(), given)?;
    generator.generate(&values)
}

/// The drawing of values that [`run`] refused, `None` when there is nothing to draw.
pub fn draft(generator: &dyn Generator, given: &Values) -> Option<Board> {
    let values = resolve(&generator.parameters(), given).ok()?;
    generator.draft(&values)
}

/// The values of all `parameters`: those `given`, and the defaults of the others.
///
/// # Errors
///
/// One diagnostic for each value that does not fit. [`Diagnostic::items`] has the path of the parameter, such as
/// `layers[2].turns`.
pub fn resolve(parameters: &[Parameter], given: &Values) -> Result<Values, Vec<Diagnostic>> {
    let mut problems = Vec::new();
    let values = parameter::resolve(parameters, given, "", &mut problems);
    if problems.is_empty() {
        Ok(values)
    } else {
        Err(problems)
    }
}
