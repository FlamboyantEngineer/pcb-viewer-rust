//! Which objects of a design speak for which part, pin and net, before any value is read.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};

use ecad_model::board::NetId;
use ecad_model::electrical::{Fault, FaultKind, Level, Origin, Property, Role, Source, is_key};
use ecad_model::nets::is_ground;
use ecad_model::schematic::{
    LabelKind, NetLabel, Pin, PinElectrical, SchSymbol, Schematic, SheetInstance,
};
use ecad_model::sets::Sets;
use ecad_model::{Design, VariantPart};

use super::Basis;
use crate::connectivity::{self, Notes};
use crate::{DesignIndex, LabelRef, PinRef, Project, SymbolRef, natural_cmp};

/// The roles that the type of a pin can give, as properties.
pub(super) struct PinTypes(Vec<(Role, BTreeMap<String, String>)>);

impl PinTypes {
    pub(super) fn new() -> Self {
        use ecad_model::electrical::Value;
        let roles = [
            Role::Driver,
            Role::Receiver,
            Role::Bidirectional,
            Role::Power,
            Role::Ground,
        ];
        let stated = |role| BTreeMap::from([(Property::Role.key(), Value::Role(role).text())]);
        Self(roles.into_iter().map(|r| (r, stated(r))).collect())
    }

    /// What the type of a pin says about its role. All pins on a supply net are supply pins. A type that says nothing,
    /// such as passive, gives none.
    pub(super) fn source(
        &self,
        kind: PinElectrical,
        supply: bool,
        ground: bool,
    ) -> Option<Source<'_>> {
        let role = match kind {
            _ if ground => Role::Ground,
            _ if supply => Role::Power,
            PinElectrical::PowerIn | PinElectrical::PowerOut => Role::Power,
            PinElectrical::Input => Role::Receiver,
            PinElectrical::Output | PinElectrical::OpenCollector | PinElectrical::OpenEmitter => {
                Role::Driver
            }
            PinElectrical::Bidirectional | PinElectrical::TriState => Role::Bidirectional,
            PinElectrical::Passive
            | PinElectrical::Unspecified
            | PinElectrical::NoConnect
            | PinElectrical::Free => return None,
        };
        let (_, properties) = self.0.iter().find(|(r, _)| *r == role)?;
        let origin = Origin {
            level: Level::PinType,
            object: "type of the pin".to_owned(),
            sheet: String::new(),
            uid: None,
            pin: None,
        };
        Some(Source { origin, properties })
    }
}

/// A part with the objects that speak for it.
pub(super) struct Part<'a> {
    pub(super) designator: &'a str,
    pub(super) fitted: bool,
    pub(super) symbols: &'a [SymbolRef],
    pub(super) sources: Vec<Source<'a>>,
    /// The variant fits a part whose library values are not known.
    pub(super) fault: Option<Fault>,
}

/// One end of a net with the objects that speak for it.
pub(super) struct End<'a> {
    pub(super) name: String,
    pub(super) component: usize,
    pub(super) numbers: Vec<String>,
    pub(super) symbol_pins: Vec<PinRef>,
    pub(super) pads: Vec<usize>,
    pub(super) net: Option<usize>,
    pub(super) sources: Vec<Source<'a>>,
}

impl End<'_> {
    /// Its first number.
    fn number(&self) -> &str {
        self.numbers.first().map_or("", String::as_str)
    }
}

/// A net with the objects that speak for it as a whole.
pub(super) struct Net<'a> {
    pub(super) name: &'a str,
    pub(super) board_nets: Vec<NetId>,
    pub(super) pins: Vec<usize>,
    pub(super) sources: Vec<Source<'a>>,
}

pub(super) struct BoardNet<'a> {
    pub(super) name: &'a str,
    pub(super) net: Option<usize>,
}

/// All that the values of a design follow from.
#[derive(Default)]
pub(super) struct Gathered<'a> {
    pub(super) basis: Basis,
    pub(super) variant: Option<&'a str>,
    pub(super) parts: Vec<Part<'a>>,
    pub(super) pins: Vec<End<'a>>,
    pub(super) nets: Vec<Net<'a>>,
    pub(super) board_nets: Vec<BoardNet<'a>>,
    pub(super) library: Vec<&'a SchSymbol>,
    pub(super) faults: Vec<Fault>,
}

