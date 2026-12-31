//! Schematic connectivity: which pins share a net, across sheets and repeated sheet instances.

use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use ecad_model::sets::Sets;
use ecad_model::{Design, Diagnostic, Point};

mod bus;
mod harness;
mod segments;
use ecad_model::schematic::{
    GeneratedNames, LabelKind, LabelShape, LocalPath, NetLabel, NetRules, Pin, PinElectrical,
    SchSymbol, Schematic, Sheet, SheetInstance, UniqueNames, Wire, unit_letters,
};
use segments::{Lines, wholly_masked};

#[cfg(feature = "serde")]
use serde::Serialize;

/// A pin of a placed symbol in one sheet instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct PinRef {
    /// Index into [`Schematic::instances`].
    pub instance: usize,
    /// Index into the instance sheet's symbols.
    pub symbol: usize,
    /// Index into the symbol's pins in that instance,
    /// [`ecad_model::schematic::SchSymbol::pins_in`] (the instance may show another unit).
    pub pin: usize,
}

/// A schematic net.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
pub struct SchNet {
    /// Net name: a global or power name as written, a local name prefixed by its sheet
    /// instance path, or a generated `Net-(R1-Pad2)` name.
    pub name: String,
    /// Whether a label, port or power symbol named the net.
    pub named: bool,
    /// Pins on the net.
    pub pins: Vec<PinRef>,
    /// Wires on the net, as (instance, index into the sheet's wires).
    pub wires: Vec<(usize, usize)>,
    /// Net labels on the net, as (instance, index into the sheet's labels).
    pub labels: Vec<(usize, usize)>,
}

/// The nets of a design's schematic, the same as [`Project::nets`](crate::Project::nets): over every sheet instance,
/// by the rules of the schematic ([`NetRules`]). Builds the instance list first when it is empty.
///
/// Label scope follows [`LabelKind`]: `Global` and `Power` names join across the design,
/// `Local` names within one sheet instance (also on a power symbol that is local), and
/// `Hierarchical` labels meet the sheet pin of the same name on the sheet symbol that places
/// the instance. A net takes the name of its strongest driver (global label, power, hidden
/// power pin, local power symbol, local label, hierarchical label), then the one on the
/// shallowest sheet (or as [`Schematic::higher_level_names_win`] says), then the
/// alphabetically first; a port names its net as [`Schematic::ports_name_nets`] says; unnamed
/// nets get a generated `Net-(R1-Pad2)` name, prefixed by the instance path when that name
/// would repeat. All names are different: of equal ones the later are numbered ` #2`, ` #3`, …
/// in pin order. Objects wholly inside an Altium compile mask ([`Sheet::masked`]:
/// symbols with their origin and every pin masked, wires with every vertex masked, labels,
/// junctions and sheet pins by their anchor) are left out. On one sheet a local or hierarchical label
/// also meets a global or power name written the same. Buses join their members as KiCad
/// matches them (vectors by position, groups by member name), across bus wires and sheet
/// pins, and a net carrying a bus member is named after the matching member of the bus
/// chain's strongest driver.
pub fn schematic_nets(design: &Design) -> Vec<SchNet> {
    let Some((schematic, _)) = placed(design) else {
        return Vec::new();
    };
    nets_of(design, &schematic, &mut Notes::default())
}

/// The schematic with its instance list, borrowed when the reader built it, and what was wrong with the list.
pub(crate) fn placed(design: &Design) -> Option<(Cow<'_, Schematic>, Vec<Diagnostic>)> {
    let schematic = design.schematic.as_ref()?;
    if !schematic.instances.is_empty() && schematic.has_valid_instances() {
        return Some((Cow::Borrowed(schematic), Vec::new()));
    }
    let mut schematic = schematic.clone();
    // Past the limit each sheet stands once, which still gives its nets.
    let notes = schematic.ensure_instances(design.source.format);
    Some((Cow::Owned(schematic), notes))
}

/// [`schematic_nets`] of a schematic from [`placed`].
pub(super) fn nets_of(design: &Design, schematic: &Schematic, notes: &mut Notes) -> Vec<SchNet> {
    let rules = schematic.net_rules(design.source.format);
    let mut nets = nets_by(schematic, rules, notes);
    if rules.board_spelling
        && let Some(board) = &design.board
    {
        spell_like_board(&mut nets, board);
    }
    nets
}

