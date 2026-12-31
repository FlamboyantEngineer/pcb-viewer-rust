//! Routed pad-to-pad lengths and propagation delays.
//!
//! [`compute`] measures, for every pair of pads on a net, the shortest routed path from the
//! centre of pad A to the centre of pad B:
//!
//! - along the centre lines of the tracks and arcs (arcs at their true length);
//! - plus the straight line from a pad or via centre to the point where a track ends inside its
//!   copper, and from a track end to the point where it joins another track's copper;
//! - plus, at every via or through-hole pad where the path changes layer, the vertical travel
//!   between the two copper layers, from the stack-up ([`copper_heights`]);
//! - plus the pad-to-die (pin package) length of both end pads ([`crate::board::Pad::die`]),
//!   kept as its own value too.
//!
//! Copper that joins the A–B path but is not on it is a [`Stub`]: its length, and the distance
//! from A and from B along the path to where it branches. An unused via barrel beyond the
//! layers the path uses is a stub too (a via stub); the barrels of pads A and B themselves are
//! not. Nets with more than [`MAX_STUB_PADS`] pads get no stubs.
//!
//! Power and ground nets ([`is_power_net`]) are listed but not measured.
//!
//! Connectivity comes from tracks, vias and pads only: copper pours and fills carry no length,
//! so two pads joined only through a zone are listed in [`NetLengths::unrouted`]. A track end
//! joins another track, a pad or a via when it lies inside that copper on the same layer, and a
//! via joins a pad or another via that its land overlaps.
//!
//! Delays are estimates from the stack-up ([`delay`]): microstrip on the outer layers (from the
//! track width, the dielectric height and its permittivity), stripline on inner layers, the
//! dielectric's permittivity for via barrels, and the pin's own delay or an estimate for the
//! pad-to-die part.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};

use crate::board::{Board, DiffPair, NetId, PinRef, ValueSource};
use crate::geometry::Coord;
use crate::layer::Layer;

pub mod delay;
mod graph;
mod near;
mod power;
mod rows;

pub use delay::{DelayModel, LayerDelay, TraceStructure};
pub(crate) use graph::endpoints;
pub use graph::track_length;
pub(crate) use near::half;
pub use power::is_power_net;
pub use rows::{Row, RowKind, rows};

pub(crate) use crate::sets::Sets;

/// Nets with more pads than this are not measured (`skipped`), see [`LengthOptions`]. Every
/// pad pair is stored, so the output grows with the square of this (64 pads: 2,016 pairs).
pub const DEFAULT_MAX_PADS: usize = 64;

/// Nets with more pads than this are measured without [`PadToPad::stubs`]. Each pair lists the
/// branches off its own path, so stubs grow with the cube of the pad count on a bus-shaped net
/// (256 pads: 2.8 million). 32 pads covers every length-tuned topology (point to point, T,
/// fly-by with terminations).
pub const MAX_STUB_PADS: usize = 32;

/// Settings for [`compute_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LengthOptions {
    /// Nets with more copper pads than this are listed as [`SkipReason::TooManyPads`] with no
    /// pairs, a guard against n² pairs on a net [`is_power_net`] does not recognise.
    pub max_pads: usize,
    /// Leave power and ground nets out ([`is_power_net`]).
    pub skip_power: bool,
}

impl Default for LengthOptions {
    fn default() -> Self {
        Self {
            max_pads: DEFAULT_MAX_PADS,
            skip_power: true,
        }
    }
}

/// Everything [`compute`] finds. [`Board::update_lengths`] stores it in [`Board::lengths`].
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Lengths {
    /// One entry per net with at least two pads, in net order.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub nets: Vec<NetLengths>,
    /// Positive and negative lengths of every [`Board::diff_pairs`] entry.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub diff_pairs: Vec<DiffPairLengths>,
    /// Lengths of every [`Board::xsignals`] entry with two pins or more. [`rows`] puts each beside its signal.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub xsignals: Vec<XSignalLength>,
    /// The delay model used, per copper layer.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub delay: Option<DelayModel>,
}

impl Lengths {
    /// Whether nothing was measured.
    pub fn is_empty(&self) -> bool {
        self.nets.is_empty() && self.diff_pairs.is_empty() && self.xsignals.is_empty()
    }
}

