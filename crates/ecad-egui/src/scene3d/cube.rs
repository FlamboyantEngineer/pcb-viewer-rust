//! The cube in the corner of the 3D view that tells how it is turned, and turns it.

use std::borrow::Cow;

use ecad_draw::Anchor;
use ecad_draw::font::{Metrics, StrokeStyle, layout};
use ecad_model::geometry::{HAlign, VAlign};
use egui::response::Flags;
use egui::{
    Align2, Color32, CursorIcon, FontId, Painter, PointerButton, Pos2, Rect, Response, Shape,
    Stroke, Ui, Vec2, vec2,
};
use pcb_scene3d::math::{dot, normalize};

use super::camera::Direction;
use super::flat::{contains, flat_polygon};
use super::press::pressed_at;
use super::{Axis, CubeArrow, CubePlace, Projection, Scene3dLook, Scene3dView};
use crate::navigation::let_go_at;

/// The size at first: the side of the square that the cube turns in, in points. What has a length in
/// points here has it at this size.
const SIZE: f32 = 140.0;
/// Half a side of the cube in points: its corners, the axes and the arrows stay within the square.
const HALF: f32 = 27.0;
/// Two clicks that are nearer than this, in points, are at one place. egui tells double clicks by it too.
const SAME_PLACE: f32 = 6.0;
/// The widest that a name is from the middle of its side, with half a side as 1.
const NAME_HALF: f32 = 0.86;
/// Where the lines of the axes run beside the cube, with half a side as 1.
const BESIDE: f32 = 1.12;
/// Where the line of an axis ends and where its name is, from the middle of the cube.
const AXIS_END: f32 = 1.5;
/// From the end of the line of an axis to its name.
const TO_NAME: f32 = 0.27;
/// The farthest from the middle of the cube that the name of an axis is, to a side of the screen or up and down.
const NAME_REACH: f32 = 2.35;
/// Room around the middle of a name.
const NAME_ROOM: f32 = 0.24;
/// Where the middle of a side ends and its edges begin, with half a side as 1.
const INNER: f32 = 0.56;
/// Height of the capitals on the sides, with half a side as 1.
const CAPITALS: f32 = 0.34;
/// The least that a side faces the eye when it is seen.
const SEEN: f32 = 0.02;
/// The strongest perspective, as [`CubeFrame::closeness`]: that of a field of view of 36 degrees. In a stronger
/// one the name of an axis that leads away would not come out from behind the cube.
const CLOSEST: f32 = 0.18;

/// What the sides of the cube are called. Each stands on the side that looks that way in the scene, so a host
/// whose bodies have their front along X calls `right` the front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CubeNames {
    /// The side along Z.
    pub top: Cow<'static, str>,
    /// Against Z.
    pub bottom: Cow<'static, str>,
    /// Against Y.
    pub front: Cow<'static, str>,
    /// Along Y.
    pub back: Cow<'static, str>,
    /// Along X.
    pub right: Cow<'static, str>,
    /// Against X.
    pub left: Cow<'static, str>,
}

impl Default for CubeNames {
    /// The English names in capitals.
    fn default() -> Self {
        Self {
            top: "TOP".into(),
            bottom: "BOTTOM".into(),
            front: "FRONT".into(),
            back: "BACK".into(),
            right: "RIGHT".into(),
            left: "LEFT".into(),
        }
    }
}

impl CubeNames {
    fn of(&self, side: CubePlace) -> &str {
        match side {
            CubePlace::TOP => &self.top,
            CubePlace::BOTTOM => &self.bottom,
            CubePlace::FRONT => &self.front,
            CubePlace::BACK => &self.back,
            CubePlace::RIGHT => &self.right,
            _ => &self.left,
        }
    }
}

