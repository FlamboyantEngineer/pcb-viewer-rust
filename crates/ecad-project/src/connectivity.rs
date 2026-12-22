//! Schematic connectivity: which pins share a net, across sheets and repeated sheet instances.

use std::collections::{BTreeMap, HashMap, HashSet};

use ecad_model::{Point, SourceFormat};

mod harness;
use ecad_model::schematic::{
    LabelKind, LabelShape, NetLabel, PinElectrical, SchAreaKind, SchSymbol, Schematic, Sheet,
    SheetInstance,
};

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

/// Wire segments of one sheet, indexed so a point finds the segments through it without a
/// scan: horizontal ones by their Y, vertical ones by their X, the few others in a list.
struct Segments {
    horizontal: HashMap<i64, Vec<(Point, Point)>>,
    vertical: HashMap<i64, Vec<(Point, Point)>>,
    other: Vec<(Point, Point)>,
}

impl Segments {
    fn new<'w>(wires: impl IntoIterator<Item = &'w ecad_model::schematic::Wire>) -> Self {
        let mut out = Self {
            horizontal: HashMap::new(),
            vertical: HashMap::new(),
            other: Vec::new(),
        };
        for w in wires {
            for s in w.points.windows(2) {
                let (a, b) = (s[0], s[1]);
                if a.y == b.y {
                    out.horizontal.entry(a.y).or_default().push((a, b));
                } else if a.x == b.x {
                    out.vertical.entry(a.x).or_default().push((a, b));
                } else {
                    out.other.push((a, b));
                }
            }
        }
        out
    }

    /// Segments that pass through `p` strictly between their ends.
    fn through(&self, p: Point) -> impl Iterator<Item = (Point, Point)> + '_ {
        self.horizontal
            .get(&p.y)
            .into_iter()
            .chain(self.vertical.get(&p.x))
            .flatten()
            .chain(&self.other)
            .copied()
            .filter(move |&(a, b)| on_segment(p, a, b))
    }
}

/// Bus aliases visible from one sheet: its own definitions first, then those of the other
/// sheets (KiCad keeps one alias table per project in recent versions).
struct Aliases<'a> {
    sheets: &'a [ecad_model::schematic::Sheet],
    own: usize,
}

impl<'a> Aliases<'a> {
    fn get(&self, name: &str) -> Option<&'a [String]> {
        self.sheets[self.own]
            .bus_aliases
            .get(name)
            .or_else(|| self.sheets.iter().find_map(|s| s.bus_aliases.get(name)))
            .map(Vec::as_slice)
    }
}

/// Computes nets for every sheet instance. Builds the instance list first when it is empty.
///
/// Label scope follows [`LabelKind`]: `Global` and `Power` names join across the design,
/// `Local` names within one sheet instance (also on a power symbol that is local), and
/// `Hierarchical` labels meet the sheet pin of the same name on the sheet symbol that places
/// the instance. A net takes the name of its strongest driver (global label, power, hidden
/// power pin, local power symbol, local label, hierarchical label), then the one on the
/// shallowest sheet (or as [`Schematic::higher_level_names_win`] says), then the
/// alphabetically first; a port names its net as [`Schematic::ports_name_nets`] says; unnamed nets get a generated `Net-(R1-Pad2)` name, prefixed by
/// the instance path when that name would repeat, and numbered ` #2`, ` #3`, … in pin order
/// when it still repeats. Objects wholly inside an Altium compile mask ([`Sheet::masked`]:
/// symbols with their origin and every pin masked, wires with every vertex masked, labels,
/// junctions and sheet pins by their anchor) are left out. On one sheet a local or hierarchical label
/// also meets a global or power name written the same. Buses join their members as KiCad
/// matches them (vectors by position, groups by member name), across bus wires and sheet
/// pins, and a net carrying a bus member is named after the matching member of the bus
/// chain's strongest driver.
pub fn schematic_nets(schematic: &Schematic) -> Vec<SchNet> {
    nets_for_format(schematic, SourceFormat::KiCad, &mut HashSet::new())
}

// A saved Altium sheet entry can differ in capitalization from its child
// port. Resolve only unique spelling pairs within this one sheet boundary.
// An exact name still works when there are several case-distinct signals.
// Repeated contacts of the same port count as one spelling.
fn port_aliases<'a>(
    format: SourceFormat,
    pins: &'a [NetLabel],
    child: &'a Sheet,
) -> HashMap<&'a str, &'a str> {
    fn spellings<'a>(
        labels: impl Iterator<Item = &'a NetLabel>,
    ) -> HashMap<String, Option<&'a str>> {
        let mut names = HashMap::new();
        for label in labels {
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

    if format != SourceFormat::Altium || pins.is_empty() {
        return HashMap::new();
    }
    let ports = spellings(
        child
            .labels
            .iter()
            .filter(|l| l.kind == LabelKind::Hierarchical),
    );
    spellings(pins.iter())
        .into_iter()
        .filter_map(|(key, entry)| {
            let entry = entry?;
            let port = (*ports.get(&key)?)?;
            (entry != port).then_some((entry, port))
        })
        .collect()
}

/// A saved instance list is used as an index, including parent-first display paths.
pub(super) fn valid_instances(s: &Schematic) -> bool {
    s.instances
        .iter()
        .enumerate()
        .all(|(i, inst)| inst.sheet < s.sheets.len() && inst.parent.is_none_or(|parent| parent < i))
}

/// Both project readers resolve references before storing them. Preserve
/// the basename fallback for schematics of unknown origin.
pub(super) fn rebuild_instances(
    schematic: &mut Schematic,
    format: SourceFormat,
) -> Result<(), &'static str> {
    if matches!(format, SourceFormat::KiCad | SourceFormat::Altium) {
        schematic.try_build_instances_by_path()
    } else {
        schematic.try_build_instances()
    }
}

