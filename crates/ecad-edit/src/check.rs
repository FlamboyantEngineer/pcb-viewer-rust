//! Whether new and moved copper keeps away from the rest.

use std::collections::{HashMap, HashSet};

use ecad_model::Owner;
use ecad_model::board::{Board, BoardText, Drill, EdgeContour, Graphic, NetId, Pad, Zone};
use ecad_model::geometry::{Contour, Coord, Point, Polygon, Shape, arc_steps, flatten_arc_into};
use ecad_model::layer::Layer;
#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::change::{After, Made};
use crate::snapshot::hashed;
use crate::{Change, ChangeError, ItemId, Snapshot};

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
    /// Two holes are too close: [`Rules::hole_to_hole`](crate::Rules::hole_to_hole).
    HoleToHole,
    /// A hole is too close to copper of another net, or goes through it: the clearance of the two nets.
    HoleToCopper,
}

impl std::fmt::Display for ViolationKind {
    /// What is wrong with the new copper, such as `too close to another net`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Short => "touches another net",
            Self::Clearance => "too close to another net",
            Self::KeepOut => "in a keep-out",
            Self::Edge => "too close to the board edge",
            Self::HoleToHole | Self::HoleToCopper => "too close to a hole",
        })
    }
}

/// What a change is in the way of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Obstacle {
    /// A track, via, pad, hole, drawing, text or fixed area of the board.
    Item {
        /// Which one, by its place in the board without the changes.
        owner: Owner,
        /// Its id, for a track or via that has one.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "Option::is_none")
        )]
        id: Option<ItemId>,
    },
    /// A track that the changes add as well.
    NewTrack,
    /// A via that the changes add as well.
    NewVia,
    /// The board edge.
    Edge {
        /// The outline or cutout.
        contour: EdgeContour,
    },
    /// Nothing: the copper is outside of the board.
    Outside,
    /// An area that keeps copper out.
    KeepOut {
        /// Index into [`Board::zones`].
        zone: usize,
    },
}

impl Obstacle {
    /// Words for people, such as `pad U1.3`, `track` or `board edge`. `board` is the one that the changes are for.
    pub fn describe(&self, board: &Board) -> String {
        let name = match self {
            Self::Item { owner, .. } => match owner {
                Owner::Pad(i) => {
                    let pad = board.pads.get(*i);
                    let part = pad.and_then(|p| board.components.get(p.component?));
                    let part = part.map_or("", |c| c.designator.as_str());
                    return format!("pad {part}.{}", pad.map_or("", |p| p.number.as_str()));
                }
                Owner::Track(_) => "track",
                Owner::Via(_) => "via",
                Owner::Hole(_) => "hole",
                Owner::Graphic(_) => "copper drawing",
                Owner::Text(_) => "copper text",
                _ => "filled area",
            },
            Self::NewTrack => "track",
            Self::NewVia => "via",
            Self::Edge { .. } => "board edge",
            Self::Outside => "outside of the board",
            Self::KeepOut { .. } => "keep-out area",
        };
        name.to_owned()
    }
}

/// A place where a change breaks a rule.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Violation {
    /// What is wrong.
    pub kind: ViolationKind,
    /// The change, by its place in the list.
    pub change: usize,
    /// What is in the way. [`Obstacle::describe`] has the words for it.
    pub other: Obstacle,
    /// Its net.
    pub net: Option<String>,
    /// Where: the point of the new or moved copper, or of the middle of its line, that is nearest to what is in the way.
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

/// A box around something.
#[derive(Clone, Copy)]
struct Bounds([f64; 4]);

impl Bounds {
    const NOTHING: Self = Self([f64::MAX, f64::MAX, f64::MIN, f64::MIN]);

    fn of<'a>(points: impl IntoIterator<Item = &'a P>, radius: f64) -> Self {
        let around = |[x, y]: &P| Self([x - radius, y - radius, x + radius, y + radius]);
        let boxes = points.into_iter().map(around);
        boxes.fold(Self::NOTHING, Self::and)
    }

    fn and(self, other: Self) -> Self {
        let (a, b) = (self.0, other.0);
        Self([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ])
    }

    fn near(&self, other: &Self, by: f64) -> bool {
        let (a, b) = (self.0, other.0);
        a[0] - by <= b[2] && b[0] - by <= a[2] && a[1] - by <= b[3] && b[1] - by <= a[3]
    }
}

