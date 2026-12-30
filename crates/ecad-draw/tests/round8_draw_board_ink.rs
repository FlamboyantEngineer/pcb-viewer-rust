//! Paint order of coloured ink in the coverage mesh of a layer.

use ecad_draw::tess::Mesh2;
use ecad_draw::{Item, Prim, Rgba};

#[path = "support/coverage.rs"]
mod coverage;
#[path = "support/ink.rs"]
mod ink;
use coverage::coats;
use ink::{layer, square};

fn boxed(x: f32, y: f32, w: f32) -> Item {
    Item::new(Prim::Fill {
        rings: vec![square(x, y, w)],
    })
}

/// Ink is on top of what was drawn before it, whatever colours came first.
#[test]
fn ink_drawn_after_a_coloured_item_is_on_top_of_it() {
    let (red, blue) = (Rgba::hex(0xff_0000), Rgba::hex(0x00_00ff));
    let l = layer(vec![
        boxed(20.0, 0.0, 1.0),
        boxed(0.0, 0.0, 10.0).color(Some(blue)),
        boxed(2.0, 2.0, 4.0),
        boxed(3.0, 3.0, 1.0).color(Some(blue)),
        boxed(30.0, 0.0, 1.0),
    ]);
    let m = Mesh2::board_layer(&l);
    for (at, want) in [
        ([20.6, 0.5], red),
        ([1.1, 1.0], blue),
        ([2.6, 2.5], red),
        ([3.6, 3.5], blue),
        ([5.1, 5.0], red),
        ([30.6, 0.5], red),
    ] {
        assert_eq!(coats(&m, at), vec![want], "{at:?}");
    }
}
