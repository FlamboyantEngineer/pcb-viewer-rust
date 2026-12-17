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
        });
    }
    let d = board_drawing(&board, &BoardOptions::default());
    let silk = d.layer(&Layer::Silkscreen(Side::Top).key()).unwrap();
    assert_eq!(silk.items.len(), 1);
    assert!(matches!(silk.items[0].prim, Prim::Fill { .. }));
}
