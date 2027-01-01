//! Measuring in a drawing: the place that is meant near a point, the object under it, and the least
//! distance between two objects.
//!
//! ```
//! use ecad_draw::board::{BoardOptions, board_drawing};
//! use ecad_draw::measure::Snap;
//! use ecad_model::{Board, geometry::{Contour, Point}};
//!
//! let board = Board {
//!     outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
//!     ..Board::default()
//! };
//! let drawing = board_drawing(&board, &BoardOptions::default());
//! let place = drawing.place_near(&drawing.item_bounds(), [19.8, 9.9], 0.5, &|l| l.visible);
//! assert_eq!((place.at, place.snap), ([20.0, 10.0], Some(Snap::Corner)));
//! ```

use std::borrow::Cow;
use std::collections::HashMap;

use ecad_model::plane2d::{self, Xy as P, along, cross, distance, dot, less, nearest_on};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::{
    Bounds, DrawLayer, Drawing, Item, ItemBounds, LayerKind, Owner, Prim, Pt, TOLERANCE,
    dist_to_polyline, item_hit, tess, winds,
};

/// The least turn between two edges that is a corner, in radians. The chords of a curve turn less.
const CORNER: f64 = 0.52;
/// The most that two edges of one straight line turn, in radians, from the rounding of their points.
const STRAIGHT: f64 = 2e-3;
/// Edges that are compared in one go, or left out in one go by the box around them.
const RUN: usize = 16;

/// The key that an [`Object`] has for its layer when it is the edge of the board: that of the substrate, which
/// lies under all layers, with its cut-outs.
pub const BOARD_EDGE: &str = "board_edge";

/// What a [`Place`] is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Snap {
    /// The middle of a pad, a via, a hole or a circle.
    Center,
    /// The end of a track or line.
    End,
    /// A corner of a line or an area.
    Corner,
    /// The middle of a straight track, line or side.
    Middle,
    /// Along the middle of a track or line.
    Line,
    /// On the edge of a pad, a track or an area.
    Edge,
}

impl Snap {
    /// Its name in English, such as `Centre`.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Center => "Centre",
            Self::End => "End",
            Self::Corner => "Corner",
            Self::Middle => "Middle",
            Self::Line => "Centre line",
            Self::Edge => "Edge",
        }
    }

    /// Of several places at one spot, the one that says the most.
    fn rank(self) -> f32 {
        match self {
            Self::Center => 0.0,
            Self::End => 1.0,
            Self::Corner => 2.0,
            Self::Middle | Self::Line => 3.0,
            Self::Edge => 4.0,
        }
    }

    fn is_point(self) -> bool {
        !matches!(self, Self::Line | Self::Edge)
    }

    /// Whether it says the same of a place as `other`. What was the middle of a line can be the edge of an area.
    fn is_like(self, other: Self) -> bool {
        self == other || !self.is_point() && !other.is_point()
    }
}

/// A point of a drawing to measure from.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Place {
    /// Where it is, in millimetres.
    pub at: Pt,
    /// What it is on. `None` where nothing is near.
    pub snap: Option<Snap>,
}

impl Place {
    /// A place on nothing.
    pub fn free(at: Pt) -> Self {
        Self { at, snap: None }
    }
}

/// One object on one layer of a drawing: a pad, a via, a track, a hole, a zone with all its islands, the edge of
/// the board, or a single line or area of anything else.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Object {
    /// The key of the layer, or [`BOARD_EDGE`].
    pub layer: String,
    /// What it belongs to.
    pub owner: Option<Owner>,
    /// Its first item on the layer.
    item: usize,
}

/// The least distance between two objects.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Gap {
    /// The nearest point of the first, in millimetres.
    pub from: Pt,
    /// The nearest point of the second.
    pub to: Pt,
    /// Millimetres. 0 where they touch or overlap.
    pub distance: f64,
    /// How far the distance may be off because curves are drawn as chords, in millimetres. 0 between straight
    /// edges, round pads and vias.
    pub tolerance: f64,
}

fn wide(p: Pt) -> P {
    p.map(f64::from)
}

