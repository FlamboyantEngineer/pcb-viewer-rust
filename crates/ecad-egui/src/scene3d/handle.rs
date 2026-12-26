//! The frame of a plane in the 3D view, with a handle that moves it and two that turn it.

use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub};
use ecad_field::{Plane, plane_box};
use egui::{Color32, Painter, Pos2, Rect, Stroke, Vec2, vec2};

use super::edit::write;
use super::gizmo::{pos, spot};
use super::hold::{Hold, Lens};
use super::instance::corners;
use super::press::{Grip, Press};
use super::{HandlesOf, Scene3dData, Scene3dLook, Scene3dView};
use crate::assembly::{LengthStep, Snap, trimmed};

/// How far from its middle a handle can be taken hold of, in points.
const TOUCH: f32 = 15.0;
/// Points within which a dragged plane may snap.
const SNAP: f64 = 7.0;
/// From the handle that moves to those that turn, in points.
const RADIUS: f64 = 62.0;
/// The least distance between two handles on the screen: one whose arm comes at the eye goes along its
/// circle.
const APART: f32 = 38.0;
/// Where on its circle a handle can be, in degrees from its arm toward the normal. The first that is
/// apart from the others and has an arc to be seen is taken.
const SWINGS: [f64; 10] = [
    0.0, 45.0, -45.0, 30.0, -30.0, 60.0, -60.0, 180.0, 135.0, -135.0,
];
/// How far the arc of a handle that turns goes to both sides, in degrees.
const ARC: f64 = 34.0;
/// The least distance between the ends of an arc, in points.
const OPEN: f32 = 24.0;
/// Millimetres that a point may be beside a plane and still count as in it, for a host may round.
const IN_PLANE: f64 = 2e-3;

/// A plane shown as a frame with handles ([`Scene3dView::plane_handle`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaneHandle {
    /// The plane, wherever the host has it. It may follow a drag, stay behind or snap to something.
    pub plane: Plane,
    /// Whether there are two more handles, which turn it. All three are then together in the middle of the
    /// frame, in place of the handles of a selected instance.
    pub turns: bool,
    /// The steps of a drag, along the normal and in degrees. A length in units is one of
    /// [`Scene3dView::unit`].
    pub snap: Snap,
}

impl PlaneHandle {
    /// A plane with a handle that moves it freely.
    #[must_use]
    pub const fn new(plane: Plane) -> Self {
        Self {
            plane,
            turns: false,
            snap: Snap {
                length: LengthStep::Off,
                angle: Some(5.0),
            },
        }
    }

    /// A plane with handles that move it freely and turn it in steps of 5 degrees.
    #[must_use]
    pub const fn turning(plane: Plane) -> Self {
        Self {
            turns: true,
            ..Self::new(plane)
        }
    }
}

/// What the handles of a plane did.
///
/// `Began`, any number of `Previewed`, then one of `Committed` and `Cancelled` make a drag. A commit is one
/// step for an undo history. The view moves nothing itself: it goes on from the plane that the host puts in
/// [`Scene3dView::plane_handle`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum PlaneEvent {
    /// A handle was taken hold of.
    Began,
    /// The plane is dragged to another place or direction.
    Previewed {
        /// Where the hand has it: moved along its normal from where the drag began, or turned about the
        /// place of its handles.
        plane: Plane,
        /// The millimetres that a hand's inaccuracy covers at this zoom: how near a plane has to come to
        /// something to snap to it.
        reach: f64,
    },
    /// The handle was let go.
    Committed {
        /// Where the plane was before.
        from: Plane,
        /// Where the hand left it, as the last preview. A host that snaps knows better where it is.
        to: Plane,
    },
    /// The drag ended without a change, by Escape, by the host, or because nothing was moved.
    Cancelled {
        /// The plane as it was before.
        plane: Plane,
    },
}

/// Which handle of a plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlaneGrip {
    /// Moves the plane along its normal.
    Move,
    /// Turns it about its `v`, with a handle on the way of its `u`.
    TurnU,
    /// Turns it about its `u`, with a handle on the way of its `v`.
    TurnV,
}