/// Takes the spelling of the board, such as the upper case that Altium can write there. Only names that are unique
/// without regard to case on both sides count: neither different names nor nets that differ by case may be mixed up.
fn spell_like_board(nets: &mut [SchNet], board: &ecad_model::board::Board) {
    let mut spellings = HashMap::new();
    for n in &board.nets {
        spellings
            .entry(n.name.to_ascii_uppercase())
            .and_modify(|v| *v = None)
            .or_insert(Some(&n.name));
    }
    let mut seen = HashSet::new();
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

/// What net building tells project analysis besides the nets.
#[derive(Default)]
pub(super) struct Notes {
    /// KiCad pins with nothing else at their place, with or without a "no connect" mark.
    pub(super) isolated: HashSet<PinRef>,
    /// Whether a bus name was not expanded in full.
    pub(super) bus_cut: bool,
    /// Whether sheet paths in net names were shortened.
    pub(super) path_cut: bool,
    /// For each label, directive or sheet pin with properties of its own on a bus, by its instance: a pin on each net of
    /// the bus.
    pub(super) on_buses: BTreeMap<(usize, LabelRef), Rc<[PinRef]>>,
    /// For each sheet pin with properties of its own, by its instance: a pin on its net.
    pub(super) entries: BTreeMap<(usize, LabelRef), PinRef>,
}

/// Longest sheet path in a net name, in bytes. A longer one is replaced by the number of the
/// sheet instance.
const MAX_DISPLAY_PATH: usize = 4096;
/// Most bytes of sheet paths, in memory for the sheets and again in the net names: as much as
/// the paths of the sheet hierarchy itself.
const MAX_DISPLAY_BYTES: usize = 64 * 1024 * 1024;

/// The path that stands for one that is too long: short, and different for each instance.
fn short_path(instance: usize) -> String {
    format!("/#{instance}/")
}

/// The path in front of the local names of each instance, as the source tools print it from
/// the sheet names: `/child/grandchild/`. An instance whose path repeats gets a number, so
/// that equal names on unrelated sheets stay different. Also returns whether a path was too
/// long to keep.
fn display_paths(instances: &[SheetInstance]) -> (Vec<String>, bool) {
    let mut out: Vec<String> = Vec::with_capacity(instances.len());
    let mut used = UniqueNames::default();
    let (mut bytes, mut cut) = (0_usize, false);
    for (ii, inst) in instances.iter().enumerate() {
        let parent = match inst.parent {
            Some(p) => out[p].as_str(),
            None => "/",
        };
        let top = inst.parent.is_none() && inst.path == "/";
        // `?` as in the instance paths.
        let name = if inst.name.is_empty() {
            "?"
        } else {
            &inst.name
        };
        let len = parent.len() + name.len() + 1;
        let path = if !top && (len > MAX_DISPLAY_PATH || bytes + len > MAX_DISPLAY_BYTES) {
            cut = true;
            short_path(ii)
        } else if top {
            used.claim("/".to_owned());
            "/".to_owned()
        } else {
            let mut path = used.name(format!("{parent}{name}"));
            path.push('/');
            path
        };
        bytes += path.len();
        out.push(path);
    }
    (out, cut)
}

/// Compares two names given in two parts, as if the parts were joined.
fn cmp_joined(a: (&str, &str), b: (&str, &str)) -> std::cmp::Ordering {
    a.0.bytes()
        .chain(a.1.bytes())
        .cmp(b.0.bytes().chain(b.1.bytes()))
}

/// A name for the net of a node.
struct NetName {
    node: usize,
    /// Lower wins.
    priority: u8,
    /// Rank of the sheet's depth; lower wins.
    level: usize,
    /// The instance whose sheet path goes in front, for a local name.
    path: Option<usize>,
    name: String,
}

// A sheet entry that Altium saved can differ in capitalization from its child
// port. Resolve only unique spelling pairs within this one sheet boundary.
// An exact name still works when there are several case-distinct signals.
// Repeated contacts of the same port count as one spelling.
fn port_aliases<'a>(
    rules: NetRules,
    parent: &Sheet,
    pins: &'a [NetLabel],
    child: &'a Sheet,
) -> HashMap<&'a str, &'a str> {
    fn spellings<'a>(
        sheet: &Sheet,
        labels: impl Iterator<Item = &'a NetLabel>,
    ) -> HashMap<String, Option<&'a str>> {
        let mut names = HashMap::new();
        for label in labels {
            if sheet.masked(label.text.position) {
                continue;
            }
            let name = label.text.text.as_str();
            names
                .entry(name.to_ascii_uppercase())
                .and_modify(|v| {
                    if *v != Some(name) {
                        *v = None;
                    }
                })
                .or_insert(Some(name));
        }
        names
    }

    if !rules.ports_ignore_case || pins.is_empty() {
        return HashMap::new();
    }
    let ports = spellings(
        child,
        child
            .labels
            .iter()
            .filter(|l| l.kind == LabelKind::Hierarchical),
    );
    spellings(parent, pins.iter())
        .into_iter()
        .filter_map(|(key, entry)| {
            let entry = entry?;
            let port = (*ports.get(&key)?)?;
            (entry != port).then_some((entry, port))
        })
        .collect()
}

fn wiring<'a>(sheet: &'a Sheet, uf: &mut Sets) -> (Lines, Vec<(usize, &'a Wire)>) {
    let masked = |p| sheet.masked(p);
    let wires = sheet.wires.iter().enumerate();
    let wires: Vec<(usize, &Wire)> = wires.filter(|(_, w)| !wholly_masked(w, masked)).collect();
    let mut lines = Lines::new(wires.iter().map(|(_, w)| *w), uf);
    for j in sheet.junctions.iter().filter(|j| !masked(j.position)) {
        lines.anchor(j.position, uf);
    }
    (lines, wires)
}

/// A supply on a child port confines every supply of that name to the sheet.
/// Anchor both sets before comparing their roots, independent of label order.
fn ported_supplies<'a>(
    sheet: &'a Sheet,
    contacts: &HashSet<Point>,
    lines: &mut Lines,
    uf: &mut Sets,
) -> HashSet<&'a str> {
    let mut local_supplies = HashSet::new();
    let mut sheet_ports = Vec::new();
    let mut power = Vec::new();
    for l in &sheet.labels {
        if sheet.masked(l.text.position) || harness::is_port(l, contacts) {
            continue;
        }
        match l.kind {
            LabelKind::Hierarchical => {
                sheet_ports.push(lines.anchor(l.text.position, uf));
            }
            LabelKind::Power => {
                power.push((lines.anchor(l.text.position, uf), l.text.text.as_str()));
            }
            _ => {}
        }
    }
    let roots: HashSet<_> = sheet_ports.into_iter().map(|n| uf.find(n)).collect();
    for (n, name) in power {
        if roots.contains(&uf.find(n)) {
            local_supplies.insert(name);
        }
    }
    local_supplies
}