/// The point of a line that is nearest to `q`.
fn on_segment(q: P, a: P, b: P) -> P {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    [a[0] + t * dx, a[1] + t * dy]
}

/// Where the first line crosses the second.
fn crossing(a: P, b: P, c: P, d: P) -> Option<P> {
    let side = |o: P, p: P, q: P| (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0]);
    let (s1, s2) = (side(a, b, c), side(a, b, d));
    let (s3, s4) = (side(c, d, a), side(c, d, b));
    let t = s3 / (s3 - s4);
    let at = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
    (s1 * s2 < 0.0 && s3 * s4 < 0.0).then_some(at)
}

fn apart(a: P, b: P) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The distance between two lines, and the point of the first one that is nearest to the second.
fn segment_distance(a: P, b: P, c: P, d: P) -> (f64, P) {
    if let Some(at) = crossing(a, b, c, d) {
        return (0.0, at);
    }
    let ends = [a, b].map(|q| (apart(q, on_segment(q, c, d)), q));
    let sides = [c, d].map(|q| on_segment(q, a, b));
    let sides = sides
        .into_iter()
        .zip([c, d])
        .map(|(at, q)| (apart(at, q), at));
    let mut nearest = ends[0];
    for other in std::iter::once(ends[1]).chain(sides) {
        if other.0 < nearest.0 {
            nearest = other;
        }
    }
    nearest
}

/// Lines, or an area, drawn with a round pen.
struct Form {
    /// One line; or the outline of an area and its holes, each without its first point again at the end.
    rings: Vec<Vec<P>>,
    area: bool,
    /// Half the width of the pen.
    radius: f64,
    bounds: Bounds,
}

impl Form {
    fn new(rings: Vec<Vec<P>>, area: bool, radius: f64) -> Self {
        Self {
            bounds: Bounds::of(rings.iter().flatten(), radius),
            rings,
            area,
            radius,
        }
    }

    fn line(points: Vec<P>, width: Coord) -> Self {
        Self::new(vec![points], false, width.max(0) as f64 / 2.0)
    }

    fn circle(center: Point, diameter: Coord) -> Self {
        Self::line(vec![p(center)], diameter)
    }

