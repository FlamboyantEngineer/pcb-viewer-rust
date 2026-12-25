//! Missing connections and jumper wires: lines of one width at any zoom.

use std::collections::BTreeSet;

use ecad_draw::board::{RATSNEST_KEY, RatsnestLines};
use ecad_draw::{DrawLayer, LayerKind, Prim, Pt, Rgba};
use egui::{Color32, Rect, Shape, Stroke};

use super::{DrawingView, c32};

/// Width of a line, screen points.
const WIDTH: f32 = 1.25;
/// Width of a line of a highlighted net.
const LIT_WIDTH: f32 = 2.0;
/// What a highlighted net's line gains in opacity.
const LIT_ALPHA: f32 = 0.4;

impl DrawingView {
    /// The lines of `layer` that are in view. While nets are highlighted theirs are brighter and
    /// the others fainter, as in KiCad.
    pub(super) fn ratsnest_shapes(
        &self,
        rect: Rect,
        layer: &DrawLayer,
        lit: Option<&BTreeSet<usize>>,
        shapes: &mut Vec<Shape>,
    ) {
        let view = self.camera.visible(rect);
        let lines = self.ratsnest_lines.filter(|_| layer.key == RATSNEST_KEY);
        for item in &layer.items {
            let Prim::Stroke { points, .. } = &item.prim else {
                continue;
            };
            let bent = lines.and_then(|lines| bend(points, lines));
            let points = bent.as_deref().unwrap_or(points);
            let mut bounds = ecad_draw::Bounds::EMPTY;
            for p in points {
                bounds.include(*p);
            }
            if !bounds.intersects(&view) {
                continue;
            }
            let color = item.color.unwrap_or(layer.color);
            let stroke = match lit {
                None => Stroke::new(WIDTH, c32(color)),
                Some(nets) if item.net.is_some_and(|n| nets.contains(&n)) => {
                    Stroke::new(LIT_WIDTH, highlighted(color))
                }
                Some(_) => Stroke::new(WIDTH, c32(color).gamma_multiply(0.5)),
            };
            let at = |p: &Pt| self.camera.to_screen(rect, *p);
            shapes.push(Shape::line(points.iter().map(at).collect(), stroke));
        }
    }

    /// Whether the drawing has missing connections to show.
    #[cfg(feature = "legend")]
    pub(crate) fn has_ratsnest(&self) -> bool {
        self.drawing.layer(RATSNEST_KEY).is_some()
    }

    /// The lines in use: those chosen for the view, else those of the drawing.
    pub fn shown_ratsnest_lines(&self) -> RatsnestLines {
        self.ratsnest_lines.unwrap_or_else(|| {
            let layer = self.drawing.layer(RATSNEST_KEY);
            let curved = layer.into_iter().flat_map(|l| &l.items).any(|item| {
                matches!(&item.prim, Prim::Stroke { points, .. }
                    if points.len() > 2 && ends(points).is_some())
            });
            if curved {
                RatsnestLines::Curved
            } else {
                RatsnestLines::Straight
            }
        })
    }
}

/// Whether the items of a layer are lines that [`DrawingView::ratsnest_shapes`] draws.
pub(super) fn is_ratsnest(layer: &DrawLayer) -> bool {
    layer.kind == LayerKind::Ratsnest
}

/// The path of another kind between the same ends. A cross, which ends where it begins, stays.
fn bend(points: &[Pt], lines: RatsnestLines) -> Option<Vec<Pt>> {
    ends(points).map(|(from, to)| lines.path(from, to))
}

/// The ends of a line, `None` for a cross.
fn ends(points: &[Pt]) -> Option<(Pt, Pt)> {
    let (from, to) = (*points.first()?, *points.last()?);
    let length = (to[0] - from[0]).hypot(to[1] - from[1]);
    (length > 0.0).then_some((from, to))
}

fn highlighted(color: Rgba) -> Color32 {
    let [r, g, b, a] = color.0;
    let bright = |v: u8| v.max(v / 5 + 204);
    let alpha = f32::from(a) / 255.0 + LIT_ALPHA;
    Color32::from_rgba_unmultiplied(bright(r), bright(g), bright(b), 255)
        .gamma_multiply(alpha.min(1.0))
}
