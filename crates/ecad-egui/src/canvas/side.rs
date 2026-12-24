//! The other side of a board in the same view.

use std::collections::HashMap;
use std::sync::Arc;

use ecad_draw::board::BoardOptions;
use ecad_draw::{Item, ItemBounds};
use ecad_model::Board;

use super::{DrawingView, no_drawing};

impl DrawingView {
    /// Shows `board`, of which this view has a drawing, from the side in `options`
    /// ([`Drawing::seen_from`](ecad_draw::Drawing::seen_from)).
    ///
    /// The view keeps its place, its zoom, its active layer and the layers that were switched;
    /// a layer still at its default takes that of the new side. Layers that look the same from
    /// both sides are not prepared or uploaded again. The drawing is copied only when the host
    /// holds on to it.
    pub fn set_side(&mut self, board: &Board, options: &BoardOptions) {
        let drawing = std::mem::replace(&mut self.drawing, Arc::new(no_drawing()));
        let mut prepared = HashMap::new();
        let layers = drawing.layers.iter().zip(&mut self.meshes);
        for ((layer, mesh), bounds) in layers.zip(&mut self.item_bounds.0) {
            let made = (layer.color, mesh.take(), std::mem::take(bounds));
            prepared.insert(layer.key.clone(), made);
            if self.visible.get(&layer.key) == Some(&layer.visible) {
                self.visible.remove(&layer.key);
            }
        }
        let drawing = Arc::unwrap_or_clone(drawing).seen_from(board, options);
        let mut meshes = Vec::with_capacity(drawing.layers.len());
        let mut bounds = ItemBounds::default();
        for layer in &drawing.layers {
            // The labels on the pads belong to one side, so nothing is kept of them.
            let made = (layer.key != ecad_draw::board::PAD_LABELS_KEY)
                .then(|| prepared.remove(&layer.key))
                .flatten();
            let (mesh, boxes) = match made {
                Some((color, mesh, boxes)) => (mesh.filter(|_| color == layer.color), boxes),
                None => (None, layer.items.iter().map(Item::bounds).collect()),
            };
            meshes.push(mesh);
            bounds.0.push(boxes);
        }
        self.replace_drawing(Arc::new(drawing), meshes, bounds);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture::{Harness, arc, board, digest, p};
    use super::*;
    use crate::Highlight;
    use ecad_draw::board::board_drawing;
    use ecad_model::board::Graphic;
    use ecad_model::geometry::{Shape, Stroke, mm};
    use ecad_model::layer::{Layer, Side};

    fn picture(view: &mut DrawingView) -> u64 {
        let mut h = Harness::new();
        let mut last = 0;
        // The first frame installs the fonts.
        for _ in 0..3 {
            last = digest(&h.frame(|ui| {
                view.show(ui, &Highlight::default(), &[]);
            }));
        }
        last
    }

    fn fabricated() -> Board {
        let mut b = board(4, 3);
        b.copper_layer_count = 4;
        for side in [Side::Top, Side::Bottom] {
            b.graphics.push(Graphic {
                layer: Layer::Fabrication(side),
                shape: Shape::Line {
                    start: p(1.0, 1.0),
                    end: p(9.0, 5.0),
                },
                stroke: Stroke {
                    width: mm(0.1),
                    ..Stroke::default()
                },
                filled: false,
                component: None,
                net: None,
                clear: false,
                keepout: None,
            });
        }
        b
    }

    fn from(side: Side) -> BoardOptions {
        BoardOptions {
            side,
            ..BoardOptions::default()
        }
    }

    /// PV-V2D-1.11: the view looks as one made for the other side, at the same place, and only
    /// the outer copper is prepared again.
    #[test]
    fn the_other_side_is_that_of_a_new_view_and_keeps_what_is_prepared() {
        let b = fabricated();
        let view = |side| DrawingView::new(arc(board_drawing(&b, &from(side))));
        let mut turned = view(Side::Top);
        picture(&mut turned);
        turned.camera.scale *= 1.5;
        turned.camera.center[0] += 2.0;
        let prepared = |v: &DrawingView| -> Vec<String> {
            let layers = v.drawing.layers.iter().zip(&v.meshes);
            let mut keys: Vec<_> = layers
                .filter(|(_, m)| m.is_some())
                .map(|(l, _)| l.key.clone())
                .collect();
            keys.sort();
            keys
        };
        let mut kept = prepared(&turned);
        let copper = [Layer::TOP_COPPER.key(), Layer::BOTTOM_COPPER.key()];
        assert!(copper.iter().all(|key| kept.contains(key)));
        kept.retain(|key| !copper.contains(key));
        assert!(kept.contains(&Layer::Copper(1).key()));

        turned.set_side(&b, &from(Side::Bottom));
        assert_eq!(prepared(&turned), kept);
        let mut new = view(Side::Bottom);
        picture(&mut new);
        assert_eq!(turned.drawing, new.drawing);
        assert_eq!(turned.item_bounds, new.item_bounds);
        new.follow_camera(&turned);
        assert!(new.camera.mirrored);
        assert_eq!(picture(&mut turned), picture(&mut new));
    }

    /// PV-V2D-1.11: what a person switched stays, and the rest follows the side.
    #[test]
    fn switched_layers_stay_and_the_others_follow_the_side() {
        let b = fabricated();
        let mut view = DrawingView::new(arc(board_drawing(&b, &from(Side::Top))));
        let [front, back] = [Side::Top, Side::Bottom].map(|s| Layer::Fabrication(s).key());
        let inner = Layer::Copper(1).key();
        view.visible.insert(inner.clone(), false);
        view.active_layer = Some(inner.clone());
        assert!(view.is_visible(&front) && !view.is_visible(&back));
        view.set_side(&b, &from(Side::Bottom));
        assert!(!view.is_visible(&front) && view.is_visible(&back));
        assert!(!view.is_visible(&inner));
        assert_eq!(view.active_layer, Some(inner));
        view.visible.insert(front.clone(), true);
        view.set_side(&b, &from(Side::Top));
        assert!(view.is_visible(&front) && !view.is_visible(&back));
    }
}