    fn area<'a>(
        outline: &'a Contour,
        holes: impl IntoIterator<Item = &'a Contour>,
        pen: Coord,
    ) -> Self {
        let rings = std::iter::once(outline).chain(holes).map(ring);
        Self::new(rings.collect(), true, pen.max(0) as f64 / 2.0)
    }

    fn polygon(polygon: &Polygon, pen: Coord) -> Self {
        Self::area(&polygon.outline, &polygon.holes, pen)
    }

    /// Closed lines along the edges of an area.
    fn edges_of(mut self) -> Self {
        self.area = false;
        for ring in &mut self.rings {
            ring.extend(ring.first().copied());
        }
        self
    }

    /// A shape drawn with a pen. Open lines are only filled when `filled` says so.
    fn drawn(shape: &Shape, pen: Coord, filled: bool) -> Self {
        let closed = |ring: Vec<P>| {
            let area = Self::new(vec![ring], true, pen.max(0) as f64 / 2.0);
            if filled { area } else { area.edges_of() }
        };
        match shape {
            Shape::Line { start, end } => Self::line(vec![p(*start), p(*end)], pen),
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
                Self::line(out.into_iter().map(p).collect(), pen)
            }
            Shape::Circle { center, radius } if filled => {
                Self::circle(*center, 2 * radius + pen.max(0))
            }
            Shape::Circle { center, radius } => closed(ring(&Contour::circle(*center, *radius))),
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation,
            } => {
                let (rx, ry) = (*radius_x as f64, *radius_y as f64);
                let (sin, cos) = rotation.to_radians().sin_cos();
                let steps = arc_steps(rx.max(ry), 360.0, TOLERANCE).max(8);
                let points = (0..steps).map(|i| {
                    let (s, c) = (i as f64 / steps as f64 * std::f64::consts::TAU).sin_cos();
                    let (x, y) = (rx * c, ry * s);
                    [
                        center.x as f64 + x * cos - y * sin,
                        center.y as f64 + x * sin + y * cos,
                    ]
                });
                closed(points.collect())
            }
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => {
                let low = Point::new(min.x.min(max.x), min.y.min(max.y));
                let high = Point::new(min.x.max(max.x), min.y.max(max.y));
                closed(ring(&if *corner_radius > 0 {
                    Contour::rounded_rect(low, high, *corner_radius)
                } else {
                    Contour::rect(low, high)
                }))
            }
            Shape::Polyline { points } => {
                let points = points.iter().copied().map(p).collect();
                if filled {
                    closed(points)
                } else {
                    Self::line(points, pen)
                }
            }
            Shape::Polygon(polygon) => {
                let area = Self::polygon(polygon, pen);
                if filled { area } else { area.edges_of() }
            }
            Shape::Bezier { points } => {
                let [a, b, c, d] = points.map(p);
                let long = [(a, b), (b, c), (c, d)].map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1]));
                // A chord strays an eighth of the second derivative over the steps squared, and that is at most
                // twelve times the length of the control lines.
                let steps = (long.iter().sum::<f64>() * 1.5 / TOLERANCE).sqrt().ceil();
                let steps = steps.clamp(8.0, 1000.0);
                let at = |i: i32| {
                    let t = f64::from(i) / steps;
                    let u = 1.0 - t;
                    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    [0, 1].map(|k| w[0] * a[k] + w[1] * b[k] + w[2] * c[k] + w[3] * d[k])
                };
                Self::line((0..=steps as i32).map(at).collect(), pen)
            }
        }
    }

    fn first(&self) -> Option<P> {
        self.rings.first()?.first().copied()
    }

    fn edges(&self) -> impl Iterator<Item = (P, P)> {
        self.rings.iter().flat_map(|ring| {
            let ends = ring.last().copied().zip(ring.first().copied());
            let ends = ends.filter(|_| self.area || ring.len() == 1);
            ring.windows(2).map(|w| (w[0], w[1])).chain(ends)
        })
    }

    /// Whether a point is in the area and in none of its holes.
    fn holds(&self, q: P) -> bool {
        let mut odd = false;
        for (a, b) in self.edges().filter(|_| self.area) {
            if (a[1] > q[1]) != (b[1] > q[1])
                && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                odd = !odd;
            }
        }
        odd
    }

    /// The distance between two forms: 0 when they touch, and anything above `limit` when they are farther apart
    /// than that. With it comes the point of this form, without its pen, that is nearest to the other.
    fn distance(&self, other: &Self, limit: f64) -> (f64, P) {
        let (Some(a), Some(b)) = (self.first(), other.first()) else {
            return (f64::MAX, P::default());
        };
        if !self.bounds.near(&other.bounds, limit) {
            return (f64::MAX, a);
        }
        if other.holds(a) {
            return (0.0, a);
        }
        if self.holds(b) {
            return (0.0, b);
        }
        let radii = self.radius + other.radius;
        let reach = limit + radii;
        let near = |form: &Self, to: &Bounds| {
            let to = *to;
            let edges = form.edges();
            let edges = edges.filter(move |(a, b)| Bounds::of([a, b], 0.0).near(&to, reach));
            edges.collect::<Vec<_>>()
        };
        let others = near(other, &self.bounds);
        let mut nearest = (f64::MAX, a);
        for (a, b) in near(self, &other.bounds) {
            for (c, d) in &others {
                let here = segment_distance(a, b, *c, *d);
                if here.0 < nearest.0 {
                    nearest = here;
                }
            }
        }
        ((nearest.0 - radii).max(0.0), nearest.1)
    }
}

fn ring(contour: &Contour) -> Vec<P> {
    contour.flatten(TOLERANCE).into_iter().map(p).collect()
}

