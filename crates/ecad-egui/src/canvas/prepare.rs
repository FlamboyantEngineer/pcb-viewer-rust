//! Preparing a large board is independent per layer. Layer order must remain
//! stable because visibility, picking and drawing use the original indices.

use ecad_draw::DrawLayer;
use pcb_scene3d::jobs;

/// `make` of each layer and its position in `layers`, in the order of `layers`.
pub(super) fn indexed<T: Send>(
    layers: &[&DrawLayer],
    make: impl Fn(usize, &DrawLayer) -> T + Sync,
) -> Vec<T> {
    // A few items are ready before a thread is. A small batch of workers also limits the number of overlay
    // graphs in memory at once.
    let is_large = layers.iter().map(|l| l.items.len()).sum::<usize>() >= 2048;
    let threads = if is_large { jobs::threads().min(4) } else { 1 };
    // Start the expensive unions first.
    let mut order = (0..layers.len()).collect::<Vec<_>>();
    order.sort_unstable_by_key(|&i| {
        std::cmp::Reverse((layers[i].needs_coverage_mesh(), layers[i].items.len()))
    });
    jobs::run_indexed(&order, threads, |i| make(i, layers[i]))
}

#[cfg(test)]
#[test]
fn parallel_layer_order_is_stable_for_picking_and_visibility() {
    use ecad_draw::{Item, LayerKind, Prim, Rgba};
    let layers = (0..12)
        .map(|i| {
            let kind = if i % 3 == 0 {
                LayerKind::Copper
            } else {
                LayerKind::SolderMask
            };
            let mut layer = DrawLayer::new(i.to_string(), "test", kind, Rgba([1, 2, 3, 255]), true);
            // Together enough for several threads.
            let dot = Prim::Circle {
                center: [0.0; 2],
                radius: 1.0,
                width: 0.0,
            };
            layer.items = vec![Item::new(dot); 200];
            layer
        })
        .collect::<Vec<_>>();
    let refs: Vec<&DrawLayer> = layers.iter().collect();
    let result = indexed(&refs, |_, l| l.key.clone());
    assert_eq!(
        result,
        layers.iter().map(|l| l.key.clone()).collect::<Vec<_>>()
    );
}
