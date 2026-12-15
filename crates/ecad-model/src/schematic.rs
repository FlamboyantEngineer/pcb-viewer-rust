//! Schematic sheets: symbols with their pins, wires, labels and drawings.
//!
//! Like the board, everything is in sheet coordinates (Y-up, nanometres). Symbol graphics are
//! already transformed by the symbol's placement, rotation and mirroring.

use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::geometry::{BBox, Color, Coord, Fill, Point, Shape, Size, Stroke, Text};

/// A whole schematic: one or more sheets.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Schematic {
    /// Sheets; the root sheet first.
    pub sheets: Vec<Sheet>,
}

/// One schematic page.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Sheet {
    /// Sheet name.
    pub name: String,
    /// Source file name.
    pub file_name: String,
    /// Paper size, when the source gives one. The paper's lower-left corner is the origin
    /// unless `paper_origin` says otherwise.
    pub paper: Option<Size>,
    /// Lower-left corner of the paper in sheet coordinates.
    pub paper_origin: Point,
    /// Title block fields (title, date, revision, company, comments).
    pub title_block: BTreeMap<String, String>,
    /// Placed symbols.
    pub symbols: Vec<SchSymbol>,
    /// Wires.
    pub wires: Vec<Wire>,
    /// Buses.
    pub buses: Vec<Wire>,
    /// Bus entries, drawn as plain line segments.
    pub bus_entries: Vec<Wire>,
    /// Junction dots.
    pub junctions: Vec<Junction>,
    /// No-connect markers.
    pub no_connects: Vec<Point>,
    /// Net labels, power ports and ports.
    pub labels: Vec<NetLabel>,
    /// Hierarchical sheet symbols that refer to child sheets.
    pub sheet_symbols: Vec<SheetSymbol>,
    /// Free drawings.
    pub graphics: Vec<SchGraphic>,
    /// Free text.
    pub texts: Vec<Text>,
    /// Embedded images.
    pub images: Vec<SchImage>,
    /// Background color, when the source sets one.
    pub background: Option<Color>,
}

impl Sheet {
    /// Bounding box of the drawing content, ignoring the paper.
    pub fn content_bbox(&self) -> BBox {
        let mut b = BBox::EMPTY;
        for s in &self.symbols {
            for g in &s.graphics {
                b.union(&g.shape.bbox());
            }
            for p in &s.pins {
                b.include(p.position);
                b.include(p.body_end());
            }
        }
        for w in self
            .wires
            .iter()
            .chain(&self.buses)
            .chain(&self.bus_entries)
        {
            w.points.iter().for_each(|p| b.include(*p));
        }
        for l in &self.labels {
            b.include(l.text.position);
        }
        for g in &self.graphics {
            b.union(&g.shape.bbox());
        }
        for t in &self.texts {
            b.include(t.position);
        }
        for s in &self.sheet_symbols {
            b.include(s.position);
            b.include(Point::new(
                s.position.x + s.size.width,
                s.position.y - s.size.height,
            ));
        }
        b
    }

    /// The paper rectangle, or the content box when the paper size is unknown.
    pub fn page_bbox(&self) -> BBox {
        match self.paper {
            Some(size) => BBox {
                min: self.paper_origin,
                max: Point::new(
                    self.paper_origin.x + size.width,
                    self.paper_origin.y + size.height,
                ),
            },
            None => self.content_bbox(),
        }
    }
}

/// A drawn shape.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchGraphic {
    /// Geometry.
    pub shape: Shape,
    /// Outline.
    pub stroke: Stroke,
    /// Fill.
    pub fill: Fill,
}

/// A placed symbol (one unit of a part).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchSymbol {
    /// Reference designator.
    pub designator: String,
    /// Value or comment.
    pub value: String,
    /// Library reference, such as `Device:R`.
    pub lib_id: String,
    /// Footprint the part uses on the board, when known.
    pub footprint: Option<String>,
    /// Placement origin.
    pub position: Point,
    /// Rotation, degrees counter-clockwise.
    pub rotation: f64,
    /// Mirrored about the symbol's own Y axis (before rotation).
    pub mirror_x: bool,
    /// Mirrored about the symbol's own X axis (before rotation).
    pub mirror_y: bool,
    /// Unit (part) number for multi-unit parts, starting at 1.
    pub unit: u32,
    /// Body graphics in sheet coordinates.
    pub graphics: Vec<SchGraphic>,
    /// Pins in sheet coordinates.
    pub pins: Vec<Pin>,
    /// Visible fields (designator, value, others) in sheet coordinates.
    pub fields: Vec<Field>,
    /// All properties, visible or not.
    pub properties: BTreeMap<String, String>,
    /// Excluded from the bill of materials.
    pub exclude_from_bom: bool,
    /// Excluded from the board.
    pub exclude_from_board: bool,
    /// Do not populate.
    pub do_not_populate: bool,
    /// Stable identifier from the source file, if any.
    pub uid: Option<String>,
}

/// A symbol field such as the designator or value.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Field {
    /// Field name, such as `Reference` or `Value`.
    pub name: String,
    /// Text and placement.
    pub text: Text,
}

