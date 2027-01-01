//! Ways between two places of a board, such as its shortest creepage path, on the picture of both views
//! (`specs/SPACING.md`, PV-SPACE-4).

use ecad_model::layer::Side;
use ecad_scene::Scene3dData;
use ecad_scene::spacing::ScenePath;
use egui::{Align2, Color32, Painter, Pos2, Shape, Stroke, vec2};
use pcb_scene3d::spacing::SpacingPath;

use crate::plate::Plate;

/// Width of the line, in points, and that of its dark rim on each side.
const LINE: (f32, f32) = (2.4, 1.2);
/// Length of a dash, and of the gap after it.
const DASH: (f32, f32) = (6.0, 5.0);
/// Radius of the dot at each end, and of the ring where the way leaves a face.
const DOT: f32 = 3.5;
const RING: f32 = 5.0;
const TEXT: f32 = 13.0;
/// Ends of two legs that are this near to each other are one corner, in points.
const MEET: f32 = 0.01;
/// Heights that are this near to each other are the same, millimetres.
const LEVEL: f64 = 1e-6;

/// A way on or around a board, drawn over the picture ([`DrawingView::routes`](crate::DrawingView::routes),
/// [`Scene3dView::routes`](crate::Scene3dView::routes)). What runs on the side of the board that is not seen
/// is dashed.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// The instance whose board it is on, 0 for the scene's own. Only a 3D view looks at it.
    pub instance: u32,
    /// Its corners: x and y in millimetres of the board, and the height above the middle of the board.
    pub points: Vec<[f64; 3]>,
    /// Colour of the line.
    pub color: Color32,
    /// Text beside its middle, such as its length.
    pub label: Option<String>,
}

impl Route {
    /// A way that [`SpacingFinder`](pcb_scene3d::spacing::SpacingFinder) found, without a label.
    pub fn new(path: &SpacingPath, color: Color32) -> Self {
        Self {
            instance: 0,
            points: path.points.clone(),
            color,
            label: None,
        }
    }

    /// A way that [`spacing`](crate::spacing::spacing) found in a scene, without a label. It lies on the board of
    /// `instance` and goes along with it, such as the instance that the way starts at. `None` for one that is not
    /// there.
    pub fn in_scene(
        scene: &Scene3dData,
        path: &ScenePath,
        instance: u32,
        color: Color32,
    ) -> Option<Self> {
        let points = path.points.iter();
        let points = points.map(|p| scene.to_board_of(instance, *p));
        Some(Self {
            instance,
            points: points.collect::<Option<_>>()?,
            color,
            label: None,
        })
    }

    /// The same with a text beside its middle.
    #[must_use]
    pub fn labelled(self, label: impl Into<String>) -> Self {
        Self {
            label: Some(label.into()),
            ..self
        }
    }

    /// Halfway along it.
    fn middle(&self) -> Option<[f64; 3]> {
        let long = |[p, q]: &[[f64; 3]; 2]| {
            let way = [0, 1, 2].map(|i| q[i] - p[i]);
            way[0].hypot(way[1]).hypot(way[2])
        };
        let mut left = self.points.array_windows().map(long).sum::<f64>() / 2.0;
        for leg in self.points.array_windows::<2>() {
            let whole = long(leg);
            if left <= whole && whole > 0.0 {
                let [p, q] = leg;
                return Some([0, 1, 2].map(|i| p[i] + (q[i] - p[i]) * left / whole));
            }
            left -= whole;
        }
        self.points.last().copied()
    }

    /// Draws it for a view of the side `seen`. `at` gives the place of a point on the screen and `cut` the part
    /// of a leg in the picture. `taken` are the labels that are there already.
    pub(crate) fn paint(
        &self,
        painter: &Painter,
        seen: Side,
        at: impl Fn([f64; 3]) -> Option<Pos2>,
        cut: impl Fn([[f64; 3]; 2]) -> Option<[Pos2; 2]>,
        plate: [Color32; 2],
        taken: &mut Vec<egui::Rect>,
    ) {
        if !self.points.iter().flatten().all(|v| v.is_finite()) {
            return;
        }
        let climbs = |[p, q]: &[[f64; 3]; 2]| (p[2] - q[2]).abs() > LEVEL;
        let is_behind = |leg: &[[f64; 3]; 2]| {
            let is_below = leg[0][2] < 0.0;
            !climbs(leg) && leg[0][2] != 0.0 && is_below == (seen == Side::Top)
        };
        // Where it leaves a height or comes to one, and not each corner of a round wall between.
        let turns = || {
            let legs: Vec<bool> = self.points.array_windows().map(climbs).collect();
            let last = legs.len();
            let climbs = move |i: usize| legs.get(i).copied().unwrap_or(false);
            let is_turn = move |i: &usize| {
                let before = *i > 0 && climbs(*i - 1);
                before != climbs(*i) || *i == last && before
            };
            (0..=last).filter(is_turn)
        };
        // The legs in the picture. Those behind that follow each other are one line, so that the dashes go on
        // around its corners.
        let mut lines: Vec<(bool, Vec<Pos2>)> = Vec::new();
        for leg in self.points.array_windows::<2>() {
            let Some([from, to]) = cut(*leg) else {
                continue;
            };
            let is_behind = is_behind(leg);
            match lines.last_mut() {
                Some((true, line))
                    if is_behind && line.last().is_some_and(|p| p.distance(from) < MEET) =>
                {
                    line.push(to);
                }
                _ => lines.push((is_behind, vec![from, to])),
            }
        }
        let ends = || self.points.first().into_iter().chain(self.points.last());
        for (more, color) in [(LINE.1, plate[1]), (0.0, self.color)] {
            let line = Stroke::new(LINE.0 + 2.0 * more, color);
            for (is_behind, points) in &lines {
                if *is_behind {
                    painter.extend(Shape::dashed_line(points, line, DASH.0, DASH.1));
                } else {
                    for ends in points.array_windows::<2>() {
                        painter.line_segment(*ends, line);
                    }
                }
            }
            let ring = Stroke::new(1.5 + 2.0 * more, color);
            for place in turns().filter_map(|i| at(*self.points.get(i)?)) {
                painter.circle_stroke(place, RING, ring);
            }
            for end in ends().filter_map(|p| at(*p)) {
                painter.circle_filled(end, DOT + more, color);
            }
        }
        let is_seen = match self.points.as_slice() {
            [only] => at(*only).is_some_and(|p| painter.clip_rect().contains(p)),
            _ => !lines.is_empty(),
        };
        let middle = self.middle().filter(|_| is_seen).and_then(at);
        if let Some((label, middle)) = self.label.clone().zip(middle) {
            let beside = middle + vec2(10.0, -8.0);
            Plate::new(painter, (label, TEXT), plate, Align2::LEFT_BOTTOM, beside)
                .clear_of(taken, painter.clip_rect())
                .edged(self.color)
                .paint(painter);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_is_halfway_along_the_legs() {
        let route = |points: &[[f64; 3]]| Route {
            instance: 0,
            points: points.to_vec(),
            color: Color32::RED,
            label: None,
        };
        let bent = route(&[[0.0, 0.0, 1.0], [2.0, 0.0, 1.0], [2.0, 6.0, 1.0]]);
        assert_eq!(bent.middle(), Some([2.0, 2.0, 1.0]));
        assert_eq!(route(&[[1.0, 2.0, 3.0]]).middle(), Some([1.0, 2.0, 3.0]));
        assert_eq!(route(&[]).middle(), None);
    }
}
