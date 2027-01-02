//! Design-level queries over a format-neutral [`Design`]: schematic connectivity, components
//! matched between schematic and board, pins, nets, a bill of materials and consistency checks.
//!
//! A reader fills one [`Design`] with a board, a
//! schematic, or both (from a project), and [`Project::analyze`] answers the questions a design
//! review asks.
//!
//! ```
//! use ecad_model::Design;
//! use ecad_model::board::{Board, Component};
//! use ecad_project::Project;
//!
//! let part = |designator: &str| Component {
//!     designator: designator.into(),
//!     value: "10k".into(),
//!     footprint: "R_0603".into(),
//!     ..Component::default()
//! };
//! let design = Design {
//!     board: Some(Board {
//!         components: vec![part("R10"), part("R2")],
//!         ..Board::default()
//!     }),
//!     ..Design::default()
//! };
//! let project = Project::analyze(&design, None);
//! assert_eq!(project.bom[0].designators, ["R2", "R10"]);
//! ```
//!
//! Specifications: [nets](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/NETS.md), [project analysis](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/PROJECT.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod codes;
mod compare;
pub mod connectivity;
#[cfg(feature = "electrical")]
pub mod electrical;
mod index;
mod mismatch;
mod named;
mod same;
mod signals;

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ecad_model::board::TestPoint;
use ecad_model::schematic::{FieldRole, Schematic};
use ecad_model::{Design, Severity, VariantPart, fields};

#[cfg(feature = "serde")]
use serde::Serialize;

pub use compare::{
    ChangedField, DesignChanges, NetChange, PartChange, compare, compare_designs, compare_matching,
};
pub use connectivity::{
    LabelRef, PinRef, SchNet, child_instance, label_links, natural_cmp, schematic_nets,
};
pub use index::{DesignIndex, Hit, Mention};
pub use named::Named;
pub use same::{FootprintChange, compare_footprints};
pub use signals::place_signal;

/// Whether a component was found in the schematic, the board, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "kebab-case"))]
pub enum Reconciliation {
    /// Found in both, with the same designator.
    Matched,
    /// Only in the schematic.
    SchematicOnly,
    /// Only on the board.
    PcbOnly,
}

/// A symbol placement in one sheet instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct SymbolRef {
    /// Index into the schematic's instances.
    pub instance: usize,
    /// Index into that instance sheet's symbols.
    pub symbol: usize,
}

/// A component, matched across schematic and board by designator. Every placement with an
/// unannotated designator (such as `R?` or `REF**`) is a row of its own. An annotated
/// one that places the same unit twice stays one row and raises `DUPLICATE_REFERENCE`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct ComponentRow {
    /// Reference designator.
    pub designator: String,
    /// Value (schematic first, then board).
    pub value: String,
    /// Footprint name.
    pub footprint: String,
    /// Library reference of the schematic symbol.
    pub lib_id: String,
    /// Every symbol unit placed for this designator.
    pub symbols: Vec<SymbolRef>,
    /// Index into the board's components.
    pub board: Option<usize>,
    /// The footprint that is on the board, which can differ from `footprint`.
    pub board_footprint: Option<String>,
    /// Match state.
    pub reconciliation: Reconciliation,
    /// Not fitted, in the source or in the selected variant.
    pub dnp: bool,
    /// Excluded from the bill of materials.
    pub exclude_from_bom: bool,
    /// Placed in the schematic but not meant for the board.
    pub exclude_from_board: bool,
    /// Properties from the schematic, with variant overrides applied.
    pub properties: BTreeMap<String, String>,
}

impl ComponentRow {
    /// The manufacturer's part number ([`fields::part_number`]), of the part that the variant fits.
    pub fn part_number(&self) -> Option<&str> {
        fields::part_number(&self.properties)
    }

    /// The manufacturer ([`fields::manufacturer`]).
    pub fn manufacturer(&self) -> Option<&str> {
        fields::manufacturer(&self.properties)
    }

    /// The description ([`fields::description`]).
    pub fn description(&self) -> Option<&str> {
        fields::description(&self.properties)
    }
}

/// A pin of a component, with its schematic and board nets.
///
/// A number is listed once unless its pins or pads are on different nets: then there is a row for
/// each of these nets. Pins without a number have a row each.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct PinRow {
    /// Owning component's designator.
    pub designator: String,
    /// Pin or pad number.
    pub number: String,
    /// Pin name, when the schematic has one.
    pub name: String,
    /// Schematic net name.
    pub schematic_net: Option<String>,
    /// Board net name of the pad with the same number.
    pub board_net: Option<String>,
    /// The part, as an index into [`Project::components`]; several parts can share a designator. `None` for a test
    /// point of a part that has no row.
    pub component: Option<usize>,
    /// The drawn pins behind this row: those on `schematic_net`, and in the first row of a number those on no net.
    pub symbol_pins: Vec<PinRef>,
    /// The pads behind this row, as indices into the board's pads: those on `board_net`, and in the first row of a
    /// number those on no net. Empty for a pin known only from a test point.
    pub pads: Vec<usize>,
}

/// One line of the bill of materials.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct BomRow {
    /// Value.
    pub value: String,
    /// Footprint.
    pub footprint: String,
    /// Designators in natural order.
    pub designators: Vec<String>,
    /// Number of parts.
    pub quantity: usize,
    /// The manufacturer's part number that all parts of the line have, or none when they have none.
    pub part_number: Option<String>,
    /// The parts in the order of `designators`, as indices into [`Project::components`].
    pub components: Vec<usize>,
}

/// A net seen across schematic and board, with the pins on it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct NetRow {
    /// Name: the schematic name when there is one, else the board name.
    pub name: String,
    /// Schematic net name.
    pub schematic_name: Option<String>,
    /// Board net names its pads carry (more than one means the board disagrees).
    pub board_names: Vec<String>,
    /// Designators on the net, in natural order.
    pub designators: Vec<String>,
    /// Pins on the net as `(designator, number)`.
    pub pins: Vec<(String, String)>,
}

