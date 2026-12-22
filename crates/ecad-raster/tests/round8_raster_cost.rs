//! The time of `return_path` with every net requested.

mod round8_raster_common;

use std::time::{Duration, Instant};

use ecad_raster::FrameSpec;
use ecad_raster::checks::{ReturnPathRequest, return_path};
use round8_raster_common::{base, track};

/// RA8-6: the work follows the tracks, not nets × tracks: 4000 nets with 15 tracks each
/// would look at 3.4 billion tracks.
#[test]
fn return_path_of_every_net_is_linear() {
    let n = 4000;
    let names: Vec<String> = (0..n).map(|i| format!("N{i}")).collect();
    let mut b = base(&names.iter().map(String::as_str).collect::<Vec<_>>());
    b.copper_layer_count = 8;
    let layers = b.copper_layers();
    for i in 0..n * 15 {
        let x = 1.0 + (i % 380) as f64 * 0.1;
        let layer = layers[i % layers.len()];
        b.tracks.push(track(layer, i % n, [x, 1.0], [x, 1.05]));
    }
    let start = Instant::now();
    let r = return_path(
        &b,
        &ReturnPathRequest {
            frame: FrameSpec {
                max_width: 100,
                max_height: 100,
                ..FrameSpec::default()
            },
            nets: (0..n).collect(),
            no_images: true,
            ..ReturnPathRequest::default()
        },
    )
    .unwrap();
    let took = start.elapsed();
    assert_eq!(r.pairs.len(), 14);
    let checked: usize = r.pairs.iter().flat_map(|p| &p.nets).count();
    assert!(checked >= n, "{checked}");
    assert!(took < Duration::from_secs(30), "{took:?}");
}