/// How the cube of [`Scene3dView::view_cube`] looks and where it is. Start from the default:
///
/// ```
/// # use ecad_egui::{Scene3dData, Scene3dView, ViewCube};
/// # let mut view = Scene3dView::new(Scene3dData::default().into());
/// let mut cube = ViewCube::default();
/// cube.corner = egui::Align2::LEFT_BOTTOM;
/// view.view_cube = Some(cube);
/// ```
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq)]
pub struct ViewCube {
    /// The corner of the view that it is in, the upper right one at first.
    pub corner: Align2,
    /// From the edges of the view to its square, in points: 6 at first.
    pub margin: Vec2,
    /// The side of the square that it turns in with its axes and arrows, in points: 140 at first. All of it
    /// grows with that.
    pub size: f32,
    /// The least width and height of a view that shows it, in points: 200 at first. In a smaller one it would
    /// cover what it turns.
    pub least_view: f32,
    /// The names of the sides. A long one is written smaller.
    pub names: CubeNames,
    /// Whether arrows take the place of the axes while the view is straight at a side.
    pub arrows: bool,
    /// Whether the axes X, Y and Z are shown beside it.
    pub axes: bool,
}

impl Default for ViewCube {
    fn default() -> Self {
        Self {
            corner: Align2::RIGHT_TOP,
            margin: Vec2::splat(6.0),
            size: SIZE,
            least_view: 200.0,
            names: CubeNames::default(),
            arrows: true,
            axes: true,
        }
    }
}

/// What the pointer finds of the cube.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Place(CubePlace),
    Arrow(CubeArrow),
}

/// What the pointer does with the cube.
#[derive(Debug, Default)]
pub(super) struct Pointing {
    /// What stands out under it.
    hot: Option<Hit>,
    /// What the button went down on, until it is released.
    pressed: Option<Hit>,
    /// Where the last click on a place of the cube was.
    clicked: Option<Pos2>,
}

/// Takes the pointer away from a response.
pub(super) fn leave(response: &mut Response) {
    (response.flags).remove(Flags::HOVERED | Flags::CONTAINS_POINTER);
}

/// The ink that is read on a background.
fn ink_on(background: Color32) -> Color32 {
    if background.intensity() < 0.5 {
        Color32::from_gray(0xd0)
    } else {
        Color32::from_gray(0x38)
    }
}

/// The way of the middle from the middle of the cube, with half a side as 1, and the side of the square
/// that takes a click, in points.
fn place_of(arrow: CubeArrow) -> (Vec2, f32) {
    let (way, side) = match arrow {
        CubeArrow::Up => (vec2(0.0, -1.45), 20.0),
        CubeArrow::Down => (vec2(0.0, 1.45), 20.0),
        CubeArrow::Left => (vec2(-1.45, 0.0), 20.0),
        CubeArrow::Right => (vec2(1.45, 0.0), 20.0),
        CubeArrow::CounterClockwise => (arc(66.0), 24.0),
        CubeArrow::Clockwise => (arc(24.0), 24.0),
    };
    (way, side)
}

/// The head, and the line to it of an arrow that is bent.
fn drawing_of(arrow: CubeArrow) -> ([Vec2; 3], Vec<Vec2>) {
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
    match arrow {
        CubeArrow::Up => (straight(vec2(0.0, -1.0)), Vec::new()),
        CubeArrow::Down => (straight(vec2(0.0, 1.0)), Vec::new()),
        CubeArrow::Left => (straight(vec2(-1.0, 0.0)), Vec::new()),
        CubeArrow::Right => (straight(vec2(1.0, 0.0)), Vec::new()),
        CubeArrow::CounterClockwise => bent(52.0, 76.0),
        CubeArrow::Clockwise => bent(38.0, 14.0),
    }
}

/// A point of the circle on which the bent arrows lie, counter-clockwise from the right on the screen,
/// with half a side of the cube as 1.
fn arc(degrees: f32) -> Vec2 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    vec2(cos, -sin) * 1.95
}

/// A point of the line of an axis: all of them pass the same corner, front left and below.
fn axis_point(axis: usize, along: f32) -> [f32; 3] {
    let mut p = [-BESIDE; 3];
    p[axis] = along;
    p
}

/// A side: the way out, and the ways to the right and up of who looks at it.
type Side = [Direction; 3];