/// A consistency finding.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[non_exhaustive]
pub struct Check {
    /// How serious it is.
    pub severity: Severity,
    /// Stable code such as `UNMATCHED_REFERENCE`, one of [`codes`] or that of the reader's diagnostic.
    pub code: String,
    /// Human-readable message.
    pub message: String,
    /// The designator involved, when there is one.
    pub designator: Option<String>,
    /// The parts it is about, as indices into [`Project::components`].
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub components: Vec<usize>,
    /// The pins it is about, as indices into [`Project::pins`]: for a net mismatch those that are not where most of
    /// the net is.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub pins: Vec<usize>,
    /// The nets it is about. The first is the one that the message begins with: the schematic net of
    /// [`codes::NET_SPLIT`] and the board net of [`codes::NET_JOINED`]. The others are of the other side.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub nets: Vec<String>,
    /// The file that a diagnostic of the reader is about. This and the fields below are those of
    /// [`Diagnostic`](ecad_model::Diagnostic).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub file: Option<String>,
    /// The line in that file, counted from 1.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub line: Option<u32>,
    /// What it is about besides `designator`. For [`codes::VALUE_MISMATCH`] and [`codes::FOOTPRINT_MISMATCH`]
    /// what the schematic has and what the board has.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub items: Vec<String>,
    /// The layer.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub layer: Option<String>,
    /// The place on the board or the sheet.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub at: Option<ecad_model::Point>,
    /// How many times it was found, when one stands for several.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub count: Option<u32>,
}

/// The answers for one design and variant.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct Project {
    /// The variant that was applied, as the design spells it. `None` for the design as drawn.
    pub variant: Option<String>,
    /// Components in natural designator order.
    pub components: Vec<ComponentRow>,
    /// Pins of every component.
    pub pins: Vec<PinRow>,
    /// Schematic nets.
    pub nets: Vec<SchNet>,
    /// Names of the board's nets, with a pin or without.
    pub board_nets: Vec<String>,
    /// Bill of materials for the selected variant.
    pub bom: Vec<BomRow>,
    /// Findings, including the reader's diagnostics.
    pub checks: Vec<Check>,
}

