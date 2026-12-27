//! Screen-space feedback kept separate from cached document artwork.

use super::look::{DrawingLook, ink, veil};
use super::{
    Bounds, BoxList, Color32, DrawingView, Highlight, Mesh2, Owner, Pos2, Prim, Rect, Rgba,
    SHEET_DIM, Shape, Stroke, StrokeKind, Tess, c32, is_area, is_stroke_text, net, vec2,
};
use ecad_draw::{LayerKind, Pt};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

/// How selected objects are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
#[non_exhaustive]
pub enum SelectionLook {
    /// Gold boxes around components and symbols, orange overlays on their parts.
    #[default]
    Markers,
    /// Like KiCad: on sheets a glow that follows the selected strokes, text and pins, with
    /// a lighter symbol background; on boards the selected artwork whitened in its own colours.
    KiCad,
    /// Like Altium: on sheets green dashed boxes around symbols and text and a dashed line
    /// along wires; on boards a white veil over the whole footprint.
    Altium,
    /// A line around each selected object of any kind, in [`DrawingLook::selected`], and nothing on its
    /// artwork, whose colours and hatches stay to be seen.
    Outline,
}

impl SelectionLook {
    /// The look of the tool a design comes from: Altium's for Altium, KiCad's otherwise.
    pub fn for_format(format: ecad_model::SourceFormat) -> Self {
        match format {
            ecad_model::SourceFormat::Altium => Self::Altium,
            _ => Self::KiCad,
        }
    }
}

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
/// Altium's selection green, its wire vertex grips and its footprint veil.
const ALTIUM_GREEN: Color32 = Color32::from_rgb(0, 230, 0);
const ALTIUM_GRIP: Color32 = Color32::from_rgb(0, 220, 220);
const ALTIUM_VEIL: Color32 = Color32::from_rgba_premultiplied(0x80, 0x80, 0x80, 0x80);

fn lift(c: Rgba, t: f32) -> Rgba {
    let [r, g, b, a] = c.0;
    let up = |v: u8| (f32::from(v) + (255.0 - f32::from(v)) * t).round() as u8;
    Rgba([up(r), up(g), up(b), a])
}

/// A selected symbol's background: lightened and tinted toward the glow.
fn lit_background(c: Rgba) -> Rgba {
    let [r, g, b, a] = lift(c, BACKGROUND_LIFT).0;
    let mix =
        |v: u8, w: u8| (f32::from(v) + (f32::from(w) - f32::from(v)) * GLOW_TINT).round() as u8;
    Rgba([mix(r, GLOW.0[0]), mix(g, GLOW.0[1]), mix(b, GLOW.0[2]), a])
}

fn light(c: Rgba) -> bool {
    let [r, g, b, _] = c.0;
    0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b) > 160.0
}

/// A background fill: filled, and pale (a symbol body), not ink-coloured (a pin arrow).
fn background(prim: &Prim, color: Rgba) -> bool {
    matches!(prim, Prim::Fill { .. }) && light(color)
}

/// The glow width in millimetres at `scale` points per millimetre.
fn glow_width(scale: f32) -> f32 {
    (GLOW_MM * scale).clamp(GLOW_PX.0, GLOW_PX.1) / scale
}

/// What a selection changes inside a sheet's own artwork: KiCad's look lights the filled
/// bodies of the selection, and `dim_others` keeps the selection bright. Both are painted in
/// the selection's place in the drawing order, so what lies on a body stays visible.
pub(super) struct SheetRepaint {
    key: u64,
    /// By layer: the lit paper inside selected bodies without a fill, under everything.
    paper: HashMap<usize, Tess>,
    /// By layer and batch.
    batches: HashMap<(usize, usize), BatchRepaint>,
}

pub(super) struct BatchRepaint {
    /// Painted over the batch's fills and strokes, under its text.
    pub(super) art: Tess,
    /// Painted over the batch's stroke text.
    pub(super) text: Tess,
}

impl SheetRepaint {
    pub(super) fn paper(&self, layer: usize) -> Option<&Tess> {
        self.paper.get(&layer)
    }

    pub(super) fn batch(&self, layer: usize, batch: usize) -> Option<&BatchRepaint> {
        self.batches.get(&(layer, batch))
    }
}

/// A wire as drawn, put together again from the marks of its dash style: ecad-draw cuts a
/// dashed line into one stroke per mark (PV-DRAW-1.7).
struct WireRun {
    owner: Owner,
    width: f32,
    points: Vec<Pt>,
}

impl WireRun {
    /// Points nearer than this are one, millimetres.
    const SAME: f32 = 1e-3;

    /// `points` without repeated ones, which have no direction.
    fn distinct(points: &[Pt]) -> Vec<Pt> {
        let mut out: Vec<Pt> = Vec::with_capacity(points.len());
        for &p in points {
            if out
                .last()
                .is_none_or(|q| (p[0] - q[0]).hypot(p[1] - q[1]) > Self::SAME)
            {
                out.push(p);
            }
        }
        out
    }

    /// Adds the next mark when it continues the run: at most a gap further along the same
    /// line, or round a corner that lies in the gap. `false` when it does not.
    fn join(&mut self, mark: &[Pt]) -> bool {
        let sub = |a: Pt, b: Pt| [a[0] - b[0], a[1] - b[1]];
        let cross = |a: Pt, b: Pt| a[0] * b[1] - a[1] * b[0];
        let unit = |v: Pt| {
            let l = v[0].hypot(v[1]);
            [v[0] / l, v[1] / l]
        };
        // The gap of `ecad_draw::dash_pattern`, with room for rounding.
        let pen = self.width.max(0.1);
        let (gap, tolerance) = (4.0 * pen * 1.01 + Self::SAME, 0.05 * pen);
        let (&[.., a, b], &[c, ..]) = (self.points.as_slice(), mark) else {
            return false;
        };
        let between = sub(c, b);
        let distance = between[0].hypot(between[1]);
        if distance.is_nan() || distance > gap {
            return false;
        }
        let mark = Self::distinct(mark);
        let &[c, d, ..] = mark.as_slice() else {
            return true;
        };
        let (from, to) = (unit(sub(b, a)), unit(sub(d, c)));
        let same_way = from[0] * to[0] + from[1] * to[1] > 0.99;
        let ahead = from[0] * between[0] + from[1] * between[1];
        let straight = same_way && ahead >= -tolerance && cross(from, between).abs() <= tolerance;
        // The end of the last mark is no vertex; a corner in the gap is one.
        let mut corner = None;
        if !straight {
            // `b + s * from` and `c - t * to` meet in the corner.
            let turn = cross(from, to);
            let (s, t) = (cross(between, to) / turn, cross(from, between) / turn);
            let near = |v: f32| (-tolerance..=gap).contains(&v);
            if turn.abs() < 1e-3 || !near(s) || !near(t) {
                return false;
            }
            corner = Some([b[0] + s * from[0], b[1] + s * from[1]]);
        }
        self.points.pop();
        self.points.extend(corner);
        self.points.extend_from_slice(&mark[1..]);
        true
    }
}

