//! The frame of a plane in the 3D view, with a handle that moves it and two that turn it.

use ecad_field::geometry::{V3, add, dot, scaled, sub};
use ecad_field::{Plane, plane_box};
use egui::{Color32, CursorIcon, Painter, Pos2, Rect, Sense, Stroke, Ui, Vec2, vec2};

use super::instance::corners;
use super::{Scene3dData, Scene3dView};

/// How far from its middle the handle can be taken hold of, in points.
const TOUCH: f32 = 15.0;
/// Points within which a dragged plane may snap.
const SNAP: f32 = 7.0;
/// The square of the sine below which a line is seen from its end: about 10 degrees.
pub(super) const END_ON: f64 = 0.03;
/// The steps of a turn, in degrees.
const TURN: f64 = 5.0;
/// Degrees for each point of the screen, when the circle of a turn is seen from its edge.
const TURN_ALONG: f64 = 0.5;
const INK: Color32 = Color32::from_rgb(0x4d, 0xc3, 0xff);

/// Where the handle of a plane is dragged to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaneDrag {
    /// The plane, moved along its normal from where the drag began, or turned about the middle of its
    /// frame.
    pub plane: Plane,
    /// The millimetres that a hand's inaccuracy covers at this zoom: how near a plane has to come
    /// to something to snap to it.
    pub reach: f64,
}

/// Which handle of the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Grip {
    /// Moves the plane along its normal.
    Move,
    /// Turns it about its `v`, with a handle where its `u` ends.
    TurnU,
    /// Turns it about its `u`, with a handle where its `v` ends.
    TurnV,
}

/// A handle in the hand.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grab {
    grip: Grip,
    plane: Plane,
    /// A point of the plane under a handle that moves, and the middle of the frame for one that turns.
    anchor: V3,
    /// Where the pointer was: along the normal, or the angle in degrees.
    start: f64,
    pressed: Pos2,
}

/// The corners of the part of the plane in the scene, in turning order.
fn frame(plane: &Plane, scene: &Scene3dData) -> Option<[V3; 4]> {
    let (low, high) = scene.bounds;
    if low[0] > high[0] {
        return None;
    }
    let (low, high) = (low.map(f64::from), high.map(f64::from));
    let more = (0..3).fold(0.0, |m, k| f64::max(m, high[k] - low[k])) * 0.03;
    let (low, high) = (low.map(|v| v - more), high.map(|v| v + more));
    let (from, to) = plane_box([low, high], plane).unwrap_or_else(|| {
        // Beside the scene: its shadow on the plane.
        let mut from = [f64::INFINITY; 2];
        let mut to = [f64::NEG_INFINITY; 2];
        for corner in corners(low, high) {
            let at = plane.project(corner);
            from = [0, 1].map(|k| from[k].min(at[k]));
            to = [0, 1].map(|k| to[k].max(at[k]));
        }
        (from, to)
    });
    let corners = [from, [to[0], from[1]], to, [from[0], to[1]]];
    Some(corners.map(|c| plane.point(c)))
}

fn middle(a: V3, b: V3) -> V3 {
    scaled(add(a, b), 0.5)
}

impl Scene3dView {
    pub(super) fn seen(&self, p: V3) -> Option<Pos2> {
        self.project(p.map(|v| v as f32))
    }

    /// Millimetres that a point of the screen covers at the target.
    fn grain(&self, rect: Rect) -> f32 {
        self.camera.distance * (self.camera.fov.to_radians() / 2.0).tan() * 2.0 / rect.height()
    }

    /// Where the handle is: in the middle of a side of the frame that is in view.
    fn anchor(&self, plane: &Plane, rect: Rect) -> Option<V3> {
        let [a, b, c, d] = frame(plane, &self.data)?;
        let free = [middle(a, b), middle(d, a), middle(a, c)];
        let sides = [middle(c, d), middle(b, c)];
        // The handles that turn are in the middle of the other sides.
        let first = if self.plane_turns { &[][..] } else { &sides };
        let places = first.iter().chain(&free).copied();
        let inner = rect.shrink(28.0);
        let seen = |p: &V3| self.seen(*p).is_some_and(|at| inner.contains(at));
        places.into_iter().find(seen)
    }

    /// How far along the normal at `anchor` the pointer is.
    fn along(&self, plane: &Plane, anchor: V3, rect: Rect, at: Pos2) -> f64 {
        let (o, d) = self.ray_at(rect, at);
        let (o, d, n) = (o.map(f64::from), d.map(f64::from), plane.normal());
        if let Some((along, _)) = nearest(anchor, n, o, d) {
            return along;
        }
        // Looking along the normal, up on the screen is toward the eye.
        let up = f64::from((rect.center().y - at.y) * self.grain(rect));
        -up * dot(n, d).signum()
    }

