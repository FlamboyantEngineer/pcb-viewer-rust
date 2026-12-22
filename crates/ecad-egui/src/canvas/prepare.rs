//! Preparing a large board is independent per layer. Layer order must remain
//! stable because visibility, picking and drawing use the original indices.

use ecad_draw::DrawLayer;

pub(super) fn layers<T: Send>(
    layers: &[&DrawLayer],
    make: impl Fn(&DrawLayer) -> T + Sync,
) -> Vec<T> {
    indexed(layers, |_, l| make(l))
}

/// [`layers`], telling `make` each layer's position in `layers` too.
pub(super) fn indexed<T: Send>(
    layers: &[&DrawLayer],
    make: impl Fn(usize, &DrawLayer) -> T + Sync,
) -> Vec<T> {
    if layers.len() > 1 && layers.iter().map(|l| l.items.len()).sum::<usize>() >= 2048 {
        let jobs = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(4)
            .min(layers.len());
        if jobs > 1 {
            return parallel(layers, make, jobs);
        }
    }
    layers.iter().enumerate().map(|(i, l)| make(i, l)).collect()
}

fn parallel<T: Send>(
    layers: &[&DrawLayer],
    make: impl Fn(usize, &DrawLayer) -> T + Sync,
    jobs: usize,
) -> Vec<T> {
    // Start the expensive unions first. A small batch of workers also limits the
    // number of overlay graphs in memory at once.
    let mut order = (0..layers.len()).collect::<Vec<_>>();
    order.sort_unstable_by_key(|&i| {
        std::cmp::Reverse((layers[i].needs_coverage_mesh(), layers[i].items.len()))
    });
    pcb_scene3d::jobs::run_indexed(&order, jobs, |i| make(i, layers[i]))
}

#[cfg(test)]
#[test]
fn parallel_layer_order_is_stable_for_picking_and_visibility() {
    use ecad_draw::{LayerKind, Rgba};
    let layers = (0..12)
        .map(|i| {
            let kind = if i % 3 == 0 {
                LayerKind::Copper
            } else {
                LayerKind::SolderMask
            };
            DrawLayer::new(i.to_string(), "test", kind, Rgba([1, 2, 3, 255]), true)
        })
        .collect::<Vec<_>>();
    let refs: Vec<&DrawLayer> = layers.iter().collect();
    let result = parallel(&refs, |_, l| l.key.clone(), 4);
    assert_eq!(
        result,
        layers.iter().map(|l| l.key.clone()).collect::<Vec<_>>()
    );
}