impl Project {
    /// Analyses `design`, preferring an exact variant name before an ASCII case-insensitive
    /// match. `None` analyses the design as drawn. So does an unknown name, with the error
    /// [`codes::UNKNOWN_VARIANT`] in [`Project::checks`]; [`Project::variant`] tells what was applied.
    ///
    /// For each part the variant lists ([`ecad_model::Variant::parts`], by designator): an
    /// alternate part replaces the row's `lib_id`, `footprint` and fields; field overrides
    /// replace properties (and `value` / `footprint` for the fields with those roles); `dnp`,
    /// `exclude_from_bom` and `exclude_from_board` replace the drawn state when the variant sets
    /// them. The BOM, the pin list and the unmatched-part checks all see the varied parts.
    ///
    /// Symbols wholly inside an Altium compile mask
    /// ([`ecad_model::schematic::Sheet::masked`]) are not compiled: they have no row, pins or
    /// nets.
    pub fn analyze(design: &Design, variant: Option<&str>) -> Self {
        let mut out = Self::default();
        let mut notes = connectivity::Notes::default();
        let asked = variant;
        let variant = asked.and_then(|v| design.variant(v));
        out.variant = variant.map(|v| v.name.clone());
        if let (Some(asked), None) = (asked, variant) {
            out.checks.push(unknown_variant(design, asked));
        }
        let mut rows: BTreeMap<String, ComponentRow> = BTreeMap::new();
        let mut identities: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
        // The first symbol that places each unit of an annotated designator, and the
        // designators that place one unit more than once.
        let mut placed: BTreeMap<(String, u32), Placed> = BTreeMap::new();
        let mut duplicated: BTreeSet<String> = BTreeSet::new();

        let schematic = connectivity::placed(design).map(|(schematic, notes)| {
            out.checks.extend(notes.iter().map(noted));
            schematic
        });
        if let Some(sch) = &schematic {
            for (ii, inst) in sch.instances.iter().enumerate() {
                let sheet = &sch.sheets[inst.sheet];
                for (si, sym) in sheet.symbols.iter().enumerate() {
                    let des = sym.designator_in(&inst.path).to_owned();
                    // Power and other virtual symbols carry a leading '#'.
                    if des.is_empty() || des.starts_with('#') || sym.power {
                        continue;
                    }
                    // Altium does not compile what lies inside a compile mask.
                    if connectivity::symbol_masked(sheet, sym, &inst.path) {
                        continue;
                    }
                    // An unannotated designator (`R?`) names no one part: each placement is
                    // its own row.
                    let key = if annotated(&des) {
                        identities
                            .entry(des.clone())
                            .or_default()
                            .insert((sym.lib_id.clone(), sym.value.clone()));
                        // A sheet used again places its symbols again. That is a duplicate
                        // only when the source names the part in both uses.
                        let named = sym
                            .instance_designators
                            .contains_key(&inst.path)
                            .then_some(inst.path.as_str());
                        let symbol = (inst.sheet, si);
                        match placed.entry((des.clone(), sym.unit_in(&inst.path))) {
                            Entry::Vacant(e) => {
                                e.insert(Placed { symbol, named });
                            }
                            Entry::Occupied(mut e) => {
                                let first = e.get_mut();
                                let twice = named.is_some_and(|path| {
                                    first.named.is_some_and(|other| other != path)
                                });
                                if first.symbol != symbol || twice {
                                    duplicated.insert(des.clone());
                                }
                                first.named = first.named.or(named);
                            }
                        }
                        des.clone()
                    } else {
                        format!("{des}\u{0}s{ii:08}/{si:08}")
                    };
                    let row = rows.entry(key).or_insert_with(|| ComponentRow {
                        designator: des.clone(),
                        value: sym.value.clone(),
                        footprint: sym.footprint.clone().unwrap_or_default(),
                        lib_id: sym.lib_id.clone(),
                        symbols: Vec::new(),
                        board: None,
                        board_footprint: None,
                        reconciliation: Reconciliation::SchematicOnly,
                        dnp: false,
                        exclude_from_bom: false,
                        exclude_from_board: false,
                        properties: {
                            let mut properties = sym.properties.clone();
                            // A reused KiCad symbol stores one placement's Reference in
                            // the file. The component row belongs to this instance.
                            if design.source.format == ecad_model::SourceFormat::KiCad
                                && let Some(reference) = properties.get_mut("Reference")
                            {
                                reference.clone_from(&des);
                            }
                            properties
                        },
                    });
                    row.symbols.push(SymbolRef {
                        instance: ii,
                        symbol: si,
                    });
                    // As drawn in this instance (KS16: a sheet used under a DNP sheet and
                    // elsewhere fits its parts differently per instance).
                    let states = sym.states_in(&inst.path);
                    row.dnp |= states.dnp;
                    row.exclude_from_bom |= states.exclude_from_bom;
                    row.exclude_from_board |= states.exclude_from_board;
                }
            }
            out.nets = connectivity::nets_of(design, sch, &mut notes);
            if notes.bus_cut {
                out.checks.push(check(
                    Severity::Warning,
                    codes::BUS_MEMBER_LIMIT,
                    "A bus name has too many members or an alias that contains itself. Some of its members are not connected.".into(),
                    None,
                ));
            }
            if notes.path_cut {
                out.checks.push(check(
                    Severity::Warning,
                    codes::SHEET_PATH_LIMIT,
                    "Sheet paths are too long for the net names. The number of the sheet stands in their place.".into(),
                    None,
                ));
            }
            for (des, ids) in &identities {
                if ids.len() > 1 {
                    out.checks.push(check(
                        Severity::Warning,
                        codes::AMBIGUOUS_REFERENCE,
                        format!("{des} is used by more than one different part in the schematic."),
                        Some(des.as_str()),
                    ));
                }
            }
            for des in &duplicated {
                out.checks.push(check(
                    Severity::Warning,
                    codes::DUPLICATE_REFERENCE,
                    format!("{des} is placed more than once in the schematic."),
                    Some(des.as_str()),
                ));
            }
        }

        if let Some(board) = &design.board {
            let names = board.nets.iter().map(|n| &n.name);
            out.board_nets = names.filter(|n| !n.is_empty()).cloned().collect();
        }

        let has_schematic = schematic.as_ref().is_some_and(|s| !s.sheets.is_empty());
        let mut board_seen: BTreeMap<String, usize> = BTreeMap::new();
        if let Some(board) = &design.board {
            for (bi, c) in board.components.iter().enumerate() {
                // Board-only footprints (logos, fiducials, graphics) have no schematic side.
                if c.designator.is_empty() || c.board_only {
                    continue;
                }
                // Only the first footprint can match a schematic row. Otherwise a
                // duplicate would replace the first footprint, lose its pads and
                // even turn two PCB-only parts into a spurious schematic match.
                let first = annotated(&c.designator) && {
                    let count = board_seen.entry(c.designator.clone()).or_default();
                    *count += 1;
                    *count == 1
                };
                let key = if first {
                    c.designator.clone()
                } else {
                    format!("{}\u{0}b{bi:08}", c.designator)
                };
                match rows.get_mut(&key) {
                    Some(row) => {
                        row.board = Some(bi);
                        row.reconciliation = Reconciliation::Matched;
                        row.board_footprint = Some(c.footprint.clone());
                        if annotated(&c.designator) {
                            out.checks.extend(disagreements(row, c, design));
                        }
                        if row.footprint.is_empty() {
                            row.footprint.clone_from(&c.footprint);
                        }
                        row.dnp |= c.do_not_populate;
                        row.exclude_from_bom |= c.exclude_from_bom;
                    }
                    None => {
                        rows.insert(
                            key,
                            ComponentRow {
                                designator: c.designator.clone(),
                                value: c.value.clone(),
                                footprint: c.footprint.clone(),
                                lib_id: String::new(),
                                symbols: Vec::new(),
                                board: Some(bi),
                                board_footprint: Some(c.footprint.clone()),
                                reconciliation: Reconciliation::PcbOnly,
                                dnp: c.do_not_populate,
                                exclude_from_bom: c.exclude_from_bom,
                                exclude_from_board: false,
                                properties: c.properties.clone(),
                            },
                        );
                    }
                }
            }
            for (des, n) in &board_seen {
                if *n > 1 {
                    out.checks.push(check(
                        Severity::Warning,
                        codes::AMBIGUOUS_REFERENCE,
                        format!("{n} board components use reference {des}."),
                        Some(des.as_str()),
                    ));
                }
            }
        }

        // The selected variant changes parts before anything is checked or listed, so that a
        // part the variant takes off the board is not reported as missing from it.
        if let Some(v) = variant {
            for row in rows.values_mut() {
                if let Some(part) = v.part(&row.designator) {
                    apply_variant(row, part, design.source.format);
                }
            }
        }

        out.components = rows.into_values().collect();
        out.components
            .sort_by(|a, b| natural_cmp(&a.designator, &b.designator));
        out.name_parts_of_checks();
        if has_schematic && design.board.is_some() {
            out.checks.extend(unmatched(&out.components));
        }
        out.pins = pins(
            design,
            schematic.as_deref(),
            &out.components,
            &out.nets,
            &notes.isolated,
        );
        out.bom = bom(&out.components);
        if has_schematic && design.board.is_some() {
            let mismatches = out.net_mismatches();
            out.checks.extend(mismatches);
        }
        out.checks.extend(design.diagnostics.iter().map(noted));
        out
    }

