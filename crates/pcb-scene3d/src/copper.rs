//! Physical copper placement shared by tracks, artwork, pad stacks and via barrels.

use ecad_model::Board;
use ecad_model::layer::{Layer, Side, StackEntry, StackMaterial};

use crate::levels::Levels;

pub(super) struct Foil {
    pub layer: Layer,
    /// The outer surface of an outer foil, the centre of an inner one.
    pub z: f64,
    /// The board face an outer foil forms in its section; `None` for an inner foil.
    pub face: Option<Side>,
    pub negative_plane: bool,
    /// Whether the board has it. The bare face of a board with one copper layer stands in the list
    /// too, for it bounds spans and carries mask and silkscreen; it has no copper and no thickness.
    pub is_real: bool,
}

/// Whether a face of the board has no copper: a layer that the board does not count, its stack-up does not
/// list and nothing is drawn on. A pad or via through all layers has no land there.
pub(super) fn is_bare(board: &Board, side: Side) -> bool {
    let layer = match side {
        Side::Top => Layer::TOP_COPPER,
        Side::Bottom => Layer::BOTTOM_COPPER,
    };
    let is_row = |r: &StackEntry| r.material == StackMaterial::Copper && r.layer == Some(layer);
    // A count of 0 says nothing: most boards have two.
    let is_counted = board.copper_layer_count == 0 || board.copper_layers().contains(&layer);
    !is_counted && !board.stackup.iter().any(is_row) && board.items_on_copper(layer) == 0
}

/// Outer foils lie on the laminate faces of `levels`. Inner foils use their centres in the
/// authored core, measured below the top foil; mask and silk are not part of that depth. If
/// the stack is incomplete, or has no structural spacing (so the body does not come from
/// it either, [`Levels::stackup_body`]), inner foils are spaced evenly through the body.
pub(super) fn stack(board: &Board, levels: &Levels) -> Vec<Foil> {
    let mut depth = 0.0;
    let mut top_foil = None;
    let mut authored = Vec::new();
    for entry in &board.stackup {
        if entry.material.structural() {
            let height = entry.thickness.max(0) as f64;
            if entry.material == StackMaterial::Copper {
                top_foil.get_or_insert(height);
                authored.push((entry.layer, depth + height / 2.0));
            }
            depth += height;
        }
    }
    let mut layers = board.copper_layers();
    if layers.len() < 2 {
        layers.push(Layer::BOTTOM_COPPER);
    }
    let physical = depth > 0.0
        && Levels::stackup_body(board).is_some()
        && authored.len() == layers.len()
        && authored
            .iter()
            .zip(&layers)
            .all(|((l, _), &layer)| *l == Some(layer))
        && authored.windows(2).all(|pair| pair[0].1 < pair[1].1);
    let laminate = levels.laminate(Side::Top);
    layers
        .iter()
        .enumerate()
        .map(|(index, &layer)| {
            let z = match layer.side() {
                Some(side) => levels.copper(side),
                None if physical => laminate - (authored[index].1 - top_foil.unwrap_or(0.0)) / 1e6,
                None => laminate - levels.body() * index as f64 / (layers.len() - 1) as f64,
            };
            Foil {
                layer,
                z,
                face: layer.side(),
                negative_plane: ecad_draw::board::is_negative_plane(board, layer),
                is_real: layer.side().is_none_or(|side| !is_bare(board, side)),
            }
        })
        .collect()
}
