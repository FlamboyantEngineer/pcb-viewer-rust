//! Lookups by name and by place, for programs that link a schematic, a board and lists.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use ecad_model::board::NetId;
use ecad_model::{Board, Design, Owner};

use crate::{LabelRef, NetRow, PinRef, Project, SymbolRef, annotated};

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
    /// Other rows by the index of the first, only for a designator shared by several parts.
    duplicates: HashMap<usize, Vec<usize>>,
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
    /// Of the names with a space in them, such as those below a sheet `Power Supply`, the longest for each text up to the
    /// first space.
    spaced: HashMap<String, usize>,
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

/// What a drawn object stands for in the whole design, see [`DesignIndex::board_hit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Hit<'a> {
    /// Designator of the part.
    pub part: Option<&'a str>,
    /// The net, by the name that [`DesignIndex`] answers with.
    pub net: Option<&'a str>,
}

impl DesignIndex {
    /// Builds the index. `project` is the analysis of `design`.
    pub fn new(design: &Design, project: &Project) -> Self {
        let mut out = Self {
            rows: project.net_rows().into(),
            ..Self::default()
        };
        for (i, part) in project.components.iter().enumerate() {
            let first = *out.components.entry(part.designator.clone()).or_insert(i);
            if first != i {
                out.duplicates.entry(first).or_default().push(i);
            }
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
        for name in names {
            out.longest = out.longest.max(name.len());
            if let Some((start, _)) = name.split_once(char::is_whitespace) {
                let longest = out.spaced.entry(start.to_owned()).or_default();
                *longest = name.len().max(*longest);
            }
        }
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

    fn symbols<'a>(
        &'a self,
        project: &'a Project,
        designator: &str,
    ) -> impl Iterator<Item = &'a SymbolRef> {
        let first = self.component(designator);
        let others = first.and_then(|i| self.duplicates.get(&i));
        first
            .into_iter()
            .chain(others.into_iter().flatten().copied())
            .filter_map(|i| project.components.get(i))
            .flat_map(|part| &part.symbols)
    }

