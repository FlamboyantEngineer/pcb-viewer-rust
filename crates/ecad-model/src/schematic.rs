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
    /// Sheets, one per source file; the root sheet first.
    pub sheets: Vec<Sheet>,
    /// Where each sheet is used in the hierarchy. A sheet placed twice has two instances.
    /// Empty until [`Schematic::build_instances`] runs.
    pub instances: Vec<SheetInstance>,
}

/// One use of a sheet in the hierarchy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct SheetInstance {
    /// Hierarchical path, `/` for the root, then one segment per sheet symbol. The segment is
    /// the sheet symbol's uid when it has one, otherwise its name. Further top-level sheets of a
    /// flat design are roots named `/<sheet name>`.
    pub path: String,
    /// Display name: the sheet symbol's name, or the root sheet's name.
    pub name: String,
    /// Index into [`Schematic::sheets`].
    pub sheet: usize,
    /// Index of the parent instance.
    pub parent: Option<usize>,
    /// Index of the sheet symbol in the parent sheet that places this instance.
    pub symbol: Option<usize>,
}

impl Schematic {
    /// Builds [`Schematic::instances`] by walking sheet symbols from the root, matching each
    /// symbol's file name against [`Sheet::file_name`]. Cycles and missing files are skipped.
    ///
    /// Roots are sheet 0 and every sheet that no sheet symbol of any sheet places, in sheet
    /// order. A sheet that is still unreached after all roots were walked (it is only placed
    /// from inside a cycle) becomes a root too.
    pub fn build_instances(&mut self) {
        self.instances.clear();
        if self.sheets.is_empty() {
            return;
        }
        let norm = |f: &str| f.replace('\\', "/").to_ascii_lowercase();
        let by_file: BTreeMap<String, usize> = self
            .sheets
            .iter()
            .enumerate()
            .map(|(i, s)| (norm(&s.file_name), i))
            .collect();
        let find = |file: &str| {
            let f = norm(file);
            by_file.get(&f).copied().or_else(|| {
                // Match on the bare file name when paths differ, but only when that name is
                // unambiguous: two files of one name in different folders are different sheets.
                let base = f.rsplit('/').next().unwrap_or(&f).to_owned();
                let mut hits = by_file
                    .iter()
                    .filter(|(k, _)| k.rsplit('/').next() == Some(base.as_str()));
                match (hits.next(), hits.next()) {
                    (Some((_, &v)), None) => Some(v),
                    _ => None,
                }
            })
        };
        let placed: Vec<bool> = {
            let mut placed = vec![false; self.sheets.len()];
            for sheet in &self.sheets {
                for sym in &sheet.sheet_symbols {
                    if let Some(child) = find(&sym.file_name) {
                        placed[child] = true;
                    }
                }
            }
            placed
        };
        self.instances.push(SheetInstance {
            path: "/".to_owned(),
            name: self.sheets[0].name.clone(),
            sheet: 0,
            parent: None,
            symbol: None,
        });
        // Further roots: sheets nothing places, walked after the first root in sheet order.
        let mut roots = (1..self.sheets.len()).filter(|&i| !placed[i]);
        let mut next = 0;
        while next < self.instances.len() {
            let inst = self.instances[next].clone();
            for (si, sym) in self.sheets[inst.sheet].sheet_symbols.iter().enumerate() {
                let Some(child) = find(&sym.file_name) else {
                    continue;
                };
                // Refuse a sheet that already appears among this instance's ancestors.
                let mut anc = Some(next);
                let mut cyclic = false;
                while let Some(a) = anc {
                    if self.instances[a].sheet == child {
                        cyclic = true;
                        break;
                    }
                    anc = self.instances[a].parent;
                }
                if cyclic {
                    continue;
                }
                let seg = sym.uid.clone().unwrap_or_else(|| sym.name.clone());
                let path = if inst.path == "/" {
                    format!("/{seg}")
                } else {
                    format!("{}/{seg}", inst.path)
                };
                self.instances.push(SheetInstance {
                    path,
                    name: sym.name.clone(),
                    sheet: child,
                    parent: Some(next),
                    symbol: Some(si),
                });
            }
            next += 1;
            if next < self.instances.len() {
                continue;
            }
            // Flat designs have several top sheets: walk the next sheet nothing places, then
            // any sheet left unreached (only placed from within a cycle).
            let orphan = roots.next().or_else(|| {
                (0..self.sheets.len()).find(|&i| !self.instances.iter().any(|x| x.sheet == i))
            });
            if let Some(orphan) = orphan {
                self.instances.push(SheetInstance {
                    path: format!("/{}", self.sheets[orphan].name),
                    name: self.sheets[orphan].name.clone(),
                    sheet: orphan,
                    parent: None,
                    symbol: None,
                });
            }
        }
    }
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
    /// Title block fields. Readers set the canonical lower-case keys `title`, `revision`,
    /// `date`, `company`, `comment1` … `comment9`, `sheet_number` and `sheet_count` when the
    /// source has those facts; a reader may also keep the tool's own parameter names beside
    /// them (Altium keeps every parameter under its own name for special strings).
    pub title_block: BTreeMap<String, String>,
    /// Placed symbols.
    pub symbols: Vec<SchSymbol>,
    /// Wires.
    pub wires: Vec<Wire>,
    /// Buses.
    pub buses: Vec<Wire>,
    /// Signal harness trunks. Unlike wires, these carry a bundle of named signals.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub harnesses: Vec<Wire>,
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
    /// Spacing of the visible background grid, independent of electrical snap spacing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub visible_grid: Option<Coord>,
    /// Border and title block settings saved with the sheet, when the source has them
    /// (Altium); `None` leaves the frame to the viewer's style for the source tool.
    #[cfg_attr(feature = "serde", serde(default))]
    pub frame: Option<PageFrame>,
    /// Gap between a net label's text and its wire or shape, as a fraction of the text height,
    /// when the source sets one (KiCad's project "text offset ratio").
    #[cfg_attr(feature = "serde", serde(default))]
    pub label_offset_ratio: Option<f64>,
    /// Bus aliases defined on this sheet: alias name to member names, as written (KiCad
    /// `bus_alias`). A bus label or sheet pin that names an alias carries these members.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "BTreeMap::is_empty")
    )]
    pub bus_aliases: BTreeMap<String, Vec<String>>,
}

