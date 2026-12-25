//! The cube in the corner of the 3D view that tells how it is turned, and turns it.

use ecad_draw::Anchor;
use ecad_draw::font::{Metrics, StrokeStyle, layout};
use ecad_model::geometry::{HAlign, VAlign};
use egui::{Color32, CursorIcon, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, vec2};

use super::{OrbitCamera, Scene3dView, ViewPreset, cross, dot};

/// The side of the square that the cube turns in, in points.
const ROOM: f32 = 104.0;
/// Half a side of the cube in points: its corners stay within the room.
const HALF: f32 = 29.0;
/// Where the middle of a side ends and its edges begin, with half a side as 1.
const INNER: f32 = 0.56;
/// Height of the capitals on the sides, with half a side as 1.
const CAPITALS: f32 = 0.34;

/// One of the 26 places of the cube and the view from there: one number that is not 0 for a side, two
/// for an edge and three for a corner. `[0, -1, 0]` is the front, `[1, -1, 1]` the corner above its
/// right end.
pub type CubePlace = [i8; 3];

/// The sides: the name, the way out, and the ways to the right and up of who looks at it.
const SIDES: [(&str, CubePlace, CubePlace, CubePlace); 6] = [
    ("TOP", [0, 0, 1], [1, 0, 0], [0, 1, 0]),
    ("BOTTOM", [0, 0, -1], [1, 0, 0], [0, -1, 0]),
    ("FRONT", [0, -1, 0], [1, 0, 0], [0, 0, 1]),
    ("BACK", [0, 1, 0], [-1, 0, 0], [0, 0, 1]),
    ("RIGHT", [1, 0, 0], [0, 1, 0], [0, 0, 1]),
    ("LEFT", [-1, 0, 0], [0, -1, 0], [0, 0, 1]),
];

/// `out + right * x + up * y`.
fn on([out, right, up]: [CubePlace; 3], x: f32, y: f32) -> [f32; 3] {
    [0, 1, 2].map(|k| f32::from(out[k]) + f32::from(right[k]) * x + f32::from(up[k]) * y)
}

/// The nine parts of a side: what each stands for, and its corners in turning order.
fn cells(axes: [CubePlace; 3]) -> impl Iterator<Item = (CubePlace, [[f32; 3]; 4])> {
    const PARTS: [(i8, f32, f32); 3] = [(-1, -1.0, -INNER), (0, -INNER, INNER), (1, INNER, 1.0)];
    let [out, right, up] = axes;
    PARTS.into_iter().flat_map(move |(x, x0, x1)| {
        PARTS.into_iter().map(move |(y, y0, y1)| {
            let place = [0, 1, 2].map(|k| out[k] + right[k] * x + up[k] * y);
            let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
            (place, corners.map(|(x, y)| on(axes, x, y)))
        })
    })
}

/// Whether a point is within a polygon without dents.
fn is_within(polygon: &[Pos2; 4], p: Pos2) -> bool {
    let [a, b, c, d] = *polygon;
    let sides = [(a, b), (b, c), (c, d), (d, a)].map(|(from, to)| {
        let (along, to_p) = (to - from, p - from);
        along.x * to_p.y - along.y * to_p.x
    });
    sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
}

impl OrbitCamera {
    /// Looks at the target from a place of the cube: straight at a side, at 45 degrees over an edge and
    /// along the diagonal at a corner. The target and the distance stay. `[0; 3]` changes nothing.
    pub fn look_from(&mut self, place: CubePlace) {
        let [x, y, z] = place.map(|v| f32::from(v.signum()));
        let level = x.hypot(y);
        if level > 0.0 {
            self.yaw = y.atan2(x).to_degrees();
            self.pitch = z.atan2(level).to_degrees();
        } else if z > 0.0 {
            self.preset(ViewPreset::Top);
        } else if z < 0.0 {
            self.preset(ViewPreset::Bottom);
        }
    }
}

impl Scene3dView {
    /// The square of the view cube within a view: its upper right corner.
    #[must_use]
    pub fn view_cube_room(rect: Rect) -> Rect {
        let side = Vec2::splat(ROOM);
        Rect::from_min_size(rect.right_top() + vec2(-ROOM - 6.0, 6.0), side)
    }

    /// The sides of the cube that are seen, as their axes.
    fn seen_sides(&self) -> impl Iterator<Item = (&'static str, [CubePlace; 3])> {
        let (_, forward, _, _) = self.camera.basis();
        SIDES.into_iter().filter_map(move |(name, out, right, up)| {
            (dot(out.map(f32::from), forward) < -0.02).then_some((name, [out, right, up]))
        })
    }

    /// Where a point of the cube is on the screen.
    fn cube_point(&self, room: Rect, p: [f32; 3]) -> Pos2 {
        let (_, forward, right, _) = self.camera.basis();
        let up = cross(right, forward);
        room.center() + vec2(dot(p, right), -dot(p, up)) * HALF
    }

    fn cube_place_at(&self, room: Rect, at: Pos2) -> Option<CubePlace> {
        let mut all = self.seen_sides().flat_map(|(_, axes)| cells(axes));
        all.find(|(_, corners)| is_within(&corners.map(|p| self.cube_point(room, p)), at))
            .map(|(place, _)| place)
    }

    /// A point of the screen where a click takes a place of the view cube, as in the last frame. `None`
    /// for a place on the far side.
    pub fn view_cube_position(&self, place: CubePlace) -> Option<Pos2> {
        let room = Self::view_cube_room(self.last.0);
        let mut all = self.seen_sides().flat_map(|(_, axes)| cells(axes));
        let (_, corners) = all.find(|(own, _)| *own == place)?;
        let seen = corners.map(|p| self.cube_point(room, p).to_vec2());
        let middle = seen.into_iter().fold(Vec2::ZERO, |sum, p| sum + p) / 4.0;
        Some(middle.to_pos2())
    }