/// A handle that is there.
#[derive(Debug, Clone, Copy)]
pub(super) struct Knob {
    grip: PlaneGrip,
    /// Where it is in the scene.
    at: V3,
    /// The point of the plane that the handles are around.
    middle: V3,
    swing: f64,
}

/// A handle in the hand.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grab {
    pub(super) grip: PlaneGrip,
    from: Plane,
    /// The plane before the first turn about this place.
    home: Plane,
    /// The point of the plane that the handles are around. A turn goes about it.
    anchor: V3,
    /// Where on its circle a handle that turns was taken.
    swing: f64,
    hold: Hold,
    travel: f64,
    /// Where the hand has it.
    shown: Plane,
}

/// The place that the last turn went about. The middle of a turned plane is elsewhere, and a turn back about
/// that would not end where the first one began.
#[derive(Debug, Clone, Copy)]
struct Rest {
    pivot: V3,
    home: Plane,
}

/// What the view knows of its plane between the frames.
#[derive(Debug, Default)]
pub(super) struct PlaneState {
    rest: Option<Rest>,
    /// What [`Scene3dEvents::plane`](super::Scene3dEvents::plane) of the next frame tells.
    pub(super) events: Vec<PlaneEvent>,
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

/// The point of a plane nearest to a place.
fn on_plane(plane: &Plane, p: V3) -> V3 {
    plane.point(plane.project(p))
}

/// Whether two planes are one to the eye, with the axes in them left aside.
fn is_same(a: &Plane, b: &Plane) -> bool {
    dot(a.normal(), b.normal()) > 1.0 - 1e-12 && a.distance(b.origin()).abs() < IN_PLANE
}

impl Scene3dView {
    pub(super) fn seen(&self, p: V3) -> Option<Pos2> {
        self.project(p.map(|v| v as f32))
    }

    /// A point of the screen where a handle of the plane can be taken hold of, as in the last frame.
    /// `None` when that handle is not there, such as while faces are chosen in align and Measure mode.
    pub fn plane_handle_position(&self, grip: PlaneGrip) -> Option<Pos2> {
        let rect = self.picture.last.0;
        let knobs = self.plane_knobs(rect);
        let at = self.knob_seen(rect, knobs.iter().find(|k| k.grip == grip)?)?;
        rect.contains(at).then_some(at)
    }

    pub(super) fn plane_grip_at(&self, rect: Rect, at: Pos2) -> Option<PlaneGrip> {
        let knobs = self.plane_knobs(rect).into_iter();
        let near = knobs.filter_map(|k| Some((k.grip, self.knob_seen(rect, &k)?.distance(at))));
        let near = near.filter(|(_, away)| *away <= TOUCH * self.look.handle_scale);
        near.min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(grip, _)| grip)
    }

    fn knob_seen(&self, rect: Rect, knob: &Knob) -> Option<Pos2> {
        self.lens(rect).seen(knob.at).map(pos)
    }

    fn grabbed(&self) -> Option<&Grab> {
        match &self.tools.hand.press {
            Press::Plane(grab) => Some(grab),
            Press::Free | Press::Instance(_) | Press::Over => None,
        }
    }

    /// Where the handles are: in the middle of a side of the frame that is in view, and with handles that
    /// turn in the middle of the frame if that is in view.
    fn anchor(&self, lens: &Lens, handle: &PlaneHandle, rect: Rect) -> Option<V3> {
        let plane = &handle.plane;
        let [a, b, c, d] = frame(plane, &self.data)?;
        if let Some(grab) = self.grabbed() {
            // One in the hand stays on its way, whatever comes into view.
            return Some(on_plane(plane, grab.anchor));
        }
        let sides = [middle(c, d), middle(b, c), middle(a, b), middle(d, a)];
        let center = [middle(a, c)];
        let (low, high) = (plane.project(a), plane.project(c));
        let is_inside = |p: V3| {
            let at = plane.project(p);
            plane.distance(p).abs() < IN_PLANE
                && [0, 1]
                    .iter()
                    .all(|k| (low[*k]..=high[*k]).contains(&at[*k]))
        };
        let rest = self
            .tools
            .plane_state
            .rest
            .map(|r| r.pivot)
            .filter(|p| is_inside(*p));
        let rest = rest.map(|p| on_plane(plane, p));
        let places = if handle.turns {
            rest.as_slice().iter().chain(&center).chain(&sides)
        } else {
            sides.iter().chain(&center).chain(&[])
        };
        let inner = rect.shrink(28.0);
        let is_seen = |p: &V3| lens.seen(*p).is_some_and(|at| inner.contains(pos(at)));
        places.copied().find(is_seen)
    }