fn nets_by(schematic: &Schematic, rules: NetRules, notes: &mut Notes) -> Vec<SchNet> {
    let instances = schematic.instances.as_slice();
    let (display, path_cut) = display_paths(instances);
    let mut depth: Vec<usize> = Vec::with_capacity(instances.len());
    for inst in instances {
        depth.push(inst.parent.map_or(0, |p| depth[p] + 1));
    }
    let mut uf = Sets::default();
    // Named anchors: global names join across the whole design, local ones within an instance.
    let mut global_names: HashMap<String, usize> = HashMap::new();
    // Global names that are net names wherever they are used: all but the ports whose names
    // rank by the schematic's option (AS6-1). A local label written the same as one of these
    // needs a sheet path; one written as a port's name only when that port is on another net.
    let mut named_globals: HashSet<String> = HashSet::new();
    // Nodes of ports that connect without naming their net: a pin on such a port alone is
    // still a net, with a generated name.
    let mut silent_ports: Vec<usize> = Vec::new();
    // Global names used on each instance (global labels, power symbols, hidden power pins).
    let mut globals_on: HashSet<(usize, String)> = HashSet::new();
    let mut local_names: HashMap<(usize, String), usize> = HashMap::new();
    // Hierarchical labels by (instance, name), and sheet pins by (child instance, name).
    let mut hier_labels: HashMap<(usize, String), usize> = HashMap::new();
    let mut sheet_pins: Vec<((usize, String), usize)> = Vec::new();
    let mut noted_entries = Vec::new();
    let mut pin_nodes: Vec<(PinRef, usize)> = Vec::new();
    let mut wire_nodes: Vec<((usize, usize), usize)> = Vec::new();
    let mut label_nodes: Vec<((usize, usize), usize)> = Vec::new();
    // Names attached to nodes, with a priority (lower wins) and the instance depth. Priorities:
    // 0 global label, 1 local label when labels name nets before power ports (Altium's
    // default, AS5-4), 2 power name, 3 KiCad local power symbol (KS6-8), 4 local label,
    // 6 hierarchical label, `PORT_NAME` a port when ports name nets last (AS6-1); Altium adds 4
    // to a label that needs a sheet path.
    let labels_first = schematic.labels_name_nets_before_power;
    // Rank of a label's sheet depth among names of equal priority (AS6-1): the lower level
    // first when higher-level names do not win.
    let level = |d: usize| match schematic.higher_level_names_win {
        Some(false) => usize::MAX - d,
        _ => d,
    };
    // Global names have no level of their own unless the schematic ranks names by level.
    let global_level = |d: usize| match schematic.higher_level_names_win {
        Some(_) => level(d),
        None => 0,
    };
    let mut names: Vec<NetName> = Vec::new();
    // Local and hierarchical label names, as (index into `names`, instance, name as written):
    // a bus member among them takes the name of the bus that carries it.
    let mut label_names: Vec<(usize, usize, String)> = Vec::new();
    let mut buses = bus::Buses::new(&schematic.sheets);
    let mut harnesses = harness::Harnesses::default();
    let mut repeated_names = HashSet::new();
    let mut uses = vec![0usize; schematic.sheets.len()];
    // Index placements once. Searching all instances for each sheet symbol
    // was quadratic on repeated hierarchies.
    let mut placements = HashMap::new();
    for (ii, inst) in instances.iter().enumerate() {
        uses[inst.sheet] += 1;
        if let (Some(parent), Some(symbol)) = (inst.parent, inst.symbol) {
            placements.entry((parent, symbol)).or_insert(ii);
        }
    }

    for (ii, inst) in instances.iter().enumerate() {
        let sheet = &schematic.sheets[inst.sheet];
        let contacts = harness::contacts(sheet);
        // Altium compile masks: objects lying wholly inside one are not compiled.
        let masked = |p: Point| sheet.masked(p);
        let (mut lines, wires) = wiring(sheet, &mut uf);
        let mut wired: HashSet<Point> = HashSet::new();
        for (wi, w) in wires {
            wired.extend(w.points.iter().copied());
            if let Some(p) = w.points.first() {
                wire_nodes.push(((ii, wi), lines.node(*p, &mut uf)));
            }
        }
        let labelled: HashSet<Point> = sheet
            .labels
            .iter()
            .map(|l| l.text.position)
            .chain(
                sheet
                    .sheet_symbols
                    .iter()
                    .flat_map(|s| s.pins.iter().map(|p| p.text.position)),
            )
            .filter(|p| !masked(*p))
            .collect();
        let no_connects: HashSet<Point> = sheet.no_connects.iter().copied().collect();
        for (si, sym) in sheet.symbols.iter().enumerate() {
            if symbol_masked(sheet, sym, &inst.path) {
                continue;
            }
            // A sheet used several times may show a different unit per instance.
            let mut unique = HashSet::new();
            for (pi, pin) in sym.pins_in(&inst.path).iter().enumerate() {
                if rules.generated == GeneratedNames::KiCad
                    && !pin.name.is_empty()
                    && !unique.insert(&pin.name)
                {
                    repeated_names.insert((ii, si, pin.name.as_str()));
                }
                let at = pin.position;
                let alone = !wired.contains(&at) && !lines.pass(at) && !labelled.contains(&at);
                // Pins stacked under a no-connect marker with nothing else there stay apart:
                // KiCad gives each its own `unconnected-(…)` net.
                let pin_ref = PinRef {
                    instance: ii,
                    symbol: si,
                    pin: pi,
                };
                let n = if alone && no_connects.contains(&at) {
                    uf.add()
                } else {
                    lines.anchor(at, &mut uf)
                };
                pin_nodes.push((pin_ref, n));
                // Altium stores "Connect To" on the pin. A hidden power
                // input without an override uses its pin name, as in KiCad.
                let supply = pin
                    .hidden_net
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        (pin.electrical == PinElectrical::PowerIn && !pin.name.is_empty())
                            .then_some(pin.name.as_str())
                    });
                if !sym.power
                    && pin.hidden
                    && let Some(name) = supply
                {
                    let g = *global_names
                        .entry(name.to_owned())
                        .or_insert_with(|| uf.add());
                    globals_on.insert((ii, name.to_owned()));
                    named_globals.insert(name.to_owned());
                    uf.join(n, g);
                    names.push(NetName {
                        node: n,
                        priority: 2,
                        level: global_level(depth[ii]),
                        path: None,
                        name: name.to_owned(),
                    });
                }
            }
        }
        let local_supplies = if rules.ported_supply_is_local && inst.parent.is_some() {
            ported_supplies(sheet, &contacts, &mut lines, &mut uf)
        } else {
            HashSet::new()
        };
        for (li, l) in sheet.labels.iter().enumerate() {
            if masked(l.text.position) || harness::is_port(l, &contacts) {
                continue;
            }
            let n = lines.anchor(l.text.position, &mut uf);
            label_nodes.push(((ii, li), n));
            let name = l.text.text.clone();
            if name.is_empty() {
                continue;
            }
            let kind = if l.kind == LabelKind::Power && local_supplies.contains(name.as_str()) {
                LabelKind::Local
            } else {
                l.kind
            };
            match kind {
                LabelKind::Global | LabelKind::Power => {
                    let g = *global_names.entry(name.clone()).or_insert_with(|| uf.add());
                    globals_on.insert((ii, name.clone()));
                    uf.join(n, g);
                    // A global label outranks a power name. A port (a global label with an
                    // outline) names its net as the schematic's option says (AS6-1).
                    let port = l.kind == LabelKind::Global && l.shape != LabelShape::None;
                    if !port || schematic.ports_name_nets.is_none() {
                        named_globals.insert(name.clone());
                    }
                    let prio = match (l.kind, port, schematic.ports_name_nets) {
                        (LabelKind::Global, true, Some(false)) => {
                            silent_ports.push(n);
                            continue;
                        }
                        (LabelKind::Global, true, Some(true)) => PORT_NAME,
                        (LabelKind::Global, _, _) => 0,
                        _ => 2,
                    };
                    names.push(NetName {
                        node: n,
                        priority: prio,
                        level: global_level(depth[ii]),
                        path: None,
                        name,
                    });
                }
                LabelKind::Hierarchical => {
                    let h = *hier_labels
                        .entry((ii, name.clone()))
                        .or_insert_with(|| uf.add());
                    uf.join(n, h);
                    // Local and hierarchical labels with the same name on one sheet connect.
                    let l = *local_names
                        .entry((ii, name.clone()))
                        .or_insert_with(|| uf.add());
                    uf.join(n, l);
                    label_names.push((names.len(), ii, name.clone()));
                    names.push(NetName {
                        node: n,
                        priority: 6,
                        level: level(depth[ii]),
                        path: Some(ii),
                        name,
                    });
                }
                LabelKind::Local => {
                    let h = *local_names
                        .entry((ii, name.clone()))
                        .or_insert_with(|| uf.add());
                    uf.join(n, h);
                    label_names.push((names.len(), ii, name.clone()));
                    // A sheet-local power port (kind turned Local above) stays a power name.
                    // A KiCad local power symbol outranks a local label (KiCad's
                    // LOCAL_POWER_PIN driver, KS6-8); Altium keeps its own order.
                    let prio = if labels_first && l.kind == LabelKind::Local {
                        1
                    } else if rules.local_power_before_label
                        && l.kind == LabelKind::Local
                        && l.shape.is_power()
                    {
                        3
                    } else {
                        4
                    };
                    names.push(NetName {
                        node: n,
                        priority: prio,
                        level: level(depth[ii]),
                        path: Some(ii),
                        name,
                    });
                }
                LabelKind::SheetPin | LabelKind::Directive => {}
            }
        }
        // Sheet pins: connect to the child instance placed by that sheet symbol.
        let children: Vec<Option<usize>> = (0..sheet.sheet_symbols.len())
            .map(|si| placements.get(&(ii, si)).copied())
            .collect();
        harnesses.add_sheet(sheet, ii, &children, &contacts, masked, |p| {
            lines.anchor(p, &mut uf)
        });
        let ports: Vec<HashMap<&str, &str>> = sheet
            .sheet_symbols
            .iter()
            .zip(&children)
            .map(|(s, child)| {
                child
                    .map(|id| {
                        port_aliases(
                            rules,
                            sheet,
                            &s.pins,
                            &schematic.sheets[instances[id].sheet],
                        )
                    })
                    .unwrap_or_default()
            })
            .collect();
        let entries = sheet.sheet_symbols.iter().enumerate();
        for (((si, s), &child), aliases) in entries.zip(&children).zip(&ports) {
            let pins = s.pins.iter().enumerate();
            for (pi, p) in
                pins.filter(|(_, p)| !masked(p.text.position) && !harness::is_port(p, &contacts))
            {
                let n = lines.anchor(p.text.position, &mut uf);
                if !p.custom.is_empty() {
                    noted_entries.push(((ii, LabelRef::SheetPin { sheet: si, pin: pi }), n));
                }
                if let Some(child) = child {
                    let name = p.text.text.as_str();
                    let port = aliases.get(name).copied().unwrap_or(name);
                    sheet_pins.push(((child, port.to_owned()), n));
                }
            }
        }
        // Buses: names on one bus alias each other member by member.
        buses.add_sheet(
            &bus::Place {
                sheet,
                own: inst.sheet,
                instance: ii,
                children: &children,
                ports: &ports,
                masked: &masked,
                local_supplies: &local_supplies,
                ports_name_nets: schematic.ports_name_nets.is_none(),
                lines: &lines,
            },
            &mut bus::NameNodes {
                local: &mut local_names,
                global: &mut global_names,
                named_globals: &mut named_globals,
            },
            &mut uf,
        );
        // A label naming one member of a bus (`USB.D_P`) joins by name like any local label.
    }
    harnesses.connect(&mut uf);
    buses.connect(&mut uf);
    for (key, n) in sheet_pins {
        if let Some(&h) = hier_labels.get(&key) {
            uf.join(n, h);
        }
    }
    // On one sheet, a local or hierarchical label meets a global label or power net of the
    // same name (KiCad merges same-sheet drivers by name without the sheet path).
    for key in &globals_on {
        if let (Some(&l), Some(&g)) = (local_names.get(key), global_names.get(&key.1)) {
            uf.join(l, g);
        }
    }
    // Without its path a local label has to identify just one net. Preserve qualification for unrelated local homonyms.
    let mut local_roots = HashMap::new();
    let short = rules.local_path == LocalPath::WhenAmbiguous;
    if short {
        for (i, ii, raw) in &mut label_names {
            let inst = &instances[*ii];
            // Altium compares the compiled names, including physical room
            // suffixes. A deeper channel label can win over a parent alias. The project's
            // "Higher Level Names Take Priority" option, when read, decides by level instead.
            if schematic.higher_level_names_win.is_none() && !rules.shallow_names_win {
                names[*i].level = 0;
            }
            if matches!(names[*i].priority, 1 | 4) && uses[inst.sheet] > 1 && !inst.name.is_empty()
            {
                raw.push('_');
                raw.push_str(&inst.name);
            }
            let root = uf.find(names[*i].node);
            let first = local_roots.entry(raw.clone()).or_insert(Some(root));
            if *first != Some(root) {
                *first = None;
            }
        }
    }
    // Bus members are named after the bus chain's chosen driver.
    let wanted = label_names
        .iter()
        .map(|(_, ii, raw)| (*ii, raw.as_str()))
        .collect();
    let renamed = buses.member_names(&wanted, &display, &depth);
    for (i, ii, raw) in label_names {
        let homonym = global_names
            .get(&raw)
            .is_some_and(|&g| named_globals.contains(&raw) || uf.find(g) != uf.find(names[i].node));
        if local_roots.get(&raw).is_some_and(Option::is_some) && !homonym {
            names[i].path = None;
            names[i].name = raw;
            continue;
        }
        if short {
            // Reused local names and global homonyms need a sheet path.
            // Prefer an unambiguous label, then a port, before either
            // qualified fallback. Keep the local/port order within each pair. A label that
            // names nets before power ports keeps doing so.
            if names[i].priority != 1 {
                names[i].priority += 4;
            }
        }
        if let Some((path, name)) = renamed.get(&(ii, raw)) {
            names[i].path = *path;
            names[i].name.clone_from(name);
        }
    }
    // Group pins by root node.
    let mut groups: BTreeMap<usize, Vec<PinRef>> = BTreeMap::new();
    for (pin, n) in &pin_nodes {
        groups.entry(uf.find(*n)).or_default().push(*pin);
    }
    for bus in buses.noted() {
        let mut roots = bus.nodes;
        for node in &mut roots {
            *node = uf.find(*node);
        }
        roots.sort_unstable();
        roots.dedup();
        let pins: Rc<[_]> = roots
            .iter()
            .filter_map(|root| groups.get(root)?.first().copied())
            .collect();
        for label in bus.labels {
            notes.on_buses.insert(label, Rc::clone(&pins));
        }
    }
    for (entry, node) in noted_entries {
        if let Some(pin) = groups.get(&uf.find(node)).and_then(|pins| pins.first()) {
            notes.entries.insert(entry, *pin);
        }
    }
    let mut wires_of: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for (w, n) in wire_nodes {
        wires_of.entry(uf.find(n)).or_default().push(w);
    }
    let mut labels_of: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for (l, n) in label_nodes {
        labels_of.entry(uf.find(n)).or_default().push(l);
    }
    let mut best: HashMap<usize, NetName> = HashMap::new();
    let parts = |n: &NetName| n.path.map_or("", |i| display[i].as_str());
    for name in names {
        match best.entry(uf.find(name.node)) {
            Entry::Vacant(e) => {
                e.insert(name);
            }
            Entry::Occupied(mut e) => {
                let old = e.get();
                let order = (name.priority, name.level)
                    .cmp(&(old.priority, old.level))
                    .then_with(|| cmp_joined((parts(&name), &name.name), (parts(old), &old.name)));
                if order.is_lt() {
                    e.insert(name);
                }
            }
        }
    }
    let mut paths = PathBudget {
        display: &display,
        left: MAX_DISPLAY_BYTES,
        cut: path_cut,
    };
    // Unconnected single pins are not nets, unless a label names them or a port that does not
    // name nets connects them (Altium still compiles that net under a generated name). A
    // supply flag is no part, so it does not make a net of the one pin it sits on.
    let silent: HashSet<usize> = silent_ports.iter().map(|&n| uf.find(n)).collect();
    let mut nets: Vec<SchNet> = Vec::new();
    for (root, mut pins) in groups {
        pins.sort_unstable();
        let (named, name) = if let Some(n) = best.remove(&root) {
            (true, paths.join(n.path, &n.name))
        } else {
            let real = pins
                .iter()
                .filter(|p| !is_virtual(schematic, instances, p))
                .take(2)
                .count();
            if real < 2 && !silent.contains(&root) {
                // KiCad exports a pin alone as unconnected even without a no-connect mark.
                if let [pin] = pins[..]
                    && rules.lone_pins_are_unconnected
                    && !wires_of.contains_key(&root)
                {
                    notes.isolated.insert(pin);
                }
                continue;
            }
            (
                false,
                auto_name(
                    schematic,
                    instances,
                    &pins,
                    rules.generated,
                    &repeated_names,
                ),
            )
        };
        nets.push(SchNet {
            name,
            named,
            pins,
            wires: wires_of.remove(&root).unwrap_or_default(),
            labels: labels_of.remove(&root).unwrap_or_default(),
        });
    }
    // A sheet used several times repeats its designators unless the reader gave each
    // instance its own: keep generated names apart with the instance path.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for n in nets.iter().filter(|n| !n.named) {
        *seen.entry(n.name.clone()).or_default() += 1;
    }
    for n in nets.iter_mut().filter(|n| !n.named) {
        if seen.get(&n.name).is_some_and(|&c| c > 1)
            && let Some(first) = n.pins.first()
        {
            n.name = paths.join(Some(first.instance), &n.name);
        }
    }
    notes.path_cut |= paths.cut;
    notes.bus_cut |= buses.cut;
    // Two nets can still share a name (unannotated designators, a label that reads like a
    // generated name): the later ones get a number, in pin order. A label keeps its name
    // before a generated one does.
    let mut unique = UniqueNames::default();
    let mut order: Vec<usize> = (0..nets.len()).collect();
    order.sort_by_key(|&i| (!nets[i].named, nets[i].pins.first().copied()));
    let (first, again): (Vec<usize>, Vec<usize>) = order
        .into_iter()
        .partition(|&i| nets[i].named && unique.claim(nets[i].name.clone()));
    drop(first);
    for i in again {
        nets[i].name = unique.name(std::mem::take(&mut nets[i].name));
    }
    nets.sort_by(|a, b| natural_cmp(&a.name, &b.name).then_with(|| a.name.cmp(&b.name)));
    nets
}

