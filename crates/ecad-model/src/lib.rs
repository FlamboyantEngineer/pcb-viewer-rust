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

pub mod base64;
pub mod board;
pub mod crc;
#[cfg(feature = "electrical")]
pub mod electrical;
pub mod fabrication;
pub mod fields;
pub mod files;
mod footprint;
pub mod geometry;
pub mod impedance;
pub mod jobs;
pub mod kicad;
pub mod layer;
pub mod length;
pub mod lettering;
mod names;
pub mod nets;
pub mod outline;
pub mod owner;
pub mod plane;
pub mod plane2d;
pub mod ratsnest;
pub mod rules;
pub mod schematic;
pub mod sets;
pub mod stackup;
#[cfg(feature = "statistics")]
pub mod statistics;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

pub use board::Board;
pub use geometry::{Coord, Point};
pub use layer::{Layer, Side};
pub use owner::Owner;
pub use schematic::Schematic;

use std::collections::BTreeMap;

/// The tool a design came from. The serde form reads a name it does not know as [`SourceFormat::Other`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum SourceFormat {
    /// KiCad.
    KiCad,
    /// Altium Designer.
    Altium,
    /// Gerber and Excellon fabrication files.
    Gerber,
    /// An ODB++ job (Siemens/Valor product model): a directory tree or a `.tgz`/`.zip` of one.
    OdbPlusPlus,
    /// `OrCAD` Capture, and Allegro or `OrCAD` PCB Editor.
    #[cfg_attr(feature = "serde", serde(rename = "orcad"))]
    OrCad,
    /// EAGLE.
    Eagle,
    /// PADS Layout and PADS Logic.
    Pads,
    /// Anything else.
    #[default]
    #[cfg_attr(feature = "serde", serde(other))]
    Other,
}

impl SourceFormat {
    /// Whether the tool shows places with Y pointing down, as KiCad does. The model itself always has Y up.
    /// A design of another tool says it in [`SourceInfo::y_down`]; [`Design::frame`] looks at both.
    pub fn y_down(self) -> bool {
        self == Self::KiCad
    }
}

/// Where a design was read from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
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
    /// As [`Self::version`] for the file that [`Design::board`] was read from, where `version` is that of the schematic
    /// beside it. `None` when the reader does not say.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub board_version: Option<String>,
    /// Whether the source tool shows places with Y pointing down, where [`SourceFormat::y_down`] does not know it or
    /// is wrong for this design. The model itself always has Y up.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub y_down: Option<bool>,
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

/// A note from a reader, a writer or an editor about something it left out or did differently.
///
/// The message is a whole sentence for people. What a program needs to know, such as the file or the place, is in the
/// other fields as well, as far as it is known:
///
/// ```
/// use ecad_model::{Diagnostic, Point};
///
/// let note = Diagnostic::warning("kicad.pcb.unknown-pad-shape", "Pad 3 of U1 is drawn as a rectangle.")
///     .in_file("main.kicad_pcb")
///     .on_line(812)
///     .about("U1.3")
///     .at(Point::from_mm(10.0, 5.0));
/// assert_eq!(note.file.as_deref(), Some("main.kicad_pcb"));
/// assert_eq!(note.items, ["U1.3"]);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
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
    /// The file it is about, by the path that the reader asked its [`files::SourceFiles`] for.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub file: Option<String>,
    /// The line in a text file, counted from 1.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub line: Option<u32>,
    /// What it is about, such as designators, `U1.3` for a pin or pad, names of nets, or ids of the source.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub items: Vec<String>,
    /// The layer it is about, by its name in the source, or by [`Layer::key`] when it has none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub layer: Option<String>,
    /// The place, in the coordinates of the board or the sheet.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub at: Option<Point>,
    /// How many times it was found, when one note stands for several.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub count: Option<u32>,
}

impl Diagnostic {
    /// Makes a warning.
    pub fn warning(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Warning, code.into(), message.into())
    }

    /// Makes an info note.
    pub fn info(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Info, code.into(), message.into())
    }

    /// Makes an error.
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(Severity::Error, code.into(), message.into())
    }

    fn new(severity: Severity, code: String, message: String) -> Self {
        Self {
            severity,
            code,
            message,
            file: None,
            line: None,
            items: Vec::new(),
            layer: None,
            at: None,
            count: None,
        }
    }

    /// Names the file ([`Diagnostic::file`]).
    #[must_use]
    pub fn in_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }

    /// Names the line, counted from 1.
    #[must_use]
    pub fn on_line(mut self, line: u32) -> Self {
        self.line = Some(line);
        self
    }

    /// Adds an item it is about ([`Diagnostic::items`]).
    #[must_use]
    pub fn about(mut self, item: impl Into<String>) -> Self {
        self.items.push(item.into());
        self
    }

    /// Names the layer ([`Diagnostic::layer`]).
    #[must_use]
    pub fn on_layer(mut self, layer: impl Into<String>) -> Self {
        self.layer = Some(layer.into());
        self
    }

    /// Gives the place on the board or the sheet.
    #[must_use]
    pub fn at(mut self, point: Point) -> Self {
        self.at = Some(point);
        self
    }

    /// Says how many times it was found.
    #[must_use]
    pub fn times(mut self, count: u32) -> Self {
        self.count = Some(count);
        self
    }
}