/// The border, reference zones and title block a sheet asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PageFrame {
    /// Draw the border with its reference zones.
    pub border: bool,
    /// Draw the tool's standard title block.
    pub title_block: bool,
    /// Reference zones across.
    pub zones_x: u32,
    /// Reference zones down.
    pub zones_y: u32,
    /// Width of the zone strip between the paper edge and the drawing area.
    pub margin: Coord,
    /// Border and zone colour, when the source sets one.
    pub color: Option<Color>,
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
            .chain(&self.harnesses)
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
    ///
    /// The library symbol is first turned by `rotation`, then mirrored in sheet axes by
    /// `mirror_x` / `mirror_y`. [`SchSymbol::graphics`], [`SchSymbol::pins`] and
    /// [`SchSymbol::fields`] are already transformed; these three fields are informational.
    #[cfg_attr(feature = "serde", serde(with = "crate::finite"))]
    pub rotation: f64,
    /// Mirrored about the sheet's X axis after rotation (Y changes sign).
    pub mirror_x: bool,
    /// Mirrored about the sheet's Y axis after rotation (X changes sign).
    pub mirror_y: bool,
    /// Unit (part) number for multi-unit parts, starting at 1.
    pub unit: u32,
    /// Number of units the part has, when the source says; zero when unknown.
    #[cfg_attr(feature = "serde", serde(default))]
    pub unit_count: u32,
    /// Body graphics in sheet coordinates.
    pub graphics: Vec<SchGraphic>,
    /// Pins in sheet coordinates.
    pub pins: Vec<Pin>,
    /// Fields (designator, value, others) in sheet coordinates. Hidden fields are kept with
    /// `text.visible == false`.
    pub fields: Vec<Field>,
    /// All properties, visible or not, under the tool's own key names. Readers also set the
    /// canonical lower-case keys `description` and `datasheet` when the source has those facts.
    pub properties: BTreeMap<String, String>,
    /// Excluded from the bill of materials.
    pub exclude_from_bom: bool,
    /// Excluded from the board.
    pub exclude_from_board: bool,
    /// Do not populate.
    pub do_not_populate: bool,
    /// Stable identifier from the source file, if any.
    pub uid: Option<String>,
    /// Designators by sheet instance path, for sheets used more than once. Instances not listed
    /// use [`SchSymbol::designator`].
    pub instance_designators: BTreeMap<String, String>,
    /// A power symbol (KiCad `(power)` / `(power local)`): it names a net by its value through
    /// a label the reader emits ([`LabelKind::Power`], or [`LabelKind::Local`] for a local power
    /// symbol), and its hidden power pins do not join a global net by pin name.
    #[cfg_attr(feature = "serde", serde(default))]
    pub power: bool,
}