/// Writes sheet paths into net names until their share of memory is used up.
struct PathBudget<'a> {
    display: &'a [String],
    left: usize,
    cut: bool,
}

impl PathBudget<'_> {
    fn join(&mut self, path: Option<usize>, name: &str) -> String {
        let Some(instance) = path else {
            return name.to_owned();
        };
        let path = &self.display[instance];
        if let Some(left) = self.left.checked_sub(path.len()) {
            self.left = left;
            format!("{path}{name}")
        } else {
            self.cut = true;
            format!("{}{name}", short_path(instance))
        }
    }
}

/// Whether a pin belongs to a supply symbol or another symbol that is no part (`#FLG1`).
pub(crate) fn is_virtual(schematic: &Schematic, instances: &[SheetInstance], p: &PinRef) -> bool {
    let inst = &instances[p.instance];
    let sym = &schematic.sheets[inst.sheet].symbols[p.symbol];
    sym.power || sym.designator_in(&inst.path).starts_with('#')
}

/// Name priority of a port when ports name nets after net labels and power ports
/// ([`Schematic::ports_name_nets`] `Some(true)`): below every local label, qualified or not
/// (at most 8), and power names.
const PORT_NAME: u8 = 9;

/// Whether a symbol lies wholly inside a compile mask in the instance at `path`: its origin
/// and every pin it shows there ([`Sheet::masked`]). Such a symbol is not compiled: it has no
/// component row, pins or nets.
pub(crate) fn symbol_masked(sheet: &Sheet, sym: &SchSymbol, path: &str) -> bool {
    sheet.masked(sym.position) && sym.pins_in(path).iter().all(|p| sheet.masked(p.position))
}