/// Adds the glow of `prim`, `g` millimetres wide around its ink.
fn add_glow(mesh: &mut Mesh2, prim: &Prim, bounds: Bounds, g: f32) {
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
            } else if !bounds.is_empty() {
                // Outline text is painted by egui over the artwork, not into this mesh:
                // a translucent plate keeps it readable.
                let b = bounds.expand(g);
                mesh.fill(&[rect_ring(&b)], GLOW.with_alpha(0x70));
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
                let corners = ecad_draw::image_corners(*min, *max, *rotation);
                mesh.polyline(&corners, 2.0 * g, true, GLOW);
            }
        }
    }
}

fn rect_ring(b: &Bounds) -> Vec<Pt> {
    vec![b.min, [b.max[0], b.min[1]], b.max, [b.min[0], b.max[1]]]
}

/// Altium's selection dashes: 4 px on, 3 px off.
const DASH: f32 = 4.0;
const DASH_GAP: f32 = 3.0;

/// Dashes along the polyline `points`, only where it crosses `clip`, in the phase they have
/// along the whole polyline, so that panning does not make them crawl.
fn dashed(shapes: &mut Vec<Shape>, points: &[Pos2], width: f32, clip: Rect) {
    let stroke = Stroke::new(width, ALTIUM_GREEN);
    let period = f64::from(DASH + DASH_GAP);
    let mut along = 0.0_f64;
    for &[a, b] in points.array_windows::<2>() {
        let length = f64::from((b - a).length());
        if !length.is_finite() || length <= 0.0 {
            continue;
        }
        if let Some((t0, t1)) = clip_segment(a, b, clip) {
            let (u0, u1) = (along + t0 * length, along + t1 * length);
            let at = |u: f64| a + (b - a) * (((u - along) / length) as f32);
            // The dashes that start before `u1`, from the one that covers `u0`.
            let first = (u0 / period).floor();
            let count = ((u1 - first * period) / period).ceil().max(0.0) as u64;
            for k in 0..count {
                let start = (first + k as f64) * period;
                let (lo, hi) = (start.max(u0), (start + f64::from(DASH)).min(u1));
                if hi > lo {
                    shapes.push(Shape::line_segment([at(lo), at(hi)], stroke));
                }
            }
        }
        along += length;
    }
}

/// The part of segment `a`–`b` inside `clip`, as parameters from `a` (0) to `b` (1)
/// (Liang–Barsky).
fn clip_segment(a: Pos2, b: Pos2, clip: Rect) -> Option<(f64, f64)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [
        (-d.x, a.x - clip.min.x),
        (d.x, clip.max.x - a.x),
        (-d.y, a.y - clip.min.y),
        (d.y, clip.max.y - a.y),
    ] {
        let (p, q) = (f64::from(p), f64::from(q));
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                t0 = t0.max(t);
            } else {
                t1 = t1.min(t);
            }
        }
    }
    (t0 < t1).then_some((t0, t1))
}

fn grip(shapes: &mut Vec<Shape>, at: Pos2, fill: Color32) {
    let r = Rect::from_center_size(at, vec2(6.0, 6.0));
    shapes.push(Shape::rect_filled(r, 0.0, fill));
    shapes.push(Shape::rect_stroke(
        r,
        0.0,
        Stroke::new(1.0, Color32::from_rgb(0, 80, 80)),
        StrokeKind::Inside,
    ));
}

fn box_owner(owner: Owner) -> bool {
    matches!(
        owner,
        Owner::Component(_)
            | Owner::Symbol(_)
            | Owner::Field { .. }
            | Owner::SheetSymbol(_)
            | Owner::Label(_)
            | Owner::SheetPin { .. }
    )
}

fn marked_box(
    shapes: &mut Vec<Shape>,
    bounds: Rect,
    owner: Owner,
    hover: bool,
    look: &DrawingLook,
) {
    if matches!(owner, Owner::Field { .. }) {
        let ink = if hover { look.hover } else { look.field };
        shapes.push(Shape::Rect(egui::epaint::RectShape::new(
            bounds.expand(2.5),
            0.0,
            c32(veil(ink, 0x47)),
            Stroke::new(if hover { 1.5 } else { 2.5 }, ink),
            StrokeKind::Middle,
        )));
        return;
    }
    if hover && matches!(owner, Owner::SheetSymbol(_)) {
        shapes.push(Shape::rect_stroke(
            bounds.expand(2.0),
            0.0,
            Stroke::new(2.0, look.hover_link),
            StrokeKind::Outside,
        ));
        return;
    }
    let label = matches!(owner, Owner::Label(_) | Owner::SheetPin { .. });
    let size = if label || hover {
        (bounds.size() + vec2(6.0, 6.0)).max(vec2(10.0, 8.0))
    } else {
        (bounds.size() + vec2(8.0, 8.0)).max(vec2(20.0, 20.0))
    };
    let rect = Rect::from_center_size(bounds.center(), size);
    let (ink, alpha, width) = if hover {
        (look.hover, 0x24, 1.5)
    } else if label {
        (look.label, 0x55, 2.0)
    } else {
        (
            look.selected,
            if matches!(owner, Owner::Component(_)) {
                0
            } else {
                0x33
            },
            2.0,
        )
    };
    if !hover {
        shapes.push(Shape::rect_stroke(
            rect,
            3.0,
            Stroke::new(2.0, Color32::from_rgb(16, 24, 32)),
            StrokeKind::Outside,
        ));
    }
    if alpha > 0 {
        shapes.push(Shape::rect_filled(rect, 3.0, c32(veil(ink, alpha))));
    }
    shapes.push(Shape::rect_stroke(
        rect,
        3.0,
        Stroke::new(width, ink),
        StrokeKind::Inside,
    ));
}

fn add_detail(mesh: &mut Mesh2, prim: &Prim, scale: f32, hover: bool, look: &DrawingLook) {
    let pen = (if hover { 1.5 } else { 2.5 }) / scale;
    let color = if hover { look.hover } else { look.detail };
    let (ink, fill) = (ink(color), veil(color, 0x47));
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
        } => mesh.polyline(points, width + 4.0 / scale, *closed, ink),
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

