//! Measuring in a drawing: points and objects that are picked with the pointer, and the dimensions that
//! stay on the picture (`specs/VIEW-2D.md`, PV-V2D-6).

use std::fmt;

use ecad_draw::board::HOLES_KEY;
use ecad_draw::measure::{Gap, Object, Place};
use ecad_draw::{Bounds, DrawLayer, Prim, Pt};
use ecad_model::layer::Side;
use egui::{
    Align2, Color32, CursorIcon, Key, Modifiers, Painter, PointerButton, Pos2, Rect, Response,
    Shape, Stroke, Ui, vec2,
};

use super::DrawingView;
use super::selection::clip_segment;
use crate::assembly::LengthUnit;
use crate::navigation;
use crate::plate::{Labels, Plate};
use crate::scene3d::clicks::PickClicks;
use crate::scene3d::{Remembered, SceneWord};
use crate::words::{ViewWord, decimals, say};

/// How near the pointer has to be to a place that it takes, in points.
const REACH: f32 = 10.0;
/// How near it has to be to an object.
const NEAR: f32 = 3.0;
/// Size of the text of a dimension, in points, and of the name of a place.
const TEXT: (f32, f32) = (13.0, 11.0);
/// How far a place may lie from where it was to be the same, in millimetres.
const SAME: f32 = 1e-3;

/// What a [`DrawingView`] measures ([`DrawingView::ruler`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Ruler {
    /// From one point to another. The pointer takes centres, ends, corners, middles, lines and edges that are near.
    #[default]
    Distance,
    /// The least distance between two objects, such as a pad and a track, from edge to edge.
    Clearance,
}

/// What comes next while measuring. [`Display`](fmt::Display) says it in English.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RulerPrompt {
    /// The first point of a distance.
    FirstPoint,
    /// Its second point.
    SecondPoint,
    /// The first object of a clearance.
    FirstObject,
    /// Its second object.
    SecondObject,
}

impl fmt::Display for RulerPrompt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::FirstPoint => "Pick the first point",
            Self::SecondPoint => "Pick the second point",
            Self::FirstObject => "Pick a pad, a track or another object",
            Self::SecondObject => "Pick what to measure to",
        })
    }
}

/// A length that was measured in a drawing.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Dimension {
    /// Its number in the view, for [`DrawingView::remove_dimension`]. 0 for one that is not on the picture yet.
    pub id: u64,
    /// Where it begins, in millimetres.
    pub from: Pt,
    /// Where it ends.
    pub to: Pt,
    /// Millimetres.
    pub length: f64,
    /// How far the length may be off because curves are drawn as chords, in millimetres.
    pub tolerance: f64,
    picks: [Pick; 2],
}

impl Dimension {
    /// What was measured.
    pub fn ruler(&self) -> Ruler {
        match self.picks {
            [Pick::Place(_), _] => Ruler::Distance,
            [Pick::Object(..), _] => Ruler::Clearance,
        }
    }

    /// Whether it is between two objects that touch or overlap.
    pub fn is_touching(&self) -> bool {
        self.ruler() == Ruler::Clearance && self.length <= 0.0
    }

    /// The length for a person, to a micrometre or a little coarser and with `≈` where a curve makes it less sure: `≈ 0.203 mm`.
    pub fn text(&self, unit: LengthUnit) -> String {
        let sign = if self.tolerance > 0.0 { "≈ " } else { "" };
        format!("{sign}{} {}", number(self.length, unit), unit.symbol())
    }

    /// How far apart the ends are from left to right and from bottom to top, for a person: `X 3  Y 4`.
    pub fn components_text(&self, unit: LengthUnit) -> String {
        let [x, y] = [0, 1].map(|k| (f64::from(self.to[k]) - f64::from(self.from[k])).abs());
        format!("X {}  Y {}", number(x, unit), number(y, unit))
    }
}

fn number(mm: f64, unit: LengthUnit) -> String {
    ecad_scene::internal::trimmed(unit.from_mm(mm), decimals(unit, 3))
}

