//! What a selection and highlighted nets look like, as triangles in the millimetres of the drawing, for a renderer of
//! any kind.
//!
//! A highlighted net keeps its colours while the rest is dimmed: paint each layer dimmed and [`net_coats`] over it.
//! Selected objects are painted over everything, as [`Selected::glow`], [`Selected::lifted`] or [`trace`] has them:
//!
//! ```
//! use std::collections::BTreeSet;
//!
//! use ecad_draw::board::{BoardOptions, board_drawing};
//! use ecad_draw::emphasis::Selected;
//! use ecad_draw::{Owner, tess::Mesh2};
//!
//! # let board = ecad_model::Board::default();
//! let drawing = board_drawing(&board, &BoardOptions::default());
//! let shown: Vec<usize> = (0..drawing.layers.len()).filter(|i| drawing.layers[*i].visible).collect();
//! let chosen = BTreeSet::from([Owner::Component(3)]);
//! let over: Mesh2 = Selected::new(&drawing, &chosen, shown).lifted(true);
//! # assert_eq!(over.triangle_count(), 0);
//! ```

use std::collections::{BTreeSet, HashMap};

use crate::tess::Mesh2;
use crate::{Bounds, DrawLayer, Drawing, Item, LayerKind, Owner, Prim, Pt, Rgba};

/// KiCad's selection glow, a light cyan.
const GLOW: Rgba = Rgba::hex(0xa8_e4ff);
/// Glow width: 0.12 mm on the sheet, held between 1.5 and 5 screen pixels so it stays
/// thin when zoomed in and visible when zoomed out.
const GLOW_MM: f32 = 0.12;
const GLOW_PX: (f32, f32) = (1.5, 5.0);
/// How far a selected symbol's background fill moves toward white.
const BACKGROUND_LIFT: f32 = 0.6;
/// How far it is then tinted toward the glow colour.
const GLOW_TINT: f32 = 0.25;
/// How far selected board artwork moves toward white.
const BOARD_LIFT: f32 = 0.55;
fn lift(c: Rgba, t: f32) -> Rgba {
    let [r, g, b, a] = c.0;
    let up = |v: u8| (f32::from(v) + (255.0 - f32::from(v)) * t).round() as u8;
    Rgba([up(r), up(g), up(b), a])
}

/// The pale body of a selected symbol: lightened and tinted toward the glow.
pub fn lit_background(c: Rgba) -> Rgba {
    let [r, g, b, a] = lift(c, BACKGROUND_LIFT).0;
    let mix =
        |v: u8, w: u8| (f32::from(v) + (f32::from(w) - f32::from(v)) * GLOW_TINT).round() as u8;
    Rgba([mix(r, GLOW.0[0]), mix(g, GLOW.0[1]), mix(b, GLOW.0[2]), a])
}

fn light(c: Rgba) -> bool {
    let [r, g, b, _] = c.0;
    0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b) > 160.0
}

/// Whether `prim` is filled ink that hides what lies under it.
pub fn is_area(prim: &Prim) -> bool {
    match prim {
        Prim::Fill { .. } => true,
        Prim::Circle { width, .. } => *width <= 0.0,
        _ => false,
    }
}

/// Whether `prim` in this colour is the body of a symbol: filled, and pale, not ink-coloured as a pin arrow.
pub fn is_background(prim: &Prim, color: Rgba) -> bool {
    matches!(prim, Prim::Fill { .. }) && light(color)
}

/// How far [`Selected::glow`] reaches around the ink at `scale` screen points per millimetre: 0.12 mm, and never
/// less than 1.5 or more than 5 points.
pub fn glow_width(scale: f32) -> f32 {
    (GLOW_MM * scale).clamp(GLOW_PX.0, GLOW_PX.1) / scale
}

