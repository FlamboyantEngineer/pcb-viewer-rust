//! Schematic connectivity: which pins share a net, across sheets and repeated sheet instances.

use std::collections::{BTreeMap, HashMap, HashSet};

use ecad_model::Point;
use ecad_model::schematic::{LabelKind, PinElectrical, Schematic, SheetInstance};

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
    /// Index into the symbol's pins.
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
    fn new(wires: &[ecad_model::schematic::Wire]) -> Self {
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
/// power pin, local label, hierarchical label), then the one on the shallowest sheet, then
/// the alphabetically first; unnamed nets get a generated `Net-(R1-Pad2)` name, prefixed by
/// the instance path when that name would repeat.
#[allow(clippy::too_many_lines)]
pub fn schematic_nets(schematic: &Schematic) -> Vec<SchNet> {
    let built;
    let instances: &[SheetInstance] = if schematic.instances.is_empty() {
        let mut copy = Schematic {
            sheets: Vec::new(),
            instances: Vec::new(),
        };
        copy.sheets.clone_from(&schematic.sheets);
        copy.build_instances();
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
    let mut local_names: HashMap<(usize, String), usize> = HashMap::new();
    // Hierarchical labels by (instance, name), and sheet pins by (child instance, name).
    let mut hier_labels: HashMap<(usize, String), usize> = HashMap::new();
    let mut sheet_pins: Vec<((usize, String), usize)> = Vec::new();
    let mut pin_nodes: Vec<(PinRef, usize)> = Vec::new();
    let mut wire_nodes: Vec<((usize, usize), usize)> = Vec::new();
    let mut label_nodes: Vec<((usize, usize), usize)> = Vec::new();
    // Names attached to nodes, with a priority (lower wins) and the instance depth.
    let mut names: Vec<(usize, u8, usize, String)> = Vec::new();

    for (ii, inst) in instances.iter().enumerate() {
        let sheet = &schematic.sheets[inst.sheet];
        let mut points: HashMap<Point, usize> = HashMap::new();
        let mut node_at =
            |uf: &mut UnionFind, p: Point| *points.entry(p).or_insert_with(|| uf.add());
        let segments = Segments::new(&sheet.wires);
        // Every wire vertex is a node; consecutive vertices join.
        let mut wired: HashSet<Point> = HashSet::new();
        for (wi, w) in sheet.wires.iter().enumerate() {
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
        for j in &sheet.junctions {
            anchor(&mut uf, j.position);
        }
        for w in &sheet.wires {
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
            .collect();
        let no_connects: HashSet<Point> = sheet.no_connects.iter().copied().collect();
        let mut pins_at: HashMap<Point, usize> = HashMap::new();
        for sym in &sheet.symbols {
            for pin in &sym.pins {
                *pins_at.entry(pin.position).or_default() += 1;
            }
        }
        for (si, sym) in sheet.symbols.iter().enumerate() {
            for (pi, pin) in sym.pins.iter().enumerate() {
                let at = pin.position;
                let alone = !touches_wire(at) && !labelled.contains(&at);
                // Pins stacked under a no-connect marker with nothing else there stay apart:
                // KiCad gives each its own `unconnected-(…)` net.
                let n = if alone && no_connects.contains(&at) {
                    uf.add()
                } else {
                    anchor(&mut uf, at)
                };
                pin_nodes.push((
                    PinRef {
                        instance: ii,
                        symbol: si,
                        pin: pi,
                    },
                    n,
                ));
                // A hidden power-input pin of an ordinary symbol joins the global net named
                // after the pin, unless something is wired to it (KiCad then leaves it to
                // that wiring). Power symbols name their net by a label instead.
                if !sym.power
                    && pin.hidden
                    && pin.electrical == PinElectrical::PowerIn
                    && !pin.name.is_empty()
                    && alone
                    && pins_at.get(&at).copied().unwrap_or(0) <= 1
                {
                    let g = *global_names
                        .entry(pin.name.clone())
                        .or_insert_with(|| uf.add());
                    uf.join(n, g);
                    names.push((n, 1, 0, pin.name.clone()));
                }
            }
        }
        for (li, l) in sheet.labels.iter().enumerate() {
            let n = anchor(&mut uf, l.text.position);
            label_nodes.push(((ii, li), n));
            let name = l.text.text.clone();
            if name.is_empty() {
                continue;
            }
            match l.kind {
                LabelKind::Global | LabelKind::Power => {
                    let g = *global_names.entry(name.clone()).or_insert_with(|| uf.add());
                    uf.join(n, g);
                    // A global label outranks a power name.
                    let prio = u8::from(l.kind != LabelKind::Global);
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
                    names.push((n, 3, depth[ii], format!("{}{name}", display[ii])));
                }
                LabelKind::Local => {
                    let h = *local_names
                        .entry((ii, name.clone()))
                        .or_insert_with(|| uf.add());
                    uf.join(n, h);
                    names.push((n, 2, depth[ii], format!("{}{name}", display[ii])));
                }
                LabelKind::SheetPin | LabelKind::Directive => {}
            }
        }
        // Sheet pins: connect to the child instance placed by that sheet symbol.
        for (si, s) in sheet.sheet_symbols.iter().enumerate() {
            let child = instances
                .iter()
                .position(|c| c.parent == Some(ii) && c.symbol == Some(si));
            for p in &s.pins {
                let n = anchor(&mut uf, p.text.position);
                if let Some(child) = child {
                    sheet_pins.push(((child, p.text.text.clone()), n));
                }
            }
        }
        // Buses: vector names joined by one bus wire alias each other member by member.
        bus_aliases(sheet, ii, &mut uf, &mut local_names);
        // A label naming one member of a group bus (`USB.D_P`) joins by name like any local
        // label; the group itself matters across sheet pins, below.
    }
    for (key, n) in sheet_pins {
        if let Some(&h) = hier_labels.get(&key) {
            uf.join(n, h);
        }
        // A bus pin carries members (`D[0..7]` → `D0`…`D7`, `USB{D_P D_N}` → `USB.D_P`,
        // `USB.D_N`, an alias → its members): join the members' labels on both sides and
        // offer the parent's name for each member, as KiCad names it on the upper sheet.
        let (child, name) = key;
        let Some(parent) = instances[child].parent else {
            continue;
        };
        let aliases = Aliases {
            sheets: &schematic.sheets,
            own: instances[parent].sheet,
        };
        if let Some(members) = bus_members(&name, &|a| aliases.get(a)) {
            for m in members {
                let a = *local_names
                    .entry((child, m.clone()))
                    .or_insert_with(|| uf.add());
                let b = *local_names
                    .entry((parent, m.clone()))
                    .or_insert_with(|| uf.add());
                uf.join(a, b);
                names.push((b, 2, depth[parent], format!("{}{m}", display[parent])));
            }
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
    let mut nets: Vec<SchNet> = groups
        .into_iter()
        .map(|(root, mut pins)| {
            pins.sort_unstable();
            let (named, name) = match best.get(&root) {
                Some((_, _, n)) => (true, n.clone()),
                None => (false, auto_name(schematic, instances, &pins)),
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
    // Unconnected single pins are not nets, unless a label names them.
    nets.retain(|n| n.named || n.pins.len() > 1);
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
    nets.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    nets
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
pub fn label_targets(
    schematic: &Schematic,
    instance: usize,
    label: LabelRef,
) -> Vec<(usize, LabelRef)> {
    let Some(inst) = schematic.instances.get(instance) else {
        return Vec::new();
    };
    let sheet = &schematic.sheets[inst.sheet];
    let mut out = Vec::new();
    match label {
        LabelRef::Label { label } => {
            let Some(l) = sheet.labels.get(label) else {
                return out;
            };
            let name = &l.text.text;
            match l.kind {
                LabelKind::Hierarchical => {
                    if let (Some(parent), Some(sym)) = (inst.parent, inst.symbol) {
                        let ps = &schematic.sheets[schematic.instances[parent].sheet];
                        if let Some(ss) = ps.sheet_symbols.get(sym) {
                            for (pi, p) in ss.pins.iter().enumerate() {
                                if &p.text.text == name {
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
                }
                LabelKind::Global | LabelKind::Power | LabelKind::Local => {
                    for (ii, other) in schematic.instances.iter().enumerate() {
                        if l.kind == LabelKind::Local && ii != instance {
                            continue;
                        }
                        for (li, ol) in schematic.sheets[other.sheet].labels.iter().enumerate() {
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
            if let Some(child) = schematic
                .instances
                .iter()
                .position(|c| c.parent == Some(instance) && c.symbol == Some(si))
            {
                for (li, l) in schematic.sheets[schematic.instances[child].sheet]
                    .labels
                    .iter()
                    .enumerate()
                {
                    if l.kind == LabelKind::Hierarchical && l.text.text == p.text.text {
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
    schematic
        .instances
        .iter()
        .position(|c| c.parent == Some(instance) && c.symbol == Some(sheet))
}

/// Joins the members of vector names that share one connected bus in `sheet`, by position:
/// `DQ[0..31]` and `DPC[0..31]` on one bus make `DQ0` and `DPC0` the same net.
fn bus_aliases(
    sheet: &ecad_model::schematic::Sheet,
    ii: usize,
    uf: &mut UnionFind,
    local_names: &mut HashMap<(usize, String), usize>,
) {
    if sheet.buses.is_empty() {
        return;
    }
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
    // Vector names touching the bus.
    let mut named: Vec<(Point, &str)> = sheet
        .labels
        .iter()
        .map(|l| (l.text.position, l.text.text.as_str()))
        .collect();
    named.extend(sheet.sheet_symbols.iter().flat_map(|s| {
        s.pins
            .iter()
            .map(|p| (p.text.position, p.text.text.as_str()))
    }));
    let mut groups: BTreeMap<usize, Vec<Vec<String>>> = BTreeMap::new();
    for (p, name) in named {
        let Some(members) = bus_vector(name) else {
            continue;
        };
        let hit = points.get(&p).copied().or_else(|| {
            segments
                .iter()
                .find(|&&(a, b)| on_segment(p, a, b))
                .and_then(|(a, _)| points.get(a).copied())
        });
        if let Some(n) = hit {
            groups.entry(bus.find(n)).or_default().push(members);
        }
    }
    for vectors in groups.values() {
        let Some(first) = vectors.first() else {
            continue;
        };
        for other in &vectors[1..] {
            for (m1, m2) in first.iter().zip(other) {
                if m1 == m2 {
                    continue;
                }
                let a = *local_names
                    .entry((ii, m1.clone()))
                    .or_insert_with(|| uf.add());
                let b = *local_names
                    .entry((ii, m2.clone()))
                    .or_insert_with(|| uf.add());
                uf.join(a, b);
            }
        }
    }
}

/// Expands a vector bus name such as `ADR[0..15]` into its members.
fn bus_vector(name: &str) -> Option<Vec<String>> {
    let (prefix, rest) = name.split_once('[')?;
    let (range, tail) = rest.split_once(']')?;
    if !tail.is_empty() || prefix.contains(['{', '}']) {
        return None;
    }
    let (a, b) = range.split_once("..")?;
    let (a, b): (u32, u32) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    let (lo, hi) = (a.min(b), a.max(b));
    if hi - lo > 1024 {
        return None;
    }
    Some((lo..=hi).map(|i| format!("{prefix}{i}")).collect())
}

/// Splits a group bus name `PREFIX{A B[0..3] C}` into its prefix and member texts.
fn bus_group(name: &str) -> Option<(&str, Vec<&str>)> {
    let open = name.find('{')?;
    let inner = name[open + 1..].strip_suffix('}')?;
    let members: Vec<&str> = inner
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|m| !m.is_empty())
        .collect();
    (!members.is_empty()).then_some((&name[..open], members))
}

/// The member nets a bus name carries, as KiCad expands them: a vector `D[0..7]` gives
/// `D0`…`D7`; a group `USB{DP DN}` gives `USB.DP`, `USB.DN` (an unnamed group `{DP DN}` no
/// prefix), each member itself a vector, a group or a bus alias; a bare alias name gives its
/// members. `None` for a plain net name.
fn bus_members<'a>(
    name: &str,
    alias: &dyn Fn(&str) -> Option<&'a [String]>,
) -> Option<Vec<String>> {
    fn expand<'a>(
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
                expand(m, &inner, alias, depth + 1, out);
            }
        } else if let Some(members) = alias(name) {
            for m in members {
                expand(m, prefix, alias, depth + 1, out);
            }
        } else {
            out.push(format!("{prefix}{name}"));
            return false;
        }
        true
    }
    let mut out = Vec::new();
    expand(name, "", alias, 0, &mut out).then_some(out)
}

fn auto_name(schematic: &Schematic, instances: &[SheetInstance], pins: &[PinRef]) -> String {
    let label = |p: &PinRef| {
        let inst = &instances[p.instance];
        let sym = &schematic.sheets[inst.sheet].symbols[p.symbol];
        (
            sym.designator_in(&inst.path).to_owned(),
            sym.pins[p.pin].number.clone(),
        )
    };
    let mut all: Vec<(String, String)> = pins.iter().map(label).collect();
    all.sort_by(|a, b| natural_cmp(&a.0, &b.0).then_with(|| natural_cmp(&a.1, &b.1)));
    let (r, n) = all.into_iter().next().unwrap_or_default();
    format!("Net-({r}-Pad{n})")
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
    fn natural_order() {
        let mut v = vec!["R10", "R2", "C1", "R1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["C1", "R1", "R2", "R10"]);
    }
}
