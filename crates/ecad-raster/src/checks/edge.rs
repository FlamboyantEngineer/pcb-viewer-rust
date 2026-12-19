//! Copper near the board edge.

use std::collections::{BTreeSet, HashMap};

use ecad_draw::Pt;
use ecad_model::{Board, Layer, Side};

use super::{Canvas, NetRef, palette};
use crate::capture::check_nets;
use crate::color::heat_color;
use crate::dist::distance_to;
use crate::raster::{ItemKind, drawing, net_map_in};
use crate::{Error, Frame, FrameSpec, Image, Mask, NetMap, Result, board_mask};

/// What to check.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase", default))]
pub struct EdgeRequest {
    /// Frame of the measurement and the picture.
    pub frame: FrameSpec,
    /// Copper layers. `None`: all.
    pub layers: Option<Vec<Layer>>,
    /// Only these nets. `None`: every net and copper without a net.
    pub nets: Option<BTreeSet<usize>>,
    /// Only these kinds of objects. `None`: all.
    pub kinds: Option<Vec<ItemKind>>,
    /// Distance shown as full blue. `None`: 1 mm.
    pub heat_scale_mm: Option<f32>,
    /// Most entries returned, closest first. `0`: 50.
    pub limit: usize,
    /// Skip the picture.
    pub no_images: bool,
}

/// The closest approach of one net on one layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct EdgeNet {
    /// Net, `None` for copper without a net.
    pub net: Option<NetRef>,
    /// Layer.
    pub layer: Layer,
    /// Distance from the copper to the nearest board edge or cut-out.
    pub min_mm: f32,
    /// Where.
    pub at: Pt,
}

/// What [`edge`] found.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct EdgeReport {
    /// Frame.
    pub frame: Frame,
    /// Heat scale of the picture.
    pub heat_scale_mm: f32,
    /// Closest first.
    pub nets: Vec<EdgeNet>,
    /// Entries before `limit`.
    pub total: usize,
    /// Copper coloured by its distance to the edge (red at the edge, blue at the scale),
    /// board dark, outside black.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub images: Vec<Image>,
}

/// How close each net's copper comes to the board edge and its cut-outs.
///
/// # Errors
///
/// Fails without a board outline, on an unknown net or a frame that cannot be made.
pub fn edge(board: &Board, request: &EdgeRequest) -> Result<EdgeReport> {
    if board.outlines.is_empty() {
        return Err(Error::new("no_outline", "The board has no outline"));
    }
    if let Some(n) = &request.nets {
        check_nets(board, n)?;
    }
    let frame = Frame::for_board(board, &request.frame)?;
    let d = drawing(board, Side::Top);
    let inside = board_mask(board, &frame);
    let outside = Mask {
        width: inside.width,
        height: inside.height,
        bits: inside.bits.iter().map(|b| !b).collect(),
    };
    let dist = distance_to(&outside);
    let px = frame.mm_per_px();
    let scale = request.heat_scale_mm.filter(|s| *s > 0.0).unwrap_or(1.0);
    let layers = request
        .layers
        .clone()
        .unwrap_or_else(|| board.copper_layers());
    let mut best: HashMap<(Option<usize>, Layer), (f32, usize)> = HashMap::new();
    let mut heat: Option<Vec<Option<f32>>> = (!request.no_images).then(|| vec![None; frame.len()]);
    for &l in &layers {
        let map = net_map_in(&d, &frame, l, request.kinds.as_deref());
        for (i, &id) in map.ids.iter().enumerate() {
            if id == 0 {
                continue;
            }
            let net = (id != NetMap::NO_NET).then(|| id as usize - 1);
            if let Some(n) = &request.nets
                && !net.is_some_and(|x| n.contains(&x))
            {
                continue;
            }
            // Pixel centres are half a pixel inside the edge they touch.
            let mm = if dist[i].is_finite() {
                (dist[i] - 0.5).max(0.0) * px
            } else {
                f32::INFINITY
            };
            let e = best.entry((net, l)).or_insert((f32::INFINITY, i));
            if mm < e.0 {
                *e = (mm, i);
            }
            if let Some(ref mut heat) = heat {
                let h = &mut heat[i];
                *h = Some(h.map_or(mm, |v| v.min(mm)));
            }
        }
    }
    let mut nets: Vec<EdgeNet> = best
        .into_iter()
        .map(|((net, layer), (mm, i))| EdgeNet {
            net: net.map(|n| NetRef::of(board, n)),
            layer,
            min_mm: mm,
            at: frame.pixel_center(i as u32 % frame.width, i as u32 / frame.width),
        })
        .collect();
    let key = |e: &EdgeNet| (e.layer, e.net.as_ref().map(|n| n.id));
    nets.sort_by(|a, b| {
        a.min_mm
            .total_cmp(&b.min_mm)
            .then_with(|| key(a).cmp(&key(b)))
    });
    let total = nets.len();
    nets.truncate(if request.limit == 0 {
        50
    } else {
        request.limit
    });
    let mut images = Vec::new();
    if let Some(heat) = heat {
        let mut c = Canvas::new(&frame, [0, 0, 0]);
        c.mask(&inside, palette::BOARD);
        for (i, h) in heat.iter().enumerate() {
            if let Some(v) = h {
                c.pixel(i, heat_color(*v, scale));
            }
        }
        images.push(c.finish());
    }
    Ok(EdgeReport {
        frame,
        heat_scale_mm: scale,
        nets,
        total,
        images,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::tests::slot_board;

    #[test]
    fn plane_is_one_mm_from_the_edge() {
        let b = slot_board();
        let r = edge(
            &b,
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
        let gnd = r
            .nets
            .iter()
            .find(|n| n.net.as_ref().unwrap().name == "GND")
            .unwrap();
        assert!((gnd.min_mm - 1.0).abs() < 0.06, "{gnd:?}");
        let sig = r
            .nets
            .iter()
            .find(|n| n.net.as_ref().unwrap().name == "SIG")
            .unwrap();
        // Track ends at x = 5 with a round cap of 0.1 mm.
        assert!((sig.min_mm - 4.9).abs() < 0.06, "{sig:?}");
        assert_eq!(r.images.len(), 1);
    }
}