    /// The sheet instances on which a part is drawn, in order. `project` is the analysis that the index is of.
    pub fn sheets_of(&self, project: &Project, designator: &str) -> Vec<usize> {
        let mut sheets: Vec<_> = self
            .symbols(project, designator)
            .map(|s| s.instance)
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

    /// The board nets that belong to a net, by its schematic name or by its name on the board, in order. More than one
    /// means that the board splits it.
    ///
    /// A board that is behind can have a net of this name that belongs to another schematic net. That one is not in the
    /// list.
    pub fn board_nets(&self, name: &str) -> Vec<NetId> {
        let same_name = self.board_nets.get(name).copied();
        let Some(net) = self.schematic_net(name) else {
            return same_name.into_iter().collect();
        };
        let mut nets = self.on_board.get(&net).cloned().unwrap_or_default();
        let own = self.names.get(net).map(String::as_str);
        nets.extend(same_name.filter(|id| self.shown_net(*id) == own));
        nets.sort_unstable();
        nets.dedup();
        nets
    }

    /// The pads on a board net, as indices into the board's pads.
    pub fn pads_of_net(&self, net: NetId) -> &[usize] {
        self.pads.get(&net).map_or(&[], Vec::as_slice)
    }

    /// The part and the net of an object of the board. A footprint hole identifies its part,
    /// a track, via or zone its net, and a pad can give both. `board` is that of the design.
    pub fn board_hit<'a>(&'a self, board: &'a Board, owner: Owner) -> Hit<'a> {
        let part = match owner {
            // The copper of a footprint is a net to whoever points at it.
            Owner::Track(_) | Owner::Via(_) | Owner::Zone(_) => None,
            _ => owner.component(board),
        };
        let part = part.and_then(|i| board.components.get(i));
        Hit {
            part: part.map(|c| &*c.designator).filter(|d| !d.is_empty()),
            net: owner.net(board).and_then(|net| self.shown_net(net)),
        }
    }

    /// What a click on the board selects, from the objects under it with the most specific first: a part, or without one
    /// the net of a track, via or zone. Never both, since a part can lie over copper that has nothing to do with it. A
    /// pad of no part is neither; it can only be selected itself.
    pub fn board_pick<'a>(&'a self, board: &'a Board, owners: &[Owner]) -> Hit<'a> {
        let part = owners.iter().find_map(|&o| self.board_hit(board, o).part);
        if part.is_some() {
            return Hit { part, net: None };
        }
        let copper = owners.iter().filter(|o| !matches!(o, Owner::Pad(_)));
        let net = copper
            .into_iter()
            .find_map(|&o| self.board_hit(board, o).net);
        Hit { part: None, net }
    }

    /// The part and the net of an object of a sheet instance: the part of a symbol, field or pin, and the net of a pin,
    /// wire or label. `project` is the analysis that the index is of.
    pub fn sheet_hit<'a>(&'a self, project: &'a Project, instance: usize, owner: Owner) -> Hit<'a> {
        let part = |symbol| {
            let part = self.component_of_symbol(instance, symbol)?;
            Some(project.components.get(part)?.designator.as_str()).filter(|d| !d.is_empty())
        };
        let (symbol, net) = match owner {
            Owner::Symbol(symbol) | Owner::Field { symbol, .. } => (Some(symbol), None),
            Owner::Pin { symbol, pin } => {
                let pin = PinRef {
                    instance,
                    symbol,
                    pin,
                };
                (Some(symbol), self.net_of_pin(pin))
            }
            Owner::Wire(wire) => (None, self.net_of_wire(instance, wire)),
            Owner::Label(label) => (None, self.net_of_label(instance, LabelRef::Label { label })),
            _ => (None, None),
        };
        Hit {
            part: symbol.and_then(part),
            net,
        }
    }

    /// The components of the board to highlight for parts, by designator: every place of each.
    pub fn board_owners(&self, parts: &BTreeSet<String>) -> BTreeSet<Owner> {
        let places = parts.iter().flat_map(|part| self.placements(part));
        places.map(|&i| Owner::Component(i)).collect()
    }

    /// The objects of a sheet instance to highlight for parts and nets: the symbols of the parts, and the pins, wires and
    /// labels of the nets. `project` is the analysis that the index is of.
    pub fn sheet_owners(
        &self,
        project: &Project,
        instance: usize,
        parts: &BTreeSet<String>,
        nets: &BTreeSet<String>,
    ) -> BTreeSet<Owner> {
        let symbols = parts
            .iter()
            .flat_map(|part| self.symbols(project, part))
            .filter(|s| s.instance == instance);
        let mut out: BTreeSet<Owner> = symbols.map(|s| Owner::Symbol(s.symbol)).collect();
        let nets = nets.iter().filter_map(|name| self.schematic_net(name));
        for net in nets.filter_map(|i| project.nets.get(i)) {
            let here = |(at, item): &(usize, usize)| (*at == instance).then_some(*item);
            let pins = net.pins.iter().filter(|p| p.instance == instance);
            out.extend(pins.map(|p| Owner::Pin {
                symbol: p.symbol,
                pin: p.pin,
            }));
            out.extend(net.wires.iter().filter_map(here).map(Owner::Wire));
            out.extend(net.labels.iter().filter_map(here).map(Owner::Label));
        }
        out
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
            // Where a name can end: after each character up to a space, or further when a name with a space begins like
            // this. No name is longer than the longest.
            let word = tail.split(char::is_whitespace).next().unwrap_or(tail);
            let spaced = self.spaced.get(word).copied().unwrap_or(0);
            let most = word.len().min(self.longest).max(spaced);
            let ends: Vec<usize> = tail
                .char_indices()
                .map(|(i, c)| i + c.len_utf8())
                .take_while(|&n| n <= most)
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
