//! Copper near the board edge.

use std::collections::BTreeSet;

use ecad_draw::board::board_area;
use ecad_draw::{Bounds, Pt};
use ecad_model::{Board, Layer};

use super::axes::Points;
use super::{Canvas, NetRef, distinct, most};
use crate::capture::{check_choice, check_length, check_net_choice, copper_or};
use crate::color::heat_color;
use crate::dist::distance_to;
use crate::raster::{ItemKind, board_mask_in, net_map_in};
use crate::renderer::BoardRenderer;
use crate::{Error, ErrorCode, Frame, FrameSpec, Image, Mask, NetMap, Result};

/// What to check.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct EdgeRequest {
    /// Frame of the measurement and the picture.
    pub frame: FrameSpec,
    /// Copper layers. `None`: all.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::chosen_layers"))]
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
    #[cfg_attr(feature = "serde", serde(with = "crate::json::layer"))]
    pub layer: Layer,
    /// Distance from the copper to the nearest board edge or cut-out. With `capped`, a lower
    /// bound: the distance to the border of the frame.
    pub min_mm: f32,
    /// Where.
    pub at: Pt,
    /// No edge of the board was measured from this copper: in a window
    /// ([`FrameSpec::window`]) that does not show it, the border of the window was nearer
    /// than any edge in view, so `min_mm` is the distance to the border. When some of the
    /// copper measured an edge, `min_mm` is the smallest of those distances and this is
    /// `false`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub capped: bool,
}

/// What [`edge`] found.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
#[non_exhaustive]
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
/// Fails without a board outline or with one that encloses no area, on an unknown net, a value
/// that cannot be used (`invalid_request`) or a frame that cannot be made.
pub fn edge(board: &Board, request: &EdgeRequest) -> Result<EdgeReport> {
    edge_in(&BoardRenderer::new(board), request)
}

