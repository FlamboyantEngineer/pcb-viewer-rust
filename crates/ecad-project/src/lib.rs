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

pub mod connectivity;

use std::borrow::Cow;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ecad_model::schematic::{FieldRole, Schematic};
use ecad_model::{Design, Severity, VariantPart};

#[cfg(feature = "serde")]
use serde::Serialize;

pub use connectivity::{
    LabelRef, PinRef, SchNet, child_instance, label_targets, label_targets_for_format, natural_cmp,
    schematic_nets,
};

/// Net name to the names of the nets it meets on the other side.
type NetMap<'a> = BTreeMap<&'a str, Vec<String>>;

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

/// A pin of a component, with its schematic and board nets.
///
/// A number is listed once unless its pins or pads are on different nets: then there is a row for
/// each of these nets. Pins without a number have a row each.
#[derive(Debug, Clone, PartialEq, Eq)]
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
pub struct Check {
    /// How serious it is.
    pub severity: Severity,
    /// Stable code such as `UNMATCHED_REFERENCE`.
    pub code: String,
    /// Human-readable message.
    pub message: String,
    /// The designator involved, when there is one.
    pub designator: Option<String>,
}

/// The answers for one design and variant.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct Project {
    /// Components in natural designator order.
    pub components: Vec<ComponentRow>,
    /// Pins of every component.
    pub pins: Vec<PinRow>,
    /// Schematic nets.
    pub nets: Vec<SchNet>,
    /// Bill of materials for the selected variant.
    pub bom: Vec<BomRow>,
    /// Findings, including the reader's diagnostics.
    pub checks: Vec<Check>,
}

/// Altium can write upper-case board names for mixed-case signal labels.
/// Preserve the board spelling only for unique, case-only matches. Neither
/// different names nor distinct nets differing by case may be conflated.
fn altium_net_spelling(nets: &mut [SchNet], board: &ecad_model::board::Board) {
    let mut spellings = HashMap::new();
    for n in &board.nets {
        spellings
            .entry(n.name.to_ascii_uppercase())
            .and_modify(|v| *v = None)
            .or_insert(Some(&n.name));
    }
    let mut seen = BTreeSet::new();
    for n in nets.iter() {
        let key = n.name.to_ascii_uppercase();
        if !seen.insert(key.clone()) {
            spellings.remove(&key);
        }
    }
    for n in nets.iter_mut() {
        if let Some(Some(name)) = spellings.get(&n.name.to_ascii_uppercase()) {
            n.name.clone_from(name);
        }
    }
    nets.sort_by(|a, b| natural_cmp(&a.name, &b.name));
}

impl Project {
    /// Analyses `design`, preferring an exact variant name before an ASCII case-insensitive
    /// match. An unknown name or `None` analyses the design as drawn.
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
        let variant = variant.and_then(|v| {
            design.variants.iter().find(|x| x.name == v).or_else(|| {
                design
                    .variants
                    .iter()
                    .find(|x| x.name.eq_ignore_ascii_case(v))
            })
        });
        let mut rows: BTreeMap<String, ComponentRow> = BTreeMap::new();
        let mut identities: BTreeMap<String, BTreeSet<(String, String)>> = BTreeMap::new();
        // The first symbol that places each unit of an annotated designator, and the
        // designators that place one unit more than once.
        let mut placed: BTreeMap<(String, u32), Placed> = BTreeMap::new();
        let mut duplicated: BTreeSet<String> = BTreeSet::new();

