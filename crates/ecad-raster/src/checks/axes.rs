//! Turns the points of a report from board axes, in which the checks work, into those of the
//! request ([`FrameSpec::y_down`](crate::FrameSpec::y_down)).
#![expect(
    clippy::unneeded_field_pattern,
    reason = "every field is named, so that a new one does not compile until someone has \
              decided whether it is a point"
)]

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

impl Points for CompareReport {
    fn turn(&mut self, on: &Frame) {
        let Self {
            frame: _,
            a_mm2: _,
            b_mm2: _,
            both_mm2: _,
            a_only_mm2: _,
            b_only_mm2: _,
            iou: _,
            both_bounds,
            image: _,
        } = self;
        both_bounds.turn(on);
    }
}

impl Points for CrosstalkReport {
    fn turn(&mut self, on: &Frame) {
        let Self {
            frame: _,
            layer_pairs: _,
            not_checked: _,
            pairs,
            total: _,
            images: _,
        } = self;
        pairs.turn(on);
    }
}

impl Points for CrosstalkPair {
    fn turn(&mut self, on: &Frame) {
        let Self {
            layer_a: _,
            layer_b: _,
            net_a: _,
            net_b: _,
            overlap_mm2: _,
            bounds,
            center,
        } = self;
        bounds.turn(on);
        center.turn(on);
    }
}

impl Points for EdgeReport {
    fn turn(&mut self, on: &Frame) {
        let Self {
            frame: _,
            heat_scale_mm: _,
            nets,
            total: _,
            images: _,
        } = self;
        nets.turn(on);
    }
}

impl Points for EdgeNet {
    fn turn(&mut self, on: &Frame) {
        let Self {
            net: _,
            layer: _,
            min_mm: _,
            at,
            capped: _,
        } = self;
        at.turn(on);
    }
}

impl Points for CourtyardReport {
    fn turn(&mut self, on: &Frame) {
        let Self {
            frame: _,
            components_checked: _,
            without_courtyard: _,
            hits,
            total: _,
            images: _,
        } = self;
        hits.turn(on);
    }
}

impl Points for CourtyardHit {
    fn turn(&mut self, on: &Frame) {
        let Self {
            component: _,
            designator: _,
            side: _,
            layer: _,
            net: _,
            area_mm2: _,
            center,
        } = self;
        center.turn(on);
    }
}

impl Points for KeepoutReport {
    fn turn(&mut self, on: &Frame) {
        let Self {
            frame: _,
            keepouts: _,
            hits,
            total: _,
            images: _,
        } = self;
        hits.turn(on);
    }
}

impl Points for KeepoutHit {
    fn turn(&mut self, on: &Frame) {
        let Self {
            zone: _,
            graphic: _,
            layer: _,
            kind: _,
            net: _,
            area_mm2: _,
            center,
        } = self;
        center.turn(on);
    }
}

impl Points for ReturnPathReport {
    fn turn(&mut self, on: &Frame) {
        let Self {
            frame: _,
            not_checked: _,
            reference_nets: _,
            search_mm: _,
            heat_scale_mm: _,
            pairs,
            vias,
            images: _,
        } = self;
        pairs.turn(on);
        vias.turn(on);
    }
}

impl Points for LayerPair {
    fn turn(&mut self, on: &Frame) {
        let Self {
            signal_layer: _,
            reference_layer: _,
            reference_nets: _,
            nets: _,
            routes,
            image: _,
        } = self;
        routes.turn(on);
    }
}

impl Points for Route {
    fn turn(&mut self, on: &Frame) {
        let Self {
            net: _,
            tracks: _,
            start,
            end,
            length_mm: _,
            covered_mm: _,
            skipped_mm: _,
            left,
            right,
            gaps,
        } = self;
        start.turn(on);
        end.turn(on);
        left.turn(on);
        right.turn(on);
        gaps.turn(on);
    }
}

impl Points for SideStats {
    fn turn(&mut self, on: &Frame) {
        let Self {
            min_mm: _,
            mean_mm: _,
            at,
            capped: _,
        } = self;
        at.turn(on);
    }
}

impl Points for Gap {
    fn turn(&mut self, on: &Frame) {
        let Self {
            kind: _,
            start,
            end,
            length_mm: _,
        } = self;
        start.turn(on);
        end.turn(on);
    }
}

impl Points for Stitch {
    fn turn(&mut self, on: &Frame) {
        let Self {
            via: _,
            net: _,
            position,
            layers: _,
            layer_change: _,
            nearest_return,
        } = self;
        position.turn(on);
        nearest_return.turn(on);
    }
}

impl Points for NearestReturn {
    fn turn(&mut self, on: &Frame) {
        let Self {
            via: _,
            pad: _,
            net: _,
            position,
            distance_mm: _,
        } = self;
        position.turn(on);
    }
}