pub(super) fn edge_in(on: &BoardRenderer<'_>, request: &EdgeRequest) -> Result<EdgeReport> {
    let board = on.board;
    if board.outlines.is_empty() {
        return Err(Error::new(ErrorCode::NoOutline, "The board has no outline"));
    }
    let mut extent = Bounds::EMPTY;
    for p in board_area(board).iter().flatten().flatten() {
        extent.include(*p);
    }
    if extent.is_empty() {
        return Err(Error::new(
            ErrorCode::NoOutline,
            "The board outline encloses no area",
        ));
    }
    check_net_choice(board, "nets", request.nets.as_ref())?;
    check_choice("layers", request.layers.as_deref())?;
    check_choice("kinds", request.kinds.as_deref())?;
    check_length("heatScaleMm", request.heat_scale_mm, false)?;
    let frame = on.frame(&request.frame)?;
    let d = on.layers();
    let inside = board_mask_in(board, &frame);
    let outside = Mask {
        width: inside.width,
        height: inside.height,
        bits: inside.bits.iter().map(|b| !b).collect(),
    };
    let dist = distance_to(&outside);
    let px = frame.mm_per_px();
    // With the whole board in the frame, all that lies past the border is off the board.
    let whole = frame.shows(&extent);
    let scale = request.heat_scale_mm.unwrap_or(1.0);
    let layers = distinct(copper_or(board, request.layers.as_ref()));
    let mut nets: Vec<EdgeNet> = Vec::new();
    let mut heat: Option<Vec<Option<f32>>> = (!request.no_images).then(|| vec![None; frame.len()]);
    for &layer in &layers {
        let map = net_map_in(d, &frame, layer, request.kinds.as_deref());
        // Per net, copper without one first: (capped, distance, pixel). A measured edge beats a
        // capped one.
        let mut best: Vec<Option<(bool, f32, usize)>> = vec![None; board.nets.len() + 1];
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
            // Pixel centres are half a pixel inside the edge they touch. The frame border
            // is the edge of what can be seen: an edge farther away may be hidden by it.
            let (x, y) = (i as u32 % frame.width, i as u32 / frame.width);
            let border = (x + 1)
                .min(y + 1)
                .min(frame.width - x)
                .min(frame.height - y) as f32;
            let capped = !whole && border < dist[i];
            let mm = (dist[i].min(border) - 0.5).max(0.0) * px;
            let place = net.map_or(0, |n| n + 1);
            if place >= best.len() {
                // An item can name a net that the board does not list.
                best.resize(place + 1, None);
            }
            let e = best[place].get_or_insert((capped, mm, i));
            if (capped, mm) < (e.0, e.1) {
                *e = (capped, mm, i);
            }
            if let Some(ref mut heat) = heat {
                let h = &mut heat[i];
                *h = Some(h.map_or(mm, |v| v.min(mm)));
            }
        }
        nets.extend(best.into_iter().enumerate().filter_map(|(place, best)| {
            let (capped, min_mm, i) = best?;
            Some(EdgeNet {
                net: place.checked_sub(1).map(|n| NetRef::of(board, n)),
                layer,
                min_mm,
                at: frame.pixel_center(i as u32 % frame.width, i as u32 / frame.width),
                capped,
            })
        }));
    }
    let key = |e: &EdgeNet| (e.layer, e.net.as_ref().map(|n| n.id));
    nets.sort_by(|a, b| {
        a.min_mm
            .total_cmp(&b.min_mm)
            .then_with(|| key(a).cmp(&key(b)))
    });
    let total = nets.len();
    nets.truncate(most(request.limit));
    let mut images = Vec::new();
    if let Some(heat) = heat {
        let mut c = Canvas::new(&frame, on.colors.outside);
        c.mask(&inside, on.colors.board);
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
    }
    .in_axes_of(&frame))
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
        assert!(r.nets.iter().all(|n| !n.capped), "{:?}", r.nets);
    }

    #[test]
    fn edge_outside_the_window_is_capped_not_infinite() {
        let b = slot_board();
        let at = |window: [f32; 4]| {
            let r = edge(
                &b,
                &EdgeRequest {
                    frame: FrameSpec {
                        window: Some(window),
                        px_per_mm: Some(20.0),
                        max_width: 2000,
                        max_height: 2000,
                        ..FrameSpec::default()
                    },
                    ..EdgeRequest::default()
                },
            )
            .unwrap();
            let net = |name: &str| {
                r.nets
                    .iter()
                    .find(|n| n.net.as_ref().is_some_and(|x| x.name == name))
                    .cloned()
                    .unwrap()
            };
            assert!(r.nets.iter().all(|n| n.min_mm.is_finite()), "{:?}", r.nets);
            (net("GND"), net("SIG"))
        };
        // The left edge in view and every border farther than it: measured, as on the
        // whole board.
        let (gnd, sig) = at([-1.0, 4.0, 20.0, 12.0]);
        assert!(!gnd.capped && (gnd.min_mm - 1.0).abs() < 0.06, "{gnd:?}");
        assert!(!sig.capped && (sig.min_mm - 4.9).abs() < 0.06, "{sig:?}");
        // The left edge in view, but the track runs on past the right border, nearer than
        // that edge: an edge could hide there, so the track's distance is a lower bound.
        let (gnd, sig) = at([-1.0, 5.0, 10.0, 10.0]);
        assert!(!gnd.capped && (gnd.min_mm - 1.0).abs() < 0.06, "{gnd:?}");
        assert!(sig.capped && sig.min_mm < 4.9, "{sig:?}");
        // No edge in view: the distances to the border, capped.
        for window in [[0.5, 5.0, 10.0, 10.0], [5.0, 5.0, 10.0, 10.0]] {
            let (gnd, sig) = at(window);
            assert!(gnd.capped && gnd.min_mm < 1.0, "{gnd:?}");
            assert!(sig.capped && sig.min_mm < 4.9, "{sig:?}");
        }
        // Only the bottom edge in view, 10 mm from the track: the top border is nearer.
        let (gnd, sig) = at([0.5, -1.0, 10.0, 12.0]);
        assert!(!gnd.capped && (gnd.min_mm - 1.0).abs() < 0.06, "{gnd:?}");
        assert!(sig.capped && sig.min_mm < 4.9, "{sig:?}");
    }

    /// PV-RAST-3.4: a layer named twice is reported once, and a net the board does not list has no
    /// name.
    #[test]
    fn every_net_has_one_entry_for_a_layer() {
        let mut b = slot_board();
        b.tracks[0].net = Some(40);
        let entries = |layers: Option<Vec<Layer>>| {
            let request = EdgeRequest {
                layers,
                ..EdgeRequest::default()
            };
            edge(&b, &request).unwrap().nets
        };
        let all = entries(None);
        let found = all.iter().map(|n| n.net.as_ref().map(|n| (n.id, &*n.name)));
        assert_eq!(
            found.collect::<Vec<_>>(),
            [Some((0, "GND")), Some((40, ""))]
        );
        let (top, bottom) = (Layer::TOP_COPPER, Layer::BOTTOM_COPPER);
        assert_eq!(entries(Some(vec![top, bottom, top])), all);
    }
}