/// The measurement under way ([`DrawingView::ruler_state`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RulerState {
    /// What comes next.
    pub prompt: RulerPrompt,
    /// What a click would measure, once something was picked.
    pub preview: Option<Dimension>,
}

#[derive(Debug, Clone, PartialEq)]
enum Pick {
    Place(Place),
    /// An object, and where it was then: its number can mean another one in another drawing.
    Object(Object, Bounds),
}

/// What the answer of [`DrawingView::find`] depends on beside the drawing: what is measured, the place, the
/// zoom, the visible layers and the layer to prefer.
type Sought = (Ruler, Pt, f32, u64, Option<String>);

/// What a view keeps for measuring.
#[derive(Default)]
pub(super) struct Measuring {
    is_on: bool,
    first: Option<Pick>,
    hovered: Option<Pick>,
    dimensions: Vec<Dimension>,
    last_id: u64,
    clicks: PickClicks,
    /// What was last found under the pointer.
    last: Remembered<Sought, Option<Pick>>,
    /// The last clearance that was worked out.
    known: Option<([Object; 2], Option<Gap>)>,
    /// Whether a text field had the focus in the frame before. Escape takes it away before the view is shown.
    was_typing: bool,
}

/// The dimensions of a view, kept while its drawing is read again ([`DrawingView::keep_dimensions`]).
#[derive(Debug, Clone, Default)]
pub struct KeptDimensions {
    dimensions: Vec<Dimension>,
    last_id: u64,
}

impl KeptDimensions {
    /// The dimensions, the oldest first.
    pub fn all(&self) -> &[Dimension] {
        &self.dimensions
    }
}

impl DrawingView {
    /// The dimensions on the picture, for [`Self::restore_dimensions`] of another view of the same board.
    pub fn keep_dimensions(&self) -> KeptDimensions {
        KeptDimensions {
            dimensions: self.measuring.dimensions.clone(),
            last_id: self.measuring.last_id,
        }
    }

    /// Puts kept dimensions on the picture in place of those that are there. Those whose ends or objects are not where
    /// they were go, as with [`Self::set_drawing`]. Gives how many went.
    pub fn restore_dimensions(&mut self, kept: &KeptDimensions) -> usize {
        self.measuring.dimensions.clone_from(&kept.dimensions);
        self.measuring.last_id = self.measuring.last_id.max(kept.last_id);
        self.check_dimensions();
        kept.dimensions.len() - self.measuring.dimensions.len()
    }

    /// Turns measuring on or off. It is off at first. While it is on, clicks pick what [`Self::ruler`] measures,
    /// nothing is selected or hovered and no selection box is drawn; the camera moves as always. Turning it off
    /// keeps the dimensions.
    pub fn set_measuring(&mut self, on: bool) {
        if on != self.measuring.is_on {
            self.measuring.is_on = on;
            self.cancel_measuring();
            self.drag_box = None;
        }
    }

    /// Whether measuring is on.
    pub fn is_measuring(&self) -> bool {
        self.measuring.is_on
    }

    /// The dimensions on the picture, the oldest first.
    pub fn dimensions(&self) -> &[Dimension] {
        &self.measuring.dimensions
    }

    /// Takes a dimension from the picture. Tells whether there was one.
    pub fn remove_dimension(&mut self, id: u64) -> bool {
        let before = self.measuring.dimensions.len();
        self.measuring.dimensions.retain(|d| d.id != id);
        self.measuring.dimensions.len() < before
    }

    /// Takes all dimensions from the picture.
    pub fn clear_dimensions(&mut self) {
        self.measuring.dimensions.clear();
    }

    /// Drops what was picked first, as Escape does. The dimensions stay. Tells whether there was something.
    pub fn cancel_measuring(&mut self) -> bool {
        self.measuring.hovered = None;
        self.measuring.first.take().is_some()
    }

