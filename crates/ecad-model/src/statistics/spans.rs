//! Via spans, stacked and staggered vias.

use std::collections::{BTreeMap, BTreeSet};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy};
use super::boxes::Boxes;
use super::edges::Edges;
use super::figures::least;
use super::holes::Bore;
use super::measure::millimetres;
use super::{DetailOptions, Distribution, Located, Measurements};
use crate::board::NetId;
use crate::layer::{Layer, LayerSpan};
use crate::stackup::ViaKind;
use crate::{Diagnostic, Owner, Point};

/// Vias between one pair of layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct SpanCount {
    /// The first and the last copper layer, the upper one first.
    pub span: LayerSpan,
    /// Through, blind or buried, by the span alone.
    pub kind: ViaKind,
    /// How many there are.
    pub vias: usize,
    /// How many of them the source calls microvias.
    pub microvias: usize,
}

/// Stacks or chains of one length and layer range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ChainCount {
    /// The vias in each.
    pub vias: usize,
    /// From the first layer of the uppermost via to the last layer of the lowest one.
    pub range: LayerSpan,
    /// How many there are.
    pub count: usize,
}

/// Vias on top of each other.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ViaStack {
    /// The centre of the uppermost via.
    pub position: Point,
    /// The layers that they join together.
    pub range: LayerSpan,
    /// From the outer face of its first copper layer to that of its last, millimetres. `None` when it is unknown.
    pub height_mm: Option<f64>,
    /// The vias from top to bottom.
    pub vias: Vec<Owner>,
}

/// Via spans, stacked and staggered vias.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ViaSpanStatistics {
    /// The identified vias.
    pub vias: usize,
    /// Vias by their pair of layers, from the top.
    pub spans: Vec<SpanCount>,
    /// How many through spans the vias have: 0 or 1.
    pub distinct_through: usize,
    /// How many blind spans the vias have.
    pub distinct_blind: usize,
    /// How many buried spans the vias have.
    pub distinct_buried: usize,
    /// Stacks of vias on one axis, by number of vias and layer range.
    pub stacks: Vec<ChainCount>,
    /// The stack with the most vias, and of those the highest one.
    pub most_stacked: Option<ViaStack>,
    /// The stack with the largest known height.
    pub highest_stack: Option<ViaStack>,
    /// Chains of successive vias of which at least two are beside each other, by number of vias and layer range.
    pub chains: Vec<ChainCount>,
    /// The offsets between the centres of successive vias in these chains, micrometres. Vias on one axis have none.
    pub offset_um: Option<Distribution>,
    /// The place of the smallest offset, micrometres.
    pub least_offset_um: Option<Located>,
    /// The place of the largest offset, micrometres.
    pub largest_offset_um: Option<Located>,
    /// Vias of which the source does not say what layers they join. They are in no span, stack or chain.
    pub indeterminate_span: usize,
    /// Vias in no stack or chain that may be part of one: a nearer via took the place next to the only ones that copper
    /// joins them with, or the copper between two vias is unknown.
    pub indeterminate_chain: usize,
    /// Holes that may be vias: the source does not say what they are for. They are in no other count.
    pub unidentified_holes: usize,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

struct Via<'a> {
    bore: &'a Bore,
    span: LayerSpan,
    center: Xy,
    net: Option<NetId>,
}

/// A via and the one that goes on from its lower end.
struct Link {
    upper: usize,
    lower: usize,
    /// Between the centres, millimetres.
    offset: f64,
}

/// Centres no further apart than this are on one axis, millimetres: drill files round coordinates.
const COAXIAL: f64 = 0.002;

/// Whether copper joins two vias.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joined {
    Yes,
    No,
    Unknown,
}

/// Which connected piece of the copper of a layer the vias that end there are in.
struct Pieces {
    /// The piece of each via, by its number in the list of vias.
    of: BTreeMap<usize, usize>,
    /// Whether some copper of the layer has no known shape.
    is_incomplete: bool,
}

impl Pieces {
    fn new(measured: &Measurements<'_>, layer: Layer, vias: &[Via]) -> Option<Self> {
        let pieces: Vec<Region> = measured.copper_area(layer)?.pieces().collect();
        let edges = Edges::new(pieces.iter().enumerate());
        let mut of = BTreeMap::new();
        // Vias whose hole leaves no edge near them, by height: a cap, or an option, leaves the copper whole.
        let mut whole: Vec<(Xy, usize)> = Vec::new();
        for (i, via) in vias.iter().enumerate() {
            if via.span.from != layer && via.span.to != layer {
                continue;
            }
            let limit = via.bore.radius() + COAXIAL;
            if let Some(own) = edges.from_place(via.center, limit, |_| true) {
                of.insert(i, own.tag);
            } else {
                whole.push((via.center, i));
            }
        }
        whole.sort_by(|(a, _), (b, _)| a[1].total_cmp(&b[1]));
        for (piece, region) in pieces.iter().enumerate().filter(|_| !whole.is_empty()) {
            of.extend(inside(region, &whole).map(|via| (via, piece)));
        }
        let source = measured.source;
        let is_unfilled =
            |z: &crate::board::Zone| z.layer == layer && z.keepout.is_none() && z.fill.is_empty();
        Some(Self {
            of,
            is_incomplete: !crate::plane::is_negative_plane(source, layer)
                && source.zones.iter().any(is_unfilled),
        })
    }