/// Project analysis knows the source tool even when the schematic alone does not.
pub(super) fn nets_for_format(
    schematic: &Schematic,
    format: SourceFormat,
    isolated: &mut HashSet<PinRef>,
) -> Vec<SchNet> {
    let built;
    let instances: &[SheetInstance] =
        if schematic.instances.is_empty() || !valid_instances(schematic) {
            let mut copy = Schematic::default();
            copy.sheets.clone_from(&schematic.sheets);
            let _ = rebuild_instances(&mut copy, format);
            built = copy.instances;
            &built
        } else {
            &schematic.instances
        };
    // Display paths use sheet names, as the source tools print them: `/child/grandchild/`.
    let mut display: Vec<String> = Vec::with_capacity(instances.len());
    let mut depth: Vec<usize> = Vec::with_capacity(instances.len());
    for inst in instances {
        let d = match inst.parent {
            Some(p) => format!("{}{}/", display[p], inst.name),
            None if inst.path == "/" => "/".to_owned(),
            None => format!("/{}/", inst.name),
        };
        display.push(d);
        depth.push(inst.parent.map_or(0, |p| depth[p] + 1));
    }
    let mut uf = UnionFind::default();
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
    let mut names: Vec<(usize, u8, usize, String)> = Vec::new();
    // Local and hierarchical label names, as (index into `names`, instance, name as written):
    // a bus member among them takes the name of the bus that carries it.
    let mut label_names: Vec<(usize, usize, String)> = Vec::new();
    let mut bus_list: Vec<BusItem> = Vec::new();
    let mut bus_subs = 0usize;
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
        let mut points: HashMap<Point, usize> = HashMap::new();
        let mut node_at =
            |uf: &mut UnionFind, p: Point| *points.entry(p).or_insert_with(|| uf.add());
        // Altium compile masks: objects lying wholly inside one are not compiled.
        let masks = has_compile_masks(sheet);
        let contacts = harness::contacts(sheet);
        let masked = |p: Point| masks && sheet.masked(p);
        let live_wire: Vec<bool> = sheet
            .wires
            .iter()
            .map(|w| !masks || !w.points.iter().all(|p| sheet.masked(*p)))
            .collect();
        let live_wires = || {
            sheet
                .wires
                .iter()
                .enumerate()
                .filter(|(wi, _)| live_wire[*wi])
        };
        let segments = Segments::new(live_wires().map(|(_, w)| w));
        // Every wire vertex is a node; consecutive vertices join.
        let mut wired: HashSet<Point> = HashSet::new();
        for (wi, w) in live_wires() {
            wired.extend(w.points.iter().copied());
            for s in w.points.windows(2) {
                let a = node_at(&mut uf, s[0]);
                let b = node_at(&mut uf, s[1]);
                uf.join(a, b);
            }
            if let Some(p) = w.points.first() {
                wire_nodes.push(((ii, wi), node_at(&mut uf, *p)));
            }
        }
        let touches_wire = |p: Point| wired.contains(&p) || segments.through(p).next().is_some();
        let mut anchor = |uf: &mut UnionFind, p: Point| {
            let n = node_at(uf, p);
            // An anchor on the inside of a segment joins that segment.
            for (a, _) in segments.through(p) {
                let na = node_at(uf, a);
                uf.join(n, na);
            }
            n
        };
        // Junctions and wire ends that land on other wires.
        for j in sheet.junctions.iter().filter(|j| !masked(j.position)) {
            anchor(&mut uf, j.position);
        }
        for (_, w) in live_wires() {
            for p in [w.points.first(), w.points.last()].into_iter().flatten() {
                anchor(&mut uf, *p);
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
            if masks && symbol_masked(sheet, sym, &inst.path) {
                continue;
            }
            // A sheet used several times may show a different unit per instance.
            let mut unique = HashSet::new();
            for (pi, pin) in sym.pins_in(&inst.path).iter().enumerate() {
                if format == SourceFormat::KiCad
                    && !pin.name.is_empty()
                    && !unique.insert(&pin.name)
                {
                    repeated_names.insert((ii, si, pin.name.as_str()));
                }
                let at = pin.position;
                let alone = !touches_wire(at) && !labelled.contains(&at);
                // Pins stacked under a no-connect marker with nothing else there stay apart:
                // KiCad gives each its own `unconnected-(…)` net.
                let pin_ref = PinRef {
                    instance: ii,
                    symbol: si,
                    pin: pi,
                };
                let n = if alone && no_connects.contains(&at) {
                    if format == SourceFormat::KiCad {
                        isolated.insert(pin_ref);
                    }
                    uf.add()
                } else {
                    anchor(&mut uf, at)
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
                    names.push((n, 2, 0, name.to_owned()));
                }
            }
        }
        // Wiring a power port to a hierarchical port confines all power
        // ports of that name to this sheet. Collect the physical connections
        // before joining any global power names, independent of file order.
        let mut local_supplies = HashSet::new();
        if format == SourceFormat::Altium && inst.parent.is_some() {
            let mut sheet_ports = Vec::new();
            let mut power = Vec::new();
            for l in &sheet.labels {
                if masked(l.text.position) || harness::is_port(l, &contacts) {
                    continue;
                }
                match l.kind {
                    LabelKind::Hierarchical => sheet_ports.push(anchor(&mut uf, l.text.position)),
                    LabelKind::Power => {
                        power.push((anchor(&mut uf, l.text.position), l.text.text.as_str()));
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
        }
        for (li, l) in sheet.labels.iter().enumerate() {
            if masked(l.text.position) || harness::is_port(l, &contacts) {
                continue;
            }
            let n = anchor(&mut uf, l.text.position);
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
                    names.push((n, prio, 0, name));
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
                    names.push((n, 6, level(depth[ii]), format!("{}{name}", display[ii])));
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
                    } else if format != SourceFormat::Altium
                        && l.kind == LabelKind::Local
                        && l.shape.is_power()
                    {
                        3
                    } else {
                        4
                    };
                    names.push((n, prio, level(depth[ii]), format!("{}{name}", display[ii])));
                }
                LabelKind::SheetPin | LabelKind::Directive => {}
            }
        }
        // Sheet pins: connect to the child instance placed by that sheet symbol.
        let children: Vec<Option<usize>> = (0..sheet.sheet_symbols.len())
            .map(|si| placements.get(&(ii, si)).copied())
            .collect();
        harnesses.add_sheet(sheet, ii, &children, &contacts, masked, |p| {
            anchor(&mut uf, p)
        });
        for (s, &child) in sheet.sheet_symbols.iter().zip(&children) {
            let aliases = child
                .map(|id| port_aliases(format, &s.pins, &schematic.sheets[instances[id].sheet]))
                .unwrap_or_default();
            for p in s
                .pins
                .iter()
                .filter(|p| !masked(p.text.position) && !harness::is_port(p, &contacts))
            {
                let n = anchor(&mut uf, p.text.position);
                if let Some(child) = child {
                    let name = p.text.text.as_str();
                    let port = aliases.get(name).copied().unwrap_or(name);
                    sheet_pins.push(((child, port.to_owned()), n));
                }
            }
        }
        // Buses: names on one bus alias each other member by member.
        let aliases = Aliases {
            sheets: &schematic.sheets,
            own: inst.sheet,
        };
        bus_items(
            sheet,
            &aliases,
            ii,
            &children,
            &mut uf,
            &mut local_names,
            &mut bus_subs,
            &mut bus_list,
        );
        // A label naming one member of a bus (`USB.D_P`) joins by name like any local label.
    }
    harnesses.connect(&mut uf);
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
    // Bus members are named after the bus chain's chosen driver.
    let renamed = bus_member_names(&bus_list, bus_subs, &display, &depth);
    // Altium prints a local label without a sheet path when it identifies
    // just one compiled net. Preserve qualification for unrelated local homonyms.
    let mut local_roots = HashMap::new();
    if format == SourceFormat::Altium {
        for (i, ii, raw) in &mut label_names {
            let inst = &instances[*ii];
            // Altium compares the compiled names, including physical room
            // suffixes. A deeper channel label can win over a parent alias. The project's
            // "Higher Level Names Take Priority" option, when read, decides by level instead.
            if schematic.higher_level_names_win.is_none() {
                names[*i].2 = 0;
            }
            if matches!(names[*i].1, 1 | 4) && uses[inst.sheet] > 1 && !inst.name.is_empty() {
                raw.push('_');
                raw.push_str(&inst.name);
            }
            let root = uf.find(names[*i].0);
            let first = local_roots.entry(raw.clone()).or_insert(Some(root));
            if *first != Some(root) {
                *first = None;
            }
        }
    }
    for (i, ii, raw) in label_names {
        let homonym = global_names
            .get(&raw)
            .is_some_and(|&g| named_globals.contains(&raw) || uf.find(g) != uf.find(names[i].0));
        if local_roots.get(&raw).is_some_and(Option::is_some) && !homonym {
            names[i].3 = raw;
            continue;
        }
        if format == SourceFormat::Altium {
            // Reused local names and global homonyms need a sheet path.
            // Prefer an unambiguous label, then a port, before either
            // qualified fallback. Keep the local/port order within each pair. A label that
            // names nets before power ports keeps doing so.
            if names[i].1 != 1 {
                names[i].1 += 4;
            }
        }
        if let Some(n) = renamed.get(&(ii, raw)) {
            names[i].3.clone_from(n);
        }
    }
    // Group pins by root node.
    let mut groups: BTreeMap<usize, Vec<PinRef>> = BTreeMap::new();
    for (pin, n) in &pin_nodes {
        groups.entry(uf.find(*n)).or_default().push(*pin);
    }
    let mut wires_of: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for (w, n) in wire_nodes {
        wires_of.entry(uf.find(n)).or_default().push(w);
    }
    let mut labels_of: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for (l, n) in label_nodes {
        labels_of.entry(uf.find(n)).or_default().push(l);
    }
    let mut best: HashMap<usize, (u8, usize, String)> = HashMap::new();
    for (n, prio, deep, name) in names {
        let root = uf.find(n);
        let e = best
            .entry(root)
            .or_insert((u8::MAX, usize::MAX, String::new()));
        if (prio, deep, &name) < (e.0, e.1, &e.2) {
            *e = (prio, deep, name);
        }
    }
    let roots: Vec<usize> = groups.keys().copied().collect();
    let nets: Vec<SchNet> = groups
        .into_iter()
        .map(|(root, mut pins)| {
            pins.sort_unstable();
            let (named, name) = match best.get(&root) {
                Some((_, _, n)) => (true, n.clone()),
                None => (
                    false,
                    auto_name(schematic, instances, &pins, format, &repeated_names),
                ),
            };
            SchNet {
                name,
                named,
                pins,
                wires: wires_of.remove(&root).unwrap_or_default(),
                labels: labels_of.remove(&root).unwrap_or_default(),
            }
        })
        .collect();
    // Unconnected single pins are not nets, unless a label names them or a port that does not
    // name nets connects them (Altium still compiles that net under a generated name).
    let silent: HashSet<usize> = silent_ports.iter().map(|&n| uf.find(n)).collect();
    let mut nets: Vec<SchNet> = nets
        .into_iter()
        .zip(roots)
        .filter(|(n, root)| n.named || n.pins.len() > 1 || silent.contains(root))
        .map(|(n, _)| n)
        .collect();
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
            n.name = format!("{}{}", display[first.instance], n.name);
        }
    }
    // Two nets of one instance can still share a name (unannotated or repeated
    // designators): number the later ones in pin order, ` #2`, ` #3`, …
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, n) in nets.iter().enumerate().filter(|(_, n)| !n.named) {
        by_name.entry(n.name.clone()).or_default().push(i);
    }
    for mut group in by_name.into_values().filter(|g| g.len() > 1) {
        group.sort_by_key(|&i| nets[i].pins.first().copied());
        for (k, &i) in group.iter().enumerate().skip(1) {
            nets[i].name = format!("{} #{}", nets[i].name, k + 1);
        }
    }
    nets.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    nets
}