    /// The measurement under way, `None` while measuring is off.
    pub fn ruler_state(&self) -> Option<RulerState> {
        let measuring = &self.measuring;
        measuring.is_on.then(|| RulerState {
            prompt: match (self.ruler, self.first_pick().is_some()) {
                (Ruler::Distance, false) => RulerPrompt::FirstPoint,
                (Ruler::Distance, true) => RulerPrompt::SecondPoint,
                (Ruler::Clearance, false) => RulerPrompt::FirstObject,
                (Ruler::Clearance, true) => RulerPrompt::SecondObject,
            },
            preview: self.preview(),
        })
    }

    /// What was picked first, unless another thing is measured by now.
    fn first_pick(&self) -> Option<&Pick> {
        self.measuring.first.as_ref().filter(|pick| {
            let ruler = match pick {
                Pick::Place(_) => Ruler::Distance,
                Pick::Object(..) => Ruler::Clearance,
            };
            ruler == self.ruler
        })
    }

    fn preview(&self) -> Option<Dimension> {
        match (self.first_pick()?, self.measuring.hovered.as_ref()?) {
            (Pick::Place(from), Pick::Place(to)) => between(*from, *to),
            (Pick::Object(a, around), Pick::Object(b, box_b)) => {
                let (objects, gap) = self.measuring.known.as_ref()?;
                (objects[0] == *a && objects[1] == *b).then_some(())?;
                let picks = [
                    Pick::Object(a.clone(), *around),
                    Pick::Object(b.clone(), *box_b),
                ];
                gap.map(|gap| of_gap(gap, picks))
            }
            _ => None,
        }
    }