    /// The angle of the pointer about an axis of the plane through `pivot`, from the arm of the handle
    /// toward the normal, in degrees. `None` when that circle is seen from its edge.
    fn angle(&self, grip: Grip, plane: &Plane, pivot: V3, rect: Rect, at: Pos2) -> Option<f64> {
        let (arm, axis) = arm(grip, plane)?;
        let (o, d) = self.ray_at(rect, at);
        let (o, d) = (o.map(f64::from), d.map(f64::from));
        let slant = dot(d, axis);
        if slant * slant < END_ON {
            return None;
        }
        let far = dot(sub(pivot, o), axis) / slant;
        let to = sub(add(o, scaled(d, far)), pivot);
        Some(dot(to, plane.normal()).atan2(dot(to, arm)).to_degrees())
    }

    /// The handles that are there and where they are in the scene.
    fn grips(&self, plane: &Plane, rect: Rect) -> Vec<(Grip, V3)> {
        let held = self.grab.filter(|g| g.grip == Grip::Move);
        // One in the hand stays on its way, whatever comes into view.
        let anchor = held.map_or_else(
            || self.anchor(plane, rect),
            |g| Some(plane.point(plane.project(g.anchor))),
        );
        let mut grips: Vec<_> = (anchor.into_iter()).map(|p| (Grip::Move, p)).collect();
        if let (true, Some([_, b, c, d])) = (self.plane_turns, frame(plane, &self.data)) {
            grips.push((Grip::TurnU, middle(b, c)));
            grips.push((Grip::TurnV, middle(c, d)));
        }
        grips
    }

    /// Lets the handles be dragged, by where they were in the last frame. The view below them gets
    /// nothing of the drag, so the camera stays.
    pub(super) fn drag_handle(&mut self, ui: &Ui, rect: Rect) -> Option<PlaneDrag> {
        self.handle_hot = None;
        let Some(plane) = self.plane_handle else {
            self.grab = None;
            return None;
        };
        let held = self.grab.map(|g| g.grip);
        let mut dragged = None;
        for (grip, anchor) in self.grips(&plane, rect) {
            let Some(at) = self.seen(anchor) else {
                continue;
            };
            let id = ui.scope_id().with(("plane handle", grip as u8));
            let area = Rect::from_center_size(at, Vec2::splat(2.0 * TOUCH)).intersect(rect);
            let response = ui.interact(area, id, Sense::click_and_drag());
            if held.is_none_or(|h| h == grip) && (response.hovered() || response.dragged()) {
                ui.set_cursor_icon(CursorIcon::Grab);
                self.handle_hot = Some(grip);
            }
            if response.drag_started()
                && let Some(pressed) = ui.input(|i| i.pointer.press_origin())
            {
                self.take_plane(grip, &plane, anchor, rect, pressed);
            }
            if response.dragged() {
                dragged = response.interact_pointer_pos();
            }
        }
        // A handle that went out of view stays in the hand.
        let still = || ui.input(|i| i.pointer.primary_down().then(|| i.pointer.interact_pos()));
        let to = dragged.or_else(|| held.and_then(|_| still().flatten()));
        let (Some(grab), Some(to)) = (self.grab, to) else {
            self.grab = None;
            return None;
        };
        ui.set_cursor_icon(CursorIcon::Grabbing);
        self.handle_hot = Some(grab.grip);
        let plane = if grab.grip == Grip::Move {
            let moved = self.along(&grab.plane, grab.anchor, rect, to) - grab.start;
            moved.is_finite().then(|| grab.plane.moved(moved))
        } else {
            let on = self.angle(grab.grip, &grab.plane, grab.anchor, rect, to);
            let turned = on.map_or_else(
                || f64::from(grab.pressed.y - to.y) * TURN_ALONG,
                |angle| angle - grab.start,
            );
            turned_by(&grab, (turned / TURN).round() * TURN)
        };
        plane.map(|plane| PlaneDrag {
            plane,
            reach: f64::from(SNAP * self.grain(rect)),
        })
    }

    fn take_plane(&mut self, grip: Grip, plane: &Plane, anchor: V3, rect: Rect, pressed: Pos2) {
        let grab = |anchor, start| Grab {
            grip,
            plane: *plane,
            anchor,
            start,
            pressed,
        };
        self.grab = if grip == Grip::Move {
            Some(grab(anchor, self.along(plane, anchor, rect, pressed)))
        } else {
            frame(plane, &self.data).map(|[a, _, c, _]| {
                let pivot = middle(a, c);
                let start = self.angle(grip, plane, pivot, rect, pressed);
                grab(pivot, start.unwrap_or(0.0))
            })
        };
    }