/// Electrical type of a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PinElectrical {
    /// Input.
    Input,
    /// Output.
    Output,
    /// Bidirectional.
    Bidirectional,
    /// Tri-state.
    TriState,
    /// Passive.
    #[default]
    Passive,
    /// Unspecified.
    Unspecified,
    /// Power input.
    PowerIn,
    /// Power output.
    PowerOut,
    /// Open collector.
    OpenCollector,
    /// Open emitter.
    OpenEmitter,
    /// Not connected.
    NoConnect,
    /// Free.
    Free,
}

/// Decoration drawn on a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PinDecoration {
    /// A plain line.
    #[default]
    Line,
    /// An inversion bubble.
    Inverted,
    /// A clock wedge.
    Clock,
    /// Bubble and clock.
    InvertedClock,
    /// Active-low input marker.
    InputLow,
    /// Active-low output marker.
    OutputLow,
    /// Falling-edge clock.
    FallingEdgeClock,
    /// Non-logic cross.
    NonLogic,
}

/// A symbol pin.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Pin {
    /// Pin number.
    pub number: String,
    /// Pin name; `~` or empty for none.
    pub name: String,
    /// The electrical connection point (the outer end of the pin).
    pub position: Point,
    /// Direction from the connection point toward the symbol body, degrees.
    pub direction: f64,
    /// Pin length.
    pub length: Coord,
    /// Electrical type.
    pub electrical: PinElectrical,
    /// Graphic decoration.
    pub decoration: PinDecoration,
    /// Hidden pin.
    pub hidden: bool,
    /// Whether the name is drawn.
    pub show_name: bool,
    /// Whether the number is drawn.
    pub show_number: bool,
    /// Offset of the name inside the body; zero puts the name outside along the pin.
    pub name_offset: Coord,
    /// Name text height.
    pub name_size: Coord,
    /// Number text height.
    pub number_size: Coord,
    /// Explicit color.
    pub color: Option<Color>,
}

impl Pin {
    /// The inner end of the pin, where it meets the symbol body.
    pub fn body_end(&self) -> Point {
        let (sin, cos) = self.direction.to_radians().sin_cos();
        Point::from_f64(
            self.position.x as f64 + self.length as f64 * cos,
            self.position.y as f64 + self.length as f64 * sin,
        )
    }
}

/// A wire, bus or bus entry: a polyline.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Wire {
    /// Vertices.
    pub points: Vec<Point>,
    /// Stroke; width zero uses the theme default.
    pub stroke: Stroke,
}

/// A junction dot.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Junction {
    /// Center.
    pub position: Point,
    /// Diameter; zero uses the theme default.
    pub diameter: Coord,
    /// Explicit color.
    pub color: Option<Color>,
}

/// What a label means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LabelKind {
    /// Names the net on this sheet.
    #[default]
    Local,
    /// Names a net across all sheets.
    Global,
    /// Connects to a sheet pin of the parent sheet.
    Hierarchical,
    /// A power or ground port.
    Power,
    /// A pin on a hierarchical sheet symbol.
    SheetPin,
    /// A no-ERC or directive flag that carries text.
    Directive,
}

/// Outline drawn around a port label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LabelShape {
    /// No outline.
    #[default]
    None,
    /// Input arrow.
    Input,
    /// Output arrow.
    Output,
    /// Double arrow.
    Bidirectional,
    /// Tri-state.
    TriState,
    /// Plain box.
    Passive,
    /// Power bar (VCC style).
    PowerBar,
    /// Power arrow.
    PowerArrow,
    /// Power circle.
    PowerCircle,
    /// Wave.
    PowerWave,
    /// Ground (three bars).
    Ground,
    /// Signal ground (triangle).
    SignalGround,
    /// Earth.
    Earth,
}

/// A net label, port or power symbol.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct NetLabel {
    /// Kind of label.
    pub kind: LabelKind,
    /// Shape of the outline.
    pub shape: LabelShape,
    /// Net name and placement. `text.position` is the connection point. For labels drawn with an
    /// outline (ports, global, hierarchical and sheet pins), `text.rotation` is the direction the
    /// label extends from the connection point.
    pub text: Text,
    /// Extra graphics already in sheet coordinates (KiCad power symbols, Altium power ports).
    pub graphics: Vec<SchGraphic>,
    /// Length of the outline from the connection point, when the source fixes it (Altium
    /// ports). `None` sizes the outline to the text.
    pub length: Option<Coord>,
}

/// A hierarchical sheet symbol.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SheetSymbol {
    /// Top-left corner.
    pub position: Point,
    /// Width and height, extending right and down from `position`.
    pub size: Size,
    /// Sheet name.
    pub name: String,
    /// Child file name.
    pub file_name: String,
    /// Sheet entries, as labels of kind [`LabelKind::SheetPin`].
    pub pins: Vec<NetLabel>,
    /// Outline stroke.
    pub stroke: Stroke,
    /// Fill.
    pub fill: Fill,
}

/// An embedded image.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SchImage {
    /// Lower-left corner.
    pub min: Point,
    /// Upper-right corner.
    pub max: Point,
    /// MIME type such as `image/png`.
    pub mime: String,
    /// Image bytes.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub data: Vec<u8>,
}

/// The default wire width when a source leaves it at zero, 6 mil like KiCad.
pub const DEFAULT_WIRE_WIDTH: Coord = 152_400;