    /// Escape and the pointer while measuring. `visibility` stands for the layers that are visible. Gives the
    /// number of the dimension that a click completed.
    pub(super) fn measure_input(
        &mut self,
        ui: &Ui,
        rect: Rect,
        response: &Response,
        pointer: Option<Pos2>,
        visibility: u64,
    ) -> Option<u64> {
        let is_typing = ui.ctx().text_edit_focused();
        let was_typing = std::mem::replace(&mut self.measuring.was_typing, is_typing);
        if !self.measuring.is_on {
            return None;
        }
        if self.first_pick().is_none() {
            // A pick from another ruler cannot consume Escape or come back
            // after another switch of mode.
            self.measuring.first = None;
        } else if !is_typing
            && !was_typing
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            self.cancel_measuring();
        }
        let clicked = (response.clicked())
            .then(|| navigation::let_go_at(response, PointerButton::Primary))
            .flatten()
            .filter(|at| self.measuring.clicks.take(*at, response));
        if pointer.is_some() && !response.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let at = clicked.or(pointer.filter(|_| !response.dragged()));
        let modifiers = ui.input(|i| i.modifiers);
        self.measuring.hovered =
            at.and_then(|at| self.pick_at(self.camera.to_world(rect, at), modifiers, visibility));
        self.know_gap();
        clicked?;
        if self.measuring.hovered.is_none() {
            // A person who missed by a little clicks again at once.
            self.measuring.clicks.forget();
        }
        if self.first_pick().is_none() {
            self.measuring.first = self.measuring.hovered.take();
            return None;
        }
        // A click beside everything, or on the same thing again, means nothing.
        let mut dimension = self.preview()?;
        self.measuring.last_id += 1;
        dimension.id = self.measuring.last_id;
        self.measuring.dimensions.push(dimension);
        self.cancel_measuring();
        Some(self.measuring.last_id)
    }

    fn pick_at(&mut self, p: Pt, modifiers: Modifiers, visibility: u64) -> Option<Pick> {
        let is_free = modifiers.command || modifiers.ctrl;
        let found = if self.ruler == Ruler::Distance && is_free {
            Some(Pick::Place(Place::free(p)))
        } else {
            self.find(p, visibility)
        };
        match (found, self.first_pick()) {
            (Some(Pick::Place(place)), Some(Pick::Place(from))) if modifiers.shift => {
                Some(Pick::Place(Place::free(turned(from.at, place.at))))
            }
            (found, _) => found,
        }
    }

    /// The place or object near `p`. It goes through the whole drawing, so the last answer is kept for a
    /// pointer at rest.
    fn find(&mut self, p: Pt, visibility: u64) -> Option<Pick> {
        let scale = self.camera.scale;
        let prefer = match (self.ruler, self.first_pick()) {
            (Ruler::Distance, _) => None,
            // After a hole the copper of a pad is meant, and not its drill.
            (Ruler::Clearance, Some(Pick::Object(object, _))) => {
                Some(object.layer.clone()).filter(|layer| layer != HOLES_KEY)
            }
            (Ruler::Clearance, _) => self.active_layer.clone(),
        };
        let key = (self.ruler, p, scale, visibility, prefer);
        if let Some(known) = self.measuring.last.get(&key) {
            return known;
        }
        let shown = |layer: &DrawLayer| self.is_visible(&layer.key);
        let (drawing, bounds) = (&self.drawing, &self.item_bounds);
        let found = match self.ruler {
            Ruler::Distance => {
                let place = drawing.place_near(bounds, p, REACH / scale, &shown);
                Some(Pick::Place(place))
            }
            Ruler::Clearance => drawing
                .object_at(bounds, p, NEAR / scale, key.4.as_deref(), &shown)
                .and_then(|object| {
                    let around = drawing.object_bounds(&object)?;
                    Some(Pick::Object(object, around))
                }),
        };
        self.measuring.last.put(key, found)
    }

    /// Works out the clearance between what was picked and what is under the pointer, once for each pair.
    fn know_gap(&mut self) {
        let (Some(Pick::Object(a, _)), Some(Pick::Object(b, _))) =
            (self.first_pick(), &self.measuring.hovered)
        else {
            return;
        };
        let known = self.measuring.known.as_ref();
        if known.is_some_and(|(objects, _)| objects[0] == *a && objects[1] == *b) {
            return;
        }
        let gap = self.drawing.gap(&self.item_bounds, a, b);
        self.measuring.known = Some(([a.clone(), b.clone()], gap));
    }

    /// Drops what is not as it was in the drawing before: a dimension is never drawn between things that moved.
    pub(super) fn check_dimensions(&mut self) {
        let mut measuring = std::mem::take(&mut self.measuring);
        measuring.last.forget();
        measuring.known = None;
        measuring.hovered = None;
        if (measuring.first.as_mut()).is_some_and(|pick| !self.find_again(pick)) {
            measuring.first = None;
        }
        measuring.dimensions.retain_mut(|dimension| {
            if !dimension.picks.iter_mut().all(|pick| self.find_again(pick)) {
                return false;
            }
            let [Pick::Object(a, _), Pick::Object(b, _)] = &dimension.picks else {
                return true;
            };
            let Some(gap) = self.drawing.gap(&self.item_bounds, a, b) else {
                return false;
            };
            if !is_near(gap.from, dimension.from) || !is_near(gap.to, dimension.to) {
                return false;
            }
            // A shift within the retention tolerance can still open or close a gap.
            dimension.from = gap.from;
            dimension.to = gap.to;
            dimension.length = gap.distance;
            dimension.tolerance = gap.tolerance;
            true
        });
        self.measuring = measuring;
    }

    /// Whether what was picked is where it was, on a layer that is shown or hidden. An object takes the number
    /// that it has in this drawing.
    fn find_again(&self, pick: &mut Pick) -> bool {
        match pick {
            Pick::Place(place) => self.drawing.has_place(&self.item_bounds, place, SAME),
            Pick::Object(object, around) => {
                let now = (self.drawing).object_again(&self.item_bounds, object, around, SAME);
                now.map(|now| *object = now).is_some()
            }
        }
    }

    /// Draws the ways over the board.
    pub(super) fn paint_routes(&self, painter: &Painter, rect: Rect) {
        let place = |[x, y, _]: [f64; 3]| self.camera.to_screen(rect, [x as f32, y as f32]);
        let seen = if self.camera.mirrored {
            Side::Bottom
        } else {
            Side::Top
        };
        let mut labels = Labels::default();
        for route in &self.routes {
            route.paint(
                painter,
                seen,
                |p| Some(place(p)),
                |leg| within(rect, leg.map(place)),
                [Color32::WHITE, SHADE],
                &mut labels,
            );
        }
        labels.paint(painter);
    }

    /// Draws the dimensions, what was picked and what a click would pick, and all texts over all lines.
    pub(super) fn paint_ruler(&self, painter: &Painter, rect: Rect) {
        let mut labels = Labels::default();
        self.paint_measured(painter, rect, &mut labels);
        labels.paint(painter);
    }

    fn paint_measured(&self, painter: &Painter, rect: Rect, labels: &mut Labels) {
        let look = &self.look;
        for dimension in &self.measuring.dimensions {
            self.paint_dimension(painter, rect, dimension, look.dimension, labels);
        }
        if !self.measuring.is_on {
            return;
        }
        let hovered = self.measuring.hovered.as_ref();
        for (pick, color) in [(hovered, look.measuring), (self.first_pick(), look.picked)] {
            if let Some(pick) = pick {
                self.paint_pick(painter, rect, pick, color);
            }
        }
        if let Some(preview) = self.preview() {
            self.paint_dimension(painter, rect, &preview, look.measuring, labels);
        }
        if let Some(Pick::Place(Place {
            at,
            snap: Some(snap),
            ..
        })) = hovered
        {
            let name = say(painter.ctx(), ViewWord::Snap(*snap)).into_owned();
            let at = self.camera.to_screen(rect, *at) + vec2(12.0, 12.0);
            write(painter, (name, TEXT.1), Align2::LEFT_TOP, at, None, labels);
        }
    }

    fn paint_pick(&self, painter: &Painter, rect: Rect, pick: &Pick, color: Color32) {
        let at = |p: &Pt| self.camera.to_screen(rect, *p);
        match pick {
            Pick::Place(place) => {
                let at = at(&place.at);
                let radius = if place.snap.is_some() { 5.0 } else { 3.0 };
                painter.circle_stroke(at, radius, Stroke::new(3.5, SHADE));
                painter.circle_stroke(at, radius, Stroke::new(1.5, color));
            }
            Pick::Object(object, _) => {
                let line = Stroke::new(2.0, color);
                for prim in self.drawing.object_prims(object) {
                    match prim.as_ref() {
                        Prim::Fill { rings } => {
                            for ring in rings {
                                painter
                                    .add(Shape::closed_line(ring.iter().map(at).collect(), line));
                            }
                        }
                        Prim::Stroke {
                            points,
                            width,
                            closed,
                        } => {
                            let width = (width * self.camera.scale).max(2.0);
                            let line = Stroke::new(width, color.gamma_multiply(0.75));
                            let points = points.iter().map(at).collect();
                            painter.add(if *closed {
                                Shape::closed_line(points, line)
                            } else {
                                Shape::line(points, line)
                            });
                        }
                        Prim::Circle { center, radius, .. } => {
                            painter.circle_stroke(at(center), radius * self.camera.scale, line);
                        }
                        Prim::Text { .. } | Prim::Image { .. } => {}
                    }
                }
            }
        }
    }

    fn paint_dimension(
        &self,
        painter: &Painter,
        rect: Rect,
        dimension: &Dimension,
        color: Color32,
        labels: &mut Labels,
    ) {
        let ends = [dimension.from, dimension.to].map(|p| self.camera.to_screen(rect, p));
        let Some([a, b]) = within(rect, ends) else {
            return;
        };
        for (more, color) in [(2.0, SHADE), (0.0, color)] {
            painter.line_segment([a, b], Stroke::new(1.8 + more, color));
            for end in ends {
                painter.circle_filled(end, 2.5 + more / 2.0, color);
            }
        }
        let mut text = dimension.text(self.unit);
        let more = if dimension.is_touching() {
            say(painter.ctx(), SceneWord::Touching).into_owned()
        } else {
            dimension.components_text(self.unit)
        };
        text = format!("{text}\n{more}");
        let beside = a + (b - a) / 2.0 + vec2(10.0, -8.0);
        write(
            painter,
            (text, TEXT.0),
            Align2::LEFT_BOTTOM,
            beside,
            Some(color),
            labels,
        );
    }
}