/// Copper on a layer.
struct Piece {
    layer: Layer,
    form: Form,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Track,
    Via,
    Pad,
    Hole,
    Drawing,
    Text,
    Area,
}

/// A thing on the board, as far as it can be in the way.
struct Item {
    kind: Kind,
    obstacle: Obstacle,
    /// Its net; more than one for a drawing that joins the pads of its part.
    nets: Vec<NetId>,
    component: Option<usize>,
    copper: Vec<Piece>,
    hole: Option<Form>,
    bounds: Bounds,
}

impl Item {
    fn new(
        kind: Kind,
        obstacle: Obstacle,
        net: Option<NetId>,
        component: Option<usize>,
        copper: Vec<Piece>,
        hole: Option<Form>,
    ) -> Self {
        let forms = copper.iter().map(|c| &c.form).chain(&hole);
        Self {
            bounds: forms.fold(Bounds::NOTHING, |b, form| b.and(form.bounds)),
            kind,
            obstacle,
            nets: net.into_iter().collect(),
            component,
            copper,
            hole,
        }
    }

    fn joins(&self, other: &Self) -> bool {
        self.nets.iter().any(|net| other.nets.contains(net))
    }

    /// The same for the same item in another version of the board, whatever its place in a list or its name.
    fn identity(&self, on: &Snapshot) -> u64 {
        let form = |f: &Form| {
            let rounded = f.rings.iter().flatten().map(|q| q.map(f64::round));
            hashed(&(rounded.collect::<Vec<_>>(), f.radius, f.area))
        };
        let copper = self.copper.iter().map(|c| (c.layer, form(&c.form)));
        let nets: Vec<_> = self.nets.iter().map(|n| on.net(Some(*n))).collect();
        hashed(&(
            self.kind,
            nets,
            copper.collect::<Vec<_>>(),
            self.hole.as_ref().map(form),
        ))
    }
}

fn hole(drill: &Drill, position: Point, rotation: f64) -> Option<Form> {
    (drill.diameter > 0).then(|| {
        if drill.slot_length.is_none() {
            Form::circle(drill.center(position, rotation), drill.diameter)
        } else {
            Form::area(&drill.contour(position, rotation), [], 0)
        }
    })
}

/// An obstacle without an id.
fn thing(owner: Owner) -> Obstacle {
    Obstacle::Item { owner, id: None }
}

fn pad(index: usize, pad: &Pad, layers: &[Layer]) -> Item {
    let mut copper = Vec::new();
    for &layer in layers {
        let Some(land) = pad.copper_on(layer) else {
            continue;
        };
        for polygon in pad.placed_polygons(&land, 0) {
            copper.push(Piece {
                layer,
                form: Form::polygon(&polygon, 0),
            });
        }
    }
    let drill = pad.drill.as_ref();
    let hole = drill.and_then(|d| hole(d, pad.position, pad.rotation));
    let obstacle = thing(Owner::Pad(index));
    Item::new(Kind::Pad, obstacle, pad.net, pad.component, copper, hole)
}

fn drawing(index: usize, g: &Graphic, layers: &[Layer]) -> Option<Item> {
    if !layers.contains(&g.layer) || g.clear || g.keepout.is_some() {
        return None;
    }
    let piece = Piece {
        layer: g.layer,
        form: Form::drawn(&g.shape, g.stroke.width, g.filled),
    };
    Some(Item::new(
        Kind::Drawing,
        thing(Owner::Graphic(index)),
        g.net,
        g.component,
        vec![piece],
        None,
    ))
}

/// The box around a text: how wide the letters are is only an estimate here.
fn text(index: usize, t: &BoardText, layers: &[Layer]) -> Option<Item> {
    let b = t.estimated_bbox();
    if !t.text.visible || t.text.text.is_empty() || !layers.contains(&t.layer) || b.is_empty() {
        return None;
    }
    let piece = Piece {
        layer: t.layer,
        form: Form::area(&Contour::rect(b.min, b.max), [], 0),
    };
    let obstacle = thing(Owner::Text(index));
    Some(Item::new(
        Kind::Text,
        obstacle,
        None,
        t.component,
        vec![piece],
        None,
    ))
}

