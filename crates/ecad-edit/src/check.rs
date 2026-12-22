//! Whether new and moved copper keeps away from the rest.

use ecad_model::board::{Board, Drill, NetId, Pad};
use ecad_model::geometry::{Coord, Point, Shape, flatten_arc_into};
use ecad_model::layer::Layer;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::Snapshot;
use crate::change::Made;

/// How far straight pieces may be off a curve, in nanometres.
const TOLERANCE: f64 = 500.0;
/// Rounding in a file, such as Altium's steps of 2.54 nm, breaks no rule.
const SLACK: f64 = 10.0;

/// How two things are in each other's way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ViolationKind {
    /// Copper of two nets touches.
    Short,
    /// Copper of two nets is too close.
    Clearance,
    /// Copper is in an area that keeps it out.
    KeepOut,
    /// Copper is too close to the board edge, or over it.
    Edge,
    /// Two holes are too close, or a hole goes through copper of another net.
    Hole,
}

/// A place where a change breaks a rule.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Violation {
    /// What is wrong.
    pub kind: ViolationKind,
    /// The change, by its place in the list.
    pub change: usize,
    /// What is in the way, such as `pad U1.3` or `track`.
    pub other: String,
    /// Its net.
    pub net: Option<String>,
    /// About where.
    pub at: Point,
    /// The distance, in nanometres.
    pub gap: Coord,
    /// The distance that the rules ask for.
    pub needed: Coord,
}

type P = [f64; 2];

fn p(point: Point) -> P {
    [point.x as f64, point.y as f64]
}

/// A line of some width with round ends, or a filled area.
enum Form {
    Line(Vec<P>, f64),
    Area(Vec<P>),
}

struct Bounds([f64; 4]);

impl Bounds {
    fn of(points: &[P], radius: f64) -> Self {
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for [x, y] in points {
            b = [
                b[0].min(x - radius),
                b[1].min(y - radius),
                b[2].max(x + radius),
                b[3].max(y + radius),
            ];
        }
        Self(b)
    }

    fn near(&self, other: &Self, by: f64) -> bool {
        let (a, b) = (self.0, other.0);
        a[0] - by <= b[2] && b[0] - by <= a[2] && a[1] - by <= b[3] && b[1] - by <= a[3]
    }
}

fn point_to_segment(q: P, a: P, b: P) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (q[0] - a[0] - t * dx).hypot(q[1] - a[1] - t * dy)
}

fn segments_cross(a: P, b: P, c: P, d: P) -> bool {
    let side = |o: P, p: P, q: P| (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0]);
    let (s1, s2) = (side(a, b, c), side(a, b, d));
    let (s3, s4) = (side(c, d, a), side(c, d, b));
    s1 * s2 < 0.0 && s3 * s4 < 0.0
}

fn segment_distance(a: P, b: P, c: P, d: P) -> f64 {
    if segments_cross(a, b, c, d) {
        return 0.0;
    }
    point_to_segment(a, c, d)
        .min(point_to_segment(b, c, d))
        .min(point_to_segment(c, a, b))
        .min(point_to_segment(d, a, b))
}

fn inside(q: P, area: &[P]) -> bool {
    let mut odd = false;
    for (i, a) in area.iter().enumerate() {
        let b = area[(i + 1) % area.len()];
        if (a[1] > q[1]) != (b[1] > q[1])
            && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            odd = !odd;
        }
    }
    odd
}

impl Form {
    fn circle(center: Point, diameter: Coord) -> Self {
        Self::Line(vec![p(center)], diameter as f64 / 2.0)
    }

    fn contour(contour: &ecad_model::geometry::Contour) -> Self {
        Self::Area(contour.flatten(TOLERANCE).into_iter().map(p).collect())
    }

