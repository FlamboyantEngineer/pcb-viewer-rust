//! The cube in the corner of the 3D view that tells how it is turned, and turns it.

use ecad_draw::Anchor;
use ecad_draw::font::{Metrics, StrokeStyle, layout};
use ecad_model::geometry::{HAlign, VAlign};
use egui::{
    Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, vec2,
};

use super::flat::flat_polygon;
use super::{OrbitCamera, Scene3dView, ViewPreset, cross, dot};

/// The side of the square that the cube turns in, in points.
const ROOM: f32 = 140.0;
/// The least width and height of a view with a cube, in points.
const SMALLEST: f32 = 200.0;
/// Half a side of the cube in points: its corners, the axes and the arrows stay within the room.
const HALF: f32 = 27.0;
/// Where the lines of the axes run beside the cube, with half a side as 1.
const BESIDE: f32 = 1.12;
/// Where the line of an axis ends and where its name is, from the middle of the cube.
const AXIS_END: f32 = 1.5;
/// From the end of the line of an axis to its name.
const TO_NAME: f32 = 0.27;
/// The farthest from the middle of the cube that a name is, to a side of the screen or up and down.
const NAME_REACH: f32 = 2.35;
/// Room around the middle of a name.
const NAME_ROOM: f32 = 0.24;
/// The axes: the name, the way and the colour.
const AXES: [(&str, usize, Color32); 3] = [
    ("X", 0, Color32::from_rgb(0xe5, 0x48, 0x4d)),
    ("Y", 1, Color32::from_rgb(0x30, 0xa4, 0x6c)),
    ("Z", 2, Color32::from_rgb(0x3e, 0x7b, 0xfa)),
];
/// Where the middle of a side ends and its edges begin, with half a side as 1.
const INNER: f32 = 0.56;
/// Height of the capitals on the sides, with half a side as 1.
const CAPITALS: f32 = 0.34;

/// One of the 26 places of the cube and the view from there: one number that is not 0 for a side, two
/// for an edge and three for a corner. `[0, -1, 0]` is the front, `[1, -1, 1]` the corner above its
/// right end.
pub type CubePlace = [i8; 3];

/// An arrow beside the view cube while the view is straight at a side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CubeArrow {
    /// Shows the side that lies above the one in view, a quarter turn away.
    Up,
    /// The one below.
    Down,
    /// The one to the left.
    Left,
    /// The one to the right.
    Right,
    /// Turns the picture a quarter counter-clockwise.
    CounterClockwise,
    /// Turns the picture a quarter clockwise.
    Clockwise,
}

impl CubeArrow {
    /// All of them.
    pub const ALL: [Self; 6] = [
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::CounterClockwise,
        Self::Clockwise,
    ];

    /// The place of the middle from the middle of the cube, in points, and the side of the square that
    /// takes a click.
    fn place(self) -> (Vec2, f32) {
        let (way, side) = match self {
            Self::Up => (vec2(0.0, -1.45), 20.0),
            Self::Down => (vec2(0.0, 1.45), 20.0),
            Self::Left => (vec2(-1.45, 0.0), 20.0),
            Self::Right => (vec2(1.45, 0.0), 20.0),
            Self::CounterClockwise => (arc(66.0), 24.0),
            Self::Clockwise => (arc(24.0), 24.0),
        };
        (way * HALF, side)
    }

