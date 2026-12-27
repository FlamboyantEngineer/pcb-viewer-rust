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
//! - readers reject non-finite numbers; the serde form still round-trips one (a non-finite
//!   angle is written as the string `"NaN"`, `"inf"` or `"-inf"`), and binary payloads (embedded
//!   models, images) are written as base64 text, so a serialised model always reads back whole.
//!
//! The full rules are in the [conventions](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/CONVENTIONS.md).
//!
//! A [`Design`] holds a [`Board`], a [`Schematic`] or both. [`geometry`] has points, shapes and text,
//! [`layer`] the layers and the stack-up, [`outline`] builds closed outlines, [`length`] measures
//! routed nets and [`ratsnest`] finds the connections that are missing.
//!
//! ```
//! use ecad_model::board::{Board, Component};
//! use ecad_model::{Point, Side};
//!
//! // The same footprint point on both sides of the board.
//! let mut part = Component {
//!     position: Point::from_mm(10.0, 0.0),
//!     rotation: 90.0,
//!     ..Component::default()
//! };
//! let pin = Point::from_mm(1.0, 2.0);
//! assert_eq!(part.local_to_board(pin), Point::from_mm(8.0, 1.0));
//! part.side = Side::Bottom;
//! assert_eq!(part.local_to_board(pin), Point::from_mm(12.0, 1.0));
//!
//! let board = Board {
//!     components: vec![part],
//!     ..Board::default()
//! };
//! assert_eq!(board.components.len(), 1);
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

pub mod board;
pub mod fields;
pub mod files;
pub mod geometry;
pub mod impedance;
pub mod layer;
pub mod length;
pub mod lettering;
mod names;
pub mod outline;
pub mod owner;
pub mod ratsnest;
pub mod schematic;
pub mod stackup;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

pub use board::Board;
pub use geometry::{Coord, Point};
pub use layer::{Layer, Side};
pub use owner::Owner;
pub use schematic::Schematic;

use std::collections::BTreeMap;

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
    /// An ODB++ job (Siemens/Valor product model): a directory tree or a `.tgz`/`.zip` of one.
    OdbPlusPlus,
    /// Anything else.
    #[default]
    Other,
}

impl SourceFormat {
    /// Whether the tool shows places with Y pointing down, as KiCad does. The model itself always has Y up.
    pub fn y_down(self) -> bool {
        self == Self::KiCad
    }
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
    /// The file that [`Design::board`] was read from, as given to the loader, like
    /// [`schematic::Sheet::file_name`]; `None` when the reader does not say. A project can list several boards.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub board_file: Option<String>,
}

/// An assembly variant: what changes, part by part, for one build of the design.
///
/// Parts are keyed by their designator in the design (for a schematic used several times, the
/// instance designator, [`schematic::SchSymbol::designator_in`]; equal to
/// [`board::Component::designator`] on the board). A part not listed is built as drawn. Both the
/// KiCad reader (project variant names and per-instance `(variant …)` data) and the Altium reader
/// (`[ProjectVariantN]` sections of the project file) fill it; `ecad-project` applies one
/// selected variant to its component list, BOM and queries.
///
/// The serde form also reads the layout of earlier versions (`not_fitted`, a set of
/// designators, and `overrides`, designator to field values).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "serde_util::VariantRepr"))]
pub struct Variant {
    /// Variant name, as the project names it.
    pub name: String,
    /// Description, when the source has one (KiCad project variant description, Altium
    /// `Description` of the variant section).
    pub description: Option<String>,
    /// What changes per part, by designator. Parts not listed are unchanged.
    pub parts: BTreeMap<String, VariantPart>,
}

impl Variant {
    /// A variant with a name and nothing changed.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// The changes for `designator`, if the variant changes that part.
    pub fn part(&self, designator: &str) -> Option<&VariantPart> {
        self.parts.get(designator)
    }

    /// The changes for `designator`, created empty when missing (for readers).
    pub fn part_mut(&mut self, designator: &str) -> &mut VariantPart {
        self.parts.entry(designator.to_owned()).or_default()
    }

    /// Designators this variant leaves off the board (`dnp == Some(true)`), in key order.
    pub fn not_fitted(&self) -> impl Iterator<Item = &str> {
        self.parts
            .iter()
            .filter(|(_, p)| p.dnp == Some(true))
            .map(|(d, _)| d.as_str())
    }
}

/// How one part differs in a [`Variant`]. Every `Option` is `None` when the variant keeps the
/// part's own value; `Some` replaces it (so a variant can also fit a part that is DNP as drawn).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct VariantPart {
    /// Not fitted (do not populate) in this variant: KiCad variant `(dnp yes|no)`, Altium
    /// variation `Kind=1` (not fitted) sets `Some(true)`.
    pub dnp: Option<bool>,
    /// Excluded from the bill of materials in this variant (KiCad variant `in_bom`, with the
    /// polarity of the file version resolved by the reader: `Some(true)` = excluded).
    pub exclude_from_bom: Option<bool>,
    /// Excluded from the board in this variant (KiCad variant `on_board`, inverted:
    /// `Some(true)` = not on the board).
    pub exclude_from_board: Option<bool>,
    /// Field values the variant overrides, by field name as the tool writes it (`Value`,
    /// `Comment`, `Footprint`, `Manufacturer Part Number`, …). Applied after `alternate`, so
    /// they win over the alternate part's fields. Consumers find the value and footprint by
    /// [`schematic::FieldRole::from_name`].
    pub fields: BTreeMap<String, String>,
    /// A different part fitted in this variant (Altium variation `Kind=2`); `None` keeps the
    /// part as drawn.
    pub alternate: Option<AlternatePart>,
}

