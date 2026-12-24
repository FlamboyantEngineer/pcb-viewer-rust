//! Probes that stay on the picture.

use ecad_field::{ColorScale, Ink, number};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, vec2};

use super::Probe;

/// A probe that a view keeps showing at its place.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    /// The place and its value.
    pub probe: Probe,
    /// Text before the value, such as a number that the host's list has too.
    pub label: String,
}

/// The value of a probe with its unit, or why there is none.
pub(crate) fn reading_text(probe: &Probe) -> String {
    use ecad_field::{Reading, Validity};
    match (&probe.reading, &probe.field) {
        (Reading::Value(v), Some(info)) if info.unit.is_empty() => number(*v),
        (Reading::Value(v), Some(info)) => format!("{} {}", number(*v), info.unit),
        (Reading::Value(v), None) => number(*v),
        (Reading::None(_), None) => "no field here".into(),
        (Reading::None(Validity::Masked), _) => "masked".into(),
        (Reading::None(Validity::NotFinite), _) => "not a number".into(),
        (Reading::None(Validity::Missing | Validity::Valid), _) => "no data".into(),
    }
}

/// Draws a pin at `at`. One that is hidden from the eye is a ring without text.
pub(crate) fn paint(
    painter: &Painter,
    clip: Rect,
    at: Pos2,
    pin: &Pin,
    scale: Option<&ColorScale>,
    visible: bool,
) {
    let edge = Stroke::new(1.5, Color32::WHITE);
    if !visible {
        painter.circle_stroke(at, 4.0, Stroke::new(1.0, Color32::from_white_alpha(120)));
        return;
    }
    let fill = match scale.map(|s| s.paint(pin.probe.reading)) {
        Some(Ink::Color([r, g, b]) | Ink::Below([r, g, b]) | Ink::Above([r, g, b])) => {
            Color32::from_rgb(r, g, b)
        }
        _ => Color32::from_gray(90),
    };
    painter.circle(at, 5.0, fill, edge);
    painter.circle_stroke(at, 6.5, Stroke::new(1.0, Color32::BLACK));
    let text = [pin.label.as_str(), &reading_text(&pin.probe)]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("  ");
    let galley = painter.layout_no_wrap(text, FontId::proportional(12.0), Color32::WHITE);
    let pad = vec2(6.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let mut place = Align2::LEFT_BOTTOM.anchor_size(at + vec2(9.0, -7.0), size);
    if place.right() > clip.right() {
        place = Align2::RIGHT_BOTTOM.anchor_size(at + vec2(-9.0, -7.0), size);
    }
    if place.top() < clip.top() {
        place = place.translate(vec2(0.0, size.y + 14.0));
    }
    painter.rect_filled(place, 4.0, Color32::from_black_alpha(200));
    painter.galley(place.min + pad, galley, Color32::WHITE);
}
