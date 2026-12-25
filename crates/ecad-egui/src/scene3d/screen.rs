//! Flat shapes and lines of the scene on the screen, also where they reach behind the eye.

use ecad_field::V3;
use egui::Pos2;
use pcb_scene3d::math::{clip_convex, lerp};

use super::Scene3dView;

/// How far beyond the picture a shape goes on, as a share of it, so that its cut edge is not seen.
const AROUND: f64 = 1.2;

/// A plane as the four numbers of its equation.
type Side = [f64; 4];

fn inside([a, b, c, d]: Side, [x, y, z]: V3) -> f64 {
    a * x + b * y + c * z + d
}

impl Scene3dView {
    /// What the last frame shows of the scene, with a little around it: in front of the nearest depth
    /// and between the four borders.
    fn sides(&self) -> [Side; 5] {
        let (_, m) = self.last;
        let row = |r: usize| [m[r], m[4 + r], m[8 + r], m[12 + r]].map(f64::from);
        let [x, y, z, w] = [0, 1, 2, 3].map(row);
        let border = |axis: Side, sign: f64| [0, 1, 2, 3].map(|i| AROUND * w[i] + sign * axis[i]);
        [
            [0, 1, 2, 3].map(|i| w[i] + z[i]),
            border(x, 1.0),
            border(x, -1.0),
            border(y, 1.0),
            border(y, -1.0),
        ]
    }

    /// A flat convex shape of the scene on the screen of the last frame, in millimetres. Only the part
    /// in the picture is there, with a little around it, so a shape that goes past the eye has the
    /// corners that are in front of it. Empty when nothing of it is in the picture.
    pub fn project_polygon(&self, polygon: &[V3]) -> Vec<Pos2> {
        let mut left = polygon.to_vec();
        for side in self.sides() {
            left = clip_convex(&left, |p| inside(side, p));
        }
        let points = left.iter().map(|p| self.project(p.map(|v| v as f32)));
        let points: Option<Vec<Pos2>> = points.collect();
        points.filter(|p| p.len() > 2).unwrap_or_default()
    }

    /// The part of a line between two points of the scene that is in the picture of the last frame,
    /// with a little around it.
    pub fn project_segment(&self, [p, q]: [V3; 2]) -> Option<[Pos2; 2]> {
        let (mut from, mut to) = (0.0_f64, 1.0_f64);
        for side in self.sides() {
            let (at_p, at_q) = (inside(side, p), inside(side, q));
            if at_p < 0.0 && at_q < 0.0 {
                return None;
            }
            if at_p < 0.0 {
                from = from.max(at_p / (at_p - at_q));
            } else if at_q < 0.0 {
                to = to.min(at_p / (at_p - at_q));
            }
        }
        if from > to {
            return None;
        }
        let at = |t: f64| self.project(lerp(p, q, t).map(|v| v as f32));
        Some([at(from)?, at(to)?])
    }
}
