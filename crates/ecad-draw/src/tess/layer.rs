//! Planar coverage for a PCB layer. The electrical objects stay separate in the
//! display list. Only their paint is combined, once, in board coordinates.

use std::borrow::Cow;

use ecad_model::plane2d;
use i_overlay::{
    core::{fill_rule::FillRule, overlay_rule::OverlayRule},
    float::{simplify::SimplifyShape, single::SingleFloatOverlay},
};

use super::{Mesh2, Ring, fill_rings, is_near, narrow, segments, signed_area};
use crate::lettering::{Fonts, text_ink_with};
use crate::{DrawLayer, LayerKind, Prim, Pt, Rgba, TextFont};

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
    let [[x0, y0], [x1, y1]] = plane2d::bounds(rings.iter().flatten().copied());
    [x0, y0, x1, y1]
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
    /// through this layer. Text using a system font stays with the renderer, but what such text takes away is cut out
    /// here: in the bundled face, or in the stroke font where there is none.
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
                letters(&item.prim, &Fonts::default(), &mut clearing);
                continue;
            }
            if !clearing.is_empty() {
                erase(&mut slots, &std::mem::take(&mut clearing));
            }
            // Authored ink has the same group opacity as its layer.
            let color = (item.color).map_or(layer.color, |ink| ink.faded(layer.color.0[3]));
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
    joined(&rings)
}

fn joined(rings: &[Ring]) -> Vec<Vec<Pt>> {
    let shapes = rings.simplify_shape(FillRule::Positive);
    shapes.into_iter().flat_map(narrow).collect()
}

/// The boundary rings of the letters of a text in any font.
pub(crate) fn letter_outline(prim: &Prim, fonts: &Fonts<'_>) -> Vec<Vec<Pt>> {
    let mut rings = Vec::new();
    letters(prim, fonts, &mut rings);
    joined(&rings)
}

/// [`contours`] with the letters of outline text too: in its face, or else in strokes.
fn letters(prim: &Prim, fonts: &Fonts<'_>, out: &mut Vec<Ring>) {
    if let Some(ink) = text_ink_with(prim, fonts) {
        for rings in &ink {
            fill_rings(rings, out);
        }
        return;
    }
    let mut prim = Cow::Borrowed(prim);
    if matches!(&*prim, Prim::Text { font, .. } if *font != TextFont::Stroke)
        && let Prim::Text { font, .. } = prim.to_mut()
    {
        *font = TextFont::Stroke;
    }
    contours(&prim, out);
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
            if !center.iter().all(|v| is_near(*v)) || !is_near(radius + half) {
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

/// Whether a ring is thinner than 0.1 µm all along, as between two pieces that meet and were rounded apart.
fn is_sliver(ring: &Ring) -> bool {
    const THIN: f64 = 1e-4;
    let next = ring.iter().cycle().skip(1);
    let length: f64 = ring
        .iter()
        .zip(next)
        .map(|(a, b)| plane2d::distance(*a, *b))
        .sum();
    signed_area(ring).abs() < THIN * length / 2.0
}

/// A stroke as the convex pieces of [`super::stroke_pieces`], the outline every renderer
/// strokes, each wound counter-clockwise for the positive fill rule.
///
/// Where the pen is much wider than the chords are long, each piece lies over many others, and a union of all of
/// them at once takes longer than the square of their number. Such a stroke is joined here, neighbours first.
fn stroke(points: &[Pt], width: f32, closed: bool, out: &mut Vec<Ring>) {
    /// The pieces that are joined at once.
    const FEW: usize = 16;
    /// How many others a piece may lie over in a stroke that is left in pieces.
    const DEEP: f32 = 8.0;
    let mut pieces: Vec<Ring> = Vec::new();
    super::stroke_pieces(points, width, closed, |piece| pieces.push(piece.to_vec()));
    let legs = points
        .array_windows()
        .map(|[a, b]| (a[0] - b[0]).hypot(a[1] - b[1]));
    let length: f32 = legs.sum();
    if pieces.len() <= 2 * FEW || width * pieces.len() as f32 <= DEEP * length {
        out.append(&mut pieces);
        return;
    }
    let mut parts: Vec<Vec<Ring>> = pieces.chunks(FEW).map(<[Ring]>::to_vec).collect();
    loop {
        for part in &mut parts {
            *part = part.simplify_shape(FillRule::Positive).concat();
            part.retain(|ring| !is_sliver(ring));
        }
        if parts.len() <= 1 {
            break;
        }
        parts = parts.chunks(2).map(<[Vec<Ring>]>::concat).collect();
    }
    out.extend(parts.into_iter().flatten());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(rings: &[Ring]) -> f64 {
        let shapes = rings.to_vec().simplify_shape(FillRule::Positive);
        shapes.iter().flatten().map(signed_area).sum()
    }

    fn wave(length: f32, n: usize) -> Vec<Pt> {
        let at = |i: usize| i as f32 / n as f32;
        let wave = |t: f32| [t * length, (t * 7.0).sin() * length * 0.2];
        (0..=n).map(|i| wave(at(i))).collect()
    }

    /// PV-DRAW-5.4: a stroke whose pieces lie over each other reaches the layer as one area, which is the same.
    #[test]
    fn a_pen_wider_than_its_line_is_long_is_one_area() {
        let points = wave(2000.0, 300);
        let mut pieces: Vec<Ring> = Vec::new();
        let mut joined: Vec<Ring> = Vec::new();
        super::super::stroke_pieces(&points, 2000.0, false, |p| pieces.push(p.to_vec()));
        stroke(&points, 2000.0, false, &mut joined);
        assert!(pieces.len() > 500 && joined.len() < 50, "{}", joined.len());

        // A short one, whose pieces can be joined at once to compare.
        let points = wave(20.0, 60);
        let (mut pieces, mut joined) = (Vec::new(), Vec::new());
        super::super::stroke_pieces(&points, 15.0, false, |p| pieces.push(p.to_vec()));
        stroke(&points, 15.0, false, &mut joined);
        assert!(joined.len() < pieces.len());
        let (a, b) = (area(&pieces), area(&joined));
        assert!((a - b).abs() < 1e-3, "{a} {b}");

        // A line of the usual width stays in pieces.
        let mut thin = Vec::new();
        stroke(&wave(20.0, 60), 0.2, false, &mut thin);
        assert!(thin.len() > 60);
    }
}
