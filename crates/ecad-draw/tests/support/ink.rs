//! A copper layer and square outlines for testing paint order and winding.

use ecad_draw::{DrawLayer, Item, LayerKind, Pt, Rgba};

pub(super) fn layer(items: Vec<Item>) -> DrawLayer {
    let red = Rgba::hex(0xff_0000);
    let mut l = DrawLayer::new("top_copper", "c", LayerKind::Copper, red, true);
    l.items = items;
    l
}

pub(super) fn square(x: f32, y: f32, w: f32) -> Vec<Pt> {
    vec![[x, y], [x + w, y], [x + w, y + w], [x, y + w]]
}
