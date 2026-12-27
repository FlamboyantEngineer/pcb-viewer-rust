//! Copper under component courtyards and inside keep-outs.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use ecad_draw::board::zone_area;
use ecad_draw::tess::fill_prims;
use ecad_draw::{Prim, Pt, contour_pts, shape_prims, stroke_width};
use ecad_model::board::{Graphic, KeepOut};
use ecad_model::{Board, Layer, Side};

use super::axes::Points;
use super::{Canvas, NetRef, distinct};
use crate::capture::{check_choice, check_net_choice};
use crate::raster::{
    ItemKind, board_mask_in, layer_mask_in, mask_items, net_map_in, new_pixmap, paint, shape,
};
use crate::renderer::BoardRenderer;
use crate::{Error, ErrorCode, Frame, FrameSpec, Image, Limits, Mask, NetMap, Result};

/// What to check under courtyards.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct CourtyardRequest {
    /// Frame of the measurement and the picture.
    pub frame: FrameSpec,
    /// Copper layers checked. `None`: all.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::chosen_layers"))]
    pub layers: Option<Vec<Layer>>,
    /// Only these nets. `None`: all.
    pub nets: Option<BTreeSet<usize>>,
    /// Kinds of copper. `None`: tracks and vias.
    pub kinds: Option<Vec<ItemKind>>,
    /// Only these components (indices in `Board::components`). `None`: all.
    pub components: Option<Vec<usize>>,
    /// Also report nets that connect to the component's own pads (normally expected).
    pub include_own_nets: bool,
    /// Most hits returned, largest first. `0`: 50.
    pub limit: usize,
    /// Skip the picture.
    pub no_images: bool,
}

/// Copper of one net on one layer under one component's courtyard.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct CourtyardHit {
    /// Index in `Board::components`.
    pub component: usize,
    /// Its designator.
    pub designator: String,
    /// Its side.
    pub side: Side,
    /// Copper layer.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub layer: Layer,
    /// Net, `None` for copper without a net.
    pub net: Option<NetRef>,
    /// Area under the courtyard, mm².
    pub area_mm2: f32,
    /// Centroid of that area.
    pub center: Pt,
}

/// What [`courtyards`] found.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
#[non_exhaustive]
pub struct CourtyardReport {
    /// Frame.
    pub frame: Frame,
    /// Components with a courtyard that were checked.
    pub components_checked: usize,
    /// Components without a courtyard (skipped).
    pub without_courtyard: usize,
    /// Largest first.
    pub hits: Vec<CourtyardHit>,
    /// Hits before `limit`.
    pub total: usize,
    /// Checked copper dim, courtyard outlines yellow, copper found under them red.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub images: Vec<Image>,
}

#[derive(Default)]
struct Acc {
    n: usize,
    sum: [f64; 2],
}

impl Acc {
    fn add(&mut self, i: usize, w: u32) {
        self.n += 1;
        self.sum[0] += (i % w as usize) as f64 + 0.5;
        self.sum[1] += (i / w as usize) as f64 + 0.5;
    }

    fn center(&self, f: &Frame) -> Pt {
        f.to_mm([
            (self.sum[0] / self.n as f64) as f32,
            (self.sum[1] / self.n as f64) as f32,
        ])
    }
}

/// Longest side in pixels at which an outline is filled on the frame's own pixels.
const MAX_OUTLINE_PX: i64 = 8192;

/// Most pixels of the box of such an outline.
const MAX_OUTLINE_PIXELS: u64 = 4096 * 4096;

/// Longest side in pixels of the picture that a larger outline is filled on instead: 16
/// million pixels at most, and an error under 1/4000 of the outline's size.
const LARGE_OUTLINE_PX: u32 = 4096;

