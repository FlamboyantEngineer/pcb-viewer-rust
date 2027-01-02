//! Physical surface artwork. Polygon operations happen in board millimetres
//! before triangulation so an aperture removes material even in isolation.

use ecad_model::board::{Board, Pad, PadCopper, PadShape};
use ecad_model::geometry::{Color, Dash, Point, Shape};
use ecad_model::layer::{Layer, Side};
use ecad_model::plane::zone_area;
use ecad_model::plane2d;
use ecad_model::stackup::{FinishKind, SurfaceFinish};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::{clip::FloatClip, single::SingleFloatOverlay};
use i_overlay::string::clip::ClipRule;

use crate::copper::Foil;
use crate::drills::{Bore, widest_disc};
use crate::edges::Band;
use crate::mesh::{Mesh, Xy, pen, ring_area};
use crate::sweep::{Flat, hull};
use crate::{Builder, Material, Overlay, SceneLayer, SceneOptions, mat};

pub(super) type Region = Vec<Vec<Vec<Xy>>>;

/// What a copper layer has in the plane.
pub(super) struct FoilAreas {
    /// Its copper before drilling.
    pub solid: Region,
    /// Its copper.
    pub metal: Region,
    pub holes: Region,
    /// Where the mask over it is open.
    pub windows: Region,
    /// Solder paste of pads.
    paste: Region,
}

pub(super) fn materials(board: &Board, options: &SceneOptions) -> Vec<Material> {
    let color = |layer: Layer| {
        board
            .stackup
            .iter()
            .find_map(|entry| entry.color.filter(|_| entry.layer == Some(layer)))
    };
    let mask = |side| {
        let c = options
            .mask_color
            .or_else(|| color(Layer::SolderMask(side)))
            .or(board.mask_color)
            .unwrap_or(Color::rgb(0x1f, 0x6b, 0x3a));
        Color { a: 255, ..c }
    };
    let silk = |side| {
        let c = options
            .silk_color
            .or_else(|| color(Layer::Silkscreen(side)))
            .or(board.silkscreen_color)
            .unwrap_or(Color::rgb(0xf4, 0xf4, 0xf0));
        Color { a: 255, ..c }
    };
    let raised = |c: Color| {
        let lift = |v: u8| v.saturating_add((255 - v) / 13);
        Color::rgb(lift(c.r), lift(c.g), lift(c.b))
    };
    let copper = Color::rgb(0xc5, 0x76, 0x40);
    let finish = |side: Side| {
        let own = board.finish_layers[side as usize].as_ref();
        let named = own.filter(|f| f.kind() != FinishKind::Unknown);
        let whole = || board.finish.as_deref().map(FinishKind::of);
        let kind = named.map(SurfaceFinish::kind).or_else(whole);
        let (name, tint, roughness) = match kind {
            Some(FinishKind::Tin) => ("tin", Color::rgb(0xd1, 0xd0, 0xca), 0.38),
            Some(FinishKind::Copper) => ("copper", copper, 0.35),
            // ENIG is the display default for unspecified finishes, including "None".
            Some(FinishKind::Gold | FinishKind::Unknown) | None => {
                ("gold", Color::rgb(0xe6, 0xb7, 0x54), 0.27)
            }
        };
        let color = options.finish_color.or(own.and_then(|f| f.color));
        Material::srgb(name, color.unwrap_or(tint), 0.86, roughness)
    };
    vec![
        Material::srgb("laminate", options.laminate_color, 0.0, 0.8),
        Material::srgb("mask", mask(Side::Top), 0.0, 0.43),
        Material::srgb("covered_copper", raised(mask(Side::Top)), 0.0, 0.38),
        finish(Side::Top),
        Material::srgb("silkscreen", silk(Side::Top), 0.0, 0.72),
        Material::srgb("hole", Color::rgb(0x18, 0x18, 0x18), 0.0, 1.0),
        Material::srgb("body", Color::rgb(0x2a, 0x2a, 0x2e), 0.0, 0.6),
        Material::srgb("solder_paste", Color::rgb(0xa5, 0xa3, 0xa2), 0.55, 0.38),
        Material::srgb("copper", copper, 0.84, 0.36),
        Material::srgb("mask_bottom", mask(Side::Bottom), 0.0, 0.43),
        Material::srgb(
            "covered_copper_bottom",
            raised(mask(Side::Bottom)),
            0.0,
            0.38,
        ),
        Material::srgb("silkscreen_bottom", silk(Side::Bottom), 0.0, 0.72),
        Material::srgb(
            "flex_laminate",
            Color::rgba(0xdb, 0xb9, 0x77, 210),
            0.0,
            0.65,
        ),
        Material::srgb("via_fill", Color::rgb(0xb9, 0xb4, 0xa6), 0.0, 0.7),
        finish(Side::Bottom),
    ]
}

// Every exterior has positive winding, every hole negative. Non-zero fill
// merges overlapping pads and traces without cancelling their intersections.
pub(super) fn wind(region: &mut Region) {
    for shape in region {
        for (index, ring) in shape.iter_mut().enumerate() {
            if (ring_area(ring) < 0.0) == (index == 0) {
                ring.reverse();
            }
        }
    }
}