/// Under the lines, to set them off from the copper.
const SHADE: Color32 = Color32::from_black_alpha(190);

/// Adds text on a plate, within the picture and clear of the labels before it.
fn write(
    painter: &Painter,
    text: (String, f32),
    anchor: Align2,
    at: Pos2,
    edge: Option<Color32>,
    labels: &mut Labels,
) {
    let mut plate = Plate::new(painter, text, [Color32::WHITE, SHADE], anchor, at);
    if let Some(edge) = edge {
        plate = plate.edged(edge);
    }
    labels.add(painter, plate);
}

fn is_near(a: Pt, b: Pt) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) <= SAME
}

fn between(from: Place, to: Place) -> Option<Dimension> {
    let [x, y] = [0, 1].map(|k| f64::from(to.at[k]) - f64::from(from.at[k]));
    let length = x.hypot(y);
    (length > 0.0).then_some(Dimension {
        id: 0,
        from: from.at,
        to: to.at,
        length,
        tolerance: 0.0,
        picks: [Pick::Place(from), Pick::Place(to)],
    })
}

fn of_gap(gap: Gap, picks: [Pick; 2]) -> Dimension {
    Dimension {
        id: 0,
        from: gap.from,
        to: gap.to,
        length: gap.distance,
        tolerance: gap.tolerance,
        picks,
    }
}

