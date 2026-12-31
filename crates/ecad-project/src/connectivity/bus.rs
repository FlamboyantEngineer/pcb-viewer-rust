//! Buses: the grammar of their names, which members meet, and what they call the nets.

use std::cmp::Reverse;
use std::rc::Rc;

use super::segments::{Lines, wholly_masked};
use super::{HashMap, HashSet, LabelKind, LabelRef, Point, Sets, Sheet, Wire, cmp_joined};

/// Driver strength of a bus item, in KiCad's order (higher wins); hierarchical labels and
/// above are strong drivers.
const BUS_SHEET_PIN: u8 = 2;
const BUS_HIER: u8 = 3;
const BUS_LOCAL: u8 = 4;
const BUS_GLOBAL: u8 = 7;

/// One member net of a bus name.
#[derive(Debug, Clone)]
struct Member {
    /// The member name without the group's prefix (`DP` in `USB{DP DN}`).
    local: String,
    /// The member's net name without the sheet path (`USB.DP`).
    name: String,
}

/// The members of a bus name. Those of a vector are matched by position whatever its range
/// (`F_IO[8..15]` meets `F_IO[0..7]` as `F_IO8` ↔ `F_IO0`), those of a group or alias by
/// their local name.
#[derive(Debug)]
struct Bus {
    vector: bool,
    members: Vec<Member>,
    by_local: HashMap<String, usize>,
    /// The different net names it carries.
    names: HashSet<String>,
}

impl Bus {
    fn new(vector: bool, members: Vec<Member>) -> Self {
        let mut by_local = HashMap::new();
        for (i, m) in members.iter().enumerate() {
            by_local.entry(m.local.clone()).or_insert(i);
        }
        Self {
            vector,
            by_local,
            names: members.iter().map(|m| m.name.clone()).collect(),
            members,
        }
    }

    /// The position of the member that member `i` of `other` meets.
    fn meets(&self, other: &Bus, i: usize) -> Option<usize> {
        if self.vector && other.vector {
            (i < self.members.len()).then_some(i)
        } else {
            self.by_local.get(&other.members[i].local).copied()
        }
    }
}

/// A hierarchical label by its instance and name.
type Port<'a> = (usize, &'a str);

/// A bus label or bus sheet pin in one sheet instance.
#[derive(Debug)]
struct BusItem<'a> {
    instance: usize,
    /// `BUS_SHEET_PIN` … `BUS_GLOBAL`.
    kind: u8,
    name: &'a str,
    /// The bus subgraph it sits on (unique across instances).
    sub: usize,
    /// For a sheet pin, the child instance it leads into and the port it meets there.
    child: Option<Port<'a>>,
    bus: Rc<Bus>,
    /// The net node of each member on this bus subgraph.
    nodes: Vec<usize>,
    /// Whether it drives its subgraph (names the bus there).
    driver: bool,
}

/// What the buses of one sheet instance need from the rest of the sheet.
pub(super) struct Place<'s, 'a> {
    pub(super) sheet: &'a Sheet,
    /// Index of the sheet and of its instance.
    pub(super) own: usize,
    pub(super) instance: usize,
    /// The instance and the port spellings behind each sheet symbol.
    pub(super) children: &'s [Option<usize>],
    pub(super) ports: &'s [HashMap<&'a str, &'a str>],
    pub(super) masked: &'s dyn Fn(Point) -> bool,
    /// Supplies confined to this sheet.
    pub(super) local_supplies: &'s HashSet<&'a str>,
    /// Whether ports name nets like any global label.
    pub(super) ports_name_nets: bool,
    /// The net nodes of the wires, labels and pins at a point.
    pub(super) lines: &'s Lines,
}

/// The name nodes of the whole design.
pub(super) struct NameNodes<'s> {
    pub(super) local: &'s mut HashMap<(usize, String), usize>,
    pub(super) global: &'s mut HashMap<String, usize>,
    pub(super) named_globals: &'s mut HashSet<String>,
}

/// For (instance, member net name): the instance whose sheet path goes in front, none for a
/// global name, and the name.
pub(super) type MemberNames = HashMap<(usize, String), (Option<usize>, String)>;

/// A member of an item, best first: (rank of the item, item, member).
type Found = (usize, usize, usize);

/// All labels on one bus share the same list of member nodes.
#[derive(Default)]
pub(super) struct NotedBus {
    pub(super) labels: Vec<(usize, LabelRef)>,
    pub(super) nodes: Vec<usize>,
}

