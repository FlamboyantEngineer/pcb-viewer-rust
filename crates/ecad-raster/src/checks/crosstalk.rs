//! Copper of different nets stacked over each other on neighbouring layers.

use std::collections::{BTreeSet, HashMap};

use ecad_draw::{Item, Pt};
use ecad_model::{Board, Layer};

use super::axes::Points;
use super::{Canvas, NetRef, not_checked, palette};
use crate::capture::{check_choice, check_length, check_net_choice};
use crate::frame::check_count;
use crate::raster::{ItemKind, is_run, net_map_of, nets_on};
use crate::renderer::BoardRenderer;
use crate::{Error, Frame, FrameSpec, Image, Mask, NetMap, Result, board_mask, copper_stack};

/// Largest coupling distance, in pixels of the frame.
pub const MAX_DISTANCE_PX: f32 = 32.0;

/// What to check.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct CrosstalkRequest {
    /// Frame of the measurement and the pictures.
    pub frame: FrameSpec,
    /// Check the neighbouring layer pairs that include one of these. `None`: every pair of
    /// neighbouring copper layers.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::chosen_layers"))]
    pub layers: Option<Vec<Layer>>,
    /// Only pairs where one side is one of these nets. `None`: all nets.
    pub nets: Option<BTreeSet<usize>>,
    /// Kinds of copper compared. `None`: tracks, and lines with a net that a file without tracks
    /// draws for them (broadside coupling of traces; planes would overlap everything).
    pub kinds: Option<Vec<ItemKind>>,
    /// Also count copper that is this close sideways, not only straight over, millimetres.
    /// At most 32 pixels of the frame.
    pub distance_mm: f32,
    /// Most pairs returned, largest first. `0`: 50.
    pub limit: usize,
    /// Skip the pictures.
    pub no_images: bool,
}

/// Two nets that overlap on neighbouring layers.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct CrosstalkPair {
    /// Upper layer.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub layer_a: Layer,
    /// Lower layer.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub layer_b: Layer,
    /// Net on the upper layer.
    pub net_a: NetRef,
    /// Net on the lower layer.
    pub net_b: NetRef,
    /// Area of the lower net's copper over or within `distance_mm` of the upper net's.
    pub overlap_mm2: f32,
    /// Where they overlap, board millimetres.
    pub bounds: [Pt; 2],
    /// Centroid of the overlap.
    pub center: Pt,
}

/// One checked layer pair.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct CheckedPair {
    /// Upper layer.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub layer_a: Layer,
    /// Lower layer.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub layer_b: Layer,
    /// Index of its picture.
    pub image: Option<usize>,
}

/// What [`crosstalk`] found.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct CrosstalkReport {
    /// Frame.
    pub frame: Frame,
    /// The layer pairs checked.
    pub layer_pairs: Vec<CheckedPair>,
    /// The nets that were asked for and of which nothing was compared, for want of copper of the
    /// compared kinds on a checked layer in the frame. When no net was asked for, those with
    /// other copper than pads and vias on the layers.
    #[cfg_attr(feature = "serde", serde(default))]
    pub not_checked: Vec<NetRef>,
    /// Largest overlap first.
    pub pairs: Vec<CrosstalkPair>,
    /// Pairs before `limit`.
    pub total: usize,
    /// Per layer pair: upper copper red, lower copper blue, coupled copper white.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub images: Vec<Image>,
}

#[derive(Default)]
struct Acc {
    n: usize,
    sum: [f64; 2],
    lo: [u32; 2],
    hi: [u32; 2],
}

/// The disc of `r_px` pixels, row by row: how far down (or up) a row lies and how many
/// pixels of it lie within reach to either side.
fn reach(r_px: f32) -> Vec<(isize, usize)> {
    let r = r_px.ceil() as isize;
    let inside = |dx: isize, dy: isize| ((dx * dx + dy * dy) as f32) <= r_px * r_px;
    (-r..=r)
        .filter_map(|dy| {
            let half = (0..=r).rev().find(|&dx| inside(dx, dy))?;
            Some((dy, half as usize))
        })
        .collect()
}