/// A pour makes room when it is filled again. A fixed area does not.
fn fixed_area(index: usize, zone: &Zone, layers: &[Layer]) -> Option<Item> {
    let fixed = zone.component.is_some()
        || matches!(&zone.fill[..], [only] if only.outline == zone.outline);
    if zone.keepout.is_some() || !fixed || !layers.contains(&zone.layer) {
        return None;
    }
    let piece = Piece {
        layer: zone.layer,
        form: Form::area(&zone.outline, &zone.holes, 0),
    };
    Some(Item::new(
        Kind::Area,
        thing(Owner::Zone(index)),
        zone.net,
        zone.component,
        vec![piece],
        None,
    ))
}

/// Finds what is near without looking at everything.
struct Grid {
    cells: HashMap<(i64, i64), Vec<usize>>,
    /// What covers too many cells.
    wide: Vec<usize>,
}

impl Grid {
    const CELL: f64 = 2_000_000.0;
    const MOST: f64 = 400.0;

    fn new(items: &[Item]) -> Self {
        let mut out = Self {
            cells: HashMap::new(),
            wide: Vec::new(),
        };
        for (i, item) in items.iter().enumerate() {
            match Self::cells(&item.bounds, 0.0) {
                Some(cells) => {
                    for cell in cells {
                        out.cells.entry(cell).or_default().push(i);
                    }
                }
                None => out.wide.push(i),
            }
        }
        out
    }

    /// The cells under a box, or `None` when they are too many.
    fn cells(bounds: &Bounds, by: f64) -> Option<impl Iterator<Item = (i64, i64)>> {
        let [x0, y0, x1, y1] = bounds.0;
        let low = [x0, y0].map(|v| ((v - by) / Self::CELL).floor());
        let high = [x1, y1].map(|v| ((v + by) / Self::CELL).floor());
        let count = |i: usize| (high[i] - low[i] + 1.0).max(0.0);
        (count(0) * count(1) <= Self::MOST).then(|| {
            let (low, high) = (low.map(|v| v as i64), high.map(|v| v as i64));
            (low[0]..=high[0]).flat_map(move |x| (low[1]..=high[1]).map(move |y| (x, y)))
        })
    }

