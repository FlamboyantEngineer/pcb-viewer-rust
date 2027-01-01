//! The upright wall of an opening or an edge, unrolled. A shortest way down a wall that bends is straight there,
//! while over its narrow panels one after the other it can only be found in steps.

use std::sync::Arc;

use crate::edges::SAME_LINE;
use crate::math::{Mat4, apply, rigid_inverse};
use crate::mesh::Xy;
use crate::nearest::{Box3, V3, moved};

use super::WallBelow;
use super::plan::{Space, flat};
use super::rim::Rim;
use super::span::Spans;

/// A wall below a ring, between two heights.
pub(super) struct Sleeve {
    rim: Rim,
    /// What is filled beside it.
    spans: Spans,
    bottom: f64,
    top: f64,
    /// From the frame of the board to that of the bodies, and back.
    place: Mat4,
    back: Mat4,
}

/// A place on a wall: how far along the ring, and the height.
#[derive(Clone, Copy)]
pub(super) struct Spot {
    along: f64,
    height: f64,
}

impl Sleeve {
    pub fn new(wall: WallBelow, filled: &[Arc<Space>], place: &Mat4) -> Self {
        let rim = Rim::new(wall.ring);
        let [bottom, top] = wall.heights;
        Self {
            spans: Spans::new(&rim, filled),
            rim,
            bottom,
            top,
            place: *place,
            back: rigid_inverse(place),
        }
    }

    /// Where a point is on the wall. `None` off it.
    pub fn spot(&self, p: V3) -> Option<Spot> {
        let [x, y, height] = apply(&self.back, p);
        let is_level = self.bottom - SAME_LINE <= height && height <= self.top + SAME_LINE;
        let along = is_level.then(|| self.rim.along_at([x, y], SAME_LINE))??;
        Some(Spot { along, height })
    }

    /// The box around it in the frame of the bodies.
    pub fn bounds(&self) -> Box3 {
        let (low, high) = self.rim.edges.bounds().unwrap_or_default();
        let own = ([low[0], low[1], self.bottom], [high[0], high[1], self.top]);
        moved(&own, &self.place)
    }

    /// The length of the straight way over the unrolled wall, which goes straight across what is filled beside it.
    /// `None` when it is not less than `limit`.
    pub fn length(&self, from: Spot, to: Spot, limit: f64) -> Option<f64> {
        let run = self.spans.run(&self.rim, [from.along, to.along], limit)?;
        Some(run.hypot(to.height - from.height))
    }

    /// Whether something is filled beside it, so that ways at one height go by it and not only along its edges.
    pub fn is_spanned(&self) -> bool {
        !self.spans.is_empty()
    }

    /// Whether two places are at one height, where the edges along the wall can join them too.
    pub fn is_level(from: Spot, to: Spot) -> bool {
        (to.height - from.height).abs() <= SAME_LINE
    }

    /// Whether a line between two points goes straight up or down the wall.
    pub fn is_upright(&self, [a, b]: [V3; 2]) -> bool {
        let [a, b] = [a, b].map(|p| apply(&self.back, p));
        (a[0] - b[0]).hypot(a[1] - b[1]) <= SAME_LINE
    }

    /// Where that way goes over an upright edge or the side of what is filled.
    pub fn bends(&self, from: Spot, to: Spot) -> Vec<V3> {
        let passed = self.spans.corners(&self.rim, [from.along, to.along]);
        let passed = passed.into_iter();
        let at = |(p, part): (Xy, f64)| {
            let [x, y, _] = flat(p);
            let height = from.height + (to.height - from.height) * part;
            apply(&self.place, [x, y, height])
        };
        passed.map(at).collect()
    }
}