    /// A line or arc; `None` for any other shape.
    fn path(shape: &Shape, width: Coord) -> Option<Self> {
        let points = match shape {
            Shape::Line { start, end } => vec![*start, *end],
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                let (sin, cos) = start_angle.to_radians().sin_cos();
                let r = *radius as f64;
                let from = *center + Point::from_f64(r * cos, r * sin);
                let mut out = vec![from];
                flatten_arc_into(&mut out, *center, from, *sweep, TOLERANCE);
                out
            }
            Shape::Polyline { points } => points.clone(),
            _ => return None,
        };
        let points = points.into_iter().map(p).collect();
        Some(Self::Line(points, width as f64 / 2.0))
    }

    fn points(&self) -> (&[P], f64) {
        match self {
            Self::Line(points, radius) => (points, *radius),
            Self::Area(points) => (points, 0.0),
        }
    }

    fn bounds(&self) -> Bounds {
        let (points, radius) = self.points();
        Bounds::of(points, radius)
    }

    fn edges(&self) -> Vec<(P, P)> {
        let (points, _) = self.points();
        let mut out: Vec<_> = points.windows(2).map(|w| (w[0], w[1])).collect();
        match self {
            Self::Area(_) if points.len() > 2 => out.push((points[points.len() - 1], points[0])),
            _ if points.len() == 1 => out.push((points[0], points[0])),
            _ => {}
        }
        out
    }

    /// The distance between two forms. 0 when they touch.
    fn distance(&self, other: &Self) -> f64 {
        let ((a, ra), (b, rb)) = (self.points(), other.points());
        let (Some(a), Some(b)) = (a.first(), b.first()) else {
            return f64::MAX;
        };
        let within = |form: &Self, q: P| matches!(form, Self::Area(area) if inside(q, area));
        if within(other, *a) || within(self, *b) {
            return 0.0;
        }
        let others = other.edges();
        let mut least = f64::MAX;
        for (a, b) in self.edges() {
            for (c, d) in &others {
                least = least.min(segment_distance(a, b, *c, *d));
            }
        }
        (least - ra - rb).max(0.0)
    }
}

/// Copper on some layers.
struct Piece {
    layer: Layer,
    form: Form,
}

/// A thing on the board, as far as it can be in the way.
struct Item {
    name: String,
    net: Option<NetId>,
    copper: Vec<Piece>,
    hole: Option<Form>,
    /// Whether it is a via or a track, for keep-outs.
    via: bool,
    track: bool,
}

fn hole(drill: &Drill, position: Point, rotation: f64) -> Option<Form> {
    (drill.diameter > 0).then(|| {
        if drill.slot_length.is_none() {
            Form::circle(drill.center(position, rotation), drill.diameter)
        } else {
            Form::contour(&drill.contour(position, rotation))
        }
    })
}

fn track(board: &Board, index: usize) -> Item {
    let t = &board.tracks[index];
    let form = Form::path(&t.shape, t.width);
    Item {
        name: "track".into(),
        net: t.net,
        copper: form
            .map(|form| Piece {
                layer: t.layer,
                form,
            })
            .into_iter()
            .collect(),
        hole: None,
        via: false,
        track: true,
    }
}

fn via(board: &Board, index: usize, layers: &[Layer]) -> Item {
    let v = &board.vias[index];
    let lands = layers
        .iter()
        .filter_map(|&layer| {
            Some(Piece {
                layer,
                form: Form::circle(v.position, v.land_on(layer)?),
            })
        })
        .collect();
    Item {
        name: "via".into(),
        net: v.net,
        copper: lands,
        hole: Some(Form::circle(v.position, v.drill)),
        via: true,
        track: false,
    }
}

fn pad(board: &Board, pad: &Pad, layers: &[Layer]) -> Item {
    let mut copper = Vec::new();
    for &layer in layers {
        let Some(land) = pad.copper_on(layer) else {
            continue;
        };
        for polygon in pad.placed_polygons(&land, 0) {
            copper.push(Piece {
                layer,
                form: Form::contour(&polygon.outline),
            });
        }
    }
    let owner = pad.component.and_then(|c| board.components.get(c));
    let owner = owner.map_or("", |c| c.designator.as_str());
    Item {
        name: format!("pad {owner}.{}", pad.number),
        net: pad.net,
        copper,
        hole: pad
            .drill
            .as_ref()
            .and_then(|d| hole(d, pad.position, pad.rotation)),
        via: false,
        track: false,
    }
}

