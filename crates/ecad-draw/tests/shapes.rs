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