fn narrow(p: P) -> Pt {
    p.map(|v| v as f32)
}

/// Whether an item is something that can be measured: no text, no picture and no dashes around an area that
/// holds nothing.
fn is_solid(item: &Item) -> bool {
    let is_figure = matches!(
        &item.prim,
        Prim::Fill { .. } | Prim::Stroke { .. } | Prim::Circle { .. }
    );
    is_figure && !item.lettering && !item.keepout
}

/// Whether an owner is one thing whose items on a layer belong together. The artwork of a component does not:
/// its lines are measured one by one.
fn is_whole(owner: Owner) -> bool {
    matches!(
        owner,
        Owner::Pad(_)
            | Owner::Via(_)
            | Owner::Track(_)
            | Owner::Zone(_)
            | Owner::Hole(_)
            | Owner::Graphic(_)
    )
}

/// Whether an item is the copper or the hole of a pad or a via, or a hole of the board. Tracks end in them.
fn is_land(layer: &DrawLayer, item: &Item) -> bool {
    matches!(layer.kind, LayerKind::Copper | LayerKind::Drill)
        && matches!(
            item.owner,
            Some(Owner::Pad(_) | Owner::Via(_) | Owner::Hole(_))
        )
}

/// Whether an item is the drill of a pad or a via. Inside it the copper of its owner is meant, where that is shown.
fn is_drill_of_land(layer: &DrawLayer, item: &Item) -> bool {
    layer.kind == LayerKind::Drill && matches!(item.owner, Some(Owner::Pad(_) | Owner::Via(_)))
}

/// How far beside an item a point still means it: enough for one that is thinner than `tolerance` on both
/// sides, and nothing for one that is wide enough to be pointed at.
fn leeway(item: &Item, around: &Bounds, tolerance: f32) -> f32 {
    let width = match &item.prim {
        Prim::Stroke { width, .. } => *width,
        Prim::Circle { width, .. } if *width > 0.0 => *width,
        _ => around.size()[0].min(around.size()[1]),
    };
    (tolerance - width / 2.0).max(0.0)
}

/// The circle whose chords a ring is, such as that of a round pad: its middle and radius.
fn round(ring: &[Pt]) -> Option<(P, f64)> {
    /// The fewest corners of a curve that is a whole turn.
    const LEAST: usize = 12;
    if ring.len() < LEAST {
        return None;
    }
    let around = Bounds::of(ring.iter().copied());
    let center = [0, 1].map(|k| f64::midpoint(around.min[k].into(), around.max[k].into()));
    let radius = distance(center, wide(ring[0]));
    // The corners are rounded to single precision.
    let reach = ring.iter().flatten().fold(0.0_f32, |m, v| m.max(v.abs()));
    let slack = f64::from(reach) * f64::from(f32::EPSILON) * 2.0 + 1e-6;
    let is_round = |p: &Pt| (distance(center, wide(*p)) - radius).abs() <= slack;
    ring.iter().all(is_round).then_some((center, radius))
}

/// The edges of a line or a ring, each with how it turns into the next one at both of its ends.
struct Edges {
    points: Vec<P>,
    closed: bool,
}

impl Edges {
    fn new(points: &[Pt], closed: bool) -> Self {
        let mut kept: Vec<P> = Vec::with_capacity(points.len());
        for p in points.iter().map(|p| wide(*p)) {
            if kept.last() != Some(&p) {
                kept.push(p);
            }
        }
        if closed && kept.len() > 1 && kept.first() == kept.last() {
            kept.pop();
        }
        Self {
            points: kept,
            closed,
        }
    }

    fn len(&self) -> usize {
        let n = self.points.len();
        if self.closed && n > 2 {
            n
        } else {
            n.saturating_sub(1)
        }
    }

    fn edge(&self, i: usize) -> [P; 2] {
        [self.points[i], self.points[(i + 1) % self.points.len()]]
    }

