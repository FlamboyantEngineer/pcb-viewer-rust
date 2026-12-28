//! Which holes of a board an export keeps.

use std::collections::{BTreeMap, BTreeSet};

use ecad_model::board::{Board, ComponentId};

use crate::analysis::HoleRef;

/// The narrowest hole that a screw is taken to go through, nanometres: M2 needs more.
const LEAST_MOUNTING: i64 = 2_000_000;
/// Up to here a plated hole of which nothing else is known is taken for a via, nanometres.
const WIDEST_VIA: i64 = 500_000;

/// What a hole is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HoleKind {
    /// For a screw, a peg or a tool: a hole without plating, or a wide one of a part that has no other pads.
    Mounting,
    /// Of a pad that a lead goes through.
    Pad,
    /// Of a via.
    Via,
}

/// The holes that an export keeps. A hole is there when its kind is, unless it is smaller than
/// [`Self::smallest`]. The width of a slot counts, not its length.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HoleFilter {
    /// Mounting holes.
    pub mounting: bool,
    /// Holes of pads.
    pub pads: bool,
    /// All vias.
    pub vias: bool,
    /// The vias with a larger drill than this, millimetres, when not all are kept.
    pub vias_larger_than: Option<f64>,
    /// Holes of any kind with a smaller drill than this are left out, millimetres.
    pub smallest: Option<f64>,
}

impl HoleFilter {
    /// Every hole.
    pub const ALL: Self = Self {
        mounting: true,
        pads: true,
        vias: true,
        vias_larger_than: None,
        smallest: None,
    };

    /// Whether a hole of this kind and drill, in millimetres, is kept.
    pub fn keeps(&self, kind: HoleKind, drill: f64) -> bool {
        let is_kind_kept = match kind {
            HoleKind::Mounting => self.mounting,
            HoleKind::Pad => self.pads,
            HoleKind::Via => self.vias || self.vias_larger_than.is_some_and(|d| drill > d),
        };
        is_kind_kept && self.smallest.is_none_or(|d| drill >= d)
    }

    /// The holes of a board that are kept.
    pub(super) fn chosen(&self, board: &Board) -> BTreeSet<HoleRef> {
        let single = single_pads(board);
        let mut out = BTreeSet::new();
        let mut add = |hole: HoleRef, drill: i64| {
            let kind = kind_with(board, &single, hole);
            if kind.is_some_and(|kind| self.keeps(kind, drill as f64 / 1e6)) {
                out.insert(hole);
            }
        };
        for (i, pad) in board.pads.iter().enumerate() {
            if let Some(drill) = pad.drill {
                add(HoleRef::Pad(i), drill.diameter);
            }
        }
        for (i, via) in board.vias.iter().enumerate() {
            add(HoleRef::Via(i), via.drill);
        }
        for (i, hole) in board.holes.iter().enumerate() {
            add(HoleRef::Hole(i), hole.drill.diameter);
        }
        out
    }
}

/// What a hole of a board is for. `None` when the board has no such hole.
///
/// Boards do not say which holes are for screws. A hole without plating is, and so is one of at least 2 mm
/// that stands alone or in a part whose pads all have one number, as the footprints of mounting holes do.
/// Files for fabrication do not say what a plated hole without a pad is for: up to 0.5 mm it is taken for a via.
pub fn hole_kind(board: &Board, hole: HoleRef) -> Option<HoleKind> {
    kind_with(board, &single_pads(board), hole)
}

/// The components whose pads all have the same number.
fn single_pads(board: &Board) -> BTreeSet<ComponentId> {
    let mut numbers: BTreeMap<ComponentId, Option<&str>> = BTreeMap::new();
    for pad in &board.pads {
        let Some(component) = pad.component else {
            continue;
        };
        numbers
            .entry(component)
            .and_modify(|number| *number = number.filter(|n| *n == pad.number))
            .or_insert(Some(&pad.number));
    }
    let single = numbers.into_iter().filter(|(_, number)| number.is_some());
    single.map(|(component, _)| component).collect()
}

fn kind_with(board: &Board, single: &BTreeSet<ComponentId>, hole: HoleRef) -> Option<HoleKind> {
    Some(match hole {
        HoleRef::Via(i) => {
            board.vias.get(i)?;
            HoleKind::Via
        }
        HoleRef::Pad(i) => {
            let pad = board.pads.get(i)?;
            let drill = pad.drill?;
            let is_alone = pad.component.is_none_or(|c| single.contains(&c));
            if !pad.has_plated_hole() || (is_alone && drill.diameter >= LEAST_MOUNTING) {
                HoleKind::Mounting
            } else {
                HoleKind::Pad
            }
        }
        HoleRef::Hole(i) => {
            let drill = board.holes.get(i)?.drill;
            if !drill.plated || drill.diameter >= LEAST_MOUNTING {
                HoleKind::Mounting
            } else if drill.diameter <= WIDEST_VIA {
                HoleKind::Via
            } else {
                HoleKind::Pad
            }
        }
    })
}
