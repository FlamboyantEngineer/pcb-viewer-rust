//! Copper layers in the stack and their neighbours.

use ecad_model::{Board, Layer};

/// Copper layers top to bottom with the depth of each, in millimetres from the top copper,
/// taken from the stackup when it lists the copper, else `None`.
pub fn copper_stack(board: &Board) -> Vec<(Layer, Option<f64>)> {
    if let Some(heights) = ecad_model::length::stackup_copper_heights(board) {
        heights
            .into_iter()
            .map(|(l, z)| (l, Some(z / 1e6)))
            .collect()
    } else {
        board
            .copper_layers()
            .into_iter()
            .map(|l| (l, None))
            .collect()
    }
}

/// The copper layers a signal on `layer` returns its current on: the nearest copper layer
/// above and below. With stackup depths, only the nearer one, or both when they are within
/// 10 % of each other; without, both.
pub fn reference_layers(board: &Board, layer: Layer) -> Vec<Layer> {
    let stack = copper_stack(board);
    let Some(i) = stack.iter().position(|(l, _)| *l == layer) else {
        return Vec::new();
    };
    let above = i.checked_sub(1).map(|j| stack[j]);
    let below = stack.get(i + 1).copied();
    match (above, below) {
        (Some((a, Some(za))), Some((b, Some(zb)))) => {
            let z = stack[i].1.unwrap_or_default();
            let (da, db) = (z - za, zb - z);
            if (da - db).abs() <= 0.1 * da.max(db) {
                vec![a, b]
            } else if da < db {
                vec![a]
            } else {
                vec![b]
            }
        }
        (a, b) => a.into_iter().chain(b).map(|(l, _)| l).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::layer::{StackEntry, StackMaterial};

    #[test]
    fn bonding_films_affect_the_nearest_plane_and_reordered_foils_fall_back() {
        let entry = |material, layer, thickness| StackEntry {
            material,
            layer,
            thickness,
            ..StackEntry::default()
        };
        let mut board = Board {
            copper_layer_count: 3,
            stackup: vec![
                entry(StackMaterial::SolderMask, None, 25_000),
                entry(StackMaterial::Copper, Some(Layer::TOP_COPPER), 35_000),
                entry(StackMaterial::Adhesive, None, 200_000),
                entry(StackMaterial::Copper, Some(Layer::Copper(1)), 35_000),
                entry(StackMaterial::Dielectric, None, 100_000),
                entry(StackMaterial::Copper, Some(Layer::BOTTOM_COPPER), 35_000),
            ],
            ..Board::default()
        };
        let stack = copper_stack(&board);
        assert!((stack[1].1.unwrap() - 0.2525).abs() < 1e-9);
        assert_eq!(
            reference_layers(&board, Layer::Copper(1)),
            [Layer::BOTTOM_COPPER]
        );
        board.stackup.swap(1, 3);
        assert_eq!(
            reference_layers(&board, Layer::Copper(1)),
            [Layer::TOP_COPPER, Layer::BOTTOM_COPPER]
        );
    }
}