    /// The turn at a point, in radians. `None` at the end of an open line.
    fn turn(&self, i: usize) -> Option<f64> {
        let n = self.points.len();
        let has_both = self.closed && n > 2 || i > 0 && i + 1 < n;
        has_both.then(|| {
            let (before, at) = (self.points[(i + n - 1) % n], self.points[i]);
            let (a, b) = (less(at, before), less(self.points[(i + 1) % n], at));
            cross(a, b).atan2(dot(a, b)).abs()
        })
    }

    /// Whether an edge is a chord of a curve.
    fn is_chord(&self, i: usize) -> bool {
        let bends = |i: usize| {
            self.turn(i % self.points.len())
                .is_some_and(|turn| turn > STRAIGHT && turn < CORNER)
        };
        bends(i) || bends(i + 1)
    }

    fn length(&self, i: usize) -> f64 {
        let [a, b] = self.edge(i);
        distance(a, b)
    }

    /// Whether an edge is a side of its own, and not a chord: it ends in corners, or in curves whose chords
    /// are much shorter.
    fn is_side(&self, i: usize) -> bool {
        let n = self.len();
        let ends = |at: usize, next: usize| {
            let turn = self.turn(at % self.points.len());
            turn.is_none_or(|turn| turn >= CORNER) || self.length(next) * 3.0 < self.length(i)
        };
        ends(i, (i + n - 1) % n) && ends(i + 1, (i + 1) % n)
    }
}

/// The best place so far: points go before lines and edges.
struct Search {
    p: P,
    reach: f32,
    /// Looks for places of this kind only.
    only: Option<Snap>,
    best: Option<(bool, f32, Place)>,
}

impl Search {
    fn offer(&mut self, snap: Snap, at: P) {
        if self.only.is_some_and(|only| !only.is_like(snap)) {
            return;
        }
        let far = distance(self.p, at) as f32;
        let reach = if snap.is_point() {
            self.reach
        } else {
            self.reach * 0.6
        };
        if far > reach || far.is_nan() {
            return;
        }
        // Two places at one spot differ by their rank only.
        let far = far + snap.rank() * self.reach * 0.02;
        let is_better = self
            .best
            .is_none_or(|(is_point, before, _)| (snap.is_point(), -far) > (is_point, -before));
        if is_better {
            let place = Place {
                at: narrow(at),
                snap: Some(snap),
            };
            self.best = Some((snap.is_point(), far, place));
        }
    }

    fn edges(&mut self, edges: &Edges, side: Snap) -> Option<P> {
        for (i, at) in edges.points.iter().enumerate() {
            match edges.turn(i) {
                None => self.offer(Snap::End, *at),
                Some(turn) if turn >= CORNER => self.offer(Snap::Corner, *at),
                Some(_) => {}
            }
        }
        let mut nearest: Option<(f64, P)> = None;
        for i in 0..edges.len() {
            let [a, b] = edges.edge(i);
            if edges.length(i) > 3.0 * f64::from(self.reach) && edges.is_side(i) {
                self.offer(Snap::Middle, along(a, less(b, a), 0.5));
            }
            let on = nearest_on([a, b], self.p);
            let far = distance(on, self.p);
            if nearest.is_none_or(|(before, _)| far < before) {
                nearest = Some((far, on));
            }
        }
        let (_, on) = nearest?;
        self.offer(side, on);
        Some(on)
    }

    /// The edge of a line `half` as wide on each side of `on`, its nearest point. At a bend that side goes on inside
    /// the next leg, or the next chord of a curve. The edge is then the side of that one.
    fn rim(&mut self, edges: &Edges, on: P, half: f64) {
        /// How deep in the ink a place on its edge may be, in millimetres: more than its coordinates are rounded
        /// by, and less than is written.
        const DEPTH: f64 = 1e-4;
        /// How many legs are followed. One is enough at a turn of up to a right angle.
        const STEPS: usize = 4;
        let (mut from, mut on) = (self.p, on);
        for _ in 0..STEPS {
            let far = distance(from, on);
            if half <= 0.0 || far <= 0.0 {
                return;
            }
            let at = along(on, less(from, on), half / far);
            let legs = (0..edges.len()).map(|i| nearest_on(edges.edge(i), at));
            let nearest = legs.min_by(|a, b| distance(*a, at).total_cmp(&distance(*b, at)));
            let Some(inside) = nearest.filter(|leg| distance(*leg, at) < half - DEPTH) else {
                self.offer(Snap::Edge, at);
                return;
            };
            (from, on) = (at, inside);
        }
    }

