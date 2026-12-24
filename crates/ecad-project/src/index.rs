//! Lookups by name and by place, for programs that link a schematic, a board and lists.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use ecad_model::Design;
use ecad_model::board::NetId;

use crate::{LabelRef, NetRow, PinRef, Project, annotated};

/// The parts and nets of a design and its analysis by name, and the net of everything drawn.
///
/// A net has up to two names, one in the schematic and one on the board. The index answers with the schematic's, and
/// with the board's for a net that is only there. Questions take either name.
///
/// The index keeps no reference to the design. Build it again when the design or the variant changes.
#[derive(Debug, Clone, Default)]
pub struct DesignIndex {
    rows: Arc<[NetRow]>,
    components: HashMap<String, usize>,
    placements: HashMap<String, Vec<usize>>,
    of_symbol: HashMap<(usize, usize), usize>,
    of_placement: HashMap<usize, usize>,
    pins: HashMap<usize, HashSet<String>>,
    /// Index into [`Project::nets`] by name.
    schematic_nets: HashMap<String, usize>,
    /// Names of [`Project::nets`].
    names: Vec<String>,
    pin_nets: HashMap<PinRef, usize>,
    wire_nets: HashMap<(usize, usize), usize>,
    label_nets: HashMap<(usize, usize), usize>,
    board_nets: HashMap<String, NetId>,
    /// The board nets that each schematic net is on.
    on_board: HashMap<usize, Vec<NetId>>,
    /// Name to answer with for each board net; `None` for one without a name.
    shown: Vec<Option<String>>,
    pads: HashMap<NetId, Vec<usize>>,
    /// Longest name in bytes, of parts and nets.
    longest: usize,
}

/// A part, pin or net that a text names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Mention {
    /// A part, as an index into [`Project::components`].
    Part(usize),
    /// A pin of a part by its number.
    Pin(usize, String),
    /// A net, by the name that [`DesignIndex`] answers with.
    Net(String),
}

impl DesignIndex {
    /// Builds the index. `project` is the analysis of `design`.
    pub fn new(design: &Design, project: &Project) -> Self {
        let mut out = Self {
            rows: project.net_rows().into(),
            ..Self::default()
        };
        for (i, part) in project.components.iter().enumerate() {
            out.components.entry(part.designator.clone()).or_insert(i);
            for s in &part.symbols {
                out.of_symbol.insert((s.instance, s.symbol), i);
            }
            if let Some(board) = part.board {
                out.of_placement.insert(board, i);
            }
        }
        for pin in &project.pins {
            if let Some(part) = pin.component {
                out.pins.entry(part).or_default().insert(pin.number.clone());
            }
        }
        for (i, net) in project.nets.iter().enumerate() {
            out.schematic_nets.insert(net.name.clone(), i);
            out.names.push(net.name.clone());
            out.pin_nets.extend(net.pins.iter().map(|p| (*p, i)));
            out.wire_nets.extend(net.wires.iter().map(|w| (*w, i)));
            out.label_nets.extend(net.labels.iter().map(|l| (*l, i)));
        }
        if let Some(board) = &design.board {
            for (i, part) in board.components.iter().enumerate() {
                if !part.designator.is_empty() {
                    let placed = out.placements.entry(part.designator.clone()).or_default();
                    placed.push(i);
                }
            }
            for (i, pad) in board.pads.iter().enumerate() {
                if let Some(net) = pad.net {
                    out.pads.entry(net).or_default().push(i);
                }
            }
            for (i, net) in board.nets.iter().enumerate() {
                if !net.name.is_empty() {
                    out.board_nets.entry(net.name.clone()).or_insert(i);
                }
            }
        }
        let mut schematic_name: HashMap<&str, usize> = HashMap::new();
        for row in out.rows.iter() {
            // An isolated pin has a name in the pin table but is no net. It does not rename the net of its pad.
            let net = row.schematic_name.as_ref();
            if let Some(&net) = net.and_then(|n| out.schematic_nets.get(n)) {
                let ids = row.board_names.iter().filter_map(|b| out.board_nets.get(b));
                out.on_board.insert(net, ids.copied().collect());
                for name in &row.board_names {
                    schematic_name.entry(name).or_insert(net);
                }
            }
        }
        let nets = design.board.iter().flat_map(|b| &b.nets);
        out.shown = nets
            .map(|net| {
                let schematic = schematic_name.get(net.name.as_str());
                let name = schematic.and_then(|&i| out.names.get(i));
                (!net.name.is_empty()).then(|| name.unwrap_or(&net.name).clone())
            })
            .collect();
        let names = out.components.keys().chain(&out.names);
        let names = names.chain(out.board_nets.keys());
        out.longest = names.map(String::len).max().unwrap_or(0);
        out
    }