/// A design read from one or more source files.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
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
            y_down: self
                .source
                .y_down
                .unwrap_or_else(|| self.source.format.y_down()),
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
        assert_eq!(codes, ["model.schematic.invalid-instance"]);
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
    fn a_diagnostic_names_its_file_and_place_and_reads_without_them() {
        // PV-CONV-10.1, PV-CONV-10.2
        let plain = Diagnostic::error("a.b.c", "Cannot be read.");
        let old = r#"{"severity":"error","code":"a.b.c","message":"Cannot be read."}"#;
        assert_eq!(serde_json::to_string(&plain).unwrap(), old);
        assert_eq!(serde_json::from_str::<Diagnostic>(old).unwrap(), plain);
        let full = plain
            .in_file("io.kicad_sch")
            .on_line(7)
            .about("R1")
            .about("R2")
            .on_layer("F.Cu")
            .at(Point::new(1, -2))
            .times(3);
        assert_eq!(full.items, ["R1", "R2"]);
        assert_eq!((full.line, full.count), (Some(7), Some(3)));
        assert_eq!(full.at, Some(Point::new(1, -2)));
        let json = serde_json::to_string(&full).unwrap();
        assert_eq!(serde_json::from_str::<Diagnostic>(&json).unwrap(), full);
    }

    #[cfg(feature = "serde")]
    #[test]
    fn a_reader_of_another_tool_says_which_way_y_points() {
        // PV-CONV-1.9, PV-JSON-3.4
        let json = r#"{"source":{"format":"some_tool","y_down":true}}"#;
        let design: Design = serde_json::from_str(json).unwrap();
        assert_eq!(design.source.format, SourceFormat::Other);
        assert!(design.frame().y_down);
        assert!(!Design::new(SourceFormat::Other, "x").frame().y_down);
        assert!(Design::new(SourceFormat::KiCad, "x").frame().y_down);
        for format in [
            SourceFormat::KiCad,
            SourceFormat::Altium,
            SourceFormat::Gerber,
            SourceFormat::OdbPlusPlus,
            SourceFormat::OrCad,
            SourceFormat::Eagle,
            SourceFormat::Pads,
            SourceFormat::Other,
        ] {
            let json = serde_json::to_string(&format).unwrap();
            assert_eq!(json, format!("\"{}\"", format.as_str()));
            assert_eq!(serde_json::from_str::<SourceFormat>(&json).unwrap(), format);
        }
    }

    #[cfg(feature = "serde")]
    #[test]
    fn empty_lists_need_not_be_written() {
        // PV-JSON-1.8
        assert_eq!(
            serde_json::from_str::<Design>("{}").unwrap(),
            Design::default()
        );
        let json = r#"{"board":{"thickness":1600000,"copper_layer_count":2,
            "nets":[{"name":"GND"}],
            "components":[{"designator":"R1"}],
            "tracks":[{"layer":{"kind":"copper","index":0},"width":200000,"net":0,
                "shape":{"kind":"line","start":{"x":0,"y":0},"end":{"x":1000000,"y":0}}}],
            "vias":[{"position":{"x":0,"y":0},"diameter":600000,"drill":300000,"span":{"from":{"kind":"copper","index":0},"to":{"kind":"copper","index":255}},
                "mask":[{"kind":"covered"},{"kind":"covered"}]}]},
            "schematic":{"sheets":[{"name":"Main","symbols":[{"pins":[{"number":"1"}]}]}]}}"#;
        let read: Design = serde_json::from_str(json).unwrap();
        let line = geometry::Shape::Line {
            start: Point::ZERO,
            end: Point::from_mm(1.0, 0.0),
        };
        let mut board = Board::new(2);
        board.nets.push(board::Net::new("GND"));
        board.components.push(board::Component {
            designator: "R1".into(),
            ..board::Component::default()
        });
        board.tracks.push(board::Track {
            net: Some(0),
            ..board::Track::new(Layer::TOP_COPPER, 200_000, line)
        });
        board
            .vias
            .push(board::Via::new(Point::ZERO, 600_000, 300_000));
        assert_eq!(read.board, Some(board));
        let sheets = &read.schematic.unwrap().sheets;
        assert_eq!(sheets[0].symbols[0].pins[0].number, "1");
        // What a thing cannot be without stays required.
        let track = r#"{"board":{"tracks":[{"width":1}]}}"#;
        assert!(serde_json::from_str::<Design>(track).is_err());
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
