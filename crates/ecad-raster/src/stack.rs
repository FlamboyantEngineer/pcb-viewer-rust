//! Copper layers in the stack and their neighbours.

use ecad_model::layer::StackMaterial;
use ecad_model::{Board, Layer};

/// Copper layers top to bottom with the depth of each, in millimetres from the top copper,
/// taken from the stackup when it lists the copper, else `None`.
pub fn copper_stack(board: &Board) -> Vec<(Layer, Option<f64>)> {
    let copper = board.copper_layers();
    let mut depths = Vec::new();
    let mut z = 0.0f64;
    for e in &board.stackup {
        let t = ecad_model::geometry::to_mm(e.thickness.max(0));
        if e.material == StackMaterial::Copper {
            depths.push((e.layer, z + t / 2.0));
        }
        // Depth starts at the first foil and includes bonding films between foils.
        if !depths.is_empty() && e.material.structural() {
            z += t;
        }
    }
    // Incomplete or reordered foils cannot give a reliable nearest plane.
    let known = depths.len() == copper.len()
        && depths.iter().zip(&copper).all(|((l, _), &c)| *l == Some(c))
        && depths.windows(2).all(|p| p[0].1 < p[1].1);
    copper
        .into_iter()
        .enumerate()
        .map(|(i, l)| (l, known.then(|| depths[i].1)))
        .collect()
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
    use ecad_model::layer::StackEntry;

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
