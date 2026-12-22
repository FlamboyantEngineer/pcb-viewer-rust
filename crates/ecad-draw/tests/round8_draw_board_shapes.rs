//! Curves within the promised tolerance, and angles that are not numbers.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::tess::Mesh2;
use ecad_draw::{Prim, Pt, dash_prim, flatten_shape};
use ecad_model::Board;
use ecad_model::board::{Drill, Pad, PadShape};
use ecad_model::geometry::{Dash, Point, Shape, Size, mm};
use ecad_model::layer::LayerSpan;

fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

/// The largest distance of a chord's middle from the circle of radius `r` about the origin.
fn sag(points: &[Pt], r: f64) -> f64 {
    points
        .windows(2)
        .map(|w| {
            let mid = [0, 1].map(|k| f64::from(w[0][k] + w[1][k]) / 2.0);
            (r - mid[0].hypot(mid[1])).abs()
        })
        .fold(0.0, f64::max)
}

#[test]
fn large_curves_stay_within_the_tolerance() {
    let r = 30.0;
    let ellipse = Shape::Ellipse {
        center: Point::ZERO,
        radius_x: mm(r),
        radius_y: mm(r),
        rotation: 20.0,
    };
    let mut ring = flatten_shape(&ellipse).rings.remove(0);
    ring.push(ring[0]);
    assert!(sag(&ring, r) <= 0.0055, "ellipse: {}", sag(&ring, r));
    // The control points of a quarter circle, within 0.03 % of the radius (8 µm at 30 mm)
    // of the arc: compare with the curve itself, sampled finely.
    let k = r * 0.552_284_749_8;
    let c = [[r, 0.0], [r, k], [k, r], [0.0, r]];
    let points = c.map(|q| p(q[0], q[1]));
    let ring = flatten_shape(&Shape::Bezier { points }).rings.remove(0);
    let steps = (ring.len() - 1) as f64;
    for (i, w) in ring.windows(2).enumerate() {
        let t = (i as f64 + 0.5) / steps;
        let u = 1.0 - t;
        let weights = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        let off = [0, 1].map(|k| {
            let on: f64 = (0..4).map(|j| weights[j] * c[j][k]).sum();
            on - f64::from(w[0][k] + w[1][k]) / 2.0
        });
        assert!(off[0].hypot(off[1]) <= 0.0055, "Bézier chord {i}: {off:?}");
    }
    let circle = Prim::Circle {
        center: [0.0, 0.0],
        radius: r as f32,
        width: 0.1,
    };
    for mark in dash_prim(circle, Dash::Dash) {
        let Prim::Stroke { points, .. } = &mark else {
            panic!("{mark:?}");
        };
        assert!(sag(points, r) <= 0.0055, "dash: {}", sag(points, r));
    }
}

#[test]
fn small_ellipses_keep_their_chords() {
    let ellipse = Shape::Ellipse {
        center: Point::ZERO,
        radius_x: mm(0.2),
        radius_y: mm(0.1),
        rotation: 0.0,
    };
    assert_eq!(flatten_shape(&ellipse).rings[0].len(), 48);
}

/// A non-finite angle counts as 0: the shape stays in its place.
#[test]
fn a_rotation_that_is_not_a_number_counts_as_zero() {
    for angle in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let ellipse = |rotation| {
            flatten_shape(&Shape::Ellipse {
                center: p(100.0, 50.0),
                radius_x: mm(3.0),
                radius_y: mm(2.0),
                rotation,
            })
        };
        assert_eq!(ellipse(angle), ellipse(0.0));

        let board = |rotation, slot_rotation| {
            let mut b = Board::default();
            b.pads.push(Pad {
                position: p(5.0, 5.0),
                rotation,
                size: Size::new(mm(3.0), mm(2.0)),
                shape: PadShape::Rect,
                copper: Some(LayerSpan::THROUGH),
                mask: [true; 2],
                paste: [true; 2],
                drill: Some(Drill {
                    diameter: mm(0.5),
                    slot_length: Some(mm(1.5)),
                    slot_rotation,
                    offset: p(0.2, 0.0),
                    plated: true,
                }),
                ..Pad::default()
            });
            let d = board_drawing(&b, &BoardOptions::default());
            d.layers
        };
        assert_eq!(board(angle, angle), board(0.0, 0.0));
    }
}

/// Circles without a size, or with a negative one, draw what is left of their pen.
#[test]
fn circles_without_a_radius_are_the_dot_of_their_pen() {
    for (radius, width, reach) in [(0.0, 0.5, 0.25), (-1.0, 0.5, 0.0), (-1.0, 0.0, 0.0)] {
        let mut m = Mesh2::default();
        let prim = Prim::Circle {
            center: [0.0, 0.0],
            radius,
            width,
        };
        m.add(&prim, ecad_draw::Rgba::hex(0));
        let far = m.positions.iter().map(|q| q[0].hypot(q[1]));
        let far = far.fold(0.0, f32::max);
        assert!((far - reach).abs() < 1e-5, "{radius} {width}: {far}");
    }
}