/// The buses of all sheet instances.
pub(super) struct Buses<'a> {
    sheets: &'a [Sheet],
    /// The first definition of each alias on any sheet (KiCad keeps one table per project in
    /// recent versions). A sheet's own definitions come before these.
    aliases: HashMap<&'a str, &'a [String]>,
    /// Names already expanded, by sheet; `None` for plain net names.
    known: HashMap<(usize, &'a str), Option<Rc<Bus>>>,
    items: Vec<BusItem<'a>>,
    subs: usize,
    /// Members of a bus without a label that meet a plain label of their name, as
    /// (item, member).
    taps: Vec<(usize, usize)>,
    /// Labels, directives and sheet pins with properties of their own on a bus, as (instance, label, bus subgraph).
    noted: Vec<(usize, LabelRef, usize)>,
    /// Members that may still be placed.
    budget: usize,
    /// Whether a limit left members out.
    pub(super) cut: bool,
}

impl<'a> Buses<'a> {
    pub(super) fn new(sheets: &'a [Sheet]) -> Self {
        let mut aliases = HashMap::new();
        for (name, members) in sheets.iter().flat_map(|s| &s.bus_aliases) {
            aliases.entry(name.as_str()).or_insert(members.as_slice());
        }
        Self {
            sheets,
            aliases,
            known: HashMap::new(),
            items: Vec::new(),
            subs: 0,
            taps: Vec::new(),
            noted: Vec::new(),
            budget: MAX_PLACED_MEMBERS,
            cut: false,
        }
    }

    /// The members of `name` on sheet `own`; `None` for a plain net name.
    fn bus(&mut self, own: usize, name: &'a str) -> Option<Rc<Bus>> {
        if let Some(known) = self.known.get(&(own, name)) {
            return known.clone();
        }
        let aliases = &self.aliases;
        let own_aliases = &self.sheets[own].bus_aliases;
        let alias = |n: &str| {
            own_aliases
                .get(n)
                .map(Vec::as_slice)
                .or_else(|| aliases.get(n).copied())
        };
        let bus = bus_member_list(name, &alias, &mut self.cut).map(Rc::new);
        self.known.insert((own, name), bus.clone());
        bus
    }

