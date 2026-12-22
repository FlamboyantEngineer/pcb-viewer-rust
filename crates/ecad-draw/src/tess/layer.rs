//! Planar coverage for a PCB layer. The electrical objects stay separate in the
//! display list. Only their paint is combined, once, in board coordinates.

use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::{simplify::SimplifyShape, single::SingleFloatOverlay},
};

use super::{Mesh2, Ring, fill_rings, narrow, segments};
use crate::{DrawLayer, LayerKind, Prim, Pt, Rgba};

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

/// Paint of one colour, laid in one go between the slots before and after it.
struct Slot {
    color: Rgba,
    /// Whether the caller picked its items.
    picked: bool,
    groups: Vec<Group>,
    /// Bounds of every group ever added.
    bounds: [f64; 4],
}

/// The slot an item goes to: the last one of its colour, unless paint of another colour
/// that was laid after that slot reaches the item. Then the item is on top of that paint
/// and needs a slot of its own.
fn slot(slots: &[Slot], color: Rgba, picked: bool, bounds: &[f64; 4]) -> Option<usize> {
    for (i, s) in slots.iter().enumerate().rev() {
        if s.picked != picked {
            continue;
        }
        if s.color == color {
            return Some(i);
        }
        if overlaps(&s.bounds, bounds) && s.groups.iter().any(|g| overlaps(&g.bounds, bounds)) {
            return None;
        }
    }
    None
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
        let mut slots: Vec<Slot> = Vec::new();
        // Clear items erase only what the layer drew before them: a run of clear items is
        // subtracted from everything accumulated so far, and later dark items draw again.
        let mut clearing: Vec<Ring> = Vec::new();
        for item in &layer.items {
            if item.clear {
                contours(&item.prim, &mut clearing);
                continue;
            }
            if !clearing.is_empty() {
                erase(&mut slots, &std::mem::take(&mut clearing));
            }
            // Authored ink has the same group opacity as its layer.
            let color = item.color.map_or(layer.color, |ink| {
                let alpha = u16::from(ink.0[3]) * u16::from(layer.color.0[3]);
                ink.with_alpha(((alpha + 127) / 255) as u8)
            });
            let on = pick(item);
            let mut rings = Vec::new();
            contours(&item.prim, &mut rings);
            if rings.is_empty() {
                continue;
            }
            let group = Group::new(rings);
            let b = group.bounds;
            if let Some(i) = slot(&slots, color, on, &b) {
                let s = &mut slots[i];
                s.bounds = [
                    s.bounds[0].min(b[0]),
                    s.bounds[1].min(b[1]),
                    s.bounds[2].max(b[2]),
                    s.bounds[3].max(b[3]),
                ];
                s.groups.push(group);
            } else {
                slots.push(Slot {
                    color,
                    picked: on,
                    groups: vec![group],
                    bounds: b,
                });
            }
        }
        if !clearing.is_empty() {
            erase(&mut slots, &clearing);
        }
        // Picked paint last, so that it is laid first and covers the rest.
        slots.sort_by_key(|s| s.picked);

        let mut meshes = [Self::default(), Self::default()];
        // What later paint covers, in pieces, so that each slot meets only what is near it.
        let mut covered: Vec<Group> = Vec::new();
        // Later, differently coloured paint (for instance, explicit lettering)
        // covers the earlier paint. Most board layers have just one colour.
        while let Some(s) = slots.pop() {
            let rings: Vec<Ring> = s.groups.into_iter().flat_map(|g| g.rings).collect();
            if rings.is_empty() {
                continue;
            }
            let over: Vec<&Ring> = covered
                .iter()
                .filter(|g| overlaps(&g.bounds, &s.bounds))
                .flat_map(|g| &g.rings)
                .collect();
            let shapes = if over.is_empty() {
                rings.simplify_shape(FillRule::Positive)
            } else {
                let over: Vec<Ring> = over.into_iter().cloned().collect();
                rings.overlay(&over, OverlayRule::Difference, FillRule::Positive)
            };
            let mesh = &mut meshes[usize::from(s.picked)];
            for shape in shapes {
                if !slots.is_empty() {
                    covered.push(Group::new(shape.clone()));
                }
                mesh.fill_simple(&narrow(shape), s.color);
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
        .flat_map(narrow)
        .collect()
}

/// Subtracts `clear` from every paint accumulated so far. The result keeps positive
/// winding for solid areas (holes wind the other way), so later items can be added to it.
///
/// Only the groups whose bounds meet the bounds of `clear` take part in the boolean:
/// the others cannot lose anything, and under the positive fill rule the paint is the union
/// of its groups, so leaving them as they are is exact.
fn erase(slots: &mut [Slot], clear: &[Ring]) {
    let reach = ring_bounds(clear);
    for groups in slots.iter_mut().map(|s| &mut s.groups) {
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
        // Fill primitives define holes by index, regardless of source winding.
        // A global even-odd rule would instead punch out every overlap.
        Prim::Fill { rings } => fill_rings(rings, out),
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
