//! The upright wall of an opening or an edge, unrolled. A shortest way down a wall that bends is straight there,
//! while over its narrow panels one after the other it can only be found in steps.

use crate::edges::SAME_LINE;
use crate::math::{Mat4, apply, rigid_inverse};
use crate::mesh::Xy;
use crate::nearest::V3;

use super::plan::flat;
use super::rim::Rim;

/// A wall below a ring, between two heights.
pub(super) struct Sleeve {
    rim: Rim,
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
    pub fn new(ring: Vec<Xy>, [bottom, top]: [f64; 2], place: &Mat4) -> Self {
        Self {
            rim: Rim::new(ring),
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

    /// The length of the straight way over the unrolled wall.
    pub fn length(&self, from: Spot, to: Spot) -> f64 {
        let run = self.rim.between(from.along, to.along);
        run.hypot(to.height - from.height)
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

    /// Where that way goes over an upright edge.
    pub fn bends(&self, from: Spot, to: Spot) -> Vec<V3> {
        let passed = self.rim.corners(from.along, to.along).into_iter();
        let at = |(p, part): (Xy, f64)| {
            let [x, y, _] = flat(p);
            let height = from.height + (to.height - from.height) * part;
            apply(&self.place, [x, y, height])
        };
        passed.map(at).collect()
    }
}