    /// The rows of [`Project::net_rows`], built once.
    pub fn net_rows(&self) -> &Arc<[NetRow]> {
        &self.rows
    }

    /// The part with a designator, as an index into [`Project::components`]: the one that the schematic is matched
    /// with when several share it.
    pub fn component(&self, designator: &str) -> Option<usize> {
        self.components.get(designator).copied()
    }

    /// The part that a symbol of a sheet instance belongs to. There is none for supply symbols and other symbols that
    /// are no parts.
    pub fn component_of_symbol(&self, instance: usize, symbol: usize) -> Option<usize> {
        self.of_symbol.get(&(instance, symbol)).copied()
    }

    /// The part of a component of the board. There is none for artwork that only the board has.
    pub fn component_of_placement(&self, placement: usize) -> Option<usize> {
        self.of_placement.get(&placement).copied()
    }

    /// All components of the board with a designator, in board order.
    pub fn placements(&self, designator: &str) -> &[usize] {
        self.placements.get(designator).map_or(&[], Vec::as_slice)
    }

    /// The sheet instances on which a part is drawn, in order. `project` is the analysis that the index is of.
    pub fn sheets_of(&self, project: &Project, designator: &str) -> Vec<usize> {
        let parts = project
            .components
            .iter()
            .filter(|c| c.designator == designator);
        let mut sheets: Vec<usize> = parts
            .flat_map(|c| c.symbols.iter().map(|s| s.instance))
            .collect();
        sheets.sort_unstable();
        sheets.dedup();
        sheets
    }

    /// The net of a drawn pin; `None` when it is on no net.
    pub fn net_of_pin(&self, pin: PinRef) -> Option<&str> {
        self.name(self.pin_nets.get(&pin))
    }

    /// The net of a wire of a sheet instance.
    pub fn net_of_wire(&self, instance: usize, wire: usize) -> Option<&str> {
        self.name(self.wire_nets.get(&(instance, wire)))
    }

    /// The net of a label of a sheet instance. Sheet entries have none here; ask for the pin or wire they are on.
    pub fn net_of_label(&self, instance: usize, label: LabelRef) -> Option<&str> {
        match label {
            LabelRef::Label { label } => self.name(self.label_nets.get(&(instance, label))),
            LabelRef::SheetPin { .. } => None,
        }
    }

    fn name(&self, net: Option<&usize>) -> Option<&str> {
        self.names.get(*net?).map(String::as_str)
    }

    /// The name of a board net: that of its schematic net, or its own. A board net that joins several schematic nets
    /// has the name of the first in the net list.
    pub fn shown_net(&self, net: NetId) -> Option<&str> {
        self.shown.get(net)?.as_deref()
    }

    /// The place of a net in [`Project::nets`], by its schematic name or by its name on the board.
    pub fn schematic_net(&self, name: &str) -> Option<usize> {
        self.schematic_nets.get(name).copied().or_else(|| {
            let shown = self.shown_net(*self.board_nets.get(name)?)?;
            self.schematic_nets.get(shown).copied()
        })
    }

