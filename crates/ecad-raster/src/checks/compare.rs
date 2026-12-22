//! Generic comparison of two masks on one frame.

use ecad_draw::Pt;

use super::{Canvas, palette};
use crate::{Frame, Image, Mask};

/// Areas of two masks and of their overlap.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct CompareReport {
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
    /// A only red, B only blue, both white, neither black.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub image: Image,
}

/// Compares masks `a` and `b` of `frame` pixel for pixel. The picture has no pixels when the
/// frame is not valid ([`Frame::is_valid`]).
///
/// # Panics
///
/// Panics when the masks have different sizes.
pub fn compare(frame: &Frame, a: &Mask, b: &Mask) -> CompareReport {
    let both = a.and(b);
    let a_only = a.and_not(b);
    let b_only = b.and_not(a);
    let union = a.or(b).count();
    let image = if frame.is_valid() {
        let mut c = Canvas::new(frame, [0, 0, 0]);
        c.mask(&a_only, palette::A);
        c.mask(&b_only, palette::B);
        c.mask(&both, palette::BOTH);
        c.finish()
    } else {
        Mask::new(frame).to_image()
    };
    CompareReport {
        a_mm2: a.area_mm2(frame),
        b_mm2: b.area_mm2(frame),
        both_mm2: both.area_mm2(frame),
        a_only_mm2: a_only.area_mm2(frame),
        b_only_mm2: b_only.area_mm2(frame),
        iou: if union == 0 {
            1.0
        } else {
            both.count() as f32 / union as f32
        },
        both_bounds: both.bounds_mm(frame),
        image,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer_mask;
    use crate::raster::tests::{frame_10, slot_board};
    use ecad_model::Layer;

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