/// A pad, by index into [`Board::pads`], with its readable name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PadRef {
    /// Index into [`Board::pads`].
    pub pad: usize,
    /// Designator of the owning component (`U1`), empty for a free pad.
    pub designator: String,
    /// Pad number (`3`).
    pub number: String,
}

/// Routed length on one copper layer.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LayerLength {
    /// Copper layer.
    pub layer: Layer,
    /// Centre-line length on that layer, nanometres.
    pub length: Coord,
    /// Estimated delay on that layer, picoseconds.
    pub delay_ps: f64,
}

/// Why a net was not measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum SkipReason {
    /// A power or ground rail ([`is_power_net`]).
    Power,
    /// More pads than [`LengthOptions::max_pads`].
    TooManyPads,
}

/// Lengths of one net.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct NetLengths {
    /// The net.
    pub net: NetId,
    /// Net name, for readers of the serialised model.
    pub name: String,
    /// Number of pads with copper on the net.
    pub pad_count: usize,
    /// Set when the net was not measured.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub skipped: Option<SkipReason>,
    /// One entry per connected pad pair, the lower pad index first.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub pairs: Vec<PadToPad>,
    /// Pad pairs without a routed path between them (unrouted, or joined only by a zone).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub unrouted: Vec<[PadRef; 2]>,
    /// Tracks of the net, by index into [`Board::tracks`], that reach no pad of the net.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub floating_tracks: Vec<usize>,
    /// Some track end or via lies on more than 32 tracks or vias of one size, which only
    /// happens where copper is drawn in pieces far shorter than they are wide. The nearest ones
    /// were joined there, so a length can be longer than the shortest route and, where nothing
    /// else joins the pieces, a pair can be missing.
    /// Also set when a track passes a pad's centre outside its copper with more than 64 stretches
    /// to look at.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub joints_limited: bool,
}

impl NetLengths {
    /// Whether [`PadToPad::stubs`] says something about this net. An empty list means "no stubs" only then: nets with
    /// more than [`MAX_STUB_PADS`] pads and skipped nets were not searched.
    pub fn stubs_measured(&self) -> bool {
        self.skipped.is_none() && self.pad_count <= MAX_STUB_PADS
    }
}

/// The shortest routed path between two pads.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PadToPad {
    /// Pad A (where distances start).
    pub from: PadRef,
    /// Pad B.
    pub to: PadRef,
    /// Total: `track_length + via_length + die_length`, nanometres.
    pub length: Coord,
    /// Centre-line length in the plane, the legs inside pads and vias included.
    pub track_length: Coord,
    /// Vertical travel through vias and through-hole pads to change layer.
    pub via_length: Coord,
    /// Pad-to-die lengths of A and B together.
    pub die_length: Coord,
    /// Estimated total delay: `track_delay_ps + via_delay_ps + die_delay_ps`.
    pub delay_ps: f64,
    /// Delay along the tracks.
    pub track_delay_ps: f64,
    /// Delay through the via barrels.
    pub via_delay_ps: f64,
    /// Pad-to-die delay of A and B.
    pub die_delay_ps: f64,
    /// Planar length per copper layer, in stack order.
    pub layers: Vec<LayerLength>,
    /// Vias the path changes layer through, by index into [`Board::vias`], from A to B.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub vias: Vec<usize>,
    /// Tracks on the path, by index into [`Board::tracks`], from A to B (a track split by a
    /// branch appears once).
    pub tracks: Vec<usize>,
    /// Copper that branches off the path. Empty on nets with more than [`MAX_STUB_PADS`] pads.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub stubs: Vec<Stub>,
}

/// Copper attached to a pad-to-pad path that is not part of it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Stub {
    /// Total length of the branch: tracks, legs and barrels, nanometres.
    pub length: Coord,
    /// Planar part of `length`.
    pub track_length: Coord,
    /// Vertical part of `length` (unused via barrels, vias inside the branch).
    pub via_length: Coord,
    /// Distance along the path from the centre of pad A to where the branch starts (die length
    /// not included).
    pub from_start: Coord,
    /// Distance along the path from the branch point to the centre of pad B.
    pub from_end: Coord,
    /// Copper layer at the branch point.
    pub layer: Layer,
    /// Tracks in the branch, by index into [`Board::tracks`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub tracks: Vec<usize>,
    /// Vias in the branch (including a via whose unused barrel is the branch).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub vias: Vec<usize>,
    /// Other pads the branch reaches.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub pads: Vec<PadRef>,
    /// The branch touches the path again further on (a loop), so it is a parallel route, not a
    /// dead end. `from_start` is its first contact.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub rejoins: bool,
}

