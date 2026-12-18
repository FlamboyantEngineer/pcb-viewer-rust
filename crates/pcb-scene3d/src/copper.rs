//! Physical copper placement shared by tracks, artwork, pad stacks and via barrels.

use ecad_model::Board;
use ecad_model::board::{Pad, PadCopper, PadShape};
use ecad_model::layer::{Layer, Side, StackMaterial};

use crate::levels::Levels;

pub(super) struct Foil {
    pub layer: Layer,
    /// The outer surface of an outer foil, the centre of an inner one.
    pub z: f64,
    /// The board face an outer foil forms in its section; `None` for an inner foil.
    pub face: Option<Side>,
    pub negative_plane: bool,
}

/// Outer foils lie on the laminate faces of `levels`. Inner foils use their centres in the
/// authored core, measured below the top foil; mask and silk are not part of that depth. If
/// the stack is incomplete, or has no dielectric thickness (so the body does not come from
/// it either, [`Levels::stackup_body`]), inner foils are spaced evenly through the body.
pub(super) fn stack(board: &Board, levels: &Levels) -> Vec<Foil> {
    let mut depth = 0.0;
    let mut top_foil = None;
    let mut authored = Vec::new();
    for entry in &board.stackup {
        if matches!(
            entry.material,
            StackMaterial::Copper | StackMaterial::Dielectric
        ) {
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
            }
        })
        .collect()
}

/// A mounting hole with no annulus must not leave a sliver of metal when the
/// independently tessellated pad and drill have slightly different vertices.
pub(super) fn has_land(pad: &Pad, face: &PadCopper) -> bool {
    let Some(drill) = pad.drill else { return true };
    let w = face.size.width;
    let h = face.size.height;
    let slot = drill.slot_length.unwrap_or(0).max(drill.diameter);
    drill.diameter <= 0
        || face.offset != drill.offset
        || matches!(face.shape, PadShape::Custom { .. })
        || w.max(h) > slot
        || w.min(h) > drill.diameter
}