    /// The component with `designator`.
    pub fn component(&self, designator: &str) -> Option<&ComponentRow> {
        self.components.iter().find(|c| c.designator == designator)
    }

    /// The pins of one part, given as an index into [`Project::components`].
    pub fn pins_of(&self, component: usize) -> &[PinRow] {
        // The rows follow the order of the parts, and pins of no part come last.
        let place = |p: &PinRow| p.component.unwrap_or(usize::MAX);
        let start = self.pins.partition_point(|p| place(p) < component);
        let rest = self.pins.get(start..).unwrap_or_default();
        let len = rest.partition_point(|p| p.component == Some(component));
        rest.get(..len).unwrap_or_default()
    }

    /// The pin or pad `number` of one part, given as an index into [`Project::components`]. It is the first row when
    /// the number is on several nets.
    pub fn pin(&self, component: usize, number: &str) -> Option<&PinRow> {
        self.pins_of(component).iter().find(|p| p.number == number)
    }

    /// Nets across schematic and board, grouped by schematic name (board name for pins only on
    /// the board). Board nets that no pin carries are listed by board name too.
    ///
    /// Each call builds the list again. [`DesignIndex::net_rows`] keeps it.
    ///
    /// A schematic net with a generated name (`Net-(R1-Pad2)`) that maps to exactly one board
    /// net, which in turn carries no other schematic net, is shown under the board's name unless
    /// it would hide a different schematic net of that name. Pins that only the board has on
    /// that net (a pad with no symbol pin) join the same row.
    pub fn net_rows(&self) -> Vec<NetRow> {
        struct Acc<'a> {
            row: NetRow,
            boards: BTreeSet<&'a str>,
            designators: BTreeSet<&'a str>,
            last: Option<&'a PinRow>,
        }
        // Aliases only need the first match and whether it is unique. A large
        // joined net can otherwise require a scan for every board-only pad.
        #[derive(Default)]
        struct SchematicName<'a> {
            generated: bool,
            board: Option<&'a str>,
            split: bool,
        }
        struct BoardName<'a> {
            first: &'a str,
            joined: bool,
            same_name: bool,
        }
        let mut schematic: HashMap<_, _> = self
            .nets
            .iter()
            .map(|n| {
                (
                    n.name.as_str(),
                    SchematicName {
                        generated: !n.named,
                        ..SchematicName::default()
                    },
                )
            })
            .collect();
        let mut boards = HashMap::new();
        for pin in &self.pins {
            let Some(s) = pin.schematic_net.as_deref() else {
                continue;
            };
            // An isolated pin also reserves its name in the pin table.
            let sch = schematic.entry(s).or_default();
            if let Some(b) = pin.board_net.as_deref() {
                sch.split |= *sch.board.get_or_insert(b) != b;
                let board = boards.entry(b).or_insert(BoardName {
                    first: s,
                    joined: false,
                    same_name: false,
                });
                board.joined |= board.first != s;
                board.same_name |= s == b;
            }
        }
        let board_alias = |sch: &str| {
            let name = schematic.get(sch)?;
            if !name.generated || name.split {
                return None;
            }
            let board = name.board?;
            (!schematic.contains_key(board) && !boards.get(board)?.joined).then_some(board)
        };
        let new_row = |key: &str, schematic_name: Option<&str>| Acc {
            row: NetRow {
                name: schematic_name
                    .and_then(board_alias)
                    .unwrap_or(key)
                    .to_owned(),
                schematic_name: schematic_name.map(str::to_owned),
                board_names: Vec::new(),
                designators: Vec::new(),
                pins: Vec::new(),
            },
            boards: BTreeSet::new(),
            designators: BTreeSet::new(),
            last: None,
        };
        // A board-only pad can sort before every symbol pin on the net.
        let mut rows: BTreeMap<_, _> = schematic
            .keys()
            .map(|&name| (name, new_row(name, Some(name))))
            .collect();
        // A pin only on the board joins the schematic net shown under its board net's name, so
        // that one name is one row. When another schematic net has the name of this board net, the
        // pin joins the one that the board net belongs to.
        let shown_as_board = |board: &str| {
            let link = boards.get(board)?;
            let taken = !link.same_name && schematic.contains_key(board);
            (taken || board_alias(link.first) == Some(board)).then_some(link.first)
        };
        let mut listed = HashSet::new();
        for p in &self.pins {
            let board = p.board_net.as_deref();
            let sch = p
                .schematic_net
                .as_deref()
                .or_else(|| board.and_then(shown_as_board));
            let Some(key) = sch.or(board) else {
                continue;
            };
            let acc = rows.entry(key).or_insert_with(|| new_row(key, sch));
            if let Some(b) = board
                && acc.boards.insert(b)
            {
                listed.insert(b);
                acc.row.board_names.push(b.to_owned());
            }
            if acc.designators.insert(&p.designator) {
                acc.row.designators.push(p.designator.clone());
            }
            // Other nets of the same pin can intervene between two of its pads.
            let again = acc.last.is_some_and(|l| {
                !p.number.is_empty()
                    && l.component == p.component
                    && (&l.designator, &l.number) == (&p.designator, &p.number)
            });
            acc.last = Some(p);
            if again {
                continue;
            }
            acc.row.pins.push((p.designator.clone(), p.number.clone()));
        }
        // A bare board net matches the original schematic name, even if the row
        // displays the name of a different board net that carries the pins.
        let mut extra = Vec::new();
        for name in &self.board_nets {
            if !listed.insert(name.as_str()) {
                continue;
            }
            if let Some(acc) = rows.get_mut(name.as_str()) {
                acc.row.board_names.push(name.clone());
            } else {
                let mut row = new_row(name, None).row;
                row.board_names.push(name.clone());
                extra.push(row);
            }
        }
        let mut out: Vec<NetRow> = rows.into_values().map(|a| a.row).chain(extra).collect();
        for r in &mut out {
            r.designators.sort_by(|a, b| natural_cmp(a, b));
            r.pins.sort_by(by_pin);
        }
        out.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        out
    }

    /// Gives the checks of a designator the parts that have it.
    fn name_parts_of_checks(&mut self) {
        let mut parts: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, row) in self.components.iter().enumerate() {
            parts.entry(&row.designator).or_default().push(i);
        }
        for found in &mut self.checks {
            let named = found.designator.as_deref().and_then(|d| parts.get(d));
            // Of several footprints with one designator only the first was compared with the symbol.
            let compared = |i: &usize| {
                let row = self.components.get(*i);
                let codes = [
                    codes::VALUE_MISMATCH,
                    codes::FOOTPRINT_MISMATCH,
                    codes::ASSEMBLY_MISMATCH,
                ];
                !codes.contains(&found.code.as_str())
                    || row.is_some_and(|c| c.reconciliation == Reconciliation::Matched)
            };
            found.components = named
                .into_iter()
                .flatten()
                .copied()
                .filter(compared)
                .collect();
        }
    }

    /// The parts of `board` that are not fitted, as indices into [`Board::components`](ecad_model::Board), such as for
    /// a 3D view: those that the rows of the project leave out, and of the parts without a row those that the board
    /// marks. `board` is the one that was analysed.
    pub fn not_fitted(&self, board: &ecad_model::Board) -> BTreeSet<usize> {
        let mut dnp: Vec<bool> = (board.components.iter())
            .map(|part| part.do_not_populate)
            .collect();
        for row in &self.components {
            if let Some(part) = row.board.and_then(|i| dnp.get_mut(i)) {
                *part = row.dnp;
            }
        }
        let parts = dnp.iter().enumerate();
        parts.filter_map(|(i, dnp)| dnp.then_some(i)).collect()
    }

    /// Nets that touch `designator`.
    pub fn nets_of(&self, designator: &str) -> BTreeSet<&str> {
        self.pins
            .iter()
            .filter(|p| p.designator == designator)
            .filter_map(|p| p.schematic_net.as_deref().or(p.board_net.as_deref()))
            .collect()
    }
}

