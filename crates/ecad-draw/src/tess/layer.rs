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

/// The rings of one item (or of one erased piece) with their bounds, so that a clear run
/// only reworks the paint it can touch.
struct Group {
    rings: Vec<Ring>,
    /// `[min x, min y, max x, max y]`.
    bounds: [f64; 4],
}

impl Group {
    fn new(rings: Vec<Ring>) -> Self {
        Self {
            bounds: ring_bounds(&rings),
            rings,
        }
    }
}

fn ring_bounds(rings: &[Ring]) -> [f64; 4] {
    let mut b = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in rings.iter().flatten() {
        b = [
            b[0].min(p[0]),
            b[1].min(p[1]),
            b[2].max(p[0]),
            b[3].max(p[1]),
        ];
    }
    b
}

fn overlaps(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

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
        let [rest, _] = Self::board_layer_split(layer, |_| false);
        rest
    }

    /// [`Mesh2::board_layer`] in two coats: `[rest, picked]`, where `picked` covers the
    /// items `pick` selects (for instance one net) and `rest` covers everything else with
    /// the picked area cut away. Drawn together they cover what `board_layer` covers,
    /// with no overlap, so either coat can be tinted on its own without blending twice.
    /// Picked ink is on top of the layer's other paint; clear items erase both.
    pub fn board_layer_split(layer: &DrawLayer, pick: impl Fn(&crate::Item) -> bool) -> [Self; 2] {
        let mut paints: Vec<(Rgba, Vec<Group>)> = Vec::new();
        let mut picked: Vec<bool> = Vec::new();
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
            let on = pick(item);
            let slot = *slots.entry((color.0, on)).or_insert_with(|| {
                paints.push((color, Vec::new()));
                picked.push(on);
                paints.len() - 1
            });
            let mut rings = Vec::new();
            contours(&item.prim, &mut rings);
            if !rings.is_empty() {
                paints[slot].1.push(Group::new(rings));
            }
        }
        if !clearing.is_empty() {
            erase(&mut paints, &clearing);
        }
        let paints: Vec<(Rgba, Vec<Ring>)> = paints
            .into_iter()
            .map(|(color, groups)| (color, groups.into_iter().flat_map(|g| g.rings).collect()))
            .collect();
        // Picked paint last, so that it is laid first and covers the rest.
        let mut order: Vec<(bool, (Rgba, Vec<Ring>))> = picked.into_iter().zip(paints).collect();
        order.sort_by_key(|(on, _)| *on);

        let mut meshes = [Self::default(), Self::default()];
        let mut covered: Vec<Ring> = Vec::new();
        // A later, differently coloured paint (for instance, explicit lettering)
        // covers the earlier paint. Most board layers have just one colour.
        while let Some((on, (paint, rings))) = order.pop() {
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
                meshes[usize::from(on)].fill(&polygon, paint);
                if !order.is_empty() {
                    covered.extend(shape);
                }
            }
        }
        meshes
    }
}

/// The boundary rings (outlines and holes) of the area `prims` cover together, as each
/// renderer fills and strokes them.
pub(crate) fn area_outline(prims: &[Prim]) -> Vec<Vec<Pt>> {
    let mut rings = Vec::new();
    for prim in prims {
        contours(prim, &mut rings);
    }
    rings
        .simplify_shape(FillRule::Positive)
        .into_iter()
        .flatten()
        .map(|ring| {
            ring.into_iter()
                .map(|p| [p[0] as f32, p[1] as f32])
                .collect()
        })
        .collect()
}

/// Subtracts `clear` from every paint accumulated so far. The result keeps positive
/// winding for solid areas (holes wind the other way), so later items can be added to it.
///
/// Only the groups whose bounds meet the bounds of `clear` take part in the boolean (D4-6):
/// the others cannot lose anything, and under the positive fill rule the paint is the union
/// of its groups, so leaving them as they are is exact.
fn erase(paints: &mut [(Rgba, Vec<Group>)], clear: &[Ring]) {
    let reach = ring_bounds(clear);
    for (_, groups) in paints.iter_mut() {
        let (touched, kept): (Vec<Group>, Vec<Group>) = std::mem::take(groups)
            .into_iter()
            .partition(|g| overlaps(&g.bounds, &reach));
        *groups = kept;
        if touched.is_empty() {
            continue;
        }
        let rings: Vec<Ring> = touched.into_iter().flat_map(|g| g.rings).collect();
        groups.extend(
            rings
                .overlay(&clear, OverlayRule::Difference, FillRule::Positive)
                .into_iter()
                .map(Group::new),
        );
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

/// A stroke as the convex pieces of [`super::stroke_pieces`], the outline every renderer
/// strokes, each wound counter-clockwise for the positive fill rule.
fn stroke(points: &[Pt], width: f32, closed: bool, out: &mut Vec<Ring>) {
    super::stroke_pieces(points, width, closed, |piece| out.push(piece.to_vec()));
}
