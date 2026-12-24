//! Pad numbers and net names written on the pads of a board. They are annotations of the view:
//! they are not in the drawing, are not picked and do not change what is fitted.

use std::sync::Arc;

use ecad_draw::{Pt, len, pt};
use ecad_model::layer::{Layer, LayerSpan};
use ecad_model::{Point, board::Board};
use egui::{Align2, Color32, FontId, Painter, Rect, vec2};

use super::DrawingView;

/// Part of a pad's short side that text may fill. A square of it stays within a round pad and
/// within a pad turned by any angle.
const INNER: f32 = 0.7;
/// Height of a number alone on its pad, as a part of the square.
const NUMBER: f32 = 0.85;
/// Smallest and largest text, in screen points.
const TEXT: std::ops::RangeInclusive<f32> = 9.0..=16.0;
/// Width of a character of the monospaced font in ems, with some air.
const ADVANCE: f32 = 0.66;
/// A name longer than this never fits a pad.
const LONGEST: usize = 128;

/// The pad numbers and net names of a board, for
/// [`DrawingView::pad_labels`](super::DrawingView::pad_labels). Make them once per board.
#[derive(Debug, Clone, Default)]
pub struct PadLabels {
    /// The copper layers with the keys they have in a drawing.
    copper: Vec<(String, Layer)>,
    pads: Vec<PadLabel>,
    /// The largest [`PadLabel::side`]: while it is too small for text, no pad is looked at.
    largest: f32,
}

#[derive(Debug, Clone)]
struct PadLabel {
    number: String,
    net: Option<Arc<str>>,
    center: Pt,
    /// Side of the square for the text, millimetres.
    side: f32,
    /// The copper layers on which the pad has this shape.
    layers: LayerSpan,
}

impl PadLabels {
    /// Reads the pads that have a number and copper.
    pub fn of(board: &Board) -> Self {
        let nets: Vec<Arc<str>> = board.nets.iter().map(|n| n.name.as_str().into()).collect();
        let copper = board.copper_layers();
        let mut pads = Vec::new();
        for pad in board.pads.iter().filter(|p| !p.number.is_empty()) {
            let Some(span) = pad.copper else {
                continue;
            };
            let whole = [(span.from, span)];
            let each: Vec<_> = copper
                .iter()
                .map(|&l| (l, LayerSpan { from: l, to: l }))
                .collect();
            let shapes = if pad.layer_overrides.is_empty() {
                &whole[..]
            } else {
                &each[..]
            };
            for &(layer, layers) in shapes {
                let Some(land) = pad.copper_on(layer) else {
                    continue;
                };
                pads.push(PadLabel {
                    number: pad.number.clone(),
                    net: pad.net.and_then(|n| nets.get(n)).cloned(),
                    center: pt(pad.position + land.offset.rotated(Point::ZERO, pad.rotation)),
                    side: len(land.size.width.min(land.size.height)) * INNER,
                    layers,
                });
            }
        }
        Self {
            copper: copper.into_iter().map(|l| (l.key(), l)).collect(),
            largest: pads.iter().map(|p| p.side).fold(0.0, f32::max),
            pads,
        }
    }
}

/// The size of a line of text that fits in `width`, at most `height`. `None` when it would be
/// too small to read.
fn font_size(width: f32, height: f32, text: &str) -> Option<f32> {
    if text.is_empty() || text.len() > LONGEST || text.contains(['\r', '\n']) {
        return None;
    }
    let size = (width / (ADVANCE * text.chars().count() as f32)).min(height);
    (size >= *TEXT.start()).then_some(size.min(*TEXT.end()))
}

impl DrawingView {
    /// The copper whose pads are labelled: the active layer when it is copper, otherwise the
    /// face that is looked at. Pads of the far side are never labelled through the board.
    fn labelled_copper(&self, labels: &PadLabels) -> Option<Layer> {
        let face = if self.camera.mirrored {
            Layer::BOTTOM_COPPER
        } else {
            Layer::TOP_COPPER
        };
        let active = self.active_layer.as_ref();
        let (key, layer) = labels
            .copper
            .iter()
            .find(|(key, _)| Some(key) == active)
            .or_else(|| labels.copper.iter().find(|(_, layer)| *layer == face))?;
        self.is_visible(key).then_some(*layer)
    }

    pub(super) fn paint_pad_labels(&self, painter: &Painter, rect: Rect) {
        let Some(labels) = &self.pad_labels else {
            return;
        };
        let scale = self.camera.scale;
        if labels.largest * scale * NUMBER < *TEXT.start() {
            return;
        }
        let Some(layer) = self.labelled_copper(labels) else {
            return;
        };
        let seen = self.camera.visible(rect);
        for pad in &labels.pads {
            if !seen.contains(pad.center) || !pad.layers.contains(layer) {
                continue;
            }
            let side = pad.side * scale;
            let Some(size) = font_size(side, side * NUMBER, &pad.number) else {
                continue;
            };
            let at = self.camera.to_screen(rect, pad.center);
            let line = |y: f32, text: &str, size: f32| {
                // A shadow keeps the text readable on copper of any colour.
                for (offset, color) in [(0.8, Color32::BLACK), (0.0, Color32::WHITE)] {
                    painter.text(
                        at + vec2(offset, offset + y),
                        Align2::CENTER_CENTER,
                        text,
                        FontId::monospace(size),
                        color,
                    );
                }
            };
            let net = pad.net.as_deref().and_then(|name| {
                let size = font_size(side, side * 0.38, name)?;
                Some((name, size))
            });
            if let Some((name, net_size)) = net {
                let size = size.min(side * 0.42);
                line(-net_size * 0.58, &pad.number, size);
                line(size * 0.58, name, net_size);
            } else {
                line(0.0, &pad.number, size);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_draw::board::{BoardOptions, board_drawing};

    #[test]
    fn labels_follow_the_viewed_side_visibility_and_active_copper() {
        let board = Board {
            copper_layer_count: 4,
            ..Board::default()
        };
        let labels = PadLabels::of(&board);
        let drawing = board_drawing(&board, &BoardOptions::default());
        let mut view = DrawingView::new(Arc::new(drawing));
        assert_eq!(view.labelled_copper(&labels), Some(Layer::TOP_COPPER));
        view.camera.mirrored = true;
        assert_eq!(view.labelled_copper(&labels), Some(Layer::BOTTOM_COPPER));
        view.visible.insert(Layer::BOTTOM_COPPER.key(), false);
        assert_eq!(view.labelled_copper(&labels), None);
        view.active_layer = Some(Layer::Copper(1).key());
        assert_eq!(view.labelled_copper(&labels), Some(Layer::Copper(1)));
    }

    #[test]
    fn a_name_that_does_not_fit_is_left_out() {
        assert!(font_size(5.0, 4.0, "37").is_none());
        assert!(font_size(25.0, 12.0, "37").is_some());
        assert!(font_size(25.0, 12.0, "GND").is_some());
        assert!(font_size(25.0, 12.0, "/Port1/PHY/RX_N").is_none());
    }
}