    /// The handles of the plane that are there and where they are in the scene.
    pub(super) fn plane_knobs(&self, rect: Rect) -> Vec<Knob> {
        let mut knobs = Vec::new();
        let Some(handle) = self.plane_handle else {
            return knobs;
        };
        if self.why_no_handles(HandlesOf::Plane).is_some() {
            return knobs;
        }
        let (lens, scale) = (self.lens(rect), self.look.handle_scale);
        let Some(middle) = self.anchor(&lens, &handle, rect) else {
            return knobs;
        };
        knobs.push(Knob {
            grip: PlaneGrip::Move,
            at: middle,
            middle,
            swing: 0.0,
        });
        if !handle.turns {
            return knobs;
        }
        let held = self.grabbed();
        // The host may keep the plane with other axes than the hand does.
        let own = held
            .map(|g| g.shown)
            .filter(|own| is_same(own, &handle.plane));
        let plane = own.unwrap_or(handle.plane);
        for grip in [PlaneGrip::TurnU, PlaneGrip::TurnV] {
            let on = |swing: f64| on_circle(&lens, &plane, grip, (middle, scale), swing);
            let seen = |swing: f64| on(swing).and_then(|p| lens.seen(p)).map(pos);
            let is_free = |swing: &f64| {
                let Some(at) = seen(*swing) else {
                    return false;
                };
                let ends = seen(swing - ARC).zip(seen(swing + ARC));
                let taken = knobs.iter().filter_map(|k| self.knob_seen(rect, k));
                ends.is_some_and(|(a, b)| a.distance(b) >= OPEN * scale)
                    && taken
                        .map(|p| p.distance(at))
                        .all(|away| away >= APART * scale)
            };
            let held = held.filter(|g| g.grip == grip).map(|g| g.swing);
            let swing = held.or_else(|| SWINGS.into_iter().find(is_free));
            if let Some((swing, at)) = swing.and_then(|swing| Some((swing, on(swing)?))) {
                knobs.push(Knob {
                    grip,
                    at,
                    middle,
                    swing,
                });
            }
        }
        knobs
    }

    pub(super) fn take_plane(&mut self, rect: Rect, grip: PlaneGrip, at: Pos2) {
        let knobs = self.plane_knobs(rect);
        let knob = knobs.iter().find(|k| k.grip == grip);
        let (Some(handle), Some(knob)) = (self.plane_handle, knob) else {
            return;
        };
        let (plane, middle, lens) = (handle.plane, knob.middle, self.lens(rect));
        let hold = match circle(grip, &plane) {
            None => Hold::along(&lens, middle, plane.normal(), spot(at)),
            Some((_, axis)) => Hold::around(&lens, middle, axis, knob.at, spot(at)),
        };
        let Some(hold) = hold else {
            return;
        };
        let rest = self.tools.plane_state.rest;
        let rest = rest.filter(|r| length(sub(on_plane(&plane, r.pivot), middle)) < IN_PLANE);
        self.tools.hand.press = Press::Plane(Grab {
            grip,
            from: plane,
            home: rest.map_or(plane, |r| r.home),
            anchor: middle,
            swing: knob.swing,
            hold,
            travel: 0.0,
            shown: plane,
        });
        self.tools.plane_state.events.push(PlaneEvent::Began);
    }