    fn join(&self, a: usize, b: usize) -> Joined {
        match (self.of.get(&a), self.of.get(&b)) {
            (Some(a), Some(b)) if a == b => Joined::Yes,
            _ if self.is_incomplete => Joined::Unknown,
            _ => Joined::No,
        }
    }
}

/// The numbers of the places inside a region. The places rise in height, so that each edge looks only at those beside it.
fn inside(region: &Region, places: &[(Xy, usize)]) -> impl Iterator<Item = usize> {
    let mut found: BTreeSet<usize> = BTreeSet::new();
    for [a, b] in region.edges() {
        let (low, high) = (a[1].min(b[1]), a[1].max(b[1]));
        let first = places.partition_point(|(p, _)| p[1] < low);
        let beside = places.iter().skip(first).take_while(|(p, _)| p[1] < high);
        for &([x, y], place) in beside {
            // An odd number of edges on its right means inside.
            let crossing = a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if x < crossing && !found.remove(&place) {
                found.insert(place);
            }
        }
    }
    found.into_iter()
}

/// What was found between vias.
struct Links {
    found: Vec<Link>,
    /// Vias without a link that may have one: another via was nearer, or the copper is unknown.
    is_unclear: Vec<bool>,
}

/// The vias that go on from the lower end of each via. Every via gets one at most, the nearest first.
fn links(measured: &Measurements<'_>, vias: &[Via], reach: f64) -> Links {
    let mut starts: BTreeMap<Layer, Vec<usize>> = BTreeMap::new();
    for (i, via) in vias.iter().enumerate() {
        starts.entry(via.span.from).or_default().push(i);
    }
    let mut copper: BTreeMap<Layer, Option<Pieces>> = BTreeMap::new();
    let mut found: Vec<Link> = Vec::new();
    let mut is_unclear = vec![false; vias.len()];
    for (&layer, below) in &starts {
        let boxes = below.iter().map(|&i| {
            let [x, y] = vias[i].center;
            (i, [x, y, x, y])
        });
        let filed = Boxes::new(boxes);
        for (upper, via) in vias.iter().enumerate() {
            if via.span.to != layer || via.span.from == layer {
                continue;
            }
            let [x, y] = via.center;
            for lower in filed.near([x, y, x, y], reach) {
                let next = &vias[lower];
                let offset = (next.center[0] - x).hypot(next.center[1] - y);
                let is_other_net = via.net.zip(next.net).is_some_and(|(a, b)| a != b);
                if next.span.to == layer || offset > reach || is_other_net {
                    continue;
                }
                let joined = if offset <= COAXIAL {
                    Joined::Yes
                } else {
                    let pieces = copper
                        .entry(layer)
                        .or_insert_with(|| Pieces::new(measured, layer, vias));
                    pieces
                        .as_ref()
                        .map_or(Joined::Unknown, |p| p.join(upper, lower))
                };
                match joined {
                    Joined::Yes => found.push(Link {
                        upper,
                        lower,
                        offset,
                    }),
                    Joined::Unknown => {
                        is_unclear[upper] = true;
                        is_unclear[lower] = true;
                    }
                    Joined::No => {}
                }
            }
        }
    }
    found.sort_by(|a, b| {
        let ends = |l: &Link| (l.upper, l.lower);
        a.offset.total_cmp(&b.offset).then(ends(a).cmp(&ends(b)))
    });
    let mut is_left = vec![false; vias.len()];
    let mut is_entered = vec![false; vias.len()];
    found.retain(|link| {
        if is_left[link.upper] || is_entered[link.lower] {
            is_unclear[link.upper] = true;
            is_unclear[link.lower] = true;
            return false;
        }
        is_left[link.upper] = true;
        is_entered[link.lower] = true;
        true
    });
    for (i, unclear) in is_unclear.iter_mut().enumerate() {
        *unclear &= !is_left[i] && !is_entered[i];
    }
    Links { found, is_unclear }
}

/// The runs of vias that some links join, each from the top.
fn runs(vias: usize, links: impl Iterator<Item = (usize, usize)>) -> Vec<Vec<usize>> {
    let mut next = vec![None; vias];
    let mut is_entered = vec![false; vias];
    for (upper, lower) in links {
        next[upper] = Some(lower);
        is_entered[lower] = true;
    }
    let starts = (0..vias).filter(|&i| !is_entered[i] && next[i].is_some());
    starts
        .map(|start| std::iter::successors(Some(start), |&i| next[i]).collect())
        .collect()
}

fn counts(vias: &[Via], runs: &[Vec<usize>]) -> Vec<ChainCount> {
    let mut counts: BTreeMap<(usize, Layer, Layer), usize> = BTreeMap::new();
    for run in runs {
        if let Some(range) = range(vias, run) {
            *counts.entry((run.len(), range.from, range.to)).or_default() += 1;
        }
    }
    let rows = counts
        .into_iter()
        .map(|((vias, from, to), count)| ChainCount {
            vias,
            range: LayerSpan { from, to },
            count,
        });
    rows.collect()
}

