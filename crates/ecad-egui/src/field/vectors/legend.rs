//! The legend of arrows and lines.

use ecad_field::Stats;
use egui::{Color32, Response, RichText, Sense, Stroke, Ui, vec2};

use super::{VectorKind, VectorLayer, VectorPaint};
use crate::field::legend::full_legend;
use crate::words::{FieldWord, say};

/// Shows what each layer is, the snapshot it belongs to and its colours. Layers after one another
/// that show one field in the same colours share a bar of `height` points; a single colour needs
/// none.
pub fn vector_legend(ui: &mut Ui, layers: &[&VectorLayer], height: f32) -> Response {
    let alike = |a: &&VectorLayer, b: &&VectorLayer| {
        a.info() == b.info() && a.paint() == b.paint() && a.paint().scale().is_some()
    };
    ui.vertical(|ui| {
        for group in layers.chunk_by(alike) {
            for layer in group {
                ui.horizontal(|ui| {
                    sign(ui, layer);
                    let name = say(ui.ctx(), FieldWord::Vectors(layer.kind()));
                    ui.label(RichText::new(name).strong());
                });
            }
            let Some(first) = group.first() else {
                continue;
            };
            let info = first.info();
            let frame = info.frame.label();
            if let Some(scale) = first.paint().scale() {
                let text = say(ui.ctx(), FieldWord::Snapshot(&frame));
                ui.label(RichText::new(text).small());
                let stats = group.iter().map(|l| l.stats()).reduce(Stats::union);
                let stats = stats.unwrap_or_else(|| first.stats());
                full_legend(ui, &info.name, scale, &stats, height);
            } else {
                let text = FieldWord::SnapshotOf {
                    field: &info.name,
                    frame: &frame,
                };
                let text = say(ui.ctx(), text);
                ui.label(RichText::new(text).small());
            }
        }
    })
    .response
}

/// The outline of a layer: light for the paths of a host, dark for what comes from a field.
pub(crate) fn outline(kind: VectorKind) -> [u8; 3] {
    match kind {
        VectorKind::SuppliedPaths => [235; 3],
        _ => [16; 3],
    }
}

/// A small arrow or line as the views draw it.
fn sign(ui: &mut Ui, layer: &VectorLayer) {
    let (rect, _) = ui.allocate_exact_size(vec2(26.0, 14.0), Sense::hover());
    let [r, g, b] = match (layer.paint(), layer.paint().scale()) {
        (VectorPaint::Flat(c), _) => *c,
        (_, Some(scale)) => scale.palette().color(0.65),
        (_, None) => [128; 3],
    };
    let ink = Color32::from_rgb(r, g, b);
    let [r, g, b] = outline(layer.kind());
    let edge = Color32::from_rgb(r, g, b);
    let (from, to) = (rect.left_center(), rect.right_center());
    let painter = ui.painter();
    let arrow = matches!(layer.kind(), VectorKind::Arrows(_));
    let end = if arrow { to - vec2(7.0, 0.0) } else { to };
    for (width, color) in [(4.5, edge), (2.5, ink)] {
        painter.line_segment([from, end], Stroke::new(width, color));
    }
    if arrow {
        let foot = vec2(-8.0, 5.0);
        let corners = vec![to, to + foot, to + vec2(foot.x, -foot.y)];
        painter.add(egui::Shape::convex_polygon(
            corners,
            ink,
            Stroke::new(1.0, edge),
        ));
    }
}