/// The copper of a [`NetMap`] with a net, as runs of one net along each row, so that finding
/// the nets near a pixel costs a lookup per row of the disc and not one per pixel.
struct NetRuns {
    /// First pixel, pixel after the last, and net; row after row, left to right.
    runs: Vec<(usize, usize, usize)>,
    /// Where each row starts in `runs`, and the end of the last.
    rows: Vec<usize>,
}

#[cfg(test)]
thread_local! {
    /// Rows and runs looked at by [`NetRuns::near`] on this thread.
    static VISITED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl NetRuns {
    fn new(map: &NetMap) -> NetRuns {
        let mut out = NetRuns {
            runs: Vec::new(),
            rows: vec![0],
        };
        for row in map.ids.chunks_exact((map.width as usize).max(1)) {
            let mut x = 0;
            for run in row.chunk_by(|a, b| a == b) {
                let end = x + run.len();
                if run[0] != 0 && run[0] != NetMap::NO_NET {
                    out.runs.push((x, end, run[0] as usize - 1));
                }
                x = end;
            }
            out.rows.push(out.runs.len());
        }
        out
    }

    /// Puts the nets within `reach` of pixel `(x, y)` in `near`, each once.
    fn near(&self, x: usize, y: usize, reach: &[(isize, usize)], near: &mut Vec<usize>) {
        near.clear();
        for &(dy, half) in reach {
            let Some(row) = y.checked_add_signed(dy) else {
                continue;
            };
            let (Some(&from), Some(&to)) = (self.rows.get(row), self.rows.get(row + 1)) else {
                continue;
            };
            let runs = &self.runs[from..to];
            // The first run that ends right of the reach's left end, and on from there.
            let first = runs.partition_point(|&(_, end, _)| end + half <= x);
            #[cfg(test)]
            VISITED.with(|v| v.set(v.get() + 1));
            for &(_, _, net) in runs[first..].iter().take_while(|r| r.0 <= x + half) {
                #[cfg(test)]
                VISITED.with(|v| v.set(v.get() + 1));
                if !near.contains(&net) {
                    near.push(net);
                }
            }
        }
    }
}

/// Finds copper of different nets on neighbouring layers that lies over each other (or
/// within `distance_mm` sideways).
///
/// # Errors
///
/// Fails on an unknown net, a value that cannot be used (`invalid_request`), a distance over 32
/// pixels, a frame that cannot be made, or, before anything is drawn, on more layer pairs than
/// one request may have pictures ([`MAX_IMAGES`](crate::MAX_IMAGES), not with `no_images`) or
/// pixels ([`MAX_TOTAL_PIXELS`](crate::MAX_TOTAL_PIXELS)).
pub fn crosstalk(board: &Board, request: &CrosstalkRequest) -> Result<CrosstalkReport> {
    crosstalk_in(&BoardRenderer::new(board), request)
}

/// What the colours of the pictures mean.
pub(super) const LEGEND: &str = "Upper copper red, lower copper blue, coupled copper white; when \
     nets are chosen, the copper of others dark red and dark blue";

pub(super) fn crosstalk_in(
    on: &BoardRenderer<'_>,
    request: &CrosstalkRequest,
) -> Result<CrosstalkReport> {
    let board = on.board;
    check_net_choice(board, "nets", request.nets.as_ref())?;
    check_choice("layers", request.layers.as_deref())?;
    check_choice("kinds", request.kinds.as_deref())?;
    check_length("distanceMm", Some(request.distance_mm), true)?;
    let frame = Frame::for_board(board, &request.frame)?;
    let r_px = request.distance_mm * frame.px_per_mm;
    if r_px > MAX_DISTANCE_PX {
        return Err(Error::new(
            "distance_too_large",
            format!(
                "distanceMm is {r_px:.0} px at this scale; at most {MAX_DISTANCE_PX} px. Use a smaller image or distance"
            ),
        ));
    }
    let compared = |it: &Item| match &request.kinds {
        Some(kinds) => kinds.contains(&ItemKind::of(it)),
        None => is_run(it),
    };
    let stack: Vec<Layer> = copper_stack(board).into_iter().map(|(l, _)| l).collect();
    let pairs: Vec<(Layer, Layer)> = stack
        .windows(2)
        .map(|w| (w[0], w[1]))
        .filter(|(a, b)| {
            request
                .layers
                .as_ref()
                .is_none_or(|ls| ls.contains(a) || ls.contains(b))
        })
        .collect();
    check_count(&frame, pairs.len(), !request.no_images)?;
    let d = on.layers();
    let copper = |l| net_map_of(d, &frame, l, None, compared, |_| true);
    let on_layers: Vec<Layer> = pairs.iter().flat_map(|&(a, b)| [a, b]).collect();
    let looked = nets_on(d, &frame, &on_layers, compared);
    let asked = request.nets.clone().unwrap_or_else(|| {
        let layers = request.layers.clone();
        let layers = layers.unwrap_or_else(|| board.copper_layers());
        nets_on(d, &frame, &layers, |it| {
            !matches!(ItemKind::of(it), ItemKind::Pad | ItemKind::Via)
        })
    });
    let wanted = |a: Option<usize>, b: Option<usize>| -> bool {
        match (a, b) {
            (Some(a), Some(b)) if a != b => request
                .nets
                .as_ref()
                .is_none_or(|n| n.contains(&a) || n.contains(&b)),
            _ => false,
        }
    };
    let board_area = (!request.no_images).then(|| board_mask(board, &frame));
    let reach = reach(r_px);
    let w = frame.width as usize;
    let mut found: Vec<CrosstalkPair> = Vec::new();
    let mut checked = Vec::new();
    let mut images = Vec::new();
    // Adjacent checks share the middle foil. Retain just the last map.
    let mut previous = None;
    for (la, lb) in pairs {
        let a = match previous.take() {
            Some((layer, map)) if layer == la => map,
            _ => copper(la),
        };
        let b = copper(lb);
        let mut acc: HashMap<(usize, usize), Acc> = HashMap::new();
        let mut hit = board_area.as_ref().map(|_| Mask::new(&frame));
        let upper = NetRuns::new(&a);
        let mut near: Vec<usize> = Vec::new();
        for i in 0..b.ids.len() {
            let Some(Some(nb)) = b.net(i) else { continue };
            let (x, y) = (i % w, i / w);
            upper.near(x, y, &reach, &mut near);
            for &na in &near {
                if !wanted(Some(na), Some(nb)) {
                    continue;
                }
                if let Some(ref mut hit) = hit {
                    hit.bits[i] = true;
                }
                let e = acc.entry((na, nb)).or_insert_with(|| Acc {
                    lo: [u32::MAX; 2],
                    ..Acc::default()
                });
                e.n += 1;
                e.sum[0] += x as f64;
                e.sum[1] += y as f64;
                e.lo = [e.lo[0].min(x as u32), e.lo[1].min(y as u32)];
                e.hi = [e.hi[0].max(x as u32 + 1), e.hi[1].max(y as u32 + 1)];
            }
        }
        for ((na, nb), e) in acc {
            let p0 = frame.to_mm([e.lo[0] as f32, e.lo[1] as f32]);
            let p1 = frame.to_mm([e.hi[0] as f32, e.hi[1] as f32]);
            found.push(CrosstalkPair {
                layer_a: la,
                layer_b: lb,
                net_a: NetRef::of(board, na),
                net_b: NetRef::of(board, nb),
                overlap_mm2: e.n as f32 * frame.pixel_area(),
                bounds: [
                    [p0[0].min(p1[0]), p0[1].min(p1[1])],
                    [p0[0].max(p1[0]), p0[1].max(p1[1])],
                ],
                center: frame.to_mm([
                    (e.sum[0] / e.n as f64) as f32 + 0.5,
                    (e.sum[1] / e.n as f64) as f32 + 0.5,
                ]),
            });
        }
        let image = board_area.as_ref().zip(hit.as_ref()).map(|(area, hit)| {
            let mut c = Canvas::new(&frame, palette::BACKGROUND);
            c.mask(area, palette::BOARD);
            let involved = |m: &NetMap| -> Mask {
                match &request.nets {
                    Some(n) => m.mask_of(n),
                    None => m.copper(),
                }
            };
            let dim = |c: [u8; 3]| c.map(|v| v / 2);
            c.mask(&a.copper(), dim(palette::A));
            c.mask(&b.copper(), dim(palette::B));
            c.mask(&involved(&a), palette::A);
            c.mask(&involved(&b), palette::B);
            c.mask(hit, palette::BOTH);
            images.push(c.finish());
            images.len() - 1
        });
        previous = Some((lb, b));
        checked.push(CheckedPair {
            layer_a: la,
            layer_b: lb,
            image,
        });
    }
    found.sort_by(|a, b| {
        b.overlap_mm2.total_cmp(&a.overlap_mm2).then_with(|| {
            (a.layer_a, a.net_a.id, a.net_b.id).cmp(&(b.layer_a, b.net_a.id, b.net_b.id))
        })
    });
    let total = found.len();
    found.truncate(if request.limit == 0 {
        50
    } else {
        request.limit
    });
    Ok(CrosstalkReport {
        frame,
        layer_pairs: checked,
        not_checked: not_checked(board, &asked, &looked),
        pairs: found,
        total,
        images,
    }
    .in_axes_of(&frame))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::slot_board;
    use ecad_model::board::{Net, Track};
    use ecad_model::geometry::{Point, Shape, mm};

    /// The nets of `a` within `r_px` of pixel `(x, y)`, pixel by pixel: what
    /// [`NetRuns::near`] must find.
    fn disc_scan(a: &NetMap, x: i64, y: i64, r_px: f32) -> BTreeSet<usize> {
        let r = r_px.ceil() as i64;
        let (w, h) = (i64::from(a.width), i64::from(a.height));
        let mut near = BTreeSet::new();
        for dy in -r..=r {
            for dx in -r..=r {
                let (nx, ny) = (x + dx, y + dy);
                if ((dx * dx + dy * dy) as f32) <= r_px * r_px
                    && (0..w).contains(&nx)
                    && (0..h).contains(&ny)
                    && let Some(Some(n)) = a.net((ny * w + nx) as usize)
                {
                    near.insert(n);
                }
            }
        }
        near
    }

    #[test]
    fn near_nets_match_the_disc_scan() {
        let (width, height) = (70, 45);
        let mut state = 7u32;
        let mut random = |n: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % n
        };
        // Sparse to full maps, of short to long runs, with copper that has no net.
        for (gap, longest) in [(0, 4), (3, 3), (12, 9), (60, 2), (200, 30)] {
            let mut ids = Vec::new();
            while ids.len() < (width * height) as usize {
                let id = match random(6) {
                    0 => NetMap::NO_NET,
                    n => n,
                };
                let (blank, run) = (random(gap + 1), random(longest) + 1);
                ids.extend(std::iter::repeat_n(0, blank as usize));
                ids.extend(std::iter::repeat_n(id, run as usize));
            }
            ids.truncate((width * height) as usize);
            let map = NetMap { width, height, ids };
            let runs = NetRuns::new(&map);
            let mut near = Vec::new();
            for r_px in [0.0, 1.0, 1.5, 5.5, 31.999, 32.0] {
                let reach = reach(r_px);
                for y in (0..height).step_by(4) {
                    for x in (0..width).step_by(3).chain([width - 1]) {
                        runs.near(x as usize, y as usize, &reach, &mut near);
                        let found: BTreeSet<usize> = near.iter().copied().collect();
                        assert_eq!(found.len(), near.len(), "each once");
                        let want = disc_scan(&map, i64::from(x), i64::from(y), r_px);
                        assert_eq!(found, want, "({x}, {y}) within {r_px}");
                    }
                }
            }
        }
    }

    /// V7-3: the work per copper pixel follows the distance, not its square.
    #[test]
    fn a_wide_distance_costs_a_lookup_per_row() {
        let mut b = slot_board();
        b.zones.clear();
        b.tracks[0].net = Some(0);
        let mut below = b.tracks[0].clone();
        below.layer = Layer::BOTTOM_COPPER;
        below.net = Some(1);
        b.tracks.push(below);
        let frame = FrameSpec {
            px_per_mm: Some(20.0),
            max_width: 2000,
            max_height: 2000,
            ..FrameSpec::default()
        };
        let lower = crate::layer_mask(
            &b,
            &Frame::for_board(&b, &frame).unwrap(),
            Layer::BOTTOM_COPPER,
            None,
            None,
        );
        VISITED.with(|v| v.set(0));
        let r = crosstalk(
            &b,
            &CrosstalkRequest {
                frame,
                distance_mm: MAX_DISTANCE_PX / 20.0,
                no_images: true,
                ..CrosstalkRequest::default()
            },
        )
        .unwrap();
        assert_eq!(r.pairs.len(), 1, "{r:?}");
        let visited = VISITED.with(std::cell::Cell::get);
        let bound = lower.count() * 4 * MAX_DISTANCE_PX as usize;
        assert!(visited < bound, "{visited} lookups, bound {bound}");
    }

    #[test]
    fn crossing_and_parallel_tracks() {
        let mut b = slot_board();
        b.nets.push(Net {
            name: "OTHER".into(),
            class: None,
        });
        // Runs under SIG for 10 mm (x 10..20 at y 10), 0.2 mm wide.
        b.tracks.push(Track {
            layer: Layer::BOTTOM_COPPER,
            width: mm(0.2),
            shape: Shape::Line {
                start: Point::from_mm(10.0, 10.0),
                end: Point::from_mm(20.0, 10.0),
            },
            net: Some(2),
            component: None,
        });
        let req = CrosstalkRequest {
            frame: FrameSpec {
                px_per_mm: Some(20.0),
                max_width: 2000,
                max_height: 2000,
                ..FrameSpec::default()
            },
            ..CrosstalkRequest::default()
        };
        let r = crosstalk(&b, &req).unwrap();
        assert_eq!(r.layer_pairs.len(), 1);
        assert_eq!(r.pairs.len(), 1, "{:?}", r.pairs);
        let p = &r.pairs[0];
        assert_eq!(
            (p.net_a.name.as_str(), p.net_b.name.as_str()),
            ("SIG", "OTHER")
        );
        // 10 mm × 0.2 mm, plus round caps.
        assert!((p.overlap_mm2 - 2.0).abs() < 0.3, "{p:?}");
        assert!((p.center[0] - 15.0).abs() < 0.2);
        // Sideways coupling: move OTHER 0.5 mm off; overlap disappears unless distance
        // reaches it.
        if let Shape::Line { start, end } = &mut b.tracks[1].shape {
            start.y = mm(10.5);
            end.y = mm(10.5);
        }
        assert_eq!(crosstalk(&b, &req).unwrap().pairs.len(), 0);
        let near = crosstalk(
            &b,
            &CrosstalkRequest {
                distance_mm: 0.5,
                ..req.clone()
            },
        )
        .unwrap();
        assert_eq!(near.pairs.len(), 1);
        let too_far = CrosstalkRequest {
            distance_mm: 5.0,
            ..req
        };
        assert_eq!(
            crosstalk(&b, &too_far).unwrap_err().code,
            "distance_too_large"
        );
    }
}