    /// Finds the bus labels and bus sheet pins of one sheet instance and the bus subgraphs
    /// they sit on (connected bus wires; labels of one name on a sheet meet as KiCad merges
    /// them by name). Each subgraph has its own nodes for its members, so names on it meet by
    /// position or member name (`DQ[0..31]` and `DPC[0..31]` on one bus make `DQ0` and `DPC0`
    /// the same net) and two buses meet only through labels, never because their sheet pins
    /// read the same.
    pub(super) fn add_sheet(
        &mut self,
        place: &Place<'_, 'a>,
        names: &mut NameNodes<'_>,
        uf: &mut Sets,
    ) {
        let (sheet, ii, masked) = (place.sheet, place.instance, place.masked);
        // Bus names on the sheet: labels and sheet pins.
        let mut named: Vec<(Point, &'a str, u8, Option<Port<'a>>)> = Vec::new();
        // Places in `named` of the sheet pins with properties of their own.
        let mut stated: HashMap<usize, LabelRef> = HashMap::new();
        for l in sheet.labels.iter().filter(|l| l.harness_type().is_none()) {
            let name = l.text.text.as_str();
            let kind = match l.kind {
                LabelKind::Power if place.local_supplies.contains(name) => BUS_LOCAL,
                LabelKind::Global | LabelKind::Power => BUS_GLOBAL,
                LabelKind::Local => BUS_LOCAL,
                LabelKind::Hierarchical => BUS_HIER,
                LabelKind::SheetPin | LabelKind::Directive => continue,
            };
            named.push((l.text.position, name, kind, None));
        }
        let children = place.children.iter().zip(place.ports);
        for (si, (s, (child, ports))) in sheet.sheet_symbols.iter().zip(children).enumerate() {
            let pins = s.pins.iter().enumerate();
            for (pi, p) in pins.filter(|(_, p)| p.harness_type().is_none()) {
                let name = p.text.text.as_str();
                if !p.custom.is_empty() {
                    stated.insert(named.len(), LabelRef::SheetPin { sheet: si, pin: pi });
                }
                let child = child.map(|c| (c, ports.get(name).copied().unwrap_or(name)));
                named.push((p.text.position, name, BUS_SHEET_PIN, child));
            }
        }
        let first = self.items.len();
        let mut at: Vec<Point> = Vec::new();
        let mut entries: Vec<(LabelRef, usize)> = Vec::new();
        for (slot, (p, name, kind, child)) in named.into_iter().enumerate() {
            let Some(bus) = self.bus(place.own, name) else {
                continue;
            };
            if masked(p) {
                continue;
            }
            let Some(left) = self.budget.checked_sub(bus.members.len()) else {
                self.cut = true;
                continue;
            };
            self.budget = left;
            if let Some(&entry) = stated.get(&slot) {
                entries.push((entry, at.len()));
            }
            at.push(p);
            self.items.push(BusItem {
                instance: ii,
                kind,
                name,
                sub: 0,
                child,
                bus,
                nodes: Vec::new(),
                driver: false,
            });
        }
        let items = &mut self.items[first..];
        if items.is_empty() {
            return;
        }
        let mut lines = BusLines::new(sheet, masked);
        // Subgraphs: items on one connected bus, and labels of one name.
        let mut subs = Sets::new(items.len());
        let mut by_root: HashMap<usize, usize> = HashMap::new();
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            if let Some(root) = lines.at(at[i]) {
                let j = *by_root.entry(root).or_insert(i);
                subs.join(i, j);
            }
            if item.kind != BUS_SHEET_PIN {
                let j = *by_name.entry(item.name).or_insert(i);
                subs.join(i, j);
            }
        }
        for (i, item) in items.iter_mut().enumerate() {
            item.sub = self.subs + subs.find(i);
        }
        for (li, l) in sheet.labels.iter().enumerate() {
            if l.custom.is_empty() || masked(l.text.position) {
                continue;
            }
            let wired = lines
                .at(l.text.position)
                .and_then(|root| by_root.get(&root));
            let on = match l.kind {
                LabelKind::Directive => wired,
                _ => by_name.get(l.text.text.as_str()).or(wired),
            };
            if let Some(&i) = on {
                let label = LabelRef::Label { label: li };
                self.noted.push((ii, label, items[i].sub));
            }
        }
        let entries = entries.into_iter();
        self.noted
            .extend(entries.map(|(entry, i)| (ii, entry, items[i].sub)));
        self.subs += items.len();
        let mut of_sub: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            of_sub.entry(item.sub).or_default().push(i);
        }
        for group in of_sub.values() {
            if let Some(d) = driver(items, group) {
                items[d].driver = true;
            }
        }
        // The nodes of the members, by position on a vector and by local name on a group. A
        // vector and a group on one bus meet by name.
        for group in of_sub.values() {
            let mut by_position: Vec<usize> = Vec::new();
            let mut by_local: HashMap<&str, usize> = HashMap::new();
            let buses: Vec<Rc<Bus>> = group.iter().map(|&i| items[i].bus.clone()).collect();
            for (&i, bus) in group.iter().zip(&buses).filter(|(_, b)| !b.vector) {
                items[i].nodes = bus
                    .members
                    .iter()
                    .map(|m| *by_local.entry(&m.local).or_insert_with(|| uf.add()))
                    .collect();
            }
            for (&i, bus) in group.iter().zip(&buses).filter(|(_, b)| b.vector) {
                for (k, m) in bus.members.iter().enumerate() {
                    if k == by_position.len() {
                        by_position.push(uf.add());
                    }
                    if let Some(&n) = by_local.get(m.local.as_str()) {
                        uf.join(by_position[k], n);
                    }
                }
                items[i].nodes = by_position[..bus.members.len()].to_vec();
            }
        }
        // A label's members are net names of its sheet, or of the design when it is global.
        let mut labelled: HashSet<&str> = HashSet::new();
        for item in items.iter().filter(|i| i.kind != BUS_SHEET_PIN) {
            for (m, &n) in item.bus.members.iter().zip(&item.nodes) {
                labelled.insert(&m.name);
                let l = *names
                    .local
                    .entry((ii, m.name.clone()))
                    .or_insert_with(|| uf.add());
                uf.join(n, l);
                if item.kind == BUS_GLOBAL {
                    let g = *names
                        .global
                        .entry(m.name.clone())
                        .or_insert_with(|| uf.add());
                    uf.join(n, g);
                }
            }
        }
        // As with single labels, only ports can connect without naming nets.
        for l in &sheet.labels {
            let port = l.kind == LabelKind::Global && l.shape != super::LabelShape::None;
            let global = matches!(l.kind, LabelKind::Global | LabelKind::Power)
                && !place.local_supplies.contains(l.text.text.as_str());
            if global
                && (!port || place.ports_name_nets)
                && !masked(l.text.position)
                && let Some(Some(bus)) = self.known.get(&(place.own, l.text.text.as_str()))
            {
                names.named_globals.extend(bus.names.iter().cloned());
            }
        }
        // A bus that only sheet pins name gives its members to the plain labels of its
        // breakouts. When a name is on several buses, the drawing decides which one is meant.
        let mut owners: HashMap<&str, Vec<(usize, usize)>> = HashMap::new();
        for group in of_sub.values() {
            if group.iter().any(|&i| items[i].kind != BUS_SHEET_PIN) {
                continue;
            }
            let mut order = group.clone();
            order.sort_by_key(|&i| (!items[i].driver, items[i].name));
            let mut seen: HashSet<&str> = HashSet::new();
            for i in order {
                for (k, m) in items[i].bus.members.iter().enumerate() {
                    if seen.insert(&m.name) {
                        owners.entry(&m.name).or_default().push((i, k));
                    }
                }
            }
        }
        let mut contacts: Option<HashSet<(usize, usize)>> = None;
        let mut joins: Vec<(usize, usize, usize)> = Vec::new();
        for (name, owners) in owners {
            let Some(&label) = names.local.get(&(ii, name.to_owned())) else {
                continue;
            };
            if owners.len() == 1 && !labelled.contains(name) {
                joins.extend(owners.iter().map(|&(i, k)| (label, i, k)));
                continue;
            }
            let contacts = contacts.get_or_insert_with(|| {
                let mut found = HashSet::new();
                for (bus, wire) in breakouts(sheet, masked) {
                    if let Some(root) = lines.at(bus)
                        && let Some(&i) = by_root.get(&root)
                    {
                        let sub = items[i].sub;
                        found.extend(
                            place
                                .lines
                                .nodes_at(wire)
                                .into_iter()
                                .map(|n| (sub, uf.find(n))),
                        );
                    }
                }
                found
            });
            let root = uf.find(label);
            joins.extend(
                owners
                    .iter()
                    .filter(|&&(i, _)| contacts.contains(&(items[i].sub, root)))
                    .map(|&(i, k)| (label, i, k)),
            );
        }
        for (label, i, k) in joins {
            uf.join(label, items[i].nodes[k]);
            self.taps.push((first + i, k));
        }
    }

    /// Only a bus with an annotated label, directive or sheet pin needs its member nodes again.
    pub(super) fn noted(&self) -> impl Iterator<Item = NotedBus> {
        let mut buses = HashMap::<usize, NotedBus>::new();
        for &(instance, label, sub) in &self.noted {
            buses.entry(sub).or_default().labels.push((instance, label));
        }
        if !buses.is_empty() {
            for item in &self.items {
                if let Some(bus) = buses.get_mut(&item.sub) {
                    bus.nodes.extend_from_slice(&item.nodes);
                }
            }
        }
        buses.into_values()
    }

    /// The first hierarchical bus label of each name in each instance.
    fn ports(&self) -> HashMap<Port<'a>, usize> {
        let mut out = HashMap::new();
        for (i, item) in self.items.iter().enumerate() {
            if item.kind == BUS_HIER {
                out.entry((item.instance, item.name)).or_insert(i);
            }
        }
        out
    }

    /// Joins the members of each sheet pin to those of the hierarchical label it meets.
    pub(super) fn connect(&self, uf: &mut Sets) {
        let ports = self.ports();
        for item in &self.items {
            let Some(&port) = item.child.and_then(|key| ports.get(&key)) else {
                continue;
            };
            let port = &self.items[port];
            for (i, &n) in item.nodes.iter().enumerate() {
                if let Some(k) = port.bus.meets(&item.bus, i) {
                    uf.join(n, port.nodes[k]);
                }
            }
        }
    }

    /// Names the member nets of buses as KiCad does: the bus subgraphs joined through sheet
    /// pins and hierarchical labels (and global bus labels of one name) form a chain, and a
    /// net that carries a member of a bus on its sheet is named after the matching member of
    /// the chain's best driver (the higher priority, the shallower sheet, the alphabetically
    /// first name), with the sheet path of that driver. A member the best driver does not
    /// carry takes its name from the next bus that does.
    ///
    /// Only the `wanted` names are returned, given as (instance, member net name).
    pub(super) fn member_names(
        &self,
        wanted: &HashSet<(usize, &str)>,
        display: &[String],
        depth: &[usize],
    ) -> MemberNames {
        let mut out = MemberNames::new();
        if wanted.is_empty() || self.items.is_empty() {
            return out;
        }
        let mut chain = Sets::new(self.subs);
        let ports = self.ports();
        let mut global: HashMap<&str, usize> = HashMap::new();
        for item in &self.items {
            if item.kind == BUS_GLOBAL {
                let g = *global.entry(item.name).or_insert(item.sub);
                chain.join(item.sub, g);
            }
            if let Some(&port) = item.child.and_then(|key| ports.get(&key)) {
                chain.join(item.sub, self.items[port].sub);
            }
        }
        let path = |item: &BusItem| (item.kind != BUS_GLOBAL).then_some(item.instance);
        let text = |item: &BusItem<'a>| {
            let path = path(item).map_or("", |i| display[i].as_str());
            (path, item.name)
        };
        let mut order: Vec<usize> = (0..self.items.len()).collect();
        order.sort_by(|&a, &b| {
            let (a, b) = (&self.items[a], &self.items[b]);
            let key = |i: &BusItem| (!i.driver, Reverse(i.kind), depth[i.instance]);
            key(a)
                .cmp(&key(b))
                .then_with(|| cmp_joined(text(a), text(b)))
        });
        // The best (rank, item, member) of each chain by position on its vectors, by local
        // name in its groups and by name on its vectors.
        let mut position: HashMap<(usize, usize), Found> = HashMap::new();
        let mut group: HashMap<(usize, &str), Found> = HashMap::new();
        let mut vector: HashMap<(usize, &str), Found> = HashMap::new();
        for (rank, &i) in order.iter().enumerate() {
            let item = &self.items[i];
            let c = chain.find(item.sub);
            for (k, m) in item.bus.members.iter().enumerate() {
                let found = (rank, i, k);
                let local = if item.bus.vector {
                    position.entry((c, k)).or_insert(found);
                    &mut vector
                } else {
                    &mut group
                };
                local.entry((c, &m.local)).or_insert(found);
            }
        }
        let labels = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.kind != BUS_SHEET_PIN)
            .flat_map(|(i, item)| (0..item.bus.members.len()).map(move |k| (i, k)));
        let mut best: HashMap<(usize, &str), Found> = HashMap::new();
        for (i, k) in labels.chain(self.taps.iter().copied()) {
            let item = &self.items[i];
            let m = &item.bus.members[k];
            let key = (item.instance, m.name.as_str());
            if !wanted.contains(&key) {
                continue;
            }
            let c = chain.find(item.sub);
            let same = if item.bus.vector {
                position.get(&(c, k))
            } else {
                vector.get(&(c, m.local.as_str()))
            };
            let named = group.get(&(c, m.local.as_str()));
            if let Some(&found) = same.into_iter().chain(named).min() {
                let e = best.entry(key).or_insert(found);
                *e = (*e).min(found);
            }
        }
        for ((instance, name), (_, i, k)) in best {
            let item = &self.items[i];
            out.insert(
                (instance, name.to_owned()),
                (path(item), item.bus.members[k].name.clone()),
            );
        }
        out
    }
}