    pub(super) fn drag_plane(&mut self, rect: Rect, mut grab: Grab, at: Pos2) {
        let lens = self.lens(rect);
        let snap = self.plane_handle.map(|h| h.snap).unwrap_or_default();
        let Some(raw) = grab.hold.travel(&lens, spot(at)) else {
            return;
        };
        let (travel, moved) = match circle(grab.grip, &grab.from) {
            None => {
                let mm = snap.travel(self.unit, raw);
                (mm, Some(grab.from.moved(mm)))
            }
            Some((_, axis)) => {
                let degrees = snap.turn(raw);
                let turned = turned_by(&grab.from, grab.anchor, axis, degrees);
                // Exactly where it was before the first turn, and not nearly.
                let is_home = turned.is_some_and(|t| is_same(&t, &grab.home));
                (degrees, if is_home { Some(grab.home) } else { turned })
            }
        };
        let moved = if travel == 0.0 {
            Some(grab.from)
        } else {
            moved
        };
        let Some(plane) = moved else {
            return;
        };
        let is_new = plane != grab.shown;
        (grab.travel, grab.shown) = (travel, plane);
        self.tools.hand.press = Press::Plane(grab);
        if is_new {
            let reach = SNAP * lens.grain(grab.anchor).unwrap_or_default();
            let event = PlaneEvent::Previewed { plane, reach };
            self.tools.plane_state.events.push(event);
        }
    }

    /// Tells the end of a drag.
    pub(super) fn end_plane(&mut self, grab: &Grab, is_committed: bool) {
        if !is_committed || grab.shown == grab.from {
            let plane = grab.from;
            self.tools
                .plane_state
                .events
                .push(PlaneEvent::Cancelled { plane });
            return;
        }
        self.tools.plane_state.rest = Some(match grab.grip {
            PlaneGrip::TurnU | PlaneGrip::TurnV => Rest {
                pivot: grab.anchor,
                home: grab.home,
            },
            PlaneGrip::Move => Rest {
                pivot: on_plane(&grab.shown, grab.anchor),
                home: grab.shown,
            },
        });
        self.tools.plane_state.events.push(PlaneEvent::Committed {
            from: grab.from,
            to: grab.shown,
        });
    }

    /// Draws the frame and the handles over the scene.
    pub(super) fn paint_handle(&self, painter: &Painter, rect: Rect) {
        let Some(PlaneHandle { plane, .. }) = &self.plane_handle else {
            return;
        };
        let Some(corners) = frame(plane, &self.data) else {
            return;
        };
        let (look, scale) = (&self.look, self.look.handle_scale);
        let seen = corners.map(|c| self.seen(c));
        for k in 0..4 {
            if let (Some(a), Some(b)) = (seen[k], seen[(k + 1) % 4]) {
                painter.line_segment([a, b], Stroke::new(2.5, look.under(90)));
                painter.line_segment([a, b], Stroke::new(1.0, look.accent));
            }
        }
        let lens = self.lens(rect);
        let grab = self.grabbed();
        let own = grab.map(|g| g.shown).filter(|own| is_same(own, plane));
        let own = own.unwrap_or(*plane);
        // The knob that moves lies over the arcs.
        for knob in self.plane_knobs(rect).iter().rev() {
            let Some(at) = lens.seen(knob.at).map(pos) else {
                continue;
            };
            let is_hot = self.tools.hand.hot == Some(Grip::Plane(knob.grip));
            let ink = if is_hot { look.ink } else { look.accent };
            if knob.grip == PlaneGrip::Move {
                let [x, y] = lens.pull(knob.at, plane.normal());
                paint_ways(painter, look, at, vec2(x as f32, y as f32), ink);
            } else {
                paint_turn(painter, look, (&lens, &own), knob, ink);
            }
            let rim = Stroke::new(1.5, look.under(200));
            painter.circle(at, 7.0 * scale, ink, rim);
            if let Some(grab) = grab.filter(|g| g.grip == knob.grip) {
                write(painter, look, at, self.plane_readout(grab));
            }
        }
    }