    /// The head, and the line to it of an arrow that is bent.
    fn drawing(self) -> ([Vec2; 3], Vec<Vec2>) {
        let straight = |way: Vec2| {
            let base = way * 1.6;
            let across = way.rot90() * 0.28;
            [way * 1.3, base + across, base - across]
        };
        let bent = |from: f32, to: f32| {
            let steps = (0..=8u8).map(|i| arc(from + (to - from) * f32::from(i) / 8.0));
            let along = arc(to).rot90().normalized() * if to > from { 1.0 } else { -1.0 };
            let out = arc(to).normalized() * 0.2;
            let head = [arc(to) + along * 0.32, arc(to) + out, arc(to) - out];
            (head, steps.collect())
        };
        match self {
            Self::Up => (straight(vec2(0.0, -1.0)), Vec::new()),
            Self::Down => (straight(vec2(0.0, 1.0)), Vec::new()),
            Self::Left => (straight(vec2(-1.0, 0.0)), Vec::new()),
            Self::Right => (straight(vec2(1.0, 0.0)), Vec::new()),
            Self::CounterClockwise => bent(52.0, 76.0),
            Self::Clockwise => bent(38.0, 14.0),
        }
    }
}

/// A point of the circle on which the bent arrows lie, counter-clockwise from the right on the screen,
/// with half a side of the cube as 1.
fn arc(degrees: f32) -> Vec2 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    vec2(cos, -sin) * 1.95
}

/// The way along an axis that is nearest to a direction.
fn nearest(way: [f32; 3]) -> CubePlace {
    let most = way.iter().fold(0.0, |most: f32, v| most.max(v.abs()));
    let mut found = false;
    way.map(|v| {
        if found || v.abs() < most {
            return 0;
        }
        found = true;
        if v < 0.0 { -1 } else { 1 }
    })
}

/// A point of the line of an axis: all of them pass the same corner, front left and below.
fn axis_point(axis: usize, along: f32) -> [f32; 3] {
    let mut p = [-BESIDE; 3];
    p[axis] = along;
    p
}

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
    /// along the diagonal at a corner, upright. The target and the distance stay. `[0; 3]` changes nothing.
    pub fn look_from(&mut self, place: CubePlace) {
        let [x, y, z] = place.map(|v| f32::from(v.signum()));
        let level = x.hypot(y);
        if level > 0.0 {
            self.yaw = y.atan2(x).to_degrees();
            self.pitch = z.atan2(level).to_degrees();
            self.roll = 0.0;
        } else if z > 0.0 {
            self.preset(ViewPreset::Top);
        } else if z < 0.0 {
            self.preset(ViewPreset::Bottom);
        }
    }

    /// Looks straight at the side `out` of the cube with the way `up` to the top.
    fn look_at_side(&mut self, out: CubePlace, up: CubePlace) {
        self.look_from(out);
        let up = up.map(f32::from);
        if out[2] == 0 {
            let (_, _, to_right, to_top) = self.basis();
            let roll = (-dot(up, to_right)).atan2(dot(up, to_top)).to_degrees();
            // A quarter turn is a whole number, and upright is 0.
            self.roll = roll.round() + 0.0;
        } else {
            // From above and below, the angle about Z turns the picture.
            let way = -f32::from(out[2]);
            self.yaw = (up[1] * way).atan2(up[0] * way).to_degrees();
        }
    }

    /// Turns by a quarter from the side of the view cube that is nearest, as its arrows do. The target
    /// and the distance stay.
    pub fn turn_quarter(&mut self, arrow: CubeArrow) {
        let (_, forward, _, up) = self.basis();
        let out = nearest(forward.map(|v| -v));
        // The way up lies in the side also when the view is a little off.
        let up = nearest([0, 1, 2].map(|k| if out[k] == 0 { up[k] } else { 0.0 }));
        let right = nearest(cross(up.map(f32::from), out.map(f32::from)));
        let back = |way: CubePlace| way.map(|v| -v);
        let (out, up) = match arrow {
            CubeArrow::Up => (up, back(out)),
            CubeArrow::Down => (back(up), out),
            CubeArrow::Left => (back(right), up),
            CubeArrow::Right => (right, up),
            CubeArrow::CounterClockwise => (out, right),
            CubeArrow::Clockwise => (out, back(right)),
        };
        self.look_at_side(out, up);
    }
}

impl Scene3dView {
    /// The square of the view cube within a view: its upper right corner.
    #[must_use]
    pub fn view_cube_room(rect: Rect) -> Rect {
        let side = Vec2::splat(ROOM);
        Rect::from_min_size(rect.right_top() + vec2(-ROOM - 6.0, 6.0), side)
    }