    /// The board nets that belong to a net, in order. More than one means that the board splits it.
    pub fn board_nets(&self, name: &str) -> Vec<NetId> {
        let schematic = self.schematic_nets.get(name);
        let mut nets = schematic
            .and_then(|i| self.on_board.get(i))
            .cloned()
            .unwrap_or_default();
        nets.extend(self.board_nets.get(name));
        nets.sort_unstable();
        nets.dedup();
        nets
    }

    /// The pads on a board net, as indices into the board's pads.
    pub fn pads_of_net(&self, net: NetId) -> &[usize] {
        self.pads.get(&net).map_or(&[], Vec::as_slice)
    }

    /// The first part, pin or net that `text` names, with its place in the text. Search again after its end for the
    /// next one.
    ///
    /// Names are taken whole and as written, the longest first: `C1` is not found in `C10`, but both parts are in
    /// `L7/L8`. A pin follows its part as `U1.5`, `U1:5`, `U1 pin 5` or `U1 pad 5`. A designator that names no one
    /// part (`R?`) is not found.
    ///
    /// ```
    /// use ecad_model::Design;
    /// use ecad_model::board::{Board, Component, Pad};
    /// use ecad_project::{DesignIndex, Mention, Project};
    ///
    /// let u1 = Component { designator: "U1".into(), ..Component::default() };
    /// let pad = Pad { component: Some(0), number: "5".into(), ..Pad::default() };
    /// let board = Board { components: vec![u1], pads: vec![pad], ..Board::default() };
    /// let design = Design { board: Some(board), ..Design::default() };
    /// let index = DesignIndex::new(&design, &Project::analyze(&design, None));
    /// let text = "See U1 pin 5.";
    /// assert_eq!(index.next_mention(text), Some((4..12, Mention::Pin(0, "5".into()))));
    /// ```
    pub fn next_mention(&self, text: &str) -> Option<(Range<usize>, Mention)> {
        let mut in_word = false;
        for (start, c) in text.char_indices() {
            let begins = !in_word && (is_word(c) || "+-/#~".contains(c));
            in_word = is_word(c);
            if !begins {
                continue;
            }
            let Some(tail) = text.get(start..) else {
                continue;
            };
            // Where a name can end: after each character up to a space, and no name is longer than the longest.
            let ends: Vec<usize> = tail
                .char_indices()
                .take_while(|(_, c)| !c.is_whitespace())
                .map(|(i, c)| i + c.len_utf8())
                .take_while(|&n| n <= self.longest)
                .collect();
            for n in ends.into_iter().rev() {
                let (Some(name), Some(rest)) = (tail.get(..n), tail.get(n..)) else {
                    continue;
                };
                if rest.starts_with(is_word) {
                    continue;
                }
                if let Some(part) = self.component(name).filter(|_| annotated(name)) {
                    let pins = self.pins.get(&part);
                    let pin = pin_after(rest).filter(|(p, _)| pins.is_some_and(|x| x.contains(*p)));
                    return Some(match pin {
                        Some((pin, len)) => {
                            (start..start + n + len, Mention::Pin(part, pin.to_owned()))
                        }
                        None => (start..start + n, Mention::Part(part)),
                    });
                }
                let board = self.board_nets.get(name).and_then(|&i| self.shown_net(i));
                let schematic = self.schematic_nets.get_key_value(name);
                if let Some(net) = schematic.map(|(k, _)| k.as_str()).or(board) {
                    return Some((start..start + n, Mention::Net(net.to_owned())));
                }
            }
        }
        None
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The pin number that `rest` gives right after the name of a part, and the length up to its end.
fn pin_after(rest: &str) -> Option<(&str, usize)> {
    let lead = [":", ".", " pin ", " pad "].into_iter().find(|lead| {
        let start = rest.get(..lead.len());
        start.is_some_and(|s| s.eq_ignore_ascii_case(lead))
    })?;
    let number = rest.get(lead.len()..)?.split(|c| !is_word(c)).next()?;
    (!number.is_empty()).then_some((number, lead.len() + number.len()))
}
