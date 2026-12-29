//! Pad numbers and net names written on the pads of a board. They are annotations of the view:
//! they are not in the drawing, are not picked and do not change what is fitted.

use std::sync::Arc;

use ecad_draw::Pt;
use ecad_draw::board::{PadLabel, pad_labels};
use ecad_model::board::Board;
use ecad_model::layer::Layer;
use egui::{Align2, Color32, FontId, Painter, Rect, vec2};

use super::DrawingView;

/// Smallest and largest text, in screen points.
const TEXT: [f32; 2] = [9.0, 16.0];

/// The pad numbers and net names of a board, for
/// [`DrawingView::pad_labels`](super::DrawingView::pad_labels). Make them once per board: they
/// are the labels of [`ecad_draw::board::pad_labels`] on every copper layer.
#[derive(Debug, Clone, Default)]
pub struct ViewPadLabels(Vec<CopperLabels>);

/// The labels on one copper layer.
#[derive(Debug, Clone)]
struct CopperLabels {
    layer: Layer,
    /// The key of the layer in a drawing.
    key: String,
    labels: Vec<Label>,
    /// The largest [`PadLabel::room`]: while it is lower than the smallest text, no label is
    /// looked at.
    largest: f32,
}

/// A [`PadLabel`] that does not borrow the board.
#[derive(Debug, Clone)]
struct Label {
    pad: usize,
    center: Pt,
    room: f32,
    number: Arc<str>,
    net: Option<Arc<str>>,
}

impl ViewPadLabels {
    /// Reads the pads that have a number and copper.
    pub fn of(board: &Board) -> Self {
        let nets: Vec<Arc<str>> = board.nets.iter().map(|n| n.name.as_str().into()).collect();
        let numbers: Vec<Arc<str>> = board
            .pads
            .iter()
            .map(|p| p.number.as_str().into())
            .collect();
        let on = |layer: Layer| {
            let labels = pad_labels(board, layer);
            let largest = labels.iter().map(|l| l.room).fold(0.0, f32::max);
            let labels = labels.into_iter().map(|l| Label {
                pad: l.pad,
                center: l.center,
                room: l.room,
                number: Arc::clone(&numbers[l.pad]),
                net: board.pads[l.pad].net.and_then(|n| nets.get(n)).cloned(),
            });
            CopperLabels {
                layer,
                key: layer.key(),
                labels: labels.collect(),
                largest,
            }
        };
        Self(board.copper_layers().into_iter().map(on).collect())
    }
}

impl DrawingView {
    /// The labels of the copper that is looked at: of the active layer when it is copper,
    /// otherwise of the face in front. Pads of the far side are never labelled through the board.
    fn labelled_copper<'a>(&self, labels: &'a ViewPadLabels) -> Option<&'a CopperLabels> {
        let face = if self.camera.mirrored {
            Layer::BOTTOM_COPPER
        } else {
            Layer::TOP_COPPER
        };
        let copper = &labels.0;
        let active = self.active_layer.as_ref();
        copper
            .iter()
            .find(|c| Some(&c.key) == active)
            .or_else(|| copper.iter().find(|c| c.layer == face))
            .filter(|c| self.is_visible(&c.key))
    }

    pub(super) fn paint_pad_labels(&self, painter: &Painter, rect: Rect) {
        let labels = self.pad_labels.as_deref();
        let Some(copper) = labels.and_then(|l| self.labelled_copper(l)) else {
            return;
        };
        let scale = self.camera.scale;
        let [smallest, largest] = TEXT.map(|points| points / scale);
        if copper.largest < smallest {
            return;
        }
        let seen = self.camera.visible(rect);
        for l in copper.labels.iter().filter(|l| seen.contains(l.center)) {
            let label = PadLabel {
                pad: l.pad,
                center: l.center,
                room: l.room,
                number: &l.number,
                net: l.net.as_deref(),
            };
            let at = self.camera.to_screen(rect, l.center);
            for line in label.lines(smallest, largest) {
                let font = FontId::monospace(line.size * scale);
                let text = painter.layout_no_wrap(line.text.to_owned(), font, Color32::PLACEHOLDER);
                // A shadow keeps the text readable on copper of any colour.
                for (offset, color) in [(0.8, Color32::BLACK), (0.0, Color32::WHITE)] {
                    let middle = at + vec2(offset, offset + line.below * scale);
                    let place = Align2::CENTER_CENTER.anchor_size(middle, text.size());
                    painter.galley(place.min, Arc::clone(&text), color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_draw::board::{BoardOptions, board_drawing};

    /// PV-V2D-3.7
    #[test]
    fn labels_follow_the_viewed_side_visibility_and_active_copper() {
        let board = Board {
            copper_layer_count: 4,
            ..Board::default()
        };
        let labels = ViewPadLabels::of(&board);
        let drawing = board_drawing(&board, &BoardOptions::default());
        let mut view = DrawingView::new(Arc::new(drawing));
        let labelled = |view: &DrawingView| view.labelled_copper(&labels).map(|c| c.layer);
        assert_eq!(labelled(&view), Some(Layer::TOP_COPPER));
        view.camera.mirrored = true;
        assert_eq!(labelled(&view), Some(Layer::BOTTOM_COPPER));
        view.visible.insert(Layer::BOTTOM_COPPER.key(), false);
        assert_eq!(labelled(&view), None);
        view.active_layer = Some(Layer::Copper(1).key());
        assert_eq!(labelled(&view), Some(Layer::Copper(1)));
    }
}
