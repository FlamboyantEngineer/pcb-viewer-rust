//! Places on the board in the 3D view: markers, the point under the pointer and framing.

use std::collections::BTreeSet;

use ecad_draw::Pt;
use ecad_model::Board;
use ecad_model::layer::Side;
use egui::{Align2, Color32, FontId, Painter, Pos2, Stroke};

use super::camera::Angles;
use super::flat::{contains, flat_polygon};
use super::{EMPTY_BOX, Hit, OrbitCamera, Scene3dView, ViewPreset, grow};
use crate::canvas::OverlayKind;

/// Radius of a marker's head, in screen points.
const HEAD: f32 = 9.0;
/// How far from its middle a marker's head still takes the pointer.
const REACH: f32 = 11.0;
/// Radius of the ring around a marker that is active or under the pointer.
const RING: f32 = 13.0;
/// Room left around a framed area, in millimetres.
const AROUND: f32 = 6.0;
/// The angle to the board, in degrees, below which its sides are not seen.
const EDGE_ON: f32 = 10.0;

/// The side of the board that a camera looks at.
fn side_of(camera: &OrbitCamera) -> Side {
    if camera.pitch < 0.0 {
        Side::Bottom
    } else {
        Side::Top
    }
}

/// White, or black where white has a contrast of less than 2.5 to the colour, as WCAG 2 defines it.
pub(super) fn read_on(fill: Color32) -> Color32 {
    let [r, g, b, _] = egui::Rgba::from(fill.to_opaque()).to_array();
    let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    if 1.05 / (light + 0.05) < 2.5 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// A marker on a face of the board, such as a review finding.
#[derive(Debug, Clone, PartialEq)]
pub struct Overlay3d {
    /// The instance whose board it is on, 0 for the scene's own. It goes along when that is moved, and is not
    /// drawn when the scene has no such instance.
    pub instance: u32,
    /// Where it is, in millimetres of that board as in the 2D view.
    pub kind: OverlayKind,
    /// The side it is on: it is drawn and picked only while that side is seen. `None` for a
    /// marker of both sides.
    pub side: Option<Side>,
    /// Height above the middle of the board, millimetres. `None` for the face of its side.
    pub height: Option<f32>,
    /// Colour of the outline and of the ring.
    pub color: Color32,
    /// Colour inside, [`Self::color`] when `None`.
    pub fill: Option<Color32>,
    /// Short label, such as a finding number.
    pub label: Option<String>,
    /// Colour of the label and of the rim around the head. `None` for white, or black where white cannot be read on
    /// the colour inside.
    pub ink: Option<Color32>,
    /// Drawn emphasised.
    pub active: bool,
}

impl Overlay3d {
    /// A marker of both sides without a label, on the scene's own board.
    pub fn new(kind: OverlayKind, color: Color32) -> Self {
        Self {
            instance: 0,
            kind,
            side: None,
            height: None,
            color,
            fill: None,
            label: None,
            ink: None,
            active: false,
        }
    }
}

/// What a secondary click of the 3D view hit, for a context menu.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SceneContext {
    /// The board point, see [`Scene3dView::board_point_at`].
    pub point: Option<(Pt, Side)>,
    /// The surface there, as [`Scene3dEvents::clicked`](super::Scene3dEvents::clicked) tells it.
    pub hit: Option<Hit>,
    /// The marker, by its index in the list given to [`Scene3dView::show_with`].
    pub overlay: Option<usize>,
}

/// A marker on the screen.
pub(super) struct Placed {
    center: Pos2,
    zone: Option<[Pos2; 4]>,
}

impl Placed {
    pub fn is_hit(&self, p: Pos2) -> bool {
        p.distance(self.center) <= REACH || self.zone.is_some_and(|z| contains(&z, p))
    }

    pub fn paint(&self, painter: &Painter, o: &Overlay3d, hovered: bool) {
        let fill = o.fill.unwrap_or(o.color);
        let ink = o.ink.unwrap_or_else(|| read_on(fill));
        if let Some(corners) = self.zone {
            let (opacity, width) = if o.active { (0.3, 3.0) } else { (0.15, 1.5) };
            painter.add(flat_polygon(
                corners.into(),
                fill.gamma_multiply(opacity),
                Stroke::new(width, o.color),
            ));
        }
        if o.active || hovered {
            painter.circle_stroke(self.center, RING, Stroke::new(2.0, o.color));
        }
        painter.circle(self.center, HEAD, fill, Stroke::new(2.0, ink));
        if let Some(label) = &o.label {
            // A long number becomes smaller rather than leaving the head.
            let size = 27.0 / label.chars().count().max(1) as f32;
            painter.text(
                self.center,
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(size.min(10.0)),
                ink,
            );
        }
    }
}