/// Whether some properties belong to the contract.
pub(super) fn is_stated(properties: &BTreeMap<String, String>) -> bool {
    properties.keys().any(|key| is_key(key))
}

fn add<'a>(
    level: Level,
    object: impl FnOnce() -> String,
    [sheet, uid, pin]: [Option<&str>; 3],
    properties: &'a BTreeMap<String, String>,
    to: &mut Vec<Source<'a>>,
) {
    if is_stated(properties) {
        let origin = Origin {
            level,
            object: object(),
            sheet: sheet.unwrap_or_default().to_owned(),
            uid: uid.map(str::to_owned),
            pin: pin.map(str::to_owned),
        };
        to.push(Source { origin, properties });
    }
}

/// What a symbol in the sheet instance at `path` states, and with `library` what its library symbol does.
pub(super) fn of_symbol<'a>(
    symbol: &'a SchSymbol,
    path: &str,
    library: bool,
    to: &mut Vec<Source<'a>>,
) {
    let Some(custom) = &symbol.custom else {
        return;
    };
    let name = || symbol.designator_in(path).to_owned();
    let place = [Some(path), symbol.uid.as_deref(), None];
    add(Level::Symbol, name, place, &custom.own, to);
    if library {
        let name = || format!("library symbol {}", symbol.lib_id);
        add(Level::LibrarySymbol, name, [None; 3], &custom.library, to);
    }
}

/// What a pin of a symbol in the sheet instance at `path` states, and with `library` what that of its library symbol
/// does.
pub(super) fn of_pin<'a>(
    symbol: &SchSymbol,
    pin: &'a Pin,
    path: &str,
    library: bool,
    to: &mut Vec<Source<'a>>,
) {
    let Some(custom) = &pin.custom else {
        return;
    };
    let number = Some(pin.number.as_str());
    let name = || pin_name(symbol.designator_in(path), &pin.number);
    let place = [Some(path), symbol.uid.as_deref(), number];
    add(Level::Pin, name, place, &custom.own, to);
    if library {
        let name = || format!("library symbol {} pin {}", symbol.lib_id, pin.number);
        let place = [None, None, number];
        add(Level::LibraryPin, name, place, &custom.library, to);
    }
}

fn pin_name(designator: &str, number: &str) -> String {
    format!("{designator} pin {number}")
}

/// What a power symbol states. It names a net as a label does, so its own properties are those of the net and those of
/// its library symbol are defaults for each net with this symbol.
fn of_power_symbol<'a>(symbol: &'a SchSymbol, path: &str, to: &mut Vec<Source<'a>>) {
    let Some(custom) = &symbol.custom else {
        return;
    };
    let name = || format!("power symbol {}", symbol.value);
    let place = [Some(path), symbol.uid.as_deref(), None];
    add(Level::Net, name, place, &custom.own, to);
    let name = || format!("library symbol {}", symbol.lib_id);
    add(Level::ClassDefault, name, [None; 3], &custom.library, to);
}

/// Whether a directive puts its net in a class: KiCad writes `Netclass`, Altium `Net Class Name` or `ClassName`.
fn class_of(label: &NetLabel) -> Option<&str> {
    let found = label.parameters.iter().find(|(name, value)| {
        let name: String = name.split_whitespace().collect();
        let names = ["netclass", "netclassname", "classname"];
        names.iter().any(|n| name.eq_ignore_ascii_case(n)) && !value.trim().is_empty()
    });
    found.map(|(_, class)| class.trim())
}

fn label_name(label: &NetLabel) -> String {
    let text = &label.text.text;
    match label.kind {
        LabelKind::Global => format!("global label {text}"),
        LabelKind::Local => format!("label {text}"),
        LabelKind::Hierarchical => format!("hierarchical label {text}"),
        LabelKind::Power => format!("power label {text}"),
        LabelKind::SheetPin => format!("sheet pin {text}"),
        LabelKind::Directive => match class_of(label) {
            Some(class) => format!("directive of class {class}"),
            None => "directive".to_owned(),
        },
    }
}