/// Adds the triangles of `part` over those of `mesh`.
fn append(mesh: &mut Mesh2, part: &Mesh2) {
    let first = mesh.positions.len() as u32;
    mesh.positions.extend_from_slice(&part.positions);
    mesh.colors.extend_from_slice(&part.colors);
    mesh.indices.extend(part.indices.iter().map(|i| first + i));
}

/// The selected stroke text of a dimmed batch in its own colours.
fn repaint_text(
    layer: &ecad_draw::DrawLayer,
    texts: &[super::TextLines],
    lit: &[bool],
    dim: bool,
) -> Mesh2 {
    let mut mesh = Mesh2::default();
    for t in texts.iter().filter(|t| dim && lit[t.item]) {
        let color = layer.items[t.item].color.unwrap_or(layer.color);
        for s in &t.strokes {
            mesh.polyline(s, t.pen, false, color);
        }
    }
    mesh
}

/// Altium's marks on one selected wire: a dashed line along it and a grip on each vertex.
fn wire_marks(shapes: &mut Vec<Shape>, line: &[Pos2], clip: Rect) {
    dashed(shapes, line, 1.0, clip);
    for &p in line.iter().filter(|p| clip.contains(**p)) {
        grip(shapes, p, ALTIUM_GRIP);
    }
}

impl DrawingView {
    fn mark_bounds(&mut self, owner: Owner) -> Option<Bounds> {
        if self.drawing.targets.opposite.contains(&owner) {
            return None;
        }
        let body = self.owner_bounds().get(&owner).copied()?;
        Some(
            self.drawing
                .targets
                .outlines
                .get(&owner)
                .copied()
                .unwrap_or(body),
        )
    }

    fn detail_shape(&self, rect: Rect, h: &Highlight, hovered: Option<Owner>) -> Option<Shape> {
        self.mesh_shape(rect, &self.detail_mesh(h, hovered).into(), 1.0)
    }

    /// The selected (or `hovered`) parts traced in the detail colour, in world space.
    fn detail_mesh(&self, h: &Highlight, hovered: Option<Owner>) -> Mesh2 {
        let mut mesh = Mesh2::default();
        let selected = |item: &ecad_draw::Item| {
            !item.clear
                && if let Some(owner) = hovered {
                    item.owner == Some(owner)
                } else {
                    item.owner.is_some_and(|o| {
                        !box_owner(o)
                            && h.selected.contains(&o)
                            && !self.drawing.targets.opposite.contains(&o)
                    })
                }
        };
        let order: Vec<usize> = self
            .layer_order()
            .into_iter()
            .rev()
            .filter(|&index| self.is_visible(&self.drawing.layers[index].key))
            .collect();
        // Pads and vias occur on many layers. Keep all polygons on the foremost visible copy
        // without multiplying its opacity, and the hole only when nothing else is shown.
        let mut copies: HashMap<Owner, usize> = HashMap::new();
        for drill in [false, true] {
            for &index in &order {
                let layer = &self.drawing.layers[index];
                if (layer.kind == LayerKind::Drill) != drill {
                    continue;
                }
                for item in layer.items.iter().filter(|it| selected(it)) {
                    if let Some(owner @ (Owner::Pad(_) | Owner::Via(_))) = item.owner {
                        copies.entry(owner).or_insert(index);
                    }
                }
            }
        }
        for index in order {
            for item in &self.drawing.layers[index].items {
                if !selected(item)
                    || item
                        .owner
                        .and_then(|o| copies.get(&o))
                        .is_some_and(|&copy| copy != index)
                {
                    continue;
                }
                let scale = self.camera.scale;
                add_detail(&mut mesh, &item.prim, scale, hovered.is_some(), &self.look);
            }
        }
        mesh
    }

    fn selection_shapes(
        &mut self,
        painter: Option<&egui::Painter>,
        rect: Rect,
        h: &Highlight,
    ) -> Vec<Shape> {
        let sheet = self.is_sheet();
        let mut shapes: Vec<Shape> = self
            .selection_mesh_shape(rect, h, sheet)
            .into_iter()
            .collect();
        match (self.selection_look, sheet) {
            (SelectionLook::Markers, _) => self.marker_boxes(rect, h, &mut shapes),
            (SelectionLook::KiCad, _) => {}
            (SelectionLook::Outline, _) => self.outlines(rect, h, &mut shapes),
            (SelectionLook::Altium, true) => {
                shapes.extend(self.altium_sheet_shapes(painter, rect, h));
            }
            (SelectionLook::Altium, false) => self.altium_veils(rect, h, &mut shapes),
        }
        shapes
    }