/// A box that has all copper and the hole of a pad.
fn pad_bounds(pad: &Pad) -> Bounds {
    let sizes = pad.layer_overrides.iter().map(|(_, c)| (c.size, c.offset));
    let mut reach = pad.size.width.hypot_with(pad.size.height) / 2.0;
    for (size, offset) in sizes {
        reach = reach.max(size.width.hypot_with(size.height) / 2.0 + offset.x.hypot_with(offset.y));
    }
    if let Some(drill) = &pad.drill {
        let long = drill.slot_length.unwrap_or(0).max(drill.diameter) as f64;
        reach = reach.max(long / 2.0 + drill.offset.x.hypot_with(drill.offset.y));
    }
    if matches!(pad.shape, ecad_model::board::PadShape::Custom { .. }) {
        let all: Vec<P> = pad
            .copper
            .and_then(|s| pad.copper_on(s.from))
            .map(|land| pad.placed_polygons(&land, 0))
            .unwrap_or_default()
            .iter()
            .flat_map(|poly| poly.outline.flatten(TOLERANCE))
            .map(p)
            .collect();
        let far = all
            .iter()
            .map(|q| (q[0] - pad.position.x as f64).hypot(q[1] - pad.position.y as f64));
        reach = far.fold(reach, f64::max);
    }
    Bounds::of(&[p(pad.position)], reach)
}

trait Hypot {
    fn hypot_with(self, other: Self) -> f64;
}

impl Hypot for Coord {
    fn hypot_with(self, other: Self) -> f64 {
        (self as f64).hypot(other as f64)
    }
}

/// The new or moved item under test, with a box around it.
struct Subject {
    item: Item,
    bounds: Bounds,
    /// The tracks, vias, pads that are this item itself, or go with it.
    component: Option<usize>,
    made: Made,
}

struct Checker<'a> {
    now: &'a Snapshot,
    layers: Vec<Layer>,
    reach: f64,
    out: Vec<Violation>,
}

/// Every place where what the changes made breaks a rule. `made` belongs to `now`.
pub(crate) fn violations(now: &Snapshot, made: &[Made]) -> Vec<Violation> {
    let rules = &now.rules;
    let widest = rules.classes.values().map(|r| r.clearance);
    let widest = widest.fold(rules.default.clearance, Coord::max);
    let mut copper = now.board.copper_layers();
    copper.retain(|layer| !now.board.negative_planes.contains(layer));
    let mut checker = Checker {
        now,
        // What is drawn on a plane layer takes copper away, and pads of other nets are cleared there.
        layers: copper,
        reach: widest.max(rules.edge_clearance).max(rules.hole_to_hole) as f64,
        out: Vec::new(),
    };
    for (change, made) in made.iter().enumerate() {
        checker.check(change, *made);
    }
    checker.out
}