    fn item(&mut self, item: &Item, bounds: &Bounds, is_outline: bool) {
        match &item.prim {
            Prim::Circle {
                center,
                radius,
                width,
            } => {
                let center = wide(*center);
                self.offer(Snap::Center, center);
                let far = distance(self.p, center);
                if far > 0.0 {
                    let on = along(center, less(self.p, center), f64::from(*radius) / far);
                    if *width > 0.0 {
                        self.offer(Snap::Line, on);
                    } else {
                        self.offer(Snap::Edge, on);
                    }
                }
            }
            Prim::Stroke {
                points,
                width,
                closed,
            } => {
                let edges = Edges::new(points, *closed);
                let on = self.edges(&edges, Snap::Line);
                if let Some(on) = on.filter(|_| !is_outline) {
                    self.rim(&edges, on, f64::from(*width) / 2.0);
                }
            }
            Prim::Fill { rings } => {
                // The middle of its box is that of a round hole, and of a slot at any angle.
                if matches!(item.owner, Some(Owner::Pad(_) | Owner::Hole(_))) {
                    self.offer(Snap::Center, wide(bounds.center()));
                }
                for ring in rings {
                    self.edges(&Edges::new(ring, true), Snap::Edge);
                }
            }
            Prim::Text { .. } | Prim::Image { .. } => {}
        }
    }
}

/// An edge or a point with ink of `half` its width around it.
struct Edge {
    ends: [P; 2],
    half: f64,
    is_chord: bool,
}

/// Neighbouring edges with the box around their ink.
struct Run {
    edges: std::ops::Range<usize>,
    low: P,
    high: P,
}

/// The ink of an object.
#[derive(Default)]
struct Body {
    edges: Vec<Edge>,
    runs: Vec<Run>,
    areas: Vec<Vec<Vec<Pt>>>,
    /// A point of each part that hangs together.
    parts: Vec<P>,
}

impl Body {
    fn line(&mut self, edges: &Edges, half: f64) {
        if let ([at], _) | ([at, ..], 0) = (edges.points.as_slice(), edges.len()) {
            self.dot(*at, half);
        }
        self.edges.extend((0..edges.len()).map(|i| Edge {
            ends: edges.edge(i),
            half,
            is_chord: edges.is_chord(i),
        }));
    }

    fn dot(&mut self, at: P, half: f64) {
        self.edges.push(Edge {
            ends: [at, at],
            half,
            is_chord: false,
        });
    }

    fn area(&mut self, rings: Vec<Vec<Pt>>) {
        let Some(first) = rings.first().and_then(|r| r.first()) else {
            return;
        };
        if rings.len() == 1
            && let Some((center, radius)) = round(&rings[0])
        {
            self.parts.push(center);
            self.dot(center, radius);
            return;
        }
        self.parts.push(wide(*first));
        for ring in &rings {
            self.line(&Edges::new(ring, true), 0.0);
        }
        self.areas.push(rings);
    }

    /// Adds a primitive. The board ends at the middle of its outline, whatever width that is drawn with.
    fn add(&mut self, prim: &Prim, is_outline: bool) {
        let half = |width: f32| {
            if is_outline {
                0.0
            } else {
                f64::from(width) / 2.0
            }
        };
        match prim {
            Prim::Fill { rings } => self.area(rings.clone()),
            Prim::Stroke {
                points,
                width,
                closed,
            } => {
                let edges = Edges::new(points, *closed);
                self.parts.extend(edges.points.first());
                self.line(&edges, half(*width));
            }
            Prim::Circle {
                center,
                radius,
                width,
            } if *width > 0.0 => {
                /// How far a chord may be from the circle, in millimetres: less than is written.
                const SAGITTA: f64 = 1e-4;
                let (center, radius) = (wide(*center), f64::from(*radius));
                let steps = std::f64::consts::PI / (2.0 * SAGITTA / radius).sqrt();
                let steps = (steps.ceil() as usize).clamp(24, 4096);
                let on = |i: usize| {
                    let turn = i as f64 / steps as f64 * std::f64::consts::TAU;
                    along(center, [turn.cos(), turn.sin()], radius)
                };
                self.parts.push(on(0));
                self.edges.extend((0..steps).map(|i| Edge {
                    ends: [on(i), on(i + 1)],
                    half: half(*width),
                    is_chord: false,
                }));
            }
            Prim::Circle { center, radius, .. } => {
                self.parts.push(wide(*center));
                self.dot(wide(*center), f64::from(*radius));
            }
            Prim::Text { .. } | Prim::Image { .. } => {}
        }
    }