/// A label or sheet pin in one sheet instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum LabelRef {
    /// A net label, port or power symbol, by index in the sheet's labels.
    Label {
        /// Index into [`ecad_model::schematic::Sheet::labels`].
        label: usize,
    },
    /// A pin of a hierarchical sheet symbol.
    SheetPin {
        /// Index into the sheet's sheet symbols.
        sheet: usize,
        /// Index into that symbol's pins.
        pin: usize,
    },
}

/// Where a label, port or sheet entry leads, in sheet instance `instance` of the design: for a hierarchical label the
/// matching pin on its sheet symbol in the parent, for a sheet pin the hierarchical label in the child, for a global or
/// power label the same name in other instances. These are the names that [`crate::Project::analyze`] joins into one
/// net. Each target is `(instance, label)`.
pub fn label_links(design: &Design, instance: usize, label: LabelRef) -> Vec<(usize, LabelRef)> {
    let Some(schematic) = &design.schematic else {
        return Vec::new();
    };
    let rules = schematic.net_rules(design.source.format);
    let Some(inst) = schematic.instances.get(instance) else {
        return Vec::new();
    };
    let Some(sheet) = schematic.sheets.get(inst.sheet) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    match label {
        LabelRef::Label { label } => {
            let Some(l) = sheet.labels.get(label) else {
                return out;
            };
            if sheet.masked(l.text.position) {
                return out;
            }
            let name = &l.text.text;
            match l.kind {
                LabelKind::Hierarchical => {
                    if let (Some(parent), Some(sym)) = (inst.parent, inst.symbol)
                        && let Some(parent_sheet) = schematic
                            .instances
                            .get(parent)
                            .and_then(|p| schematic.sheets.get(p.sheet))
                        && let Some(ss) = parent_sheet.sheet_symbols.get(sym)
                    {
                        let aliases = port_aliases(rules, parent_sheet, &ss.pins, sheet);
                        for (pi, p) in ss.pins.iter().enumerate() {
                            let entry = p.text.text.as_str();
                            if aliases.get(entry).copied().unwrap_or(entry) == name
                                && !parent_sheet.masked(p.text.position)
                            {
                                out.push((
                                    parent,
                                    LabelRef::SheetPin {
                                        sheet: sym,
                                        pin: pi,
                                    },
                                ));
                            }
                        }
                    }
                }
                LabelKind::Global | LabelKind::Power | LabelKind::Local => {
                    // Inspect wiring only for a matching child supply. Repeated placements
                    // of the same sheet share the result for this name.
                    let mut confined = HashMap::new();
                    let mut scope = |placed: &SheetInstance, sheet: &Sheet, kind| {
                        if kind != LabelKind::Power {
                            return kind;
                        }
                        if rules.ported_supply_is_local
                            && placed.parent.is_some()
                            && *confined.entry(placed.sheet).or_insert_with(|| {
                                let mut uf = Sets::default();
                                let (mut lines, _) = wiring(sheet, &mut uf);
                                ported_supplies(
                                    sheet,
                                    &harness::contacts(sheet),
                                    &mut lines,
                                    &mut uf,
                                )
                                .contains(name.as_str())
                            })
                        {
                            LabelKind::Local
                        } else {
                            LabelKind::Global
                        }
                    };
                    let source = scope(inst, sheet, l.kind);
                    for (ii, other) in schematic.instances.iter().enumerate() {
                        if source == LabelKind::Local && ii != instance {
                            continue;
                        }
                        let Some(other_sheet) = schematic.sheets.get(other.sheet) else {
                            continue;
                        };
                        for (li, ol) in other_sheet.labels.iter().enumerate() {
                            if (ii, li) != (instance, label)
                                && &ol.text.text == name
                                && !other_sheet.masked(ol.text.position)
                                && scope(other, other_sheet, ol.kind) == source
                            {
                                out.push((ii, LabelRef::Label { label: li }));
                            }
                        }
                    }
                }
                LabelKind::SheetPin | LabelKind::Directive => {}
            }
        }
        LabelRef::SheetPin { sheet: si, pin } => {
            let Some(p) = sheet.sheet_symbols.get(si).and_then(|s| s.pins.get(pin)) else {
                return out;
            };
            if sheet.masked(p.text.position) {
                return out;
            }
            if let Some(child) = child_instance(schematic, instance, si) {
                let target = &schematic.sheets[schematic.instances[child].sheet];
                let aliases = port_aliases(rules, sheet, &sheet.sheet_symbols[si].pins, target);
                let entry = p.text.text.as_str();
                let port = aliases.get(entry).copied().unwrap_or(entry);
                for (li, l) in target.labels.iter().enumerate() {
                    if l.kind == LabelKind::Hierarchical
                        && l.text.text == port
                        && !target.masked(l.text.position)
                    {
                        out.push((child, LabelRef::Label { label: li }));
                    }
                }
            }
        }
    }
    out
}

