//! Flat rasters of display-list items: coverage masks and per-pixel net ids.

use std::collections::BTreeSet;

use ecad_draw::board::{BoardOptions, HOLES_KEY, board_area, board_drawing};
use ecad_draw::{DrawLayer, Drawing, Item, Owner, Prim, Pt};
use ecad_model::layer::LayerSpan;
use ecad_model::{Board, Layer};
use tiny_skia::{
    BlendMode, Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Shader,
    Stroke, Transform,
};

use crate::lettering::{inked_text, is_outline_text};
use crate::{BoardRenderer, Error, ErrorCode, Frame, Result};

/// An RGBA image on a [`Frame`], straight (not premultiplied) alpha.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Image {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Rows top to bottom, four bytes a pixel.
    pub rgba: Vec<u8>,
}

impl Image {
    pub(crate) fn from_pixmap(p: &Pixmap) -> Image {
        let mut rgba = Vec::with_capacity(p.data().len());
        for c in p.pixels() {
            let c = c.demultiply();
            rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
        }
        Image {
            width: p.width(),
            height: p.height(),
            rgba,
        }
    }

    /// PNG bytes.
    ///
    /// # Errors
    ///
    /// Fails on an image without pixels, or whose `rgba` does not hold `width` × `height`
    /// pixels.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        crate::png::encode(self.width, self.height, &self.rgba)
            .ok_or_else(|| Error::new(ErrorCode::RenderFailed, "The image has no pixels"))
    }

    /// The colour of pixel `(x, y)`.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.rgba[i],
            self.rgba[i + 1],
            self.rgba[i + 2],
            self.rgba[i + 3],
        ]
    }
}

/// Which pixels of a [`Frame`] something covers. A pixel counts when its centre is inside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mask {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Rows top to bottom, one flag a pixel.
    pub bits: Vec<bool>,
}

impl Mask {
    /// An empty mask the size of `frame`; one without pixels when the frame is not
    /// [valid](Frame::is_valid).
    pub fn new(frame: &Frame) -> Mask {
        if !frame.is_valid() {
            return Mask::empty();
        }
        Mask {
            width: frame.width,
            height: frame.height,
            bits: vec![false; frame.len()],
        }
    }

    pub(crate) fn empty() -> Mask {
        Mask {
            width: 0,
            height: 0,
            bits: Vec::new(),
        }
    }

    /// Whether pixel `(x, y)` is set; `false` outside the image.
    pub fn get(&self, x: i64, y: i64) -> bool {
        x >= 0
            && y >= 0
            && x < i64::from(self.width)
            && y < i64::from(self.height)
            && self.bits[y as usize * self.width as usize + x as usize]
    }

    /// Whether the pixel holding board point `p` is set; `false` outside `frame`.
    pub fn at(&self, frame: &Frame, p: Pt) -> bool {
        frame
            .pixel_of(p)
            .is_some_and(|(x, y)| self.get(i64::from(x), i64::from(y)))
    }

    /// Number of set pixels.
    pub fn count(&self) -> usize {
        self.bits.iter().filter(|b| **b).count()
    }

    /// Set area, square millimetres.
    pub fn area_mm2(&self, frame: &Frame) -> f32 {
        self.count() as f32 * frame.pixel_area()
    }

    /// Pixels set in both.
    ///
    /// # Panics
    ///
    /// Panics when the masks have different sizes.
    #[must_use]
    pub fn and(&self, other: &Mask) -> Mask {
        self.zip(other, |a, b| a && b)
    }

    /// Pixels set in either.
    ///
    /// # Panics
    ///
    /// Panics when the masks have different sizes.
    #[must_use]
    pub fn or(&self, other: &Mask) -> Mask {
        self.zip(other, |a, b| a || b)
    }

    /// Pixels set here and not in `other`.
    ///
    /// # Panics
    ///
    /// Panics when the masks have different sizes.
    #[must_use]
    pub fn and_not(&self, other: &Mask) -> Mask {
        self.zip(other, |a, b| a && !b)
    }

    fn zip(&self, other: &Mask, f: impl Fn(bool, bool) -> bool) -> Mask {
        assert_eq!(
            (self.width, self.height),
            (other.width, other.height),
            "masks of different frames"
        );
        Mask {
            width: self.width,
            height: self.height,
            bits: self
                .bits
                .iter()
                .zip(&other.bits)
                .map(|(a, b)| f(*a, *b))
                .collect(),
        }
    }

    /// White where set, black elsewhere, opaque.
    pub fn to_image(&self) -> Image {
        let mut rgba = Vec::with_capacity(self.bits.len() * 4);
        for b in &self.bits {
            let v = if *b { 255 } else { 0 };
            rgba.extend_from_slice(&[v, v, v, 255]);
        }
        Image {
            width: self.width,
            height: self.height,
            rgba,
        }
    }

