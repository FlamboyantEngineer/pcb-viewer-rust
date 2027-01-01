//! The same board drawing from the other side, and its layers in physical order.

use ecad_model::Board;
use ecad_model::layer::{Layer, Side};

use super::{
    BoardOptions, EDGE_PLATING_KEY, HOLES_KEY, Look, PAD_LABELS_KEY, board_frame, color_holes,
    mounted_behind, pad_labels, stack_order,
};
use crate::{DrawLayer, Drawing};

/// Where `layer` stands in `order`; a layer that is not in it (holes) comes last.
fn place(order: &[Layer], layer: &DrawLayer) -> usize {
    layer
        .layer
        .and_then(|l| order.iter().position(|o| *o == l))
        .unwrap_or(order.len())
}

impl Drawing {
    /// This drawing of `board` as [`board_drawing`](super::board_drawing) makes it with
    /// `options`, without drawing anything again: the layers change their order, colour and
    /// visibility and keep their items. The ratsnest stays as it is. `board` is the one this drawing was made from.
    #[must_use]
    pub fn seen_from(mut self, board: &Board, options: &BoardOptions) -> Drawing {
        let front = options.side;
        self.layers.retain(|l| l.key != PAD_LABELS_KEY);
        let order = stack_order(board, front);
        self.layers.sort_by_key(|l| place(&order, l));
        let look = Look::new(board, front);
        for l in &mut self.layers {
            if let Some(layer) = l.layer {
                l.color = options.colors.layer(board, layer, front);
                l.visible = look.visible(layer);
            } else if l.key == HOLES_KEY {
                color_holes(l, board, &options.colors);
            } else if l.key == EDGE_PLATING_KEY {
                l.color = options.colors.edge_plating;
            }
        }
        self.frame = board_frame(board, &self.layers, options.margin);
        self.targets.opposite = mounted_behind(board, front);
        self.background = options.colors.background;
        if let Some((_, color)) = &mut self.substrate {
            *color = options.colors.substrate;
        }
        for (_, color) in &mut self.substrate_regions {
            *color = options.colors.flex;
        }
        self.mirrored = front == Side::Bottom;
        self.layers.extend(pad_labels::label_layer(board, options));
        self
    }

    /// The layers of this drawing of `board`, as indices, from the top face down, whichever
    /// side it is seen from: first those of the stackup, then those of `Board::layers`, each in
    /// the order the source gives, then the rest from the top.
    pub fn physical_order(&self, board: &Board) -> Vec<usize> {
        let listed = board
            .stackup
            .iter()
            .filter_map(|e| e.layer)
            .chain(board.layers.iter().map(|l| l.layer));
        let rest = stack_order(board, Side::Top).into_iter().rev();
        let mut order: Vec<Layer> = Vec::new();
        for layer in listed.chain(rest) {
            if !order.contains(&layer) {
                order.push(layer);
            }
        }
        let mut out: Vec<usize> = (0..self.layers.len()).collect();
        out.sort_by_key(|&i| place(&order, &self.layers[i]));
        out
    }
}