/// Applies one part's variant changes: the alternate part first (library reference,
/// footprint, its fields), then the variant's own field overrides, then the fitted/BOM/board
/// states the variant sets. Fields named like the value or the footprint
/// ([`FieldRole::from_name`]) also replace the row's `value` / `footprint`.
fn apply_variant(row: &mut ComponentRow, part: &VariantPart, format: ecad_model::SourceFormat) {
    let kicad = format == ecad_model::SourceFormat::KiCad;
    let fields = |row: &mut ComponentRow, fields: &BTreeMap<String, String>| {
        for (k, val) in fields {
            match FieldRole::from_name(k) {
                FieldRole::Value => row.value.clone_from(val),
                FieldRole::Footprint => row.footprint.clone_from(val),
                _ => {}
            }
            // The KiCad reader keeps these fields under both their source
            // spelling and a lowercase lookup key for meaningful values.
            if kicad && matches!(k.as_str(), "Description" | "Datasheet") {
                let canonical = k.to_ascii_lowercase();
                if val.is_empty() || val == "~" {
                    row.properties.remove(&canonical);
                } else {
                    row.properties.insert(canonical, val.clone());
                }
            }
            row.properties.insert(k.clone(), val.clone());
        }
    };
    if let Some(alt) = &part.alternate {
        if !alt.lib_id.is_empty() {
            row.lib_id.clone_from(&alt.lib_id);
        }
        if let Some(fp) = &alt.footprint {
            row.footprint.clone_from(fp);
            if let Some(value) = row.properties.get_mut("Footprint") {
                value.clone_from(fp);
            }
        }
        fields(row, &alt.fields);
    }
    fields(row, &part.fields);
    if let Some(dnp) = part.dnp {
        row.dnp = dnp;
    }
    if let Some(x) = part.exclude_from_bom {
        row.exclude_from_bom = x;
    }
    if let Some(x) = part.exclude_from_board {
        row.exclude_from_board = x;
    }
}

/// The error for a variant that the design does not have.
fn unknown_variant(design: &Design, asked: &str) -> Check {
    let names: Vec<&str> = design.variants.iter().map(|v| v.name.as_str()).collect();
    let known = if names.is_empty() {
        "It has none".to_owned()
    } else {
        format!("It has {}", names.join(", "))
    };
    check(
        Severity::Error,
        codes::UNKNOWN_VARIANT,
        format!("The design has no variant {asked}. {known}. The parts are as drawn."),
        None,
    )
}

/// Whether both the schematic and the board of a design can mark a part "do not populate" and "exclude from BOM".
fn shared_marks(source: &ecad_model::SourceInfo) -> [bool; 2] {
    use ecad_model::SourceFormat as Format;
    // KiCad 6 is the first with "exclude from BOM" in both files. KiCad 7 has "do not populate" in the schematic only.
    const BOM: u64 = 20_211_014;
    const DNP_DRAWN: u64 = 20_220_914;
    const DNP_ON_BOARD: u64 = 20_230_410;
    match source.format {
        Format::KiCad => {
            let number = |version: &Option<String>| version.as_ref()?.parse::<u64>().ok();
            let drawn = number(&source.version).unwrap_or(u64::MAX);
            // A project is mostly saved by one KiCad.
            let placed = number(&source.board_version).unwrap_or(drawn);
            [
                drawn >= DNP_DRAWN && placed >= DNP_ON_BOARD,
                drawn.min(placed) >= BOM,
            ]
        }
        // A part that is not fitted is so in a variant, which the board does not keep.
        Format::Altium => [false, true],
        Format::Other => [true; 2],
        // The board of EAGLE has the mark of the current variant, and the schematic those of all variants. The others
        // have neither.
        _ => [false; 2],
    }
}