    /// Turns the camera when the cube is clicked. It lies over the view, which gets nothing of that.
    pub(super) fn click_cube(&mut self, ui: &Ui, rect: Rect) {
        self.cube_hot = None;
        if !self.view_cube {
            return;
        }
        let room = Self::view_cube_room(rect);
        let at = ui.input(|i| i.pointer.interact_pos());
        let hot = at.and_then(|p| self.cube_place_at(room, p));
        let id = ui.scope_id().with("view cube");
        // Beside the cube the view under it is free. It takes its place also while no pointer is over
        // it, for a finger comes without a warning.
        let corners = self.seen_sides().flat_map(|(_, axes)| cells(axes));
        let seen = corners.flat_map(|(_, all)| all.map(|p| self.cube_point(room, p)));
        let area = seen.fold(Rect::NOTHING, |area, p| area.union(Rect::from_pos(p)));
        let response = ui.interact(area.intersect(rect), id, Sense::click());
        if !response.hovered() {
            return;
        }
        self.cube_hot = hot;
        ui.set_cursor_icon(CursorIcon::PointingHand);
        if let Some(place) = hot.filter(|_| response.clicked()) {
            self.camera.look_from(place);
        }
    }

    /// Draws the cube over the scene.
    pub(super) fn paint_cube(&self, ui: &Ui, rect: Rect) {
        if !self.view_cube {
            return;
        }
        let painter = ui.painter_at(rect);
        let room = Self::view_cube_room(rect);
        let visuals = ui.visuals();
        let ink = visuals.strong_text_color();
        let edge = Stroke::new(1.0, visuals.weak_text_color());
        let (_, forward, _, _) = self.camera.basis();
        for (name, axes) in self.seen_sides() {
            let [out, ..] = axes;
            let facing = -dot(out.map(f32::from), forward);
            let base = visuals.window_fill;
            // A side that is seen at a slant is a little nearer to the ink.
            let fill = base.lerp_to_gamma(ink, 0.05 + 0.13 * (1.0 - facing));
            let square = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
            let outline = square.map(|(x, y)| self.cube_point(room, on(axes, x, y)));
            painter.add(Shape::convex_polygon(outline.to_vec(), fill, edge));
            for (_, corners) in cells(axes).filter(|(place, _)| Some(*place) == self.cube_hot) {
                let corners = corners.map(|p| self.cube_point(room, p)).to_vec();
                let hot = visuals.selection.bg_fill;
                painter.add(Shape::convex_polygon(corners, hot, Stroke::NONE));
            }
            self.paint_name(
                &painter,
                room,
                (name, axes),
                ink.gamma_multiply(facing.sqrt()),
            );
        }
    }

    /// The name of a side, lying on it.
    fn paint_name(
        &self,
        painter: &Painter,
        room: Rect,
        (name, axes): (&str, [CubePlace; 3]),
        color: Color32,
    ) {
        for line in letters(name) {
            let points = line
                .iter()
                .map(|[x, y]| self.cube_point(room, on(axes, *x, *y)));
            painter.add(Shape::line(points.collect(), Stroke::new(1.2, color)));
        }
    }
}

/// The strokes of a name around the middle of a side, X to the right and Y up.
fn letters(name: &str) -> Vec<Vec<[f32; 2]>> {
    let style = StrokeStyle {
        height: CAPITALS,
        width: CAPITALS * 0.8,
        thickness: 0.0,
        bold: false,
        italic: false,
        mirrored: false,
        rotation: 0.0,
        anchor: Anchor {
            h: HAlign::Center,
            v: VAlign::Middle,
        },
        metrics: Metrics::KiCad,
        fit: 0.0,
        line_spacing: 1.0,
    };
    layout(name, [0.0, 0.0], &style).strokes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-V3D-3.8
    #[test]
    fn each_place_of_the_cube_is_where_the_camera_goes() {
        let mut places = std::collections::BTreeSet::new();
        for (_, out, right, up) in SIDES {
            places.extend(cells([out, right, up]).map(|(place, _)| place));
        }
        assert_eq!(places.len(), 26);
        for place in places {
            let mut camera = OrbitCamera::default();
            camera.look_from(place);
            let (_, forward, ..) = camera.basis();
            let size = f32::from(place.iter().map(|v| v.abs()).sum::<i8>()).sqrt();
            let away = place.map(|v| f32::from(v) / size);
            assert!(dot(away, forward) < -0.99999, "{place:?} {camera:?}");
            assert_eq!(camera.distance, OrbitCamera::default().distance);
        }
    }

    /// PV-V3D-3.8
    #[test]
    fn the_names_are_read_from_left_to_right_and_upright() {
        for (name, out, right, up) in SIDES {
            let mut camera = OrbitCamera::default();
            camera.look_from(out);
            let (_, _, to_right, to_top) = camera.basis();
            assert!(dot(right.map(f32::from), to_right) > 0.99, "{name}");
            assert!(dot(up.map(f32::from), to_top) > 0.99, "{name}");
        }
    }

    /// PV-V3D-3.8
    #[test]
    fn the_letters_stand_on_their_feet() {
        // The bar of a T is its widest stroke and lies over the foot of the stem.
        let strokes = letters("T");
        let points = || strokes.iter().flatten();
        let wide = (strokes.iter().flat_map(|line| line.windows(2)))
            .find(|w| (w[0][0] - w[1][0]).abs() > CAPITALS * 0.4)
            .expect("a bar");
        let lowest = points().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        assert!(wide[0][1] > lowest + CAPITALS * 0.5, "{strokes:?}");
    }
}
