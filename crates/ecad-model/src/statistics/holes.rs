//! The holes of a board: how many of each kind, and those to plug.

use std::collections::HashSet;

use super::{DrillCount, HolesToPlug, PlugHole};
use crate::Owner;
use crate::board::{Board, Drill, ViaProtection};
use crate::geometry::{Contour, Coord, Point};
use crate::layer::{Layer, LayerSpan, StackMaterial};

/// One hole of a pad, a via or the board itself.
pub(super) struct Bore {
    pub owner: Owner,
    pub drill: Drill,
    /// Its centre.
    pub center: Point,
    pub span: LayerSpan,
    pub protection: ViaProtection,
    pub contour: Contour,
}

impl Bore {
    fn new(
        owner: Owner,
        drill: Drill,
        (position, rotation): (Point, f64),
        span: LayerSpan,
        protection: ViaProtection,
    ) -> Self {
        // A slot no longer than it is wide is a round hole.
        let slot_length = drill.slot_length.filter(|&l| l > drill.diameter);
        Self {
            owner,
            center: drill.center(position, rotation),
            contour: drill.contour(position, rotation),
            drill: Drill {
                slot_length,
                ..drill
            },
            span,
            protection,
        }
    }

    /// Whether it leaves an opening in the copper of `layer`. A cap closes the ends.
    pub fn opens(&self, layer: Layer) -> bool {
        let ends = [self.span.from, self.span.to];
        self.span.contains(layer) && !(self.protection.capped && ends.contains(&layer))
    }

    /// The area of the hole seen from above, square millimetres.
    fn area(&self) -> f64 {
        let width = self.drill.diameter as f64 / 1e6;
        let straight = self
            .drill
            .slot_length
            .map_or(0.0, |l| l as f64 / 1e6 - width);
        width * width * std::f64::consts::FRAC_PI_4 + straight * width
    }
}

/// Every hole with a size, each once: two at one place with one shape are drilled once.
pub(super) fn bores(board: &Board) -> Vec<Bore> {
    let open = ViaProtection::default();
    let pads = board.pads.iter().enumerate().filter_map(|(i, p)| {
        let drill = Drill {
            plated: p.has_plated_hole(),
            ..p.drill?
        };
        let at = (p.position, p.rotation);
        Some(Bore::new(
            Owner::Pad(i),
            drill,
            at,
            LayerSpan::THROUGH,
            open,
        ))
    });
    let vias = board.vias.iter().enumerate().map(|(i, v)| {
        let drill = Drill {
            diameter: v.drill,
            plated: true,
            ..Drill::default()
        };
        let at = (v.position, 0.0);
        Bore::new(Owner::Via(i), drill, at, v.span, v.protection)
    });
    let holes = board.holes.iter().enumerate().map(|(i, h)| {
        let span = h.span.unwrap_or(LayerSpan::THROUGH);
        let at = (h.position, 0.0);
        Bore::new(Owner::Hole(i), h.drill, at, span, h.protection)
    });
    let mut seen = HashSet::new();
    pads.chain(vias)
        .chain(holes)
        .filter(|b| b.drill.diameter > 0)
        .filter(|b| {
            let d = b.drill;
            // The box tells slots of different directions apart.
            let bounds = b.contour.bbox();
            let shape = (d.diameter, d.slot_length, d.plated);
            seen.insert((b.center, bounds.min, bounds.max, shape, b.span))
        })
        .collect()
}

/// Slots of one tool whose lengths differ by no more are the same: drill files round the two ends of a turned slot.
const SLOT_ROUNDING: u64 = 2_000;

/// The holes by plating, layers and size: plated ones first, through holes before others, then by size.
pub(super) fn drill_list(bores: &[Bore]) -> Vec<DrillCount> {
    let key = |d: &DrillCount| {
        let through = d.span == LayerSpan::THROUGH;
        let ends = (d.span.from, d.span.to);
        (!d.plated, !through, ends, d.diameter, d.slot_length)
    };
    let mut list: Vec<DrillCount> = Vec::new();
    for bore in bores {
        let one = DrillCount {
            diameter: bore.drill.diameter,
            slot_length: bore.drill.slot_length,
            plated: bore.drill.plated,
            span: bore.span,
            count: 1,
            holes: vec![bore.owner],
        };
        let at = list.partition_point(|row| key(row) < key(&one));
        let is_same = |row: &DrillCount| {
            let lengths = row.slot_length.zip(one.slot_length);
            let is_near = lengths.is_some_and(|(a, b)| a.abs_diff(b) <= SLOT_ROUNDING);
            let sizes = |d: &DrillCount| (d.plated, d.span, d.diameter);
            sizes(row) == sizes(&one) && (row.slot_length == one.slot_length || is_near)
        };
        // Rows of one tool are side by side, by length.
        let near = [Some(at), at.checked_sub(1)].into_iter().flatten();
        let row = near.into_iter().find(|&i| list.get(i).is_some_and(is_same));
        if let Some(row) = row.and_then(|i| list.get_mut(i)) {
            row.count += 1;
            row.holes.push(bore.owner);
        } else {
            list.insert(at, one);
        }
    }
    list
}

/// The depth of a hole from the outer face of its first copper layer to that of its last. `None` for a blind or
/// buried hole on a board whose layers have no known thickness.
fn depth(board: &Board, span: LayerSpan) -> Option<Coord> {
    let foil = |layer| {
        let is_foil = |e: &crate::layer::StackEntry| {
            e.material == StackMaterial::Copper && e.layer == Some(layer)
        };
        board.stackup.iter().position(is_foil)
    };
    let from_layers = || {
        let (a, b) = (foil(span.from)?, foil(span.to)?);
        let between = board.stackup[a.min(b)..=a.max(b)]
            .iter()
            .filter(|e| e.material.structural());
        let thicknesses: Vec<Coord> = between.map(|e| e.thickness).collect();
        let known = thicknesses.iter().all(|&t| t > 0);
        known.then(|| thicknesses.iter().sum())
    };
    let whole = || (span == LayerSpan::THROUGH).then(|| super::thickness(board).value);
    from_layers().or_else(whole)
}

/// The holes that the source says are filled or plugged. `None` when it says of no hole how it is closed.
pub(super) fn to_plug(board: &Board, bores: &[Bore]) -> Option<HolesToPlug> {
    if bores.iter().all(|b| b.protection.is_none()) {
        return None;
    }
    let is_plugged = |b: &&Bore| b.protection.filled || b.protection.plugged.contains(&true);
    let holes: Vec<PlugHole> = bores
        .iter()
        .filter(is_plugged)
        .map(|b| {
            let depth = depth(board, b.span);
            PlugHole {
                owner: b.owner,
                position: b.center,
                diameter: b.drill.diameter,
                slot_length: b.drill.slot_length,
                span: b.span,
                protection: b.protection,
                depth,
                volume_mm3: depth.map(|d| b.area() * d as f64 / 1e6),
            }
        })
        .collect();
    Some(HolesToPlug {
        volume_mm3: holes.iter().map(|h| h.volume_mm3).sum(),
        holes,
    })
}