    /// The selection artwork that follows the document (glow, lift, detail), tessellated in
    /// world space once per selection, look, visibility and screen-sized width, and only
    /// projected for a new camera position.
    fn selection_mesh_shape(&mut self, rect: Rect, h: &Highlight, sheet: bool) -> Option<Shape> {
        let scale = self.camera.scale.max(f32::EPSILON);
        // The widths held in screen pixels, as world lengths: they change with the zoom.
        let width = match (self.selection_look, sheet) {
            (SelectionLook::Markers, _) => scale,
            (SelectionLook::KiCad, true) => glow_width(scale),
            _ => 0.0,
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (self.selection_look, self.look, sheet).hash(&mut hasher);
        h.selected.hash(&mut hasher);
        self.visible.hash(&mut hasher);
        self.active_layer.hash(&mut hasher);
        width.to_bits().hash(&mut hasher);
        let key = hasher.finish();
        if self.selection_tess.as_ref().is_none_or(|(k, _)| *k != key) {
            let mesh = match (self.selection_look, sheet) {
                (SelectionLook::Markers, _) => {
                    if h.selected.iter().any(|&o| !box_owner(o)) {
                        self.detail_mesh(h, None)
                    } else {
                        Mesh2::default()
                    }
                }
                (SelectionLook::KiCad, true) => self.glow_mesh(h, width),
                (SelectionLook::KiCad, false) => self.lift_mesh(h, true),
                (SelectionLook::Altium, true) | (SelectionLook::Outline, _) => Mesh2::default(),
                (SelectionLook::Altium, false) => self.lift_mesh(h, false),
            };
            self.selection_tessellations += 1;
            self.selection_tess = Some((key, mesh.into()));
        }
        self.selection_tess
            .as_ref()
            .and_then(|(_, t)| self.mesh_shape(rect, t, 1.0))
    }

    /// Whether an item of `owner` is drawn as selected. With `parts`, the pins and fields of
    /// a selected symbol, the pins of a selected sheet link and the pads of a selected
    /// component count too.
    pub(super) fn covers(&self, h: &Highlight, owner: Owner, parts: bool) -> bool {
        if self.drawing.targets.opposite.contains(&owner) {
            return false;
        }
        h.selected.contains(&owner)
            || parts
                && match owner {
                    Owner::Pin { symbol, .. } | Owner::Field { symbol, .. } => {
                        h.selected.contains(&Owner::Symbol(symbol))
                    }
                    Owner::SheetPin { sheet, .. } => {
                        h.selected.contains(&Owner::SheetSymbol(sheet))
                    }
                    _ => self
                        .drawing
                        .targets
                        .members
                        .get(&owner)
                        .is_some_and(|c| h.selected.contains(c)),
                }
    }

    /// Selected items on visible layers, `(layer, item)`, back to front. A through pad
    /// keeps only its foremost visible copy, with the drill over it.
    fn selected_items(&self, h: &Highlight, parts: bool) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut pads = HashMap::new();
        for index in self.layer_order().into_iter().rev() {
            let layer = &self.drawing.layers[index];
            if !self.is_visible(&layer.key) {
                continue;
            }
            for (i, item) in layer.items.iter().enumerate().rev() {
                if item.clear || !item.owner.is_some_and(|o| self.covers(h, o, parts)) {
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

    /// Makes [`SheetRepaint`] for the selection, or drops it when the look and `dim` change
    /// nothing in the artwork. The visible layers are prepared.
    pub(super) fn prepare_repaint(&mut self, h: &Highlight, dim: bool) {
        let kicad = self.selection_look == SelectionLook::KiCad;
        if h.selected.is_empty() || !self.is_sheet() || !(kicad || dim) {
            self.repaint = None;
            return;
        }
        let glow = kicad.then(|| glow_width(self.camera.scale.max(f32::EPSILON)));
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (dim, glow.map(f32::to_bits)).hash(&mut hasher);
        h.selected.hash(&mut hasher);
        self.visible.hash(&mut hasher);
        let key = hasher.finish();
        if self.repaint.as_ref().is_some_and(|r| r.key == key) {
            return;
        }
        let mut out = SheetRepaint {
            key,
            paper: HashMap::new(),
            batches: HashMap::new(),
        };
        for (li, layer) in self.drawing.layers.iter().enumerate() {
            let Some(prepared) = self.meshes.get(li).and_then(Option::as_ref) else {
                continue;
            };
            if layer.kind != LayerKind::Schematic || !self.is_visible(&layer.key) {
                continue;
            }
            let lit: Vec<bool> = layer
                .items
                .iter()
                .map(|it| !it.clear && it.owner.is_some_and(|o| self.covers(h, o, true)))
                .collect();
            if !lit.contains(&true) {
                continue;
            }
            if kicad {
                out.paper.insert(li, self.lit_paper(layer, &lit).into());
            }
            for (bi, batch) in prepared.batches.iter().enumerate() {
                let made = BatchRepaint {
                    art: self
                        .repaint_art(li, batch.items.clone(), &lit, glow, dim)
                        .into(),
                    text: repaint_text(layer, &batch.texts, &lit, dim).into(),
                };
                out.batches.insert((li, bi), made);
            }
        }
        self.repaint = Some(out);
    }

    /// The closed outlines of selected symbols and sheet links that have no pale fill of
    /// their own, filled with lightened paper.
    fn lit_paper(&self, layer: &ecad_draw::DrawLayer, lit: &[bool]) -> Mesh2 {
        let items = || {
            (layer.items.iter().zip(lit))
                .filter(|(_, lit)| **lit)
                .map(|(it, _)| it)
        };
        let filled: std::collections::HashSet<Owner> = items()
            .filter(|it| background(&it.prim, it.color.unwrap_or(layer.color)))
            .filter_map(|it| it.owner)
            .collect();
        let paper = lit_background(self.drawing.background);
        let mut mesh = Mesh2::default();
        for it in items() {
            if let (
                Some(owner @ (Owner::Symbol(_) | Owner::SheetSymbol(_))),
                Prim::Stroke { points, closed, .. },
            ) = (it.owner, &it.prim)
                && !filled.contains(&owner)
                && (*closed || points.first() == points.last())
                && points.len() >= 3
            {
                mesh.fill(std::slice::from_ref(points), paper);
            }
        }
        mesh
    }

    /// The fills and strokes of one batch that a selection changes, and those after them
    /// that lie on a repainted area, in drawing order.
    fn repaint_art(
        &self,
        li: usize,
        range: std::ops::Range<usize>,
        lit: &[bool],
        glow: Option<f32>,
        dim: bool,
    ) -> Mesh2 {
        let layer = &self.drawing.layers[li];
        let mut mesh = Mesh2::default();
        let mut areas = BoxList::new();
        for i in range {
            let it = &layer.items[i];
            if it.clear || is_stroke_text(it) {
                continue;
            }
            let color = it.color.unwrap_or(layer.color);
            let bounds = self.item_bounds.0[li][i];
            let area = is_area(&it.prim);
            if lit[i] && (dim || area && glow.is_some()) {
                let mut ink = color;
                if let Some(g) = glow.filter(|_| area) {
                    add_glow(&mut mesh, &it.prim, bounds, g);
                    if background(&it.prim, color) {
                        ink = lit_background(color);
                    }
                }
                mesh.add(&it.prim, ink);
                if area {
                    areas.push(bounds.expand(glow.unwrap_or(0.0)));
                }
            } else if areas.meets(&bounds) {
                let ink = if dim {
                    color.with_alpha((f32::from(color.0[3]) * SHEET_DIM).round() as u8)
                } else {
                    color
                };
                mesh.add(&it.prim, ink);
            }
        }
        mesh
    }

    /// KiCad sheets: a glow `g` millimetres wide behind every selected stroke and text, and
    /// the artwork painted again over it. Selected fills glow in their own place in the
    /// drawing ([`SheetRepaint`]): painted here they would hide what lies on them.
    fn glow_mesh(&self, h: &Highlight, g: f32) -> Mesh2 {
        let items = self.selected_items(h, true);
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
            add_glow(&mut mesh, &it.prim, it.bounds(), g);
        }
        for (it, color) in items.iter().filter(|i| !in_place(i)).map(item) {
            mesh.add(&it.prim, color);
        }
        mesh
    }

    /// Boards: the selected artwork painted again in its own colours moved toward white.
    /// Drill holes keep their colour so pads stay open, and clear items still cut through
    /// the selected artwork that lies under them (knockout text, antipads).
    fn lift_mesh(&self, h: &Highlight, parts: bool) -> Mesh2 {
        let mut mesh = Mesh2::default();
        let items = self.selected_items(h, parts);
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
            let mut part = net::net_layer(layer, &on, &clears);
            part.color = lifted(part.color);
            for it in &mut part.items {
                it.color = it.color.map(lifted);
            }
            append(&mut mesh, &Mesh2::board_layer(&part));
        }
        mesh
    }

    /// Altium boards: a white veil over each selected footprint (other selected objects are
    /// whitened like KiCad's, by [`Self::lift_mesh`]).
    fn altium_veils(&mut self, rect: Rect, h: &Highlight, shapes: &mut Vec<Shape>) {
        for &owner in &h.selected {
            if matches!(owner, Owner::Component(_))
                && let Some(b) = self.mark_bounds(owner)
            {
                shapes.push(Shape::rect_filled(
                    self.screen_rect(rect, &b),
                    0.0,
                    ALTIUM_VEIL,
                ));
            }
        }
    }

    /// Altium sheets: a green dashed box around each selected symbol, its fields and other
    /// selected text and objects, grips on a symbol's corners, and a dashed line along a
    /// selected wire with grips on its vertices. One pass over the items serves every
    /// selected owner, and only what crosses the view is dashed.
    fn altium_sheet_shapes(
        &mut self,
        painter: Option<&egui::Painter>,
        rect: Rect,
        h: &Highlight,
    ) -> Vec<Shape> {
        // Dashes and grips just past the view's edge are cut by the painter's clip.
        let clip = rect.expand(8.0);
        let mut shapes = Vec::new();
        let wires: std::collections::HashSet<Owner> = h
            .selected
            .iter()
            .copied()
            .filter(|o| matches!(o, Owner::Wire(_)))
            .collect();
        let symbols: std::collections::HashSet<usize> = h
            .selected
            .iter()
            .filter_map(|o| match o {
                Owner::Symbol(s) => Some(*s),
                _ => None,
            })
            .collect();
        let mut boxes: Vec<(Owner, bool)> = h
            .selected
            .iter()
            .filter(|o| !matches!(o, Owner::Wire(_)))
            .map(|&o| (o, matches!(o, Owner::Symbol(_))))
            .collect();
        if !symbols.is_empty() {
            let mut fields: Vec<Owner> = self
                .owner_bounds()
                .keys()
                .filter(|o| matches!(o, Owner::Field { symbol, .. } if symbols.contains(symbol)))
                .copied()
                .collect();
            fields.sort_unstable();
            boxes.extend(fields.into_iter().map(|f| (f, false)));
        }
        // A symbol's box is its body and pins; anything else is boxed around what is
        // actually painted, so outline text is measured as egui lays it out.
        let measured: std::collections::HashSet<Owner> = boxes
            .iter()
            .filter(|(_, grips)| !grips)
            .map(|(o, _)| *o)
            .collect();
        let mut drawn: HashMap<Owner, Rect> = HashMap::new();
        let marks = |shapes: &mut Vec<Shape>, run: Option<WireRun>| {
            if let Some(run) = run {
                let line: Vec<Pos2> = (run.points.iter())
                    .map(|p| self.camera.to_screen(rect, *p))
                    .collect();
                wire_marks(shapes, &line, clip);
            }
        };
        for layer in &self.drawing.layers {
            if !self.is_visible(&layer.key) {
                continue;
            }
            // The marks of one dashed wire follow each other.
            let mut run: Option<WireRun> = None;
            for it in &layer.items {
                let Some(owner) = it.owner else { continue };
                if wires.contains(&owner) {
                    if let Prim::Stroke {
                        points,
                        closed,
                        width,
                    } = &it.prim
                    {
                        if !closed
                            && let Some(r) = &mut run
                            && r.owner == owner
                            && r.join(points)
                        {
                            continue;
                        }
                        let mut points = WireRun::distinct(points);
                        if *closed && let Some(&first) = points.first() {
                            points.push(first);
                        }
                        let next = WireRun {
                            owner,
                            width: *width,
                            points,
                        };
                        marks(&mut shapes, run.replace(next));
                    }
                } else if let Some(painter) = painter
                    && measured.contains(&owner)
                    && let Some(r) = self.drawn_item_rect(painter, rect, layer, it)
                {
                    drawn
                        .entry(owner)
                        .and_modify(|o| *o = o.union(r))
                        .or_insert(r);
                }
            }
            marks(&mut shapes, run);
        }
        for (owner, grips) in boxes {
            let Some(b) = self.mark_bounds(owner) else {
                continue;
            };
            let r = drawn
                .get(&owner)
                .copied()
                .unwrap_or_else(|| self.screen_rect(rect, &b))
                .expand(2.0);
            if !r.intersects(clip) {
                continue;
            }
            let corners = [
                r.left_top(),
                r.right_top(),
                r.right_bottom(),
                r.left_bottom(),
            ];
            let mut ring = corners.to_vec();
            ring.push(r.left_top());
            dashed(&mut shapes, &ring, 1.0, clip);
            if grips {
                for c in corners.into_iter().filter(|c| clip.contains(*c)) {
                    grip(&mut shapes, c, ALTIUM_GREEN);
                }
            }
        }
        shapes
    }

    /// The screen box of one item as painted, with outline text measured from its laid-out
    /// glyphs rather than the model's estimate. `None` for an item without extent.
    fn drawn_item_rect(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        layer: &ecad_draw::DrawLayer,
        it: &ecad_draw::Item,
    ) -> Option<Rect> {
        let b = it.bounds();
        if b.is_empty() {
            return None;
        }
        let outline_text = matches!(it.prim, Prim::Text { .. }) && it.prim.stroke_text().is_none();
        Some(
            outline_text
                .then(|| self.text_shape(painter, rect, it, b, layer, b, 0.0, 1.0.into()))
                .flatten()
                .map(|s| s.visual_bounding_rect())
                .filter(Rect::is_positive)
                .unwrap_or_else(|| self.screen_rect(rect, &b)),
        )
    }

    /// Markers look: a box around each selected component, symbol, field and label (the
    /// other selected parts are traced by [`Self::detail_mesh`]).
    fn marker_boxes(&mut self, rect: Rect, h: &Highlight, shapes: &mut Vec<Shape>) {
        for &owner in &h.selected {
            if box_owner(owner)
                && let Some(b) = self.mark_bounds(owner)
            {
                marked_box(shapes, self.screen_rect(rect, &b), owner, false, &self.look);
            }
        }
    }

    /// Outline look: a line around each selected object and nothing on it.
    fn outlines(&mut self, rect: Rect, h: &Highlight, shapes: &mut Vec<Shape>) {
        for &owner in &h.selected {
            if let Some(b) = self.mark_bounds(owner) {
                shapes.push(Shape::rect_stroke(
                    self.screen_rect(rect, &b).expand(1.0),
                    1.0,
                    Stroke::new(2.0, self.look.selected),
                    StrokeKind::Outside,
                ));
            }
        }
    }

    pub(super) fn paint_feedback(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        key: u64,
        h: &Highlight,
        hovered: Option<Owner>,
    ) {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        (key, self.look).hash(&mut hasher);
        let key = hasher.finish();
        if h.selected.is_empty() {
            self.highlight_cache = None;
        } else {
            self.selection_look.hash(&mut hasher);
            h.selected.hash(&mut hasher);
            let hash = hasher.finish();
            if self
                .highlight_cache
                .as_ref()
                .is_none_or(|(k, _)| *k != hash)
            {
                self.highlight_cache = Some((hash, self.selection_shapes(Some(painter), rect, h)));
            }
            if let Some((_, shapes)) = &self.highlight_cache {
                painter.extend(shapes.iter().cloned());
            }
        }
        if let Some(owner) = hovered.filter(|o| !h.selected.contains(o)) {
            if matches!(owner, Owner::Pin { .. } | Owner::Pad(_)) {
                if self
                    .hover_cache
                    .as_ref()
                    .is_none_or(|(k, o, _)| *k != key || *o != owner)
                {
                    self.hover_cache = Some((key, owner, self.detail_shape(rect, h, Some(owner))));
                }
                if let Some((_, _, Some(shape))) = &self.hover_cache {
                    painter.add(shape.clone());
                }
            } else if box_owner(owner)
                && let Some(b) = self.mark_bounds(owner)
            {
                let mut shapes = Vec::new();
                marked_box(
                    &mut shapes,
                    self.screen_rect(rect, &b),
                    owner,
                    true,
                    &self.look,
                );
                painter.extend(shapes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Vec2, pos2};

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
        let bounds = ecad_draw::Item::new(picture.clone()).bounds();
        add_glow(&mut mesh, &picture, bounds, 0.1);
        let corners = ecad_draw::image_corners(min, max, 45.0);
        assert!(!mesh.positions.is_empty(), "missing frame");
        assert!(
            mesh.positions
                .iter()
                .all(|&p| ecad_draw::dist_to_polyline(&corners, true, p) <= 0.101)
        );
    }

    #[test]
    fn selecting_and_clearing_reuses_document_artwork() {
        use ecad_draw::sheet::{SheetTheme, sheet_drawing};
        use ecad_model::schematic::{Sheet, SheetSymbol};
        let sheet = Sheet {
            sheet_symbols: vec![SheetSymbol::default()],
            ..Sheet::default()
        };
        let mut view = DrawingView::new(std::sync::Arc::new(sheet_drawing(
            &sheet,
            &SheetTheme::kicad(),
        )));
        egui::__run_test_ui(|ui| {
            let rect = ui.max_rect();
            let mut h = Highlight::default();
            let key = view.view_key(ui, rect, &h);
            h.selected.insert(Owner::SheetSymbol(0));
            assert_eq!(key, view.view_key(ui, rect, &h));
            view.paint_feedback(ui.painter(), rect, key, &h, None);
            assert!(
                view.highlight_cache
                    .as_ref()
                    .is_some_and(|(_, s)| !s.is_empty())
            );
            h.selected.clear();
            view.paint_feedback(ui.painter(), rect, key, &h, None);
            assert!(view.highlight_cache.is_none());
            h.dim_others = true;
            assert_eq!(key, view.view_key(ui, rect, &h));
            h.selected.insert(Owner::SheetSymbol(0));
            assert_ne!(key, view.view_key(ui, rect, &h));
            // Net ids are board nets: they change nothing on a sheet.
            h.selected.clear();
            h.nets.insert(5);
            assert_eq!(key, view.view_key(ui, rect, &h));
        });
    }

    #[test]
    fn component_highlights_keep_board_artwork_visible() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), Vec2::splat(5.0));
        let look = DrawingLook::default();
        for (owner, count) in [(Owner::Component(0), 2), (Owner::Symbol(0), 3)] {
            let mut shapes = Vec::new();
            marked_box(&mut shapes, rect, owner, false, &look);
            assert_eq!(shapes.len(), count);
            let Some(Shape::Rect(border)) = shapes.last() else {
                panic!("missing highlight")
            };
            assert_eq!(border.rect.size(), Vec2::splat(20.0));
            assert_eq!(border.stroke.color, look.selected);
            assert_eq!(border.fill, Color32::TRANSPARENT);
        }
    }

    #[test]
    fn field_marker_retains_its_own_colour_and_screen_padding() {
        let rect = Rect::from_min_size(pos2(10.0, 20.0), Vec2::splat(5.0));
        let look = DrawingLook::default();
        for (hover, ink) in [(true, look.hover), (false, look.field)] {
            let mut shapes = Vec::new();
            marked_box(
                &mut shapes,
                rect,
                Owner::Field {
                    symbol: 0,
                    field: 2,
                },
                hover,
                &look,
            );
            let [Shape::Rect(marker)] = shapes.as_slice() else {
                panic!("one field marker expected")
            };
            assert_eq!(marker.rect, rect.expand(2.5));
            assert_eq!(marker.fill, c32(veil(ink, 0x47)));
            assert_eq!(marker.stroke.color, ink);
        }
    }

    #[test]
    fn selected_artwork_is_not_tessellated_on_pan() {
        use crate::canvas::fixture::{Harness, arc, board_view_drawing};
        use ecad_model::layer::Side;
        let mut harness = Harness::new();
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let mut h = Highlight::default();
        h.selected
            .extend([Owner::Track(0), Owner::Pad(0), Owner::Component(1)]);
        for look in [
            SelectionLook::KiCad,
            SelectionLook::Altium,
            SelectionLook::Markers,
        ] {
            view.selection_look = look;
            harness.frame_only(|ui| {
                view.show(ui, &h, &[]);
            });
            let before = view.selection_tessellations;
            let mut meshes = Vec::new();
            for step in 0..10 {
                view.camera.center[0] += 0.7;
                view.camera.center[1] -= 0.3 * step as f32;
                harness.frame_only(|ui| {
                    view.show(ui, &h, &[]);
                });
                let shapes = &view.highlight_cache.as_ref().expect("feedback").1;
                meshes.extend(shapes.iter().filter_map(|s| match s {
                    Shape::Mesh(m) => Some(m.vertices[0].pos),
                    _ => None,
                }));
            }
            assert_eq!(view.selection_tessellations, before, "{look:?}");
            // Still drawn, and following the camera.
            assert_eq!(meshes.len(), 10, "{look:?}");
            assert!(meshes.windows(2).all(|w| w[0] != w[1]), "{look:?}");
        }
    }

    #[test]
    fn altium_boxes_are_clipped_to_the_view() {
        use crate::canvas::fixture::{Harness, altium_sheet, arc};
        let mut harness = Harness::new();
        let mut view = DrawingView::new(arc(altium_sheet()));
        view.selection_look = SelectionLook::Altium;
        let mut h = Highlight::default();
        harness.frame_only(|ui| {
            view.show(ui, &h, &[]);
        });
        // Select every symbol and wire.
        let owners: Vec<Owner> = view
            .owner_bounds()
            .keys()
            .copied()
            .filter(|o| matches!(o, Owner::Symbol(_) | Owner::Wire(_)))
            .collect();
        assert!(owners.len() >= 60, "{}", owners.len());
        h.selected.extend(owners);
        let mut count = |view: &mut DrawingView| {
            harness.frame_only(|ui| {
                view.show(ui, &h, &[]);
            });
            view.highlight_cache.as_ref().map_or(0, |(_, s)| s.len())
        };
        let fitted = count(&mut view);
        assert!(fitted > 100, "{fitted}");
        // Zoomed far in on one symbol, only what crosses the view is dashed: fewer shapes,
        // not the many screens of dashes of every box.
        let scale = view.camera.scale;
        view.camera.center = [30.0, 30.0];
        view.camera.scale = scale * 40.0;
        let zoomed = count(&mut view);
        assert!(
            zoomed > 0 && zoomed < fitted,
            "{zoomed} against {fitted} fitted"
        );
        // Clipped dashes keep the phase they have along the whole line.
        let line = [pos2(-50.0, 5.0), pos2(150.0, 5.0), pos2(150.0, 300.0)];
        let segments = |clip: Rect| {
            let mut shapes = Vec::new();
            dashed(&mut shapes, &line, 1.0, clip);
            shapes
                .into_iter()
                .map(|s| match s {
                    Shape::LineSegment { points, .. } => points,
                    _ => panic!("dash"),
                })
                .collect::<Vec<_>>()
        };
        let whole = segments(Rect::from_min_max(pos2(-1e4, -1e4), pos2(1e4, 1e4)));
        let clipped = segments(Rect::from_min_max(pos2(10.0, 0.0), pos2(160.0, 40.0)));
        assert!(!clipped.is_empty() && clipped.len() < whole.len());
        for [a, b] in &clipped {
            assert!(
                whole.iter().any(|[c, d]| {
                    let inside = |p: &Pos2| {
                        (p.x - c.x) * (p.x - d.x) <= 1e-3 && (p.y - c.y) * (p.y - d.y) <= 1e-3
                    };
                    inside(a) && inside(b)
                }),
                "{a:?}-{b:?} is not on a dash of the whole line"
            );
        }
    }

    #[test]
    fn component_and_pad_selection_never_infer_a_net() {
        use crate::canvas::fixture::{arc, board_view_drawing};
        use ecad_model::layer::Side;
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(500.0));
        let mut h = Highlight::default();
        h.selected.insert(Owner::Component(1));
        let shapes = view.selection_shapes(None, rect, &h);
        assert!(shapes.iter().any(|s| matches!(s, Shape::Rect(_))));
        assert!(shapes.iter().all(|s| !matches!(s, Shape::Mesh(_))));
        h.selected.clear();
        h.selected.insert(Owner::Pad(2));
        let Some(Shape::Mesh(pad)) = view.detail_shape(rect, &h, None) else {
            panic!("expected selected pad")
        };
        assert_ne!(pad.vertices.len(), 0);
        // A net is shown by dimming the rest of the board, without an overlay.
        h.selected.clear();
        h.nets.insert(0);
        assert!(view.detail_shape(rect, &h, None).is_none());
        assert_eq!(view.selection_shapes(None, rect, &h), Vec::<Shape>::new());
        h.nets.clear();
        assert!(view.detail_shape(rect, &h, None).is_none());
    }