/// The area of a polygon given as its outline followed by its holes: what the outline
/// encloses by the non-zero rule, less every hole. Holes that overlap, repeat, cross
/// themselves or leave the outline only ever remove copper of this polygon.
pub(super) fn filled_area(mut rings: Vec<Vec<Xy>>) -> Region {
    if rings.is_empty() {
        return Region::new();
    }
    let holes: Region = rings.split_off(1).into_iter().flat_map(enclosed).collect();
    let outline = enclosed(rings.swap_remove(0));
    if holes.is_empty() {
        return outline;
    }
    combine(&outline, &holes, OverlayRule::Difference)
}

/// What one ring encloses, wound positive. A ring that crosses itself has lobes that wind the
/// other way and would cancel positive copper drawn over them, so it is split into its lobes.
/// One that turns to one side only has none.
fn enclosed(mut ring: Vec<Xy>) -> Region {
    let n = ring.len();
    if n < 3 {
        return Region::new();
    }
    let (mut left, mut right) = (false, false);
    for i in 0..n {
        let [a, b, c] = [ring[i], ring[(i + 1) % n], ring[(i + 2) % n]];
        let turn = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        left |= turn > 0.0;
        right |= turn < 0.0;
    }
    if left && right {
        return vec![vec![ring]].overlay(&Region::new(), OverlayRule::Subject, FillRule::NonZero);
    }
    if ring_area(&ring) < 0.0 {
        ring.reverse();
    }
    vec![vec![ring]]
}

/// More than the width that a stroke without one is drawn with, millimetres.
const HAIRLINE: f64 = 0.1;

/// The square of half-width `r` around `c`, as a box.
pub(super) fn around([x, y]: Xy, r: f64) -> [f64; 4] {
    [x - r, y - r, x + r, y + r]
}

pub(super) fn combine(a: &Region, b: &Region, op: OverlayRule) -> Region {
    a.overlay(b, op, FillRule::NonZero)
}

pub(super) fn clipped(mut shapes: Region, area: &Region, holes: &Region) -> Region {
    if shapes.is_empty() {
        return Region::new();
    }
    wind(&mut shapes);
    let mut result = combine(&shapes, area, OverlayRule::Intersect);
    if !holes.is_empty() {
        result = combine(&result, holes, OverlayRule::Difference);
    }
    result
}

/// `[min x, min y, max x, max y]` of every ring, `None` when there are none.
pub(super) fn bounds(rings: &[Vec<Xy>]) -> Option<[f64; 4]> {
    let [[x0, y0], [x1, y1]] = plane2d::bounds(rings.iter().flatten().copied());
    (x0 <= x1).then_some([x0, y0, x1, y1])
}

