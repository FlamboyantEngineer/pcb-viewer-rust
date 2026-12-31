//! KiCad plotter lettering with square glyphs and a baseline at the lower left.

use ecad_draw::Anchor;
use ecad_draw::font::StrokeStyle;
use ecad_model::geometry::{HAlign, TextMetrics, VAlign};

pub(super) fn stroke_style(height: f32, thickness: f32) -> StrokeStyle {
    StrokeStyle {
        height,
        width: height,
        thickness,
        bold: false,
        italic: false,
        mirrored: false,
        rotation: 0.0,
        anchor: Anchor {
            h: HAlign::Left,
            v: VAlign::Bottom,
        },
        metrics: TextMetrics::KiCad,
        fit: 0.0,
        line_spacing: 1.0,
    }
}