/// The instance a sheet symbol opens: the child of `instance` placed by sheet symbol `sheet`.
pub fn child_instance(schematic: &Schematic, instance: usize, sheet: usize) -> Option<usize> {
    let parent = schematic.instances.get(instance)?;
    schematic
        .sheets
        .get(parent.sheet)?
        .sheet_symbols
        .get(sheet)?;
    schematic.instances.iter().position(|c| {
        c.parent == Some(instance) && c.symbol == Some(sheet) && c.sheet < schematic.sheets.len()
    })
}

/// KiCad adds the unit letter only when a name distinguishes the pin.
/// A repeated name and an unconnected pin also need the logical number.
pub(super) fn kicad_pin_name(
    sym: &SchSymbol,
    path: &str,
    pin: &Pin,
    include_pad: bool,
) -> (bool, String) {
    let mut reference = sym.designator_in(path).to_owned();
    let named = !pin.name.is_empty() && pin.name != pin.number && pin.name != "~";
    if named {
        let unit = sym.unit_in(path);
        if sym.unit_count > 1 || unit > 1 {
            reference.push_str(&unit_letters(unit));
        }
        reference.push('-');
        reference.push_str(&pin.name);
    }
    let suffix = !named || include_pad;
    if suffix {
        reference.push_str("-Pad");
        reference.push_str(&pin.number);
    }
    (suffix, reference)
}