    /// Whether the cube is shown in a view of this size. In a smaller one it would cover what it turns.
    fn has_cube(&self, rect: Rect) -> bool {
        self.view_cube && rect.size().min_elem() >= SMALLEST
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

    /// Whether the view is straight at a side of the cube, or turns there: the arrows take the place of the
    /// axes, and stay while they are clicked one after the other.
    fn is_square_on(&self) -> bool {
        let (_, forward, _, _) = self.settled_camera().basis();
        forward.iter().any(|v| v.abs() > 0.9999)
    }

    /// The middle of an arrow beside the view cube, as in the last frame. `None` while there are none,
    /// for the view is not straight at a side.
    pub fn view_cube_arrow_position(&self, arrow: CubeArrow) -> Option<Pos2> {
        let room = Self::view_cube_room(self.last.0);
        self.is_square_on().then(|| room.center() + arrow.place().0)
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
        self.cube_arrow_hot = None;
        if !self.has_cube(rect) {
            return;
        }
        let room = Self::view_cube_room(rect);
        if self.is_square_on() {
            for arrow in CubeArrow::ALL {
                let (middle, side) = arrow.place();
                let area = Rect::from_center_size(room.center() + middle, Vec2::splat(side));
                let id = ui.scope_id().with(("view cube", arrow as u8));
                let response = ui.interact(area.intersect(rect), id, Sense::click());
                if response.hovered() {
                    self.cube_arrow_hot = Some(arrow);
                    ui.set_cursor_icon(CursorIcon::PointingHand);
                }
                if response.clicked() {
                    let mut goal = self.settled_camera();
                    goal.turn_quarter(arrow);
                    self.glide_to(ui, &goal);
                    return;
                }
            }
        }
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
        // What passes under the pointer during a turn is not meant.
        self.cube_hot = hot.filter(|_| self.turn.is_none());
        ui.set_cursor_icon(CursorIcon::PointingHand);
        if let Some(place) = hot.filter(|_| response.clicked()) {
            let mut goal = self.camera;
            goal.look_from(place);
            self.glide_to(ui, &goal);
        }
    }

    /// Draws the cube over the scene.
    pub(super) fn paint_cube(&self, ui: &Ui, rect: Rect) {
        if !self.has_cube(rect) {
            return;
        }
        let painter = ui.painter_at(rect);
        let room = Self::view_cube_room(rect);
        let visuals = ui.visuals();
        let ink = visuals.strong_text_color();
        let edge = Stroke::new(1.0, visuals.weak_text_color());
        let (_, forward, _, _) = self.camera.basis();
        let is_square_on = self.is_square_on();
        if is_square_on {
            self.paint_arrows(&painter, room, visuals);
        } else {
            self.paint_axes(&painter, room, false);
        }
        for (name, axes) in self.seen_sides() {
            let [out, ..] = axes;
            let facing = -dot(out.map(f32::from), forward);
            let base = visuals.window_fill;
            // A side that is seen at a slant is a little nearer to the ink.
            let fill = base.lerp_to_gamma(ink, 0.05 + 0.13 * (1.0 - facing));
            let square = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
            let outline = square.map(|(x, y)| self.cube_point(room, on(axes, x, y)));
            painter.add(flat_polygon(outline.to_vec(), fill, edge));
            for (_, corners) in cells(axes).filter(|(place, _)| Some(*place) == self.cube_hot) {
                let corners = corners.map(|p| self.cube_point(room, p)).to_vec();
                let hot = visuals.selection.bg_fill;
                painter.add(flat_polygon(corners, hot, Stroke::NONE));
            }
            self.paint_name(
                &painter,
                room,
                (name, axes),
                ink.gamma_multiply(facing.sqrt()),
            );
        }
        if !is_square_on {
            self.paint_axes(&painter, room, true);
        }
    }

    /// The end of the line of an axis from the corner where they all begin, front left and below, and
    /// whether the line is before the cube. A line behind the cube goes on until its name comes out.
    /// `None` when it would leave the room of the cube before.
    fn axis_end(&self, axis: usize) -> Option<(f32, bool)> {
        let (_, forward, right, up) = self.camera.basis();
        // A line beside the cube is before it when it lies beyond a side that is seen.
        let is_before = [0, 1, 2]
            .into_iter()
            .any(|k| k != axis && forward[k] > 0.02);
        if is_before {
            return Some((AXIS_END, true));
        }
        let room = Self::view_cube_room(Rect::ZERO);
        let ends = (0..60u8).map(|step| 1.2 + 0.05 * f32::from(step));
        let is_clear = |name: [f32; 3]| {
            let middle = self.cube_point(room, name);
            (0..8u8).all(|k| {
                let around = Vec2::angled(f32::from(k) * std::f32::consts::FRAC_PI_4);
                let p = middle + around * NAME_ROOM * HALF;
                self.cube_place_at(room, p).is_none()
            })
        };
        let is_near = |name: [f32; 3]| {
            let (x, y) = (dot(name, right), dot(name, up));
            x.abs().max(y.abs()) <= NAME_REACH
        };
        let found = ends
            .map(|end| (end, axis_point(axis, end + TO_NAME)))
            .find(|(_, name)| is_clear(*name))
            .filter(|(_, name)| is_near(*name))
            .map(|(end, _)| (end, false));
        // One that comes straight at the viewer ends before the cube.
        found.or_else(|| (forward[axis] < -0.75).then_some((AXIS_END, true)))
    }

    /// Draws the axes that are before the cube, or those behind it.
    fn paint_axes(&self, painter: &Painter, room: Rect, before: bool) {
        for (name, axis, color) in AXES {
            let Some((end, _)) = self.axis_end(axis).filter(|(_, is)| *is == before) else {
                continue;
            };
            let at = |along: f32| self.cube_point(room, axis_point(axis, along));
            painter.line_segment([at(-BESIDE), at(end)], Stroke::new(1.8, color));
            let font = FontId::proportional(12.0);
            painter.text(at(end + TO_NAME), Align2::CENTER_CENTER, name, font, color);
        }
    }

    fn paint_arrows(&self, painter: &Painter, room: Rect, visuals: &egui::Visuals) {
        for arrow in CubeArrow::ALL {
            let color = if self.cube_arrow_hot == Some(arrow) {
                visuals.hyperlink_color
            } else {
                visuals.text_color().gamma_multiply(0.8)
            };
            let place = |p: Vec2| room.center() + p * HALF;
            let (head, line) = arrow.drawing();
            let head = head.map(place).to_vec();
            painter.add(Shape::convex_polygon(head, color, Stroke::NONE));
            if !line.is_empty() {
                let line = line.into_iter().map(place).collect();
                painter.add(Shape::line(line, Stroke::new(3.0, color)));
            }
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
    fn a_small_view_has_no_cube() {
        let mut view = Scene3dView::new(std::sync::Arc::default());
        let of = |w: f32, h: f32| Rect::from_min_size(Pos2::ZERO, vec2(w, h));
        assert!(!view.has_cube(of(400.0, 400.0)), "off at first");
        view.view_cube = true;
        assert!(view.has_cube(of(200.0, 400.0)));
        assert!(!view.has_cube(of(190.0, 400.0)) && !view.has_cube(of(400.0, 190.0)));
    }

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

    /// PV-V3D-3.9
    #[test]
    fn an_arrow_brings_the_side_it_stands_at() {
        let sides = SIDES.map(|(_, out, ..)| out);
        for from in sides {
            for arrow in CubeArrow::ALL {
                let mut camera = OrbitCamera::default();
                camera.look_from(from);
                let (_, forward, right, up) = camera.basis();
                camera.turn_quarter(arrow);
                let (_, new_forward, new_right, new_up) = camera.basis();
                let is = |a: [f32; 3], b: [f32; 3]| dot(a, b) > 0.9999;
                let back = |v: [f32; 3]| v.map(|v| -v);
                // What is ahead, to the right and up afterwards, in the ways of before.
                let expected = match arrow {
                    CubeArrow::Up => [back(up), right, forward],
                    CubeArrow::Down => [up, right, back(forward)],
                    CubeArrow::Left => [right, back(forward), up],
                    CubeArrow::Right => [back(right), forward, up],
                    CubeArrow::CounterClockwise => [forward, back(up), right],
                    CubeArrow::Clockwise => [forward, up, back(right)],
                };
                let got = [new_forward, new_right, new_up];
                for (got, expected) in got.into_iter().zip(expected) {
                    assert!(
                        is(got, expected),
                        "{from:?} {arrow:?}: {got:?} {expected:?}"
                    );
                }
            }
        }
    }

    /// PV-V3D-3.9
    #[test]
    fn four_arrows_the_same_way_come_back_and_a_side_is_upright_again() {
        for arrow in CubeArrow::ALL {
            let mut camera = OrbitCamera::default();
            camera.look_from([0, -1, 0]);
            let before = camera.basis();
            for _ in 0..4 {
                camera.turn_quarter(arrow);
            }
            assert!(dot(camera.basis().3, before.3) > 0.9999, "{arrow:?}");
            assert!(dot(camera.basis().1, before.1) > 0.9999, "{arrow:?}");
            camera.turn_quarter(CubeArrow::Clockwise);
            assert_eq!(camera.roll.abs(), 90.0);
            camera.look_from([0, -1, 0]);
            assert_eq!(camera.roll, 0.0);
        }
    }

    /// PV-V3D-3.9
    #[test]
    fn a_drag_takes_what_is_in_front_along_also_when_the_picture_is_turned() {
        for roll in [0.0, 90.0, 180.0, -90.0] {
            for drag in [vec2(10.0, 0.0), vec2(0.0, 10.0)] {
                let mut camera = OrbitCamera::default();
                camera.look_from([1, 0, 0]);
                camera.roll = roll;
                let front = camera.basis().1.map(|v| -v);
                camera.orbit(drag);
                let (_, _, right, up) = camera.basis();
                let moved = vec2(dot(front, right), -dot(front, up));
                assert!(
                    moved.normalized().dot(drag.normalized()) > 0.999,
                    "{roll} {moved:?}"
                );
            }
        }
    }

    /// PV-V3D-3.9
    #[test]
    fn the_names_of_the_axes_come_out_from_behind_the_cube() {
        let room = Scene3dView::view_cube_room(Rect::ZERO);
        let mut view = Scene3dView::new(super::super::Scene3dData::default().into());
        for yaw in (0..360u16).step_by(15) {
            for pitch in [-60, -35, -10, 0, 10, 35, 60i8] {
                view.camera.yaw = f32::from(yaw) + 1.0;
                view.camera.pitch = f32::from(pitch);
                let (_, forward, _, _) = view.camera.basis();
                for (name, axis, _) in AXES {
                    let Some((end, is_before)) = view.axis_end(axis) else {
                        // Only one that goes nearly straight away from the viewer.
                        assert!(forward[axis] > 0.75, "{name} at {yaw} {pitch}");
                        continue;
                    };
                    let at = view.cube_point(room, axis_point(axis, end + TO_NAME));
                    let is_hidden = !is_before && view.cube_place_at(room, at).is_some();
                    assert!(!is_hidden, "{name} at {yaw} {pitch}");
                    assert!(room.contains(at), "{name} at {yaw} {pitch}: {at:?}");
                }
            }
        }
        // The first look at a scene has all three.
        view.camera = OrbitCamera::default();
        assert!(
            AXES.iter()
                .all(|(_, axis, _)| view.axis_end(*axis).is_some())
        );
    }
}