    /// How far a drag has gone, for a person: `+2.54 mm`, `-15°`.
    fn plane_readout(&self, grab: &Grab) -> String {
        let sign = if grab.travel > 0.0 { "+" } else { "" };
        match grab.grip {
            PlaneGrip::Move => format!("{sign}{}", self.unit.text(grab.travel)),
            PlaneGrip::TurnU | PlaneGrip::TurnV => format!("{sign}{}°", trimmed(grab.travel, 2)),
        }
    }
}

/// The arc that a handle turns along, with a head at both ends.
fn paint_turn(
    painter: &Painter,
    look: &Scene3dLook,
    (lens, plane): (&Lens, &Plane),
    knob: &Knob,
    ink: Color32,
) {
    let around = (knob.middle, look.handle_scale);
    let points: Option<Vec<_>> = (-8..=8_i8)
        .map(|k| {
            let degrees = knob.swing + ARC * f64::from(k) / 8.0;
            let on = on_circle(lens, plane, knob.grip, around, degrees)?;
            lens.seen(on).map(pos)
        })
        .collect();
    let Some(points) = points else { return };
    let [first, second, .., before, last] = points[..] else {
        return;
    };
    for (width, color) in [(4.0, look.under(150)), (2.0, ink)] {
        let stroke = Stroke::new(width, color);
        painter.add(egui::Shape::line(points.clone(), stroke));
        for (tip, from) in [(first, second), (last, before)] {
            paint_head(
                painter,
                tip,
                (tip - from).normalized() * look.handle_scale,
                stroke,
            );
        }
    }
}

/// Arrows to both sides for the way a handle goes.
fn paint_ways(painter: &Painter, look: &Scene3dLook, at: Pos2, way: Vec2, ink: Color32) {
    let scale = look.handle_scale;
    for side in [way, -way] {
        let tip = at + side * 24.0 * scale;
        for (width, color) in [(4.0, look.under(150)), (2.0, ink)] {
            let stroke = Stroke::new(width, color);
            painter.line_segment([at + side * 7.0 * scale, tip], stroke);
            paint_head(painter, tip, side * scale, stroke);
        }
    }
}

/// The two short lines at the tip of an arrow, as long as `heading` says.
fn paint_head(painter: &Painter, tip: Pos2, heading: Vec2, stroke: Stroke) {
    for turn in [heading.rot90(), -heading.rot90()] {
        painter.line_segment([tip, tip + (turn - heading) * 5.0], stroke);
    }
}

/// The way from the middle to a handle that turns, and the axis it turns about: a turn goes from the arm
/// toward the normal. `None` for the one that moves.
fn circle(grip: PlaneGrip, plane: &Plane) -> Option<(V3, V3)> {
    let arm = match grip {
        PlaneGrip::Move => return None,
        PlaneGrip::TurnU => plane.u(),
        PlaneGrip::TurnV => plane.v(),
    };
    Some((arm, cross(arm, plane.normal())))
}

/// A point of the circle of a turn, in degrees from the arm toward the normal. The circle has the same size
/// on the screen at every zoom and depth, that of the handles.
fn on_circle(
    lens: &Lens,
    plane: &Plane,
    grip: PlaneGrip,
    (middle, scale): (V3, f32),
    degrees: f64,
) -> Option<V3> {
    let radius = RADIUS * f64::from(scale);
    let (arm, _) = circle(grip, plane)?;
    let (sin, cos) = degrees.to_radians().sin_cos();
    let way = add(scaled(arm, cos), scaled(plane.normal(), sin));
    Some(add(middle, scaled(way, radius * lens.grain(middle)?)))
}

/// A plane turned about an axis through one of its points.
fn turned_by(plane: &Plane, pivot: V3, axis: V3, degrees: f64) -> Option<Plane> {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let turn = |v: V3| {
        let along = scaled(axis, dot(v, axis) * (1.0 - cos));
        add(along, add(scaled(v, cos), scaled(cross(axis, v), sin)))
    };
    let origin = add(pivot, turn(sub(plane.origin(), pivot)));
    Plane::with_u(origin, turn(plane.normal()), turn(plane.u())).ok()
}