impl SchSymbol {
    /// The designator in sheet instance `path`.
    pub fn designator_in(&self, path: &str) -> &str {
        self.instance_designators
            .get(path)
            .map_or(self.designator.as_str(), String::as_str)
    }
}

/// A symbol field such as the designator or value.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Field {
    /// Field name as the tool writes it, such as `Reference` (KiCad) or `Designator` (Altium).
    pub name: String,
    /// Text and placement; `text.visible` is false for a hidden field.
    pub text: Text,
    /// What the field means, independent of the tool's spelling. Readers set it with
    /// [`FieldRole::from_name`].
    #[cfg_attr(feature = "serde", serde(default))]
    pub role: FieldRole,
}

/// What a symbol field represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum FieldRole {
    /// The reference designator (KiCad `Reference`, Altium `Designator`).
    Reference,
    /// The value (KiCad `Value`, Altium `Comment`).
    Value,
    /// The footprint (KiCad `Footprint`).
    Footprint,
    /// The datasheet link (KiCad and Altium `Datasheet`).
    Datasheet,
    /// Any other field.
    #[default]
    Other,
}

impl FieldRole {
    /// The role of a field by its name, case-insensitively: `Reference` and `Designator` are
    /// [`FieldRole::Reference`], `Value` and `Comment` are [`FieldRole::Value`], `Footprint` and
    /// `Datasheet` their own roles, anything else [`FieldRole::Other`]. Readers share this one
    /// mapping.
    pub fn from_name(name: &str) -> Self {
        let name = name.trim();
        let is = |s: &str| name.eq_ignore_ascii_case(s);
        if is("reference") || is("designator") {
            FieldRole::Reference
        } else if is("value") || is("comment") {
            FieldRole::Value
        } else if is("footprint") {
            FieldRole::Footprint
        } else if is("datasheet") {
            FieldRole::Datasheet
        } else {
            FieldRole::Other
        }
    }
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
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Pin {
    /// Pin number.
    pub number: String,
    /// Pin name; `~` or empty for none.
    pub name: String,
    /// The electrical connection point (the outer end of the pin).
    pub position: Point,
    /// Direction from the connection point toward the symbol body, degrees.
    #[cfg_attr(feature = "serde", serde(with = "crate::finite"))]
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
    /// Extra graphics already in sheet coordinates, including authored port and sheet entry
    /// outlines. A supplied outline replaces the default label box.
    pub graphics: Vec<SchGraphic>,
    /// Length from the connection point to the opposite edge of a port or sheet entry, or
    /// the text offset for a power symbol. `None` sizes the outline to the text.
    pub length: Option<Coord>,
}

impl NetLabel {
    /// Places the name relative to the source's explicit flag or power artwork.
    /// The electrical anchor in the original text is left unchanged for connectivity.
    pub fn artwork_text(&self) -> Option<Text> {
        use crate::geometry::{HAlign, VAlign, mil, normalize_degrees};
        let length = self.length?;
        if self.graphics.is_empty() {
            return None;
        }
        let mut text = self.text.clone();
        let anchor = text.position;
        let angle = normalize_degrees(text.rotation);
        let offset = match self.kind {
            LabelKind::SheetPin => {
                text.style.h_align = HAlign::Left;
                text.style.v_align = VAlign::Middle;
                length + mil(25.0)
            }
            LabelKind::Global if self.shape != LabelShape::None => {
                text.style.h_align = HAlign::Center;
                text.style.v_align = VAlign::Middle;
                length / 2
            }
            LabelKind::Power | LabelKind::Global => {
                text.rotation = 0.0;
                (text.style.h_align, text.style.v_align) = match angle as i64 {
                    90 => (HAlign::Center, VAlign::Bottom),
                    180 => (HAlign::Right, VAlign::Middle),
                    270 => (HAlign::Center, VAlign::Top),
                    _ => (HAlign::Left, VAlign::Middle),
                };
                length
            }
            _ => return None,
        };
        text.position = Point::new(anchor.x + offset, anchor.y).rotated(anchor, angle);
        if text.rotation != 0.0 && angle > 90.0 && angle <= 270.0 {
            text.rotation = angle - 180.0;
            if text.style.h_align == HAlign::Left {
                text.style.h_align = HAlign::Right;
            }
        }
        Some(text)
    }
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
    /// Stable identifier from the source file, if any.
    pub uid: Option<String>,
    /// Reusable device or managed library sheet, drawn with a reuse watermark.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub device_sheet: bool,
    /// Sheet entries, as labels of kind [`LabelKind::SheetPin`].
    pub pins: Vec<NetLabel>,
    /// Outline stroke.
    pub stroke: Stroke,
    /// Fill.
    pub fill: Fill,
    /// The sheet name as placed on the page, when the source places it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub name_text: Option<Text>,
    /// The file name as placed on the page, when the source places it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub file_text: Option<Text>,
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
    /// Image bytes. The serde form leaves them out (lossy for payloads): an image read back
    /// from it has an empty `data`.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub data: Vec<u8>,
}

/// The default wire width when a source leaves it at zero, 6 mil like KiCad.
pub const DEFAULT_WIRE_WIDTH: Coord = 152_400;

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(name: &str, children: &[&str]) -> Sheet {
        Sheet {
            name: name.into(),
            file_name: format!("{name}.sch"),
            sheet_symbols: children
                .iter()
                .map(|c| SheetSymbol {
                    name: (*c).into(),
                    file_name: format!("{c}.sch"),
                    ..SheetSymbol::default()
                })
                .collect(),
            ..Sheet::default()
        }
    }