/// What a label states for its net. A directive that assigns a class states defaults, and so does whatever is on a bus,
/// for each net of it.
fn of_label<'a>(label: &'a NetLabel, path: &str, on_bus: bool, to: &mut Vec<Source<'a>>) {
    let class = label.kind == LabelKind::Directive && class_of(label).is_some();
    let level = if class || on_bus {
        Level::ClassDefault
    } else {
        Level::Net
    };
    let place = [Some(path), label.uid.as_deref(), None];
    add(level, || label_name(label), place, &label.custom, to);
}

/// A schematic with its instances, of which nothing is copied unless the reader left the list out.
struct Sheets<'a> {
    design: &'a Design,
    schematic: &'a Schematic,
    instances: Cow<'a, [SheetInstance]>,
}

impl<'a> Sheets<'a> {
    fn new(design: &'a Design) -> Option<Self> {
        let schematic = design.schematic.as_ref().filter(|s| !s.sheets.is_empty())?;
        let instances = match connectivity::placed(design)?.0 {
            Cow::Borrowed(placed) => Cow::Borrowed(placed.instances.as_slice()),
            Cow::Owned(placed) => Cow::Owned(placed.instances),
        };
        Some(Self {
            design,
            schematic,
            instances,
        })
    }

    fn symbol(&self, instance: usize, symbol: usize) -> Option<(&'a SchSymbol, &str)> {
        let instance = self.instances.get(instance)?;
        let sheet = self.schematic.sheets.get(instance.sheet)?;
        Some((sheet.symbols.get(symbol)?, &instance.path))
    }

    fn pin(&self, pin: PinRef) -> Option<(&'a SchSymbol, &'a Pin, &str)> {
        let (symbol, path) = self.symbol(pin.instance, pin.symbol)?;
        Some((symbol, symbol.pins_in(path).get(pin.pin)?, path))
    }

    fn label(&self, instance: usize, label: usize) -> Option<(&'a NetLabel, &str)> {
        let instance = self.instances.get(instance)?;
        let sheet = self.schematic.sheets.get(instance.sheet)?;
        Some((sheet.labels.get(label)?, &instance.path))
    }
}

/// The part that the variant fits in place of the drawn one.
fn other_part<'a>(part: Option<&'a VariantPart>, drawn: Option<&str>) -> Option<&'a str> {
    let other = part?.alternate.as_ref()?.lib_id.as_str();
    (!other.is_empty() && Some(other) != drawn).then_some(other)
}

impl<'a> Gathered<'a> {
    pub(super) fn new(design: &'a Design, project: &'a Project, types: &'a PinTypes) -> Self {
        let mut out = Self {
            variant: project.variant.as_deref(),
            ..Self::default()
        };
        out.board_nets = design
            .board
            .iter()
            .flat_map(|b| &b.nets)
            .map(|n| BoardNet {
                name: &n.name,
                net: None,
            })
            .collect();
        let sheets = Sheets::new(design);
        out.add_parts(design, project, sheets.as_ref());
        let Some(sheets) = sheets else {
            if !design.symbols.is_empty() {
                out.basis = Basis::Library;
                out.library = design.symbols.iter().collect();
            }
            return out;
        };
        out.basis = Basis::Schematic;
        out.add_nets(&sheets, project);
        out.add_pins(&sheets, project, types);
        out.join_board(design, project);
        out
    }

    fn add_parts(&mut self, design: &'a Design, project: &'a Project, sheets: Option<&Sheets<'a>>) {
        let variant = self.variant.and_then(|v| design.variant(v));
        for row in &project.components {
            let mut sources = Vec::new();
            let units = row.symbols.iter();
            let units = units.filter_map(|s| sheets?.symbol(s.instance, s.symbol));
            let units: Vec<_> = units.collect();
            let drawn = units.first().map(|(symbol, _)| symbol.lib_id.as_str());
            let change = variant.and_then(|v| v.part(&row.designator));
            let other = other_part(change, drawn);
            for (symbol, path) in units {
                of_symbol(symbol, path, other.is_none(), &mut sources);
            }
            let fault = other.map(|other| {
                let origin = Origin {
                    level: Level::LibrarySymbol,
                    object: format!("{} as {other}", row.designator),
                    sheet: String::new(),
                    uid: None,
                    pin: None,
                };
                let why = "the variant fits another part, so what the library says of the drawn one is left out";
                Fault::new(FaultKind::OtherPart, "", why, vec![origin])
            });
            self.parts.push(Part {
                designator: &row.designator,
                fitted: !row.dnp && !row.exclude_from_board,
                symbols: &row.symbols,
                sources,
                fault,
            });
        }
    }

