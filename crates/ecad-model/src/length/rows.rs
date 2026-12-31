//! The measurements of a board as rows of a table, each with what it was measured for.

use std::collections::HashSet;

use super::{DiffPairSegment, LayerDelay, NetLengths, PadRef, PadToPad, XSignalLength};
use crate::board::{Board, DiffPair, LengthRule, NetId, Pad, XSignal};

/// The signals that [`Lengths::xsignals`](super::Lengths::xsignals) has an entry for, in its order: those between two
/// pins or more.
pub(super) fn measured_signals(board: &Board) -> impl Iterator<Item = &XSignal> {
    board.xsignals.iter().filter(|x| x.pins.len() >= 2)
}

/// Which measurements to list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum RowKind {
    /// Every pair of pads of each net, routed or not, and the nets that were not measured.
    #[default]
    Paths,
    /// The segments of differential pairs.
    Pairs,
    /// Signals from pin to pin across series parts.
    Signals,
    /// Length and delay rules.
    Rules,
    /// The delay on each copper layer.
    Stackup,
}

/// One row.
#[derive(Debug, Clone, Copy)]
pub enum Row<'a> {
    /// A routed path between two pads.
    Path(&'a NetLengths, &'a PadToPad),
    /// Two pads of a net without a routed path.
    Unrouted(&'a NetLengths, &'a [PadRef; 2]),
    /// A net that was not measured.
    Skipped(&'a NetLengths),
    /// A differential pair with one of its segments, or with none when no segment was found.
    Pair(&'a DiffPair, Option<&'a DiffPairSegment>),
    /// A signal and its length.
    Signal(&'a XSignal, &'a XSignalLength),
    /// A rule.
    Rule(&'a LengthRule),
    /// A copper layer.
    Layer(&'a LayerDelay),
}

/// The rows of one kind from [`Board::lengths`], in the order of the board's own lists. Nothing is measured here:
/// call [`Board::update_lengths`] first, and again after a change of the board. Without it only the rules have rows.
pub fn rows(board: &Board, kind: RowKind) -> Box<dyn Iterator<Item = Row<'_>> + '_> {
    let lengths = &board.lengths;
    match kind {
        RowKind::Paths => Box::new(lengths.nets.iter().flat_map(|n| {
            let paths = n.pairs.iter().map(move |p| Row::Path(n, p));
            let open = n.unrouted.iter().map(move |p| Row::Unrouted(n, p));
            paths.chain(open).chain(n.skipped.map(|_| Row::Skipped(n)))
        })),
        RowKind::Pairs => {
            let pairs = board.diff_pairs.iter().zip(&lengths.diff_pairs);
            Box::new(pairs.flat_map(|(pair, lengths)| {
                let segments = lengths.segments.iter();
                let none = lengths.segments.is_empty().then_some(Row::Pair(pair, None));
                segments.map(|s| Row::Pair(pair, Some(s))).chain(none)
            }))
        }
        RowKind::Signals => {
            let signals = measured_signals(board).zip(&lengths.xsignals);
            Box::new(signals.map(|(signal, length)| Row::Signal(signal, length)))
        }
        RowKind::Rules => Box::new(board.length_rules.iter().map(Row::Rule)),
        RowKind::Stackup => {
            let layers = lengths.delay.iter().flat_map(|d| &d.layers);
            Box::new(layers.map(Row::Layer))
        }
    }
}

fn signal_nets(board: &Board, signal: &XSignalLength) -> impl Iterator<Item = NetId> {
    // A hop through a series part can end on a different net, even on the last hop.
    signal
        .hops
        .iter()
        .flatten()
        .filter_map(move |p| board.pads.get(p.pad)?.net)
}

fn rule_nets(board: &Board, rule: &LengthRule) -> impl Iterator<Item = NetId> {
    let signals = board
        .lengths
        .xsignals
        .iter()
        .filter(move |s| rule.xsignals.contains(&s.name));
    rule.nets
        .iter()
        .copied()
        .chain(signals.flat_map(move |s| signal_nets(board, s)))
}

impl Row<'_> {
    /// The nets that the row is about, each once. A rule includes the nets of its named signals.
    pub fn nets(self, board: &Board) -> Vec<NetId> {
        match self {
            Self::Path(n, _) | Self::Unrouted(n, _) | Self::Skipped(n) => vec![n.net],
            Self::Pair(pair, _) => vec![pair.positive, pair.negative],
            Self::Signal(_, signal) => {
                let mut seen = HashSet::new();
                signal_nets(board, signal)
                    .filter(|&id| seen.insert(id))
                    .collect()
            }
            Self::Rule(rule) => {
                let mut nets: Vec<_> = rule_nets(board, rule).collect();
                nets.sort_unstable();
                nets.dedup();
                nets
            }
            Self::Layer(_) => Vec::new(),
        }
    }

    /// Whether any of [`Self::nets`] matches, without allocating a list.
    pub fn any_net(self, board: &Board, is: impl Fn(NetId) -> bool) -> bool {
        match self {
            Self::Path(n, _) | Self::Unrouted(n, _) | Self::Skipped(n) => is(n.net),
            Self::Pair(pair, _) => is(pair.positive) || is(pair.negative),
            Self::Signal(_, signal) => signal_nets(board, signal).any(is),
            Self::Rule(rule) => rule_nets(board, rule).any(is),
            Self::Layer(_) => false,
        }
    }

    /// Whether a part, by designator, is at an end of the path, on either leg of the pair or anywhere along the
    /// signal.
    pub fn references(self, is: impl Fn(&str) -> bool) -> bool {
        match self {
            Self::Path(_, p) => is(&p.from.designator) || is(&p.to.designator),
            Self::Unrouted(_, pads) => pads.iter().any(|p| is(&p.designator)),
            Self::Pair(_, Some(s)) => {
                let negative = s.negative_parts.iter().flatten();
                is(&s.from) || is(&s.to) || negative.into_iter().any(|r| is(r))
            }
            Self::Signal(s, _) => s.pins.iter().any(|p| is(&p.designator)),
            Self::Skipped(_) | Self::Pair(_, None) | Self::Rule(_) | Self::Layer(_) => false,
        }
    }

    /// [`Row::references`], and for a row without measured ends whether the part has a pad on its nets: a net that
    /// was not measured, or a pair without a segment. So a search for a part also finds what is missing about it.
    pub fn touches(self, board: &Board, is: impl Fn(&str) -> bool) -> bool {
        match self {
            Self::Skipped(_) | Self::Pair(_, None) => {
                let on_nets = |p: &&Pad| p.net.is_some_and(|n| self.any_net(board, |id| id == n));
                let mut parts = board
                    .pads
                    .iter()
                    .filter(on_nets)
                    .filter_map(|p| p.component);
                parts.any(|c| board.components.get(c).is_some_and(|c| is(&c.designator)))
            }
            Self::Path(..)
            | Self::Unrouted(..)
            | Self::Pair(_, Some(_))
            | Self::Signal(..)
            | Self::Rule(_)
            | Self::Layer(_) => self.references(is),
        }
    }

    /// Whether a name in the row contains a text: a part, net, net class, pair, signal, rule or layer. The text is
    /// already in lower case. An empty one is in every row.
    pub fn matches(self, board: &Board, lower: &str) -> bool {
        if lower.is_empty() {
            return true;
        }
        let contains = |s: &str| s.to_lowercase().contains(lower);
        let any = |names: &[String]| names.iter().any(|s| contains(s));
        let on_net = |id: NetId| {
            let net = board.nets.get(id);
            net.is_some_and(|n| contains(&n.name) || n.all_classes().any(contains))
        };
        let own = match self {
            Self::Pair(p, _) => contains(&p.name) || any(&p.classes),
            Self::Signal(s, _) => contains(&s.name) || any(&s.classes),
            Self::Rule(r) => contains(&r.name) || contains(&r.scope) || any(&r.xsignals),
            Self::Layer(l) => contains(&l.layer.key()),
            Self::Path(..) | Self::Unrouted(..) | Self::Skipped(_) => false,
        };
        own || self.references(contains) || self.any_net(board, on_net)
    }
}