/// The item that names a bus subgraph: of those of the highest priority, leaving out buses
/// whose members a larger one holds, the alphabetically first.
fn driver(items: &[BusItem<'_>], group: &[usize]) -> Option<usize> {
    let kind = group.iter().map(|&i| items[i].kind).max()?;
    let mut order: Vec<usize> = group
        .iter()
        .copied()
        .filter(|&i| items[i].kind == kind)
        .collect();
    // One item stands for all of one name. The largest come first, so a held bus is held by
    // one that was kept.
    order.sort_by_key(|&i| (Reverse(items[i].bus.names.len()), items[i].name, i));
    order.dedup_by_key(|i| items[*i].name);
    let mut kept: Vec<usize> = Vec::new();
    for i in order {
        let names = &items[i].bus.names;
        let held = kept.iter().any(|&k| {
            let larger = &items[k].bus.names;
            larger.len() > names.len() && names.is_subset(larger)
        });
        if !held {
            kept.push(i);
        }
    }
    kept.into_iter().min_by_key(|&i| items[i].name)
}

/// Where wires leave a bus, as (point on the bus, point on the wire): bus entries from either
/// end, and wires drawn onto the bus.
fn breakouts(sheet: &Sheet, masked: &dyn Fn(Point) -> bool) -> Vec<(Point, Point)> {
    let mut out = Vec::new();
    let ends = |w: &Wire| Some((*w.points.first()?, *w.points.last()?));
    let live = |w: &&Wire| !wholly_masked(w, masked);
    for (a, b) in sheet.bus_entries.iter().filter(live).filter_map(ends) {
        out.extend([(a, b), (b, a)]);
    }
    for (a, b) in sheet.wires.iter().filter(live).filter_map(ends) {
        out.extend([(a, a), (b, b)]);
    }
    out
}

/// The connected bus wires of one sheet.
struct BusLines {
    nets: Sets,
    lines: Lines,
}

impl BusLines {
    fn new(sheet: &Sheet, masked: &dyn Fn(Point) -> bool) -> Self {
        let live = sheet.buses.iter().filter(|w| !wholly_masked(w, masked));
        let mut nets = Sets::default();
        let mut lines = Lines::new(live, &mut nets);
        for j in &sheet.junctions {
            if !masked(j.position) && !lines.nodes_at(j.position).is_empty() {
                lines.anchor(j.position, &mut nets);
            }
        }
        Self { nets, lines }
    }

    /// The bus at a point, by its root node.
    fn at(&mut self, p: Point) -> Option<usize> {
        let node = *self.lines.nodes_at(p).first()?;
        Some(self.nets.find(node))
    }
}

/// Widest range of a vector bus, in steps.
const MAX_BUS_RANGE: u64 = 1024;
/// Most digits of a range bound. More are no number, and padding to them would only take space.
const MAX_BUS_DIGITS: usize = 32;
/// Most members of one bus, and most aliases and groups opened to find them.
const MAX_BUS_MEMBERS: usize = 4096;
/// Most text in the members of one bus, in bytes: 256 for each of the most members.
const MAX_BUS_TEXT: usize = 1024 * 1024;
/// Deepest nesting of groups and aliases.
const MAX_BUS_DEPTH: usize = 8;
/// Most members of all bus labels and sheet pins together, counted in each sheet instance:
/// 65 536 names of 32 members.
const MAX_PLACED_MEMBERS: usize = 2 * 1024 * 1024;

/// The members of a bus name; `None` for a plain net name. Sets `cut` when a limit leaves
/// members out.
fn bus_member_list<'a>(
    name: &str,
    alias: &dyn Fn(&str) -> Option<&'a [String]>,
    cut: &mut bool,
) -> Option<Bus> {
    if let Some(v) = bus_vector(name) {
        let members = v.into_iter().map(|n| Member {
            local: n.clone(),
            name: n,
        });
        return Some(Bus::new(true, members.collect()));
    }
    let mut found = Expansion::new(alias);
    let prefix = if let Some((prefix, members)) = bus_group(name) {
        for m in members {
            found.expand(m, "", 1);
        }
        prefix
    } else if found.expand(name, "", 1) {
        ""
    } else {
        return None;
    };
    // The prefix is written before each member.
    if !prefix.is_empty() {
        let fits = (MAX_BUS_TEXT - found.text) / (prefix.len() + 1);
        found.cut |= found.out.len() > fits;
        found.out.truncate(fits);
    }
    *cut |= found.cut;
    let members = found.out.into_iter().map(|local| Member {
        name: if prefix.is_empty() {
            local.clone()
        } else {
            format!("{prefix}.{local}")
        },
        local,
    });
    Some(Bus::new(false, members.collect()))
}

