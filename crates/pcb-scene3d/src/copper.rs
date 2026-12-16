//! Physical copper placement shared by tracks, artwork, pad stacks and via barrels.

use ecad_model::Board;
use ecad_model::board::{Pad, PadCopper, PadShape};
use ecad_model::layer::{Layer, Side, StackMaterial};

use crate::{Z_COPPER, Z_OPEN};

// Slightly above exposed copper to avoid coincident surfaces for a via in a pad.
const Z_RING: f64 = Z_OPEN + 0.0015;

pub(super) struct Foil {
    pub layer: Layer,
    pub z: f64,
    pub negative_plane: bool,
    relief: f64,
}

impl Foil {
    pub fn ring_z(&self) -> f64 {
        self.z + self.relief
    }
}

/// Use the centres of copper foils in the authored core. Exclude mask and silk
/// from the depth scale. If the stack is incomplete, space inner foils evenly.
pub(super) fn stack(board: &Board, thickness: f64) -> Vec<Foil> {
    let mut depth = 0.0;
    let mut authored = Vec::new();
    for entry in &board.stackup {
        if matches!(
            entry.material,
            StackMaterial::Copper | StackMaterial::Dielectric
        ) {
            let height = entry.thickness.max(0) as f64;
            if entry.material == StackMaterial::Copper {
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
        && authored.len() == layers.len()
        && authored
            .iter()
            .zip(&layers)
            .all(|((l, _), &layer)| *l == Some(layer))
        && authored.windows(2).all(|pair| pair[0].1 < pair[1].1);
    let half = thickness / 2.0;
    layers
        .iter()
        .enumerate()
        .map(|(index, &layer)| {
            let (z, relief) = match layer.side() {
                Some(Side::Top) => (half + Z_COPPER, Z_RING - Z_COPPER),
                Some(Side::Bottom) => (-half - Z_COPPER, Z_COPPER - Z_RING),
                None => {
                    let (fraction, gap) = if physical {
                        (
                            authored[index].1 / depth,
                            (authored[index].1 - authored[index - 1].1) / depth,
                        )
                    } else {
                        let gap = 1.0 / (layers.len() - 1) as f64;
                        (index as f64 * gap, gap)
                    };
                    // Keep each via ring clear of its foil even in a dense stack.
                    (
                        thickness * (0.5 - fraction),
                        (gap * thickness * 0.1).min(0.001),
                    )
                }
            };
            Foil {
                layer,
                z,
                relief,
                negative_plane: layer.side().is_none() && board.negative_planes.contains(&layer),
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