/// Adds the glow of an item, `g` millimetres wide around its ink.
pub fn add_glow(mesh: &mut Mesh2, item: &Item, g: f32) {
    let prim = &item.prim;
    match prim {
        Prim::Fill { rings } => {
            mesh.fill(rings, GLOW);
            for ring in rings {
                mesh.polyline(ring, 2.0 * g, true, GLOW);
            }
        }
        Prim::Stroke {
            points,
            width,
            closed,
        } => mesh.polyline(points, width + 2.0 * g, *closed, GLOW),
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            if *width > 0.0 {
                mesh.ring(
                    *center,
                    (radius - width / 2.0 - g).max(0.0),
                    radius + width / 2.0 + g,
                    GLOW,
                );
            } else {
                mesh.disc(*center, radius + g, GLOW);
            }
        }
        Prim::Text { .. } => {
            if let Some(t) = prim.stroke_text() {
                for s in &t.strokes {
                    mesh.polyline(s, t.pen + 2.0 * g, false, GLOW);
                }
            } else {
                // Outline text is painted over the artwork and is not in this mesh: a translucent plate
                // keeps it readable.
                let b = item.bounds();
                if !b.is_empty() {
                    mesh.fill(&[rect_ring(&b.expand(g))], GLOW.with_alpha(0x70));
                }
            }
        }
        Prim::Image {
            min,
            max,
            rotation,
            opacity,
            ..
        } => {
            if *opacity > 0.0 || !opacity.is_finite() {
                let corners = crate::image_corners(*min, *max, *rotation);
                mesh.polyline(&corners, 2.0 * g, true, GLOW);
            }
        }
    }
}

fn rect_ring(b: &Bounds) -> Vec<Pt> {
    vec![b.min, [b.max[0], b.min[1]], b.max, [b.min[0], b.max[1]]]
}

fn add_trace(mesh: &mut Mesh2, prim: &Prim, ink: Rgba, pen: f32, more: f32) {
    let fill = ink.with_alpha(((u16::from(ink.0[3]) * 0x47 + 127) / 255) as u8);
    match prim {
        Prim::Fill { rings } => {
            mesh.fill(rings, fill);
            for ring in rings {
                mesh.polyline(ring, pen, true, ink);
            }
        }
        Prim::Stroke {
            points,
            width,
            closed,
        } => mesh.polyline(points, width + more, *closed, ink),
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            if *width == 0.0 {
                mesh.disc(*center, *radius, fill);
            }
            let half = f32::midpoint(*width, pen);
            mesh.ring(*center, (radius - half).max(0.0), radius + half, ink);
        }
        Prim::Image { .. } | Prim::Text { .. } => {}
    }
}

/// The objects that `is_on` names, traced in `ink`: a line of `pen` millimetres around what is filled, and lines and
/// tracks wider by `more`, over a fill of less than a third of its opacity. `layers` are the ones shown, back to
/// front, as places in [`Drawing::layers`].
///
/// Pads and vias are on many layers. Each is traced once, on the foremost layer shown, and on its hole only when
/// nothing else of it is.
pub fn trace(
    drawing: &Drawing,
    layers: &[usize],
    is_on: impl Fn(Owner) -> bool,
    ink: Rgba,
    [pen, more]: [f32; 2],
) -> Mesh2 {
    let is_traced = |item: &Item| !item.clear && item.owner.is_some_and(&is_on);
    let shown = || {
        let layers = layers.iter().rev();
        layers.filter_map(|&i| Some((i, drawing.layers.get(i)?)))
    };
    let mut copies: HashMap<Owner, usize> = HashMap::new();
    for drill in [false, true] {
        for (index, layer) in shown().filter(|(_, l)| (l.kind == LayerKind::Drill) == drill) {
            for item in layer.items.iter().filter(|it| is_traced(it)) {
                if let Some(owner @ (Owner::Pad(_) | Owner::Via(_))) = item.owner {
                    copies.entry(owner).or_insert(index);
                }
            }
        }
    }
    let mut mesh = Mesh2::default();
    for (index, layer) in shown() {
        for item in layer.items.iter().filter(|it| is_traced(it)) {
            let copy = item.owner.and_then(|o| copies.get(&o));
            if copy.is_none_or(|copy| *copy == index) {
                add_trace(&mut mesh, &item.prim, ink, pen, more);
            }
        }
    }
    mesh
}

/// Adds the triangles of `part` over those of `mesh`.
fn append(mesh: &mut Mesh2, part: &Mesh2) {
    let first = mesh.positions.len() as u32;
    mesh.positions.extend_from_slice(&part.positions);
    mesh.colors.extend_from_slice(&part.colors);
    mesh.indices.extend(part.indices.iter().map(|i| first + i));
}