/// The area enclosed by `prims` (outlines or filled), on `frame`: everything the outside
/// cannot reach without crossing them. Works on the prims' bounding box only, and on a
/// coarser picture if the full outline exceeds a side or area limit.
fn enclosed(frame: &Frame, prims: &[Prim]) -> Vec<usize> {
    let mut b = ecad_draw::Bounds::EMPTY;
    for p in prims {
        b.union(&ecad_draw::Item::new(p.clone()).bounds());
    }
    if b.is_empty() {
        return Vec::new();
    }
    let c0 = frame.to_px(b.min);
    let c1 = frame.to_px(b.max);
    // The whole outline, even where it reaches past the frame, so that the outside is
    // found from a border that really is outside.
    let i0 = (c0[0].min(c1[0]).floor() as i64).saturating_sub(2);
    let i1 = (c0[0].max(c1[0]).ceil() as i64).saturating_add(2);
    let j0 = (c0[1].min(c1[1]).floor() as i64).saturating_sub(2);
    let j1 = (c0[1].max(c1[1]).ceil() as i64).saturating_add(2);
    let (fw, fh) = (i64::from(frame.width), i64::from(frame.height));
    if i1 <= 0 || j1 <= 0 || i0 >= fw || j0 >= fh {
        return Vec::new();
    }
    let index = |x: i64, y: i64| (y * fw + x) as usize;
    let (bw, bh) = (i1.saturating_sub(i0), j1.saturating_sub(j0));
    if bw > MAX_OUTLINE_PX || bh > MAX_OUTLINE_PX || (bw * bh) as u64 > MAX_OUTLINE_PIXELS {
        // The part in view alone would not do: its border may lie inside the outline.
        let [w, h] = b.size();
        let area = b.expand(w.max(h) * 4.0 / LARGE_OUTLINE_PX as f32);
        let Ok(coarse) = Frame::fit(area, LARGE_OUTLINE_PX, LARGE_OUTLINE_PX) else {
            return Vec::new();
        };
        let inside = not_outside(&coarse, prims);
        let mut out = Vec::new();
        for y in j0.max(0)..j1.min(fh) {
            for x in i0.max(0)..i1.min(fw) {
                if inside.at(&coarse, frame.pixel_center(x as u32, y as u32)) {
                    out.push(index(x, y));
                }
            }
        }
        return out;
    }
    let sub = frame.sub(i0, j0, bw as u32, bh as u32);
    not_outside(&sub, prims)
        .bits
        .iter()
        .enumerate()
        .filter(|(_, inside)| **inside)
        .filter_map(|(i, _)| {
            let i = i as i64;
            let (x, y) = (i0 + i % bw, j0 + i / bw);
            (x >= 0 && y >= 0 && x < fw && y < fh).then(|| index(x, y))
        })
        .collect()
}

/// The pixels of `frame` that its border cannot reach without crossing `prims`.
fn not_outside(frame: &Frame, prims: &[Prim]) -> Mask {
    let mut inside = Mask::new(frame);
    let Some(mut pm) = new_pixmap(frame) else {
        return inside;
    };
    for p in prims {
        if let Some(s) = shape(p, frame) {
            paint(&mut pm, &s, tiny_skia::Color::WHITE, false);
        }
    }
    let (w, h) = (frame.width as usize, frame.height as usize);
    // Mark outside pixels when queued, so a broad open area keeps just its frontier.
    inside.bits.fill(true);
    let mut frontier = VecDeque::new();
    let mut visit = |i: usize, queue: &mut VecDeque<usize>| {
        if inside.bits[i] && pm.pixels()[i].alpha() == 0 {
            inside.bits[i] = false;
            queue.push_back(i);
        }
    };
    for x in 0..w {
        visit(x, &mut frontier);
        visit((h - 1) * w + x, &mut frontier);
    }
    for y in 0..h {
        visit(y * w, &mut frontier);
        visit(y * w + w - 1, &mut frontier);
    }
    while let Some(i) = frontier.pop_front() {
        let (x, y) = (i % w, i / w);
        if x > 0 {
            visit(i - 1, &mut frontier);
        }
        if x + 1 < w {
            visit(i + 1, &mut frontier);
        }
        if y > 0 {
            visit(i - w, &mut frontier);
        }
        if y + 1 < h {
            visit(i + w, &mut frontier);
        }
    }
    inside
}