/// `to` moved square to the nearest of the eight directions from `from` that are 45 degrees apart.
fn turned(from: Pt, to: Pt) -> Pt {
    let [x, y] = [0, 1].map(|k| f64::from(to[k]) - f64::from(from[k]));
    let step = std::f64::consts::FRAC_PI_4;
    // Without the rounding of a sine, a level line stays level.
    let [u, v] = match ((y.atan2(x) / step).round() as i32).rem_euclid(4) {
        0 => [1.0, 0.0],
        1 => [1.0, 1.0],
        2 => [0.0, 1.0],
        _ => [1.0, -1.0],
    };
    let along = (x * u + y * v) / (u * u + v * v);
    [from[0] + (along * u) as f32, from[1] + (along * v) as f32]
}

/// The part of a line that is in `rect`.
fn within(rect: Rect, [a, b]: [Pos2; 2]) -> Option<[Pos2; 2]> {
    let (from, to) = clip_segment(a, b, rect)?;
    Some([from, to].map(|t| a + (b - a) * t as f32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn a_line_is_cut_where_it_leaves_the_picture() {
        let rect = Rect::from_min_max(pos2(10.0, 20.0), pos2(110.0, 70.0));
        let cut = |a, b| within(rect, [a, b]);
        let inside = [pos2(20.0, 30.0), pos2(90.0, 60.0)];
        assert_eq!(cut(inside[0], inside[1]), Some(inside));
        let through = cut(pos2(-90.0, 45.0), pos2(210.0, 45.0));
        assert_eq!(through, Some([pos2(10.0, 45.0), pos2(110.0, 45.0)]));
        assert_eq!(cut(pos2(0.0, 0.0), pos2(200.0, 10.0)), None);
        // What only touches the border is there, as is a line without a length.
        let corner = pos2(10.0, 20.0);
        assert_eq!(cut(pos2(0.0, 30.0), pos2(20.0, 10.0)), Some([corner; 2]));
        assert_eq!(cut(inside[0], inside[0]), Some([inside[0]; 2]));
        assert_eq!(cut(pos2(0.0, 0.0), pos2(0.0, 0.0)), None);
    }
}
