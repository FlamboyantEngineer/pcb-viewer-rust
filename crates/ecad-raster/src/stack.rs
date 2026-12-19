//! Copper layers in the stack and their neighbours.

use ecad_model::layer::StackMaterial;
use ecad_model::{Board, Layer};

/// Copper layers top to bottom with the depth of each, in millimetres from the top copper,
/// taken from the stackup when it lists the copper, else `None`.
pub fn copper_stack(board: &Board) -> Vec<(Layer, Option<f64>)> {
    let copper = board.copper_layers();
    let mut depth = std::collections::HashMap::new();
    let mut z = 0.0f64;
    for e in &board.stackup {
        let t = ecad_model::geometry::to_mm(e.thickness);
        if let Some(l) = e.layer.filter(|l| l.is_copper()) {
            depth.insert(l, z + t / 2.0);
        }
        // Depth is measured from the top copper: masks and silkscreen above it do not count.
        if (!depth.is_empty() || e.material == StackMaterial::Copper)
            && matches!(
                e.material,
                StackMaterial::Copper | StackMaterial::Dielectric
            )
        {
            z += t;
        }
    }
    let known = copper.iter().all(|l| depth.contains_key(l));
    copper
        .into_iter()
        .map(|l| (l, if known { depth.get(&l).copied() } else { None }))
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
