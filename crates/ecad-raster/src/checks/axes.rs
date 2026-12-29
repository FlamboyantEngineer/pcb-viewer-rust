//! Turns the points of a report from board axes, in which the checks work, into those of the
//! request ([`FrameSpec::y_down`](crate::FrameSpec::y_down)).

use ecad_draw::Pt;

use super::{
    CompareReport, CourtyardHit, CourtyardReport, CrosstalkPair, CrosstalkReport, EdgeNet,
    EdgeReport, Gap, KeepoutHit, KeepoutReport, LayerPair, NearestReturn, ReturnPathReport, Route,
    SideStats, Stitch,
};
use crate::Frame;

/// A report, or a part of one, with points in it.
pub(super) trait Points {
    /// Puts every point into the axes of `frame`'s request.
    fn turn(&mut self, frame: &Frame);

    /// The same value in the axes of `frame`'s request.
    fn in_axes_of(mut self, frame: &Frame) -> Self
    where
        Self: Sized,
    {
        if frame.y_down {
            self.turn(frame);
        }
        self
    }
}

impl<T: Points> Points for Vec<T> {
    fn turn(&mut self, frame: &Frame) {
        for t in self.iter_mut() {
            t.turn(frame);
        }
    }
}

impl<T: Points> Points for Option<T> {
    fn turn(&mut self, frame: &Frame) {
        for t in self.iter_mut() {
            t.turn(frame);
        }
    }
}

impl Points for Pt {
    fn turn(&mut self, frame: &Frame) {
        *self = frame.to_axes(*self);
    }
}

/// The corners of a box: least and greatest.
impl Points for [Pt; 2] {
    fn turn(&mut self, frame: &Frame) {
        *self = frame.box_to_axes(*self);
    }
}

/// Implements [`Points`]: the fields with points in them first, then the others.
macro_rules! points {
    ($($report:ident { $($point:ident),+ } without { $($other:ident),+ })+) => {$(
        #[expect(
            clippy::unneeded_field_pattern,
            reason = "every field is named, so that a new one does not compile until someone has \
                      decided whether it is a point"
        )]
        impl Points for $report {
            fn turn(&mut self, on: &Frame) {
                let Self { $($point,)+ $($other: _,)+ } = self;
                $($point.turn(on);)+
            }
        }
    )+};
}

points! {
    CompareReport { both_bounds } without { frame, a_mm2, b_mm2, both_mm2, a_only_mm2, b_only_mm2, iou, image }
    CrosstalkReport { pairs } without { frame, layer_pairs, not_checked, total, images }
    CrosstalkPair { bounds, center } without { layer_a, layer_b, net_a, net_b, overlap_mm2 }
    EdgeReport { nets } without { frame, heat_scale_mm, total, images }
    EdgeNet { at } without { net, layer, min_mm, capped }
    CourtyardReport { hits } without { frame, components_checked, without_courtyard, total, images }
    CourtyardHit { center } without { component, designator, side, layer, net, area_mm2 }
    KeepoutReport { hits } without { frame, keepouts, total, images }
    KeepoutHit { center } without { zone, graphic, layer, kind, net, area_mm2 }
    ReturnPathReport { pairs, vias } without { frame, not_checked, reference_nets, search_mm, heat_scale_mm, images }
    LayerPair { routes } without { signal_layer, reference_layer, reference_nets, nets, image }
    Route { start, end, left, right, gaps } without { net, tracks, length_mm, covered_mm, skipped_mm }
    SideStats { at } without { min_mm, mean_mm, capped }
    Gap { start, end } without { kind, length_mm }
    Stitch { position, nearest_return } without { via, net, layers, layer_change }
    NearestReturn { position } without { via, pad, net, distance_mm }
}