/// The signs that make a brace text markup (subscript `_{…}`, superscript `^{…}`, overbar
/// `~{…}`) rather than a bus group.
const MARKUP: [char; 3] = ['_', '^', '~'];

/// The characters of `text` outside its markup groups, with their byte offsets; the braces of
/// the groups count as inside.
fn outside_markup(text: &str) -> impl Iterator<Item = (usize, char)> {
    let mut open = 0_usize;
    text.char_indices().filter(move |&(at, c)| {
        let outside = open == 0;
        if c == '{' && (open > 0 || text[..at].ends_with(MARKUP)) {
            open += 1;
            return false;
        }
        if c == '}' {
            open = open.saturating_sub(1);
        }
        outside
    })
}

/// How many markup groups `text` leaves open. `None` when it holds a brace that is not markup.
fn open_markup(text: &str) -> Option<usize> {
    text.match_indices(['{', '}'])
        .try_fold(0_usize, |open, (at, brace)| match brace {
            "}" => open.checked_sub(1),
            _ => text[..at].ends_with(MARKUP).then_some(open + 1),
        })
}

/// The members of a vector bus such as `ADR[0..15]`, counting up; `None` for any other name.
/// The grammar is in PV-NET-4.1.
fn bus_vector(name: &str) -> Option<Vec<String>> {
    let (head, rest) = name.split_once('[')?;
    let (range, tail) = rest.split_once(']')?;
    let (from, to) = range.split_once("..")?;
    let all_digits = |bound: &str| bound.bytes().all(|b| b.is_ascii_digit());
    if from.len().max(to.len()) > MAX_BUS_DIGITS {
        return None;
    }
    if head.contains([' ', ']']) || !all_digits(from) || !all_digits(to) {
        return None;
    }
    if !tail
        .chars()
        .all(|c| matches!(c, '+' | '-' | 'P' | 'N' | '}'))
        || open_markup(head)? != tail.matches('}').count()
    {
        return None;
    }
    // Markup around nothing but the range decorates the index, which is no part of a net name.
    let bare = head
        .strip_suffix('{')
        .and_then(|h| h.strip_suffix(MARKUP))
        .map(|h| (h, tail.replacen('}', "", 1)));
    let (head, tail) = bare.unwrap_or_else(|| (head, tail.to_owned()));
    let (a, b): (u64, u64) = (from.parse().ok()?, to.parse().ok()?);
    if a == b || a.abs_diff(b) > MAX_BUS_RANGE {
        return None;
    }
    let zero_padded = [from, to].iter().any(|n| n.len() > 1 && n.starts_with('0'));
    let digits = if zero_padded {
        from.len().max(to.len())
    } else {
        1
    };
    let count = usize::try_from(a.abs_diff(b)).ok()? + 1;
    if (head.len() + MAX_BUS_DIGITS + tail.len()).saturating_mul(count) > MAX_BUS_TEXT {
        return None;
    }
    let member = |i: u64| format!("{head}{i:0digits$}{tail}");
    Some((a.min(b)..=a.max(b)).map(member).collect())
}

