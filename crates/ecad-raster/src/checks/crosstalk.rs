//! Copper of different nets stacked over each other on neighbouring layers.

use std::collections::{BTreeSet, HashMap};

use ecad_draw::Pt;
use ecad_model::{Board, Layer, Side};

use super::{Canvas, NetRef, palette};
use crate::capture::check_nets;
use crate::raster::{ItemKind, drawing, net_map_in};
use crate::{Error, Frame, FrameSpec, Image, Mask, NetMap, Result, board_mask, copper_stack};

/// Largest coupling distance, in pixels of the frame.
pub const MAX_DISTANCE_PX: f32 = 32.0;

/// What to check.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase", default))]
pub struct CrosstalkRequest {
    /// Frame of the measurement and the pictures.
    pub frame: FrameSpec,
    /// Check the neighbouring layer pairs that include one of these. `None`: every pair of
    /// neighbouring copper layers.
    pub layers: Option<Vec<Layer>>,
    /// Only pairs where one side is one of these nets. `None`: all nets.
    pub nets: Option<BTreeSet<usize>>,
    /// Kinds of copper compared. `None`: tracks only (broadside coupling of traces; planes
    /// would overlap everything).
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
    pub layer_a: Layer,
    /// Lower layer.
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
    pub layer_a: Layer,
    /// Lower layer.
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

/// Finds copper of different nets on neighbouring layers that lies over each other (or
/// within `distance_mm` sideways).
///
/// # Errors
///
/// Fails on an unknown net, a distance over [`MAX_DISTANCE_PX`] pixels, or a frame that
/// cannot be made.
pub fn crosstalk(board: &Board, request: &CrosstalkRequest) -> Result<CrosstalkReport> {
    if let Some(n) = &request.nets {
        check_nets(board, n)?;
    }
    let frame = Frame::for_board(board, &request.frame)?;
    let r_px = request.distance_mm.max(0.0) * frame.px_per_mm;
    if r_px > MAX_DISTANCE_PX {
        return Err(Error::new(
            "distance_too_large",
            format!(
                "distanceMm is {r_px:.0} px at this scale; at most {MAX_DISTANCE_PX} px. Use a smaller image or distance"
            ),
        ));
    }
    let d = drawing(board, Side::Top);
    let kinds = request
        .kinds
        .clone()
        .unwrap_or_else(|| vec![ItemKind::Track]);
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
    let r = r_px.ceil() as i64;
    let mut offsets = Vec::new();
    for dy in -r..=r {
        for dx in -r..=r {
            if ((dx * dx + dy * dy) as f32) <= r_px * r_px {
                offsets.push((dx, dy));
            }
        }
    }
    let (w, h) = (i64::from(frame.width), i64::from(frame.height));
    let mut found: Vec<CrosstalkPair> = Vec::new();
    let mut checked = Vec::new();
    let mut images = Vec::new();
    // Adjacent checks share the middle foil. Retain just the last map.
    let mut previous = None;
    for (la, lb) in pairs {
        let a = match previous.take() {
            Some((layer, map)) if layer == la => map,
            _ => net_map_in(&d, &frame, la, Some(&kinds)),
        };
        let b = net_map_in(&d, &frame, lb, Some(&kinds));
        let mut acc: HashMap<(usize, usize), Acc> = HashMap::new();
        let mut hit = board_area.as_ref().map(|_| Mask::new(&frame));
        let mut near: Vec<usize> = Vec::new();
        for i in 0..b.ids.len() {
            let Some(Some(nb)) = b.net(i) else { continue };
            let (x, y) = ((i as i64) % w, (i as i64) / w);
            near.clear();
            for (dx, dy) in &offsets {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w || ny >= h {
                    continue;
                }
                if let Some(Some(na)) = a.net((ny * w + nx) as usize)
                    && !near.contains(&na)
                {
                    near.push(na);
                }
            }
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
        pairs: found,
        total,
        images,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::slot_board;
    use ecad_model::board::{Net, Track};
    use ecad_model::geometry::{Point, Shape, mm};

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
