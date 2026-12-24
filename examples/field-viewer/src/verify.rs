//! Compares what was drawn with what the probes say, pixel by pixel.

use ecad_egui::field::vectors::VectorItem;
use ecad_egui::field::{Probe, Surroundings};
use ecad_field::{Ink, Reading, Validity};
use eframe::egui::{ColorImage, Pos2, Vec2, vec2};

use crate::viewer::Viewer;

/// Points between the pixels compared.
const EVERY: f32 = 5.0;
/// How far a channel may be off: a step of the palette and rounding.
const CLOSE: u8 = 6;

/// The outline of arrows and lines.
const OUTLINE: [u8; 3] = [16; 3];

/// How many pixels agree with the probes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Agreement {
    /// Pixels with a value that have the colour of that value.
    pub coloured: usize,
    /// Pixels without a value that are as in the picture without a field.
    pub untouched: usize,
    /// Pixels of the dark outline of an arrow or line.
    pub outlines: usize,
    /// Pixels that are none of these.
    pub wrong: usize,
}

fn same_place(a: &Probe, b: &Probe) -> bool {
    a.mesh == b.mesh && a.cut_face == b.cut_face && a.reading.validity() == b.reading.validity()
}

pub(crate) fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= CLOSE)
}

pub(crate) fn pixel(image: &ColorImage, p: Pos2, density: f32) -> [u8; 3] {
    let [width, height] = image.resolution();
    let [x, y] = [p.x * density, p.y * density].map(|v| v as usize);
    let c = image.pixels()[y.min(height - 1) * width + x.min(width - 1)];
    [c.r(), c.g(), c.b()]
}

/// Points of a picture, each the middle of a pixel, where its colour is worked out.
fn points(image: &ColorImage, density: f32) -> impl Iterator<Item = Pos2> + use<> {
    let [columns, rows] = image
        .resolution()
        .map(|n| (n as f32 / density / EVERY) as u16);
    (1..rows).flat_map(move |y| {
        (1..columns).map(move |x| {
            let at = vec2(f32::from(x), f32::from(y)) * EVERY * density;
            ((at.floor() + vec2(0.5, 0.5)) / density).to_pos2()
        })
    })
}

/// The layer and the arrow or line at a point.
fn item_at(viewer: &mut Viewer, p: Pos2) -> Option<(usize, bool, usize)> {
    let probe = viewer.scene.vector_at(p)?;
    Some(match probe.item {
        VectorItem::Arrow { sample } => (probe.layer, true, sample),
        VectorItem::Line { line, .. } => (probe.layer, false, line),
    })
}

/// Whether the pixels around one have its colour, so that it is inside something.
fn is_flat(image: &ColorImage, p: Pos2, density: f32) -> bool {
    let here = pixel(image, p, density);
    (AROUND.iter()).all(|d| pixel(image, p + *d / (1.5 * density), density) == here)
}

/// Compares arrows and lines in `image` with what is picked: the inside of an arrow and the middle of
/// a line have the colour of the magnitude read there, and where nothing is picked the picture is
/// that without them. Points where one meets another or an edge that hides it are left out.
pub fn verify_vectors(
    viewer: &mut Viewer,
    image: &ColorImage,
    density: f32,
    before: Option<&ColorImage>,
) -> Agreement {
    let mut result = Agreement::default();
    // Otherwise something half transparent may be in front.
    let solid = viewer.scene.surroundings == Surroundings::Solid;
    for p in points(image, density) {
        if viewer.covered(p) {
            continue;
        }
        let got = pixel(image, p, density);
        let probe = viewer.scene.vector_at(p);
        let agrees = if let Some(probe) = &probe {
            let world = probe.world.map(|v| v as f32);
            let at = viewer.scene.project(world);
            let on = match probe.item {
                // The place of an arrow is that of its sample, so any point inside it will do.
                VectorItem::Arrow { .. } => {
                    let plain = before.is_some_and(|b| close(pixel(b, p, density), got));
                    let beside = plain || close(got, OUTLINE);
                    !beside && is_flat(image, p, density)
                }
                VectorItem::Line { .. } => at.is_some_and(|at| at.distance(p) * density < 0.5),
            };
            let scale = viewer.scene.vectors()[probe.layer].0.paint().scale();
            match scale.filter(|_| on).map(|s| s.paint(probe.magnitude)) {
                Some(Ink::Color(c)) => close(c, got),
                _ => continue,
            }
        } else {
            match before.filter(|_| solid) {
                Some(b) => close(pixel(b, p, density), got),
                None => continue,
            }
        };
        let mut clear = || {
            let here = item_at(viewer, p);
            let mut around = AROUND.iter().map(|d| p + *d * 2.0);
            around.all(|q| item_at(viewer, q) == here)
        };
        match (agrees, probe) {
            (true, Some(_)) => result.coloured += 1,
            (true, None) => result.untouched += 1,
            (false, _) if close(got, OUTLINE) => result.outlines += 1,
            (false, _) if solid && clear() => result.wrong += 1,
            (false, _) => {}
        }
    }
    result
}

/// Points beside one that must be alike for it to be clear of edges.
const AROUND: [Vec2; 4] = [
    vec2(-1.5, 0.0),
    vec2(1.5, 0.0),
    vec2(0.0, -1.5),
    vec2(0.0, 1.5),
];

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
    // Otherwise the rest of the scene is drawn another way.
    let solid = viewer.scene.surroundings == Surroundings::Solid;
    for p in points(image, density) {
        if viewer.covered(p) {
            continue;
        }
        let here = viewer.scene.probe_at(p);
        let clear = AROUND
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
        let got = pixel(image, p, density);
        match layer.scale().paint(reading) {
            Ink::Color(c) if close(c, got) => result.coloured += 1,
            Ink::Color(_) => result.wrong += 1,
            Ink::Missing if !solid => {}
            Ink::Missing => match before.map(|b| close(pixel(b, p, density), got)) {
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