/// Lengths of the two nets of a differential pair, matched by the components they join.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DiffPairLengths {
    /// Pair name.
    pub name: String,
    /// Positive net name.
    pub positive: String,
    /// Negative net name.
    pub negative: String,
    /// One entry per pair of components both nets run between.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub segments: Vec<DiffPairSegment>,
}

/// The positive and negative connection between the same two components, or between a shared
/// component and one part of the same kind on each leg (series caps `C12`/`C13`).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DiffPairSegment {
    /// Designator at one end of the positive connection.
    pub from: String,
    /// Designator at the other end of the positive connection.
    pub to: String,
    /// The negative connection's two designators (sorted) when they differ from `from`/`to`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub negative_parts: Option<[String; 2]>,
    /// Total length of the positive connection.
    pub positive: Coord,
    /// Total length of the negative connection.
    pub negative: Coord,
    /// `positive - negative`.
    pub skew: Coord,
    /// Estimated delay difference, picoseconds (`positive - negative`).
    pub skew_ps: f64,
}

/// The routed length of an [`crate::board::XSignal`].
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct XSignalLength {
    /// xSignal name.
    pub name: String,
    /// First pin.
    pub from: PinRef,
    /// Last pin.
    pub to: PinRef,
    /// `false` when no routed chain joins the two ends; the lengths then cover nothing.
    pub complete: bool,
    /// Total: track + via + the die lengths of the two end pins.
    pub length: Coord,
    /// Planar part.
    pub track_length: Coord,
    /// Vertical part.
    pub via_length: Coord,
    /// Pad-to-die lengths of the two end pins.
    pub die_length: Coord,
    /// Estimated delay, picoseconds.
    pub delay_ps: f64,
    /// The pad-to-pad hops in order; hops between two pins of the same part (through a series
    /// resistor or capacitor) add nothing.
    pub hops: Vec<[PadRef; 2]>,
}

/// [`compute_with`] using [`LengthOptions::default`].
pub fn compute(board: &Board) -> Lengths {
    compute_with(board, LengthOptions::default())
}

/// Measures the board's nets, diff pairs and xSignals.
pub fn compute_with(board: &Board, options: LengthOptions) -> Lengths {
    let heights = copper_heights(board);
    let model = DelayModel::from_board(board);
    let nets = net_lengths(board, &heights, &model, options, &|_| true);
    let diff_pairs = diff_pair_lengths(board, &nets);
    let xsignals = xsignal_lengths(board, &nets, &model);
    Lengths {
        delay: (!nets.is_empty()).then_some(model),
        nets,
        diff_pairs,
        xsignals,
    }
}

/// Measures some nets only, such as the one that a program shows while its user routes it. The entries are those that
/// [`compute_with`] gives for them, in net order; a net with less than two pads has none.
pub fn compute_nets(board: &Board, options: LengthOptions, nets: &[NetId]) -> Vec<NetLengths> {
    if nets.is_empty() {
        return Vec::new();
    }
    let (heights, model) = (copper_heights(board), DelayModel::from_board(board));
    // Interactive routing usually measures just the net under the cursor.
    let measure =
        |wanted: &dyn Fn(NetId) -> bool| net_lengths(board, &heights, &model, options, wanted);
    if let [only] = nets {
        return measure(&|net| net == *only);
    }
    let wanted: HashSet<_> = nets.iter().copied().collect();
    measure(&|net| wanted.contains(&net))
}

