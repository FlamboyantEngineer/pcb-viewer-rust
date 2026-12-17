//! A format-neutral model of printed circuit boards and schematics.
//!
//! The KiCad and Altium readers both produce a [`Design`]; the 2D board viewer, the schematic
//! viewer and the 3D scene builder only ever read a [`Design`]. Nothing in this crate knows about
//! a particular source format.
//!
//! Conventions, everywhere in the model:
//!
//! - lengths are integer nanometres ([`geometry::Coord`]);
//! - the frame is Y-up, angles are degrees counter-clockwise;
//! - primitives are stored flat, already transformed into board or sheet coordinates, and point
//!   back at their owning component or symbol;
//! - a component's frame is `T(position) · Rz(rotation)` on the top side and
//!   `T(position) · Rz(rotation) · Rx(180°)` on the bottom side (flipped about the footprint's
//!   own X axis), with `rotation` counter-clockwise as seen from the top
//!   ([`board::Component::local_to_board`]);
//! - readers reject non-finite numbers; the serde form writes a non-finite number as 0 so a
//!   serialised model always reads back.

pub mod board;
pub mod geometry;
pub mod layer;
pub mod outline;
pub mod schematic;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

pub use board::Board;
pub use geometry::{Coord, Point};
pub use layer::{Layer, Side};
pub use schematic::Schematic;

/// The tool a design came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum SourceFormat {
    /// KiCad.
    KiCad,
    /// Altium Designer.
    Altium,
    /// Gerber and Excellon fabrication files.
    Gerber,
    /// Anything else.
    #[default]
    Other,
}

/// Where a design was read from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SourceInfo {
    /// Source tool.
    pub format: SourceFormat,
    /// File name as given to the reader (the first file of a multi-file set).
    pub file_name: String,
    /// File-format version as the tool writes it in the file (KiCad's `version` number such as
    /// `20240108`, Altium's `VERSION` string such as `5.00`); `None` when the file names none.
    /// Not comparable across formats.
    pub version: Option<String>,
    /// Program that wrote the file, as the file names it (KiCad `generator`, Gerber `TF` or
    /// header comment, …), wherever the file names one; `None` otherwise.
    pub generator: Option<String>,
}

/// An assembly variant: parts left off or changed for one build.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Variant {
    /// Variant name.
    pub name: String,
    /// Description, when the source has one.
    pub description: Option<String>,
    /// Designators that are not fitted in this variant.
    pub not_fitted: std::collections::BTreeSet<String>,
    /// Field overrides by designator, such as a different value or part number.
    pub overrides: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
}

/// How serious a [`Diagnostic`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Severity {
    /// For information.
    Info,
    /// Something was skipped or guessed.
    Warning,
    /// Something could not be read.
    Error,
}

/// A note from a reader about something it could not represent exactly.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Diagnostic {
    /// Severity.
    pub severity: Severity,
    /// Stable machine-readable code, `format.document.kebab-name`: the source format
    /// (`kicad`, `altium`, `gerber`), the document kind (`pcb`, `sch`, `project`, `lib`,
    /// `drill`, …) and a lower-case kebab-case name, separated by dots, such as
    /// `kicad.pcb.unknown-pad-shape`, `altium.sch.image-missing` or `gerber.drill.syntax`.
    /// Consumers can filter by prefix. (Checks of `ecad-project` use their own upper-case ids
    /// in a separate namespace.)
    pub code: String,
    /// Human-readable message.
    pub message: String,
}

impl Diagnostic {
    /// Makes a warning.
    pub fn warning(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            code: code.into(),
            message: message.into(),
        }
    }

    /// Makes an info note.
    pub fn info(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Info,
            code: code.into(),
            message: message.into(),
        }
    }

    /// Makes an error.
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            code: code.into(),
            message: message.into(),
        }
    }
}

/// A design read from one or more source files.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Design {
    /// Where it came from.
    pub source: SourceInfo,
    /// The board, when a board file was read.
    pub board: Option<Board>,
    /// The schematic, when schematic files were read.
    pub schematic: Option<Schematic>,
    /// Footprints, when a footprint library was read. Each is a board holding one component.
    pub footprints: Vec<Board>,
    /// Symbols, when a symbol library was read: one [`schematic::SchSymbol`] per library
    /// symbol, its first unit placed at the origin, unrotated (there is no sheet around it).
    pub symbols: Vec<schematic::SchSymbol>,
    /// Assembly variants defined by the project.
    pub variants: Vec<Variant>,
    /// Notes from the reader.
    pub diagnostics: Vec<Diagnostic>,
}

impl Design {
    /// An empty design from `format`.
    pub fn new(format: SourceFormat, file_name: &str) -> Self {
        Self {
            source: SourceInfo {
                format,
                file_name: file_name.to_owned(),
                ..SourceInfo::default()
            },
            ..Self::default()
        }
    }
}

/// Serde helpers that write a non-finite `f64` as 0 and read `null` back as 0, so that a
/// serialised model always deserialises (JSON has no NaN or infinity).
#[cfg(feature = "serde")]
mod finite {
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(clippy::trivially_copy_pass_by_ref)] // serde passes fields by reference
    pub fn serialize<S: Serializer>(value: &f64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_f64(if value.is_finite() { *value } else { 0.0 })
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(Option::<f64>::deserialize(d)?
            .filter(|v| v.is_finite())
            .unwrap_or(0.0))
    }
}

/// [`finite`] for three-component values such as rotations and scales.
#[cfg(feature = "serde")]
mod finite3 {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(value: &[f64; 3], s: S) -> Result<S::Ok, S::Error> {
        value
            .map(|v| if v.is_finite() { v } else { 0.0 })
            .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[f64; 3], D::Error> {
        Ok(<[Option<f64>; 3]>::deserialize(d)?.map(|v| v.filter(|v| v.is_finite()).unwrap_or(0.0)))
    }
}