impl Checker<'_> {
    fn check(&mut self, change: usize, made: Made) {
        let board = &self.now.board;
        let items = match made {
            Made::Nothing => return,
            Made::Track(i) => vec![(track(board, i), None)],
            Made::Via(i) => vec![(via(board, i, &self.layers), None)],
            Made::Component(c) => {
                let pads = board.pads.iter().filter(|p| p.component == Some(c));
                let pads = pads.map(|p| pad(board, p, &self.layers));
                let vias = (0..board.vias.len()).filter(|v| self.now.via_part(*v) == Some(c));
                let vias = vias.map(|v| via(board, v, &self.layers));
                pads.chain(vias).map(|item| (item, Some(c))).collect()
            }
        };
        for (item, component) in items {
            let forms = item.copper.iter().map(|c| &c.form).chain(&item.hole);
            let mut points = Vec::new();
            let mut radius = 0.0_f64;
            for form in forms {
                let (p, r) = form.points();
                points.extend_from_slice(p);
                radius = radius.max(r);
            }
            if points.is_empty() {
                continue;
            }
            let bounds = Bounds::of(&points, radius);
            let subject = Subject {
                item,
                bounds,
                component,
                made,
            };
            self.against_items(change, &subject);
            self.against_areas(change, &subject);
        }
    }

    fn against_items(&mut self, change: usize, s: &Subject) {
        let board = &self.now.board;
        for (i, t) in board.tracks.iter().enumerate() {
            if s.made == Made::Track(i) || (t.component.is_some() && t.component == s.component) {
                continue;
            }
            let harmless = t.net.is_some() && t.net == s.item.net && s.item.hole.is_none();
            if harmless || !self.layers.contains(&t.layer) {
                continue;
            }
            // The ends and the middle of an arc do not bound it: its whole circle does.
            let near = match &t.shape {
                Shape::Line { start, end } => {
                    Bounds::of(&[p(*start), p(*end)], t.width as f64 / 2.0)
                }
                Shape::Arc { center, radius, .. } => {
                    Bounds::of(&[p(*center)], (*radius + t.width) as f64)
                }
                _ => continue,
            };
            if near.near(&s.bounds, self.reach) {
                self.pair(change, s, &track(board, i));
            }
        }
        for (i, v) in board.vias.iter().enumerate() {
            let part = self.now.via_part(i);
            if part.is_some() && part == s.component {
                continue;
            }
            let wide = v.layer_diameters.iter().map(|(_, d)| *d);
            let wide = wide.fold(v.diameter.max(v.drill), Coord::max);
            if s.made != Made::Via(i)
                && Bounds::of(&[p(v.position)], wide as f64 / 2.0).near(&s.bounds, self.reach)
            {
                self.pair(change, s, &via(board, i, &self.layers));
            }
        }
        for other in &board.pads {
            if other.component.is_some() && other.component == s.component {
                continue;
            }
            if pad_bounds(other).near(&s.bounds, self.reach) {
                self.pair(change, s, &pad(board, other, &self.layers));
            }
        }
        for h in &board.holes {
            let Some(form) = hole(&h.drill, h.position, 0.0) else {
                continue;
            };
            if form.bounds().near(&s.bounds, self.reach) {
                let item = Item {
                    name: "hole".into(),
                    net: None,
                    copper: Vec::new(),
                    hole: Some(form),
                    via: false,
                    track: false,
                };
                self.pair(change, s, &item);
            }
        }
        for g in &board.graphics {
            if !self.layers.contains(&g.layer)
                || g.clear
                || g.keepout.is_some()
                || (g.component.is_some() && g.component == s.component)
                || (g.net.is_some() && g.net == s.item.net)
            {
                continue;
            }
            let form = match &g.shape {
                Shape::Polygon(polygon) => Some(Form::contour(&polygon.outline)),
                shape => Form::path(shape, g.stroke.width.max(0)),
            };
            if let Some(form) = form.filter(|f| f.bounds().near(&s.bounds, self.reach)) {
                let item = Item {
                    name: "copper drawing".into(),
                    net: g.net,
                    copper: vec![Piece {
                        layer: g.layer,
                        form,
                    }],
                    hole: None,
                    via: false,
                    track: false,
                };
                self.pair(change, s, &item);
            }
        }
    }

    fn pair(&mut self, change: usize, s: &Subject, other: &Item) {
        let (now, item) = (self.now, &s.item);
        let same = item.net.is_some() && item.net == other.net;
        let rule = |net| now.rules.of(&now.board, net).clearance;
        let clearance = rule(item.net).max(rule(other.net));
        let mut note = |kind, gap: f64, needed: Coord, form: &Form| {
            let [x, y] = form.points().0[0];
            self.out.push(Violation {
                kind,
                change,
                other: other.name.clone(),
                net: now.net(other.net).map(str::to_owned),
                at: Point::from_f64(x, y),
                gap: gap.round() as Coord,
                needed,
            });
        };
        if !same {
            let mut closest: Option<(f64, &Form)> = None;
            for a in &item.copper {
                for b in other.copper.iter().filter(|b| b.layer == a.layer) {
                    let gap = a.form.distance(&b.form);
                    if closest.is_none_or(|(least, _)| gap < least) {
                        closest = Some((gap, &b.form));
                    }
                }
            }
            if let Some((gap, form)) = closest.filter(|(gap, _)| *gap + SLACK < clearance as f64) {
                let kind = if gap <= 0.0 {
                    ViolationKind::Short
                } else {
                    ViolationKind::Clearance
                };
                note(kind, gap, clearance, form);
                return;
            }
            // A hole without a land on the layer still cuts what is there.
            let holes = [(&item.hole, &other.copper), (&other.hole, &item.copper)];
            for (hole, copper) in holes {
                let Some(hole) = hole else { continue };
                let gap = copper.iter().map(|c| c.form.distance(hole));
                let gap = gap.fold(f64::MAX, f64::min);
                if gap + SLACK < clearance as f64 {
                    note(ViolationKind::Hole, gap, clearance, hole);
                    return;
                }
            }
        }
        if let (Some(a), Some(b)) = (&item.hole, &other.hole) {
            let (gap, needed) = (a.distance(b), now.rules.hole_to_hole);
            if gap + SLACK < needed as f64 {
                note(ViolationKind::Hole, gap, needed, b);
            }
        }
    }

    fn against_areas(&mut self, change: usize, s: &Subject) {
        let now = self.now;
        let board = &now.board;
        let mut note = |kind, other: &str, form: &Form, gap: f64, needed| {
            let [x, y] = form.points().0[0];
            self.out.push(Violation {
                kind,
                change,
                other: other.to_owned(),
                net: None,
                at: Point::from_f64(x, y),
                gap: gap.round() as Coord,
                needed,
            });
        };
        let edge = now.rules.edge_clearance;
        for contour in board.outlines.iter().chain(&board.cutouts) {
            // The edge is a line: an area would have everything on the board inside it.
            let mut points: Vec<P> = contour.flatten(TOLERANCE).into_iter().map(p).collect();
            points.extend(points.first().copied());
            let line = Form::Line(points, 0.0);
            let gap = s.item.copper.iter().map(|c| c.form.distance(&line));
            let gap = gap.fold(f64::MAX, f64::min);
            // Pads of an edge connector are over the edge on purpose.
            if s.component.is_none() && gap + SLACK < edge as f64 {
                note(
                    ViolationKind::Edge,
                    "board edge",
                    &s.item.copper[0].form,
                    gap,
                    edge,
                );
            }
        }
        if s.component.is_none() && !board.outlines.is_empty() {
            let at = s.item.copper.first().map(|c| c.form.points().0[0]);
            let areas = |list: &[ecad_model::geometry::Contour], q: P| {
                let around = |c: &&ecad_model::geometry::Contour| {
                    let points: Vec<P> = c.flatten(TOLERANCE).into_iter().map(p).collect();
                    inside(q, &points)
                };
                list.iter().filter(around).count()
            };
            if let Some(at) = at
                && areas(&board.outlines, at) <= areas(&board.cutouts, at)
            {
                let form = &s.item.copper[0].form;
                note(ViolationKind::Edge, "outside of the board", form, 0.0, edge);
            }
        }
        for zone in &board.zones {
            let hits = |form: &Form, layer: Layer| {
                let on = |c: &&Piece| c.layer == layer || layer == Layer::KeepOut;
                let copper = s.item.copper.iter().filter(on);
                let gaps = copper.map(|c| c.form.distance(form));
                gaps.fold(f64::MAX, f64::min)
            };
            if let Some(keepout) = zone.keepout {
                let kept_out = if s.item.track {
                    keepout.tracks
                } else if s.item.via {
                    keepout.vias
                } else {
                    keepout.pads
                };
                if kept_out && (zone.component.is_none() || zone.component != s.component) {
                    let area = Form::contour(&zone.outline);
                    if area.bounds().near(&s.bounds, 0.0) && hits(&area, zone.layer) <= 0.0 {
                        note(ViolationKind::KeepOut, "keep-out area", &area, 0.0, 0);
                    }
                }
                continue;
            }
            // A pour makes room when it is filled again. A fixed area does not.
            let fixed = zone.component.is_some()
                || matches!(&zone.fill[..], [only] if only.outline == zone.outline);
            if !fixed
                || (zone.net.is_some() && zone.net == s.item.net)
                || (zone.component.is_some() && zone.component == s.component)
            {
                continue;
            }
            let area = Form::contour(&zone.outline);
            if !area.bounds().near(&s.bounds, self.reach) {
                continue;
            }
            let rule = |net| now.rules.of(board, net).clearance;
            let needed = rule(zone.net).max(rule(s.item.net));
            let gap = hits(&area, zone.layer);
            if gap + SLACK < needed as f64 {
                let kind = if gap <= 0.0 {
                    ViolationKind::Short
                } else {
                    ViolationKind::Clearance
                };
                note(kind, "filled area", &area, gap, needed);
            }
        }
    }
}