    /// The items that may be near a box, in their order.
    fn near(&self, bounds: &Bounds, by: f64, all: usize) -> Vec<usize> {
        let Some(cells) = Self::cells(bounds, by) else {
            return (0..all).collect();
        };
        let mut out = self.wide.clone();
        out.extend(cells.filter_map(|cell| self.cells.get(&cell)).flatten());
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// A violation, and what tells it from others in every version of the board.
pub(crate) struct Found {
    pub(crate) violation: Violation,
    pub(crate) identity: u64,
}

struct Checker<'a> {
    now: &'a Snapshot,
    items: Vec<Item>,
    grid: Grid,
    /// The outlines and cutouts, as areas.
    outlines: Vec<Form>,
    cutouts: Vec<Form>,
    /// The same as closed lines: an area would have everything on the board inside it.
    edges: Vec<(EdgeContour, Form)>,
    keepouts: Vec<(usize, &'a Zone, Form)>,
    /// The largest distance that a rule asks for.
    reach: f64,
    out: Vec<Found>,
}

/// The least of distances, with its place.
fn closest(distances: impl Iterator<Item = (f64, P)>) -> (f64, P) {
    distances.fold((f64::MAX, P::default()), |least, here| {
        if here.0 < least.0 { here } else { least }
    })
}

/// Whether a distance breaks a rule. What touches does, even where no distance is needed.
fn breaks(gap: f64, needed: Coord) -> bool {
    gap <= 0.0 || gap + SLACK < needed as f64
}

/// Drawings of a part often have no net: they have that of the pads they lie on.
fn join_drawings(items: &mut [Item], first_pad: usize) {
    let mut pads: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, item) in items.iter().enumerate().skip(first_pad) {
        if let (Kind::Pad, Some(c)) = (item.kind, item.component) {
            pads.entry(c).or_default().push(i);
        }
    }
    for i in 0..items.len() {
        let item = &items[i];
        let Some(own) = item.component.and_then(|c| pads.get(&c)) else {
            continue;
        };
        if !item.nets.is_empty()
            || matches!(item.kind, Kind::Pad | Kind::Via | Kind::Hole | Kind::Text)
        {
            continue;
        }
        let touches = |pad: &Item| {
            let pairs = item.copper.iter().flat_map(|a| {
                let same = pad.copper.iter().filter(|b| b.layer == a.layer);
                same.map(move |b| a.form.distance(&b.form, 0.0).0)
            });
            pairs.into_iter().any(|gap| gap <= 0.0)
        };
        let nets = own.iter().map(|&i| &items[i]).filter(|pad| touches(pad));
        let mut nets: Vec<NetId> = nets.flat_map(|pad| pad.nets.clone()).collect();
        nets.sort_unstable();
        nets.dedup();
        items[i].nets = nets;
    }
}

impl Snapshot {
    /// Every place where changes would break a rule of this board, in the order of the changes: new copper and moved parts
    /// that are too close to something, or touch it. What is wrong on the board already is not in the list.
    ///
    /// These are the checks of [`merge()`](crate::merge()), which also decides what goes and what stays.
    ///
    /// # Errors
    /// When a change does not go with this board. See [`ChangeError`].
    pub fn violations(&self, changes: &[Change]) -> Result<Vec<Violation>, ChangeError> {
        let after = self.made(changes).map_err(|(_, error)| error)?;
        let found = violations(self, &after).into_iter();
        Ok(found.map(|found| found.violation).collect())
    }
}

/// Every place where what the changes of `before` made breaks a rule.
pub(crate) fn violations(before: &Snapshot, after: &After) -> Vec<Found> {
    let (now, made) = (&after.board, &after.made);
    if made.iter().all(|m| *m == Made::Nothing) {
        return Vec::new();
    }
    let (rules, board) = (&now.rules, &now.board);
    let widest = rules.classes.values().map(|r| r.clearance);
    let widest = widest.fold(rules.default.clearance, Coord::max);
    // What is drawn on a plane layer takes copper away, and pads of other nets are cleared there.
    let mut layers = board.copper_layers();
    layers.retain(|layer| !board.negative_planes.contains(layer));

    // Tracks and vias come first, so that `made` counts in them.
    let mut items: Vec<Item> = Vec::new();
    let named = |place: Option<&usize>, owner: fn(usize) -> Owner, ids: &[Option<ItemId>]| {
        let place = *place?;
        let id = ids.get(place).cloned().flatten();
        Some(Obstacle::Item {
            owner: owner(place),
            id,
        })
    };
    items.extend(board.tracks.iter().enumerate().map(|(i, t)| {
        let was = named(after.was_track.get(i), Owner::Track, &before.ids.tracks);
        let was = was.unwrap_or(Obstacle::NewTrack);
        let on = layers.contains(&t.layer);
        let piece = on.then(|| Piece {
            layer: t.layer,
            form: Form::drawn(&t.shape, t.width, false),
        });
        let copper = piece.into_iter().collect();
        Item::new(Kind::Track, was, t.net, t.component, copper, None)
    }));
    items.extend(board.vias.iter().enumerate().map(|(i, v)| {
        let lands = layers.iter().filter_map(|&layer| {
            Some(Piece {
                layer,
                form: Form::circle(v.position, v.land_on(layer)?),
            })
        });
        let hole = Some(Form::circle(v.position, v.drill));
        let was = named(after.was_via.get(i), Owner::Via, &before.ids.vias);
        let was = was.unwrap_or(Obstacle::NewVia);
        Item::new(Kind::Via, was, v.net, v.component, lands.collect(), hole)
    }));
    let first_pad = items.len();
    let pads = board.pads.iter().enumerate();
    items.extend(pads.map(|(i, p)| pad(i, p, &layers)));
    items.extend(board.holes.iter().enumerate().filter_map(|(i, h)| {
        let form = hole(&h.drill, h.position, 0.0)?;
        let obstacle = thing(Owner::Hole(i));
        Some(Item::new(
            Kind::Hole,
            obstacle,
            None,
            h.component,
            Vec::new(),
            Some(form),
        ))
    }));
    let graphics = board.graphics.iter().enumerate();
    items.extend(graphics.filter_map(|(i, g)| drawing(i, g, &layers)));
    let texts = board.texts.iter().enumerate();
    items.extend(texts.filter_map(|(i, t)| text(i, t, &layers)));
    let zones = board.zones.iter().enumerate();
    items.extend(zones.filter_map(|(i, z)| fixed_area(i, z, &layers)));
    join_drawings(&mut items, first_pad);

    let mut parts: HashMap<usize, Vec<usize>> = HashMap::new();
    let moved = made.iter().filter_map(|m| match m {
        Made::Component(c) => Some(*c),
        _ => None,
    });
    let moved: HashSet<usize> = moved.collect();
    for (i, item) in items.iter().enumerate() {
        if let Some(c) = item.component.filter(|c| moved.contains(c)) {
            parts.entry(c).or_default().push(i);
        }
    }
    let areas = |list: &[Contour]| list.iter().map(|c| Form::area(c, [], 0)).collect();
    let line = |c| Form::area(c, [], 0).edges_of();
    let outlines = board.outlines.iter().enumerate();
    let outlines = outlines.map(|(i, c)| (EdgeContour::Outline(i), line(c)));
    let cutouts = board.cutouts.iter().enumerate();
    let cutouts = cutouts.map(|(i, c)| (EdgeContour::Cutout(i), line(c)));
    let keepouts = board.zones.iter().enumerate();
    let keepouts = keepouts.filter(|(_, z)| z.keepout.is_some());
    let mut checker = Checker {
        now,
        grid: Grid::new(&items),
        items,
        outlines: areas(&board.outlines),
        cutouts: areas(&board.cutouts),
        edges: outlines.chain(cutouts).collect(),
        keepouts: keepouts
            .map(|(i, z)| (i, z, Form::area(&z.outline, &z.holes, 0)))
            .collect(),
        reach: widest.max(rules.edge_clearance).max(rules.hole_to_hole) as f64,
        out: Vec::new(),
    };
    for (change, made) in made.iter().enumerate() {
        match made {
            Made::Nothing => {}
            Made::Track(i) => checker.check(change, *i, None),
            Made::Via(i) => checker.check(change, board.tracks.len() + i, None),
            Made::Component(c) => {
                for i in parts.get(c).into_iter().flatten() {
                    checker.check(change, *i, Some(*c));
                }
            }
        }
    }
    checker.out
}

impl Checker<'_> {
    /// Checks a new item, or one of a moved part.
    fn check(&mut self, change: usize, index: usize, part: Option<usize>) {
        let item = &self.items[index];
        if item.copper.is_empty() && item.hole.is_none() {
            return;
        }
        let mut found = Vec::new();
        for i in self.grid.near(&item.bounds, self.reach, self.items.len()) {
            let other = &self.items[i];
            let own = i == index || (part.is_some() && other.component == part);
            // On one net only two holes can be too close.
            let harmless = item.joins(other) && (item.hole.is_none() || other.hole.is_none());
            if !own && !harmless && other.bounds.near(&item.bounds, self.reach) {
                self.pair(change, item, other, &mut found);
            }
        }
        self.against_areas(change, item, part, &mut found);
        self.out.extend(found);
    }

