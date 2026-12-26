//! Probes that stay on the picture.

use std::borrow::Cow;

use ecad_field::{ColorScale, Ink, Reading, Validity, number};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, vec2};

use super::Probe;
use crate::scene3d::SceneWord;

/// A probe that a view keeps showing at its place.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    /// The place and its value.
    pub probe: Probe,
    /// Text before the value, such as a number that the host's list has too.
    pub label: String,
}

/// The label of a pin and its value with the unit, or why there is none in the words of a host.
pub(crate) fn text(pin: &Pin, word: fn(SceneWord) -> Cow<'static, str>) -> String {
    let texts = [pin.label.as_str(), &reading_text(&pin.probe, word)];
    let texts = texts.into_iter().filter(|t| !t.is_empty());
    texts.collect::<Vec<_>>().join("  ")
}

fn reading_text(probe: &Probe, word: fn(SceneWord) -> Cow<'static, str>) -> String {
    match (&probe.reading, &probe.field) {
        (Reading::Value(v), Some(info)) if info.unit.is_empty() => number(*v),
        (Reading::Value(v), Some(info)) => format!("{} {}", number(*v), info.unit),
        (Reading::Value(v), None) => number(*v),
        (Reading::None(_), None) => word(SceneWord::NoField).into(),
        (Reading::None(why), _) => word(SceneWord::NoValue(*why)).into(),
    }
}

/// Why there is no value.
pub(crate) fn reason(why: Validity) -> &'static str {
    match why {
        Validity::Masked => "masked",
        Validity::NotFinite => "not a number",
        Validity::Missing | Validity::Valid => "no data",
    }
}

/// The shape of a marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// A disc.
    Pin,
    /// A diamond.
    Hotspot,
}

/// Draws a pin at `at`. One that is hidden from the eye is a ring without text.
pub(crate) fn paint(
    painter: &Painter,
    clip: Rect,
    at: Pos2,
    (pin, text): (&Pin, String),
    scale: Option<&ColorScale>,
    visible: bool,
    look: Look,
) {
    let corners = |r: f32| {
        let around = [vec2(0.0, -r), vec2(r, 0.0), vec2(0.0, r), vec2(-r, 0.0)];
        around.map(|v| at + v).to_vec()
    };
    let ring = |r: f32, stroke: Stroke| match look {
        Look::Pin => painter.circle_stroke(at, r, stroke),
        Look::Hotspot => painter.add(Shape::closed_line(corners(r * 1.3), stroke)),
    };
    let edge = Stroke::new(1.5, Color32::WHITE);
    if !visible {
        ring(4.0, Stroke::new(1.0, Color32::from_white_alpha(120)));
        return;
    }
    let fill = match scale.map(|s| s.paint(pin.probe.reading)) {
        Some(Ink::Color([r, g, b]) | Ink::Below([r, g, b]) | Ink::Above([r, g, b])) => {
            Color32::from_rgb(r, g, b)
        }
        _ => Color32::from_gray(90),
    };
    match look {
        Look::Pin => painter.circle_filled(at, 5.0, fill),
        Look::Hotspot => painter.add(Shape::convex_polygon(corners(6.5), fill, Stroke::NONE)),
    };
    ring(5.0, edge);
    ring(6.5, Stroke::new(1.0, Color32::BLACK));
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