const SIDES: [Side; 6] = [
    [[0, 0, 1], [1, 0, 0], [0, 1, 0]],
    [[0, 0, -1], [1, 0, 0], [0, -1, 0]],
    [[0, -1, 0], [1, 0, 0], [0, 0, 1]],
    [[0, 1, 0], [-1, 0, 0], [0, 0, 1]],
    [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
    [[-1, 0, 0], [0, -1, 0], [0, 0, 1]],
];

/// `out + right * x + up * y`.
fn on([out, right, up]: Side, x: f32, y: f32) -> [f32; 3] {
    [0, 1, 2].map(|k| f32::from(out[k]) + f32::from(right[k]) * x + f32::from(up[k]) * y)
}

/// The corners of a side in turning order.
fn outline(side: Side) -> [[f32; 3]; 4] {
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| on(side, x, y))
}

/// The place of the cube that lies on this way.
const fn place_on([x, y, z]: Direction) -> Option<CubePlace> {
    CubePlace::new(x, y, z)
}

/// The nine parts of a side: what each stands for, and its corners in turning order.
fn cells(side: Side) -> impl Iterator<Item = (CubePlace, [[f32; 3]; 4])> {
    const PARTS: [(i8, f32, f32); 3] = [(-1, -1.0, -INNER), (0, -INNER, INNER), (1, INNER, 1.0)];
    let [out, right, up] = side;
    PARTS.into_iter().flat_map(move |(x, x0, x1)| {
        PARTS.into_iter().filter_map(move |(y, y0, y1)| {
            let place = [0, 1, 2].map(|k| out[k] + right[k] * x + up[k] * y);
            let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
            Some((place_on(place)?, corners.map(|(x, y)| on(side, x, y))))
        })
    })
}

/// The cube as one camera sees it.
#[derive(Debug, Clone, Copy)]
struct CubeFrame {
    middle: Pos2,
    /// How much larger than at first it is.
    scale: f32,
    forward: [f32; 3],
    right: [f32; 3],
    up: [f32; 3],
    /// How near the eye is: 1 over its way from the middle of the cube, with half a side as 1. 0 in a
    /// parallel view, whose eye is endlessly far.
    closeness: f32,
    /// Whether the arrows and the axes are there. They never are both.
    arrows: bool,
    axes: bool,
}

impl CubeFrame {
    /// Half a side in points.
    fn half(&self) -> f32 {
        HALF * self.scale
    }

    /// Where a point of the cube is from its middle, to the right and down, with half a side as 1. A side that
    /// the view is straight at has the same size in perspective, so that the arrows stay clear of it.
    fn offset(&self, p: [f32; 3]) -> Vec2 {
        let nearer = -dot(p, self.forward);
        // What is beside or behind the eye goes far out.
        let away = (1.0 - self.closeness * nearer).max(0.05);
        vec2(dot(p, self.right), -dot(p, self.up)) * (1.0 - self.closeness) / away
    }

    /// Where a point of the cube is on the screen.
    fn point(&self, p: [f32; 3]) -> Pos2 {
        self.middle + self.offset(p) * self.half()
    }

    /// How much a side faces the eye, up to 1. Below 0 it is at the back.
    fn facing(&self, out: [f32; 3]) -> f32 {
        // From the middle of the side to the eye.
        let to_eye = [0, 1, 2].map(|k| -self.forward[k] - self.closeness * out[k]);
        dot(out, normalize(to_eye))
    }

    /// The sides that are seen.
    fn seen(&self) -> impl Iterator<Item = Side> {
        let frame = *self;
        SIDES
            .into_iter()
            .filter(move |[out, ..]| frame.facing(out.map(f32::from)) > SEEN)
    }

    fn place_at(&self, at: Pos2) -> Option<CubePlace> {
        let is_here = |corners: [[f32; 3]; 4]| contains(&corners.map(|p| self.point(p)), at);
        let side = self.seen().find(|side| is_here(outline(*side)))?;
        let mut cells = cells(side);
        let cell = cells.find(|(_, corners)| is_here(*corners));
        cell.map(|(place, _)| place)
    }