    fn pair(&self, change: usize, item: &Item, other: &Item, out: &mut Vec<Found>) {
        let now = self.now;
        let nets = |item: &Item| {
            let nets = item.nets.iter().map(|n| Some(*n));
            nets.chain(item.nets.is_empty().then_some(None))
                .collect::<Vec<_>>()
        };
        let [own, others] = [item, other].map(nets);
        let each = own.iter().flat_map(|a| others.iter().map(|b| [*a, *b]));
        let clearance = each.map(|nets| now.rules.clearance(&now.board, nets));
        let clearance = clearance.max().unwrap_or(0);
        let limit = self.reach;
        let mut note = |kind, (gap, [x, y]): (f64, P), needed: Coord, holes: bool| {
            out.push(Found {
                identity: hashed(&(other.identity(now), holes)),
                violation: Violation {
                    kind,
                    change,
                    other: other.obstacle.clone(),
                    net: now.net(other.nets.first().copied()).map(str::to_owned),
                    at: Point::from_f64(x, y),
                    gap: gap.round() as Coord,
                    needed,
                },
            });
        };
        if !item.joins(other) {
            let pairs = item.copper.iter().flat_map(|a| {
                let same = other.copper.iter().filter(|b| b.layer == a.layer);
                same.map(move |b| a.form.distance(&b.form, limit))
            });
            let near = closest(pairs);
            if breaks(near.0, clearance) {
                // Being in the box of a text proves no contact.
                let estimated = item.kind == Kind::Text || other.kind == Kind::Text;
                let kind = if near.0 <= 0.0 && !estimated {
                    ViolationKind::Short
                } else {
                    ViolationKind::Clearance
                };
                note(kind, near, clearance, false);
                return;
            }
            // A hole without a land on the layer still cuts what is there.
            let holed = item.hole.iter();
            let holed = holed.flat_map(|h| other.copper.iter().map(|c| h.distance(&c.form, limit)));
            let cut = other.hole.iter();
            let cut = cut.flat_map(|h| item.copper.iter().map(|c| c.form.distance(h, limit)));
            for near in [closest(holed), closest(cut)] {
                if breaks(near.0, clearance) {
                    note(ViolationKind::HoleToCopper, near, clearance, false);
                    return;
                }
            }
        }
        if let (Some(a), Some(b)) = (&item.hole, &other.hole) {
            let (near, needed) = (a.distance(b, limit), now.rules.hole_to_hole);
            if breaks(near.0, needed) {
                note(ViolationKind::HoleToHole, near, needed, true);
            }
        }
    }

