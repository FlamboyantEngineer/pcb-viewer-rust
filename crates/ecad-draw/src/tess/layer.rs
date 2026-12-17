//! Planar coverage for a PCB layer. The electrical objects stay separate in the
//! display list. Only their paint is combined, once, in board coordinates.

use std::collections::HashMap;

use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::{simplify::SimplifyShape, single::SingleFloatOverlay},
};

use super::{Mesh2, segments};
use crate::{DrawLayer, LayerKind, Prim, Pt, Rgba};

type Ring = Vec<[f64; 2]>;

impl DrawLayer {
    /// Whether this layer needs one non-overlapping coat. Copper can become
    /// translucent when another copper layer is active. Opaque inks need no
    /// expensive union unless cutouts must reveal the layer beneath them.
    pub fn needs_coverage_mesh(&self) -> bool {
        self.kind != LayerKind::Schematic
            && (self.kind == LayerKind::Copper
                || self.color.0[3] < 255
                || self
                    .items
                    .iter()
                    .any(|i| i.clear || i.color.is_some_and(|c| c.0[3] < 255)))
    }
}

impl Mesh2 {
    /// Tessellate a board layer without overlapping triangles, including its
    /// stroke lettering. Adjacent traces, pads, vias and pours share one coat
    /// when the layer is translucent or dimmed. Negative artwork cuts only
    /// through this layer. Text using a system font stays with the renderer.
    pub fn board_layer(layer: &DrawLayer) -> Self {
        let mut paints: Vec<(Rgba, Vec<Ring>)> = Vec::new();
        let mut slots = HashMap::new();
        // Clear items erase only what the layer drew before them: a run of clear items is
        // subtracted from everything accumulated so far, and later dark items draw again.
        let mut clearing: Vec<Ring> = Vec::new();
        for item in &layer.items {
            if item.clear {
                contours(&item.prim, &mut clearing);
                continue;
            }
            if !clearing.is_empty() {
                erase(&mut paints, &std::mem::take(&mut clearing));
            }
            // Authored ink has the same group opacity as its layer.
            let color = item.color.map_or(layer.color, |ink| {
                let alpha = u16::from(ink.0[3]) * u16::from(layer.color.0[3]);
                ink.with_alpha(((alpha + 127) / 255) as u8)
            });
            let slot = *slots.entry(color.0).or_insert_with(|| {
                paints.push((color, Vec::new()));
                paints.len() - 1
            });
            contours(&item.prim, &mut paints[slot].1);
        }
        if !clearing.is_empty() {
            erase(&mut paints, &clearing);
        }

        let mut mesh = Self::default();
        let mut covered: Vec<Ring> = Vec::new();
        // A later, differently coloured paint (for instance, explicit lettering)
        // covers the earlier paint. Most board layers have just one colour.
        while let Some((paint, rings)) = paints.pop() {
            if rings.is_empty() {
                continue;
            }
            let shapes = if covered.is_empty() {
                rings.simplify_shape(FillRule::Positive)
            } else {
                rings.overlay(&covered, OverlayRule::Difference, FillRule::Positive)
            };
            for shape in shapes {
                let polygon = shape
                    .iter()
                    .map(|ring| ring.iter().map(|p| [p[0] as f32, p[1] as f32]).collect())
                    .collect::<Vec<_>>();
                mesh.fill(&polygon, paint);
                if !paints.is_empty() {
                    covered.extend(shape);
                }
            }
        }
        mesh
    }
}

/// Subtracts `clear` from every paint accumulated so far. The result keeps positive
/// winding for solid areas (holes wind the other way), so later items can be added to it.
fn erase(paints: &mut [(Rgba, Vec<Ring>)], clear: &[Ring]) {
    for (_, rings) in paints.iter_mut().filter(|(_, r)| !r.is_empty()) {
        *rings = rings
            .overlay(&clear, OverlayRule::Difference, FillRule::Positive)
            .into_iter()
            .flatten()
            .collect();
    }
}

fn contours(prim: &Prim, out: &mut Vec<Ring>) {
    match prim {
        Prim::Fill { rings } => {
            // Fill primitives define holes by index, regardless of source winding.
            // A global even-odd rule would instead punch out every overlap.
            for (index, ring) in rings.iter().enumerate() {
                if ring.len() < 3 {
                    if index == 0 {
                        return;
                    }
                    continue;
                }
                let mut r = ring.iter().map(|p| p.map(f64::from)).collect::<Ring>();
                let signed = r
                    .iter()
                    .zip(r.iter().cycle().skip(1))
                    .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
                    .sum::<f64>();
                if !signed.is_finite() {
                    // A non-finite coordinate would abort the boolean operations.
                    if index == 0 {
                        return;
                    }
                    continue;
                }
                if (signed < 0.0) == (index == 0) {
                    r.reverse();
                }
                out.push(r);
            }
        }
        Prim::Stroke {
            points,
            width,
            closed,
        } => stroke(points, *width, *closed, out),
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            let half = width.max(0.0) / 2.0;
            if !center.iter().all(|v| v.is_finite()) || !(radius + half).is_finite() {
                return;
            }
            if radius + half > 0.0 {
                out.push(disc(*center, radius + half));
            }
            if half > 0.0 && *radius > half {
                let mut hole = disc(*center, radius - half);
                hole.reverse();
                out.push(hole);
            }
        }
        Prim::Text { .. } => {
            if let Some(text) = prim.stroke_text() {
                for path in text.strokes {
                    stroke(&path, text.pen, false, out);
                }
            }
        }
        Prim::Image { .. } => {}
    }
}

fn disc(center: Pt, radius: f32) -> Ring {
    let [x, y] = center.map(f64::from);
    let count = segments(radius);
    let radius = f64::from(radius);
    (0..count)
        .map(|i| {
            let (s, c) = (i as f64 * std::f64::consts::TAU / count as f64).sin_cos();
            [x + radius * c, y + radius * s]
        })
        .collect()
}

/// A segment is one capsule. This avoids two intersecting full circles and
/// a rectangle at every joint while keeping the same round-ended trace.
fn stroke(points: &[Pt], width: f32, closed: bool, out: &mut Vec<Ring>) {
    if width.is_nan() || width <= 0.0 || width.is_infinite() || points.is_empty() {
        return;
    }
    if !points.iter().flatten().all(|v| v.is_finite()) {
        // A non-finite coordinate would abort the boolean operations.
        return;
    }
    let half = width * 0.5;
    let steps = segments(half).div_ceil(2);
    let radius = f64::from(half);
    let mut has_length = false;
    let count = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    for (start, end) in points.iter().zip(points.iter().cycle().skip(1)).take(count) {
        let [x0, y0] = start.map(f64::from);
        let [x1, y1] = end.map(f64::from);
        let (dx, dy) = (x1 - x0, y1 - y0);
        let length = dx.hypot(dy);
        if length <= 0.0 {
            continue;
        }
        let scale = radius / length;
        let (u, v) = (dy * scale, -dx * scale);
        let mut path = Vec::with_capacity(2 * steps + 2);
        for (x, y, sign) in [(x1, y1, 1.0), (x0, y0, -1.0)] {
            path.push([x + sign * u, y + sign * v]);
            for i in 1..steps {
                let (s, c) = (std::f64::consts::PI * i as f64 / steps as f64).sin_cos();
                path.push([x + sign * (u * c - v * s), y + sign * (v * c + u * s)]);
            }
            path.push([x - sign * u, y - sign * v]);
        }
        out.push(path);
        has_length = true;
    }
    if !has_length {
        out.push(disc(points[0], half));
    }
}