fn net_lengths(
    board: &Board,
    heights: &[(Layer, f64)],
    model: &DelayModel,
    options: LengthOptions,
    wanted: &dyn Fn(NetId) -> bool,
) -> Vec<NetLengths> {
    let mut pads_by_net: BTreeMap<NetId, Vec<usize>> = BTreeMap::new();
    for (i, p) in board.pads.iter().enumerate() {
        if let Some(net) = p.net.filter(|net| wanted(*net))
            && p.copper.is_some()
        {
            pads_by_net.entry(net).or_default().push(i);
        }
    }
    let mut tracks_by_net: HashMap<NetId, Vec<usize>> = HashMap::new();
    for (i, t) in board.tracks.iter().enumerate() {
        if let Some(net) = t.net.filter(|net| wanted(*net))
            && t.layer.is_copper()
            && graph::routable(t)
        {
            tracks_by_net.entry(net).or_default().push(i);
        }
    }
    let mut vias_by_net: HashMap<NetId, Vec<usize>> = HashMap::new();
    for (i, v) in board.vias.iter().enumerate() {
        if let Some(net) = v.net.filter(|net| wanted(*net)) {
            vias_by_net.entry(net).or_default().push(i);
        }
    }
    let mut out = Vec::new();
    for (net, pads) in pads_by_net {
        if pads.len() < 2 {
            continue;
        }
        let info = board.nets.get(net);
        let mut entry = NetLengths {
            net,
            name: info.map(|n| n.name.clone()).unwrap_or_default(),
            pad_count: pads.len(),
            ..Default::default()
        };
        if options.skip_power && info.is_some_and(|n| is_power_net(&n.name, n.class.as_deref())) {
            entry.skipped = Some(SkipReason::Power);
            out.push(entry);
            continue;
        }
        if pads.len() > options.max_pads {
            entry.skipped = Some(SkipReason::TooManyPads);
            out.push(entry);
            continue;
        }
        let no = Vec::new();
        let g = graph::Graph::build(
            board,
            heights,
            model,
            &pads,
            tracks_by_net.get(&net).unwrap_or(&no),
            vias_by_net.get(&net).unwrap_or(&no),
        );
        g.measure(board, model, &pads, &mut entry);
        out.push(entry);
    }
    out
}

/// Indices of the physical foils in logical order, with a positive gap
/// between each pair. Reject partial, duplicated and reordered stacks.
fn stackup_foils(board: &Board, layers: &[Layer]) -> Option<Vec<usize>> {
    let mut positions = Vec::with_capacity(layers.len());
    let mut separated = true;
    for (i, row) in board.stackup.iter().enumerate() {
        if row.material == crate::layer::StackMaterial::Copper {
            if !separated || row.layer? != *layers.get(positions.len())? {
                return None;
            }
            positions.push(i);
            separated = false;
        } else if row.material.structural() && row.thickness > 0 {
            separated = true;
        }
    }
    (positions.len() == layers.len()).then_some(positions)
}

/// Depth of each foil centre in nanometres from the surface of the first
/// copper layer. Includes structural films, excluding surface coatings.
/// Returns `None` when the stack cannot place every copper layer reliably.
pub fn stackup_copper_heights(board: &Board) -> Option<Vec<(Layer, f64)>> {
    let layers = board.copper_layers();
    let positions = stackup_foils(board, &layers)?;
    let mut depth = 0.0;
    let mut heights = Vec::with_capacity(layers.len());
    for row in &board.stackup[positions[0]..] {
        let thickness = row.thickness.max(0) as f64;
        if row.material == crate::layer::StackMaterial::Copper {
            heights.push((row.layer?, depth + thickness / 2.0));
        }
        if row.material.structural() {
            depth += thickness;
        }
    }
    Some(heights)
}

/// Depth of each foil centre in stack order from [`stackup_copper_heights`].
/// Falls back to even spacing over [`Board::thickness`] for incomplete stacks.
pub fn copper_heights(board: &Board) -> Vec<(Layer, f64)> {
    if let Some(heights) = stackup_copper_heights(board) {
        return heights;
    }
    let layers = board.copper_layers();
    let thickness = board.thickness_or_default() as f64;
    let step = thickness / (layers.len().max(2) - 1) as f64;
    layers
        .into_iter()
        .enumerate()
        .map(|(i, l)| (l, i as f64 * step))
        .collect()
}