    /// The nets with what their labels, directives, sheet pins and power symbols state.
    fn add_nets(&mut self, sheets: &Sheets<'a>, project: &'a Project) {
        let mut joined = HashSet::new();
        let mut net_of_pin = HashMap::new();
        for (i, net) in project.nets.iter().enumerate() {
            let mut sources = Vec::new();
            for &(instance, label) in &net.labels {
                if let Some((label, path)) = sheets.label(instance, label) {
                    of_label(label, path, false, &mut sources);
                }
                joined.insert((instance, label));
            }
            let mut powers = HashSet::new();
            for pin in &net.pins {
                net_of_pin.insert(*pin, i);
                if connectivity::is_virtual(sheets.schematic, &sheets.instances, pin)
                    && powers.insert((pin.instance, pin.symbol))
                    && let Some((symbol, path)) = sheets.symbol(pin.instance, pin.symbol)
                {
                    of_power_symbol(symbol, path, &mut sources);
                }
            }
            self.nets.push(Net {
                name: &net.name,
                board_nets: Vec::new(),
                pins: Vec::new(),
                sources,
            });
        }
        let stated = |l: &NetLabel| is_stated(&l.custom);
        let mut loose = Vec::new();
        for (ii, instance) in sheets.instances.iter().enumerate() {
            let Some(sheet) = sheets.schematic.sheets.get(instance.sheet) else {
                continue;
            };
            let live = |l: &NetLabel| stated(l) && !sheet.masked(l.text.position);
            for (li, label) in sheet.labels.iter().enumerate() {
                if live(label) && !joined.contains(&(ii, li)) {
                    let at = LabelRef::Label { label: li };
                    loose.push(((ii, at), label, instance.path.as_str()));
                }
            }
            for (si, symbol) in sheet.sheet_symbols.iter().enumerate() {
                for (pi, pin) in symbol.pins.iter().enumerate().filter(|(_, p)| live(p)) {
                    let at = LabelRef::SheetPin { sheet: si, pin: pi };
                    loose.push(((ii, at), pin, instance.path.as_str()));
                }
            }
        }
        // Buses and the nets of sheet pins are looked for only when something is stated for one.
        let mut notes = Notes::default();
        if !loose.is_empty() {
            let placed = connectivity::placed(sheets.design).map(|(schematic, _)| schematic);
            if let Some(schematic) = placed {
                connectivity::nets_of(sheets.design, &schematic, &mut notes);
            }
        }
        for (at, label, path) in loose {
            let members = notes.on_buses.get(&at).into_iter().flatten();
            let nets: Vec<_> = members.filter_map(|p| net_of_pin.get(p)).collect();
            for &&net in &nets {
                self.state(net, label, path, true);
            }
            let entry = notes.entries.get(&at).and_then(|p| net_of_pin.get(p));
            match entry {
                Some(&net) if nets.is_empty() => self.state(net, label, path, false),
                None if nets.is_empty() => self.report_loose(label, path),
                _ => {}
            }
        }
    }

    fn state(&mut self, net: usize, label: &'a NetLabel, path: &str, on_bus: bool) {
        if let Some(net) = self.nets.get_mut(net) {
            of_label(label, path, on_bus, &mut net.sources);
        }
    }

    fn report_loose(&mut self, label: &'a NetLabel, path: &str) {
        let mut sources = Vec::new();
        of_label(label, path, false, &mut sources);
        for source in sources {
            let mut keys = source.properties.keys();
            let key = keys.find(|k| is_key(k)).cloned().unwrap_or_default();
            let why = "it is on no net with a pin, so its properties hold for nothing";
            let fault = Fault::new(FaultKind::Unattached, key, why, vec![source.origin]);
            self.faults.push(fault);
        }
    }