/// The pixels of `frame` that `prims` cover, as indices into the frame. Rasterises only
/// the prims' bounding box, so the work follows the size of the prims, not of the frame.
fn covered_pixels(frame: &Frame, prims: &[Prim]) -> Vec<usize> {
    let items: Vec<ecad_draw::Item> = prims.iter().cloned().map(ecad_draw::Item::new).collect();
    let mut b = ecad_draw::Bounds::EMPTY;
    for it in &items {
        b.union(&it.bounds());
    }
    if b.is_empty() {
        return Vec::new();
    }
    let c0 = frame.to_px(b.min);
    let c1 = frame.to_px(b.max);
    let (fw, fh) = (i64::from(frame.width), i64::from(frame.height));
    // One pixel of slack each side; the sub-frame shares the frame's pixel grid.
    let i0 = (c0[0].min(c1[0]).floor() as i64).saturating_sub(1).max(0);
    let i1 = (c0[0].max(c1[0]).ceil() as i64).saturating_add(1).min(fw);
    let j0 = (c0[1].min(c1[1]).floor() as i64).saturating_sub(1).max(0);
    let j1 = (c0[1].max(c1[1]).ceil() as i64).saturating_add(1).min(fh);
    if i0 >= i1 || j0 >= j1 {
        return Vec::new();
    }
    let sub = frame.sub(i0, j0, (i1 - i0) as u32, (j1 - j0) as u32);
    let w = i64::from(sub.width);
    mask_items(&sub, &items, |_| true)
        .bits
        .iter()
        .enumerate()
        .filter(|(_, set)| **set)
        .map(|(k, _)| {
            let k = k as i64;
            ((j0 + k / w) * fw + i0 + k % w) as usize
        })
        .collect()
}