/// Differential pairs found from net names as KiCad finds them: the
/// polarity is the last character that is not a digit or `_`, `+`/`-` or `P`/`N`, and the two
/// names agree everywhere else (`USB_D+`/`USB_D-`, `CLK_P`/`CLK_N`, `TXP`/`TXN`, `ETH_TX_P1`/
/// `ETH_TX_N1`, `USB_D+_1`/`USB_D-_1`). The pair is named after the part before the polarity
/// without a trailing `_`, `-` or `.`, followed by `_` and the index after it when there is one
/// (`USB_D`, `ETH_TX_1`, `LVDS_12`), and marked [`ValueSource::Inferred`]. Power nets are left
/// out.
pub fn infer_diff_pairs(board: &Board) -> Vec<DiffPair> {
    let ids: HashMap<&str, NetId> = board
        .nets
        .iter()
        .enumerate()
        .map(|(i, n)| (n.name.as_str(), i))
        .collect();
    let mut out = Vec::new();
    for (i, n) in board.nets.iter().enumerate() {
        let name = n.name.as_str();
        let Some((stem, other, tail)) = positive_suffix(name) else {
            continue;
        };
        if stem.is_empty() || is_power_net(name, n.class.as_deref()) {
            continue;
        }
        let Some(&neg) = ids.get(format!("{stem}{other}{tail}").as_str()) else {
            continue;
        };
        let negative = &board.nets[neg];
        if is_power_net(&negative.name, negative.class.as_deref()) {
            continue;
        }
        let short = stem.rsplit('/').next().unwrap_or(stem);
        let short = short.trim_end_matches(['_', '-', '.']);
        let short = if short.is_empty() { stem } else { short };
        let index = tail.trim_start_matches('_');
        out.push(DiffPair {
            name: if index.is_empty() {
                short.to_owned()
            } else {
                format!("{short}_{index}")
            },
            positive: i,
            negative: neg,
            classes: Vec::new(),
            source: ValueSource::Inferred,
        });
    }
    out
}

/// Splits a positive net name into the part before its polarity, the negative polarity and the
/// index after it, skipping trailing digits and `_` as KiCad does: `ETH_TX_P1` gives
/// (`ETH_TX_`, `N`, `1`).
fn positive_suffix(name: &str) -> Option<(&str, char, &str)> {
    let head = name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
    let tail = &name[head.len()..];
    let (stem, other) = head
        .strip_suffix('+')
        .map(|b| (b, '-'))
        .or_else(|| head.strip_suffix('P').map(|b| (b, 'N')))?;
    Some((stem, other, tail))
}

pub(crate) fn pad_ref(board: &Board, pad: usize) -> PadRef {
    let p = &board.pads[pad];
    PadRef {
        pad,
        designator: p
            .component
            .and_then(|c| board.components.get(c))
            .map(|c| c.designator.clone())
            .unwrap_or_default(),
        number: p.number.clone(),
    }
}

/// Matches the board's differential pairs using measurements from [`compute_nets`] or
/// [`compute_with`] on this board. The entries are in board order. A pair has no
/// segments when either net is absent from `nets`.
pub fn diff_pair_lengths(board: &Board, nets: &[NetLengths]) -> Vec<DiffPairLengths> {
    if board.diff_pairs.is_empty() {
        return Vec::new();
    }
    let by_net: HashMap<NetId, &NetLengths> = nets.iter().map(|n| (n.net, n)).collect();
    let name = |id: NetId| {
        board
            .nets
            .get(id)
            .map(|n| n.name.clone())
            .unwrap_or_default()
    };
    board
        .diff_pairs
        .iter()
        .map(|dp| {
            let segments = match (by_net.get(&dp.positive), by_net.get(&dp.negative)) {
                (Some(p), Some(n)) => pair_segments(p, n),
                _ => Vec::new(),
            };
            DiffPairLengths {
                name: dp.name.clone(),
                positive: name(dp.positive),
                negative: name(dp.negative),
                segments,
            }
        })
        .collect()
}

/// The shortest connection of a net between each pair of distinct components.
fn shortest_by_parts(net: &NetLengths) -> BTreeMap<[&str; 2], &PadToPad> {
    let mut m = BTreeMap::new();
    for pair in &net.pairs {
        let mut k = [pair.from.designator.as_str(), pair.to.designator.as_str()];
        k.sort_unstable();
        if k[0] == k[1] {
            continue;
        }
        let slot = m.entry(k).or_insert(pair);
        if pair.length < slot.length {
            *slot = pair;
        }
    }
    m
}