    #[test]
    fn a_sheet_placed_by_a_later_root_is_not_a_root() {
        let mut s = Schematic {
            sheets: vec![
                sheet("Top1", &[]),
                sheet("Child2", &[]),
                sheet("Top2", &["Child2"]),
            ],
            instances: Vec::new(),
        };
        s.build_instances();
        let paths: Vec<&str> = s.instances.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, ["/", "/Top2", "/Top2/Child2"]);
        assert_eq!(s.instances.iter().filter(|i| i.sheet == 1).count(), 1);
    }

    #[test]
    fn a_sheet_reached_only_through_a_cycle_still_gets_an_instance() {
        let mut s = Schematic {
            sheets: vec![sheet("Root", &[]), sheet("A", &["B"]), sheet("B", &["A"])],
            instances: Vec::new(),
        };
        s.build_instances();
        let paths: Vec<&str> = s.instances.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, ["/", "/A", "/A/B"]);
    }

    #[test]
    fn bare_file_names_only_match_when_unambiguous() {
        let mut a = sheet("A", &[]);
        a.file_name = "x/child.sch".into();
        let mut b = sheet("B", &[]);
        b.file_name = "y/child.sch".into();
        let mut root = sheet("Root", &["child"]);
        root.sheet_symbols[0].file_name = "z/child.sch".into();
        let mut s = Schematic {
            sheets: vec![root, a, b],
            instances: Vec::new(),
        };
        s.build_instances();
        // Neither A nor B is the root's child: both become roots of their own.
        let paths: Vec<&str> = s.instances.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, ["/", "/A", "/B"]);
        s.sheets.pop();
        s.build_instances();
        let paths: Vec<&str> = s.instances.iter().map(|i| i.path.as_str()).collect();
        assert_eq!(paths, ["/", "/child"]);
    }

    #[test]
    fn field_roles_by_name() {
        for (name, role) in [
            ("Reference", FieldRole::Reference),
            ("DESIGNATOR", FieldRole::Reference),
            ("value", FieldRole::Value),
            ("Comment", FieldRole::Value),
            ("Footprint", FieldRole::Footprint),
            ("Datasheet", FieldRole::Datasheet),
            ("MPN", FieldRole::Other),
        ] {
            assert_eq!(FieldRole::from_name(name), role, "{name}");
        }
    }
}
