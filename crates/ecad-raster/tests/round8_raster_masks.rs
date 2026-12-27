//! Masks, courtyards, keep-outs and board edges in corner cases.

mod round8_raster_common;

use ecad_draw::Bounds;
use ecad_model::board::KeepOut;
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::{Board, Layer, Side};
use ecad_raster::checks::{
    CourtyardRequest, EdgeRequest, KeepoutRequest, courtyards, edge, keepouts,
};
use ecad_raster::{Frame, FrameSpec, ImageSpec, ItemKind, Mask, layer_mask, render_styled};
use round8_raster_common::{base, courtyard, graphic, track, via, window, zone};

const TOP: Layer = Layer::TOP_COPPER;

fn routed() -> Board {
    let mut b = base(&["GND", "SIG"]);
    b.tracks.push(track(TOP, 1, [5.0, 10.0], [35.0, 10.0]));
    b
}

/// RA8-1: a courtyard of any size in pixels is checked.
#[test]
fn courtyards_larger_than_the_window_are_checked() {
    let mut b = routed();
    courtyard(&mut b, [10.0, 5.0, 20.0, 15.0]);
    let at = |w: Option<[f32; 4]>, mirrored| {
        let request = CourtyardRequest {
            frame: FrameSpec {
                mirrored,
                ..window(w)
            },
            ..CourtyardRequest::default()
        };
        let r = courtyards(&b, &request).unwrap();
        assert_eq!(r.components_checked, 1);
        assert_eq!(r.total, r.hits.len());
        r.hits.first().map_or(0.0, |h| h.area_mm2)
    };
    for mirrored in [false, true] {
        for (w, area) in [
            (None, 2.0),
            (Some([14.0, 9.0, 2.0, 2.0]), 0.4),
            (Some([14.5, 9.5, 1.0, 1.0]), 0.2),
            // Half inside: the courtyard ends 0.025 mm right of x = 20.
            (Some([19.5, 9.5, 1.0, 1.0]), 0.105),
            // Beside it.
            (Some([20.5, 9.5, 1.0, 1.0]), 0.0),
        ] {
            let got = at(w, mirrored);
            assert!((got - area).abs() <= 0.03 * area.max(0.1), "{w:?} {got}");
        }
    }
}

/// RA8-5: a circle drawn with a pen wider than itself is a full dot.
#[test]
fn a_circle_with_a_wide_pen_has_no_hole() {
    let layer = Layer::Silkscreen(Side::Top);
    let mut b = base(&[]);
    for px_per_mm in [2.0, 20.0, 50.0] {
        let area = Bounds {
            min: [0.0, 0.0],
            max: [20.0, 20.0],
        };
        let f = Frame::with_scale(area, px_per_mm).unwrap();
        let c = f.pixel_center(f.width / 2, f.height / 2);
        let center = Point::from_mm(f64::from(c[0]), f64::from(c[1]));
        for (radius, width) in [(0.1, 1.0), (0.3, 1.0), (0.5, 1.0), (0.02, 0.05)] {
            let shape = Shape::Circle {
                center,
                radius: mm(radius),
            };
            b.graphics = vec![graphic(layer, shape, width, None)];
            let m = layer_mask(&b, &f, layer, None, None);
            assert!(m.at(&f, c), "r {radius} w {width} at {px_per_mm} px/mm");
            if px_per_mm > 10.0 && width > 0.5 {
                let r = (radius + width / 2.0) as f32;
                let disc = std::f32::consts::PI * r * r;
                let ratio = m.area_mm2(&f) / disc;
                assert!((ratio - 1.0).abs() < 0.03, "r {radius}: {ratio}");
                let i = render_styled(&b, &f, &ImageSpec::default()).unwrap();
                let at = |p| {
                    let (x, y) = f.pixel_of(p).unwrap();
                    i.pixel(x, y)
                };
                assert_eq!(at(c), at([c[0] + radius as f32, c[1]]));
                assert_ne!(at(c), at([c[0] + 2.0, c[1]]));
            }
        }
    }
    // A thinner pen leaves the ring open.
    let f = Frame::with_scale(
        Bounds {
            min: [0.0, 0.0],
            max: [20.0, 20.0],
        },
        20.0,
    )
    .unwrap();
    let shape = Shape::Circle {
        center: Point::from_mm(10.0, 10.0),
        radius: mm(1.0),
    };
    b.graphics = vec![graphic(layer, shape, 1.0, None)];
    let m = layer_mask(&b, &f, layer, None, None);
    assert!(!m.at(&f, [10.0, 10.0]) && m.at(&f, [11.0, 10.0]));
}