/// The footprints that the symbol allows beside its own. Allegro places any of `ALT_SYMBOLS`, such as `(T:A,B;B:C)` with
/// those for the top and for the bottom.
fn alternates(row: &ComponentRow) -> impl Iterator<Item = &str> {
    let lists = row.properties.iter();
    let lists = lists.filter(|(name, _)| name.trim().eq_ignore_ascii_case("ALT_SYMBOLS"));
    lists
        .flat_map(|(_, list)| list.split(['(', ')', ',', ';']))
        .map(|name| footprint_name(name).trim())
}

/// What the saved symbol in `row` and its footprint on the board say differently. What a variant of the design gives the
/// part is no difference: the board can have been saved for it.
fn disagreements(
    row: &ComponentRow,
    placed: &ecad_model::board::Component,
    design: &Design,
) -> Vec<Check> {
    let designator = placed.designator.as_str();
    let varied = design.variants.iter().filter_map(|v| {
        let mut varied = row.clone();
        apply_variant(&mut varied, v.part(designator)?, design.source.format);
        Some(varied)
    });
    let varied: Vec<ComponentRow> = varied.collect();
    let allows =
        |is_same: &dyn Fn(&ComponentRow) -> bool| is_same(row) || varied.iter().any(is_same);
    let warning = |code, message| check(Severity::Warning, code, message, Some(designator));
    let mut out = Vec::new();
    let mut differ = |code, what: &str, drawn: &str, placed: &str, same: bool| {
        if !drawn.is_empty() && !placed.is_empty() && !same {
            let text = format!(
                "{designator} has different saved schematic and PCB {what}: {drawn} and {placed}."
            );
            let mut found = warning(code, text);
            found.items = vec![drawn.to_owned(), placed.to_owned()];
            out.push(found);
        }
    };
    let (drawn, on_board) = (row.value.trim(), placed.value.trim());
    let same = allows(&|row| row.value.trim() == on_board);
    differ(codes::VALUE_MISMATCH, "values", drawn, on_board, same);
    let names = [&row.footprint, &placed.footprint].map(|name| footprint_name(name).trim());
    let [drawn, on_board] = names;
    // Allegro and the OrCAD schematic beside it write one name in different cases.
    let is_placed = |name: &str| name.eq_ignore_ascii_case(on_board);
    let same = allows(&|row| is_placed(footprint_name(&row.footprint).trim()))
        || alternates(row).any(is_placed);
    differ(
        codes::FOOTPRINT_MISMATCH,
        "footprints",
        drawn,
        on_board,
        same,
    );
    let [has_dnp, has_bom] = shared_marks(&design.source);
    let is_fitted_so = allows(&|row| row.dnp == placed.do_not_populate);
    let is_listed_so = allows(&|row| row.exclude_from_bom == placed.exclude_from_bom);
    for (mark, is_on_board, same) in [
        (
            "do not populate",
            placed.do_not_populate,
            is_fitted_so || !has_dnp,
        ),
        (
            "exclude from BOM",
            placed.exclude_from_bom,
            is_listed_so || !has_bom,
        ),
    ] {
        if same {
            continue;
        }
        let side = if is_on_board {
            "on the PCB, not in the schematic"
        } else {
            "in the schematic, not on the PCB"
        };
        let text = format!("{designator} is marked {mark} only {side}.");
        out.push(warning(codes::ASSEMBLY_MISMATCH, text));
    }
    out
}

/// The parts that only one side has.
fn unmatched(components: &[ComponentRow]) -> impl Iterator<Item = Check> + '_ {
    components.iter().enumerate().filter_map(|(i, row)| {
        let place = match row.reconciliation {
            Reconciliation::SchematicOnly if !row.exclude_from_board => "schematic",
            Reconciliation::PcbOnly => "PCB",
            Reconciliation::SchematicOnly | Reconciliation::Matched => return None,
        };
        let mut found = check(
            Severity::Info,
            codes::UNMATCHED_REFERENCE,
            format!("{} appears only in the {place}.", row.designator),
            Some(row.designator.as_str()),
        );
        found.components = vec![i];
        Some(found)
    })
}

/// A diagnostic of the reader as a finding.
fn noted(d: &ecad_model::Diagnostic) -> Check {
    Check {
        file: d.file.clone(),
        line: d.line,
        items: d.items.clone(),
        layer: d.layer.clone(),
        at: d.at,
        count: d.count,
        ..check(d.severity, &d.code, d.message.clone(), None)
    }
}

fn check(severity: Severity, code: &str, message: String, designator: Option<&str>) -> Check {
    Check {
        severity,
        code: code.to_owned(),
        message,
        designator: designator.map(str::to_owned),
        components: Vec::new(),
        pins: Vec::new(),
        nets: Vec::new(),
        file: None,
        line: None,
        items: Vec::new(),
        layer: None,
        at: None,
        count: None,
    }
}

/// The order of pins, given as designator and number.
fn by_pin(a: &(String, String), b: &(String, String)) -> std::cmp::Ordering {
    natural_cmp(&a.0, &b.0).then_with(|| natural_cmp(&a.1, &b.1))
}

/// Whether a designator has been annotated. Unannotated ones (`R?`, `REF**`, `G***`, empty)
/// do not name one part. A designator without a digit (`ANT`, `BT`, `SW_BOOT`) is an
/// ordinary, unique name in Altium and KiCad and counts as annotated.
fn annotated(designator: &str) -> bool {
    !designator.is_empty() && !designator.contains('?') && !designator.ends_with('*')
}