    /// Bounding box of the set pixels in board millimetres (`[min, max]`), if any.
    pub fn bounds_mm(&self, frame: &Frame) -> Option<[Pt; 2]> {
        let w = self.width as usize;
        let mut lo = [usize::MAX; 2];
        let mut hi = [0usize; 2];
        for (i, _) in self.bits.iter().enumerate().filter(|(_, b)| **b) {
            let (x, y) = (i % w, i / w);
            lo = [lo[0].min(x), lo[1].min(y)];
            hi = [hi[0].max(x + 1), hi[1].max(y + 1)];
        }
        (lo[0] != usize::MAX).then(|| {
            let a = frame.to_mm([lo[0] as f32, lo[1] as f32]);
            let b = frame.to_mm([hi[0] as f32, hi[1] as f32]);
            [
                [a[0].min(b[0]), a[1].min(b[1])],
                [a[0].max(b[0]), a[1].max(b[1])],
            ]
        })
    }
}

/// The net of the copper on each pixel of one layer: `0` for none, `n + 1` for net `n`,
/// [`NetMap::NO_NET`] for copper without a net. Where items overlap, the later one wins
/// (the drawing order of the layer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetMap {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Rows top to bottom.
    pub ids: Vec<u32>,
}

impl NetMap {
    /// Copper without a net.
    pub const NO_NET: u32 = 0x00ff_ffff;

    /// The net on pixel index `i`: `None` for no copper, `Some(None)` for copper without a
    /// net.
    pub fn net(&self, i: usize) -> Option<Option<usize>> {
        match self.ids[i] {
            0 => None,
            Self::NO_NET => Some(None),
            n => Some(Some(n as usize - 1)),
        }
    }

    /// Pixels holding any of `nets`.
    pub fn mask_of(&self, nets: &BTreeSet<usize>) -> Mask {
        Mask {
            width: self.width,
            height: self.height,
            bits: self
                .ids
                .iter()
                .map(|&id| id != 0 && id != Self::NO_NET && nets.contains(&(id as usize - 1)))
                .collect(),
        }
    }

    pub(crate) fn empty() -> NetMap {
        NetMap {
            width: 0,
            height: 0,
            ids: Vec::new(),
        }
    }

    /// Pixels holding any copper.
    pub fn copper(&self) -> Mask {
        Mask {
            width: self.width,
            height: self.height,
            bits: self.ids.iter().map(|&id| id != 0).collect(),
        }
    }
}

/// What model object an item draws, from its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub enum ItemKind {
    /// Track or arc.
    Track,
    /// Pad.
    Pad,
    /// Via land.
    Via,
    /// Zone fill or plane.
    Zone,
    /// Anything else: graphics, text, keep-out outlines.
    Other,
}

impl ItemKind {
    /// The kind of `item`.
    pub fn of(item: &Item) -> ItemKind {
        match item.owner {
            Some(Owner::Track(_)) => ItemKind::Track,
            Some(Owner::Pad(_)) => ItemKind::Pad,
            Some(Owner::Via(_)) => ItemKind::Via,
            Some(Owner::Zone(_)) => ItemKind::Zone,
            _ => ItemKind::Other,
        }
    }

    /// All kinds.
    pub const ALL: [ItemKind; 5] = [
        ItemKind::Track,
        ItemKind::Pad,
        ItemKind::Via,
        ItemKind::Zone,
        ItemKind::Other,
    ];
}

/// Copper that leads from place to place: a track, or a line with a net that a file without
/// tracks, such as a Gerber file, draws for one. Filled areas are none, nor the line around them.
pub(crate) fn is_run(it: &Item) -> bool {
    match ItemKind::of(it) {
        ItemKind::Track => true,
        ItemKind::Pad | ItemKind::Via | ItemKind::Zone => false,
        ItemKind::Other => {
            let line = match it.prim {
                Prim::Stroke { .. } => true,
                Prim::Circle { width, .. } => width > 0.0,
                Prim::Fill { .. } | Prim::Text { .. } | Prim::Image { .. } => false,
            };
            line && it.net.is_some() && !it.rim && !it.lettering
        }
    }
}

/// The nets with a piece of copper in `frame` on one of `layers` that `counts`.
pub(crate) fn nets_on(
    d: &BoardDrawing,
    frame: &Frame,
    layers: &[Layer],
    counts: impl Fn(&Item) -> bool,
) -> BTreeSet<usize> {
    let seen =
        |b: ecad_draw::Bounds| (0..2).all(|i| b.min[i] <= frame.max[i] && b.max[i] >= frame.min[i]);
    layers
        .iter()
        .filter_map(|&l| draw_layer(&d.drawing, l))
        .flat_map(|l| &l.items)
        .filter(|it| !it.clear && !not_copper(it) && counts(it) && seen(it.bounds()))
        .filter_map(|it| it.net)
        .collect()
}