        // The schematic with its instance list, borrowed when the reader built it.
        let schematic = design.schematic.as_ref().map(|s| {
            if s.instances.is_empty() || !connectivity::valid_instances(s) {
                if !s.instances.is_empty() {
                    out.checks.push(check(
                        Severity::Error,
                        "INVALID_SHEET_INSTANCE",
                        "The saved sheet hierarchy has invalid indices. It was rebuilt from the source sheets.".into(),
                        None,
                    ));
                }
                let mut s = s.clone();
                if let Err(message) = connectivity::rebuild_instances(&mut s, design.source.format) {
                    out.checks.push(check(
                        Severity::Error,
                        "SHEET_INSTANCE_LIMIT",
                        message.into(),
                        None,
                    ));
                }
                Cow::Owned(s)
            } else {
                Cow::Borrowed(s)
            }
        });
        if let Some(sch) = &schematic {
            for (ii, inst) in sch.instances.iter().enumerate() {
                let sheet = &sch.sheets[inst.sheet];
                let masks = connectivity::has_compile_masks(sheet);
                for (si, sym) in sheet.symbols.iter().enumerate() {
                    let des = sym.designator_in(&inst.path).to_owned();
                    // Power and other virtual symbols carry a leading '#'.
                    if des.is_empty() || des.starts_with('#') || sym.power {
                        continue;
                    }
                    // Altium does not compile what lies inside a compile mask.
                    if masks && connectivity::symbol_masked(sheet, sym, &inst.path) {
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
            out.nets = connectivity::nets_for_format(sch, design.source.format, &mut notes);
            if notes.bus_cut {
                out.checks.push(check(
                    Severity::Warning,
                    "BUS_MEMBER_LIMIT",
                    "A bus name has too many members or an alias that contains itself. Some of its members are not connected.".into(),
                    None,
                ));
            }
            if notes.path_cut {
                out.checks.push(check(
                    Severity::Warning,
                    "SHEET_PATH_LIMIT",
                    "Sheet paths are too long for the net names. The number of the sheet stands in their place.".into(),
                    None,
                ));
            }
            if design.source.format == ecad_model::SourceFormat::Altium
                && let Some(board) = &design.board
            {
                altium_net_spelling(&mut out.nets, board);
            }
            for (des, ids) in &identities {
                if ids.len() > 1 {
                    out.checks.push(check(
                        Severity::Warning,
                        "AMBIGUOUS_REFERENCE",
                        format!("{des} is used by more than one different part in the schematic."),
                        Some(des),
                    ));
                }
            }
            for des in &duplicated {
                out.checks.push(check(
                    Severity::Warning,
                    "DUPLICATE_REFERENCE",
                    format!("{des} is placed more than once in the schematic."),
                    Some(des),
                ));
            }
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
                        if row.footprint.is_empty() {
                            row.footprint.clone_from(&c.footprint);
                        }
                        if annotated(&c.designator)
                            && !row.value.is_empty()
                            && !c.value.is_empty()
                            && row.value != c.value
                        {
                            out.checks.push(check(
                                Severity::Warning,
                                "VALUE_MISMATCH",
                                format!(
                                    "{} has different saved schematic and PCB values.",
                                    c.designator
                                ),
                                Some(&c.designator),
                            ));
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
                        "AMBIGUOUS_REFERENCE",
                        format!("{n} board components use reference {des}."),
                        Some(des),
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

        if has_schematic && design.board.is_some() {
            for row in rows.values() {
                let unmatched = match row.reconciliation {
                    Reconciliation::SchematicOnly => !row.exclude_from_board,
                    Reconciliation::PcbOnly => true,
                    Reconciliation::Matched => false,
                };
                if unmatched {
                    let place = if row.reconciliation == Reconciliation::PcbOnly {
                        "PCB"
                    } else {
                        "schematic"
                    };
                    out.checks.push(check(
                        Severity::Info,
                        "UNMATCHED_REFERENCE",
                        format!("{} appears only in the {place}.", row.designator),
                        Some(&row.designator),
                    ));
                }
            }
        }

        out.components = rows.into_values().collect();
        out.components
            .sort_by(|a, b| natural_cmp(&a.designator, &b.designator));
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
        out.checks.extend(design.diagnostics.iter().map(|d| Check {
            severity: d.severity,
            code: d.code.clone(),
            message: d.message.clone(),
            designator: None,
        }));
        out
    }

    /// The component with `designator`.
    pub fn component(&self, designator: &str) -> Option<&ComponentRow> {
        self.components.iter().find(|c| c.designator == designator)
    }

    /// Nets across schematic and board, grouped by schematic name (board name for pins only on
    /// the board), with board nets that no pin carries in the schematic listed by board name.
    ///
    /// A schematic net with a generated name (`Net-(R1-Pad2)`) that maps to exactly one board
    /// net, which in turn carries no other schematic net, is shown under the board's name: the
    /// tools generate those names differently and the board's is the one users search for. Pins
    /// that only the board has on that net (a pad with no symbol pin) join the same row.
    pub fn net_rows(&self) -> Vec<NetRow> {
        struct Acc {
            row: NetRow,
            boards: BTreeSet<String>,
            designators: BTreeSet<String>,
        }
        let generated: BTreeSet<&str> = self
            .nets
            .iter()
            .filter(|n| !n.named)
            .map(|n| n.name.as_str())
            .collect();
        let (sch_to_board, board_to_sch) = self.net_maps();
        let shown = |sch: &str| -> String {
            if generated.contains(sch)
                && let Some(boards) = sch_to_board.get(sch)
                && boards.len() == 1
                && let Some(b) = boards.first()
                && board_to_sch.get(b.as_str()).is_some_and(|s| s.len() == 1)
            {
                return b.clone();
            }
            sch.to_owned()
        };
        let mut rows: BTreeMap<String, Acc> = BTreeMap::new();
        let new_row = |name: String, schematic_name: Option<String>| Acc {
            row: NetRow {
                name,
                schematic_name,
                board_names: Vec::new(),
                designators: Vec::new(),
                pins: Vec::new(),
            },
            boards: BTreeSet::new(),
            designators: BTreeSet::new(),
        };
        // A pin only on the board joins the schematic net shown under its board net's name, so
        // that one name is one row.
        let shown_as_board = |board: &str| -> Option<String> {
            let sch = board_to_sch.get(board).filter(|s| s.len() == 1)?.first()?;
            (shown(sch) == board).then(|| sch.clone())
        };
        let mut last = None;
        for p in &self.pins {
            let Some(key) = p.schematic_net.clone().or_else(|| {
                let board = p.board_net.as_deref()?;
                shown_as_board(board).or_else(|| Some(board.to_owned()))
            }) else {
                continue;
            };
            let acc = rows.entry(key.clone()).or_insert_with(|| {
                let sch = p
                    .schematic_net
                    .clone()
                    .or_else(|| p.board_net.as_deref().and_then(shown_as_board));
                new_row(sch.as_deref().map_or(key, shown), sch)
            });
            if let Some(b) = &p.board_net
                && acc.boards.insert(b.clone())
            {
                acc.row.board_names.push(b.clone());
            }
            if acc.designators.insert(p.designator.clone()) {
                acc.row.designators.push(p.designator.clone());
            }
            // A pin whose pads are on several nets has a row for each of them.
            let again = last.is_some_and(|l: &PinRow| {
                !p.number.is_empty()
                    && (&l.designator, &l.number) == (&p.designator, &p.number)
                    && l.schematic_net == p.schematic_net
                    && l.board_net != p.board_net
            });
            last = Some(p);
            if again && p.schematic_net.is_some() {
                continue;
            }
            acc.row.pins.push((p.designator.clone(), p.number.clone()));
        }
        for n in &self.nets {
            rows.entry(n.name.clone())
                .or_insert_with(|| new_row(shown(&n.name), Some(n.name.clone())));
        }
        let mut out: Vec<NetRow> = rows.into_values().map(|a| a.row).collect();
        for r in &mut out {
            r.designators.sort_by(|a, b| natural_cmp(a, b));
            r.pins
                .sort_by(|a, b| natural_cmp(&a.0, &b.0).then_with(|| natural_cmp(&a.1, &b.1)));
        }
        out.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        out
    }

    /// Schematic net name to the board nets its pins carry, and board net name to the
    /// schematic nets of its pins, both in first-seen order.
    fn net_maps(&self) -> (NetMap<'_>, NetMap<'_>) {
        let mut sch_to_board = NetMap::new();
        let mut board_to_sch = NetMap::new();
        let mut pairs: BTreeSet<(&str, &str)> = BTreeSet::new();
        for p in &self.pins {
            if let (Some(s), Some(b)) = (&p.schematic_net, &p.board_net)
                && pairs.insert((s, b))
            {
                sch_to_board.entry(s).or_default().push(b.clone());
                board_to_sch.entry(b).or_default().push(s.clone());
            }
        }
        (sch_to_board, board_to_sch)
    }

    /// Checks that schematic and board agree on connectivity, in both directions: a
    /// schematic net whose pins sit on several board nets, and a board net whose pins belong
    /// to several schematic nets.
    pub fn net_mismatches(&self) -> Vec<Check> {
        let mut out = Vec::new();
        // The first designator on each net, found in one pass.
        let mut on_schematic: HashMap<&str, &str> = HashMap::new();
        let mut on_board: HashMap<&str, &str> = HashMap::new();
        for p in &self.pins {
            for (first, net) in [
                (&mut on_schematic, &p.schematic_net),
                (&mut on_board, &p.board_net),
            ] {
                if let Some(net) = net {
                    let first = first.entry(net).or_insert(&p.designator);
                    if natural_cmp(&p.designator, first).is_lt() {
                        *first = &p.designator;
                    }
                }
            }
        }
        let (sch_to_board, board_to_sch) = self.net_maps();
        for (sch, boards) in &sch_to_board {
            if boards.len() > 1 {
                out.push(Check {
                    severity: Severity::Warning,
                    code: "NET_MISMATCH".into(),
                    message: format!(
                        "Schematic net {sch} is split on the board between {}.",
                        boards.join(", ")
                    ),
                    designator: on_schematic.get(sch).map(|d| (*d).to_owned()),
                });
            }
        }
        for (board, schs) in &board_to_sch {
            if schs.len() > 1 {
                out.push(Check {
                    severity: Severity::Warning,
                    code: "NET_MISMATCH".into(),
                    message: format!(
                        "Board net {board} joins schematic nets {}.",
                        schs.join(", ")
                    ),
                    designator: on_board.get(board).map(|d| (*d).to_owned()),
                });
            }
        }
        out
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

fn check(severity: Severity, code: &str, message: String, designator: Option<&String>) -> Check {
    Check {
        severity,
        code: code.to_owned(),
        message,
        designator: designator.cloned(),
    }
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
    let mut pads_of: HashMap<usize, Vec<&ecad_model::board::Pad>> = HashMap::new();
    if let Some(board) = &design.board {
        for pad in &board.pads {
            if let Some(c) = pad.component
                && !pad.number.is_empty()
            {
                pads_of.entry(c).or_default().push(pad);
            }
        }
    }
    let mut out = Vec::new();
    for c in components {
        // By number; a pin without one is a contact of its own, told apart by the count.
        let mut contacts: BTreeMap<(String, usize), Contact> = BTreeMap::new();
        let mut unnumbered = 0_usize;
        let mut symbols = HashSet::new();
        if let Some(sch) = sch {
            for r in &c.symbols {
                let inst = &sch.instances[r.instance];
                let sym = &sch.sheets[inst.sheet].symbols[r.symbol];
                // The same symbol again, on a sheet used twice whose source does not name its
                // parts per use: the nets of the first use stand for the part.
                let again = !symbols.insert((inst.sheet, r.symbol))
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
                        match net {
                            Some(net) if !again || contact.schematic.is_empty() => {
                                contact.schematic.insert((*net).to_owned());
                            }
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
            for pad in pads_of.get(&bi).into_iter().flatten() {
                let contact = contacts.entry((pad.number.clone(), 0)).or_default();
                if let Some(net) = pad.net.and_then(|n| board.nets.get(n))
                    && !net.name.is_empty()
                {
                    contact.board.insert(net.name.clone());
                }
            }
        }
        let mut list: Vec<PinRow> = Vec::new();
        for ((number, _), mut contact) in contacts {
            // Match KiCad XML for isolated pins, without making them wired nets. A connected
            // unit of a shared pin takes priority.
            if let Some(pin) = contact.isolated.take()
                && contact.schematic.is_empty()
            {
                contact.schematic.insert(format!("unconnected-({pin})"));
            }
            let name = contact.name.clone();
            for (schematic_net, board_net) in contact.net_pairs() {
                list.push(PinRow {
                    designator: c.designator.clone(),
                    number: number.clone(),
                    name: name.clone(),
                    schematic_net,
                    board_net,
                });
            }
        }
        list.sort_by(|a, b| natural_cmp(&a.number, &b.number));
        out.extend(list);
    }
    out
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
    /// Different nets of its pins, and of its pads.
    schematic: BTreeSet<String>,
    board: BTreeSet<String>,
    /// Name of its first KiCad pin that is on no net, for `unconnected-(…)`.
    isolated: Option<String>,
}

impl Contact {
    /// The nets of its pins and pads side by side, one pair in the usual case. Nets of one name
    /// go together, then the others in order; what is left over goes with the first net of the
    /// other side. Every net is in a pair.
    fn net_pairs(self) -> Vec<(Option<String>, Option<String>)> {
        let equal: Vec<String> = self.schematic.intersection(&self.board).cloned().collect();
        let schematic: Vec<String> = self.schematic.difference(&self.board).cloned().collect();
        let board: Vec<String> = self.board.difference(&self.schematic).cloned().collect();
        let first = |rest: &[String]| equal.first().or_else(|| rest.first()).cloned();
        let (any_schematic, any_board) = (first(&schematic), first(&board));
        let mut out: Vec<_> = equal
            .iter()
            .map(|n| (Some(n.clone()), Some(n.clone())))
            .collect();
        for i in 0..schematic.len().max(board.len()) {
            out.push((
                schematic.get(i).cloned().or_else(|| any_schematic.clone()),
                board.get(i).cloned().or_else(|| any_board.clone()),
            ));
        }
        if out.is_empty() {
            out.push((None, None));
        }
        out
    }
}

/// The footprint name without its library (`Resistor_SMD:R_0603` → `R_0603`): the board
/// names a placed footprint without the library a symbol names it with.
fn footprint_name(footprint: &str) -> &str {
    footprint.rsplit(':').next().unwrap_or(footprint)
}

fn bom(components: &[ComponentRow]) -> Vec<BomRow> {
    // Grouped by value and footprint name; a line shows the first spelling of its footprint
    // in component order (M4-7: `lib:name` and `name` are one part).
    let mut groups: BTreeMap<(String, String), (String, Vec<String>)> = BTreeMap::new();
    for c in components.iter().filter(|c| !c.dnp && !c.exclude_from_bom) {
        groups
            .entry((c.value.clone(), footprint_name(&c.footprint).to_owned()))
            .or_insert_with(|| (c.footprint.clone(), Vec::new()))
            .1
            .push(c.designator.clone());
    }
    let mut rows: Vec<BomRow> = groups
        .into_iter()
        .map(|((value, _), (footprint, mut designators))| {
            designators.sort_by(|a, b| natural_cmp(a, b));
            BomRow {
                quantity: designators.len(),
                value,
                footprint,
                designators,
            }
        })
        .collect();
    rows.sort_by(|a, b| natural_cmp(&a.designators[0], &b.designators[0]));
    rows
}