    fn arrow(&self, arrow: CubeArrow) -> Rect {
        let (way, side) = place_of(arrow);
        let middle = self.middle + way * self.half();
        Rect::from_center_size(middle, Vec2::splat(side * self.scale))
    }

    fn hit(&self, at: Pos2) -> Option<Hit> {
        let mut arrows = CubeArrow::ALL.into_iter().filter(|_| self.arrows);
        let arrow = arrows.find(|arrow| self.arrow(*arrow).contains(at));
        arrow
            .map(Hit::Arrow)
            .or_else(|| self.place_at(at).map(Hit::Place))
    }

    /// The ends of the lines of the axes from the corner where they all begin, front left and below, and
    /// whether each line is before the cube. A line behind the cube goes on until its name comes out.
    /// `None` when it would leave the room of the cube before.
    fn axis_ends(&self) -> [Option<(f32, bool)>; 3] {
        let outlines: Vec<_> = (self.seen())
            .map(|side| outline(side).map(|p| self.point(p)))
            .collect();
        let is_clear = |name: [f32; 3]| {
            let middle = self.point(name);
            (0..8u8).all(|k| {
                let around = Vec2::angled(f32::from(k) * std::f32::consts::FRAC_PI_4);
                let p = middle + around * NAME_ROOM * self.half();
                !outlines.iter().any(|side| contains(side, p))
            })
        };
        let is_near = |name: [f32; 3]| {
            let way = self.offset(name);
            way.x.abs().max(way.y.abs()) <= NAME_REACH
        };
        [0, 1, 2].map(|axis| {
            // A line beside the cube is before it when it lies beyond a side that is seen.
            let mut others = [0, 1, 2].into_iter().filter(|k| *k != axis);
            let is_seen = |k: usize| {
                let mut out = [0.0; 3];
                out[k] = -1.0;
                self.facing(out) > SEEN
            };
            if others.any(is_seen) {
                return Some((AXIS_END, true));
            }
            let ends = (0..120u8).map(|step| 1.2 + 0.05 * f32::from(step));
            let found = ends
                .map(|end| (end, axis_point(axis, end + TO_NAME)))
                .find(|(_, name)| is_clear(*name))
                .filter(|(_, name)| is_near(*name))
                .map(|(end, _)| (end, false));
            // One that comes straight at the viewer ends before the cube.
            found.or_else(|| (self.forward[axis] < -0.75).then_some((AXIS_END, true)))
        })
    }

    /// Draws the axes that are before the cube, or those behind it.
    fn paint_axes(
        &self,
        painter: &Painter,
        look: &Scene3dLook,
        ends: [Option<(f32, bool)>; 3],
        before: bool,
    ) {
        for axis in Axis::ALL {
            let Some((end, _)) = ends[axis.index()].filter(|(_, is)| *is == before) else {
                continue;
            };
            let (name, color) = (axis.label(), look.axis(axis));
            let at = |along: f32| self.point(axis_point(axis.index(), along));
            let line = Stroke::new(1.8 * self.scale, color);
            painter.line_segment([at(-BESIDE), at(end)], line);
            let font = FontId::proportional(12.0 * self.scale);
            painter.text(at(end + TO_NAME), Align2::CENTER_CENTER, name, font, color);
        }
    }

    fn paint_arrows(&self, painter: &Painter, ink: impl Fn(CubeArrow) -> Color32) {
        for arrow in CubeArrow::ALL {
            let color = ink(arrow);
            let place = |p: Vec2| self.middle + p * self.half();
            let (head, line) = drawing_of(arrow);
            let head = head.map(place).to_vec();
            painter.add(Shape::convex_polygon(head, color, Stroke::NONE));
            if !line.is_empty() {
                let line = line.into_iter().map(place).collect();
                painter.add(Shape::line(line, Stroke::new(3.0 * self.scale, color)));
            }
        }
    }

    /// The name of a side, lying on it.
    fn paint_name(&self, painter: &Painter, side: Side, name: &str, color: Color32) {
        for line in letters(name) {
            let points = line.iter().map(|[x, y]| self.point(on(side, *x, *y)));
            let stroke = Stroke::new(1.2 * self.scale, color);
            painter.add(Shape::line(points.collect(), stroke));
        }
    }
}