/// For a segment with a coupling capacitor at one end, the other leg can end
/// on a different capacitor. Match the shared part and the kind at the far end.
fn ends([a, b]: [&str; 2]) -> [(&str, &str); 2] {
    fn prefix(d: &str) -> &str {
        let len = d.bytes().take_while(u8::is_ascii_alphabetic).count();
        &d[..len]
    }
    [(a, prefix(b)), (b, prefix(a))]
}

fn pair_segments(positive: &NetLengths, negative: &NetLengths) -> Vec<DiffPairSegment> {
    let mut remaining = shortest_by_parts(negative);
    let mut segments = Vec::new();
    let mut push = |[from, to]: [&str; 2], a: &PadToPad, b: &PadToPad, negative_parts| {
        segments.push(DiffPairSegment {
            from: from.to_owned(),
            to: to.to_owned(),
            negative_parts,
            positive: a.length,
            negative: b.length,
            skew: a.length.saturating_sub(b.length),
            skew_ps: a.delay_ps - b.delay_ps,
        });
    };
    let mut unmatched = Vec::new();
    for (parts, a) in shortest_by_parts(positive) {
        if let Some(b) = remaining.remove(&parts) {
            push(parts, a, b, None);
        } else {
            unmatched.push((parts, a));
        }
    }
    if unmatched.is_empty() || remaining.is_empty() {
        return segments;
    }

    // Index both directions only after exact matches. The first available
    // pair in designator order wins even when both ends have candidates.
    let mut by_end: HashMap<_, BTreeSet<_>> = HashMap::new();
    for &parts in remaining.keys() {
        for end in ends(parts) {
            by_end.entry(end).or_default().insert(parts);
        }
    }
    for (parts, a) in unmatched {
        let other = ends(parts)
            .into_iter()
            .filter_map(|end| by_end.get(&end)?.first())
            .min()
            .copied();
        if let Some(other) = other
            && let Some(b) = remaining.remove(&other)
        {
            for end in ends(other) {
                if let Some(candidates) = by_end.get_mut(&end) {
                    candidates.remove(&other);
                }
            }
            push(parts, a, b, Some(other.map(str::to_owned)));
        }
    }
    segments
}

fn xsignal_lengths(board: &Board, nets: &[NetLengths], model: &DelayModel) -> Vec<XSignalLength> {
    fn key(pin: &PinRef) -> (&str, &str) {
        (&pin.designator, &pin.pad)
    }

    // The signal graph only follows pairs between listed pins. A board can
    // have many thousands of measured pairs unrelated to any signal.
    let mut by_pin: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
    for pin in rows::measured_signals(board).flat_map(|x| &x.pins) {
        by_pin.entry(key(pin)).or_default();
    }
    if by_pin.is_empty() {
        return Vec::new();
    }
    let mut listed = vec![false; board.pads.len()];
    for (i, p) in board.pads.iter().enumerate() {
        if let Some(c) = p.component.and_then(|c| board.components.get(c))
            && let Some(pads) = by_pin.get_mut(&(c.designator.as_str(), p.number.as_str()))
        {
            pads.push(i);
            listed[i] = true;
        }
    }
    let mut routed = RoutedPairs::default();
    for p in nets.iter().flat_map(|n| &n.pairs) {
        if !listed[p.from.pad] || !listed[p.to.pad] {
            continue;
        }
        for (a, b) in [(p.from.pad, p.to.pad), (p.to.pad, p.from.pad)] {
            routed.pairs.insert((a, b), p);
            routed.from.entry(a).or_default().push((b, p));
        }
    }
    rows::measured_signals(board)
        .map(|x| {
            // A pin listed twice counts once.
            let pads: HashSet<usize> = x
                .pins
                .iter()
                .map(key)
                .collect::<HashSet<_>>()
                .iter()
                .filter_map(|pin| by_pin.get(pin))
                .flatten()
                .copied()
                .collect();
            let (first, last) = (&x.pins[0], &x.pins[x.pins.len() - 1]);
            let [start, end] = [first, last]
                .map(|pin| by_pin.get(&key(pin)).map(Vec::as_slice).unwrap_or_default());
            let route = xsignal_route(board, &pads, start, end, &routed);
            let mut out = XSignalLength {
                name: x.name.clone(),
                from: first.clone(),
                to: last.clone(),
                complete: route.is_some(),
                length: 0,
                track_length: 0,
                via_length: 0,
                die_length: 0,
                delay_ps: 0.0,
                hops: Vec::new(),
            };
            if let Some(hops) = route {
                for &(a, b) in &hops {
                    if let Some(p) = routed.pairs.get(&(a, b)) {
                        out.track_length = out.track_length.saturating_add(p.track_length);
                        out.via_length = out.via_length.saturating_add(p.via_length);
                        out.delay_ps += p.track_delay_ps + p.via_delay_ps;
                    }
                    out.hops.push([pad_ref(board, a), pad_ref(board, b)]);
                }
                if let (Some(&(a, _)), Some(&(_, b))) = (hops.first(), hops.last()) {
                    for pad in [a, b] {
                        let (l, d) = model.die(&board.pads[pad]);
                        out.die_length = out.die_length.saturating_add(l);
                        out.delay_ps += d;
                    }
                }
                out.length = out
                    .track_length
                    .saturating_add(out.via_length)
                    .saturating_add(out.die_length);
            }
            out
        })
        .collect()
}