fn auto_name(
    schematic: &Schematic,
    instances: &[SheetInstance],
    pins: &[PinRef],
    form: GeneratedNames,
    repeated: &HashSet<(usize, usize, &str)>,
) -> String {
    // Supply symbols and flags are in no netlist, so they name a net only when alone on it.
    let real: Vec<PinRef> = pins
        .iter()
        .copied()
        .filter(|p| !is_virtual(schematic, instances, p))
        .collect();
    let pins = if real.is_empty() { pins } else { &real };
    let parts = |p: &PinRef| {
        let inst = &instances[p.instance];
        let sym = &schematic.sheets[inst.sheet].symbols[p.symbol];
        (
            sym.designator_in(&inst.path),
            &sym.pins_in(&inst.path)[p.pin],
            sym,
            inst,
        )
    };
    if form == GeneratedNames::KiCad {
        // KiCad gives unique pin names precedence, then compares the full
        // candidates lexically. A repeated name needs its logical pin number.
        return pins
            .iter()
            .map(|p| {
                let (_, pin, sym, inst) = parts(p);
                let duplicate = repeated.contains(&(p.instance, p.symbol, pin.name.as_str()));
                let (suffix, reference) = kicad_pin_name(sym, &inst.path, pin, duplicate);
                (suffix, format!("Net-({reference})"))
            })
            .min()
            .map(|(_, name)| name)
            .unwrap_or_default();
    }
    let (r, n) = pins
        .iter()
        .map(|p| {
            let (des, pin, _, _) = parts(p);
            (des, pin.number.as_str())
        })
        .min_by(|a, b| natural_cmp(a.0, b.0).then_with(|| natural_cmp(a.1, b.1)))
        .unwrap_or_default();
    if form == GeneratedNames::Altium {
        format!("Net{r}_{n}")
    } else {
        format!("Net-({r}-Pad{n})")
    }
}