    #[test]
    fn through_pad_feedback_uses_one_visible_copy_when_copper_layers_overlap() {
        use ecad_draw::board::{BoardOptions, board_drawing};
        use ecad_model::{
            Board,
            board::{Pad, PadShape},
            geometry::{Size, mm},
            layer::LayerSpan,
        };
        let board = Board {
            copper_layer_count: 2,
            pads: vec![Pad {
                shape: PadShape::Rect,
                size: Size::new(mm(1.0), mm(1.0)),
                copper: Some(LayerSpan::THROUGH),
                ..Pad::default()
            }],
            ..Board::default()
        };
        let mut view = DrawingView::new(std::sync::Arc::new(board_drawing(
            &board,
            &BoardOptions::default(),
        )));
        let mut h = Highlight::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(100.0));
        h.selected.insert(Owner::Pad(0));
        view.visible.insert("top_copper".into(), true);
        view.visible.insert("bottom_copper".into(), true);
        let both = view.detail_shape(rect, &h, None).unwrap();
        view.visible.insert("bottom_copper".into(), false);
        assert_eq!(Some(both), view.detail_shape(rect, &h, None));
        let Some(Shape::Mesh(hover)) = view.detail_shape(rect, &h, Some(Owner::Pad(0))) else {
            panic!("hover mesh expected")
        };
        assert!(hover.vertices.iter().any(|v| v.color == view.look.hover));
    }
    #[test]
    fn selected_pad_keeps_translucent_fill_and_contrasting_edge() {
        let mut mesh = Mesh2::default();
        add_detail(
            &mut mesh,
            &Prim::Fill {
                rings: vec![vec![[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]]],
            },
            4.0,
            false,
            &DrawingLook::default(),
        );
        let detail = ink(DrawingLook::default().detail);
        assert!(mesh.colors.contains(&detail));
        assert!(mesh.colors.contains(&detail.with_alpha(0x47)));
        assert!(mesh.colors.iter().all(|c| c.0[0..3] == detail.0[0..3]));
    }

    fn sheet_view(
        sheet: &ecad_model::schematic::Sheet,
        theme: &ecad_draw::sheet::SheetTheme,
    ) -> DrawingView {
        DrawingView::new(std::sync::Arc::new(ecad_draw::sheet::sheet_drawing(
            sheet, theme,
        )))
    }

    fn one_symbol_sheet() -> ecad_model::schematic::Sheet {
        use ecad_model::geometry::Shape as Geometry;
        use ecad_model::geometry::{Point, mm};
        use ecad_model::schematic::{SchGraphic, SchSymbol, Sheet};
        let body = SchGraphic {
            shape: Geometry::Rect {
                min: Point::new(mm(0.0), mm(0.0)),
                max: Point::new(mm(10.0), mm(5.0)),
                corner_radius: 0,
            },
            stroke: ecad_model::geometry::Stroke::default(),
            fill: ecad_model::geometry::Fill::None,
        };
        Sheet {
            symbols: vec![SchSymbol {
                designator: "U1".into(),
                graphics: vec![body],
                ..SchSymbol::default()
            }],
            ..Sheet::default()
        }
    }

    fn colours(shape: &Shape) -> Vec<Color32> {
        match shape {
            Shape::Mesh(m) => m.vertices.iter().map(|v| v.color).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn kicad_sheet_glow_follows_the_ink_and_keeps_its_colour_on_top() {
        let sheet = one_symbol_sheet();
        let mut view = sheet_view(&sheet, &ecad_draw::sheet::SheetTheme::kicad());
        view.selection_look = SelectionLook::KiCad;
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(400.0));
        let mut h = Highlight::default();
        h.selected.insert(Owner::Symbol(0));
        let glow = |view: &mut DrawingView, scale: f32| {
            view.camera.scale = scale;
            let shapes = view.selection_shapes(None, rect, &h);
            let [shape] = shapes.as_slice() else {
                panic!("one glow mesh expected")
            };
            let c = colours(shape);
            assert!(c.contains(&c32(GLOW)), "glow");
            assert!(c.contains(&c32(Rgba::hex(0x84_0000))), "outline redrawn");
            // The body is lit in the artwork, under everything drawn on it.
            let bounds = shape.visual_bounding_rect();
            view.prepare();
            view.prepare_repaint(&h, false);
            let repaint = view.repaint.as_ref().expect("lit body");
            let paper = repaint.paper(0).expect("lit paper");
            let lit = c32(lit_background(view.drawing.background));
            assert!(paper.colors.contains(&lit), "body lit");
            bounds
        };
        // The glow keeps at least two pixels around the outline when zoomed out, and at
        // most five when zoomed in.
        let far = glow(&mut view, 2.0);
        let b = view.owner_bounds()[&Owner::Symbol(0)];
        let body = view.screen_rect(rect, &b);
        assert!(far.width() - body.width() >= 2.0 * GLOW_PX.0);
        let near = glow(&mut view, 200.0);
        let b = view.owner_bounds()[&Owner::Symbol(0)];
        let body = view.screen_rect(rect, &b);
        assert!(near.width() - body.width() <= 2.0 * GLOW_PX.1 + 1.0);
    }

    #[test]
    fn kicad_board_selection_whitens_its_own_colours_and_leaves_holes() {
        use crate::canvas::fixture::{arc, board_view_drawing};
        use ecad_model::layer::Side;
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        view.selection_look = SelectionLook::KiCad;
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(500.0));
        let mut h = Highlight::default();
        h.selected.insert(Owner::Pad(2));
        let shapes = view.selection_shapes(None, rect, &h);
        let [shape] = shapes.as_slice() else {
            panic!("one whitened mesh expected")
        };
        let lifted: Vec<Color32> = view
            .drawing
            .layers
            .iter()
            .filter(|l| l.items.iter().any(|it| it.owner == Some(Owner::Pad(2))))
            .map(|l| {
                if l.kind == LayerKind::Drill {
                    c32(l.color)
                } else {
                    c32(lift(l.color, BOARD_LIFT))
                }
            })
            .collect();
        assert_ne!(lifted.len(), 0);
        assert!(colours(shape).iter().all(|c| lifted.contains(c)));
        assert!(shapes.iter().all(|s| !matches!(s, Shape::Rect(_))));
    }

    #[test]
    fn altium_board_veils_the_whole_footprint() {
        use crate::canvas::fixture::{arc, board_view_drawing};
        use ecad_model::layer::Side;
        let mut view = DrawingView::new(arc(board_view_drawing(Side::Top)));
        view.selection_look = SelectionLook::Altium;
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(500.0));
        let mut h = Highlight::default();
        h.selected.insert(Owner::Component(1));
        let shapes = view.selection_shapes(None, rect, &h);
        let bounds = view.mark_bounds(Owner::Component(1)).unwrap();
        let expected = view.screen_rect(rect, &bounds);
        assert!(shapes.iter().any(|s| matches!(
            s,
            Shape::Rect(r) if r.fill == ALTIUM_VEIL && r.rect == expected
        )));
    }

    #[test]
    fn altium_sheet_dashes_boxes_and_runs_along_wires() {
        use ecad_model::geometry::{Point, mm};
        use ecad_model::schematic::Wire;
        let mut sheet = one_symbol_sheet();
        sheet.wires.push(Wire {
            points: vec![
                Point::new(mm(20.0), mm(0.0)),
                Point::new(mm(30.0), mm(0.0)),
                Point::new(mm(30.0), mm(10.0)),
            ],
            ..Wire::default()
        });
        let mut view = sheet_view(&sheet, &ecad_draw::sheet::SheetTheme::altium());
        view.selection_look = SelectionLook::Altium;
        let rect = Rect::from_min_size(pos2(0.0, 0.0), Vec2::splat(400.0));
        view.camera.scale = 8.0;
        let green = |shapes: &[Shape]| {
            shapes
                .iter()
                .filter(|s| matches!(s, Shape::LineSegment { stroke, .. } if stroke.color == ALTIUM_GREEN))
                .count()
        };
        let grips = |shapes: &[Shape], fill| {
            shapes
                .iter()
                .filter(|s| matches!(s, Shape::Rect(r) if r.fill == fill))
                .count()
        };
        let mut h = Highlight::default();
        h.selected.insert(Owner::Symbol(0));
        let symbol = view.selection_shapes(None, rect, &h);
        assert!(green(&symbol) > 4, "dashed box");
        assert_eq!(grips(&symbol, ALTIUM_GREEN), 4, "corner grips");
        h.selected.clear();
        h.selected.insert(Owner::Wire(0));
        // Grips are drawn where they are seen: put the whole wire in view.
        view.camera.center = [25.0, 5.0];
        let wire = view.selection_shapes(None, rect, &h);
        assert!(green(&wire) > 2, "dashed run");
        assert_eq!(grips(&wire, ALTIUM_GRIP), 3, "one grip per vertex");
    }

    #[test]
    fn selection_look_follows_the_source_format() {
        use ecad_model::SourceFormat;
        assert_eq!(
            SelectionLook::for_format(SourceFormat::Altium),
            SelectionLook::Altium
        );
        assert_eq!(
            SelectionLook::for_format(SourceFormat::KiCad),
            SelectionLook::KiCad
        );
        assert_eq!(
            SelectionLook::for_format(SourceFormat::Gerber),
            SelectionLook::KiCad
        );
        assert_eq!(SelectionLook::default(), SelectionLook::Markers);
    }
}