/// The artwork of each of `nets` on `layer`, in its own colours, to be drawn over the dimmed layer. `None` for a
/// net without any there. A layer drawn
/// as one coat gets each net's coat as one coat too, with the clear items that follow the
/// net's items (antipads, knockouts) still erasing it; the rest of the layer is not
/// tessellated again.
pub fn net_coats(layer: &DrawLayer, nets: &[usize]) -> Vec<(usize, Option<Mesh2>)> {
    let mut on: HashMap<usize, Vec<usize>> = nets.iter().map(|&n| (n, Vec::new())).collect();
    let mut clears = Vec::new();
    for (i, it) in layer.items.iter().enumerate() {
        if it.clear {
            clears.push((i, it.bounds()));
        } else if let Some(list) = it.net.and_then(|n| on.get_mut(&n)) {
            list.push(i);
        }
    }
    let planar = layer.needs_coverage_mesh();
    nets.iter()
        .map(|&n| {
            let items = &on[&n];
            let coat = (!items.is_empty()).then(|| {
                if planar {
                    Mesh2::board_layer(&net_layer(layer, items, &clears))
                } else {
                    let mut mesh = Mesh2::default();
                    for item in items.iter().map(|&i| &layer.items[i]) {
                        mesh.add(&item.prim, item.color.unwrap_or(layer.color));
                    }
                    mesh
                }
            });
            (n, coat)
        })
        .collect()
}

/// `layer` with only the items at `on` (ascending), and the clear items after the first
/// of them that can touch them, in drawing order.
fn net_layer(layer: &DrawLayer, on: &[usize], clears: &[(usize, Bounds)]) -> DrawLayer {
    let mut out = DrawLayer {
        grid: None,
        ..layer.emptied()
    };
    // Merge the net's items with the clear operations in file order. Avoid
    // rescanning every other net's copper once per selected net.
    let Some(&first) = on.first() else { return out };
    let mut cuts = clears.partition_point(|&(i, _)| i < first);
    let mut drawn = Bounds::EMPTY;
    for (k, &i) in on.iter().enumerate() {
        let it = &layer.items[i];
        out.items.push(it.clone());
        if cuts == clears.len() {
            continue;
        }
        drawn.union(&it.bounds());
        let next = on.get(k + 1).copied().unwrap_or(layer.items.len());
        while let Some(&(cut, bounds)) = clears.get(cuts)
            && cut < next
        {
            if bounds.intersects(&drawn) {
                out.items.push(layer.items[cut].clone());
            }
            cuts += 1;
        }
    }
    out
}

/// The selected objects of a drawing.
#[derive(Debug, Clone)]
pub struct Selected<'a> {
    drawing: &'a Drawing,
    owners: &'a BTreeSet<Owner>,
    layers: Vec<usize>,
}

impl<'a> Selected<'a> {
    /// The `owners` in a drawing whose `layers` are shown: their places in [`Drawing::layers`], back to front.
    pub fn new(drawing: &'a Drawing, owners: &'a BTreeSet<Owner>, layers: Vec<usize>) -> Self {
        Self {
            drawing,
            owners,
            layers,
        }
    }

    /// Whether an item of `owner` is drawn as selected. With `parts`, the pins and fields of
    /// a selected symbol, the pins of a selected sheet link and the pads of a selected
    /// component count too.
    pub fn covers(&self, owner: Owner, parts: bool) -> bool {
        let targets = &self.drawing.targets;
        if targets.opposite.contains(&owner) {
            return false;
        }
        self.owners.contains(&owner)
            || parts
                && match owner {
                    Owner::Pin { symbol, .. } | Owner::Field { symbol, .. } => {
                        self.owners.contains(&Owner::Symbol(symbol))
                    }
                    Owner::SheetPin { sheet, .. } => {
                        self.owners.contains(&Owner::SheetSymbol(sheet))
                    }
                    _ => targets
                        .members
                        .get(&owner)
                        .is_some_and(|c| self.owners.contains(c)),
                }
    }