/// Height of a face of a board above its middle.
fn face(thickness: f32, side: Side) -> f32 {
    match side {
        Side::Top => thickness / 2.0,
        Side::Bottom => -thickness / 2.0,
    }
}

impl Scene3dView {
    /// The width of the view in the last frame for each point of its height, at most 1: what is as wide as it is
    /// high is framed from farther away where the view is narrow.
    fn narrowness(&self) -> f32 {
        let rect = self.picture.last.0;
        if rect.is_positive() {
            rect.aspect_ratio().min(1.0)
        } else {
            1.0
        }
    }

    /// The side of the board the camera looks at.
    pub fn viewed_side(&self) -> Side {
        side_of(&self.camera)
    }

    /// The side of the board of an instance that the camera looks at, as that board lies now.
    fn seen_side(&self, instance: u32) -> Side {
        let back = self.data.instance_transform(instance).inverse();
        if back.direction(self.camera.direction().map(f64::from))[2] > 0.0 {
            Side::Bottom
        } else {
            Side::Top
        }
    }

    /// The point of the board's face, in board millimetres, that a point of the view shows, and
    /// the side of that face. It is on the plane of the face also where a tall part or nothing is
    /// seen, so a place does not move with what stands on it. `None` outside the view of the last
    /// frame, where the view looks past the plane, and in a scene without a board of its own
    /// ([`Self::board_point_of`]).
    pub fn board_point_at(&self, pos: Pos2) -> Option<(Pt, Side)> {
        self.board_point_of(0, pos)
    }

    /// [`Self::board_point_at`] for the board of an instance, where it is now. [`Hit::mesh`] tells which
    /// one is under the pointer. `None` also for an instance that is not there.
    pub fn board_point_of(&self, instance: u32, pos: Pos2) -> Option<(Pt, Side)> {
        let (rect, _) = self.picture.last;
        if !rect.is_positive() || !rect.contains(pos) {
            return None;
        }
        let ([x, y], thickness) = self.data.instance_board(instance)?;
        let side = self.seen_side(instance);
        let back = self.data.instance_transform(instance).inverse();
        let (from, along) = self.ray_at(rect, pos);
        let from = back.point(from.map(f64::from));
        let along = back.direction(along.map(f64::from));
        let toward = match side {
            Side::Top => -along[2],
            Side::Bottom => along[2],
        };
        if toward <= 1e-5 {
            return None;
        }
        let t = (f64::from(face(thickness, side)) - from[2]) / along[2];
        if !t.is_finite() || t <= 0.0 {
            return None;
        }
        let at = [from[0] + t * along[0], from[1] + t * along[1]];
        Some(([at[0] as f32 + x, at[1] as f32 + y], side))
    }

    /// Where a marker is seen in the last frame; `None` when it is not.
    pub(super) fn place_overlay(&self, o: &Overlay3d) -> Option<Placed> {
        let viewed = self.seen_side(o.instance);
        if o.side.is_some_and(|side| side != viewed) {
            return None;
        }
        let (_, thickness) = self.data.instance_board(o.instance)?;
        let z = o.height.unwrap_or_else(|| face(thickness, viewed));
        let project = |x: f32, y: f32| {
            let p = [x, y, z].map(f64::from);
            let finite = p.iter().all(|v| v.is_finite());
            let at = finite.then(|| self.data.from_board_of(o.instance, p))??;
            self.project(at.map(|v| v as f32))
        };
        match o.kind {
            OverlayKind::Point([x, y]) => Some(Placed {
                center: project(x, y)?,
                zone: None,
            }),
            OverlayKind::Zone(b) => {
                if b.is_empty() {
                    return None;
                }
                let [x, y] = b.center();
                let corners = [
                    project(b.min[0], b.min[1]),
                    project(b.max[0], b.min[1]),
                    project(b.max[0], b.max[1]),
                    project(b.min[0], b.max[1]),
                ];
                let zone = match corners {
                    [Some(a), Some(b), Some(c), Some(d)] => Some([a, b, c, d]),
                    _ => None,
                };
                Some(Placed {
                    center: project(x, y)?,
                    zone,
                })
            }
        }
    }

