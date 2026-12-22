//! A net's margins tell plane edges from the border of a window.

mod round8_raster_common;

use ecad_model::Layer;
use ecad_raster::FrameSpec;
use round8_raster_common::{base, check, track, window, zone};

/// RA8-8.
#[test]
fn a_summary_says_which_margins_are_bounds() {
    let mut b = base(&["GND", "SIG"]);
    b.zones
        .push(zone(Layer::BOTTOM_COPPER, 0, [1.0, 1.0, 39.0, 19.0]));
    for y in [10.0, 1.6] {
        b.tracks
            .push(track(Layer::TOP_COPPER, 1, [5.0, y], [35.0, y]));
    }
    let net = |frame: FrameSpec| check(&b, &[1], frame).pairs[0].nets[0].clone();
    let whole = net(FrameSpec::default());
    // Left of both tracks the plane goes on past the search distance. The lower track is
    // 0.5 mm from the lower edge of the plane.
    assert_eq!((whole.min_left_mm, whole.left_capped), (Some(1.0), true));
    assert!(!whole.right_capped);
    assert!(
        (whole.min_right_mm.unwrap() - 0.5).abs() < 0.05,
        "{whole:?}"
    );
    // The window's upper border is 0.05 mm from the upper track.
    let close = net(window(Some([4.0, 0.0, 20.0, 10.15])));
    assert!(close.left_capped && close.min_left_mm.unwrap() < 0.1);
    // Its lower border is nearer to the upper track than the plane's edge is to the lower
    // one, which counts because it was measured.
    let mut b2 = b.clone();
    b2.tracks[0] = track(Layer::TOP_COPPER, 1, [5.0, 1.0], [35.0, 1.0]);
    b2.tracks[1] = track(Layer::TOP_COPPER, 1, [5.0, 18.4], [35.0, 18.4]);
    b2.zones[0] = zone(Layer::BOTTOM_COPPER, 0, [1.0, 0.0, 39.0, 19.0]);
    let r = check(&b2, &[1], window(Some([4.0, 0.7, 20.0, 19.3])));
    let n = &r.pairs[0].nets[0];
    assert!(n.right_capped && n.min_right_mm.unwrap() < 0.25, "{n:?}");
    assert!(!n.left_capped, "{n:?}");
    assert!((n.min_left_mm.unwrap() - 0.5).abs() < 0.05, "{n:?}");
}
