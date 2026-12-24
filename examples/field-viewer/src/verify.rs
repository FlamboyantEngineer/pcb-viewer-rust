//! Compares what was drawn with what the probes say, pixel by pixel.

use ecad_egui::field::{Probe, Surroundings};
use ecad_field::{Ink, Reading, Validity};
use eframe::egui::{ColorImage, Pos2, pos2, vec2};

use crate::viewer::Viewer;

/// Points between the pixels compared.
const EVERY: f32 = 5.0;
/// How far a channel may be off: a step of the palette and rounding.
const CLOSE: u8 = 6;

/// How many pixels agree with the probes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Agreement {
    /// Pixels with a value that have the colour of that value.
    pub coloured: usize,
    /// Pixels without a value that are as in the picture without a field.
    pub untouched: usize,
    /// Pixels that are neither.
    pub wrong: usize,
}

fn same_place(a: &Probe, b: &Probe) -> bool {
    a.mesh == b.mesh && a.cut_face == b.cut_face && a.reading.validity() == b.reading.validity()
}

fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= CLOSE)
}

/// Compares `image`, a picture of the last frame, at points of the 3D view that are clear of edges.
/// `before` is the same view, cut in the same way, without a field.
pub fn verify(
    viewer: &mut Viewer,
    image: &ColorImage,
    density: f32,
    before: Option<&ColorImage>,
) -> Agreement {
    let mut result = Agreement::default();
    // A plane has the scale of the surfaces.
    let Some(layer) = viewer.scene.fields().first().cloned() else {
        return result;
    };
    let [width, height] = image.resolution();
    let pixel = |image: &ColorImage, p: Pos2| {
        let [x, y] = [p.x * density, p.y * density].map(|v| v as usize);
        let c = image.pixels()[y.min(height - 1) * width + x.min(width - 1)];
        [c.r(), c.g(), c.b()]
    };
    // Otherwise the rest of the scene is drawn another way.
    let solid = viewer.scene.surroundings == Surroundings::Solid;
    let mut at = pos2(EVERY, EVERY);
    while at.y < height as f32 / density {
        // The middle of a pixel, where its colour is worked out.
        let p = ((at * density).floor() + vec2(0.5, 0.5)) / density;
        at.x += EVERY;
        if at.x >= width as f32 / density {
            at = pos2(EVERY, at.y + EVERY);
        }
        if viewer.covered(p) {
            continue;
        }
        let here = viewer.scene.probe_at(p);
        let around = [
            vec2(-1.5, 0.0),
            vec2(1.5, 0.0),
            vec2(0.0, -1.5),
            vec2(0.0, 1.5),
        ];
        let clear = around
            .iter()
            .all(|d| match (&here, viewer.scene.probe_at(p + *d)) {
                (Some(a), Some(b)) => same_place(a, &b),
                (None, None) => true,
                _ => false,
            });
        if !clear {
            continue;
        }
        let reading = here
            .as_ref()
            .filter(|h| h.field.is_some())
            .map_or(Reading::None(Validity::Missing), |h| h.reading);
        let got = pixel(image, p);
        match layer.scale().paint(reading) {
            Ink::Color(c) if close(c, got) => result.coloured += 1,
            Ink::Color(_) => result.wrong += 1,
            Ink::Missing if !solid => {}
            Ink::Missing => match before.map(|b| close(pixel(b, p), got)) {
                Some(true) => result.untouched += 1,
                Some(false) => result.wrong += 1,
                None => {}
            },
            // Patterns: their two colours are looked at by eye.
            Ink::Below(_) | Ink::Above(_) | Ink::NotPositive | Ink::Masked | Ink::NotFinite => {}
        }
    }
    result
}
