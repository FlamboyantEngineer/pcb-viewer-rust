//! Flat rasters of display-list items: coverage masks and per-pixel net ids.

use std::collections::BTreeSet;

use ecad_draw::board::{BoardOptions, board_area, board_drawing_with_drill_spans};
use ecad_draw::{DrawLayer, Drawing, Item, Owner, Prim, Pt};
use ecad_model::layer::LayerSpan;
use ecad_model::{Board, Layer, Side};
use resvg::tiny_skia::{
    self, BlendMode, Color, FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Stroke,
    Transform,
};

use crate::{Error, Frame, Result};

/// An RGBA image on a [`Frame`], straight (not premultiplied) alpha.
#[derive(Debug, Clone, PartialEq)]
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
    /// Fails when the PNG encoder does.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        let mut p = Pixmap::new(self.width, self.height)
            .ok_or_else(|| Error::new("render_failed", "empty image"))?;
        for (dst, src) in p.pixels_mut().iter_mut().zip(self.rgba.as_chunks::<4>().0) {
            *dst = tiny_skia::ColorU8::from_rgba(src[0], src[1], src[2], src[3]).premultiply();
        }
        p.encode_png()
            .map_err(|e| Error::new("render_failed", e.to_string()))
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
    /// An empty mask the size of `frame`.
    pub fn new(frame: &Frame) -> Mask {
        Mask {
            width: frame.width,
            height: frame.height,
            bits: vec![false; frame.len()],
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

    /// Whether the pixel holding board point `p` is set.
    pub fn at(&self, frame: &Frame, p: Pt) -> bool {
        let [x, y] = frame.to_px(p);
        self.get(x.floor() as i64, y.floor() as i64)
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
    #[must_use]
    pub fn and(&self, other: &Mask) -> Mask {
        self.zip(other, |a, b| a && b)
    }

    /// Pixels set in either.
    #[must_use]
    pub fn or(&self, other: &Mask) -> Mask {
        self.zip(other, |a, b| a || b)
    }

    /// Pixels set here and not in `other`.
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
}

/// The pixel paths of `prim` on `frame`. Text draws its stroke-font ink (outline-font board
/// text arrives as filled lettering items); images draw nothing.
pub(crate) fn shapes(prim: &Prim, frame: &Frame) -> Vec<Shape> {
    let s = frame.px_per_mm;
    let poly = |pts: &[Pt], close: bool| -> Option<Path> {
        let mut pb = PathBuilder::new();
        for (i, p) in pts.iter().enumerate() {
            let [x, y] = frame.to_px(*p);
            if i == 0 {
                pb.move_to(x, y);
            } else {
                pb.line_to(x, y);
            }
        }
        if pts.len() == 1 {
            // A dot: a zero-length stroke still gets its round caps.
            let [x, y] = frame.to_px(pts[0]);
            pb.line_to(x + 1e-3, y);
        }
        if close {
            pb.close();
        }
        pb.finish()
    };
    match prim {
        Prim::Fill { rings } => {
            let mut pb = PathBuilder::new();
            for r in rings.iter().filter(|r| r.len() >= 3) {
                for (i, p) in r.iter().enumerate() {
                    let [x, y] = frame.to_px(*p);
                    if i == 0 {
                        pb.move_to(x, y);
                    } else {
                        pb.line_to(x, y);
                    }
                }
                pb.close();
            }
            pb.finish().map(Shape::Fill).into_iter().collect()
        }
        Prim::Stroke {
            points,
            width,
            closed,
        } => poly(points, *closed)
            .map(|p| Shape::Stroke(p, width * s))
            .into_iter()
            .collect(),
        Prim::Circle {
            center,
            radius,
            width,
        } => {
            let [x, y] = frame.to_px(*center);
            let Some(p) = PathBuilder::from_circle(x, y, (radius * s).max(1e-3)) else {
                return Vec::new();
            };
            if *width > 0.0 {
                vec![Shape::Stroke(p, width * s)]
            } else {
                vec![Shape::Fill(p)]
            }
        }
        Prim::Text { .. } => prim
            .stroke_text()
            .map(|t| {
                t.strokes
                    .iter()
                    .filter_map(|r| poly(r, false))
                    .map(|p| Shape::Stroke(p, t.pen * s))
                    .collect()
            })
            .unwrap_or_default(),
        Prim::Image { .. } => Vec::new(),
    }
}

/// Paints `shape` in `color` with the source blend (it replaces what is there).
pub(crate) fn paint(pixmap: &mut Pixmap, shape: &Shape, color: Color, anti_alias: bool) {
    let mut paint = Paint {
        anti_alias,
        blend_mode: if anti_alias {
            BlendMode::SourceOver
        } else {
            BlendMode::Source
        },
        ..Paint::default()
    };
    paint.set_color(color);
    match shape {
        Shape::Fill(p) => {
            pixmap.fill_path(p, &paint, FillRule::EvenOdd, Transform::identity(), None);
        }
        Shape::Stroke(p, w) => {
            let stroke = Stroke {
                // Thinner than a pixel would drop out without anti-aliasing.
                width: if anti_alias { w.max(0.5) } else { w.max(1.0) },
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            };
            pixmap.stroke_path(p, &paint, &stroke, Transform::identity(), None);
        }
    }
}

fn new_pixmap(frame: &Frame) -> Pixmap {
    Pixmap::new(frame.width, frame.height).expect("frames have at least one pixel")
}

/// Rasterises `items` without anti-aliasing: `keep` items set their pixels, clear items
/// (removed copper, knockout glyphs) unset what earlier items set, other items are skipped.
pub(crate) fn mask_items<'a>(
    frame: &Frame,
    items: impl IntoIterator<Item = &'a Item>,
    keep: impl Fn(&Item) -> bool,
) -> Mask {
    let mut pm = new_pixmap(frame);
    for it in items {
        let color = if it.clear {
            Color::TRANSPARENT
        } else if keep(it) {
            Color::WHITE
        } else {
            continue;
        };
        for s in shapes(&it.prim, frame) {
            paint(&mut pm, &s, color, false);
        }
    }
    Mask {
        width: frame.width,
        height: frame.height,
        bits: pm.pixels().iter().map(|p| p.alpha() > 0).collect(),
    }
}

/// The drawing every capture and check of a frame is made from: all layers, seen from
/// `side`.
pub(crate) struct BoardDrawing {
    pub drawing: Drawing,
    pub spans: Vec<LayerSpan>,
}

pub(crate) fn drawing(board: &Board, side: Side) -> BoardDrawing {
    let (drawing, spans) = board_drawing_with_drill_spans(
        board,
        &BoardOptions {
            side,
            ..BoardOptions::default()
        },
    );
    BoardDrawing { drawing, spans }
}

/// The drawing layer of `layer`, if the board has anything on it.
pub(crate) fn draw_layer(d: &Drawing, layer: Layer) -> Option<&DrawLayer> {
    d.layer(&layer.key())
}

/// Coverage of `layer` on `frame`. With `nets`, only copper of those nets counts (plus,
/// with `kinds`, only those kinds of objects); removed copper, antipads and drill holes are
/// always cut out of copper. Works on every layer: copper, silkscreen, mask, paste, courtyard, fabrication,
/// outline and the drill holes (`Layer::Drill` draws every hole).
pub fn layer_mask(
    board: &Board,
    frame: &Frame,
    layer: Layer,
    nets: Option<&BTreeSet<usize>>,
    kinds: Option<&[ItemKind]>,
) -> Mask {
    layer_mask_in(&drawing(board, Side::Top), frame, layer, nets, kinds)
}

pub(crate) fn layer_mask_in(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    nets: Option<&BTreeSet<usize>>,
    kinds: Option<&[ItemKind]>,
) -> Mask {
    let pm = layer_pixels(d, frame, layer, kinds, |it| {
        nets.is_none_or(|n| it.net.is_some_and(|x| n.contains(&x)))
            .then_some(Color::WHITE)
    });
    Mask {
        width: frame.width,
        height: frame.height,
        bits: pm.pixels().iter().map(|p| p.alpha() > 0).collect(),
    }
}

/// [`layer_mask_in`] without cutting the drill holes: pads and vias as whole lands.
pub(crate) fn lands_in(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    nets: Option<&BTreeSet<usize>>,
    kinds: Option<&[ItemKind]>,
) -> Mask {
    match draw_layer(&d.drawing, layer) {
        Some(l) => mask_items(frame, &l.items, |it| {
            !not_copper(it)
                && nets.is_none_or(|n| it.net.is_some_and(|x| n.contains(&x)))
                && kinds.is_none_or(|k| k.contains(&ItemKind::of(it)))
        }),
        None => Mask::new(frame),
    }
}

/// Apply clear polarity in paint order, then drill only the foils crossed by each
/// bore. Masks and net ids share this pass so they describe the same copper.
fn layer_pixels(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    kinds: Option<&[ItemKind]>,
    ink: impl Fn(&Item) -> Option<Color>,
) -> Pixmap {
    let mut pm = new_pixmap(frame);
    let mut draw = |it: &Item, color| {
        for s in shapes(&it.prim, frame) {
            paint(&mut pm, &s, color, false);
        }
    };
    if let Some(l) = draw_layer(&d.drawing, layer) {
        for it in &l.items {
            if it.clear {
                draw(it, Color::TRANSPARENT);
            } else if !not_copper(it)
                && kinds.is_none_or(|k| k.contains(&ItemKind::of(it)))
                && let Some(color) = ink(it)
            {
                draw(it, color);
            }
        }
    }
    if (layer.is_copper() || layer == Layer::Drill)
        && let Some(holes) = d.drawing.layer("holes")
    {
        for (it, span) in holes.items.iter().zip(&d.spans) {
            if layer == Layer::Drill {
                draw(it, Color::WHITE);
            } else if span.contains(layer) {
                draw(it, Color::TRANSPARENT);
            }
        }
    }
    pm
}

/// The net on each pixel of copper `layer`, with only `kinds` of objects (all by default).
/// Drilled pixels have no copper.
pub fn net_map(board: &Board, frame: &Frame, layer: Layer, kinds: Option<&[ItemKind]>) -> NetMap {
    net_map_in(&drawing(board, Side::Top), frame, layer, kinds)
}

pub(crate) fn net_map_in(
    d: &BoardDrawing,
    frame: &Frame,
    layer: Layer,
    kinds: Option<&[ItemKind]>,
) -> NetMap {
    let pm = layer_pixels(d, frame, layer, kinds, |it| {
        let id = it
            .net
            .filter(|&n| n < NetMap::NO_NET as usize - 1)
            .map_or(NetMap::NO_NET, |n| n as u32 + 1);
        Some(Color::from_rgba8(
            (id >> 16) as u8,
            (id >> 8) as u8,
            id as u8,
            255,
        ))
    });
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

/// The board itself: inside the outline, less cut-outs. Empty without an outline.
pub fn board_mask(board: &Board, frame: &Frame) -> Mask {
    let mut pm = new_pixmap(frame);
    for rings in board_area(board) {
        for s in shapes(&Prim::Fill { rings }, frame) {
            // Shapes are disjoint, so drawing over is a union.
            let mut p = Paint {
                anti_alias: false,
                ..Paint::default()
            };
            p.set_color(Color::WHITE);
            if let Shape::Fill(path) = s {
                pm.fill_path(&path, &p, FillRule::EvenOdd, Transform::identity(), None);
            }
        }
    }
    Mask {
        width: frame.width,
        height: frame.height,
        bits: pm.pixels().iter().map(|p| p.alpha() > 0).collect(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ecad_draw::Bounds;
    use ecad_model::board::{Net, Track, Zone};
    use ecad_model::geometry::{Contour, Point, Polygon, Shape as MShape, mm};

    /// A 40 × 20 mm two-layer board: GND plane on the bottom with a 2 mm slot across it at
    /// x = 20, a 0.2 mm SIG track on top along y = 10 from x = 5 to 35.
    pub(crate) fn slot_board() -> Board {
        let mut b = Board {
            copper_layer_count: 2,
            ..Board::default()
        };
        b.nets = vec![
            Net {
                name: "GND".into(),
                class: None,
            },
            Net {
                name: "SIG".into(),
                class: None,
            },
        ];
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
        });
        b.holes.push(Hole {
            position: Point::from_mm(12.0, 10.0),
            span: Some(LayerSpan {
                from: Layer::Copper(2),
                to: Layer::Copper(1),
            }),
            drill,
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
        let d = drawing(&fenced, Side::Top);
        let top = draw_layer(&d.drawing, Layer::TOP_COPPER).unwrap();
        assert!(top.items.iter().any(|it| it.keepout), "drawn as a keep-out");
        let report = edge(&fenced, &EdgeRequest::default()).unwrap();
        assert!(
            report.nets.iter().all(|n| n.net.is_some()),
            "{:?}",
            report.nets
        );
    }

    #[test]
    fn png_round_trips() {
        let f = frame_10();
        let png = Mask::new(&f).to_image().to_png().unwrap();
        assert_eq!(&png[1..4], b"PNG");
    }
}
