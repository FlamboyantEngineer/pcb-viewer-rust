//! Schematic connectivity: which pins share a net, across sheets and repeated sheet instances.

use std::collections::{BTreeMap, HashMap};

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

/// Computes nets for every sheet instance. Builds the instance list first when it is empty.
pub fn schematic_nets(schematic: &Schematic) -> Vec<SchNet> {
    let built;
    let instances: &[SheetInstance] = if schematic.instances.is_empty() {
        let mut copy = schematic.clone();
        copy.build_instances();
        built = copy.instances;
        &built
    } else {
        &schematic.instances
    };
    // Display paths use sheet names, as the source tools print them: `/child/grandchild/`.
    let mut display: Vec<String> = Vec::with_capacity(instances.len());
    for inst in instances {
        let d = match inst.parent {
            Some(p) => format!("{}{}/", display[p], inst.name),
            None if inst.path == "/" => "/".to_owned(),
            None => format!("/{}/", inst.name),
        };
        display.push(d);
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
    // Names attached to nodes, with a priority: lower wins.
    let mut names: Vec<(usize, u8, String)> = Vec::new();

    for (ii, inst) in instances.iter().enumerate() {
        let sheet = &schematic.sheets[inst.sheet];
        let mut points: HashMap<Point, usize> = HashMap::new();
        let mut node_at =
            |uf: &mut UnionFind, p: Point| *points.entry(p).or_insert_with(|| uf.add());
        let segments: Vec<(Point, Point)> = sheet
            .wires
            .iter()
            .flat_map(|w| w.points.windows(2).map(|s| (s[0], s[1])))
            .collect();
        // Every wire vertex is a node; consecutive vertices join.
        for (wi, w) in sheet.wires.iter().enumerate() {
            for s in w.points.windows(2) {
                let a = node_at(&mut uf, s[0]);
                let b = node_at(&mut uf, s[1]);
                uf.join(a, b);
            }
            if let Some(p) = w.points.first() {
                wire_nodes.push(((ii, wi), node_at(&mut uf, *p)));
            }
        }
        let mut anchor = |uf: &mut UnionFind, p: Point| {
            let n = node_at(uf, p);
            // An anchor on the inside of a segment joins that segment.
            for &(a, b) in &segments {
                if on_segment(p, a, b) {
                    let na = node_at(uf, a);
                    uf.join(n, na);
                }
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
        for (si, sym) in sheet.symbols.iter().enumerate() {
            for (pi, pin) in sym.pins.iter().enumerate() {
                let n = anchor(&mut uf, pin.position);
                pin_nodes.push((
                    PinRef {
                        instance: ii,
                        symbol: si,
                        pin: pi,
                    },
                    n,
                ));
                // Hidden power pins join the net named after the pin.
                // Power symbols name their net by value instead (a label at the pin).
                let power_symbol = sym.properties.get("power").is_some_and(|v| v == "yes");
                if !power_symbol
                    && pin.hidden
                    && pin.electrical == PinElectrical::PowerIn
                    && !pin.name.is_empty()
                {
                    let g = *global_names
                        .entry(pin.name.clone())
                        .or_insert_with(|| uf.add());
                    uf.join(n, g);
                    names.push((n, 1, pin.name.clone()));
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
                    names.push((n, 0, name));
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
                    names.push((n, 3, format!("{}{name}", display[ii])));
                }
                LabelKind::Local => {
                    let h = *local_names
                        .entry((ii, name.clone()))
                        .or_insert_with(|| uf.add());
                    uf.join(n, h);
                    names.push((n, 2, format!("{}{name}", display[ii])));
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
    }
    for (key, n) in sheet_pins {
        if let Some(&h) = hier_labels.get(&key) {
            uf.join(n, h);
        }
        // A bus pin `D[0..7]` carries members `D0`…`D7`: join the members' labels on both sides.
        let (child, name) = key;
        if let (Some(parent), Some(members)) = (instances[child].parent, bus_members(&name)) {
            for m in members {
                let a = *local_names
                    .entry((child, m.clone()))
                    .or_insert_with(|| uf.add());
                let b = *local_names.entry((parent, m)).or_insert_with(|| uf.add());
                uf.join(a, b);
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
    let mut best: HashMap<usize, (u8, String)> = HashMap::new();
    for (n, prio, name) in names {
        let root = uf.find(n);
        let e = best.entry(root).or_insert((u8::MAX, String::new()));
        if (prio, &name) < (e.0, &e.1) {
            *e = (prio, name);
        }
    }
    let mut nets: Vec<SchNet> = groups
        .into_iter()
        .map(|(root, mut pins)| {
            pins.sort_unstable();
            let (named, name) = match best.get(&root) {
                Some((_, n)) => (true, n.clone()),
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
        let Some(members) = bus_members(name) else {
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
fn bus_members(name: &str) -> Option<Vec<String>> {
    let (prefix, rest) = name.split_once('[')?;
    let (range, tail) = rest.split_once(']')?;
    if !tail.is_empty() {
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
        assert_eq!(bus_members("D[0..2]").unwrap(), ["D0", "D1", "D2"]);
        assert!(bus_members("CLK").is_none());
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["R10", "R2", "C1", "R1"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["C1", "R1", "R2", "R10"]);
    }
}