/// Compares strings with digit runs ordered by value, so `R2` sorts before `R10`.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.as_bytes(), b.as_bytes());
    loop {
        match (x.first(), y.first()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let lx = x.iter().take_while(|c| c.is_ascii_digit()).count();
                let ly = y.iter().take_while(|c| c.is_ascii_digit()).count();
                let (nx, ny) = (trim_zeros(&x[..lx]), trim_zeros(&y[..ly]));
                let ord = nx.len().cmp(&ny.len()).then_with(|| nx.cmp(ny));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                x = &x[lx..];
                y = &y[ly..];
            }
            (Some(c), Some(d)) => {
                let ord = c.to_ascii_lowercase().cmp(&d.to_ascii_lowercase());
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
                x = &x[1..];
                y = &y[1..];
            }
        }
    }
}

fn trim_zeros(d: &[u8]) -> &[u8] {
    let n = d.iter().take_while(|&&c| c == b'0').count();
    &d[n.min(d.len().saturating_sub(1))..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["R10", "R2", "C1", "R1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["C1", "R1", "R2", "R10"]);
    }

    #[test]
    fn units_are_lettered_past_z() {
        for (unit, want) in [
            (0, ""),
            (1, "A"),
            (26, "Z"),
            (27, "AA"),
            (28, "AB"),
            (52, "AZ"),
            (702, "ZZ"),
            (703, "AAA"),
        ] {
            assert_eq!(unit_letters(unit), want);
        }
    }

    /// PV-NET-3.8: the paths of a deep hierarchy with long names stay within a fixed size.
    #[test]
    fn sheet_paths_are_bounded_and_different() {
        let chain = |name: &str, depth: usize| -> Vec<SheetInstance> {
            (0..depth)
                .map(|i| SheetInstance {
                    path: if i == 0 { "/".into() } else { format!("/{i}") },
                    name: name.into(),
                    parent: i.checked_sub(1),
                    ..SheetInstance::default()
                })
                .collect()
        };
        let (paths, cut) = display_paths(&chain(&"n".repeat(1000), 2000));
        assert!(cut);
        assert!(paths.iter().all(|p| p.len() <= MAX_DISPLAY_PATH));
        let different: HashSet<&String> = paths.iter().collect();
        assert_eq!(different.len(), paths.len());
        let (paths, _) = display_paths(&chain("n", 60_000));
        assert!(paths.iter().map(String::len).sum::<usize>() <= MAX_DISPLAY_BYTES + 60_000 * 8);
        // Sheets of one name below one parent.
        let mut twice = chain("io", 3);
        twice[2].parent = Some(0);
        assert_eq!(display_paths(&twice).0, ["/", "/io/", "/io #2/"]);
    }

    #[test]
    fn long_paths_in_net_names_share_one_budget() {
        let display = ["/abc/".to_owned()];
        let mut paths = PathBudget {
            display: &display,
            left: 7,
            cut: false,
        };
        assert_eq!(paths.join(Some(0), "X"), "/abc/X");
        assert!(!paths.cut);
        assert_eq!(paths.join(Some(0), "Y"), "/#0/Y");
        assert!(paths.cut);
        assert_eq!(paths.join(None, "Z"), "Z");
    }
}