    /// Selected items on visible layers, `(layer, item)`, back to front. A through pad
    /// keeps only its foremost visible copy, with the drill over it.
    fn items(&self, parts: bool) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut pads = HashMap::new();
        for &index in self.layers.iter().rev() {
            let Some(layer) = self.drawing.layers.get(index) else {
                continue;
            };
            for (i, item) in layer.items.iter().enumerate().rev() {
                if item.clear || !item.owner.is_some_and(|o| self.covers(o, parts)) {
                    continue;
                }
                if let Some(Owner::Pad(p)) = item.owner
                    && layer.kind != LayerKind::Drill
                    && *pads.entry(p).or_insert(index) != index
                {
                    continue;
                }
                out.push((index, i));
            }
        }
        out.reverse();
        out
    }

    /// KiCad sheets: a glow `g` millimetres wide behind every selected stroke and text, and
    /// the artwork painted again over it. The parts of a selected symbol glow with it. Filled areas are left out:
    /// painted here they would hide what lies on them. Paint them in their own place in the drawing, with
    /// [`add_glow`] and [`lit_background`].
    pub fn glow(&self, g: f32) -> Mesh2 {
        let items = self.items(true);
        let item = |&(l, i): &(usize, usize)| {
            let layer = &self.drawing.layers[l];
            let it = &layer.items[i];
            (it, it.color.unwrap_or(layer.color))
        };
        let in_place = |&&(l, i): &&(usize, usize)| {
            let layer = &self.drawing.layers[l];
            layer.kind == LayerKind::Schematic && is_area(&layer.items[i].prim)
        };
        let mut mesh = Mesh2::default();
        for (it, _) in items.iter().filter(|i| !in_place(i)).map(item) {
            add_glow(&mut mesh, it, g);
        }
        for (it, color) in items.iter().filter(|i| !in_place(i)).map(item) {
            mesh.add(&it.prim, color);
        }
        mesh
    }

    /// Boards: the selected artwork painted again in its own colours moved toward white, with `parts` also the
    /// pads of a selected component.
    /// Drill holes keep their colour so pads stay open, and clear items still cut through
    /// the selected artwork that lies under them (knockout text, antipads).
    pub fn lifted(&self, parts: bool) -> Mesh2 {
        let mut mesh = Mesh2::default();
        let items = self.items(parts);
        for on in items.chunk_by(|a, b| a.0 == b.0) {
            let layer = &self.drawing.layers[on[0].0];
            let lifted = |color: Rgba| {
                if layer.kind == LayerKind::Drill {
                    color
                } else {
                    lift(color, BOARD_LIFT)
                }
            };
            let clears: Vec<(usize, Bounds)> = (layer.items.iter().enumerate())
                .filter(|(_, it)| it.clear)
                .map(|(i, it)| (i, it.bounds()))
                .collect();
            if clears.is_empty() {
                for &(_, i) in on {
                    let it = &layer.items[i];
                    mesh.add(&it.prim, lifted(it.color.unwrap_or(layer.color)));
                }
                continue;
            }
            let on: Vec<usize> = on.iter().map(|&(_, i)| i).collect();
            let mut part = net_layer(layer, &on, &clears);
            part.color = lifted(part.color);
            for it in &mut part.items {
                it.color = it.color.map(lifted);
            }
            append(&mut mesh, &Mesh2::board_layer(&part));
        }
        mesh
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(m: &Mesh2) -> f64 {
        let triangles = m.indices.as_chunks::<3>().0.iter();
        let of = |t: &[u32; 3]| {
            let [a, b, c] = t.map(|k| m.positions[k as usize].map(f64::from));
            ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
        };
        triangles.map(of).sum()
    }

    /// PV-DRAW-9.1: clear items erase a net's coat as they erase the layer: only what was drawn before
    /// them, on a layer drawn as one coat (a negative plane's antipads, knockouts).
    #[test]
    fn clear_items_erase_a_nets_coat_on_a_one_coat_layer() {
        let square = |x: f32| Prim::Fill {
            rings: vec![vec![[x, 0.0], [x + 4.0, 0.0], [x + 4.0, 4.0], [x, 4.0]]],
        };
        let hole = |x: f32| {
            let mut it = Item::new(Prim::Circle {
                center: [x + 2.0, 2.0],
                radius: 1.0,
                width: 0.0,
            });
            it.clear = true;
            it
        };
        let mut l = DrawLayer::new(
            "in1",
            "In1",
            LayerKind::Copper,
            Rgba::hex(0x00c0_8040),
            true,
        );
        // Net 7 drawn, then a void in it; a void in net 8's place before net 8 is drawn.
        l.items.push(Item::new(square(0.0)).net(Some(7)));
        l.items.push(hole(0.0));
        l.items.push(hole(10.0));
        l.items.push(Item::new(square(10.0)).net(Some(8)));
        let coats = net_coats(&l, &[7, 8, 9]);
        let a = |k: usize| coats[k].1.as_ref().map(area);
        let disc = std::f64::consts::PI;
        assert!((a(0).unwrap() - (16.0 - disc)).abs() < 0.1, "{:?}", a(0));
        assert!((a(1).unwrap() - 16.0).abs() < 1e-3, "{:?}", a(1));
        assert!(a(2).is_none(), "net 9 is not on the layer");
        // The net 7 coat does not carry net 8's void with it.
        let clears = [(1, l.items[1].bounds()), (2, l.items[2].bounds())];
        assert_eq!(net_layer(&l, &[0], &clears).items.len(), 2);
        // A later positive on the same net must fill the earlier cutout again.
        l.items.push(Item::new(square(0.0)).net(Some(7)));
        let filled = net_coats(&l, &[7]);
        assert!((area(filled[0].1.as_ref().unwrap()) - 16.0).abs() < 1e-3);
    }

    /// PV-DRAW-9.2, PV-DRAW-9.3
    #[test]
    fn a_selected_part_is_drawn_once_with_its_pads_and_open_holes() {
        use ecad_model::board::{Component, Drill, Pad, PadShape};
        use ecad_model::geometry::{Point, Size, mm};
        use ecad_model::layer::LayerSpan;
        let mut board = ecad_model::Board {
            copper_layer_count: 2,
            components: vec![Component::default()],
            ..ecad_model::Board::default()
        };
        board.pads.push(Pad {
            shape: PadShape::Rect,
            position: Point::from_mm(1.0, 1.0),
            size: Size::new(mm(2.0), mm(2.0)),
            copper: Some(LayerSpan::THROUGH),
            drill: Some(Drill {
                diameter: mm(1.0),
                plated: true,
                ..Drill::default()
            }),
            component: Some(0),
            ..Pad::default()
        });
        let drawing = crate::board::board_drawing(&board, &crate::board::BoardOptions::default());
        let copper = |l: &DrawLayer| matches!(l.kind, LayerKind::Copper | LayerKind::Drill);
        let shown: Vec<usize> = (0..drawing.layers.len())
            .filter(|i| copper(&drawing.layers[*i]))
            .collect();
        let part = BTreeSet::from([Owner::Component(0)]);
        let selected = Selected::new(&drawing, &part, shown.clone());
        assert!(selected.covers(Owner::Pad(0), true) && !selected.covers(Owner::Pad(0), false));
        assert_eq!(selected.lifted(false).triangle_count(), 0);
        // One land of the two, and the hole over it in its own colour.
        let lifted = selected.lifted(true);
        let hole = std::f64::consts::FRAC_PI_4;
        assert!(
            (area(&lifted) - 4.0 - hole).abs() < 0.02,
            "{}",
            area(&lifted)
        );
        let front = drawing.layers.iter().rfind(|l| l.kind == LayerKind::Copper);
        let front = lift(front.expect("copper").color, BOARD_LIFT);
        assert!(lifted.colors.contains(&front));

        let ink = Rgba([255, 0, 0, 255]);
        let traced = trace(&drawing, &shown, |o| o == Owner::Pad(0), ink, [0.1, 0.0]);
        let once = trace(
            &drawing,
            &shown[1..],
            |o| o == Owner::Pad(0),
            ink,
            [0.1, 0.0],
        );
        assert_eq!(traced, once, "the land behind it is not traced too");
        assert!(area(&traced) > 4.0);
    }

    #[test]
    fn picture_glow_follows_the_turned_frame() {
        let min = [-4.0, -1.0];
        let max = [4.0, 1.0];
        let picture = Prim::Image {
            min,
            max,
            rotation: 45.0,
            image: 0,
            opacity: 1.0,
        };
        let mut mesh = Mesh2::default();
        add_glow(&mut mesh, &Item::new(picture), 0.1);
        let corners = crate::image_corners(min, max, 45.0);
        assert!(!mesh.positions.is_empty(), "missing frame");
        assert!(
            mesh.positions
                .iter()
                .all(|&p| crate::dist_to_polyline(&corners, true, p) <= 0.101)
        );
    }

    #[test]
    fn a_traced_pad_keeps_a_translucent_fill_and_an_edge_that_is_seen() {
        let mut mesh = Mesh2::default();
        let square = Prim::Fill {
            rings: vec![vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]]],
        };
        let ink = Rgba([255, 139, 36, 255]);
        add_trace(&mut mesh, &square, ink, 0.6, 1.0);
        assert!(mesh.colors.contains(&ink));
        assert!(mesh.colors.contains(&ink.with_alpha(0x47)));
        assert!(mesh.colors.iter().all(|c| c.0[..3] == ink.0[..3]));
    }
}
