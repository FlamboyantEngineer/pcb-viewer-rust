//! Signal harnesses have their own topology. A trunk connects bundles, never
//! the scalar wires at the same position. Resolve all sheet boundaries before
//! joining the individual wires by harness type and member name.

use ecad_model::schematic::NetLabel;

use super::segments::{Lines, wholly_masked};
use super::{HashMap, HashSet, LabelKind, Point, Sets, Sheet};

/// An intermediate sheet can simply pass a bundle through. Both its port and
/// its sheet pin may omit the definition, even when the leaves are typed.
pub(super) fn contacts(sheet: &Sheet) -> HashSet<Point> {
    sheet
        .harnesses
        .iter()
        .flat_map(|w| w.points.iter().copied())
        .chain(sheet.harness_connectors.iter().map(|c| c.position))
        .collect()
}

pub(super) fn is_port(label: &NetLabel, points: &HashSet<Point>) -> bool {
    label.harness_type().is_some()
        || (matches!(
            label.kind,
            LabelKind::Hierarchical | LabelKind::Global | LabelKind::SheetPin
        ) && points.contains(&label.text.position))
}

#[derive(Default)]
struct Port {
    untyped: Option<usize>,
    typed: HashMap<String, usize>,
}

#[derive(Default)]
pub(super) struct Harnesses<'a> {
    trunks: Sets,
    ports: HashMap<(Option<usize>, String), Port>,
    contacts: Vec<(usize, &'a str, &'a str, usize)>,
}

impl<'a> Harnesses<'a> {
    pub(super) fn add_sheet(
        &mut self,
        sheet: &'a Sheet,
        instance: usize,
        children: &[Option<usize>],
        contacts: &HashSet<Point>,
        masked: impl Fn(Point) -> bool,
        mut anchor: impl FnMut(Point) -> usize,
    ) {
        if sheet.harnesses.is_empty()
            && sheet.harness_connectors.is_empty()
            && !sheet.labels.iter().any(|l| l.harness_type().is_some())
            && !sheet
                .sheet_symbols
                .iter()
                .any(|s| s.pins.iter().any(|l| l.harness_type().is_some()))
        {
            return;
        }
        let trunks = &mut self.trunks;
        let live = sheet.harnesses.iter();
        let live = live.filter(|w| !wholly_masked(w, &masked));
        let mut lines = Lines::new(live, trunks);
        for j in &sheet.junctions {
            if !masked(j.position) {
                lines.anchor(j.position, trunks);
            }
        }
        let ports = sheet.labels.iter().map(|l| {
            let scope = (l.kind != LabelKind::Global).then_some(instance);
            (l, scope)
        });
        let pins = sheet
            .sheet_symbols
            .iter()
            .zip(children)
            .filter_map(|(s, c)| c.map(|child| s.pins.iter().map(move |p| (p, Some(child)))))
            .flatten();
        for (port, scope) in ports.chain(pins) {
            let name = port.text.text.trim();
            if name.is_empty() || masked(port.text.position) || !is_port(port, contacts) {
                continue;
            }
            let n = lines.anchor(port.text.position, trunks);
            let peers = self
                .ports
                .entry((scope, name.to_ascii_uppercase()))
                .or_default();
            let peer = match port.harness_type() {
                Some(kind) => peers.typed.entry(kind.to_ascii_uppercase()).or_insert(n),
                None => peers.untyped.get_or_insert(n),
            };
            trunks.join(n, *peer);
        }
        for connector in &sheet.harness_connectors {
            let kind = connector.harness_type.trim();
            if kind.is_empty() || masked(connector.position) {
                continue;
            }
            let trunk = lines.anchor(connector.position, trunks);
            for member in &connector.entries {
                let name = member.name.trim();
                if !name.is_empty() && !masked(member.position) {
                    self.contacts
                        .push((trunk, kind, name, anchor(member.position)));
                }
            }
        }
    }

    pub(super) fn connect(mut self, wires: &mut Sets) {
        // Do not guess between two incompatible definitions of the same name.
        for p in self.ports.into_values() {
            if let Some(a) = p.untyped
                && p.typed.len() == 1
                && let Some(b) = p.typed.values().next()
            {
                self.trunks.join(a, *b);
            }
        }
        let mut members = HashMap::new();
        for (trunk, kind, name, node) in self.contacts {
            let key = (
                self.trunks.find(trunk),
                kind.to_ascii_uppercase(),
                name.to_ascii_uppercase(),
            );
            let peer = *members.entry(key).or_insert(node);
            wires.join(node, peer);
        }
    }
}
