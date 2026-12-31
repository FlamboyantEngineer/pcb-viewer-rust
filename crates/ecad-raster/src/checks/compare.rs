//! Generic comparison of two masks on one frame.

use ecad_draw::Pt;
use ecad_model::{Board, Layer};

use std::collections::BTreeSet;

use super::axes::Points;
use super::{Canvas, CheckColors};
use crate::capture::{check_choice, check_net_choice};
use crate::raster::ItemKind;
use crate::renderer::BoardRenderer;
use crate::{Frame, FrameSpec, Image, ImageSpec, Mask, Result};

/// The copper or artwork on one side of a comparison.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct MaskSpec {
    /// Layers, taken together. `None`: every copper layer.
    #[cfg_attr(feature = "serde", serde(with = "crate::json::chosen_layers"))]
    pub layers: Option<Vec<Layer>>,
    /// Only these nets. `None`: every net and what has none.
    pub nets: Option<BTreeSet<usize>>,
    /// Only these kinds of objects. `None`: all.
    pub kinds: Option<Vec<ItemKind>>,
}

/// What to compare.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", default, deny_unknown_fields)
)]
pub struct CompareRequest {
    /// Frame of the measurement and the picture.
    pub frame: FrameSpec,
    /// One side.
    pub a: MaskSpec,
    /// The other side.
    pub b: MaskSpec,
    /// Skip the picture.
    pub no_images: bool,
}

/// Areas of two masks and of their overlap.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
#[non_exhaustive]
pub struct CompareReport {
    /// Frame.
    pub frame: Frame,
    /// Area of A, mm².
    pub a_mm2: f32,
    /// Area of B, mm².
    pub b_mm2: f32,
    /// Area in both, mm².
    pub both_mm2: f32,
    /// Area only in A, mm².
    pub a_only_mm2: f32,
    /// Area only in B, mm².
    pub b_only_mm2: f32,
    /// Overlap over union, 0 to 1 (1 when both are empty).
    pub iou: f32,
    /// Bounding box of the overlap, board millimetres.
    pub both_bounds: Option<[Pt; 2]>,
    /// A only red, B only blue, both white, neither black. Without pixels when the request
    /// skips it.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub image: Image,
}

/// Compares masks `a` and `b` of `frame` pixel for pixel. The picture has no pixels when the
/// frame is not valid ([`Frame::is_valid`]) or the masks have none.
///
/// # Panics
///
/// Panics when the masks have different sizes.
pub fn compare(frame: &Frame, a: &Mask, b: &Mask) -> CompareReport {
    compare_masks(frame, a, b, Some(&CheckColors::default()))
}

/// Compares two selections of a board's copper or artwork.
///
/// # Errors
///
/// Fails on an unknown net, an empty list (`invalid_request`), a frame that cannot be made
/// or a request exceeding [`crate::Limits`].
pub fn compare_layers(board: &Board, request: &CompareRequest) -> Result<CompareReport> {
    compare_in(&BoardRenderer::new(board), request)
}

pub(super) fn compare_in(
    on: &BoardRenderer<'_>,
    request: &CompareRequest,
) -> Result<CompareReport> {
    for (spec, [layers, nets, kinds]) in [
        (&request.a, ["a.layers", "a.nets", "a.kinds"]),
        (&request.b, ["b.layers", "b.nets", "b.kinds"]),
    ] {
        check_choice(layers, spec.layers.as_deref())?;
        check_net_choice(on.board, nets, spec.nets.as_ref())?;
        check_choice(kinds, spec.kinds.as_deref())?;
    }
    let frame = on.frame(&request.frame)?;
    on.limits.check_maps(&frame, 2, request.no_images)?;
    let mask = |spec: &MaskSpec| {
        on.mask(
            &frame,
            &ImageSpec {
                layers: spec.layers.clone(),
                nets: spec.nets.clone().unwrap_or_default(),
                kinds: spec.kinds.clone(),
                ..ImageSpec::default()
            },
        )
    };
    Ok(compare_masks(
        &frame,
        &mask(&request.a),
        &mask(&request.b),
        (!request.no_images).then_some(&on.colors),
    ))
}

fn compare_masks(frame: &Frame, a: &Mask, b: &Mask, colors: Option<&CheckColors>) -> CompareReport {
    let both = a.and(b);
    // Count in pixels so a small difference survives rounding to square millimetres.
    let in_a = a.count();
    let in_b = b.count();
    let shared = both.count();
    let union = in_a - shared + in_b;
    let area = |pixels: usize| pixels as f32 * frame.pixel_area();
    // Masks of a refused frame have no pixels to show.
    let colors = colors.filter(|_| frame.is_valid() && a.bits.len() == frame.len());
    let image = colors.map_or_else(Image::default, |colors| {
        let mut c = Canvas::new(frame, colors.outside);
        c.mask(a, colors.first);
        c.mask(b, colors.second);
        c.mask(&both, colors.both);
        c.finish()
    });
    CompareReport {
        frame: *frame,
        a_mm2: area(in_a),
        b_mm2: area(in_b),
        both_mm2: area(shared),
        a_only_mm2: area(in_a - shared),
        b_only_mm2: area(in_b - shared),
        iou: if union == 0 {
            1.0
        } else {
            shared as f32 / union as f32
        },
        both_bounds: both.bounds_mm(frame),
        image,
    }
    .in_axes_of(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer_mask;
    use crate::raster::tests::{frame_10, slot_board};

    #[test]
    fn each_pixel_contributes_to_one_comparison_class() {
        let f = frame_10().sub(0, 0, 4, 1);
        let mut a = Mask::new(&f);
        let mut b = Mask::new(&f);
        assert_eq!(compare(&f, &a, &b).iou.to_bits(), 1.0_f32.to_bits());
        a.bits.copy_from_slice(&[false, true, false, true]);
        b.bits.copy_from_slice(&[false, false, true, true]);
        let report = compare(&f, &a, &b);
        for area in [report.a_only_mm2, report.b_only_mm2, report.both_mm2] {
            assert_eq!(area.to_bits(), f.pixel_area().to_bits());
        }
        assert!((report.iou - 1.0 / 3.0).abs() < f32::EPSILON);
        let c = CheckColors::default();
        let colors = [c.outside, c.first, c.second, c.both];
        for (x, color) in colors.into_iter().enumerate() {
            assert_eq!(&report.image.pixel(x as u32, 0)[..3], &color);
        }
    }

    #[test]
    fn overlap_of_trace_and_plane() {
        let b = slot_board();
        let f = frame_10();
        let top = layer_mask(&b, &f, Layer::TOP_COPPER, None, None);
        let bottom = layer_mask(&b, &f, Layer::BOTTOM_COPPER, None, None);
        let r = compare(&f, &top, &bottom);
        // 30 mm of trace, 2 mm of it over the slot; at 10 px/mm the trace is 2 px wide.
        assert!((r.a_only_mm2 / r.a_mm2 - 2.0 / 30.0).abs() < 0.02, "{r:?}");
        let bb = r.both_bounds.unwrap();
        assert!((bb[0][0] - 5.0).abs() < 0.2 && (bb[1][0] - 35.0).abs() < 0.2);
    }
}