/// Artwork on a copper layer that is not copper: the dashed outline the drawing gives a
/// keep-out (a zone, or a keep-out graphic on that layer) or an unfilled zone.
pub(crate) fn not_copper(it: &Item) -> bool {
    it.keepout
        || (matches!(it.owner, Some(Owner::Zone(_))) && !matches!(it.prim, Prim::Fill { .. }))
}

/// A path to fill or stroke, in pixels.
pub(crate) enum Shape {
    Fill(Path),
    Stroke(Path, f32),
    /// A circle's outline: centre, radius and width.
    Ring([f32; 2], f32, f32),
}

/// The pixel path of `prim` on `frame`, if it has any ink there. All strokes of a text share
/// one path, so that translucent ink is not doubled where they meet. Outline-font text was
/// turned into fills by [`drawing`], and board drawings hold no images.
pub(crate) fn shape(prim: &Prim, frame: &Frame) -> Option<Shape> {
    let s = frame.px_per_mm;
    match prim {
        Prim::Fill { rings } => rings_path(rings, frame, true).map(Shape::Fill),
        Prim::Stroke {
            points,
            width,
            closed,
        } => rings_path(std::slice::from_ref(points), frame, *closed)
            .map(|p| Shape::Stroke(p, width * s)),
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            let at = frame.to_px(*center);
            if *width > 0.0 {
                Some(Shape::Ring(at, radius * s, width * s))
            } else {
                circle(at, radius * s).map(Shape::Fill)
            }
        }
        Prim::Text { .. } => {
            let t = prim.stroke_text()?;
            rings_path(&t.strokes, frame, false).map(|p| Shape::Stroke(p, t.pen * s))
        }
        Prim::Image { .. } => None,
    }
}

/// A circle, at least a speck.
fn circle([x, y]: [f32; 2], radius: f32) -> Option<Path> {
    PathBuilder::from_circle(x, y, radius.max(1e-3))
}

/// One path of every ring (or polyline) with at least one point, in pixels. A ring with a
/// point that is not finite is left out.
pub(crate) fn rings_path(rings: &[Vec<Pt>], frame: &Frame, close: bool) -> Option<Path> {
    let mut pb = PathBuilder::new();
    for r in rings {
        let Some((first, rest)) = r.split_first() else {
            continue;
        };
        if !r.iter().flatten().all(|v| v.is_finite()) {
            continue;
        }
        let [x, y] = frame.to_px(*first);
        pb.move_to(x, y);
        for p in rest {
            let [x, y] = frame.to_px(*p);
            pb.line_to(x, y);
        }
        if rest.is_empty() {
            // A dot: a zero-length stroke still gets its round caps.
            pb.line_to(x + 1e-3, y);
        }
        if close && r.len() >= 3 {
            pb.close();
        }
    }
    pb.finish()
}

/// Paints `shape` in `color`: anti-aliased over what is there, or else replacing it on every
/// pixel whose centre is covered.
pub(crate) fn paint(pixmap: &mut Pixmap, shape: &Shape, color: Color, anti_alias: bool) {
    // Thinner than a pixel would drop out without anti-aliasing.
    let (mode, min_width) = if anti_alias {
        (BlendMode::SourceOver, 0.5)
    } else {
        (BlendMode::Source, 1.0)
    };
    let brush = Paint {
        anti_alias,
        blend_mode: mode,
        shader: Shader::SolidColor(color),
        ..Paint::default()
    };
    paint_with(pixmap, shape, &brush, min_width, Transform::identity());
}

/// Fills or strokes `shape` with `brush`, moved by `to`; strokes are at least `min_width`
/// pixels wide, and nothing is drawn for a width that is still not positive.
pub(crate) fn paint_with(
    pixmap: &mut Pixmap,
    shape: &Shape,
    brush: &Paint<'_>,
    min_width: f32,
    to: Transform,
) {
    match shape {
        // The rings of a fill never cross (`ecad_draw::Prim::Fill`), so this is the inside of
        // the outline less the holes.
        Shape::Fill(p) => pixmap.fill_path(p, brush, FillRule::EvenOdd, to, None),
        Shape::Ring(at, radius, w) => {
            // A pen as wide as the circle leaves no hole, where stroking the path would.
            let width = w.max(min_width);
            let dot = width >= 2.0 * radius;
            let radius = if dot { radius + width / 2.0 } else { *radius };
            if let Some(p) = circle(*at, radius) {
                let ring = if dot {
                    Shape::Fill(p)
                } else {
                    Shape::Stroke(p, width)
                };
                paint_with(pixmap, &ring, brush, min_width, to);
            }
        }
        Shape::Stroke(p, w) => {
            let width = w.max(min_width);
            if !(width.is_finite() && width > 0.0) || is_outside(pixmap, p, width, to) {
                return;
            }
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(p, brush, &stroke, to, None);
        }
    }
}

