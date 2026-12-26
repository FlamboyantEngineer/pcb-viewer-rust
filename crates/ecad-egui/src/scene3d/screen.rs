//! Flat shapes and lines of the scene on the screen, also where they reach behind the eye.

use ecad_field::{Transform, V3};
use egui::Pos2;
use pcb_scene3d::math::{clip_convex, lerp};

use super::Scene3dView;
use super::gizmo::along_segment;

/// How far beyond the picture a shape goes on, as a share of it, so that its cut edge is not seen.
const AROUND: f64 = 1.2;

/// A plane as the four numbers of its equation.
type Side = [f64; 4];

#[cfg(test)]
thread_local! {
    /// How many points [`Scene3dView::nearest_on`] has put on the screen.
    pub(super) static SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn inside([a, b, c, d]: Side, [x, y, z]: V3) -> f64 {
    a * x + b * y + c * z + d
}

impl Scene3dView {
    /// What the last frame shows of the scene, with a little around it: in front of the nearest depth
    /// and between the four borders.
    fn sides(&self) -> [Side; 5] {
        let (_, m) = self.picture.last;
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
    pub fn project_segment(&self, line: [V3; 2]) -> Option<[Pos2; 2]> {
        self.project_part(line).map(|(ends, _)| ends)
    }

    /// The same with where on the line that part begins and ends, from 0 to 1. This is how lines are cut
    /// for drawing them and for finding them alike, so an end behind the eye takes nothing else away.
    pub(super) fn project_part(&self, [p, q]: [V3; 2]) -> Option<([Pos2; 2], [f64; 2])> {
        let part = part_within(&self.sides(), [p, q])?;
        let [from, to] = part.map(|t| self.project(lerp(p, q, t).map(|v| v as f32)));
        Some(([from?, to?], part))
    }

    /// The place of a line, given in the frame that `place` moves, that is nearest to a point of the
    /// screen, and how far it is from that. Only the part of the line in the picture counts.
    pub(super) fn nearest_on(&self, line: &[V3], place: &Transform, at: Pos2) -> Option<(f32, V3)> {
        let sides = self.sides();
        let mut best: Option<(f32, V3)> = None;
        let mut before = None;
        for p in line {
            #[cfg(test)]
            SEEN.set(SEEN.get() + 1);
            let b = place.point(*p);
            let here = (b, self.seen_at(b));
            let Some((a, seen_a)) = before.replace(here) else {
                continue;
            };
            let Some([from, to]) = part_within(&sides, [a, b]) else {
                continue;
            };
            let end = |t: f64, seen| {
                if t > 0.0 && t < 1.0 {
                    self.seen_at(lerp(a, b, t))
                } else {
                    seen
                }
            };
            let (Some((p, near)), Some((q, far))) = (end(from, seen_a), end(to, here.1)) else {
                continue;
            };
            let (nearest, t) = along_segment(at, p, q);
            // Even steps on the screen are longer in space where it is farther.
            let along = f64::from(t * near / ((1.0 - t) * far + t * near));
            let off = nearest.distance(at);
            if best.is_none_or(|(least, _)| off < least) {
                best = Some((off, lerp(a, b, from + (to - from) * along)));
            }
        }
        best
    }

    /// Screen position of a point and its depth, for a place between two of them.
    fn seen_at(&self, p: V3) -> Option<(Pos2, f32)> {
        let (_, m) = self.picture.last;
        let q = p.map(|v| v as f32);
        let w = m[3] * q[0] + m[7] * q[1] + m[11] * q[2] + m[15];
        Some((self.project(q)?, w))
    }
}

/// Where the part of a line that is inside of all sides begins and ends, from 0 to 1.
fn part_within(sides: &[Side], [p, q]: [V3; 2]) -> Option<[f64; 2]> {
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for side in sides {
        let (at_p, at_q) = (inside(*side, p), inside(*side, q));
        if at_p < 0.0 && at_q < 0.0 {
            return None;
        }
        if at_p < 0.0 {
            from = from.max(at_p / (at_p - at_q));
        } else if at_q < 0.0 {
            to = to.min(at_p / (at_p - at_q));
        }
    }
    (from <= to).then_some([from, to])
}