impl Scene3dView {
    /// The square of the view cube, with its axes and arrows, in a view that fills `rect`. `None` when there is
    /// no [`Self::view_cube`] or the view is too small for it.
    pub fn view_cube_room(&self, rect: Rect) -> Option<Rect> {
        let cube = self.view_cube.as_ref()?;
        let size = Vec2::splat(cube.size);
        (rect.size().min_elem() >= cube.least_view)
            .then(|| (cube.corner).align_size_within_rect(size, rect.shrink2(cube.margin)))
    }

    fn cube_frame(&self, rect: Rect) -> Option<CubeFrame> {
        let (room, cube) = (self.view_cube_room(rect)?, self.view_cube.as_ref()?);
        let (_, forward, right, up) = self.camera.basis();
        // The arrows are there also on the way to a side, so that they can be clicked one after the other.
        let (_, ahead, _, _) = self.settled_camera().basis();
        let arrows = cube.arrows && ahead.iter().any(|v| v.abs() > 0.9999);
        // As strong as in a picture of the cube that the camera frames with its corners.
        let closeness = match self.camera.projection {
            Projection::Perspective => {
                let half_angle = self.camera.fov.to_radians() / 2.0;
                (half_angle.sin() / 3.0_f32.sqrt()).clamp(0.0, CLOSEST)
            }
            Projection::Parallel => 0.0,
        };
        Some(CubeFrame {
            middle: room.center(),
            scale: cube.size / SIZE,
            forward,
            right,
            up,
            closeness,
            arrows,
            axes: cube.axes && !arrows,
        })
    }

    /// Whether the pointer at a point of the view is on the view cube or on one of its arrows, which take it
    /// before all that lies under them.
    pub(super) fn cube_has_pointer(&self, rect: Rect, at: Pos2) -> bool {
        self.cube_frame(rect)
            .is_some_and(|frame| frame.hit(at).is_some())
    }

    /// The middle of an arrow beside the view cube, as in the last frame. `None` while there are none,
    /// for the view is not straight at a side.
    pub fn view_cube_arrow_position(&self, arrow: CubeArrow) -> Option<Pos2> {
        let frame = self
            .cube_frame(self.picture.last.0)
            .filter(|frame| frame.arrows)?;
        Some(frame.arrow(arrow).center())
    }

    /// A point of the screen where a click takes a place of the view cube, as in the last frame. `None`
    /// for a place on the far side and without a cube.
    pub fn view_cube_position(&self, place: CubePlace) -> Option<Pos2> {
        let frame = self.cube_frame(self.picture.last.0)?;
        let mut all = frame.seen().flat_map(cells);
        let (_, corners) = all.find(|(own, _)| *own == place)?;
        let seen = corners.map(|p| frame.point(p).to_vec2());
        let middle = seen.into_iter().fold(Vec2::ZERO, |sum, p| sum + p) / 4.0;
        Some(middle.to_pos2())
    }