/// The routed pairs between pads listed in signals, by pad.
#[derive(Default)]
struct RoutedPairs<'a> {
    pairs: HashMap<(usize, usize), &'a PadToPad>,
    from: HashMap<usize, Vec<(usize, &'a PadToPad)>>,
}

/// The chain of pad hops from one of `starts` to one of `ends` through the listed pads: routed
/// pairs cost their length, two pads of the same component cost nothing. A signal that starts
/// and ends on one component leaves it, so there is no such hop through that component.
fn xsignal_route(
    board: &Board,
    pads: &HashSet<usize>,
    starts: &[usize],
    ends: &[usize],
    routed: &RoutedPairs,
) -> Option<Vec<(usize, usize)>> {
    let part = |pad: usize| board.pads[pad].component;
    let shared = starts
        .first()
        .and_then(|&s| part(s))
        .filter(|&c| ends.first().and_then(|&e| part(e)) == Some(c));
    // The pads of each component that no hop inside it has reached yet. The first pad settled
    // is the nearest one, so once is enough and the search stays linear in the pins.
    let mut waiting: HashMap<usize, Vec<usize>> = HashMap::new();
    for &pad in pads {
        if let Some(c) = part(pad).filter(|c| Some(*c) != shared) {
            waiting.entry(c).or_default().push(pad);
        }
    }
    let ends: HashSet<usize> = ends.iter().copied().collect();
    let mut dist: HashMap<usize, Coord> = starts.iter().map(|&s| (s, 0)).collect();
    let mut prev: HashMap<usize, usize> = HashMap::new();
    let mut queue: BinaryHeap<Reverse<(Coord, usize)>> =
        dist.iter().map(|(&n, &d)| Reverse((d, n))).collect();
    while let Some(Reverse((d, n))) = queue.pop() {
        if dist.get(&n).is_some_and(|&best| d > best) {
            continue;
        }
        if ends.contains(&n) {
            let mut hops = Vec::new();
            let mut cur = n;
            while let Some(&p) = prev.get(&cur) {
                hops.push((p, cur));
                cur = p;
            }
            hops.reverse();
            return (!hops.is_empty()).then_some(hops);
        }
        let mut hop = |m: usize, w: Coord| {
            let next = d.saturating_add(w.max(0));
            if dist.get(&m).is_none_or(|&old| next < old) {
                dist.insert(m, next);
                prev.insert(m, n);
                queue.push(Reverse((next, m)));
            }
        };
        for &(m, p) in routed.from.get(&n).into_iter().flatten() {
            if pads.contains(&m) {
                hop(m, p.track_length.saturating_add(p.via_length));
            }
        }
        if let Some(waiting) = part(n).and_then(|c| waiting.get_mut(&c)) {
            // Copper between two pads of the component counts, so such a pad waits on.
            waiting.retain(|&m| {
                let copper = routed.pairs.contains_key(&(n, m));
                if m != n && !copper {
                    hop(m, 0);
                }
                copper
            });
        }
    }
    None
}

#[cfg(test)]
mod tests;