#[cfg(test)]
thread_local! {
    /// Keep-out pixels tested against copper by [`keepouts`] on this thread.
    static VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Graphics looked at by [`courtyards`] on this thread.
    static GRAPHICS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The courtyard artwork and the nets of each part, found in one pass over the board.
fn parts(board: &Board) -> HashMap<usize, (Vec<&Graphic>, BTreeSet<usize>)> {
    let mut out: HashMap<usize, (Vec<&Graphic>, BTreeSet<usize>)> = HashMap::new();
    for g in &board.graphics {
        #[cfg(test)]
        GRAPHICS.with(|v| v.set(v.get() + 1));
        if let Some(part) = g.component
            && matches!(g.layer, Layer::Courtyard(_))
        {
            out.entry(part).or_default().0.push(g);
        }
    }
    for p in &board.pads {
        if let (Some(part), Some(net)) = (p.component, p.net) {
            out.entry(part).or_default().1.insert(net);
        }
    }
    out
}

/// The maps and the optional single picture share the pixel limit. The maps are no pictures, so
/// they do not count against the limit on the number of those.
fn check_map_count(limits: &Limits, frame: &Frame, maps: usize, no_images: bool) -> Result<()> {
    limits.check(frame, maps + usize::from(!no_images), false)
}

/// Finds copper (tracks and vias by default) of other nets under each component's
/// courtyard, on every copper layer: traces under a crystal, an inductor, a connector.
///
/// # Errors
///
/// Fails on an unknown net or part, an empty list (`invalid_request`), a frame that cannot be
/// made, or more than [`Limits::total_pixels`] across the layer maps
/// and the picture.
pub fn courtyards(board: &Board, request: &CourtyardRequest) -> Result<CourtyardReport> {
    courtyards_in(&BoardRenderer::new(board), request)
}

pub(super) fn courtyards_in(
    on: &BoardRenderer<'_>,
    request: &CourtyardRequest,
) -> Result<CourtyardReport> {
    let board = on.board;
    check_net_choice(board, "nets", request.nets.as_ref())?;
    check_choice("layers", request.layers.as_deref())?;
    check_choice("kinds", request.kinds.as_deref())?;
    check_choice("components", request.components.as_deref())?;
    let parts_asked = request.components.iter().flatten();
    if let Some(i) = parts_asked.copied().find(|i| *i >= board.components.len()) {
        return Err(Error::unknown(
            ErrorCode::UnknownComponent,
            "part",
            "components",
            i,
        ));
    }
    let frame = on.frame(&request.frame)?;
    let kinds = request
        .kinds
        .clone()
        .unwrap_or_else(|| vec![ItemKind::Track, ItemKind::Via]);
    let layers = distinct(
        request
            .layers
            .clone()
            .unwrap_or_else(|| board.copper_layers()),
    );
    check_map_count(&on.limits, &frame, layers.len(), request.no_images)?;
    let d = on.layers();
    let maps: Vec<(Layer, NetMap)> = layers
        .iter()
        .map(|&l| (l, net_map_in(d, &frame, l, Some(&kinds))))
        .collect();
    let mut picture = (!request.no_images).then(|| (Vec::new(), Mask::new(&frame)));
    let mut acc: BTreeMap<(usize, Layer, Option<usize>), Acc> = BTreeMap::new();
    let (mut checked, mut without) = (0, 0);
    let mut parts = parts(board);
    for (ci, comp) in board.components.iter().enumerate() {
        if request
            .components
            .as_ref()
            .is_some_and(|c| !c.contains(&ci))
        {
            continue;
        }
        let (artwork, own) = parts.remove(&ci).unwrap_or_default();
        let prims: Vec<Prim> = artwork
            .into_iter()
            .filter(|g| g.layer == Layer::Courtyard(comp.side))
            .flat_map(|g| shape_prims(&g.shape, stroke_width(g.stroke.width), g.filled))
            .collect();
        if prims.is_empty() {
            without += 1;
            continue;
        }
        checked += 1;
        let inside = enclosed(&frame, &prims);
        if let Some((outlines, _)) = &mut picture {
            outlines.extend(prims);
        }
        for (l, map) in &maps {
            for &i in &inside {
                let Some(net) = map.net(i) else { continue };
                if net.is_some_and(|n| own.contains(&n)) && !request.include_own_nets {
                    continue;
                }
                if let Some(ns) = &request.nets
                    && !net.is_some_and(|n| ns.contains(&n))
                {
                    continue;
                }
                if let Some((_, hit)) = &mut picture {
                    hit.bits[i] = true;
                }
                acc.entry((ci, *l, net)).or_default().add(i, frame.width);
            }
        }
    }
    let mut hits: Vec<CourtyardHit> = acc
        .into_iter()
        .map(|((ci, layer, net), a)| CourtyardHit {
            component: ci,
            designator: board.components[ci].designator.clone(),
            side: board.components[ci].side,
            layer,
            net: net.map(|n| NetRef::of(board, n)),
            area_mm2: a.n as f32 * frame.pixel_area(),
            center: a.center(&frame),
        })
        .collect();
    hits.sort_by(|a, b| {
        b.area_mm2
            .total_cmp(&a.area_mm2)
            .then_with(|| a.designator.cmp(&b.designator))
    });
    let total = hits.len();
    hits.truncate(if request.limit == 0 {
        50
    } else {
        request.limit
    });
    let mut images = Vec::new();
    if let Some((outlines, hit)) = picture {
        let mut c = Canvas::new(&frame, on.colors.background);
        c.mask(&board_mask_in(board, &frame), on.colors.board);
        for (_, m) in maps {
            c.mask(&m.copper(), on.colors.other_copper);
        }
        c.mask(&hit, on.colors.hit);
        for p in &outlines {
            c.prim(p, on.colors.outline);
        }
        images.push(c.finish());
    }
    Ok(CourtyardReport {
        frame,
        components_checked: checked,
        without_courtyard: without,
        hits,
        total,
        images,
    }
    .in_axes_of(&frame))
}

/// A keep-out: its zone, its graphic, its layer, what it forbids and its area.
type Rule = (Option<usize>, Option<usize>, Layer, KeepOut, Vec<Prim>);

/// Where a keep-out hit is counted: zone, graphic, layer, kind, net.
type HitKey = (Option<usize>, Option<usize>, Layer, ItemKind, Option<usize>);

/// A rule on a non-copper layer applies to every foil.
fn forbidden<'a>(
    copper: &'a [Layer],
    layer: &'a Layer,
    rule: KeepOut,
) -> impl Iterator<Item = (Layer, ItemKind)> + 'a {
    let layers = if layer.is_copper() {
        std::slice::from_ref(layer)
    } else {
        copper
    };
    let kinds = [
        (rule.tracks, ItemKind::Track),
        (rule.vias, ItemKind::Via),
        (rule.pads, ItemKind::Pad),
        (rule.pours, ItemKind::Zone),
    ];
    layers.iter().flat_map(move |&l| {
        kinds
            .into_iter()
            .filter_map(move |(on, kind)| on.then_some((l, kind)))
    })
}