    /// Ready to be compared. `None` for an object without edges.
    fn finish(mut self) -> Option<Self> {
        (self.edges)
            .retain(|e| e.half.is_finite() && e.ends.iter().flatten().all(|v| v.is_finite()));
        let runs = (0..self.edges.len()).step_by(RUN).map(|start| {
            let edges = start..(start + RUN).min(self.edges.len());
            let mut run = Run {
                edges: edges.clone(),
                low: [f64::INFINITY; 2],
                high: [f64::NEG_INFINITY; 2],
            };
            for edge in &self.edges[edges] {
                for k in 0..2 {
                    let [a, b] = edge.ends.map(|p| p[k]);
                    run.low[k] = run.low[k].min(a.min(b) - edge.half);
                    run.high[k] = run.high[k].max(a.max(b) + edge.half);
                }
            }
            run
        });
        self.runs = runs.collect();
        (!self.edges.is_empty()).then_some(self)
    }

    /// A part of `other` that begins inside an area of this one.
    fn holds(&self, other: &Self) -> Option<P> {
        let inside = |p: &P| {
            self.areas.iter().any(|rings| {
                rings.split_first().is_some_and(|(outline, holes)| {
                    winds(outline, narrow(*p)) && !holes.iter().any(|h| winds(h, narrow(*p)))
                })
            })
        };
        other.parts.iter().copied().find(inside)
    }

    fn gap(&self, other: &Self) -> Option<Gap> {
        if let Some(at) = self.holds(other).or_else(|| other.holds(self)) {
            return Some(Gap::touching(at));
        }
        let pairs = || {
            let of = |a| other.runs.iter().map(move |b| (apart(a, b), a, b));
            self.runs.iter().flat_map(of)
        };
        // The nearest boxes first, so that most others are farther away than what they hold.
        let first = pairs().min_by(|a, b| a.0.total_cmp(&b.0))?;
        let mut best: Option<Gap> = None;
        for (least, a, b) in std::iter::once(first).chain(pairs()) {
            if best.is_some_and(|best| least >= best.distance) {
                continue;
            }
            for a in &self.edges[a.edges.clone()] {
                for b in &other.edges[b.edges.clone()] {
                    let gap = between(a, b);
                    if best.is_none_or(|best| gap.distance < best.distance) {
                        best = Some(gap);
                    }
                }
            }
        }
        best
    }
}

/// How far two boxes are apart at least.
fn apart(a: &Run, b: &Run) -> f64 {
    let [x, y] = [0, 1].map(|k| (a.low[k] - b.high[k]).max(b.low[k] - a.high[k]).max(0.0));
    x.hypot(y)
}

fn between(a: &Edge, b: &Edge) -> Gap {
    let [from, to] = plane2d::between(a.ends, b.ends);
    let far = distance(from, to);
    let ink = a.half + b.half;
    if far <= ink {
        return Gap::touching(from);
    }
    let across = less(to, from);
    let chords = u8::from(a.is_chord) + u8::from(b.is_chord);
    Gap {
        from: narrow(along(from, across, a.half / far)),
        to: narrow(along(to, across, -b.half / far)),
        distance: far - ink,
        tolerance: f64::from(chords) * TOLERANCE / 1e6,
    }
}