    /// Turns the camera when the cube is clicked. Returns the response of the view without what belongs to the
    /// cube, which lies over all else: neither the scene nor the host finds the pointer or a click there.
    pub(super) fn click_cube(&mut self, rect: Rect, whole: &Response) -> Response {
        let mut response = whole.clone();
        let Some(frame) = self.cube_frame(rect) else {
            self.tools.cube = Pointing::default();
            return response;
        };
        let (is_pressed, is_down, pressed_at) =
            (whole.ctx).input(|i| (i.pointer.any_pressed(), i.pointer.any_down(), pressed_at(i)));
        let is_ours = whole.is_pointer_button_down_on() || whole.flags.contains(Flags::CLICKED);
        let at = let_go_at(whole, PointerButton::Primary);
        if is_pressed {
            self.tools.cube.pressed = pressed_at.filter(|_| is_ours).and_then(|at| frame.hit(at));
        }
        let pressed = self.tools.cube.pressed.filter(|_| is_ours);
        if !is_down {
            self.tools.cube.pressed = None;
        }
        if pressed.is_some() {
            let own = Flags::CLICKED | Flags::LONG_TOUCHED | Flags::IS_POINTER_BUTTON_DOWN_ON;
            response.flags.remove(own);
        }
        let over = whole.hover_pos().and_then(|at| frame.hit(at));
        if over.is_some() {
            leave(&mut response);
        }
        let is_turning = self.is_turning();
        let over = over.filter(|_| !whole.dragged());
        if over.is_some() {
            whole.ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        // What passes under the pointer during a turn is not meant.
        self.tools.cube.hot = over.filter(|hit| !is_turning || matches!(hit, Hit::Arrow(_)));
        if let (Some(hit), Some(at)) = (pressed, at)
            && whole.clicked_by(PointerButton::Primary)
        {
            let mut goal = self.settled_camera();
            match hit {
                Hit::Arrow(arrow) => {
                    self.tools.cube.clicked = None;
                    goal.turn_quarter(arrow);
                    self.start_turn(goal);
                }
                Hit::Place(place) => {
                    let before = self.tools.cube.clicked.replace(at);
                    let is_same = before.is_some_and(|before| before.distance(at) < SAME_PLACE);
                    let is_quick = whole.double_clicked() || whole.triple_clicked();
                    // Once more at the same place means what was there the first time.
                    if !(is_same && (is_quick || is_turning)) {
                        goal.look_from(place);
                        self.start_turn(goal);
                    }
                }
            }
        }
        response
    }

    /// Draws the cube over the scene.
    pub(super) fn paint_cube(&self, ui: &Ui, rect: Rect) {
        let (Some(frame), Some(cube)) = (self.cube_frame(rect), &self.view_cube) else {
            return;
        };
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        let ink = visuals.strong_text_color();
        let edge = Stroke::new(1.0, visuals.weak_text_color());
        if frame.arrows {
            // They lie on the background of the view, whatever the style of the panels is.
            let plain = ink_on(self.background);
            frame.paint_arrows(&painter, |arrow| {
                let is_hot = self.tools.cube.hot == Some(Hit::Arrow(arrow));
                if is_hot {
                    visuals.hyperlink_color
                } else {
                    plain
                }
            });
        }
        let ends = if frame.axes {
            frame.axis_ends()
        } else {
            [None; 3]
        };
        frame.paint_axes(&painter, &self.look, ends, false);
        for side in frame.seen() {
            let facing = frame.facing(side[0].map(f32::from));
            // A side that is seen at a slant is a little nearer to the ink.
            let fill = (visuals.window_fill).lerp_to_gamma(ink, 0.05 + 0.13 * (1.0 - facing));
            let seen = |corners: [[f32; 3]; 4]| corners.map(|p| frame.point(p)).to_vec();
            painter.add(flat_polygon(seen(outline(side)), fill, edge));
            let is_hot = |place| self.tools.cube.hot == Some(Hit::Place(place));
            for (_, corners) in cells(side).filter(|(place, _)| is_hot(*place)) {
                let hot = visuals.selection.bg_fill;
                painter.add(flat_polygon(seen(corners), hot, Stroke::NONE));
            }
            if let Some(place) = place_on(side[0]) {
                let color = ink.gamma_multiply(facing.sqrt());
                frame.paint_name(&painter, side, cube.names.of(place), color);
            }
        }
        frame.paint_axes(&painter, &self.look, ends, true);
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
    let mut strokes = layout(name, [0.0, 0.0], &style).strokes;
    let points = strokes.iter().flatten();
    let half = points.fold(0.0, |most: f32, p| most.max(p[0].abs()));
    if half > NAME_HALF {
        let smaller = |p: &mut [f32; 2]| *p = p.map(|v| v * NAME_HALF / half);
        strokes.iter_mut().flatten().for_each(smaller);
    }
    strokes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::OrbitCamera;

    /// PV-V3D-3.8
    #[test]
    fn each_place_of_the_cube_is_where_the_camera_goes() {
        let mut places = std::collections::BTreeSet::new();
        for side in SIDES {
            places.extend(cells(side).map(|(place, _)| place));
        }
        assert_eq!(places.len(), 26);
        for place in places {
            let [x, y, z] = place.way();
            assert_eq!(CubePlace::new(x, y, z), Some(place));
            let mut camera = OrbitCamera::default();
            camera.look_from(place);
            let (_, forward, ..) = camera.basis();
            let size = f32::from(place.way().iter().map(|v| v.abs()).sum::<i8>()).sqrt();
            let away = place.way().map(|v| f32::from(v) / size);
            assert!(dot(away, forward) < -0.99999, "{place:?} {camera:?}");
            assert_eq!(camera.distance, OrbitCamera::default().distance);
        }
        for [x, y, z] in [[0, 0, 0], [2, 0, 0], [0, 1, -2], [i8::MIN, 0, 0]] {
            assert_eq!(CubePlace::new(x, y, z), None);
        }
    }

    /// PV-V3D-3.8
    #[test]
    fn the_names_are_read_from_left_to_right_and_upright() {
        for [out, right, up] in SIDES {
            let mut camera = OrbitCamera::default();
            camera.look_from(place_on(out).expect("a side"));
            let (_, _, to_right, to_top) = camera.basis();
            assert!(dot(right.map(f32::from), to_right) > 0.99, "{out:?}");
            assert!(dot(up.map(f32::from), to_top) > 0.99, "{out:?}");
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

    /// PV-V3D-3.12
    #[test]
    fn a_long_name_stays_on_its_side() {
        let size = |name: &str| {
            let points = letters(name).into_iter().flatten();
            points.fold([0.0_f32; 2], |most, p| {
                [0, 1].map(|k| most[k].max(p[k].abs()))
            })
        };
        let [short, long] = ["BOTTOM", "UNTERSEITE LINKS"].map(size);
        assert!(short[0] < 0.75 && long[0] < 0.87, "{short:?} {long:?}");
        assert!(long[1] < short[1] * 0.7, "{short:?} {long:?}");
    }

    /// PV-V3D-3.9
    #[test]
    fn an_arrow_brings_the_side_it_stands_at() {
        let sides = SIDES.map(|[out, ..]| place_on(out).expect("a side"));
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
    fn the_names_of_the_axes_come_out_from_behind_the_cube() {
        let mut view = Scene3dView::new(super::super::Scene3dData::default().into());
        view.view_cube = Some(ViewCube::default());
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(300.0));
        let room = view.view_cube_room(rect).expect("room");
        let frame = |view: &Scene3dView| view.cube_frame(rect).expect("a cube");
        let cameras = [
            (Projection::Parallel, 35.0),
            (Projection::Perspective, 35.0),
            (Projection::Perspective, 120.0),
        ];
        for (projection, fov) in cameras {
            (view.camera.projection, view.camera.fov) = (projection, fov);
            for yaw in (0..360u16).step_by(15) {
                for pitch in [-60, -35, -10, 0, 10, 35, 60i8] {
                    view.camera.yaw = f32::from(yaw) + 1.0;
                    view.camera.pitch = f32::from(pitch);
                    let frame = frame(&view);
                    let ends = frame.axis_ends();
                    for (name, axis) in Axis::ALL.map(|a| (a.label(), a.index())) {
                        let Some((end, is_before)) = ends[axis] else {
                            // Only one that goes nearly straight away from the viewer.
                            assert!(
                                frame.forward[axis] > 0.75,
                                "{name} at {yaw} {pitch}, {projection:?} {fov}"
                            );
                            continue;
                        };
                        let at = frame.point(axis_point(axis, end + TO_NAME));
                        let is_hidden = !is_before && frame.place_at(at).is_some();
                        assert!(!is_hidden, "{name} at {yaw} {pitch}, {projection:?} {fov}");
                        assert!(
                            room.contains(at),
                            "{name} at {yaw} {pitch}, {projection:?} {fov}: {at:?}"
                        );
                    }
                }
            }
        }
        // The first look at a scene has all three.
        view.camera = OrbitCamera::default();
        assert!(frame(&view).axis_ends().iter().all(Option::is_some));
    }
}