    /// Draws the ways of [`Self::routes`] whose boards are there.
    pub(super) fn paint_routes(&self, painter: &Painter) {
        let mut labels = Vec::new();
        for route in &self.routes {
            let place = |p| self.data.from_board_of(route.instance, p);
            route.paint(
                painter,
                self.seen_side(route.instance),
                |p| self.project(place(p)?.map(|v| v as f32)),
                |[p, q]| self.project_segment([place(p)?, place(q)?]),
                self.look.plate(),
                &mut labels,
            );
        }
    }

    /// Turns the camera to a side of the board, keeping its angle to the board, unless it looks
    /// at that side already or is on its way there ([`Self::glide_to`]). One that looks along the board, from
    /// less than 10 degrees, would see nothing of the side so: it looks upright from 45 degrees then.
    pub fn turn_to(&mut self, side: Side) {
        let mut camera = self.settled_camera();
        if side_of(&camera) == side {
            return;
        }
        camera.pitch = -camera.pitch;
        if camera.pitch.abs() < EDGE_ON {
            camera.roll = 0.0;
            camera.pitch = match side {
                Side::Top => 45.0,
                Side::Bottom => -45.0,
            };
        }
        Angles::of(&camera).put(&mut self.camera);
    }

    /// Centres on components. When all are mounted on the side that is not seen, the camera
    /// turns to it: they would be behind the board. Returns whether any of them has a model;
    /// without one nothing moves, and [`Self::focus_board`] can show their pads.
    pub fn focus_components(&mut self, parts: impl IntoIterator<Item = usize>) -> bool {
        let mut around = EMPTY_BOX;
        let mut sides = [false; 2];
        for part in parts {
            if let Some((low, high)) = self.data.components.get(&part) {
                grow(&mut around, *low);
                grow(&mut around, *high);
                match self.data.mounted_side(part) {
                    Some(Side::Top) => sides[0] = true,
                    Some(Side::Bottom) => sides[1] = true,
                    None => {}
                }
            }
        }
        let (low, high) = around;
        if low[0] > high[0] {
            return false;
        }
        match sides {
            [true, false] => self.turn_to(Side::Top),
            [false, true] => self.turn_to(Side::Bottom),
            _ => {}
        }
        self.picture.fitted = true;
        self.camera.target = [0, 1, 2].map(|i| f32::midpoint(low[i], high[i]));
        let size = [0, 1, 2]
            .map(|i| high[i] - low[i])
            .into_iter()
            .fold(2.0, f32::max)
            / self.narrowness();
        self.camera.distance = self.camera.distance.min(size * 8.0).max(size * 3.0);
        true
    }

    /// Frames parts and nets of `board`, of which this is the scene, together: with their pads and
    /// copper ([`Board::bbox_of`]), so that a net without pads and a part without a model are found.
    /// As [`Self::focus_board`] does with a `side`. Returns whether the board has any of them.
    pub fn focus_items(
        &mut self,
        board: &Board,
        parts: &BTreeSet<usize>,
        nets: &BTreeSet<usize>,
        side: Option<Side>,
    ) -> bool {
        let b = board.bbox_of(parts, nets);
        let found = !b.is_empty();
        if found {
            let [min, max] = [b.min, b.max].map(ecad_draw::pt);
            self.focus_board(&ecad_draw::Bounds { min, max }, side);
        }
        found
    }

    /// Frames an area of the board, given in board millimetres, for something without a model such
    /// as a pad, a net or a marker. With a `side` the camera looks straight at that side; without
    /// one it keeps its direction. An empty area moves nothing.
    pub fn focus_board(&mut self, area: &ecad_draw::Bounds, side: Option<Side>) {
        let corners = area.min.iter().chain(&area.max);
        if area.is_empty() || !corners.into_iter().all(|v| v.is_finite()) {
            return;
        }
        let mut camera = self.camera;
        let narrowness = self.narrowness();
        camera.fit_aspect(self.data.bounds, narrowness);
        match side {
            Some(Side::Top) => camera.preset(ViewPreset::Top),
            Some(Side::Bottom) => camera.preset(ViewPreset::Bottom),
            None => {}
        }
        let z = face(self.data.thickness, side.unwrap_or(self.viewed_side()));
        let [x, y] = area.center();
        camera.target = self.data.from_board([x, y, z]);
        let width = (area.max[0] - area.min[0]).max(area.max[1] - area.min[1]);
        camera.distance = (camera.distance).min((width + AROUND) * 2.5 / narrowness);
        // A turn goes on beside it when the direction stays.
        (self.camera, self.picture.fitted) = (camera, true);
    }
}