/// Name priority of a port when ports name nets after net labels and power ports
/// ([`Schematic::ports_name_nets`] `Some(true)`): below every local label, qualified or not
/// (at most 8), and power names.
const PORT_NAME: u8 = 9;

/// Whether the sheet has any enabled Altium compile mask (a collapsed mask is disabled).
pub(crate) fn has_compile_masks(sheet: &Sheet) -> bool {
    sheet
        .areas
        .iter()
        .any(|a| a.kind == SchAreaKind::CompileMask && !a.collapsed)
}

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

/// Where a label leads: for a hierarchical label, the matching pin on its sheet symbol in the
/// parent; for a sheet pin, the hierarchical label in the child; for a global or power label,
/// the same name in other instances. Each target is `(instance, label)`.
/// Uses exact spelling. Use [`label_targets_for_format`] for Altium projects.
pub fn label_targets(
    schematic: &Schematic,
    instance: usize,
    label: LabelRef,
) -> Vec<(usize, LabelRef)> {
    label_targets_for_format(schematic, instance, label, SourceFormat::KiCad)
}

/// Like [`label_targets`], using the source format's port matching rules from
/// [`crate::Project::analyze`]. Pass `design.source.format` along with its schematic.
pub fn label_targets_for_format(
    schematic: &Schematic,
    instance: usize,
    label: LabelRef,
    format: SourceFormat,
) -> Vec<(usize, LabelRef)> {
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
            let name = &l.text.text;
            match l.kind {
                LabelKind::Hierarchical => {
                    if let (Some(parent), Some(sym)) = (inst.parent, inst.symbol)
                        && let Some(ss) = schematic
                            .instances
                            .get(parent)
                            .and_then(|p| schematic.sheets.get(p.sheet))
                            .and_then(|s| s.sheet_symbols.get(sym))
                    {
                        let aliases = port_aliases(format, &ss.pins, sheet);
                        for (pi, p) in ss.pins.iter().enumerate() {
                            let entry = p.text.text.as_str();
                            if aliases.get(entry).copied().unwrap_or(entry) == name {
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
                    for (ii, other) in schematic.instances.iter().enumerate() {
                        if l.kind == LabelKind::Local && ii != instance {
                            continue;
                        }
                        let Some(other_sheet) = schematic.sheets.get(other.sheet) else {
                            continue;
                        };
                        for (li, ol) in other_sheet.labels.iter().enumerate() {
                            if (ii, li) != (instance, label)
                                && ol.kind == l.kind
                                && &ol.text.text == name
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
            if let Some(child) = child_instance(schematic, instance, si) {
                let target = &schematic.sheets[schematic.instances[child].sheet];
                let aliases = port_aliases(format, &sheet.sheet_symbols[si].pins, target);
                let entry = p.text.text.as_str();
                let port = aliases.get(entry).copied().unwrap_or(entry);
                for (li, l) in target.labels.iter().enumerate() {
                    if l.kind == LabelKind::Hierarchical && l.text.text == port {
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

/// Driver strength of a bus item, in KiCad's order (higher wins); hierarchical labels and
/// above are strong drivers.
const BUS_SHEET_PIN: u8 = 2;
const BUS_HIER: u8 = 3;
const BUS_LOCAL: u8 = 4;
const BUS_GLOBAL: u8 = 7;

/// One member net of a bus name.
#[derive(Debug, Clone)]
struct Member {
    /// The position in a vector bus (KiCad's vector index counts from 0 whatever the range).
    index: Option<u64>,
    /// The member name without the group's prefix (`DP` in `USB{DP DN}`).
    local: String,
    /// The member's net name without the sheet path (`USB.DP`).
    name: String,
}

/// The members of a bus name, and whether the name is a vector (members matched by index)
/// rather than a group or alias (matched by member name). `None` for a plain net name.
fn bus_member_list<'a>(
    name: &str,
    alias: &dyn Fn(&str) -> Option<&'a [String]>,
) -> Option<(bool, Vec<Member>)> {
    if let Some(v) = bus_vector(name) {
        // KiCad matches vector members by position, not by the number in the name:
        // `F_IO[8..15]` meets `F_IO[0..7]` as `F_IO8` ↔ `F_IO0`.
        let members = v
            .into_iter()
            .zip(0u64..)
            .map(|(n, i)| Member {
                index: Some(i),
                local: n.clone(),
                name: n,
            })
            .collect();
        return Some((true, members));
    }
    let members = group_members(name, alias)?
        .into_iter()
        .map(|(local, name)| Member {
            index: None,
            local,
            name,
        })
        .collect();
    Some((false, members))
}

/// A bus label or bus sheet pin in one sheet instance.
#[derive(Debug)]
struct BusItem {
    instance: usize,
    /// `BUS_SHEET_PIN` … `BUS_GLOBAL`.
    kind: u8,
    name: String,
    /// The bus subgraph it sits on (unique across instances).
    sub: usize,
    /// For a sheet pin, the child instance it leads into.
    child: Option<usize>,
    vector: bool,
    members: Vec<Member>,
    /// Whether it drives its subgraph (names the bus there).
    driver: bool,
}

/// Finds the bus labels and bus sheet pins of one sheet instance and the bus subgraphs they
/// sit on (connected bus wires; labels of one name on a sheet meet as KiCad merges them by
/// name), and joins the members of the bus names that share a subgraph as KiCad matches bus
/// members: vectors by index (`DQ[0..31]` and `DPC[0..31]` on one bus make `DQ0` and `DPC0`
/// the same net), groups by member name (`DPHY0_P{DPHY}` and `DPHY0_C{DPHY}` make
/// `DPHY0_P.C_N` and `DPHY0_C.C_N` the same net).
#[allow(clippy::too_many_arguments)]
fn bus_items(
    sheet: &ecad_model::schematic::Sheet,
    aliases: &Aliases<'_>,
    ii: usize,
    children: &[Option<usize>],
    uf: &mut UnionFind,
    local_names: &mut HashMap<(usize, String), usize>,
    next_sub: &mut usize,
    out: &mut Vec<BusItem>,
) {
    let mut bus = UnionFind::default();
    let mut points: HashMap<Point, usize> = HashMap::new();
    let mut node = |bus: &mut UnionFind, p: Point| *points.entry(p).or_insert_with(|| bus.add());
    let segments: Vec<(Point, Point)> = sheet
        .buses
        .iter()
        .flat_map(|w| w.points.windows(2).map(|s| (s[0], s[1])))
        .collect();
    for w in &sheet.buses {
        for s in w.points.windows(2) {
            let (a, b) = (node(&mut bus, s[0]), node(&mut bus, s[1]));
            bus.join(a, b);
        }
    }
    let ends: Vec<Point> = sheet
        .buses
        .iter()
        .flat_map(|w| [w.points.first(), w.points.last()])
        .flatten()
        .copied()
        .collect();
    for p in ends {
        for &(a, b) in &segments {
            if on_segment(p, a, b) {
                let (x, y) = (node(&mut bus, p), node(&mut bus, a));
                bus.join(x, y);
            }
        }
    }
    // Bus names on the sheet: labels and sheet pins.
    let mut named: Vec<(Point, &str, u8, Option<usize>)> = Vec::new();
    for l in sheet.labels.iter().filter(|l| l.harness_type().is_none()) {
        let kind = match l.kind {
            LabelKind::Global | LabelKind::Power => BUS_GLOBAL,
            LabelKind::Local => BUS_LOCAL,
            LabelKind::Hierarchical => BUS_HIER,
            LabelKind::SheetPin | LabelKind::Directive => continue,
        };
        named.push((l.text.position, l.text.text.as_str(), kind, None));
    }
    for (si, s) in sheet.sheet_symbols.iter().enumerate() {
        for p in s.pins.iter().filter(|p| p.harness_type().is_none()) {
            let child = children.get(si).copied().flatten();
            named.push((p.text.position, p.text.text.as_str(), BUS_SHEET_PIN, child));
        }
    }
    let first = out.len();
    let mut on_bus: Vec<Option<usize>> = Vec::new();
    for (p, name, kind, child) in named {
        let Some((vector, members)) = bus_member_list(name, &|a| aliases.get(a)) else {
            continue;
        };
        let hit = points.get(&p).copied().or_else(|| {
            segments
                .iter()
                .find(|&&(a, b)| on_segment(p, a, b))
                .and_then(|(a, _)| points.get(a).copied())
        });
        on_bus.push(hit.map(|n| bus.find(n)));
        out.push(BusItem {
            instance: ii,
            kind,
            name: name.to_owned(),
            sub: 0,
            child,
            vector,
            members,
            driver: false,
        });
    }
    let items = &mut out[first..];
    // Subgraphs: items on one connected bus, and labels of one name.
    let mut subs = UnionFind::default();
    let mut by_root: HashMap<usize, usize> = HashMap::new();
    let mut by_name: HashMap<&str, usize> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        subs.add();
        if let Some(root) = on_bus[i] {
            let j = *by_root.entry(root).or_insert(i);
            subs.join(i, j);
        }
        if item.kind != BUS_SHEET_PIN {
            let j = *by_name.entry(item.name.as_str()).or_insert(i);
            subs.join(i, j);
        }
    }
    for (i, item) in items.iter_mut().enumerate() {
        item.sub = *next_sub + subs.find(i);
    }
    *next_sub += items.len();
    // The driver of each subgraph: the highest priority, then a bus that holds the other's
    // members, then the alphabetically first name.
    let mut driver: HashMap<usize, usize> = HashMap::new();
    for i in 0..items.len() {
        let better = match driver.get(&items[i].sub) {
            None => true,
            Some(&d) => {
                let (item, d) = (&items[i], &items[d]);
                if item.kind == d.kind {
                    let holds = |a: &BusItem, b: &BusItem| {
                        b.members
                            .iter()
                            .all(|m| a.members.iter().any(|n| n.name == m.name))
                    };
                    match (holds(item, d), holds(d, item)) {
                        (true, false) => true,
                        (false, true) => false,
                        _ => item.name < d.name,
                    }
                } else {
                    item.kind > d.kind
                }
            }
        };
        if better {
            driver.insert(items[i].sub, i);
        }
    }
    for (i, item) in items.iter_mut().enumerate() {
        item.driver = driver.get(&item.sub) == Some(&i);
    }
    // Each member meets the matching member of its subgraph's driver: a label's member in this
    // sheet, a sheet pin's member in the child it leads into.
    let mut node = |uf: &mut UnionFind, key: (usize, &String)| {
        *local_names
            .entry((key.0, key.1.clone()))
            .or_insert_with(|| uf.add())
    };
    for item in items.iter() {
        let d = &items[driver[&item.sub]];
        let side = if item.kind == BUS_SHEET_PIN {
            item.child
        } else {
            Some(ii)
        };
        let Some(side) = side else {
            continue;
        };
        for m in &item.members {
            if let Some(t) = match_member(d, m)
                && (side, &m.name) != (ii, &t.name)
            {
                let a = node(uf, (side, &m.name));
                let b = node(uf, (ii, &t.name));
                uf.join(a, b);
            }
        }
    }
}

/// The member of bus `bus` that `m` (a member of another bus on the same bus subgraph or
/// chain) meets, as KiCad matches them: by position in a vector bus, by member name in a
/// group.
fn match_member<'a>(bus: &'a BusItem, m: &Member) -> Option<&'a Member> {
    if bus.vector {
        m.index
            .and_then(|i| bus.members.iter().find(|t| t.index == Some(i)))
    } else {
        bus.members.iter().find(|t| t.local == m.local)
    }
}

/// Names the member nets of buses as KiCad does: the bus subgraphs joined through sheet pins
/// and hierarchical labels (and global bus labels of one name) form a chain, the chain takes
/// the name of its best driver (a strong driver — hierarchical label or better — before a
/// sheet pin, then the higher priority, the shallower sheet, the alphabetically first name),
/// and a net that carries a member of a bus on its sheet is named after the matching member of
/// that chosen bus, with the chosen bus's sheet path. Returns `(instance, member net name)` →
/// net name.
fn bus_member_names(
    items: &[BusItem],
    subs: usize,
    display: &[String],
    depth: &[usize],
) -> HashMap<(usize, String), String> {
    let mut chain = UnionFind::default();
    for _ in 0..subs {
        chain.add();
    }
    let mut hier: HashMap<(usize, &str), usize> = HashMap::new();
    let mut global: HashMap<&str, usize> = HashMap::new();
    for item in items {
        match item.kind {
            BUS_HIER => {
                hier.insert((item.instance, &item.name), item.sub);
            }
            BUS_GLOBAL => {
                let g = *global.entry(&item.name).or_insert(item.sub);
                chain.join(item.sub, g);
            }
            _ => {}
        }
    }
    for item in items {
        if let Some(child) = item.child
            && let Some(&h) = hier.get(&(child, item.name.as_str()))
        {
            chain.join(item.sub, h);
        }
    }
    let full = |item: &BusItem| {
        if item.kind == BUS_GLOBAL {
            item.name.clone()
        } else {
            format!("{}{}", display[item.instance], item.name)
        }
    };
    let driver: HashMap<usize, &BusItem> = items
        .iter()
        .filter(|i| i.driver)
        .map(|i| (i.sub, i))
        .collect();
    // The best driver of each chain.
    let mut best: HashMap<usize, (&BusItem, String)> = HashMap::new();
    for d in driver.values() {
        let root = chain.find(d.sub);
        let name = full(d);
        let key = |i: &BusItem, n: &String| {
            (
                std::cmp::Reverse(i.kind >= BUS_HIER),
                std::cmp::Reverse(i.kind),
                depth[i.instance],
                n.clone(),
            )
        };
        let replace = best
            .get(&root)
            .is_none_or(|(b, bn)| key(d, &name) < key(b, bn));
        if replace {
            best.insert(root, (d, name));
        }
    }
    let mut out = HashMap::new();
    for item in items {
        // A sheet pin's members live in the child; only the subgraph's driver names nets on
        // this sheet.
        if item.kind == BUS_SHEET_PIN && !item.driver {
            continue;
        }
        let (Some((b, _)), Some(d)) = (best.get(&chain.find(item.sub)), driver.get(&item.sub))
        else {
            continue;
        };
        let path = if b.kind == BUS_GLOBAL {
            ""
        } else {
            display[b.instance].as_str()
        };
        for m in &item.members {
            if let Some(t) = match_member(d, m).and_then(|t| match_member(b, t)) {
                out.entry((item.instance, m.name.clone()))
                    .or_insert_with(|| format!("{path}{}", t.name));
            }
        }
    }
    out
}

/// Whether `c`, written before `{`, makes the brace KiCad text markup (subscript `_{…}`,
/// superscript `^{…}`, overbar `~{…}`) rather than a bus group.
fn is_markup(c: Option<char>) -> bool {
    matches!(c, Some('_' | '^' | '~'))
}

/// Expands a vector bus name such as `ADR[0..15]` into its members, as KiCad parses it: text
/// markup braces may wrap the name (`~{BE[0..3]}` → `~{BE0}`…) or the range (`D_{[1..2]}` →
/// `D1`, `D2`), a suffix of `+ - P N` follows the range, zero padding of the bounds is kept,
/// and a range with equal bounds is no vector.
fn bus_vector(name: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = name.chars().collect();
    let mut prefix = String::new();
    let mut nesting = 0i32;
    let mut wraps_name = false;
    let mut i = 0;
    loop {
        let c = *chars.get(i)?;
        match c {
            '{' if is_markup(i.checked_sub(1).map(|j| chars[j])) => {
                nesting += 1;
                prefix.push('{');
            }
            '{' | ' ' | ']' => return None,
            '}' => {
                nesting -= 1;
                prefix.push('}');
            }
            '[' => {
                if nesting > 0
                    && let Some(open) = prefix.rfind('{')
                    && open > 0
                    && is_markup(prefix[..open].chars().last())
                {
                    if open + 1 == prefix.len() {
                        // `D_{[1..2]}`: the markup decorates the indices only.
                        prefix.truncate(open - 1);
                    } else {
                        wraps_name = true;
                    }
                }
                break;
            }
            _ => prefix.push(c),
        }
        i += 1;
    }
    let rest: String = chars[i + 1..].iter().collect();
    let (range, tail) = rest.split_once(']')?;
    let (a, b) = range.split_once("..")?;
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    if !digits(a) || !digits(b) {
        return None;
    }
    let padded = (a.len() > 1 && a.starts_with('0')) || (b.len() > 1 && b.starts_with('0'));
    let width = a.len().max(b.len());
    let (a, b): (u64, u64) = (a.parse().ok()?, b.parse().ok()?);
    let mut suffix = String::new();
    for c in tail.chars() {
        match c {
            '}' => {
                nesting -= 1;
                if wraps_name {
                    suffix.push('}');
                }
            }
            '+' | '-' | 'P' | 'N' => suffix.push(c),
            _ => return None,
        }
    }
    let (lo, hi) = (a.min(b), a.max(b));
    if nesting != 0 || lo == hi || hi - lo > 1024 {
        return None;
    }
    Some(
        (lo..=hi)
            .map(|i| {
                if padded {
                    format!("{prefix}{i:0width$}{suffix}")
                } else {
                    format!("{prefix}{i}{suffix}")
                }
            })
            .collect(),
    )
}

/// Splits a group bus name `PREFIX{A B[0..3] C}` into its prefix and member texts. Text
/// markup braces (`I2C_{CAM}{SCL SDA}`, `{~{CS} CLK}`) belong to the prefix or the member;
/// the first other `{` opens the member list, and its closing `}` ends the group.
fn bus_group(name: &str) -> Option<(&str, Vec<&str>)> {
    let mut nesting = 0i32;
    let mut prev = None;
    let mut open = None;
    for (i, c) in name.char_indices() {
        match c {
            '{' if is_markup(prev) => nesting += 1,
            '{' => {
                open = Some(i);
                break;
            }
            '}' => nesting -= 1,
            ' ' | '[' | ']' => return None,
            _ => {}
        }
        prev = Some(c);
    }
    let open = open?;
    if nesting != 0 {
        return None;
    }
    let mut members = Vec::new();
    let mut start = open + 1;
    let mut prev = None;
    for (i, c) in name[open + 1..].char_indices() {
        let i = i + open + 1;
        match c {
            '{' if is_markup(prev) => nesting += 1,
            '{' => return None,
            '}' if nesting > 0 => nesting -= 1,
            '}' => {
                members.extend(Some(&name[start..i]).filter(|m| !m.is_empty()));
                return (!members.is_empty()).then_some((&name[..open], members));
            }
            ' ' | ',' => {
                members.extend(Some(&name[start..i]).filter(|m| !m.is_empty()));
                start = i + 1;
            }
            _ => {}
        }
        prev = Some(c);
    }
    None
}

/// The member nets a bus name carries, as KiCad expands them: a vector `D[0..7]` gives
/// `D0`…`D7`; a group `USB{DP DN}` gives `USB.DP`, `USB.DN` (an unnamed group `{DP DN}` no
/// prefix), each member itself a vector, a group or a bus alias; a bare alias name gives its
/// members. `None` for a plain net name.
#[cfg(test)]
fn bus_members<'a>(
    name: &str,
    alias: &dyn Fn(&str) -> Option<&'a [String]>,
) -> Option<Vec<String>> {
    let mut out = Vec::new();
    expand_bus(name, "", alias, 0, &mut out).then_some(out)
}

/// The members of a group bus (or bare alias) as `(local name, net name)` pairs: the local
/// name is the member without the group's prefix (`USB{DP DN}` → (`DP`, `USB.DP`)), which is
/// what KiCad matches when two group buses meet. `None` for a vector or a plain name.
fn group_members<'a>(
    name: &str,
    alias: &dyn Fn(&str) -> Option<&'a [String]>,
) -> Option<Vec<(String, String)>> {
    if bus_vector(name).is_some() {
        return None;
    }
    let (prefix, members) = match bus_group(name) {
        Some((prefix, members)) => (prefix, members),
        None => ("", vec![name]),
    };
    let mut local = Vec::new();
    for m in members {
        if !expand_bus(m, "", alias, 1, &mut local) && bus_group(name).is_none() {
            return None;
        }
    }
    Some(
        local
            .into_iter()
            .map(|l| {
                let full = if prefix.is_empty() {
                    l.clone()
                } else {
                    format!("{prefix}.{l}")
                };
                (l, full)
            })
            .collect(),
    )
}

/// Appends the members `name` expands to, each behind `prefix`; `false` when `name` is a plain
/// net name (then it is appended as is) or the expansion is too deep or too large.
fn expand_bus<'a>(
    name: &str,
    prefix: &str,
    alias: &dyn Fn(&str) -> Option<&'a [String]>,
    depth: usize,
    out: &mut Vec<String>,
) -> bool {
    if depth > 8 || out.len() > 4096 {
        return false;
    }
    if let Some(members) = bus_vector(name) {
        out.extend(members.into_iter().map(|m| format!("{prefix}{m}")));
    } else if let Some((group, members)) = bus_group(name) {
        let inner = if group.is_empty() {
            prefix.to_owned()
        } else {
            format!("{prefix}{group}.")
        };
        for m in members {
            expand_bus(m, &inner, alias, depth + 1, out);
        }
    } else if let Some(members) = alias(name) {
        for m in members {
            expand_bus(m, prefix, alias, depth + 1, out);
        }
    } else {
        out.push(format!("{prefix}{name}"));
        return false;
    }
    true
}

fn auto_name(
    schematic: &Schematic,
    instances: &[SheetInstance],
    pins: &[PinRef],
    format: SourceFormat,
    repeated: &HashSet<(usize, usize, &str)>,
) -> String {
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
    if format == SourceFormat::KiCad {
        // KiCad gives unique pin names precedence, then compares the full
        // candidates lexically. A repeated name needs its logical pin number.
        return pins
            .iter()
            .map(|p| {
                let (des, pin, sym, inst) = parts(p);
                let mut reference = des.to_owned();
                let unit = sym.unit_in(&inst.path);
                if (sym.unit_count > 1 || unit > 1) && (1..=26).contains(&unit) {
                    reference.push(char::from(b'A' + (unit - 1) as u8));
                }
                let named = !pin.name.is_empty() && pin.name != pin.number;
                let suffix =
                    !named || repeated.contains(&(p.instance, p.symbol, pin.name.as_str()));
                if named {
                    reference.push('-');
                    reference.push_str(&pin.name);
                }
                if suffix {
                    reference.push_str("-Pad");
                    reference.push_str(&pin.number);
                }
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
    if format == SourceFormat::Altium {
        format!("Net{r}_{n}")
    } else {
        format!("Net-({r}-Pad{n})")
    }
}

fn on_segment(p: Point, a: Point, b: Point) -> bool {
    if p == a || p == b {
        return false;
    }
    let cross = i128::from(b.x - a.x) * i128::from(p.y - a.y)
        - i128::from(b.y - a.y) * i128::from(p.x - a.x);
    cross == 0
        && p.x >= a.x.min(b.x)
        && p.x <= a.x.max(b.x)
        && p.y >= a.y.min(b.y)
        && p.y <= a.y.max(b.y)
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

#[derive(Default)]
struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn add(&mut self) -> usize {
        self.parent.push(self.parent.len());
        self.parent.len() - 1
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn join(&mut self, a: usize, b: usize) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra != rb {
            self.parent[ra.max(rb)] = ra.min(rb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_vectors() {
        let none = |_: &str| None;
        assert_eq!(bus_members("D[0..2]", &none).unwrap(), ["D0", "D1", "D2"]);
        assert!(bus_members("CLK", &none).is_none());
    }

    #[test]
    fn bus_groups_and_aliases() {
        // CX9: groups, prefixes, nested vectors and aliases, as KiCad expands them.
        let table: BTreeMap<String, Vec<String>> = [
            ("USB".to_owned(), vec!["D_P".to_owned(), "D_N".to_owned()]),
            (
                "PAIR".to_owned(),
                vec!["P".to_owned(), "N[0..1]".to_owned()],
            ),
        ]
        .into();
        let alias = |n: &str| table.get(n).map(Vec::as_slice);
        assert_eq!(
            bus_members("HDMI{CLK D[0..1]}", &alias).unwrap(),
            ["HDMI.CLK", "HDMI.D0", "HDMI.D1"]
        );
        assert_eq!(bus_members("{A, B}", &alias).unwrap(), ["A", "B"]);
        assert_eq!(bus_members("USB", &alias).unwrap(), ["D_P", "D_N"]);
        assert_eq!(
            bus_members("X{USB PAIR}", &alias).unwrap(),
            ["X.D_P", "X.D_N", "X.P", "X.N0", "X.N1"]
        );
        assert!(bus_members("X{", &alias).is_none());
    }

    #[test]
    fn text_markup_in_bus_names() {
        // KiCad text markup (`_{…}`, `^{…}`, `~{…}`) is part of a name, not a group.
        let none = |_: &str| None;
        assert_eq!(
            bus_members("I2C_{CAM}{SCL SDA}", &none).unwrap(),
            ["I2C_{CAM}.SCL", "I2C_{CAM}.SDA"]
        );
        assert_eq!(
            bus_members("SPI1{~{CS0} CLK}", &none).unwrap(),
            ["SPI1.~{CS0}", "SPI1.CLK"]
        );
        assert_eq!(
            bus_members("~{BE[0..1]}", &none).unwrap(),
            ["~{BE0}", "~{BE1}"]
        );
        assert_eq!(bus_members("D_{[1..2]}", &none).unwrap(), ["D1", "D2"]);
        assert_eq!(
            bus_members("I^{2}C[0..1]", &none).unwrap(),
            ["I^{2}C0", "I^{2}C1"]
        );
        assert_eq!(bus_members("TX[0..1]+", &none).unwrap(), ["TX0+", "TX1+"]);
        assert_eq!(
            bus_members("A[08..10]", &none).unwrap(),
            ["A08", "A09", "A10"]
        );
        // Plain names with markup, an equal range and an open group are no buses.
        assert!(bus_members("I2C_{CAM}.SCL", &none).is_none());
        assert!(bus_members("~{RST}", &none).is_none());
        assert!(bus_members("D[3..3]", &none).is_none());
        assert!(bus_members("X{A B", &none).is_none());
    }

    /// PV-NET-4: the grammar of bus names, one line per rule.
    #[test]
    fn bus_name_grammar() {
        let none = |_: &str| None;
        for (name, want) in [
            // A vector counts up whichever way its range is written.
            ("PA[6..4]", "PA4 PA5 PA6"),
            ("PA[4..6]", "PA4 PA5 PA6"),
            // A leading zero in either bound pads every index to the longer bound.
            ("Q[9..011]", "Q009 Q010 Q011"),
            ("Q[0..1]", "Q0 Q1"),
            // Signs after the range belong to every member.
            ("CLK[1..2]N", "CLK1N CLK2N"),
            ("CLK[1..2]-", "CLK1- CLK2-"),
            // Markup around the name and range, around the range alone, and before it.
            ("^{X[1..2]}", "^{X1} ^{X2}"),
            ("~{WE[1..2]N}", "~{WE1N} ~{WE2N}"),
            ("~{WE[1..2]}P", "~{WE1}P ~{WE2}P"),
            ("Y^{[3..4]}", "Y3 Y4"),
            ("~{Z}[3..4]", "~{Z}3 ~{Z}4"),
            // Groups: spaces or commas between members, empty members are dropped.
            ("I{SCK  WS,SD}", "I.SCK I.WS I.SD"),
            ("{SCK WS}", "SCK WS"),
            // Markup in a group's name and in its members.
            ("P^{1}{A B}", "P^{1}.A P^{1}.B"),
            ("G{~{A} B_{1}}", "G.~{A} G.B_{1}"),
            // A vector inside a group.
            ("M{D[0..1] CK}", "M.D0 M.D1 M.CK"),
        ] {
            let got = bus_members(name, &none).unwrap_or_default();
            let want: Vec<&str> = want.split(' ').collect();
            assert_eq!(got, want, "{name}");
        }
        for name in [
            // No range, or none that counts.
            "",
            "D[]",
            "D[1]",
            "D[1..]",
            "D[..2]",
            "D[a..b]",
            "D[1..2",
            "D1..2]",
            "D[-1..2]",
            "D[5..5]",
            "D[0..1025]",
            "D[0..99999999999999999999]",
            // Something else after the range.
            "D[0..1]x",
            "D[0..1] N",
            "D[0..1][0..1]",
            // A space or a plain brace in the name.
            "D A[0..1]",
            "D{A[0..1]",
            // Markup that does not close, or closes without opening.
            "~{D[0..1]",
            "D[0..1]}",
            // Groups without members, without an end, or with a bad name.
            "X{}",
            "X{ , }",
            "X{A",
            "X Y{A}",
            "X_{1{A B}",
            "X}{A B}",
            "X{A {B}}",
        ] {
            let got = bus_members(name, &none);
            assert!(got.is_none(), "{name}: {got:?}");
        }
        assert_eq!(bus_members("D[0..1024]", &none).unwrap().len(), 1025);
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["R10", "R2", "C1", "R1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["C1", "R1", "R2", "R10"]);
    }
}