fn pins(
    design: &Design,
    sch: Option<&Schematic>,
    components: &[ComponentRow],
    nets: &[SchNet],
    isolated: &HashSet<PinRef>,
) -> Vec<PinRow> {
    let mut net_of: BTreeMap<PinRef, &str> = BTreeMap::new();
    for n in nets {
        for p in &n.pins {
            net_of.insert(*p, &n.name);
        }
    }
    // Pads by component, once.
    let mut pads_of: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut points_of: BTreeMap<&str, Vec<&TestPoint>> = BTreeMap::new();
    if let Some(board) = &design.board {
        for (i, pad) in board.pads.iter().enumerate() {
            if let Some(c) = pad.component
                && !pad.number.is_empty()
            {
                pads_of.entry(c).or_default().push(i);
            }
        }
        for point in &board.test_points {
            if !point.designator.is_empty() && !point.pin.is_empty() {
                points_of.entry(&point.designator).or_default().push(point);
            }
        }
    }
    let net_name = |net: Option<usize>| {
        let name = &design.board.as_ref()?.nets.get(net?)?.name;
        (!name.is_empty()).then(|| name.clone())
    };
    let mut out = Vec::new();
    for (ci, c) in components.iter().enumerate() {
        let mut contacts = Contacts::new();
        let mut unnumbered = 0_usize;
        let mut symbols = HashSet::new();
        if let Some(sch) = sch {
            for r in &c.symbols {
                let inst = &sch.instances[r.instance];
                let sym = &sch.sheets[inst.sheet].symbols[r.symbol];
                // A reused sheet without per-instance designators repeats the first placement
                // of a unit. Different units can share a pad and disagree on its net.
                let unit = sym.unit_in(&inst.path);
                let again = !symbols.insert((inst.sheet, r.symbol, unit))
                    && !sym.instance_designators.contains_key(&inst.path);
                for (pi, pin) in sym.pins_in(&inst.path).iter().enumerate() {
                    let id = PinRef {
                        instance: r.instance,
                        symbol: r.symbol,
                        pin: pi,
                    };
                    let net = net_of.get(&id);
                    for number in pin.pad_numbers() {
                        if number.is_empty() {
                            unnumbered += 1;
                        }
                        let own = if number.is_empty() { unnumbered } else { 0 };
                        let contact =
                            contacts
                                .entry((number.clone(), own))
                                .or_insert_with(|| Contact {
                                    name: pin.name.clone(),
                                    ..Contact::default()
                                });
                        let on_net = net.filter(|_| !again || contact.schematic.is_empty());
                        match on_net {
                            Some(net) => contact
                                .schematic
                                .entry((*net).to_owned())
                                .or_default()
                                .push(id),
                            None => contact.loose_pins.push(id),
                        }
                        match net {
                            // Two unannotated placements can share the same designator and
                            // number without sharing a net.
                            None if isolated.contains(&id) && annotated(&c.designator) => {
                                contact.isolated.get_or_insert_with(|| {
                                    connectivity::kicad_pin_name(sym, &inst.path, pin, true).1
                                });
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if let (Some(board), Some(bi)) = (&design.board, c.board) {
            for &i in pads_of.get(&bi).into_iter().flatten() {
                let Some(pad) = board.pads.get(i) else {
                    continue;
                };
                let contact = contacts.entry((pad.number.clone(), 0)).or_default();
                match net_name(pad.net) {
                    Some(net) => contact.board.entry(net).or_default().push(i),
                    None => contact.loose_pads.push(i),
                }
            }
        }
        // A designator that names no one part cannot say which part a test point is on. Of several parts with an
        // annotated one the first has the points.
        let points = annotated(&c.designator).then(|| points_of.remove(c.designator.as_str()));
        add_points(&mut contacts, points.flatten().as_deref(), &net_name);
        out.extend(rows_of(&c.designator, Some(ci), contacts));
    }
    // Points of parts that nothing else names.
    let mut others: Vec<_> = points_of.into_iter().collect();
    others.sort_by(|a, b| natural_cmp(a.0, b.0));
    for (designator, points) in others {
        let mut contacts = BTreeMap::new();
        add_points(&mut contacts, Some(&points), &net_name);
        out.extend(rows_of(designator, None, contacts));
    }
    out
}

/// The pins and pads of a part by number. Those without a number are told apart by the count.
type Contacts = BTreeMap<(String, usize), Contact>;

/// Adds the pins that only test points tell of. A pad says more about its pin than a test point does.
fn add_points(
    contacts: &mut Contacts,
    points: Option<&[&TestPoint]>,
    net_name: &dyn Fn(Option<usize>) -> Option<String>,
) {
    for point in points.unwrap_or_default() {
        let contact = contacts.entry((point.pin.clone(), 0)).or_default();
        // A contact has either pad lists from the board or empty lists from test
        // points, never both. Do not rescan all prior nets for each new point.
        let has_pad = !contact.loose_pads.is_empty()
            || contact
                .board
                .values()
                .next()
                .is_some_and(|pads| !pads.is_empty());
        if !has_pad && let Some(net) = net_name(point.net) {
            contact.board.entry(net).or_default();
        }
    }
}

/// The rows of one part, by number.
fn rows_of(designator: &str, component: Option<usize>, contacts: Contacts) -> Vec<PinRow> {
    let mut list: Vec<PinRow> = Vec::new();
    for ((number, _), mut contact) in contacts {
        // Match KiCad XML for isolated pins, without making them wired nets. A connected
        // unit of a shared pin takes priority.
        if let Some(pin) = contact.isolated.take()
            && contact.schematic.is_empty()
        {
            let pins = std::mem::take(&mut contact.loose_pins);
            contact
                .schematic
                .insert(format!("unconnected-({pin})"), pins);
        }
        let name = std::mem::take(&mut contact.name);
        let mut loose_pins = std::mem::take(&mut contact.loose_pins);
        let mut loose_pads = std::mem::take(&mut contact.loose_pads);
        for (schematic_net, board_net) in contact.net_pairs() {
            let pins = schematic_net.and_then(|n| contact.schematic.get(n));
            let pads = board_net.and_then(|n| contact.board.get(n));
            let mut row = PinRow {
                designator: designator.to_owned(),
                number: number.clone(),
                name: name.clone(),
                component,
                symbol_pins: pins.cloned().unwrap_or_default(),
                pads: pads.cloned().unwrap_or_default(),
                schematic_net: schematic_net.map(str::to_owned),
                board_net: board_net.map(str::to_owned),
            };
            row.symbol_pins.append(&mut loose_pins);
            row.pads.append(&mut loose_pads);
            list.push(row);
        }
    }
    list.sort_by(|a, b| natural_cmp(&a.number, &b.number));
    list
}

/// Where a unit of a part is placed first.
struct Placed<'a> {
    /// Sheet and symbol index.
    symbol: (usize, usize),
    /// Path of an instance for which the source names the part.
    named: Option<&'a str>,
}

/// The pins and pads of one number of a part.
#[derive(Default)]
struct Contact {
    name: String,
    /// The nets of its pins, and of its pads, with the pins and pads on each.
    schematic: BTreeMap<String, Vec<PinRef>>,
    board: BTreeMap<String, Vec<usize>>,
    /// Its pins and pads that add no net.
    loose_pins: Vec<PinRef>,
    loose_pads: Vec<usize>,
    /// Name of its first KiCad pin that is on no net, for `unconnected-(…)`.
    isolated: Option<String>,
}

impl Contact {
    /// The nets of its pins and pads side by side, one pair in the usual case. Nets of one name
    /// go together, then the others in order; what is left over goes with the first net of the
    /// other side. Every net is in a pair.
    fn net_pairs(&self) -> Vec<(Option<&str>, Option<&str>)> {
        // Most contacts need one row, including those missing one or both nets.
        let count = self.schematic.len().max(self.board.len());
        let mut schematic = self.schematic.keys().map(String::as_str);
        let mut board = self.board.keys().map(String::as_str);
        if count <= 1 {
            return vec![(schematic.next(), board.next())];
        }
        let mut pairs = Vec::with_capacity(count);
        let mut others = Vec::new();
        for name in schematic {
            if self.board.contains_key(name) {
                pairs.push((Some(name), Some(name)));
            } else {
                others.push(name);
            }
        }
        let mut schematic = others.into_iter();
        let mut board = board.filter(|name| !self.schematic.contains_key(*name));
        // A surplus net pairs with the first equal name, or with the first
        // unmatched name when the two sides have none in common.
        while pairs.len() < count {
            let (first_schematic, first_board) = pairs.first().copied().unwrap_or_default();
            pairs.push((
                schematic.next().or(first_schematic),
                board.next().or(first_board),
            ));
        }
        pairs
    }
}

/// The footprint name without its library (`Resistor_SMD:R_0603` → `R_0603`): the board
/// names a placed footprint without the library a symbol names it with.
pub fn footprint_name(footprint: &str) -> &str {
    footprint.rsplit(':').next().unwrap_or(footprint)
}

fn bom(components: &[ComponentRow]) -> Vec<BomRow> {
    bom_by(components, |c| {
        let listed = !c.dnp && !c.exclude_from_bom;
        listed.then(|| {
            (
                c.value.as_str(),
                footprint_name(&c.footprint),
                c.part_number(),
            )
        })
    })
}

/// A bill of materials with lines of the caller's choice: parts with equal keys are one line, and a part without a key
/// is left out. [`Project::bom`] leaves out what is not fitted or excluded, and its key is the value, the footprint
/// name and the part number.
///
/// Lines and the parts in them are in the order of `components`. A line has the value and footprint of its first part,
/// and a part number only when all its parts have the same.
///
/// ```
/// use ecad_model::Design;
/// use ecad_model::board::{Board, Component};
/// use ecad_project::{Project, bom_by};
///
/// let capacitor = |designator: &str, voltage: &str| Component {
///     designator: designator.into(),
///     value: "100n".into(),
///     properties: [("Voltage".to_owned(), voltage.to_owned())].into(),
///     ..Component::default()
/// };
/// let board = Board {
///     components: vec![capacitor("C1", "16V"), capacitor("C2", "50V")],
///     ..Board::default()
/// };
/// let project = Project::analyze(&Design { board: Some(board), ..Design::default() }, None);
/// assert_eq!(project.bom.len(), 1);
/// let lines = bom_by(&project.components, |c| {
///     (!c.dnp).then(|| (&c.value, c.properties.get("Voltage")))
/// });
/// assert_eq!(lines.len(), 2);
/// ```
pub fn bom_by<'a, K: Ord>(
    components: &'a [ComponentRow],
    key: impl Fn(&'a ComponentRow) -> Option<K>,
) -> Vec<BomRow> {
    let mut groups: BTreeMap<K, Vec<(usize, &ComponentRow)>> = BTreeMap::new();
    for (i, c) in components.iter().enumerate() {
        if let Some(key) = key(c) {
            groups.entry(key).or_default().push((i, c));
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by_key(|parts| parts.first().map(|(i, _)| *i));
    let row = |parts: Vec<(usize, &ComponentRow)>| {
        let (_, first) = parts.first()?;
        let number = first.part_number();
        let same = parts.iter().all(|(_, c)| c.part_number() == number);
        Some(BomRow {
            value: first.value.clone(),
            footprint: first.footprint.clone(),
            designators: parts.iter().map(|(_, c)| c.designator.clone()).collect(),
            quantity: parts.len(),
            part_number: number.filter(|_| same).map(str::to_owned),
            components: parts.iter().map(|(i, _)| *i).collect(),
        })
    };
    groups.into_iter().filter_map(row).collect()
}