/// What to check in keep-outs.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct KeepoutRequest {
    /// Frame of the measurement and the picture.
    pub frame: FrameSpec,
    /// Most hits returned, largest first. `0`: 50.
    pub limit: usize,
    /// Skip the picture.
    pub no_images: bool,
}

/// Copper a keep-out forbids, found inside it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct KeepoutHit {
    /// Keep-out zone, by index in `Board::zones`.
    pub zone: Option<usize>,
    /// Keep-out graphic, by index in `Board::graphics`.
    pub graphic: Option<usize>,
    /// Copper layer.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub layer: Layer,
    /// What kind of copper.
    pub kind: ItemKind,
    /// Net, `None` for copper without a net.
    pub net: Option<NetRef>,
    /// Area inside the keep-out, mm².
    pub area_mm2: f32,
    /// Centroid of that area.
    pub center: Pt,
}

/// What [`keepouts`] found.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
#[non_exhaustive]
pub struct KeepoutReport {
    /// Frame.
    pub frame: Frame,
    /// Keep-outs checked.
    pub keepouts: usize,
    /// Largest first.
    pub hits: Vec<KeepoutHit>,
    /// Hits before `limit`.
    pub total: usize,
    /// Keep-out areas outlined yellow, copper dim, forbidden copper inside red.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub images: Vec<Image>,
}

/// Finds the copper each keep-out forbids (tracks, vias, pads, pours, as it says) inside
/// it. A keep-out on a non-copper layer applies to every copper layer.
///
/// # Errors
///
/// Fails on a frame that cannot be made, or more than [`Limits::total_pixels`]
/// across the distinct maps of forbidden copper and the picture.
pub fn keepouts(board: &Board, request: &KeepoutRequest) -> Result<KeepoutReport> {
    keepouts_in(&BoardRenderer::new(board), request)
}