/// Whether a line of `width` along `path`, moved by `to`, leaves `pixmap` untouched. In a window of
/// a board most lines do, and making the outline of each is most of the work.
fn is_outside(pixmap: &Pixmap, path: &Path, width: f32, to: Transform) -> bool {
    // Two pixels for soft edges and for lines thinner than a pixel.
    let (b, reach) = (path.bounds(), width / 2.0 + 2.0);
    b.right() + to.tx + reach < 0.0
        || b.bottom() + to.ty + reach < 0.0
        || b.left() + to.tx - reach > pixmap.width() as f32
        || b.top() + to.ty - reach > pixmap.height() as f32
}

/// A transparent pixmap of `frame`'s size; `None` for a frame that is not valid.
pub(crate) fn new_pixmap(frame: &Frame) -> Option<Pixmap> {
    frame
        .is_valid()
        .then(|| Pixmap::new(frame.width, frame.height))
        .flatten()
}

/// The pixels of `pm` with any ink; `None` stands for a frame without pixels.
fn inked(pm: Option<&Pixmap>) -> Mask {
    pm.map_or_else(Mask::empty, |pm| Mask {
        width: pm.width(),
        height: pm.height(),
        bits: pm.pixels().iter().map(|p| p.alpha() > 0).collect(),
    })
}

/// The pixels of `frame` whose centre one of `prims` covers, white on a clear ground; `None` for
/// a frame that is not valid.
pub(crate) fn ink_of(frame: &Frame, prims: &[Prim]) -> Option<Pixmap> {
    let mut pm = new_pixmap(frame)?;
    for s in prims.iter().filter_map(|p| shape(p, frame)) {
        paint(&mut pm, &s, Color::WHITE, false);
    }
    Some(pm)
}

/// The drawing every capture and check of a frame is made from: all layers, seen from
/// one side, with outline-font text as filled ink.
#[derive(Debug)]
pub(crate) struct BoardDrawing {
    pub drawing: Drawing,
    pub spans: Vec<LayerSpan>,
}