    fn add_pins(&mut self, sheets: &Sheets<'a>, project: &'a Project, types: &'a PinTypes) {
        let mut net_of = HashMap::new();
        for (i, net) in project.nets.iter().enumerate() {
            net_of.extend(net.pins.iter().map(|p| (*p, i)));
        }
        let mut drawn = Vec::new();
        for (component, row) in project.components.iter().enumerate() {
            for s in &row.symbols {
                let Some((symbol, path)) = sheets.symbol(s.instance, s.symbol) else {
                    continue;
                };
                for pin in 0..symbol.pins_in(path).len() {
                    let pin = PinRef {
                        instance: s.instance,
                        symbol: s.symbol,
                        pin,
                    };
                    drawn.push((component, net_of.get(&pin).copied(), pin));
                }
            }
        }
        // One number of a part on one net is one pin however often it is drawn, and so are pins of one name on top of
        // each other.
        let mut ends = Sets::new(drawn.len());
        let mut by_number = HashMap::new();
        let mut by_place = HashMap::new();
        for (i, &(component, net, at)) in drawn.iter().enumerate() {
            let Some((_, pin, _)) = sheets.pin(at) else {
                continue;
            };
            for number in pin.pad_numbers().iter().filter(|n| !n.is_empty()) {
                join(&mut ends, by_number.entry((component, net, number)), i);
            }
            let place = (at.instance, at.symbol, net, pin.position, &pin.name);
            join(&mut ends, by_place.entry(place), i);
        }
        let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for i in 0..drawn.len() {
            groups.entry(ends.find(i)).or_default().push(i);
        }
        let supplies: Vec<_> = (project.nets.iter())
            .map(|net| {
                let mut labels = net.labels.iter();
                let power =
                    |(l, _): (&NetLabel, &str)| l.kind == LabelKind::Power || l.shape.is_power();
                let named = labels.any(|&(i, l)| sheets.label(i, l).is_some_and(power));
                (named, is_ground(&net.name))
            })
            .collect();
        for group in groups.into_values() {
            let pins = group.iter().filter_map(|&i| drawn.get(i));
            let Some(&(component, net, _)) = pins.clone().next() else {
                continue;
            };
            let part = self.parts.get(component);
            let library = part.is_some_and(|p| p.fault.is_none());
            let designator = part.map_or("", |p| p.designator);
            let mut end = End {
                name: String::new(),
                component,
                numbers: Vec::new(),
                symbol_pins: pins.map(|(_, _, pin)| *pin).collect(),
                pads: Vec::new(),
                net,
                sources: Vec::new(),
            };
            let mut seen = HashSet::new();
            let mut electrical = Vec::new();
            for &at in &end.symbol_pins {
                let Some((symbol, pin, path)) = sheets.pin(at) else {
                    continue;
                };
                if seen.insert((at.instance, at.symbol)) {
                    of_symbol(symbol, path, library, &mut end.sources);
                }
                of_pin(symbol, pin, path, library, &mut end.sources);
                electrical.push(pin.electrical);
                end.numbers.push(pin.number.clone());
            }
            end.numbers.sort_by(|a, b| natural_cmp(a, b));
            end.numbers.dedup();
            end.name = pin_name(designator, end.number());
            let supply = net.and_then(|i| supplies.get(i)).copied();
            let (supply, ground) = supply.unwrap_or_default();
            // Hidden pins of a stack are often passive. The others tell what it is.
            let typed = electrical
                .iter()
                .find_map(|&kind| types.source(kind, supply, ground));
            self.pins.push(end);
            if let Some(end) = self.pins.last_mut() {
                end.sources.extend(typed);
            }
        }
        self.pins.sort_by(|a, b| {
            let number = natural_cmp(a.number(), b.number());
            let part = a.component.cmp(&b.component);
            part.then(number)
                .then_with(|| a.symbol_pins.cmp(&b.symbol_pins))
        });
        for (i, end) in self.pins.iter().enumerate() {
            if let Some(net) = end.net.and_then(|n| self.nets.get_mut(n)) {
                net.pins.push(i);
            }
        }
        self.share_nets();
    }