    /// Draws the frame and the handle over the scene.
    pub(super) fn paint_handle(&self, painter: &Painter, rect: Rect) {
        let Some(plane) = &self.plane_handle else {
            return;
        };
        let Some(corners) = frame(plane, &self.data) else {
            return;
        };
        let seen = corners.map(|c| self.seen(c));
        for k in 0..4 {
            if let (Some(a), Some(b)) = (seen[k], seen[(k + 1) % 4]) {
                painter.line_segment([a, b], Stroke::new(2.5, Color32::from_black_alpha(90)));
                painter.line_segment([a, b], Stroke::new(1.0, INK));
            }
        }
        for (grip, anchor) in self.grips(plane, rect) {
            let Some(at) = self.seen(anchor) else {
                continue;
            };
            let is_hot = self.handle_hot == Some(grip);
            let ink = if is_hot { Color32::WHITE } else { INK };
            self.paint_grip(painter, rect, plane, (grip, anchor, at), ink);
        }
    }

    /// A knob with arrows for the way it goes.
    fn paint_grip(
        &self,
        painter: &Painter,
        rect: Rect,
        plane: &Plane,
        (grip, anchor, at): (Grip, V3, Pos2),
        ink: Color32,
    ) {
        // The way it goes, or up and down when that points at the eye.
        let step = f64::from(self.grain(rect)) * 30.0;
        let toward = |v: V3| {
            self.seen(add(anchor, scaled(v, step)))
                .map_or(Vec2::ZERO, |p| p - at)
        };
        let along = toward(plane.normal());
        let way = if along.length() > 6.0 {
            along.normalized()
        } else {
            vec2(0.0, -1.0)
        };
        // The arrows of a turn bend toward the axis.
        let inward = arm(grip, plane).map_or(Vec2::ZERO, |(arm, _)| {
            -toward(arm) * (9.0 / toward(arm).length().max(9.0))
        });
        for side in [way, -way] {
            let tip = at + side * 22.0 + inward;
            let half = at + side * 14.0 + inward * 0.35;
            let heading = (tip - half).normalized();
            for (width, color) in [(4.0, Color32::from_black_alpha(150)), (2.0, ink)] {
                let stroke = Stroke::new(width, color);
                painter.line_segment([at + side * 7.0, half], stroke);
                painter.line_segment([half, tip], stroke);
                for turn in [heading.rot90(), -heading.rot90()] {
                    painter.line_segment([tip, tip + (turn - heading) * 5.0], stroke);
                }
            }
        }
        let rim = Stroke::new(1.5, Color32::from_black_alpha(200));
        painter.circle(at, 7.0, ink, rim);
    }
}

/// The way from the middle of the frame to a handle that turns, and the axis it turns about. A turn goes
/// from the arm toward the normal.
fn arm(grip: Grip, plane: &Plane) -> Option<(V3, V3)> {
    match grip {
        Grip::Move => None,
        Grip::TurnU => Some((plane.u(), plane.v())),
        Grip::TurnV => Some((plane.v(), plane.u())),
    }
}

/// The plane as it was when the handle was taken, turned about the middle of its frame.
fn turned_by(grab: &Grab, degrees: f64) -> Option<Plane> {
    let (arm, axis) = arm(grab.grip, &grab.plane)?;
    let (sine, cosine) = degrees.to_radians().sin_cos();
    let normal = grab.plane.normal();
    let turned = sub(scaled(normal, cosine), scaled(arm, sine));
    let arm = add(scaled(arm, cosine), scaled(normal, sine));
    let u = if grab.grip == Grip::TurnU { arm } else { axis };
    Plane::with_u(grab.anchor, turned, u).ok()
}

/// Where a line through `anchor` comes nearest to a ray: how far along the line and along the ray.
/// Both directions have length 1. `None` when the ray looks along the line.
pub(super) fn nearest(anchor: V3, along: V3, origin: V3, dir: V3) -> Option<(f64, f64)> {
    let slant = dot(along, dir);
    let apart = 1.0 - slant * slant;
    if apart < END_ON {
        return None;
    }
    let w = sub(anchor, origin);
    let on_line = (slant * dot(w, dir) - dot(w, along)) / apart;
    Some((on_line, dot(w, dir) + on_line * slant))
}