#[cfg(test)]
thread_local! {
    /// Boards flattened by [`drawing`] on this thread.
    pub(crate) static FLATTENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Flattens `board`. [`BoardRenderer`] keeps the result.
pub(crate) fn drawing(board: &Board, options: &BoardOptions) -> BoardDrawing {
    #[cfg(test)]
    FLATTENED.with(|n| n.set(n.get() + 1));
    let mut drawing = board_drawing(board, options);
    for l in &mut drawing.layers {
        if l.key == HOLES_KEY {
            // The display list gives a hole its owner alone. A drill mask is chosen by net.
            for it in &mut l.items {
                it.net = match it.owner {
                    Some(Owner::Pad(i)) => board.pads.get(i).and_then(|p| p.net),
                    Some(Owner::Via(i)) => board.vias.get(i).and_then(|v| v.net),
                    _ => None,
                };
            }
        }
        if l.items.iter().any(is_outline_text) {
            l.items = std::mem::take(&mut l.items)
                .into_iter()
                .flat_map(|it| inked_text(it, None))
                .collect();
        }
    }
    let holes = drawing.layer(HOLES_KEY).into_iter().flat_map(|l| &l.items);
    let spans = holes.map(|it| drill_span(board, it.owner)).collect();
    BoardDrawing { drawing, spans }
}

/// The copper layers that the hole of `owner` goes through: all of them for a pad.
fn drill_span(board: &Board, owner: Option<Owner>) -> LayerSpan {
    match owner {
        Some(Owner::Via(i)) => board.vias.get(i).map(|v| v.span),
        Some(Owner::Hole(i)) => board.holes.get(i).and_then(|h| h.span),
        _ => None,
    }
    .unwrap_or_default()
}

/// The drawing layer of `layer`, if the board has anything on it.
pub(crate) fn draw_layer(d: &Drawing, layer: Layer) -> Option<&DrawLayer> {
    d.layer_of(layer)
}

/// Coverage of `layer` on `frame`. With `nets`, only copper of those nets counts (plus,
/// with `kinds`, only those kinds of objects); removed copper, antipads and drill holes are
/// always cut out of copper. Works on every layer: copper, silkscreen, mask, paste, courtyard, fabrication,
/// outline and the drill holes: `Layer::Drill` has those of pads and vias, which `nets` and `kinds`
/// choose from too, and free holes, which have no net and are [`ItemKind::Other`]. The mask has no pixels when
/// the frame does not fit the default [`Limits`](crate::Limits); [`BoardRenderer::layer_mask`] has those of the host.
pub fn layer_mask(
    board: &Board,
    frame: &Frame,
    layer: Layer,
    nets: Option<&BTreeSet<usize>>,
    kinds: Option<&[ItemKind]>,
) -> Mask {
    BoardRenderer::new(board).layer_mask(frame, layer, nets, kinds)
}

pub(crate) fn layer_mask_in(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    nets: Option<&BTreeSet<usize>>,
    kinds: Option<&[ItemKind]>,
) -> Mask {
    let ink = white_of(nets, kinds);
    inked(layer_pixels(d, frame, layer, ink, |_| true).as_ref())
}

/// White for an item of one of `nets` and `kinds`.
fn white_of(
    nets: Option<&BTreeSet<usize>>,
    kinds: Option<&[ItemKind]>,
) -> impl Fn(&Item) -> Option<Color> {
    move |it| {
        (nets.is_none_or(|n| it.net.is_some_and(|x| n.contains(&x))) && is_of(it, kinds))
            .then_some(Color::WHITE)
    }
}

fn is_of(it: &Item, kinds: Option<&[ItemKind]>) -> bool {
    kinds.is_none_or(|k| k.contains(&ItemKind::of(it)))
}

/// [`layer_mask_in`] without cutting the drill holes: pads and vias as whole lands.
pub(crate) fn lands_in(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    nets: Option<&BTreeSet<usize>>,
    kinds: Option<&[ItemKind]>,
) -> Mask {
    inked(whole_pixels(d, frame, layer, white_of(nets, kinds)).as_ref())
}

/// The items of `layer` in the colour that `ink` gives them, in paint order: a clear item
/// removes what is there, and one without a colour is left out.
fn whole_pixels(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    ink: impl Fn(&Item) -> Option<Color>,
) -> Option<Pixmap> {
    let mut pm = new_pixmap(frame)?;
    for it in draw_layer(&d.drawing, layer).iter().flat_map(|l| &l.items) {
        if it.clear {
            draw(&mut pm, frame, it, Color::TRANSPARENT);
        } else if !not_copper(it)
            && let Some(color) = ink(it)
        {
            draw(&mut pm, frame, it, color);
        }
    }
    Some(pm)
}

/// Sets the pixels that `it` covers to `color`.
fn draw(pm: &mut Pixmap, frame: &Frame, it: &Item, color: Color) {
    if let Some(s) = shape(&it.prim, frame) {
        paint(pm, &s, color, false);
    }
}

/// [`whole_pixels`] drilled: only the foils crossed by each bore that `cuts`. Masks and net ids
/// share this pass so they describe the same copper.
fn layer_pixels(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    ink: impl Fn(&Item) -> Option<Color>,
    cuts: impl Fn(&Item) -> bool,
) -> Option<Pixmap> {
    let mut pm = whole_pixels(d, frame, layer, &ink)?;
    if (layer.is_copper() || layer == Layer::Drill)
        && let Some(holes) = d.drawing.layer(HOLES_KEY)
    {
        for (it, span) in holes.items.iter().zip(&d.spans) {
            if layer == Layer::Drill {
                if let Some(color) = ink(it) {
                    draw(&mut pm, frame, it, color);
                }
            } else if span.contains(layer) && cuts(it) {
                draw(&mut pm, frame, it, Color::TRANSPARENT);
            }
        }
    }
    Some(pm)
}

/// The net on each pixel of copper `layer`, with only `kinds` of objects (all by default).
/// Drilled pixels have no copper. Without pixels when the frame does not fit the
/// default [`Limits`](crate::Limits); [`BoardRenderer::net_map`] has those of the host.
pub fn net_map(board: &Board, frame: &Frame, layer: Layer, kinds: Option<&[ItemKind]>) -> NetMap {
    BoardRenderer::new(board).net_map(frame, layer, kinds)
}

pub(crate) fn net_map_in(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    kinds: Option<&[ItemKind]>,
) -> NetMap {
    net_map_of(d, frame, layer, kinds, |_| true, |_| true)
}

/// [`net_map_in`] of the copper that `keep`s, with only the bores that `cuts` cut out.
pub(crate) fn net_map_of(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    kinds: Option<&[ItemKind]>,
    keep: impl Fn(&Item) -> bool,
    cuts: impl Fn(&Item) -> bool,
) -> NetMap {
    let ink = |it: &Item| {
        let id = it
            .net
            .filter(|&n| n < NetMap::NO_NET as usize - 1)
            .map_or(NetMap::NO_NET, |n| n as u32 + 1);
        (keep(it) && is_of(it, kinds))
            .then(|| Color::from_rgba8((id >> 16) as u8, (id >> 8) as u8, id as u8, 255))
    };
    let Some(pm) = layer_pixels(d, frame, layer, ink, cuts) else {
        return NetMap::empty();
    };
    NetMap {
        width: frame.width,
        height: frame.height,
        ids: pm
            .pixels()
            .iter()
            .map(|p| {
                if p.alpha() == 0 {
                    0
                } else {
                    (u32::from(p.red()) << 16) | (u32::from(p.green()) << 8) | u32::from(p.blue())
                }
            })
            .collect(),
    }
}

/// The board itself: inside the outline, less cut-outs. Empty without an outline, and without
/// pixels when the frame does not fit the default [`Limits`](crate::Limits); [`BoardRenderer::board_mask`] has
/// those of the host.
pub fn board_mask(board: &Board, frame: &Frame) -> Mask {
    BoardRenderer::new(board).board_mask(frame)
}

pub(crate) fn board_mask_in(board: &Board, frame: &Frame) -> Mask {
    // Shapes are disjoint, so drawing over is a union.
    let fill = |rings| Prim::Fill { rings };
    let shapes: Vec<Prim> = board_area(board).into_iter().map(fill).collect();
    inked(ink_of(frame, &shapes).as_ref())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ecad_draw::Bounds;
    use ecad_model::board::{BoardText, Net, TextRole, Track, ViaProtection, Zone};
    use ecad_model::geometry::{
        Contour, HAlign, Point, Polygon, Shape as MShape, Text, TextMetrics, TextStyle, VAlign, mm,
    };

    /// A 40 × 20 mm two-layer board: GND plane on the bottom with a 2 mm slot across it at
    /// x = 20, a 0.2 mm SIG track on top along y = 10 from x = 5 to 35.
    pub(crate) fn slot_board() -> Board {
        let mut b = Board {
            copper_layer_count: 2,
            ..Board::default()
        };
        b.nets = vec![Net::new("GND"), Net::new("SIG")];
        b.outlines = vec![Contour::rect(
            Point::from_mm(0.0, 0.0),
            Point::from_mm(40.0, 20.0),
        )];
        for (x0, x1) in [(1.0, 19.0), (21.0, 39.0)] {
            let c = Contour::rect(Point::from_mm(x0, 1.0), Point::from_mm(x1, 19.0));
            b.zones.push(Zone {
                layer: Layer::BOTTOM_COPPER,
                net: Some(0),
                outline: c.clone(),
                holes: Vec::new(),
                fill: vec![Polygon::simple(c)],
                priority: 0,
                keepout: None,
                component: None,
                name: None,
                id: None,
                settings: None,
            });
        }
        b.tracks.push(Track {
            layer: Layer::TOP_COPPER,
            width: mm(0.2),
            shape: MShape::Line {
                start: Point::from_mm(5.0, 10.0),
                end: Point::from_mm(35.0, 10.0),
            },
            net: Some(1),
            component: None,
            id: None,
        });
        b
    }

    pub(crate) fn frame_10() -> Frame {
        Frame::with_scale(
            Bounds {
                min: [0.0, 0.0],
                max: [40.0, 20.0],
            },
            10.0,
        )
        .unwrap()
    }

    #[test]
    fn masks_follow_nets_and_layers() {
        let b = slot_board();
        let f = frame_10();
        let gnd = layer_mask(&b, &f, Layer::BOTTOM_COPPER, None, None);
        // Two 18 × 18 mm pieces.
        assert!(
            (gnd.area_mm2(&f) - 648.0).abs() < 8.0,
            "{}",
            gnd.area_mm2(&f)
        );
        assert!(gnd.at(&f, [10.0, 10.0]));
        assert!(!gnd.at(&f, [20.0, 10.0]));
        let sig = layer_mask(&b, &f, Layer::TOP_COPPER, Some(&BTreeSet::from([1])), None);
        assert!(sig.at(&f, [20.0, 10.0]));
        let none = layer_mask(&b, &f, Layer::TOP_COPPER, Some(&BTreeSet::from([0])), None);
        assert_eq!(none.count(), 0);
        let nm = net_map(&b, &f, Layer::BOTTOM_COPPER, None);
        let (x, y) = f.pixel_of([10.0, 10.0]).unwrap();
        assert_eq!(nm.net((y * f.width + x) as usize), Some(Some(0)));
        let board = board_mask(&b, &f);
        assert!((board.area_mm2(&f) - 800.0).abs() < 1.0);
    }

    #[test]
    fn copper_masks_and_net_maps_drill_only_crossed_foils() {
        use crate::{ImageSpec, render_styled};
        use ecad_model::board::{Drill, Hole, Pad, Via};
        let mut b = slot_board();
        b.copper_layer_count = 4;
        let f = frame_10();
        b.tracks.clear();
        for layer in b.copper_layers() {
            let mut zone = b.zones[0].clone();
            zone.layer = layer;
            b.zones.push(zone);
        }
        let drill = Drill {
            diameter: mm(0.8),
            ..Drill::default()
        };
        b.pads.push(Pad {
            position: Point::from_mm(4.0, 10.0),
            drill: Some(drill),
            ..Pad::default()
        });
        b.vias.push(Via {
            position: Point::from_mm(7.0, 10.0),
            span: LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::Copper(1),
            },
            drill: drill.diameter,
            diameter: mm(1.4),
            net: Some(0),
            mask: Default::default(),
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
        b.holes.push(Hole {
            position: Point::from_mm(12.0, 10.0),
            span: Some(LayerSpan {
                from: Layer::Copper(2),
                to: Layer::Copper(1),
            }),
            drill,
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
        for layer in b.copper_layers() {
            let mask = layer_mask(&b, &f, layer, None, None);
            let map = net_map(&b, &f, layer, None);
            assert_eq!(mask, map.copper());
            assert!(!mask.at(&f, [4.0, 10.0]));
            assert_eq!(mask.at(&f, [7.0, 10.0]), !b.vias[0].span.contains(layer));
            assert_eq!(mask.at(&f, [12.0, 10.0]), layer.side().is_some());
        }
        let all = layer_mask(&b, &f, Layer::Drill, None, None);
        assert!([4.0, 7.0, 12.0].iter().all(|&x| all.at(&f, [x, 10.0])));
        let styled = |layer| {
            render_styled(
                &b,
                &f,
                &ImageSpec {
                    layers: Some(vec![layer]),
                    ..ImageSpec::default()
                },
            )
            .unwrap()
        };
        let bottom = styled(Layer::BOTTOM_COPPER);
        let top = styled(Layer::TOP_COPPER);
        assert_eq!(bottom.pixel(70, 100), bottom.pixel(90, 100));
        assert_ne!(top.pixel(70, 100), top.pixel(90, 100));
    }

    #[test]
    fn keepout_graphics_on_copper_are_not_copper() {
        use crate::checks::{EdgeRequest, edge};
        use ecad_model::board::{Graphic, KeepOut};
        use ecad_model::geometry::Stroke;
        let plain = slot_board();
        let mut fenced = slot_board();
        // A keep-out line on top copper, 0.2 mm inside the left edge.
        fenced.graphics.push(Graphic {
            layer: Layer::TOP_COPPER,
            shape: MShape::Line {
                start: Point::from_mm(0.2, 1.0),
                end: Point::from_mm(0.2, 19.0),
            },
            stroke: Stroke {
                width: mm(0.2),
                ..Stroke::default()
            },
            filled: false,
            component: None,
            net: None,
            clear: false,
            keepout: Some(KeepOut::ALL),
            id: None,
        });
        let f = frame_10();
        for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
            assert_eq!(
                layer_mask(&fenced, &f, layer, None, None),
                layer_mask(&plain, &f, layer, None, None)
            );
            assert_eq!(
                net_map(&fenced, &f, layer, None),
                net_map(&plain, &f, layer, None)
            );
        }
        // The fence is still part of the picture.
        let d = drawing(&fenced, &BoardOptions::default());
        let top = draw_layer(&d.drawing, Layer::TOP_COPPER).unwrap();
        assert!(top.items.iter().any(|it| it.keepout), "drawn as a keep-out");
        let report = edge(&fenced, &EdgeRequest::default()).unwrap();
        assert!(
            report.nets.iter().all(|n| n.net.is_some()),
            "{:?}",
            report.nets
        );
    }

    /// A 40 × 20 mm board with one 1.5 mm text on top copper, 0.2 mm from the left edge.
    fn text_board(font: Option<&str>, metrics: TextMetrics) -> Board {
        let mut b = slot_board();
        b.zones.clear();
        b.tracks.clear();
        b.texts.push(BoardText {
            layer: Layer::TOP_COPPER,
            text: Text {
                text: "HELLO 123".into(),
                position: Point::from_mm(0.2, 10.0),
                rotation: 0.0,
                visible: true,
                style: TextStyle {
                    height: mm(1.5),
                    metrics,
                    font: font.map(Into::into),
                    h_align: HAlign::Left,
                    v_align: VAlign::Bottom,
                    ..TextStyle::default()
                },
            },
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        });
        b
    }

    /// PV-RAST-2.6: without the bundled faces outline text is there in strokes.
    #[cfg(not(feature = "liberation-fonts"))]
    #[test]
    fn outline_text_without_faces_is_stroked() {
        let f = frame_10();
        let b = text_board(Some("Arial"), TextMetrics::KiCad);
        let mask = layer_mask(&b, &f, Layer::TOP_COPPER, None, None);
        assert!(mask.area_mm2(&f) > 1.0, "{}", mask.count());
    }

    /// V7-2: TrueType text on copper is copper, whichever tool the board comes from.
    #[cfg(feature = "liberation-fonts")]
    #[test]
    fn masks_include_kicad_outline_text() {
        use crate::FrameSpec;
        use crate::checks::{EdgeRequest, edge};
        use ecad_model::board::TextFrame;
        use ecad_model::geometry::Size;
        let top = Layer::TOP_COPPER;
        let f = frame_10();
        let count = |b: &Board| layer_mask(b, &f, top, None, None).area_mm2(&f);
        let kicad = text_board(Some("Arial"), TextMetrics::KiCad);
        let altium = text_board(Some("Arial"), TextMetrics::Altium);
        let (k, a) = (count(&kicad), count(&altium));
        assert!(k > 0.0 && (k / a - 1.0).abs() < 0.25, "{k} {a}");
        assert_eq!(
            net_map(&kicad, &f, top, None).copper(),
            layer_mask(&kicad, &f, top, None, None)
        );
        let report = edge(
            &kicad,
            &EdgeRequest {
                frame: FrameSpec {
                    px_per_mm: Some(20.0),
                    max_width: 2000,
                    max_height: 2000,
                    ..FrameSpec::default()
                },
                ..EdgeRequest::default()
            },
        )
        .unwrap();
        // The first letter starts a side bearing (0.17 mm) after the anchor.
        assert_eq!(report.nets.len(), 1, "{:?}", report.nets);
        let near = &report.nets[0];
        assert!(near.net.is_none() && near.layer == top, "{near:?}");
        assert!((near.min_mm - 0.37).abs() < 0.08, "{near:?}");
        // Text of a knockout keeps erasing.
        let mut b = text_board(Some("Arial"), TextMetrics::KiCad);
        b.texts[0].knockout = true;
        b.texts[0].frame = Some(TextFrame {
            size: Size::new(mm(14.0), mm(3.0)),
            border: mm(0.2),
            horizontal: HAlign::Left,
            vertical: VAlign::Middle,
        });
        let plate = count(&b);
        assert!((plate - (42.0 - k)).abs() < 1.5, "{plate} {k}");
    }

    /// V7-10: a frame a caller wrote or deserialised gives masks without pixels, not a panic.
    #[test]
    fn a_zero_sized_frame_does_not_panic() {
        use crate::{ImageSpec, Limits, checks::compare, render_mask, render_styled};
        let b = slot_board();
        let good = frame_10();
        assert!(good.is_valid());
        for f in [
            good.sub(0, 0, 4096, 4097),
            Frame {
                min: [f32::NAN, 0.0],
                ..good
            },
            Frame { width: 0, ..good },
            Frame { height: 0, ..good },
            Frame {
                width: u32::MAX,
                height: u32::MAX,
                ..good
            },
            Frame {
                px_per_mm: 0.0,
                ..good
            },
            Frame {
                px_per_mm: f32::NAN,
                ..good
            },
        ] {
            assert!(!f.fits(&Limits::default()));
            let mask = layer_mask(&b, &f, Layer::TOP_COPPER, None, None);
            assert!(mask.bits.is_empty(), "{f:?}");
            assert!(f.is_valid() || mask == Mask::new(&f), "{f:?}");
            assert_eq!(render_mask(&b, &f, &ImageSpec::default()), mask);
            assert_eq!(board_mask(&b, &f), mask);
            let map = net_map(&b, &f, Layer::TOP_COPPER, None);
            assert_eq!(map.copper(), mask);
            let error = render_styled(&b, &f, &ImageSpec::default()).unwrap_err();
            assert_eq!(error.code, "invalid_frame");
            let image = compare(&f, &mask, &mask).image;
            assert_eq!((image.width, image.height), (0, 0));
        }
        // A host with room for more pixels has them in every raster.
        let large = good.sub(0, 0, 4096, 4097);
        let on = BoardRenderer::new(&b).with_limits(Limits {
            pixels: 4096 * 4097,
            ..Limits::default()
        });
        assert_eq!(on.board_mask(&large).bits.len(), large.len());
        let map = on.net_map(&large, Layer::TOP_COPPER, None);
        assert_eq!(
            map.copper(),
            on.layer_mask(&large, Layer::TOP_COPPER, None, None)
        );
        assert!(map.copper().count() > 0);
    }

    #[test]
    fn only_lines_without_a_pixel_in_the_picture_are_left_out() {
        const SIDE: f32 = 24.0;
        let (mut left_out, mut drawn) = (0, 0);
        for step in 0i16..=80 {
            // From well inside to well outside, in quarter pixels.
            let past = SIDE - 8.0 + f32::from(step) / 4.0;
            let before = SIDE - past;
            for (at, end) in [
                ([past, 10.0], [past, 14.0]),
                ([10.0, past], [14.0, past]),
                ([before, 10.0], [before, 14.0]),
                ([10.0, before], [14.0, before]),
                ([past, past], [past + 3.0, past + 1.0]),
            ] {
                let mut line = PathBuilder::new();
                line.move_to(at[0] + 100.0, at[1] - 50.0);
                line.line_to(end[0] + 100.0, end[1] - 50.0);
                let line = line.finish().unwrap();
                let to = Transform::from_translate(-100.0, 50.0);
                for (width, anti_alias) in [(0.2, true), (1.0, false), (9.0, true), (9.0, false)] {
                    let brush = Paint {
                        anti_alias,
                        ..Paint::default()
                    };
                    let stroke = Stroke {
                        width,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    };
                    let mut pm = Pixmap::new(SIDE as u32, SIDE as u32).unwrap();
                    pm.stroke_path(&line, &brush, &stroke, to, None);
                    if is_outside(&pm, &line, width, to) {
                        assert_eq!(inked(Some(&pm)).count(), 0, "{at:?} {width} {anti_alias}");
                        left_out += 1;
                    } else {
                        drawn += 1;
                    }
                }
            }
        }
        assert!(left_out > 400 && drawn > 400, "{left_out} {drawn}");
    }
}
