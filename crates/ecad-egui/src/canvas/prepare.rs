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
    #[cfg(not(target_arch = "wasm32"))]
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

#[cfg(not(target_arch = "wasm32"))]
fn parallel<T: Send>(
    layers: &[&DrawLayer],
    make: impl Fn(usize, &DrawLayer) -> T + Sync,
    jobs: usize,
) -> Vec<T> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Start the expensive unions first. A small batch of workers also limits the
    // number of overlay graphs in memory at once.
    let mut order = (0..layers.len()).collect::<Vec<_>>();
    order.sort_unstable_by_key(|&i| {
        std::cmp::Reverse((layers[i].needs_coverage_mesh(), layers[i].items.len()))
    });
    let next = AtomicUsize::new(0);
    let run = || {
        let mut results = Vec::new();
        while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
            results.push((i, make(i, layers[i])));
        }
        results
    };
    std::thread::scope(|scope| {
        let workers = (1..jobs)
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, run).ok())
            .collect::<Vec<_>>();
        // If the host cannot start a helper, the caller drains its work too.
        let mut results = run();
        for worker in workers {
            results.extend(worker.join().expect("layer preparation worker panicked"));
        }
        results.sort_unstable_by_key(|(i, _)| *i);
        results.into_iter().map(|(_, mesh)| mesh).collect()
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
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