impl Gap {
    fn touching(at: P) -> Self {
        Self {
            from: narrow(at),
            to: narrow(at),
            distance: 0.0,
            tolerance: 0.0,
        }
    }
}

impl Drawing {
    /// The place that is meant by `p`: a centre, an end, a corner or a middle within `reach` millimetres, or
    /// else the nearest line or edge, or else `p` itself. `bounds` are those of [`Drawing::item_bounds`].
    pub fn place_near(
        &self,
        bounds: &ItemBounds,
        p: Pt,
        reach: f32,
        visible: &dyn Fn(&DrawLayer) -> bool,
    ) -> Place {
        let search = Search {
            p: wide(p),
            reach,
            only: None,
            best: None,
        };
        self.search(search, bounds, visible)
            .unwrap_or(Place::free(p))
    }

    /// Whether the drawing has a place of the same kind as `place` within `within` millimetres of it, on any
    /// layer, whatever else lies there. A line and an edge are of one kind, and a place on nothing is always there.
    /// `bounds` are those of [`Drawing::item_bounds`].
    pub fn has_place(&self, bounds: &ItemBounds, place: &Place, within: f32) -> bool {
        let Some(snap) = place.snap else {
            return true;
        };
        let search = Search {
            p: wide(place.at),
            // Lines are taken from a shorter way.
            reach: within * 2.0,
            only: Some(snap),
            best: None,
        };
        self.search(search, bounds, &|_| true)
            .is_some_and(|now| distance(wide(now.at), wide(place.at)) <= f64::from(within))
    }

    fn search(
        &self,
        mut search: Search,
        bounds: &ItemBounds,
        visible: &dyn Fn(&DrawLayer) -> bool,
    ) -> Option<Place> {
        let (p, reach) = (narrow(search.p), search.reach);
        for (layer, boxes) in self.layers.iter().zip(&bounds.0) {
            if layer.kind == LayerKind::Ratsnest || !visible(layer) {
                continue;
            }
            let is_outline = layer.kind == LayerKind::Outline;
            for (item, around) in layer.items.iter().zip(boxes) {
                if is_solid(item) && around.expand(reach).contains(p) {
                    search.item(item, around, is_outline);
                }
            }
        }
        for ring in self.board_edge() {
            search.edges(&Edges::new(ring, true), Snap::Edge);
        }
        search.best.map(|(_, _, place)| place)
    }

    /// The object under `p`, within `tolerance` millimetres: of several one on the layer `prefer`, then a pad, a
    /// via or a hole, and its copper before its drill, then the smallest, then the one in front. A pad that is only on the side away from the viewer goes
    /// before the tracks of its own layer and no others. `bounds` are those of [`Drawing::item_bounds`].
    pub fn object_at(
        &self,
        bounds: &ItemBounds,
        p: Pt,
        tolerance: f32,
        prefer: Option<&str>,
        visible: &dyn Fn(&DrawLayer) -> bool,
    ) -> Option<Object> {
        let mut best: Option<((bool, bool, bool, f32), Object)> = None;
        let is_edge = (self.board_edge()).any(|ring| dist_to_polyline(ring, true, p) <= tolerance);
        for (layer, boxes) in self.layers.iter().zip(&bounds.0).rev() {
            // The lines that the edge was made from say no more than the edge as a whole.
            let is_known = is_edge && layer.kind == LayerKind::Outline;
            if is_known || layer.kind == LayerKind::Ratsnest || !visible(layer) {
                continue;
            }
            let is_elsewhere = prefer != Some(layer.key.as_str());
            // The best of this layer: whether it is something else than a land, its size and its number.
            let mut here: Option<((bool, f32), usize)> = None;
            for (index, (item, around)) in layer.items.iter().zip(boxes).enumerate().rev() {
                if !around.expand(tolerance).contains(p) {
                    continue;
                }
                if item.clear {
                    if item_hit(item, p, 0.0) {
                        break;
                    }
                    continue;
                }
                let key = (!is_land(layer, item), around.area());
                if is_solid(item)
                    && here.is_none_or(|(before, _)| key < before)
                    && item_hit(item, p, leeway(item, around, tolerance))
                {
                    here = Some((key, index));
                }
            }
            let Some(((is_other, area), index)) = here else {
                continue;
            };
            let item = &layer.items[index];
            let owner = item.owner;
            let is_behind = owner.is_some_and(|o| self.targets.opposite.contains(&o));
            let key = (
                is_elsewhere,
                is_other || is_behind,
                is_drill_of_land(layer, item),
                area,
            );
            if best.as_ref().is_none_or(|(before, _)| key < *before) {
                best = Some((key, layer.object(index, owner)));
            }
        }
        // What crosses the edge is drawn over it.
        best.map(|(_, object)| object).or_else(|| {
            is_edge.then(|| Object {
                layer: BOARD_EDGE.to_owned(),
                owner: None,
                item: 0,
            })
        })
    }