    fn against_areas(&self, change: usize, item: &Item, part: Option<usize>, out: &mut Vec<Found>) {
        let mut note = |kind, other: Obstacle, (gap, [x, y]): (f64, P), needed, identity| {
            out.push(Found {
                identity,
                violation: Violation {
                    kind,
                    change,
                    other,
                    net: None,
                    at: Point::from_f64(x, y),
                    gap: gap.round() as Coord,
                    needed,
                },
            });
        };
        let edge = self.now.rules.edge_clearance;
        // Pads of an edge connector are over the edge on purpose.
        if let (None, Some(first)) = (part, item.copper.first()) {
            for (contour, line) in &self.edges {
                let gaps = item.copper.iter();
                let near = closest(gaps.map(|c| c.form.distance(line, self.reach)));
                if !breaks(near.0, edge) {
                    continue;
                }
                // It stays the same edge when someone moves it.
                let identity = hashed(&matches!(contour, EdgeContour::Outline(_)));
                let contour = *contour;
                let other = Obstacle::Edge { contour };
                note(ViolationKind::Edge, other, near, edge, identity);
            }
            let around = |list: &[Form], q: P| list.iter().filter(|area| area.holds(q)).count();
            if let Some(at) = first.form.first()
                && !self.outlines.is_empty()
                && around(&self.outlines, at) <= around(&self.cutouts, at)
            {
                let identity = hashed(&"outside");
                let other = Obstacle::Outside;
                note(ViolationKind::Edge, other, (0.0, at), edge, identity);
            }
        }
        for (index, zone, area) in &self.keepouts {
            let Some(keepout) = zone.keepout else {
                continue;
            };
            let kept_out = match item.kind {
                Kind::Track => keepout.tracks,
                Kind::Via => keepout.vias,
                _ => keepout.pads,
            };
            if !kept_out || (part.is_some() && zone.component == part) {
                continue;
            }
            let on = |c: &&Piece| c.layer == zone.layer || zone.layer == Layer::KeepOut;
            let copper = item.copper.iter().filter(on);
            let near = closest(copper.map(|c| c.form.distance(area, 0.0)));
            if near.0 <= 0.0 {
                let identity = hashed(&(zone.layer, &zone.outline, &zone.holes));
                let other = Obstacle::KeepOut { zone: *index };
                note(ViolationKind::KeepOut, other, near, 0, identity);
            }
        }
    }
}