/// A part fitted instead of the drawn one in a [`Variant`] (Altium "alternate part").
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct AlternatePart {
    /// Library reference of the alternate symbol (Altium `AlternatePart` / `LibReference`);
    /// empty when the source names none (then the drawn `lib_id` stays).
    pub lib_id: String,
    /// Library the alternate comes from (Altium `AlternateLibraryName`), when named.
    pub library: Option<String>,
    /// Footprint of the alternate (Altium `AlternateFootprint`), when named.
    pub footprint: Option<String>,
    /// Field values of the alternate part by field name, such as `Comment` (Altium
    /// `AlternateComment`) or `Description`; they replace the drawn part's values.
    pub fields: BTreeMap<String, String>,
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

    /// How the tool that made the design shows coordinates.
    pub fn frame(&self) -> geometry::DesignFrame {
        geometry::DesignFrame {
            y_down: self.source.format.y_down(),
        }
    }

    /// The variant of this name: the exact name first, then without regard to ASCII case.
    pub fn variant(&self, name: &str) -> Option<&Variant> {
        let exact = self.variants.iter().find(|v| v.name == name);
        exact.or_else(|| {
            let mut variants = self.variants.iter();
            variants.find(|v| v.name.eq_ignore_ascii_case(name))
        })
    }

    /// Makes sure that the schematic has a valid list of sheet instances
    /// ([`Schematic::ensure_instances`]) and notes in [`Design::diagnostics`] what was wrong with it. Whoever keeps
    /// indices of instances calls this first; the readers' own lists stay as they are.
    pub fn ensure_instances(&mut self) {
        if let Some(schematic) = &mut self.schematic {
            let notes = schematic.ensure_instances(self.source.format);
            self.diagnostics.extend(notes);
        }
    }
}

#[cfg(feature = "serde")]
mod serde_util;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exact_variant_name_wins() {
        // PV-SCH-2.7
        let design = Design {
            variants: ["PILOT", "Pilot"].map(Variant::new).into(),
            ..Design::default()
        };
        let name = |name: &str| design.variant(name).map(|v| v.name.as_str());
        assert_eq!(name("Pilot"), Some("Pilot"));
        assert_eq!(name("pilot"), Some("PILOT"));
        assert_eq!(name("Lite"), None);
    }

    #[test]
    fn a_broken_sheet_list_is_built_again_once() {
        // PV-SCH-2.6
        use schematic::{Sheet, SheetInstance, SheetSymbol};
        let mut design = Design::new(SourceFormat::KiCad, "a.kicad_sch");
        let symbol = SheetSymbol {
            name: "io".into(),
            file_name: "io.kicad_sch".into(),
            ..SheetSymbol::default()
        };
        let sheet = |file: &str, sheet_symbols| Sheet {
            file_name: file.into(),
            sheet_symbols,
            ..Sheet::default()
        };
        let instance = |parent| SheetInstance {
            parent,
            ..SheetInstance::default()
        };
        design.schematic = Some(Schematic {
            sheets: vec![
                sheet("a.kicad_sch", vec![symbol]),
                sheet("io.kicad_sch", vec![]),
            ],
            // The parent comes after its child.
            instances: vec![instance(Some(1)), instance(None)],
            ..Schematic::default()
        });
        design.ensure_instances();
        design.ensure_instances();
        let codes: Vec<_> = design.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(codes, ["INVALID_SHEET_INSTANCE"]);
        let instances = &design.schematic.unwrap().instances;
        assert_eq!((instances.len(), instances[1].parent), (2, Some(0)));

        // A list that was never built is no fault of the file.
        let mut design = Design::new(SourceFormat::Altium, "a.SchDoc");
        design.schematic = Some(Schematic {
            sheets: vec![Sheet::default()],
            ..Schematic::default()
        });
        design.ensure_instances();
        assert_eq!(design.schematic.unwrap().instances.len(), 1);
        assert_eq!(design.diagnostics, []);
    }

    #[test]
    fn variant_parts_say_what_changes() {
        let mut v = Variant::new("Lite");
        v.part_mut("R1").dnp = Some(true);
        v.part_mut("C2").fields.insert("Value".into(), "22u".into());
        v.part_mut("C3").dnp = Some(false);
        assert_eq!(v.not_fitted().collect::<Vec<_>>(), ["R1"]);
        assert_eq!(v.part("C2").unwrap().fields["Value"], "22u");
        assert!(v.part("U1").is_none());
    }

    #[cfg(feature = "serde")]
    #[test]
    fn variants_read_the_earlier_layout() {
        let old = r#"{"name":"Pilot","description":null,"not_fitted":["C1"],
            "overrides":{"C2":{"Manufacturer Part Number":"PN-ALT"}}}"#;
        let v: Variant = serde_json::from_str(old).unwrap();
        assert_eq!(v.part("C1").unwrap().dnp, Some(true));
        assert_eq!(
            v.part("C2").unwrap().fields["Manufacturer Part Number"],
            "PN-ALT"
        );
        let mut v2 = v;
        v2.part_mut("C2").alternate = Some(AlternatePart {
            lib_id: "CAP_ALT".into(),
            footprint: Some("C0805".into()),
            ..AlternatePart::default()
        });
        let json = serde_json::to_string(&v2).unwrap();
        assert_eq!(serde_json::from_str::<Variant>(&json).unwrap(), v2);
    }
}