/// Splits a group bus name `PREFIX{A B[0..3] C}` into its prefix and member texts; `None` for
/// any other name. The grammar is in PV-NET-4.2.
fn bus_group(name: &str) -> Option<(&str, Vec<&str>)> {
    let brace = |text| outside_markup(text).find(|(_, c)| matches!(c, '{' | '}'));
    let (open, _) = brace(name).filter(|(_, c)| *c == '{')?;
    let (prefix, body) = (&name[..open], &name[open + 1..]);
    let (close, _) = brace(body).filter(|(_, c)| *c == '}')?;
    let members: Vec<&str> = body[..close]
        .split([' ', ','])
        .filter(|m| !m.is_empty())
        .collect();
    let balanced = [prefix, &body[..close]].map(open_markup) == [Some(0); 2];
    let named = !prefix.contains([' ', '[', ']']);
    (balanced && named && !members.is_empty()).then_some((prefix, members))
}

/// The member nets a bus name carries, as KiCad expands them: a vector `D[0..7]` gives
/// `D0`…`D7`; a group `USB{DP DN}` gives `USB.DP`, `USB.DN` (an unnamed group `{DP DN}` no
/// prefix), each member itself a vector, a group or a bus alias; a bare alias name gives its
/// members.
struct Expansion<'a, 'f> {
    alias: &'f dyn Fn(&str) -> Option<&'a [String]>,
    /// Aliases being expanded. One that names itself has no members of its own.
    open: Vec<String>,
    /// Aliases and groups opened so far. They bound the work when they add no member.
    opened: usize,
    /// Bytes in `out`.
    text: usize,
    out: Vec<String>,
    /// Whether something was left out.
    cut: bool,
}