    /// The rings of the substrate: outlines, cut-outs and notches.
    fn board_edge(&self) -> impl Iterator<Item = &Vec<Pt>> {
        self.substrate.iter().flat_map(|(rings, _)| rings)
    }

    /// What an object is drawn with, before clear items take something away. None when the drawing does not have
    /// it. The edge of the board is lines without a width.
    pub fn object_prims(&self, object: &Object) -> impl Iterator<Item = Cow<'_, Prim>> {
        let rings = self.board_edge().filter(|_| object.layer == BOARD_EDGE);
        let edge = rings.map(|ring| {
            Cow::Owned(Prim::Stroke {
                points: ring.clone(),
                width: 0.0,
                closed: true,
            })
        });
        let layer = self.layer(&object.layer);
        let own = layer.into_iter().flat_map(|layer| {
            let own = layer.own(object);
            own.map(|i| Cow::Borrowed(&layer.items[i].prim))
        });
        edge.chain(own)
    }

    /// The box around an object. `None` when the drawing does not have it.
    pub fn object_bounds(&self, object: &Object) -> Option<Bounds> {
        let around = Bounds::around_all(self.object_prims(object).map(|prim| prim.bounds()));
        (!around.is_empty()).then_some(around)
    }

    /// The object that is in this drawing what `object` was in an earlier one, where `around` was the box around it:
    /// the one of the same number when that is there, or else one of the same kind on the same layer with that box. The
    /// sides of the boxes may differ by `within` millimetres. `bounds` are those of [`Drawing::item_bounds`].
    pub fn object_again(
        &self,
        bounds: &ItemBounds,
        object: &Object,
        around: &Bounds,
        within: f32,
    ) -> Option<Object> {
        let is_there = |now: &Bounds| {
            let near = |a: Pt, b: Pt| (a[0] - b[0]).hypot(a[1] - b[1]) <= within;
            near(now.min, around.min) && near(now.max, around.max)
        };
        if self.object_bounds(object).is_some_and(|now| is_there(&now)) {
            return Some(object.clone());
        }
        let at = self.layers.iter().position(|l| l.key == object.layer)?;
        let (layer, boxes) = (&self.layers[at], bounds.0.get(at)?);
        let kind = object.owner.map(Owner::kind);
        let own = |(_, (item, _)): &(usize, (&Item, &Bounds))| {
            !item.clear && is_solid(item) && item.owner.map(Owner::kind) == kind
        };
        let mut items = layer.items.iter().zip(boxes).enumerate().filter(own);
        if !object.owner.is_some_and(is_whole) {
            let (index, (item, _)) = items.find(|(_, (_, b))| is_there(b))?;
            return Some(layer.object(index, item.owner));
        }
        // In drawing order, so that of two in one place it is the same one every time.
        let mut whole: Vec<(usize, Bounds)> = Vec::new();
        let mut known: HashMap<Owner, usize> = HashMap::new();
        for (index, (item, b)) in items {
            let place = *known.entry(item.owner?).or_insert_with(|| {
                whole.push((index, Bounds::EMPTY));
                whole.len() - 1
            });
            whole[place].1.union(b);
        }
        let (index, _) = whole.into_iter().find(|(_, b)| is_there(b))?;
        Some(layer.object(index, layer.items[index].owner))
    }

    /// The least distance between two objects, seen from above: how far they are apart in height does not
    /// count. An object that is on the layer of the other one too, such as the pad of a hole, is measured there.
    /// `None` when the drawing does not have one of them, or when they are the same.
    ///
    /// A line of the board's outline counts without its width. What clear items take away is no part of an object.
    pub fn gap(&self, bounds: &ItemBounds, a: &Object, b: &Object) -> Option<Gap> {
        let elsewhere = |object: &Object, key: &str| {
            let owner = object.owner.filter(|o| is_whole(*o))?;
            let layer = self.layer(key)?;
            let is_own = |i: &Item| i.owner == Some(owner) && !i.clear && is_solid(i);
            let index = layer.items.iter().position(is_own)?;
            // A hole is not the copper around it.
            let is_drill = |key: &str| self.layer(key).is_some_and(|l| l.kind == LayerKind::Drill);
            let is_same_kind = is_drill(&object.layer) == is_drill(key);
            is_same_kind.then(|| layer.object(index, Some(owner)))
        };
        let (mut first, mut second) = (a.clone(), b.clone());
        if a.layer != b.layer {
            if let Some(there) = elsewhere(a, &b.layer) {
                first = there;
            } else if let Some(there) = elsewhere(b, &a.layer) {
                second = there;
            }
        }
        if first == second {
            return None;
        }
        let gap = (self.body(bounds, &first)?).gap(&self.body(bounds, &second)?)?;
        gap.distance.is_finite().then_some(gap)
    }

    fn body(&self, bounds: &ItemBounds, object: &Object) -> Option<Body> {
        if object.layer == BOARD_EDGE {
            let mut body = Body::default();
            for prim in self.object_prims(object) {
                body.add(&prim, true);
            }
            return body.finish();
        }
        let at = self.layers.iter().position(|l| l.key == object.layer)?;
        let (layer, boxes) = (&self.layers[at], bounds.0.get(at)?);
        let is_outline = layer.kind == LayerKind::Outline;
        let clear: Vec<usize> = (0..layer.items.len())
            .filter(|i| layer.items[*i].clear)
            .collect();
        let mut body = Body::default();
        for i in layer.own(object) {
            let (item, around) = (&layer.items[i], boxes.get(i)?);
            if !is_solid(item) {
                continue;
            }
            // Only what comes later takes something away.
            let later = &clear[clear.partition_point(|c| *c < i)..];
            let cuts: Vec<Prim> = (later.iter())
                .filter(|c| boxes[**c].intersects(around))
                .map(|c| layer.items[*c].prim.clone())
                .collect();
            if cuts.is_empty() {
                body.add(&item.prim, is_outline);
                continue;
            }
            let rings = |prims: &[Prim]| -> Vec<Vec<P>> {
                let rings = tess::area_outline(prims).into_iter();
                let wide = |ring: Vec<Pt>| ring.into_iter().map(|p| p.map(f64::from)).collect();
                rings.map(wide).collect()
            };
            let left = rings(std::slice::from_ref(&item.prim)).overlay(
                &rings(&cuts),
                OverlayRule::Difference,
                FillRule::NonZero,
            );
            for shape in left {
                body.area(tess::narrow(shape));
            }
        }
        body.finish()
    }
}

impl DrawLayer {
    fn object(&self, index: usize, owner: Option<Owner>) -> Object {
        let mut object = Object {
            layer: self.key.clone(),
            owner,
            item: index,
        };
        let first = self.own(&object).next();
        object.item = first.unwrap_or(index);
        object
    }

    /// The numbers of the items that belong to an object of this layer.
    fn own(&self, object: &Object) -> impl Iterator<Item = usize> {
        let whole = object.owner.filter(|o| is_whole(*o));
        let owner = object.owner;
        let single = object.item;
        let is_own = move |(i, item): (usize, &Item)| {
            let is_own = match whole {
                Some(_) => item.owner == whole,
                None => i == single && item.owner == owner,
            };
            (is_own && !item.clear && is_solid(item)).then_some(i)
        };
        self.items.iter().enumerate().filter_map(is_own)
    }
}