pub(super) fn keepouts_in(
    on: &BoardRenderer<'_>,
    request: &KeepoutRequest,
) -> Result<KeepoutReport> {
    let board = on.board;
    let frame = on.frame(&request.frame)?;
    let copper = board.copper_layers();
    let mut rules: Vec<Rule> = Vec::new();
    for (i, z) in board.zones.iter().enumerate() {
        if let Some(k) = z.keepout {
            let rings: Vec<Vec<Pt>> = zone_area(z).map(contour_pts).collect();
            rules.push((Some(i), None, z.layer, k, fill_prims(rings)));
        }
    }
    for (i, g) in board.graphics.iter().enumerate() {
        if let Some(k) = g.keepout {
            let prims = shape_prims(&g.shape, stroke_width(g.stroke.width), true);
            rules.push((None, Some(i), g.layer, k, prims));
        }
    }
    // Many rules share a single map. Charge each layer and kind once, before drawing.
    let planes: BTreeSet<_> = rules
        .iter()
        .flat_map(|(_, _, layer, rule, _)| forbidden(&copper, layer, *rule))
        .collect();
    check_map_count(&on.limits, &frame, planes.len(), request.no_images)?;
    let d = on.layers();
    let mut maps: HashMap<(Layer, ItemKind), NetMap> = HashMap::new();
    let mut acc: BTreeMap<HitKey, Acc> = BTreeMap::new();
    let mut masks = (!request.no_images).then(|| (Mask::new(&frame), Mask::new(&frame)));
    for (zone, graphic, layer, k, prims) in &rules {
        let area = covered_pixels(&frame, prims);
        if let Some((areas, _)) = &mut masks {
            for &i in &area {
                areas.bits[i] = true;
            }
        }
        for (l, kind) in forbidden(&copper, layer, *k) {
            let map = maps
                .entry((l, kind))
                .or_insert_with(|| net_map_in(d, &frame, l, Some(&[kind])));
            #[cfg(test)]
            VISITED.with(|v| v.set(v.get() + area.len()));
            for &i in &area {
                let Some(net) = map.net(i) else { continue };
                if let Some((_, hit)) = &mut masks {
                    hit.bits[i] = true;
                }
                acc.entry((*zone, *graphic, l, kind, net))
                    .or_default()
                    .add(i, frame.width);
            }
        }
    }
    // The picture needs all copper, so release the filtered maps before rendering it.
    drop(maps);
    let mut hits: Vec<KeepoutHit> = acc
        .into_iter()
        .map(|((zone, graphic, layer, kind, net), a)| KeepoutHit {
            zone,
            graphic,
            layer,
            kind,
            net: net.map(|n| NetRef::of(board, n)),
            area_mm2: a.n as f32 * frame.pixel_area(),
            center: a.center(&frame),
        })
        .collect();
    hits.sort_by(|a, b| b.area_mm2.total_cmp(&a.area_mm2));
    let total = hits.len();
    hits.truncate(if request.limit == 0 {
        50
    } else {
        request.limit
    });
    let mut images = Vec::new();
    if let Some((areas, hit)) = masks {
        let mut c = Canvas::new(&frame, on.colors.background);
        c.mask(&board_mask_in(board, &frame), on.colors.board);
        for l in &copper {
            c.mask(
                &layer_mask_in(d, &frame, *l, None, None),
                on.colors.other_copper,
            );
        }
        c.mask(&areas, on.colors.keepout);
        c.mask(&hit, on.colors.hit);
        for (_, _, _, _, prims) in &rules {
            for p in prims {
                if let Prim::Fill { rings } = p {
                    for r in rings {
                        c.prim(
                            &Prim::Stroke {
                                points: r.clone(),
                                width: 1.5 * frame.mm_per_px(),
                                closed: true,
                            },
                            on.colors.outline,
                        );
                    }
                }
            }
        }
        images.push(c.finish());
    }
    Ok(KeepoutReport {
        frame,
        keepouts: rules.len(),
        hits,
        total,
        images,
    }
    .in_axes_of(&frame))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net_map;
    use crate::raster::tests::slot_board;
    use ecad_model::board::{Component, Zone};
    use ecad_model::geometry::{Contour, Point, Shape, Stroke, mm};

    fn frame() -> FrameSpec {
        FrameSpec {
            px_per_mm: Some(20.0),
            max_width: 2000,
            max_height: 2000,
            ..FrameSpec::default()
        }
    }

    #[test]
    fn a_report_picture_uses_one_of_four_full_size_planes() {
        let limits = Limits::default();
        let frame = Frame::fit(
            ecad_draw::Bounds {
                min: [0.0, 0.0],
                max: [16.0, 16.0],
            },
            4096,
            4096,
        )
        .unwrap();
        assert_eq!(frame.len() as u64 * 4, limits.total_pixels);
        assert!(check_map_count(&limits, &crate::raster::tests::frame_10(), 8, false).is_ok());
        assert!(check_map_count(&limits, &frame, 4, true).is_ok());
        assert!(check_map_count(&limits, &frame, 3, false).is_ok());
        assert_eq!(
            check_map_count(&limits, &frame, 4, false).unwrap_err().code,
            "image_too_large"
        );
    }

    #[test]
    fn coarse_fill_uses_walls_beyond_the_window() {
        let frame = crate::raster::tests::frame_10();
        // At 10 px/mm both ends of this 10,000 px outline are off screen.
        for closed in [true, false] {
            let outline = Prim::Stroke {
                points: vec![[-500.0, 5.0], [500.0, 5.0], [500.0, 15.0], [-500.0, 15.0]],
                width: 0.8,
                closed,
            };
            let pixels = enclosed(&frame, &[outline]);
            for x in [0, frame.width - 1] {
                assert_eq!(pixels.contains(&((100 * frame.width + x) as usize)), closed);
                assert!(!pixels.contains(&((10 * frame.width + x) as usize)));
            }
        }
    }

    #[test]
    fn courtyard_fill_stops_at_closed_walls_and_flows_through_gaps() {
        let frame = crate::raster::tests::frame_10();
        let outline = |closed| Prim::Stroke {
            points: vec![[5.0, 5.0], [15.0, 5.0], [15.0, 15.0], [5.0, 15.0]],
            width: 0.4,
            closed,
        };
        for closed in [true, false] {
            let mask = not_outside(&frame, &[outline(closed)]);
            assert_eq!(mask.at(&frame, [10.0, 10.0]), closed);
            assert!(mask.at(&frame, [10.0, 5.0]));
            assert!(!mask.at(&frame, [4.0, 10.0]));
        }
    }

    #[test]
    fn track_under_a_courtyard() {
        let mut b = slot_board();
        b.components.push(Component {
            designator: "Y1".into(),
            side: Side::Top,
            ..Component::default()
        });
        // A 4 × 4 mm courtyard of lines around (12, 10): SIG passes through 4 mm of it.
        let corners = [(10.0, 8.0), (14.0, 8.0), (14.0, 12.0), (10.0, 12.0)];
        for k in 0..4 {
            let (a, c) = (corners[k], corners[(k + 1) % 4]);
            b.graphics.push(Graphic {
                layer: Layer::Courtyard(Side::Top),
                shape: Shape::Line {
                    start: Point::from_mm(a.0, a.1),
                    end: Point::from_mm(c.0, c.1),
                },
                stroke: Stroke {
                    width: mm(0.05),
                    ..Stroke::default()
                },
                filled: false,
                component: Some(0),
                net: None,
                clear: false,
                keepout: None,
                id: None,
            });
        }
        let mut request = CourtyardRequest {
            frame: frame(),
            ..CourtyardRequest::default()
        };
        let mut r = courtyards(&b, &request).unwrap();
        assert_eq!((r.components_checked, r.without_courtyard), (1, 0));
        assert_eq!(r.hits.len(), 1, "{:?}", r.hits);
        let h = &r.hits[0];
        assert_eq!((h.designator.as_str(), h.layer), ("Y1", Layer::TOP_COPPER));
        assert_eq!(h.net.as_ref().unwrap().name, "SIG");
        assert!((h.area_mm2 - 0.8).abs() < 0.1, "{h:?}");
        assert!((h.center[0] - 12.0).abs() < 0.1);
        assert_eq!(r.images.len(), 1);
        r.images.clear();
        request.no_images = true;
        assert_eq!(courtyards(&b, &request).unwrap(), r);
    }

    #[test]
    fn track_in_a_keepout() {
        let mut b = slot_board();
        let c = Contour::rect(Point::from_mm(30.0, 9.0), Point::from_mm(32.0, 11.0));
        b.zones.push(Zone {
            layer: Layer::TOP_COPPER,
            net: None,
            outline: c,
            holes: Vec::new(),
            fill: Vec::new(),
            priority: 0,
            keepout: Some(KeepOut {
                tracks: true,
                ..KeepOut::NONE
            }),
            component: None,
            name: None,
            id: None,
            settings: None,
        });
        let mut request = KeepoutRequest {
            frame: frame(),
            ..KeepoutRequest::default()
        };
        let mut r = keepouts(&b, &request).unwrap();
        assert_eq!(r.keepouts, 1);
        assert_eq!(r.hits.len(), 1, "{:?}", r.hits);
        let h = &r.hits[0];
        assert_eq!((h.zone, h.kind), (Some(2), ItemKind::Track));
        assert!((h.area_mm2 - 0.4).abs() < 0.05, "{h:?}");
        // The keep-out's own outline is not copper.
        let pours = net_map(&b, &r.frame, Layer::TOP_COPPER, Some(&[ItemKind::Zone]));
        assert!(pours.ids.iter().all(|i| *i == 0));
        assert_eq!(r.images.len(), 1);
        r.images.clear();
        request.no_images = true;
        assert_eq!(keepouts(&b, &request).unwrap(), r);
    }

    /// PV-RAST-3.5: the artwork of a board is read once, not once for each part.
    #[test]
    fn courtyards_cost_follows_the_artwork() {
        let mut b = slot_board();
        for i in 0..20_u32 {
            let x = 1.0 + f64::from(i) * 1.9;
            b.components.push(Component {
                designator: format!("R{i}"),
                ..Component::default()
            });
            b.graphics.push(Graphic {
                layer: Layer::Courtyard(Side::Top),
                shape: Shape::Rect {
                    min: Point::from_mm(x, 9.0),
                    max: Point::from_mm(x + 1.0, 11.0),
                    corner_radius: 0,
                },
                stroke: Stroke::default(),
                filled: false,
                component: Some(i as usize),
                net: None,
                clear: false,
                keepout: None,
                id: None,
            });
        }
        let request = CourtyardRequest {
            no_images: true,
            ..CourtyardRequest::default()
        };
        GRAPHICS.set(0);
        let r = courtyards(&b, &request).unwrap();
        assert_eq!(r.components_checked, 20);
        assert!(r.hits.len() > 10, "{:?}", r.hits);
        assert_eq!(GRAPHICS.get(), b.graphics.len());
    }

    #[test]
    fn keepouts_cost_follows_rule_area() {
        use ecad_model::board::Track;
        let mut b = slot_board();
        b.copper_layer_count = 4;
        // A track on every layer through the fence, so that the result is not empty.
        for layer in b.copper_layers() {
            let mut t: Track = b.tracks[0].clone();
            t.layer = layer;
            b.tracks.push(t);
        }
        // 400 short keep-out lines, 0.5 mm long, on the keep-out layer: all copper layers.
        let fence = |b: &mut Board, n: usize| {
            for k in 0..n {
                let x = 2.0 + (k % 40) as f64 * 0.9;
                let y = 2.0 + (k / 40) as f64 * 1.6;
                b.graphics.push(Graphic {
                    layer: Layer::KeepOut,
                    shape: Shape::Line {
                        start: Point::from_mm(x, y),
                        end: Point::from_mm(x + 0.5, y),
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
            }
        };
        fence(&mut b, 400);
        let request = KeepoutRequest {
            frame: frame(),
            no_images: true,
            ..KeepoutRequest::default()
        };
        VISITED.with(|v| v.set(0));
        let r = keepouts(&b, &request).unwrap();
        let visited = VISITED.with(std::cell::Cell::get);
        assert_eq!(r.keepouts, 400);
        // The fences on the track row (y = 10) cross it on every layer.
        assert!(r.total > 0, "{r:?}");
        // Each rule covers about 0.7 × 0.2 mm (56 px at 20 px/mm), tested on 4 layers for
        // 4 kinds; the whole frame would be 880 × 480 px per test.
        let per_rule = 0.7 * 0.2 * 400.0;
        let bound = (400.0 * 16.0 * per_rule * 2.0) as usize;
        assert!(visited <= bound, "{visited} pixels visited, bound {bound}");
    }
}
