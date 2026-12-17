//! Model shapes become the primitives their source tool paints.

use ecad_draw::{Prim, shape_prims};
use ecad_model::geometry::{Point, Shape, mm};

/// DR4: a filled circle with a stroke covers the stroke's outer half too.
#[test]
fn a_filled_circle_keeps_its_stroke_width() {
    let c = Shape::Circle {
        center: Point::new(0, 0),
        radius: mm(1.0),
    };
    let filled = shape_prims(&c, 0.2, true);
    assert_eq!(filled.len(), 1);
    let Prim::Circle { radius, width, .. } = filled[0] else {
        panic!("{filled:?}")
    };
    assert!(
        (radius - 1.1).abs() < 1e-6 && width == 0.0,
        "{radius} {width}"
    );
    let outlined = shape_prims(&c, 0.2, false);
    let Prim::Circle { radius, width, .. } = outlined[0] else {
        panic!("{outlined:?}")
    };
    assert!((radius - 1.0).abs() < 1e-6 && (width - 0.2).abs() < 1e-6);
}

/// KS11, CONTRACT D8: board graphics with a negative stroke width draw no outline.
#[test]
fn board_graphics_with_no_stroke_draw_only_their_fill() {
    use ecad_draw::board::{BoardOptions, board_drawing};
    use ecad_model::board::Graphic;
    use ecad_model::geometry::Stroke;
    use ecad_model::layer::{Layer, Side};
    let mut board = ecad_model::Board::default();
    for filled in [true, false] {
        board.graphics.push(Graphic {
            layer: Layer::Silkscreen(Side::Top),
            shape: Shape::Rect {
                min: Point::new(0, 0),
                max: Point::new(mm(1.0), mm(1.0)),
                corner_radius: 0,
            },
            stroke: Stroke {
                width: -1,
                ..Stroke::default()
            },
            filled,
            component: None,
            net: None,
            clear: false,
            keepout: None,
        });
    }
    let d = board_drawing(&board, &BoardOptions::default());
    let silk = d.layer(&Layer::Silkscreen(Side::Top).key()).unwrap();
    assert_eq!(silk.items.len(), 1);
    assert!(matches!(silk.items[0].prim, Prim::Fill { .. }));
}

/// DR8, CONTRACT D3: a positive `delta.width` makes the -X side of a trapezoid pad longer.
#[test]
fn trapezoid_pads_grow_on_the_minus_x_side() {
    use ecad_draw::board::pad_prims;
    use ecad_model::board::{Pad, PadShape};
    use ecad_model::geometry::Size;
    use ecad_model::layer::{Layer, LayerSpan};
    let pad = Pad {
        shape: PadShape::Trapezoid {
            delta: Size::new(mm(0.4), 0),
        },
        size: Size::new(mm(2.0), mm(1.0)),
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
        ..Pad::default()
    };
    let copper = pad.copper_on(Layer::TOP_COPPER).unwrap();
    let prims = pad_prims(&pad, &copper, 0);
    let Prim::Fill { rings } = &prims[0] else {
        panic!("{prims:?}")
    };
    let mut left: Vec<f32> = rings[0]
        .iter()
        .filter(|p| (p[0] + 1.0).abs() < 1e-4)
        .map(|p| p[1])
        .collect();
    left.sort_by(f32::total_cmp);
    assert_eq!(left.len(), 2, "{rings:?}");
    assert!(
        (left[0] + 0.7).abs() < 1e-4 && (left[1] - 0.7).abs() < 1e-4,
        "{left:?}"
    );
    let right: Vec<f32> = rings[0]
        .iter()
        .filter(|p| (p[0] - 1.0).abs() < 1e-4)
        .map(|p| p[1].abs())
        .collect();
    assert!(right.iter().all(|y| (y - 0.3).abs() < 1e-4), "{right:?}");
}

/// DR19: a small drill hole is not drawn as a heptagon.
#[test]
fn small_circles_keep_enough_chords() {
    use ecad_model::geometry::Contour;
    let ring = ecad_draw::contour_pts(&Contour::circle(Point::new(0, 0), mm(0.05)));
    assert!(ring.len() >= 16, "{}", ring.len());
}