/// RA8-9: an outline without area has no edge to measure from.
#[test]
fn an_outline_without_area_is_no_outline() {
    let mut b = routed();
    let point = |x, y| Point::from_mm(x, y);
    for outline in [
        Contour::rect(point(0.0, 0.0), point(40.0, 0.0)),
        Contour::rect(point(1.0, 1.0), point(1.0, 1.0)),
    ] {
        b.outlines = vec![outline];
        let request = EdgeRequest {
            frame: window(Some([-2.0, -2.0, 44.0, 24.0])),
            ..EdgeRequest::default()
        };
        assert_eq!(edge(&b, &request).unwrap_err().code, "no_outline");
    }
    // A window beside the board is not that case.
    let mut b = routed();
    b.tracks.push(track(TOP, 1, [50.0, 10.0], [55.0, 10.0]));
    let request = EdgeRequest {
        frame: window(Some([48.0, 5.0, 10.0, 10.0])),
        ..EdgeRequest::default()
    };
    assert_eq!(edge(&b, &request).unwrap().nets[0].min_mm, 0.0);
}

/// RA8-10: an extreme scale gives a result, not an overflow.
#[test]
fn a_vanishing_window_does_not_overflow() {
    let mut b = routed();
    courtyard(&mut b, [10.0, 5.0, 20.0, 15.0]);
    let mut z = zone(Layer::KeepOut, 0, [10.0, 5.0, 20.0, 15.0]);
    z.keepout = Some(KeepOut::ALL);
    b.zones.push(z);
    for w in [[0.0, 0.0, 1e-20, 1e-20], [-1e30, -1e30, 2e30, 2e30]] {
        let frame = window(Some(w));
        let request = CourtyardRequest {
            frame: frame.clone(),
            ..CourtyardRequest::default()
        };
        let courtyard = courtyards(&b, &request);
        assert!(courtyard.is_ok(), "{w:?} {courtyard:?}");
        let request = KeepoutRequest {
            frame,
            ..KeepoutRequest::default()
        };
        let keepout = keepouts(&b, &request);
        assert!(keepout.is_ok(), "{w:?} {keepout:?}");
    }
}

/// RA8-12: a frame that ends at the board edge shows that edge.
#[test]
fn a_frame_without_margin_measures_the_board_edge() {
    let b = routed();
    let at = |margin_mm| {
        let request = EdgeRequest {
            frame: FrameSpec {
                margin_mm,
                ..FrameSpec::default()
            },
            ..EdgeRequest::default()
        };
        let r = edge(&b, &request).unwrap();
        assert!(!r.nets[0].capped, "margin {margin_mm}: {:?}", r.nets);
        (r.nets[0].min_mm, r.frame.mm_per_px())
    };
    let ((tight, px), (wide, _)) = (at(0.0), at(2.0));
    assert!((tight - wide).abs() < 1.5 * px, "{tight} {wide}");
}

/// RA8-13: a layer named twice counts once, and no point is no pixel.
#[test]
fn repeated_layers_and_points_that_are_not_numbers() {
    let mut b = routed();
    courtyard(&mut b, [10.0, 5.0, 20.0, 15.0]);
    let area = |layers| {
        let request = CourtyardRequest {
            layers: Some(layers),
            ..CourtyardRequest::default()
        };
        courtyards(&b, &request).unwrap().hits[0].area_mm2
    };
    assert_eq!(area(vec![TOP]), area(vec![TOP, Layer::BOTTOM_COPPER, TOP]));
    let f = Frame::for_board(&b, &FrameSpec::default()).unwrap();
    let mut m = Mask::new(&f);
    m.bits[0] = true;
    assert!(m.at(&f, f.pixel_center(0, 0)));
    assert!(!m.at(&f, [f32::NAN, f32::NAN]));
    assert!(!m.at(&f, [f.min[0] - 0.001, f.max[1]]));
}

/// PV-RAST-2.9: a drill mask has the holes of the chosen nets and kinds alone.
#[test]
fn a_drill_mask_keeps_the_chosen_holes() {
    let mut b = base(&["A", "B"]);
    b.vias.extend([via(10.0, 10.0, 0), via(30.0, 10.0, 1)]);
    b.holes.push(ecad_model::board::Hole {
        position: Point::from_mm(20.0, 10.0),
        drill: ecad_model::board::Drill {
            diameter: mm(1.0),
            ..Default::default()
        },
        ..Default::default()
    });
    let f = Frame::for_board(&b, &FrameSpec::default()).unwrap();
    let holes = |nets: Option<&[usize]>, kinds: Option<&[ItemKind]>| {
        let nets = nets.map(|n| n.iter().copied().collect());
        let m = layer_mask(&b, &f, Layer::Drill, nets.as_ref(), kinds);
        [10.0, 20.0, 30.0].map(|x| m.at(&f, [x, 10.0]))
    };
    assert_eq!(holes(None, None), [true; 3]);
    assert_eq!(holes(Some(&[0]), None), [true, false, false]);
    assert_eq!(holes(None, Some(&[ItemKind::Via])), [true, false, true]);
    assert_eq!(holes(None, Some(&[ItemKind::Other])), [false, true, false]);
    assert_eq!(holes(None, Some(&[ItemKind::Pad])), [false; 3]);
}
