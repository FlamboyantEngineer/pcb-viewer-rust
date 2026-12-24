//! The frame of a plane in the 3D view, with a handle that moves it.

use ecad_field::geometry::{V3, add, dot, scaled, sub};
use ecad_field::{Plane, plane_box};
use egui::{Color32, CursorIcon, Painter, Pos2, Rect, Sense, Stroke, Ui, Vec2, vec2};

use super::{Scene3dData, Scene3dView};

/// How far from its middle the handle can be taken hold of, in points.
const TOUCH: f32 = 15.0;
/// Points within which a dragged plane may snap.
const SNAP: f32 = 7.0;
/// The square of the sine below which a line is seen from its end: about 10 degrees.
pub(super) const END_ON: f64 = 0.03;
const INK: Color32 = Color32::from_rgb(0x4d, 0xc3, 0xff);

/// Where the handle of a plane is dragged to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaneDrag {
    /// The plane, moved along its normal from where the drag began.
    pub plane: Plane,
    /// The millimetres that a hand's inaccuracy covers at this zoom: how near a plane has to come
    /// to something to snap to it.
    pub reach: f64,
}

/// A handle in the hand.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grab {
    plane: Plane,
    anchor: V3,
    /// Along the normal, where the pointer was.
    start: f64,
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
        for i in 0..8 {
            let corner = std::array::from_fn(|k| if i >> k & 1 == 0 { low[k] } else { high[k] });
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
        let places = [
            middle(c, d),
            middle(b, c),
            middle(a, b),
            middle(d, a),
            middle(a, c),
        ];
        let inner = rect.shrink(28.0);
        let seen = |p: &V3| self.seen(*p).is_some_and(|at| inner.contains(at));
        places.into_iter().find(seen)
    }

    /// How far along the normal at `anchor` the pointer is.
    fn along(&self, plane: &Plane, anchor: V3, rect: Rect, at: Pos2) -> f64 {
        let ndc = [
            (at.x - rect.center().x) / (rect.width() / 2.0),
            (rect.center().y - at.y) / (rect.height() / 2.0),
        ];
        let (o, d) = self.camera.ray(ndc, rect.width() / rect.height());
        let (o, d, n) = (o.map(f64::from), d.map(f64::from), plane.normal());
        if let Some((along, _)) = nearest(anchor, n, o, d) {
            return along;
        }
        // Looking along the normal, up on the screen is toward the eye.
        let up = f64::from((rect.center().y - at.y) * self.grain(rect));
        -up * dot(n, d).signum()
    }

    /// Lets the handle be dragged, by where it was in the last frame. The view below it gets
    /// nothing of the drag, so the camera stays.
    pub(super) fn drag_handle(&mut self, ui: &Ui, rect: Rect) -> Option<PlaneDrag> {
        let Some(plane) = self.plane_handle else {
            self.grab = None;
            return None;
        };
        let id = ui.scope_id().with("plane handle");
        let anchor = self.grab.map_or_else(
            || self.anchor(&plane, rect),
            |g| Some(onto(&plane, g.anchor)),
        )?;
        let at = self.seen(anchor)?;
        let area = Rect::from_center_size(at, Vec2::splat(2.0 * TOUCH)).intersect(rect);
        let response = ui.interact(area, id, Sense::click_and_drag());
        if response.hovered() || response.dragged() {
            ui.set_cursor_icon(CursorIcon::Grab);
        }
        self.handle_hot = response.hovered() || response.dragged();
        if response.drag_started()
            && let Some(from) = ui.input(|i| i.pointer.press_origin())
        {
            self.grab = Some(Grab {
                plane,
                anchor,
                start: self.along(&plane, anchor, rect, from),
            });
        }
        if !response.dragged() {
            self.grab = None;
            return None;
        }
        let (grab, to) = (self.grab?, response.interact_pointer_pos()?);
        ui.set_cursor_icon(CursorIcon::Grabbing);
        let moved = self.along(&grab.plane, grab.anchor, rect, to) - grab.start;
        moved.is_finite().then(|| PlaneDrag {
            plane: grab.plane.moved(moved),
            reach: f64::from(SNAP * self.grain(rect)),
        })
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
        let anchor = self
            .grab
            .map_or_else(|| self.anchor(plane, rect), |g| Some(onto(plane, g.anchor)));
        let Some((anchor, at)) = anchor.and_then(|p| Some((p, self.seen(p)?))) else {
            return;
        };
        // The way it moves, or up and down when that points at the eye.
        let step = f64::from(self.grain(rect)) * 30.0;
        let along = self
            .seen(add(anchor, scaled(plane.normal(), step)))
            .map_or(Vec2::ZERO, |p| p - at);
        let way = if along.length() > 6.0 {
            along.normalized()
        } else {
            vec2(0.0, -1.0)
        };
        let ink = if self.handle_hot { Color32::WHITE } else { INK };
        for side in [way, -way] {
            let tip = at + side * 22.0;
            for (width, color) in [(4.0, Color32::from_black_alpha(150)), (2.0, ink)] {
                let stroke = Stroke::new(width, color);
                painter.line_segment([at + side * 7.0, tip], stroke);
                for turn in [side.rot90(), -side.rot90()] {
                    painter.line_segment([tip, tip + (turn - side) * 5.0], stroke);
                }
            }
        }
        painter.circle(
            at,
            7.0,
            ink,
            Stroke::new(1.5, Color32::from_black_alpha(200)),
        );
    }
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

/// The point of a plane nearest to `p`.
fn onto(plane: &Plane, p: V3) -> V3 {
    plane.point(plane.project(p))
}