pub(super) fn overlaps(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

pub(super) fn face(mesh: &mut Mesh, shapes: &Region, z: f64, up: bool) {
    for rings in shapes {
        mesh.flat(rings, z, up);
    }
}

fn walls(mesh: &mut Mesh, shapes: &Region, a: f64, b: f64) {
    for shape in shapes {
        for (i, ring) in shape.iter().enumerate() {
            mesh.wall(ring, a.min(b), a.max(b), i == 0);
        }
    }
}

/// The edges of a foil from `a` to `b`: the outline of its artwork, except where that runs
/// inside or along a drill, which left no copper there.
fn foil_edges(mesh: &mut Mesh, artwork: &Region, holes: &Region, a: f64, b: f64) {
    if holes.is_empty() {
        walls(mesh, artwork, a, b);
        return;
    }
    let paths: Vec<Vec<Xy>> = artwork
        .iter()
        .flat_map(|shape| shape.iter().enumerate())
        .map(|(i, ring)| {
            // The copper is on the left of every path.
            let mut path = ring.clone();
            if (ring_area(ring) > 0.0) != (i == 0) {
                path.reverse();
            }
            path.extend(path.first().copied());
            path
        })
        .collect();
    // In `i_overlay`, an inverted rule drops the boundary when `boundary_included` is on.
    let rule = ClipRule {
        invert: true,
        boundary_included: true,
    };
    for path in paths.clip_by(holes, FillRule::NonZero, rule) {
        for &[p, q] in path.array_windows::<2>() {
            mesh.wall_panel(p, q, a.min(b), a.max(b));
        }
    }
}

/// Where some artwork is, for asking whether something else can meet it.
#[derive(Default)]
pub(super) struct Reach {
    around: Option<Flat>,
    boxes: Vec<Flat>,
}

impl Reach {
    pub(super) fn of(region: &Region) -> Self {
        let boxes: Vec<_> = region.iter().filter_map(|shape| bounds(shape)).collect();
        Self {
            around: hull(boxes.iter().copied()),
            boxes,
        }
    }

    pub(super) fn meets(&self, b: &Flat) -> bool {
        self.around.is_some_and(|all| overlaps(&all, b))
            && self.boxes.iter().any(|own| overlaps(own, b))
    }
}

/// The boxes around the shapes of a region that only grows, but for what is taken out with this.
#[derive(Default)]
struct Boxed(Vec<Option<Flat>>);

impl Boxed {
    /// Takes out the shapes that can meet a box.
    fn take(&mut self, region: &mut Region, around: &Flat) -> Region {
        let new = region.iter().skip(self.0.len());
        self.0.extend(new.map(|shape| bounds(shape)));
        let mut found = Region::new();
        // From the last one on, so that what moves into a gap was looked at.
        for i in (0..self.0.len()).rev() {
            if self.0[i].is_some_and(|own| overlaps(&own, around)) {
                self.0.swap_remove(i);
                found.push(region.swap_remove(i));
            }
        }
        #[cfg(test)]
        TAKEN.set(TAKEN.get() + found.len());
        found
    }
}

#[cfg(test)]
thread_local! {
    /// How many clear shapes were taken from artwork on this thread.
    static ERASED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many shapes were joined with the plate of a text.
    static TAKEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_erased(shapes: usize) {
    ERASED.set(ERASED.get() + shapes);
}

impl Builder<'_> {
    /// Compose runs of positive and negative artwork before combining them
    /// with pads. Clear areas are empty even when the substrate is hidden.
    pub(super) fn artwork(&self, layer: Layer) -> Region {
        self.drawn(layer, true, false)
    }

    /// The layer's drawn items. With `zones` (a positive layer), as the 2D drawing orders
    /// them: the stored zone fills and the tracks, then the graphics in order, a clear one
    /// erasing everything before it, then texts. Without (the items a negative plane
    /// removes), as the 2D negative plane orders them: graphics, then tracks, then texts. A
    /// net overlay takes only its net's copper, unless `every_net` asks for all of it.
    ///
    /// Keep-out graphics (R4, AP16) are never drawn: they restrict the layer and are not
    /// artwork, as in the 2D drawing.
    fn drawn(&self, layer: Layer, zones: bool, every_net: bool) -> Region {
        let on_net = |net| every_net || self.on_net(net);
        let tracks = |merged: &mut Region| {
            for trace in self
                .board
                .tracks
                .iter()
                .filter(|t| t.layer == layer && (!layer.is_copper() || on_net(t.net)))
            {
                merged.extend(self.shape_polygons(&trace.shape, false, trace.width));
            }
        };
        let mut merged = Region::new();
        if zones {
            for zone in self
                .board
                .zones
                .iter()
                .filter(|z| z.layer == layer && z.keepout.is_none())
                .filter(|z| !layer.is_copper() || on_net(z.net))
            {
                merged.extend(zone.fill.iter().flat_map(|p| self.polygon_region(p)));
            }
            tracks(&mut merged);
            wind(&mut merged);
        }
        let mut run = Region::new();
        let mut clear = false;
        // Clear artwork that meets nothing of an overlay leaves it as it is. A board has thousands of
        // such shapes, and each net is an overlay for the analysis.
        let is_part = self.overlay.is_some() && !every_net && layer.is_copper();
        let mut reach = Reach::default();
        // Dark runs only add shapes (non-zero fill unites them later); clear runs subtract.
        let flush = |merged: &mut Region, run: &mut Region, clear| {
            if run.is_empty() {
                return;
            }
            wind(run);
            if clear {
                #[cfg(test)]
                count_erased(run.len());
                *merged = combine(merged, run, OverlayRule::Difference);
                run.clear();
            } else {
                merged.append(run);
            }
        };
        // A graphic with no outline (negative stroke width, CONTRACT D8) and no fill draws
        // nothing, as in the 2D drawing.
        for g in self
            .board
            .graphics
            .iter()
            .filter(|g| g.layer == layer && g.keepout.is_none())
            .filter(|g| g.filled || !g.stroke.is_none())
            // A net overlay keeps clear artwork: it still erases the net's copper.
            .filter(|g| g.clear || !layer.is_copper() || on_net(g.net))
        {
            if g.clear != clear {
                flush(&mut merged, &mut run, clear);
                clear = g.clear;
                if clear && is_part {
                    reach = Reach::of(&merged);
                }
            }
            if clear && is_part && !reach.meets(&self.graphic_box(g)) {
                continue;
            }
            run.extend(self.graphic_polygons(g));
        }
        flush(&mut merged, &mut run, clear);
        if !zones {
            tracks(&mut merged);
        }
        // Board text belongs to no net, so a net overlay draws none. Knockout text still
        // erases the net's copper, as clear artwork does.
        let mut boxed = Boxed::default();
        let erase_only = !every_net && !self.on_net(None) && layer.is_copper();
        for t in self
            .board
            .texts
            .iter()
            .filter(|t| t.text.visible && t.layer == layer)
            .filter(|t| t.knockout || !erase_only)
        {
            let mut prim = ecad_draw::board::board_text_prim(t);
            // Altium text's ink includes its knockout plate. Other knockout text needs the
            // plate below, which is measured from stroke glyphs.
            #[cfg(feature = "liberation-fonts")]
            if let Some(ink) = ecad_draw::lettering::ink(t).or_else(|| {
                (!t.knockout)
                    .then(|| ecad_draw::lettering::text_ink(&prim))
                    .flatten()
            }) {
                // This plate comes with its glyphs cut out and erases nothing below it.
                if erase_only {
                    continue;
                }
                let fills: Vec<_> = ink
                    .into_iter()
                    .map(|rings| ecad_draw::Prim::Fill { rings })
                    .collect();
                merged.extend(self.prim_polygons(&fills));
                continue;
            }
            if let ecad_draw::Prim::Text { font, .. } = &mut prim {
                *font = ecad_draw::TextFont::Stroke;
            }
            let Some(stroked) = prim.stroke_text() else {
                continue;
            };
            let to_nm = |p: [f32; 2]| Point::from_mm(f64::from(p[0]), f64::from(p[1]));
            let pen = Point::from_mm(f64::from(stroked.pen), 0.0).x;
            let mut glyphs = Region::new();
            for stroke in stroked.strokes {
                let shape = Shape::Polyline {
                    points: stroke.into_iter().map(to_nm).collect(),
                };
                glyphs.extend(self.shape_polygons(&shape, false, pen));
            }
            // Knockout text (DR3), as the 2D drawing builds it: the plate (the text's frame
            // when it has one, D4-8), with the glyphs removed from it and from everything
            // drawn on the layer before it.
            if let Some(rings) = ecad_draw::board::text_plate(t, &prim) {
                let mut plate: Region = vec![
                    rings
                        .into_iter()
                        .map(|ring| ring.into_iter().map(|p| self.xy(to_nm(p))).collect())
                        .collect(),
                ];
                wind(&mut plate);
                wind(&mut glyphs);
                let drawn = if erase_only { Region::new() } else { plate };
                let around = hull((drawn.iter().chain(&glyphs)).filter_map(|shape| bounds(shape)));
                // What it does not meet stays as it is: a board can have hundreds of such texts.
                let mut here = around.map_or_else(Region::new, |b| boxed.take(&mut merged, &b));
                wind(&mut here);
                if !erase_only {
                    here = combine(&here, &drawn, OverlayRule::Union);
                }
                if !here.is_empty() {
                    #[cfg(test)]
                    count_erased(glyphs.len());
                    merged.extend(combine(&here, &glyphs, OverlayRule::Difference));
                }
            } else if !erase_only {
                merged.extend(glyphs);
            }
        }
        merged
    }

    /// A box around what a graphic can cover, with room for the endings of its lines and for the
    /// width of a hairline.
    fn graphic_box(&self, g: &ecad_model::board::Graphic) -> [f64; 4] {
        if g.stroke.has_endings() {
            return [
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::INFINITY,
            ];
        }
        let b = g.shape.bbox();
        let ([x0, y0], [x1, y1]) = (self.xy(b.min), self.xy(b.max));
        let r = g.stroke.width.max(0) as f64 / 1e6 + HAIRLINE;
        [x0 - r, y0 - r, x1 + r, y1 + r]
    }

    /// The area a graphic covers. A plain one is [`Builder::shape_polygons`]; one with line
    /// endings or a dashed outline is drawn as the 2D drawing draws it: its body
    /// shortened under the endings and split into dashes, then the ending figures.
    pub(super) fn graphic_polygons(&self, g: &ecad_model::board::Graphic) -> Region {
        let is_plain = !g.stroke.has_endings() && g.stroke.dash == Dash::Solid;
        if is_plain || (self.for_analysis && g.stroke.width == 0) {
            return self.shape_polygons(&g.shape, g.filled, g.stroke.width);
        }
        let width = ecad_draw::stroke_width(g.stroke.width);
        let mut prims = Vec::new();
        if !self.beyond_limit(&g.shape, g.stroke.width) {
            for prim in ecad_draw::body_prims(&g.shape, &g.stroke, width, g.filled) {
                prims.extend(ecad_draw::dash_prim(prim, g.stroke.dash));
            }
        }
        // The figures reach past the shape's box; the board clip removes what lies outside.
        prims.extend(ecad_draw::ending_prims(&g.shape, &g.stroke, width));
        self.prim_polygons(&prims)
    }

    /// Filled areas of drawn primitives (board millimetres) in scene millimetres.
    fn prim_polygons(&self, prims: &[ecad_draw::Prim]) -> Region {
        let xy = |p: &ecad_draw::Pt| self.xy(Point::from_mm(f64::from(p[0]), f64::from(p[1])));
        let mut out = Region::new();
        for prim in prims {
            match prim {
                ecad_draw::Prim::Fill { rings } => {
                    out.extend(filled_area(
                        rings.iter().map(|r| r.iter().map(xy).collect()).collect(),
                    ));
                }
                ecad_draw::Prim::Stroke {
                    points,
                    width,
                    closed,
                } => {
                    let w = f64::from(*width);
                    if !(w > 0.0 && w.is_finite()) {
                        continue;
                    }
                    let half = self.end_segments(w);
                    let path: Vec<Xy> = points.iter().map(xy).collect();
                    if let [only] = path.as_slice() {
                        out.push(vec![crate::mesh::circle(*only, w / 2.0, half * 2)]);
                    }
                    out.extend(pen(&path, *closed, w, half));
                }
                ecad_draw::Prim::Circle {
                    center,
                    radius,
                    width,
                } => {
                    let (r, w) = (f64::from(*radius), f64::from(width.max(0.0)));
                    if !(r.is_finite() && w.is_finite()) {
                        continue;
                    }
                    let c = xy(center);
                    let outer = r + w / 2.0;
                    if outer <= 0.0 {
                        continue;
                    }
                    let steps = self.circle_segments(outer);
                    let mut shape = vec![crate::mesh::circle(c, outer, steps)];
                    if w > 0.0 && r - w / 2.0 > 0.0 {
                        shape.push(crate::mesh::circle(c, r - w / 2.0, steps));
                    }
                    out.push(shape);
                }
                _ => {}
            }
        }
        out.retain(|shape| bounds(shape).is_some_and(|b| !self.off_board(&b)));
        out
    }

    /// The copper of a negative plane layer (CONTRACT D6): the zone outlines of
    /// [`ecad_draw::board::negative_plane`] within the section, or the section's board area
    /// when there are none, minus everything drawn on the layer and minus the antipads that
    /// function returns, the same ones the 2D drawing clears. A net overlay keeps only the
    /// part of the plane whose net is the filter's net.
    pub(super) fn negative_plane(&self, layer: Layer, area: &Region) -> Region {
        let Some(shared) = ecad_draw::board::negative_plane(self.board, layer) else {
            return self.artwork(layer);
        };
        // A zone's area is its outline minus its holes (KP18, R5), as in 2D.
        let area_of = |i: usize| self.area_of(zone_area(&self.board.zones[i]));
        let mut plane = if shared.zones.is_empty() {
            // A plane with no zones has no net to match.
            if !self.on_net(None) {
                return Region::new();
            }
            area.clone()
        } else if self.overlay.is_some() {
            // Use the same winner as the 2D net highlight and via antipads.
            let zones = &self.board.zones;
            let mut ours = Region::new();
            for &i in shared.zones.iter().filter(|&&i| self.on_net(zones[i].net)) {
                let mut part = area_of(i);
                let winners: Region = shared
                    .zones
                    .iter()
                    .filter(|&&j| {
                        !self.on_net(zones[j].net)
                            && ecad_draw::board::plane_zone_beats(self.board, j, i)
                    })
                    .flat_map(|&j| area_of(j))
                    .collect();
                if !winners.is_empty() {
                    part = combine(&part, &winners, OverlayRule::Difference);
                }
                ours.extend(part);
            }
            if ours.is_empty() {
                return Region::new();
            }
            wind(&mut ours);
            combine(&ours, area, OverlayRule::Intersect)
        } else {
            let mut outlines: Region = shared.zones.iter().flat_map(|&i| area_of(i)).collect();
            wind(&mut outlines);
            combine(&outlines, area, OverlayRule::Intersect)
        };
        // Everything drawn on the plane is removed copper, whatever its net, also in a net
        // overlay (split lines and other nets' tracks cut the highlighted plane too).
        let mut removed = self.drawn(layer, false, true);
        removed.extend(shared.antipads.iter().map(|c| vec![self.ring(c)]));
        if !removed.is_empty() {
            wind(&mut removed);
            plane = combine(&plane, &removed, OverlayRule::Difference);
        }
        plane
    }

    /// A box around everything a pad can draw on any layer, in scene millimetres: its
    /// largest copper, offset and mask margin.
    pub(super) fn pad_bounds(&self, pad: &Pad) -> [f64; 4] {
        let reach = |c: &PadCopper| {
            let shape = match &c.shape {
                PadShape::Custom { polygons } => polygons
                    .iter()
                    .map(|p| p.outline.bbox())
                    .flat_map(|b| [b.min, b.max])
                    .map(|p| (p.x as f64).hypot(p.y as f64))
                    .fold(0.0, f64::max),
                _ => 0.0,
            };
            let size = (c.size.width as f64).hypot(c.size.height as f64) / 2.0;
            size.max(shape) + (c.offset.x as f64).hypot(c.offset.y as f64)
        };
        // The mask opening can be wider than the copper on that side (a removed outer land).
        let mut r =
            reach(&pad.surface_geometry(Side::Top)).max(reach(&pad.surface_geometry(Side::Bottom)));
        r = r
            .max(reach(&pad.mask_geometry(Side::Top)).max(reach(&pad.mask_geometry(Side::Bottom))));
        for layer in self.board.copper_layers() {
            if let Some(c) = pad.copper_on(layer) {
                r = r.max(reach(&c));
            }
        }
        if let Some(d) = pad.drill {
            let hole = d.slot_length.unwrap_or(0).max(d.diameter) as f64 / 2.0;
            r = r.max(hole + (d.offset.x as f64).hypot(d.offset.y as f64));
        }
        // A rectangular opening grows on both axes. At 45 degrees the corner moves
        // by the diagonal of those two margins along a single board axis.
        let margin = pad.mask_margin.unwrap_or(0).max(0) as f64;
        let r = (r + margin * std::f64::consts::SQRT_2) / 1e6;
        around(self.xy(pad.position), r)
    }

    /// A box around a via's hole, lands and mask openings.
    pub(super) fn via_bounds(&self, via: &ecad_model::board::Via) -> [f64; 4] {
        around(self.xy(via.position), widest_disc(via) as f64 / 2e6)
    }

    /// Each selected item has its own box so two distant pads don't bring in every
    /// hole and mask opening between them.
    fn overlay_boxes(&self, layer: Layer, metal: &Region) -> Vec<[f64; 4]> {
        let mut boxes: Vec<[f64; 4]> = metal.iter().filter_map(|shape| bounds(shape)).collect();
        for (i, pad) in self.board.pads.iter().enumerate() {
            if self.includes_pad(i, pad.net) && pad.copper_on(layer).is_some() {
                boxes.push(self.pad_bounds(pad));
            }
        }
        for via in &self.board.vias {
            if self.on_net(via.net) && via.span.contains(layer) {
                boxes.push(self.via_bounds(via));
            }
        }
        boxes
    }

    /// The land of a pad on `layer`, `None` where only its barrel crosses the layer. Two
    /// approximations of the same circle would leave slivers of metal there.
    pub(super) fn pad_land(&self, pad: &Pad, layer: Layer) -> Option<Region> {
        let copper = pad.copper_on(layer)?;
        let is_barrel = pad.has_plated_hole() && pad.drill.is_some_and(|d| copper.within_hole(&d));
        (!is_barrel).then(|| self.placed(pad, &copper, 0))
    }

    fn placed(&self, pad: &Pad, geometry: &PadCopper, margin: i64) -> Region {
        pad.placed_polygons(geometry, margin)
            .iter()
            .flat_map(|p| self.polygon_region(p))
            .collect()
    }

    /// The areas of a copper layer. `None` where an overlay has nothing on it.
    pub(super) fn foil_areas(
        &self,
        foil: &Foil,
        bores: &[Bore],
        bands: &[Band],
        area: &Region,
    ) -> Option<FoilAreas> {
        let layer = foil.layer;
        // A continuous internal foil can become either outer surface when the
        // enclosing layers stop. Artwork belongs to the physical face, while
        // foil, edge and plating visibility stay with the original copper ID.
        let side = foil.face;
        let mut metal = if !foil.is_real || matches!(self.overlay, Some(Overlay::Pads(_))) {
            // A bare face has no copper. Pad lands are added after artwork, and a plane has no
            // individual lands.
            Region::new()
        } else if foil.negative_plane {
            self.negative_plane(layer, area)
        } else {
            self.artwork(layer)
        };
        // Edge plating runs over the outer foils it reaches.
        if side.is_some() && foil.is_real {
            let reaching = bands.iter().filter(|b| b.span.contains(layer));
            metal.extend(reaching.flat_map(|b| b.region.clone()));
        }
        let near = match self.overlay {
            Some(_) => {
                let boxes = self.overlay_boxes(layer, &metal);
                if boxes.is_empty() {
                    return None;
                }
                Some(boxes)
            }
            None => None,
        };
        let far = |b: [f64; 4]| {
            near.as_ref()
                .is_some_and(|boxes| !boxes.iter().any(|n| overlaps(&b, n)))
        };
        // A negative plane has none.
        let has_lands = foil.is_real && !foil.negative_plane;
        let mut holes = Region::new();
        let mut windows = Region::new();
        let mut paste = Region::new();
        for (i, pad) in self.board.pads.iter().enumerate() {
            // Nearly every pad's centre is on the board: only the others need their box.
            if (near.is_some() || self.off_board(&around(self.xy(pad.position), 0.0))) && {
                let b = self.pad_bounds(pad);
                far(b) || self.off_board(&b)
            } {
                continue;
            }
            if has_lands && self.includes_pad(i, pad.net) {
                metal.extend(self.pad_land(pad, layer).unwrap_or_default());
            }
            if let Some(s) = side {
                if pad.mask_open(s) {
                    let margin = pad.mask_margin.unwrap_or(0);
                    windows.extend(self.placed(pad, &pad.mask_geometry(s), margin));
                }
                // Each pad axis grows by its own paste margin (KP18, R5), as in 2D.
                if self.overlay.is_none() {
                    paste.extend(
                        pad.paste_polygons(s)
                            .iter()
                            .flat_map(|p| self.polygon_region(p)),
                    );
                }
            }
        }
        for bore in bores.iter().filter(|b| b.span.contains(layer)) {
            if near.is_some() && bounds(std::slice::from_ref(&bore.ring)).is_none_or(far) {
                continue;
            }
            if !bore.capped_on(layer) {
                holes.push(vec![bore.ring.clone()]);
            }
            if side.is_some() && !bore.via && bore.protection.is_none() {
                // Drills still open through a pad with a zero or reduced mask aperture. The
                // mask runs over a protected hole unless its artwork opens there.
                windows.push(vec![bore.ring.clone()]);
            }
        }
        // A via has its lands and mask openings whether or not its hole is known, as in 2D.
        for via in &self.board.vias {
            if !via.span.contains(layer) {
                continue;
            }
            let b = self.via_bounds(via);
            if far(b) || self.off_board(&b) {
                continue;
            }
            if let Some(land) = via.land_on(layer)
                && land > 0
                && has_lands
                && self.on_net(via.net)
            {
                metal.push(vec![self.via_disc(via, land)]);
            }
            // The mask opens by the via's own opening diameter (AP8, R2), unless a second
            // layer of mask closes the opening again.
            let open = side.filter(|&s| !via.protection.covered[s as usize]);
            if let Some(window) = open.and_then(|s| via.mask_opening(s)).filter(|d| *d > 0) {
                windows.push(vec![self.via_disc(via, window)]);
            }
        }
        // The barrel mesh already lines the drill. Extrude the undrilled
        // artwork boundary so it cannot duplicate a shaft wall, outside the drills only.
        let solid = clipped(metal, area, &Region::new());
        let metal = combine(&solid, &holes, OverlayRule::Difference);
        // Mask artwork opens the mask like a pad's opening.
        if let Some(s) = side.filter(|s| self.is_present(Layer::SolderMask(*s))) {
            windows.extend(self.artwork(Layer::SolderMask(s)));
        }
        if near.is_some() {
            // Mask openings can belong to other items that overlap the selected copper.
            let meets = |shape: &Vec<Vec<Xy>>| bounds(shape).is_some_and(|b| !far(b));
            windows.retain(meets);
        }
        wind(&mut windows);
        Some(FoilAreas {
            solid,
            metal,
            holes,
            windows,
            paste,
        })
    }

    /// Whether the section being built has a layer.
    pub(super) fn is_present(&self, layer: Layer) -> bool {
        self.region.is_none_or(|r| r.contains_layer(layer))
    }

    pub(super) fn surface(&mut self, foil: &Foil, bores: &[Bore], bands: &[Band], area: &Region) {
        let layer = foil.layer;
        let Layer::Copper(index) = layer else { return };
        let side = foil.face;
        let Some(areas) = self.foil_areas(foil, bores, bands, area) else {
            return;
        };
        let FoilAreas {
            solid,
            metal,
            holes,
            windows,
            paste,
        } = areas;
        let own_layer = SceneLayer::of(layer).unwrap_or_default();
        let Some(s) = side else {
            let mut inner = Mesh::new(format!("inner_copper_{index}"), mat::COPPER).on(own_layer);
            face(&mut inner, &metal, foil.z, true);
            self.scene.meshes.push(inner);
            return;
        };
        let levels = self.levels;
        let base = levels.laminate(s);
        let up = s == Side::Top;
        let (tag, mask_index, relief_index, silk_index, finish_index) = if up {
            (
                "top",
                mat::MASK,
                mat::COVERED_COPPER,
                mat::SILK,
                mat::FINISH,
            )
        } else {
            (
                "bottom",
                mat::BOTTOM_MASK,
                mat::BOTTOM_COVERED_COPPER,
                mat::BOTTOM_SILK,
                mat::BOTTOM_FINISH,
            )
        };
        let coat = |name: &str, material, shows: Layer| {
            let mesh = Mesh::new(format!("{name}_{tag}"), material);
            mesh.on(SceneLayer::of(shows).unwrap_or_default())
        };
        let foil_name = |kind| {
            if layer.side().is_some() {
                format!("{kind}_{tag}")
            } else {
                format!("inner_copper_{index}")
            }
        };
        let copper = || {
            let mut mesh = Mesh::new(foil_name("copper"), mat::COPPER).on(own_layer);
            face(&mut mesh, &metal, foil.z, up);
            mesh
        };
        let edges = || {
            let mut mesh = Mesh::new(foil_name("copper_edges"), mat::COPPER).on(own_layer);
            foil_edges(&mut mesh, &solid, &holes, base, foil.z);
            mesh
        };
        // A surface finish covers all copper the mask leaves open: pad lands, but also open
        // via lands and track ends inside a pad's opening (S4-8).
        let finish = || {
            let plated = combine(&metal, &windows, OverlayRule::Intersect);
            let mut mesh = Mesh::new(foil_name("finish"), finish_index).on(own_layer);
            face(&mut mesh, &plated, levels.finish(s), up);
            mesh
        };
        let has_mask = self.is_present(Layer::SolderMask(s));
        let relief = |covered: &Region| {
            let mut mesh = coat("mask_relief", relief_index, Layer::SolderMask(s));
            mesh.requires = Some(own_layer);
            face(&mut mesh, covered, levels.mask(s), up);
            walls(&mut mesh, covered, levels.film(s), levels.mask(s));
            mesh
        };
        // The mask film is the area less its openings. An overlay has no film, and its
        // copper lies within the area, so its covered copper is its copper less the openings.
        if self.overlay.is_some() {
            let covered = if has_mask {
                combine(&metal, &windows, OverlayRule::Difference)
            } else {
                Region::new()
            };
            let meshes = [copper(), edges(), finish(), relief(&covered)];
            self.scene.meshes.extend(meshes);
            return;
        }
        let mask = if has_mask {
            combine(area, &windows, OverlayRule::Difference)
        } else {
            Region::new()
        };
        // The base coat is continuous wherever there is no aperture, including above a
        // tented via drill; over copper it is raised to the mask's full thickness.
        let film = || {
            let mut mesh = coat("mask", mask_index, Layer::SolderMask(s));
            face(&mut mesh, &mask, levels.film(s), up);
            mesh
        };
        let raised = || relief(&combine(&metal, &mask, OverlayRule::Intersect));
        let stencil = || {
            let mut mesh = coat("paste", mat::PASTE, Layer::SolderPaste(s));
            if self.is_present(Layer::SolderPaste(s)) {
                let mut paste = paste.clone();
                paste.extend(self.artwork(Layer::SolderPaste(s)));
                let paste = clipped(paste, area, &holes);
                face(&mut mesh, &paste, levels.paste(s), up);
            }
            mesh
        };
        let silk = || {
            let mut mesh = coat("silkscreen", silk_index, Layer::Silkscreen(s));
            if self.is_present(Layer::Silkscreen(s)) {
                let ink = self.artwork(Layer::Silkscreen(s));
                let substrate = if has_mask { &mask } else { area };
                let ink = clipped(ink, substrate, &Region::new());
                face(&mut mesh, &ink, levels.silk(s), up);
            }
            mesh
        };
        // In the order of the scene. Each is its own work once the areas are known, and together they take
        // longer than all other layers of a board.
        let makers: [&(dyn Fn() -> Mesh + Sync); 7] =
            [&copper, &edges, &finish, &film, &raised, &stencil, &silk];
        let meshes = crate::jobs::run(makers.len(), |i| makers[i]());
        self.scene.meshes.extend(meshes);
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;

    use ecad_model::board::{BoardText, Graphic, Track};
    use ecad_model::geometry::{Contour, Stroke, Text, TextStyle, mm};

    use super::*;
    use crate::analysis::{AnalysisOptions, Part, build};
    use crate::jobs::with_limit;

    /// PV-SCN-3.7, PV-SOLID-1.4: 60 nets with a line each and 180 clear circles, one of three on a line.
    #[test]
    fn a_net_is_cut_only_by_the_clear_artwork_that_meets_it() {
        let line = |net: usize| Track {
            net: Some(net),
            ..Track::new(
                Layer::TOP_COPPER,
                mm(0.2),
                Shape::Line {
                    start: Point::from_mm(0.0, net as f64),
                    end: Point::from_mm(10.0, net as f64),
                },
            )
        };
        let hole = |i: usize| Graphic {
            filled: true,
            clear: true,
            ..Graphic::new(
                Layer::TOP_COPPER,
                Shape::Circle {
                    center: Point::from_mm(5.0, i as f64 / 3.0),
                    radius: mm(0.05),
                },
                Stroke::default(),
            )
        };
        let board = Board {
            copper_layer_count: 2,
            outlines: vec![Contour::rect(
                Point::from_mm(-1.0, -1.0),
                Point::from_mm(11.0, 61.0),
            )],
            tracks: (0..60).map(line).collect(),
            graphics: (0..180).map(hole).collect(),
            ..Board::default()
        };
        ERASED.set(0);
        let analysis = with_limit(NonZeroUsize::MIN, || {
            build(&board, &AnalysisOptions::default())
        });
        assert_eq!(ERASED.get(), 60, "each net has one circle on it");
        let round = std::f64::consts::PI / 4.0 * 0.04;
        let cut = std::f64::consts::PI * 0.05_f64.powi(2);
        for net in 0..60 {
            let part = Part::Foil {
                layer: Layer::TOP_COPPER,
                net: Some(net),
            };
            let own: Vec<_> = analysis
                .solids
                .iter()
                .filter(|s| s.id.part == part)
                .collect();
            assert_eq!(own.len(), 1, "{net}");
            let area = own[0].area();
            assert!((area - (2.0 + round - cut)).abs() < 1e-3, "{net}: {area}");
        }
    }

    /// PV-SCN-3.6: each knockout text is cut from what it meets, and plates that overlap become one with both texts cut.
    #[test]
    fn a_knockout_text_is_joined_only_with_what_it_meets() {
        let text = |x: f64, y: f64| BoardText {
            knockout: true,
            ..BoardText::new(
                Layer::Silkscreen(Side::Top),
                Text {
                    text: "-".into(),
                    position: Point::from_mm(x, y),
                    rotation: 0.0,
                    style: TextStyle {
                        height: mm(2.0),
                        ..TextStyle::default()
                    },
                    visible: true,
                },
            )
        };
        let drawn = |texts: Vec<BoardText>| {
            let board = Board {
                copper_layer_count: 2,
                outlines: vec![Contour::rect(
                    Point::from_mm(-5.0, -5.0),
                    Point::from_mm(205.0, 205.0),
                )],
                texts,
                ..Board::default()
            };
            let options = SceneOptions::default();
            TAKEN.set(0);
            let ink = Builder::new(&board, &options, None).artwork(Layer::Silkscreen(Side::Top));
            (ink, TAKEN.get())
        };
        let size = |region: &Region| -> f64 {
            let rings = region.iter().flatten();
            rings.map(|ring| ring_area(ring)).sum()
        };
        let (one, _) = drawn(vec![text(0.0, 0.0)]);
        assert!(size(&one) > 0.1);
        let apart = |i: usize| text((i % 10) as f64 * 20.0, (i / 10) as f64 * 20.0);
        let (many, taken) = drawn((0..100).map(apart).collect());
        assert_eq!(taken, 0, "none meets another one");
        assert!((size(&many) - 100.0 * size(&one)).abs() < 1e-3);
        // Two that overlap, in each order, and one apart.
        let pair = [text(0.0, 0.0), text(0.3, 0.1)];
        let (both, taken) = drawn(vec![pair[0].clone(), text(50.0, 50.0), pair[1].clone()]);
        assert_eq!(taken, one.len(), "the plate of the first");
        // What the second leaves of the first, with both texts cut.
        let (second, _) = drawn(vec![pair[1].clone()]);
        let plate: Region = second.iter().map(|shape| shape[..1].to_vec()).collect();
        let glyphs = combine(&plate, &second, OverlayRule::Difference);
        let joined = combine(&one, &plate, OverlayRule::Union);
        let (apart, _) = drawn(vec![text(50.0, 50.0)]);
        let mut expected = combine(&joined, &glyphs, OverlayRule::Difference);
        expected.extend(apart);
        assert!(size(&joined) < 2.0 * size(&one), "they overlap");
        let off = size(&combine(&both, &expected, OverlayRule::Xor));
        assert!(off < 1e-6, "{off} mm²");
    }
}