impl<'a, 'f> Expansion<'a, 'f> {
    fn new(alias: &'f dyn Fn(&str) -> Option<&'a [String]>) -> Self {
        Self {
            alias,
            open: Vec::new(),
            opened: 0,
            text: 0,
            out: Vec::new(),
            cut: false,
        }
    }

    fn push(&mut self, prefix: &str, member: &str) {
        let text = self.text + prefix.len() + member.len();
        if self.out.len() >= MAX_BUS_MEMBERS || text > MAX_BUS_TEXT {
            self.cut = true;
            return;
        }
        self.text = text;
        self.out.push(format!("{prefix}{member}"));
    }

    /// Appends the members `name` expands to, each behind `prefix`; `false` when `name` is a
    /// plain net name, which is appended as is.
    fn expand(&mut self, name: &str, prefix: &str, depth: usize) -> bool {
        if let Some(members) = bus_vector(name) {
            for m in members {
                self.push(prefix, &m);
            }
            return true;
        }
        let group = bus_group(name);
        let alias = if group.is_none() {
            (self.alias)(name)
        } else {
            None
        };
        if group.is_none() && alias.is_none() {
            self.push(prefix, name);
            return false;
        }
        self.opened += 1;
        if depth > MAX_BUS_DEPTH
            || self.opened > MAX_BUS_MEMBERS
            || self.out.len() >= MAX_BUS_MEMBERS
            || prefix.len() + name.len() > MAX_BUS_TEXT
            || (alias.is_some() && self.open.iter().any(|o| o == name))
        {
            self.cut = true;
            return true;
        }
        if let Some((group, members)) = group {
            let inner = if group.is_empty() {
                prefix.to_owned()
            } else {
                format!("{prefix}{group}.")
            };
            for m in members {
                self.expand(m, &inner, depth + 1);
            }
        } else {
            self.open.push(name.to_owned());
            for m in alias.into_iter().flatten() {
                // Nothing more fits, or nothing more may be opened.
                if self.opened > MAX_BUS_MEMBERS || self.out.len() >= MAX_BUS_MEMBERS {
                    self.cut = true;
                    break;
                }
                self.expand(m, prefix, depth + 1);
            }
            self.open.pop();
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn bus_members<'a>(
        name: &str,
        alias: &dyn Fn(&str) -> Option<&'a [String]>,
    ) -> Option<Vec<String>> {
        let bus = bus_member_list(name, alias, &mut false)?;
        Some(bus.members.into_iter().map(|m| m.name).collect())
    }

    /// The members of all buses together are limited, over all uses of a sheet.
    #[test]
    fn placed_members_are_limited() {
        use ecad_model::geometry::{Text, TextStyle};
        use ecad_model::schematic::{LabelShape, NetLabel};
        let mut sheet = Sheet::default();
        for i in 0..3 {
            sheet.labels.push(NetLabel {
                kind: LabelKind::Local,
                shape: LabelShape::None,
                text: Text {
                    text: format!("D{i}_[0..3]"),
                    position: Point::new(i, 0),
                    rotation: 0.0,
                    style: TextStyle::default(),
                    visible: true,
                },
                graphics: Vec::new(),
                length: None,
                parameters: BTreeMap::new(),
                uid: None,
                custom: BTreeMap::new(),
            });
        }
        let sheets = [sheet];
        let mut nodes = Sets::default();
        let lines = Lines::new(std::iter::empty(), &mut nodes);
        for (budget, items, cut) in [(12, 3, false), (11, 2, true)] {
            let mut buses = Buses::new(&sheets);
            buses.budget = budget;
            let place = Place {
                sheet: &sheets[0],
                own: 0,
                instance: 0,
                children: &[],
                ports: &[],
                masked: &|_| false,
                local_supplies: &HashSet::new(),
                ports_name_nets: true,
                lines: &lines,
            };
            let mut names = NameNodes {
                local: &mut HashMap::new(),
                global: &mut HashMap::new(),
                named_globals: &mut HashSet::new(),
            };
            buses.add_sheet(&place, &mut names, &mut nodes);
            assert_eq!((buses.items.len(), buses.cut), (items, cut));
        }
    }

    /// PV-NET-4.4: names that expand to themselves or to too much end at once.
    #[test]
    fn bus_expansion_is_bounded() {
        let table: BTreeMap<String, Vec<String>> = [
            ("A".to_owned(), vec!["A".to_owned(); 40]),
            ("B".to_owned(), vec!["C".to_owned(); 40]),
            ("C".to_owned(), vec!["B".to_owned(); 40]),
            ("D".to_owned(), vec!["D".to_owned(), "x".to_owned()]),
            ("WIDE".to_owned(), vec!["W[0..1023]".to_owned(); 5]),
            ("E0".to_owned(), vec!["E1".to_owned(); 100]),
            ("E1".to_owned(), vec!["E2".to_owned(); 100]),
            ("E2".to_owned(), vec!["E3".to_owned(); 100]),
            ("E3".to_owned(), vec!["E4".to_owned(); 100]),
            ("E4".to_owned(), vec![]),
        ]
        .into();
        let alias = |n: &str| table.get(n).map(Vec::as_slice);
        for (name, members) in [
            ("{A}", 0),
            ("A", 0),
            ("{B}", 0),
            ("D", 1),
            ("WIDE", 4096),
            ("E0", 0),
        ] {
            let mut cut = false;
            let bus = bus_member_list(name, &alias, &mut cut).unwrap();
            assert_eq!(bus.members.len(), members, "{name}");
            assert!(cut, "{name}");
        }
        // Long prefixes and paddings do not multiply.
        let long = "N".repeat(100_000);
        let mut cut = false;
        let bus = bus_member_list(&format!("{long}{{WIDE}}"), &alias, &mut cut).unwrap();
        assert!(cut && bus.members.len() < 11, "{}", bus.members.len());
        for name in [
            format!("{long}[0..1000]"),
            format!("D[{}1..2]", "0".repeat(70_000)),
        ] {
            assert!(bus_members(&name, &alias).is_none());
        }
    }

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
            ("~{D_{[3..4]}}", "~{D3} ~{D4}"),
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
            "}_{D[0..1]",
            "X_{1}}{A B}",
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
}