    /// What holds for a net holds for its pins, in its rank. Of several objects that state the same a pin names one, since
    /// a supply can have thousands of both. The type of a pin counts where something is stated for it
    /// or its net; anywhere else it would be a value in a design that has none.
    fn share_nets(&mut self) {
        let stated = |end: &End<'_>| end.sources.iter().any(|s| s.origin.level != Level::PinType);
        let known: Vec<bool> = (self.nets.iter())
            .map(|net| {
                let mut ends = net.pins.iter().filter_map(|&i| self.pins.get(i));
                !net.sources.is_empty() || ends.any(stated)
            })
            .collect();
        let shared: Vec<_> = self.nets.iter().map(|n| distinct(&n.sources)).collect();
        for end in &mut self.pins {
            let on_known = end.net.and_then(|n| known.get(n)).copied();
            if !on_known.unwrap_or_else(|| stated(end)) {
                end.sources.clear();
            }
            let of_net = end.net.and_then(|n| shared.get(n));
            let of_net = of_net.into_iter().flatten();
            end.sources.extend(of_net.map(|s| (*s).clone()));
        }
    }

    /// The pads behind the pins, and the net of the schematic behind each net of the board.
    fn join_board(&mut self, design: &Design, project: &Project) {
        if design.board.is_none() {
            return;
        }
        let mut end_of = HashMap::new();
        for (i, end) in self.pins.iter().enumerate() {
            end_of.extend(end.symbol_pins.iter().map(|p| (*p, i)));
        }
        for row in &project.pins {
            let end = row.symbol_pins.first().and_then(|p| end_of.get(p));
            if let Some(end) = end.and_then(|&i| self.pins.get_mut(i)) {
                end.pads.extend(&row.pads);
                end.pads.sort_unstable();
                end.pads.dedup();
            }
        }
        let index = DesignIndex::new(design, project);
        let mut found: BTreeMap<NetId, Vec<usize>> = BTreeMap::new();
        for (i, net) in self.nets.iter().enumerate() {
            for id in index.board_nets(net.name) {
                found.entry(id).or_default().push(i);
            }
        }
        for (id, nets) in found {
            let Some(board) = self.board_nets.get_mut(id) else {
                continue;
            };
            let name = |i: &usize| self.nets.get(*i).map_or("", |n| n.name);
            // One pad on the wrong net does not take the values from a net that keeps its name.
            let same = nets.iter().copied().find(|i| name(i) == board.name);
            board.net = same.or(match nets[..] {
                [net] => Some(net),
                _ => None,
            });
            if board.net.is_none() {
                let why = "the net of the board belongs to several nets of the schematic";
                let mut fault = Fault::new(FaultKind::AmbiguousNet, "", why, Vec::new());
                fault.objects.push(format!("board net {}", board.name));
                fault
                    .objects
                    .extend(nets.iter().map(|i| format!("net {}", name(i))));
                self.faults.push(fault);
            }
            if let Some(net) = board.net.and_then(|i| self.nets.get_mut(i)) {
                net.board_nets.push(id);
            }
        }
    }
}

/// The first object, by name, of each rank and text.
fn distinct<'s, 'a>(sources: &'s [Source<'a>]) -> Vec<&'s Source<'a>> {
    let mut first: BTreeMap<_, &Source<'_>> = BTreeMap::new();
    for source in sources {
        let texts = source.properties.iter().filter(|(k, _)| is_key(k));
        let known = first.entry((source.origin.level, texts.collect::<Vec<_>>()));
        let known = known.or_insert(source);
        if source.origin < known.origin {
            *known = source;
        }
    }
    first.into_values().collect()
}

/// Puts `i` in the set of the first one with its key.
fn join<K>(sets: &mut Sets, entry: Entry<'_, K, usize>, i: usize) {
    match entry {
        Entry::Occupied(first) => {
            sets.join(*first.get(), i);
        }
        Entry::Vacant(place) => {
            place.insert(i);
        }
    }
}