fn range(vias: &[Via], run: &[usize]) -> Option<LayerSpan> {
    let (first, last) = (vias.get(*run.first()?)?, vias.get(*run.last()?)?);
    Some(LayerSpan {
        from: first.span.from,
        to: last.span.to,
    })
}

impl ViaSpanStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let mut out = Self {
            unidentified_holes: measured.unidentified_holes(),
            ..Self::default()
        };
        let mut vias = Vec::new();
        let mut spans: BTreeMap<[Layer; 2], [usize; 2]> = BTreeMap::new();
        for bore in measured.bores.iter().filter(|b| measured.is_via(b)) {
            out.vias += 1;
            let Some(span) = measured.hole_span(bore) else {
                out.indeterminate_span += 1;
                continue;
            };
            let counts = spans.entry([span.from, span.to]).or_default();
            counts[0] += 1;
            counts[1] += usize::from(measured.is_microvia(bore));
            let net = match bore.via() {
                Owner::Via(i) => measured.source.vias.get(i).and_then(|v| v.net),
                _ => None,
            };
            vias.push(Via {
                bore,
                span,
                center: millimetres(bore.center),
                net,
            });
        }
        for ([from, to], [count, microvias]) in spans {
            let span = LayerSpan { from, to };
            let kind = ViaKind::of_span(span);
            match kind {
                ViaKind::Through => out.distinct_through += 1,
                ViaKind::Buried => out.distinct_buried += 1,
                ViaKind::Blind | ViaKind::Micro => out.distinct_blind += 1,
            }
            out.spans.push(SpanCount {
                span,
                kind,
                vias: count,
                microvias,
            });
        }
        out.join(measured, &vias, options.stagger_reach_mm);
        out.notes = super::holes::notes([
            (
                out.unidentified_holes,
                "unidentified-hole",
                "The source does not say whether a hole is a via. It is not counted as one.",
            ),
            (
                out.indeterminate_span,
                "via-span",
                "The source does not say what layers a via joins.",
            ),
            (
                out.indeterminate_chain,
                "via-chain",
                "A via may be part of a chain: another one was nearer, or the copper between two vias is unknown.",
            ),
        ]);
        out
    }

    fn join(&mut self, measured: &Measurements<'_>, vias: &[Via], reach: f64) {
        let reach = if reach.is_finite() {
            reach.max(COAXIAL)
        } else {
            COAXIAL
        };
        let Links {
            found: links,
            is_unclear,
        } = links(measured, vias, reach);
        self.indeterminate_chain = is_unclear.iter().filter(|u| **u).count();
        let ends = |l: &Link| (l.upper, l.lower);
        let coaxial = links.iter().filter(|l| l.offset <= COAXIAL).map(ends);
        let stacks = runs(vias.len(), coaxial);
        self.stacks = counts(vias, &stacks);
        let stack = |run: &Vec<usize>| {
            let range = range(vias, run)?;
            let position = vias.get(*run.first()?)?.bore.center;
            Some(ViaStack {
                position,
                range,
                height_mm: measured.known_depth(position, Some(range)),
                vias: run.iter().map(|&i| vias[i].bore.via()).collect(),
            })
        };
        let height = |s: &ViaStack| s.height_mm.unwrap_or(0.0);
        for stack in stacks.iter().filter_map(stack) {
            let is_most = self.most_stacked.as_ref().is_none_or(|most| {
                let [a, b] = [&stack, most].map(|s| (s.vias.len(), height(s)));
                a.0 > b.0 || (a.0 == b.0 && a.1 > b.1)
            });
            let highest = self.highest_stack.as_ref();
            if stack.height_mm.is_some() && highest.is_none_or(|h| height(&stack) > height(h)) {
                self.highest_stack = Some(stack.clone());
            }
            if is_most {
                self.most_stacked = Some(stack);
            }
        }
        let beside: Vec<&Link> = links.iter().filter(|l| l.offset > COAXIAL).collect();
        let mut chains = runs(vias.len(), links.iter().map(ends));
        let mut is_beside = vec![false; vias.len()];
        for link in &beside {
            is_beside[link.upper] = true;
        }
        chains.retain(|run| run.iter().any(|&i| is_beside[i]));
        self.chains = counts(vias, &chains);
        self.offset_um = Distribution::of(beside.iter().map(|l| l.offset * 1e3));
        let offset = |link: &&Link| {
            let [a, b] = [link.upper, link.lower].map(|i| &vias[i]);
            Located {
                value: link.offset * 1e3,
                layer: Some(a.span.to),
                from: a.bore.center,
                to: b.bore.center,
                owners: vec![a.bore.via(), b.bore.via()],
            }
        };
        self.least_offset_um = least(beside.iter().map(offset));
        // The links are sorted by offset.
        self.largest_offset_um = beside.last().map(offset);
    }
}
