//! The copper of one net and which of it touches.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::span::Place;
use crate::Owner;
use crate::board::{Board, Graphic, NetId, Pad, Via, Zone};
use crate::geometry::{Point, Polygon, Shape, flatten_arc_into};
use crate::layer::Layer;
use crate::length::{endpoints, half};
use crate::outline::flatten_bezier;
use crate::plane::{PlaneZones, is_negative_plane};
use crate::plane2d::{Xy, between, bounds, length, less};
use crate::sets::Sets;

/// Copper no further apart than this touches: coordinates are rounded in the source.
const GAP: f64 = 1_000.0;

/// How far a chord may lie from the curve it stands for.
const TOLERANCE: f64 = 1_000.0;

/// The objects of a net, by index into the lists of the board.
#[derive(Default)]
pub(super) struct NetCopper {
    pads: Vec<usize>,
    tracks: Vec<usize>,
    vias: Vec<usize>,
    zones: Vec<usize>,
    graphics: Vec<usize>,
}

/// The copper of every net.
pub(super) fn by_net(board: &Board) -> BTreeMap<NetId, NetCopper> {
    let mut nets: BTreeMap<NetId, NetCopper> = BTreeMap::new();
    let mut file = |net: Option<NetId>, index, list: fn(&mut NetCopper) -> &mut Vec<usize>| {
        if let Some(net) = net {
            list(nets.entry(net).or_default()).push(index);
        }
    };
    for (i, pad) in board.pads.iter().enumerate() {
        file(pad.net.filter(|_| pad.copper.is_some()), i, |n| &mut n.pads);
    }
    for (i, track) in board.tracks.iter().enumerate() {
        let copper = track.net.filter(|_| board.draws_copper(track.layer));
        file(copper, i, |n| &mut n.tracks);
    }
    for (i, via) in board.vias.iter().enumerate() {
        file(via.net, i, |n| &mut n.vias);
    }
    for (i, zone) in board.zones.iter().enumerate() {
        file(zone.net.filter(|_| zone.is_copper()), i, |n| &mut n.zones);
    }
    for (i, g) in board.graphics.iter().enumerate() {
        let copper = g.net.filter(|_| g.adds_copper(board));
        file(copper, i, |n| &mut n.graphics);
    }
    nets
}

/// The negative planes of a board.
pub(super) struct Planes<'a> {
    board: &'a Board,
    layers: BTreeMap<Layer, PlaneZones<'a>>,
}

impl<'a> Planes<'a> {
    pub(super) fn of(board: &'a Board) -> Self {
        let layers = board.copper_layers().into_iter();
        let planes = layers.filter(|&layer| is_negative_plane(board, layer));
        Self {
            board,
            layers: planes.map(|l| (l, PlaneZones::new(board, l))).collect(),
        }
    }

    /// The zone whose copper is at a point of a plane, as if the zone `without` were not there, when it has the net.
    fn zone(
        &mut self,
        layer: Layer,
        at: Point,
        net: Option<NetId>,
        without: Option<usize>,
    ) -> Option<usize> {
        let zone = self.layers.get_mut(&layer)?.at(at, without)?;
        let has_net = net.is_some() && self.board.zones.get(zone)?.net == net;
        has_net.then_some(zone)
    }

    /// Whether two zones of one net are apart although their outlines meet: one lies in the other, in a split of another
    /// net.
    fn are_split(&mut self, a: &PlaneZone, b: &PlaneZone) -> bool {
        let mut is_inside = false;
        for (inner, outer) in [(a, b), (b, a)] {
            let Form::Area(area) = &outer.ink.form else {
                continue;
            };
            let Some(zone) = self.board.zones.get(inner.zone) else {
                continue;
            };
            for corner in zone.outline.flatten(TOLERANCE) {
                if area.contains(at(corner)) {
                    is_inside = true;
                    let around = self.zone(zone.layer, corner, zone.net, Some(inner.zone));
                    if around.is_some() {
                        return false;
                    }
                }
            }
        }
        is_inside
    }
}

/// A zone without a fill on a negative plane.
struct PlaneZone {
    zone: usize,
    ink: Ink,
}

/// The outline of an area of copper, with its edges filed by height for quick tests.
struct Area {
    edges: Vec<Edge>,
    /// The edges that reach into each band, from the bottom up.
    bands: Vec<Vec<usize>>,
    bottom: f64,
    band: f64,
}

#[derive(Clone, Copy)]
struct Edge {
    a: [f64; 2],
    b: [f64; 2],
    /// The ring it is part of. The first is the outline, the others are holes.
    ring: usize,
}

enum Form {
    /// A line of points, with copper as far as half its width around it.
    Line(Vec<[f64; 2]>),
    Area(Area),
}

impl Form {
    fn of(polygon: &Polygon) -> Self {
        let rings: Vec<_> = polygon.rings().map(|r| r.flatten(TOLERANCE)).collect();
        Self::Area(Area::new(&rings))
    }
}

/// Copper of one object on one layer.
struct Ink {
    object: usize,
    layer: Layer,
    min: [f64; 2],
    max: [f64; 2],
    half: f64,
    form: Form,
}

impl Ink {
    fn new(object: usize, layer: Layer, half: f64, form: Form) -> Option<Self> {
        let [min, max] = match &form {
            Form::Line(points) => bounds(points.iter().copied()),
            Form::Area(area) => bounds(area.edges.iter().map(|e| e.a)),
        };
        (min[0] <= max[0]).then(|| Self {
            object,
            layer,
            min: min.map(|v| v - half),
            max: max.map(|v| v + half),
            half,
            form,
        })
    }

    /// Whether the boxes around two pieces on one layer meet.
    fn is_near(&self, other: &Self) -> bool {
        let meets = |axis: usize| {
            self.min[axis] <= other.max[axis] + GAP && other.min[axis] <= self.max[axis] + GAP
        };
        self.layer == other.layer && meets(0) && meets(1)
    }
}

/// What is known of the copper of a net while its objects are added.
#[derive(Default)]
struct Objects {
    /// What on the board each object is, or is part of.
    owners: Vec<Owner>,
    ink: Vec<Ink>,
    /// The places where a connection may end, each with its object.
    places: Vec<(Point, usize)>,
    /// The objects that are islands of pours.
    islands: Vec<usize>,
    /// The zones that are copper as far as the splits of other nets in them.
    planes: Vec<PlaneZone>,
    /// The objects with a hole that a zone of a plane is connected to, each with the zone.
    holes: Vec<(usize, usize)>,
}

fn at(p: Point) -> [f64; 2] {
    [p.x as f64, p.y as f64]
}

impl Objects {
    fn object(&mut self, owner: Owner) -> usize {
        self.owners.push(owner);
        self.owners.len() - 1
    }

    fn add(&mut self, object: usize, layer: Layer, half: f64, form: Form) {
        self.ink.extend(Ink::new(object, layer, half, form));
    }

    fn polygon(&mut self, object: usize, layer: Layer, polygon: &Polygon) {
        self.add(object, layer, 0.0, Form::of(polygon));
    }

    fn pad(&mut self, planes: &mut Planes<'_>, index: usize, pad: &Pad) -> Vec<usize> {
        let plated = pad.has_plated_hole();
        let mut objects = Vec::new();
        for layer in planes.board.copper_layers() {
            if !pad.copper.is_some_and(|span| span.contains(layer)) {
                continue;
            }
            let copper = pad.copper_on(layer);
            if copper.is_none() && !plated {
                continue;
            }
            // The lands around a hole without plating are pieces of their own.
            let object = match objects.last() {
                Some(&object) if plated => object,
                _ => {
                    let object = self.object(Owner::Pad(index));
                    objects.push(object);
                    self.places.push((pad.position, object));
                    object
                }
            };
            for polygon in copper.iter().flat_map(|c| pad.placed_polygons(c, 0)) {
                self.polygon(object, layer, &polygon);
            }
            if let Some(drill) = pad.drill {
                let center = drill.center(pad.position, pad.rotation);
                let zone = planes.zone(layer, center, pad.net, None);
                self.holes.extend(zone.map(|zone| (object, zone)));
            }
            if let Some(drill) = pad.drill.filter(|_| plated) {
                let hole = (pad.position + drill.offset).rotated(pad.position, pad.rotation);
                self.add(
                    object,
                    layer,
                    half(drill.diameter),
                    Form::Line(vec![at(hole)]),
                );
            }
        }
        objects
    }

    fn via(&mut self, planes: &mut Planes<'_>, index: usize, via: &Via) {
        let object = self.object(Owner::Via(index));
        self.places.push((via.position, object));
        for layer in planes.board.copper_layers() {
            if via.span.contains(layer) {
                let zone = planes.zone(layer, via.position, via.net, None);
                self.holes.extend(zone.map(|zone| (object, zone)));
                let width = via.diameter_on(layer).unwrap_or(0).max(via.drill);
                self.add(
                    object,
                    layer,
                    half(width),
                    Form::Line(vec![at(via.position)]),
                );
            }
        }
    }

    /// A pour. Its islands are pieces of their own.
    fn zone(&mut self, board: &Board, index: usize, zone: &Zone) {
        if zone.fill.is_empty() && is_negative_plane(board, zone.layer) {
            let object = self.object(Owner::Zone(index));
            self.islands.push(object);
            let corners = zone.outline.flatten(TOLERANCE);
            self.places.extend(corners.into_iter().map(|p| (p, object)));
            let form = Form::of(&Polygon {
                outline: zone.outline.clone(),
                holes: zone.holes.clone(),
            });
            let ink = Ink::new(object, zone.layer, 0.0, form);
            self.planes
                .extend(ink.map(|ink| PlaneZone { zone: index, ink }));
            return;
        }
        for island in &zone.fill {
            let object = self.object(Owner::Zone(index));
            self.islands.push(object);
            let corners = island.outline.flatten(TOLERANCE);
            self.places.extend(corners.into_iter().map(|p| (p, object)));
            self.polygon(object, zone.layer, island);
        }
    }

    /// Joins the zones of planes with each other and with the holes through them.
    fn join_planes(&self, planes: &mut Planes<'_>, sets: &mut Sets) {
        for (i, a) in self.planes.iter().enumerate() {
            for (object, _) in self.holes.iter().filter(|(_, zone)| *zone == a.zone) {
                sets.join(*object, a.ink.object);
            }
            for b in self.planes.iter().skip(i + 1) {
                if a.ink.is_near(&b.ink) && touch(&a.ink, &b.ink) && !planes.are_split(a, b) {
                    sets.join(a.ink.object, b.ink.object);
                }
            }
        }
    }

    fn graphic(&mut self, index: usize, graphic: &Graphic) {
        let object = self.object(Owner::Graphic(index));
        let width = half(graphic.stroke.width);
        let (rings, closed) = rings(&graphic.shape);
        let corners = rings.first().into_iter().flatten();
        self.places.extend(corners.map(|p| (*p, object)));
        if closed && graphic.filled {
            let area = Form::Area(Area::new(&rings));
            self.add(object, graphic.layer, width, area);
            return;
        }
        for ring in rings {
            let end = ring.first().copied().filter(|_| closed);
            let line = Form::Line(ring.into_iter().chain(end).map(at).collect());
            self.add(object, graphic.layer, width, line);
        }
    }
}

/// A shape as chords, the outline first, and whether it is closed. A closed one does not repeat its first point.
fn rings(shape: &Shape) -> (Vec<Vec<Point>>, bool) {
    let closed = match shape {
        Shape::Line { .. } | Shape::Arc { .. } => return (vec![track_points(shape)], false),
        Shape::Bezier { points } => return (vec![flatten_bezier(points, 32)], false),
        Shape::Polyline { .. } => false,
        Shape::Circle { .. } | Shape::Ellipse { .. } | Shape::Rect { .. } | Shape::Polygon(_) => {
            true
        }
    };
    let mut rings = shape.lines(TOLERANCE);
    if closed {
        for ring in &mut rings {
            ring.pop();
        }
    }
    (rings, closed)
}

/// The centre line of a track or an arc.
fn track_points(shape: &Shape) -> Vec<Point> {
    let (start, end) = endpoints(shape);
    let mut points = vec![start];
    if let Shape::Arc { center, sweep, .. } = *shape {
        flatten_arc_into(&mut points, center, start, sweep, TOLERANCE);
    } else {
        points.push(end);
    }
    points
}

impl NetCopper {
    /// The objects of this net, and which of them hang together.
    fn joined(&self, planes: &mut Planes<'_>) -> (Objects, Sets) {
        let board = planes.board;
        let mut all = Objects::default();
        let mut pads: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in &self.pads {
            pads.insert(i, all.pad(planes, i, &board.pads[i]));
        }
        for &i in &self.vias {
            all.via(planes, i, &board.vias[i]);
        }
        for &i in &self.tracks {
            let track = &board.tracks[i];
            let object = all.object(Owner::Track(i));
            let points = track_points(&track.shape);
            let ends = [points.first(), points.last()];
            all.places
                .extend(ends.into_iter().flatten().map(|p| (*p, object)));
            let line = Form::Line(points.into_iter().map(at).collect());
            all.add(object, track.layer, half(track.width), line);
        }
        for &i in &self.zones {
            all.zone(board, i, &board.zones[i]);
        }
        for &i in &self.graphics {
            all.graphic(i, &board.graphics[i]);
        }
        let mut sets = Sets::new(all.owners.len());
        for jumper in &board.jumpers {
            let mut joined = jumper.pads.iter().filter_map(|i| pads.get(i)).flatten();
            if let Some(&first) = joined.next() {
                for &other in joined {
                    sets.join(first, other);
                }
            }
        }
        join(&mut all.ink, &mut sets);
        all.join_planes(planes, &mut sets);
        (all, sets)
    }

    /// What hangs together, as lists of objects of the board.
    pub(super) fn islands(&self, planes: &mut Planes<'_>) -> Vec<Vec<Owner>> {
        let (all, mut sets) = self.joined(planes);
        let mut islands: BTreeMap<usize, BTreeSet<Owner>> = BTreeMap::new();
        for (object, owner) in all.owners.into_iter().enumerate() {
            islands.entry(sets.find(object)).or_default().insert(owner);
        }
        let islands = islands
            .into_values()
            .map(|items| items.into_iter().collect());
        let mut islands: Vec<Vec<Owner>> = islands.collect();
        islands.sort_unstable();
        islands
    }

    /// The places where a connection of this net may end, each with the number of the piece of
    /// copper it is on. Places on one number hang together.
    pub(super) fn pieces(&self, planes: &mut Planes<'_>) -> Vec<Place> {
        let (all, mut sets) = self.joined(planes);
        let count = all.owners.len();
        if count < 2 {
            return Vec::new();
        }
        // Pours that touch nothing else are there on purpose, as KiCad has it, and miss no
        // connection.
        let poured: HashSet<usize> = all.islands.iter().copied().collect();
        let others = (0..count).filter(|object| !poured.contains(object));
        let wired: HashSet<usize> = others.map(|object| sets.find(object)).collect();
        let places = all.places.into_iter().filter_map(|(at, object)| {
            let owner = *all.owners.get(object)?;
            let piece = sets.find(object);
            wired.contains(&piece).then_some(Place { at, owner, piece })
        });
        places.collect()
    }
}

/// Joins the objects whose copper touches: a sweep from left to right over each layer.
fn join(ink: &mut [Ink], sets: &mut Sets) {
    ink.sort_by(|a, b| {
        let layers = a.layer.cmp(&b.layer);
        layers.then(a.min[0].total_cmp(&b.min[0]))
    });
    for layer in ink.chunk_by(|a, b| a.layer == b.layer) {
        // What reaches as far as the sweep has come.
        let mut near: Vec<&Ink> = Vec::new();
        for item in layer {
            near.retain(|other| other.max[0] + GAP >= item.min[0]);
            for other in &near {
                let level = other.min[1] <= item.max[1] + GAP && item.min[1] <= other.max[1] + GAP;
                if level && sets.find(item.object) != sets.find(other.object) && touch(item, other)
                {
                    sets.join(item.object, other.object);
                }
            }
            near.push(item);
        }
    }
}

fn touch(a: &Ink, b: &Ink) -> bool {
    let reach = a.half + b.half + GAP;
    match (&a.form, &b.form) {
        (Form::Line(p), Form::Line(q)) => {
            sides(p).any(|(a, b)| sides(q).any(|(c, d)| apart([a, b], [c, d]) <= reach))
        }
        (Form::Line(line), Form::Area(area)) | (Form::Area(area), Form::Line(line)) => {
            line.first().is_some_and(|p| area.contains(*p))
                || sides(line).any(|(a, b)| area.near(a, b, reach))
        }
        (Form::Area(p), Form::Area(q)) => {
            let (few, many) = if p.edges.len() <= q.edges.len() {
                (p, q)
            } else {
                (q, p)
            };
            few.edges.first().is_some_and(|e| many.contains(e.a))
                || many.edges.first().is_some_and(|e| few.contains(e.a))
                || few.edges.iter().any(|e| many.near(e.a, e.b, reach))
        }
    }
}

/// The sides of a line, of which a single point has one without length.
fn sides(points: &[[f64; 2]]) -> impl Iterator<Item = ([f64; 2], [f64; 2])> {
    let dot = points.first().filter(|_| points.len() == 1);
    let pairs = points.iter().zip(points.iter().skip(1));
    pairs.map(|(a, b)| (*a, *b)).chain(dot.map(|p| (*p, *p)))
}

impl Area {
    fn new(rings: &[Vec<Point>]) -> Self {
        let mut edges = Vec::new();
        let (mut bottom, mut top) = (f64::INFINITY, f64::NEG_INFINITY);
        for (ring, points) in rings.iter().enumerate() {
            let next = points.iter().cycle().skip(1);
            for (a, b) in points.iter().zip(next) {
                let (a, b) = (at(*a), at(*b));
                bottom = bottom.min(a[1]);
                top = top.max(a[1]);
                edges.push(Edge { a, b, ring });
            }
        }
        // As many bands as an edge of average length is high, about: each holds few edges and
        // a long edge is in few bands.
        let count = (edges.len() as f64).sqrt().ceil().max(1.0);
        let mut area = Self {
            edges,
            bands: vec![Vec::new(); count as usize],
            bottom,
            band: ((top - bottom) / count).max(1.0),
        };
        for (i, edge) in area.edges.iter().enumerate() {
            let range = area.range(edge.a[1].min(edge.b[1]), edge.a[1].max(edge.b[1]));
            for band in &mut area.bands[range] {
                band.push(i);
            }
        }
        area
    }

    /// The bands between two heights. What lies beyond the area counts to its first or last band.
    fn range(&self, low: f64, high: f64) -> std::ops::RangeInclusive<usize> {
        let last = self.bands.len().saturating_sub(1);
        let band = |y: f64| (((y - self.bottom) / self.band).max(0.0) as usize).min(last);
        band(low)..=band(high)
    }

    /// Whether a point is inside the outline and outside every hole.
    fn contains(&self, p: [f64; 2]) -> bool {
        let mut turns: Vec<(usize, i32)> = Vec::new();
        for &i in self.bands[self.range(p[1], p[1])].iter().flatten() {
            let Edge { a, b, ring } = self.edges[i];
            let up = a[1] <= p[1] && b[1] > p[1];
            let down = b[1] <= p[1] && a[1] > p[1];
            if !up && !down {
                continue;
            }
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if x > p[0] {
                let turn = if up { 1 } else { -1 };
                match turns.iter_mut().find(|(r, _)| *r == ring) {
                    Some((_, n)) => *n += turn,
                    None => turns.push((ring, turn)),
                }
            }
        }
        let inside = |(ring, n): &(usize, i32)| (*ring == 0, *n != 0);
        turns.iter().map(inside).any(|t| t == (true, true))
            && !turns.iter().map(inside).any(|t| t == (false, true))
    }

    /// Whether the outline or a hole comes within `reach` of a line.
    fn near(&self, a: [f64; 2], b: [f64; 2], reach: f64) -> bool {
        let (low, high) = (a[1].min(b[1]) - reach, a[1].max(b[1]) + reach);
        let (left, right) = (a[0].min(b[0]) - reach, a[0].max(b[0]) + reach);
        self.bands[self.range(low, high)]
            .iter()
            .flatten()
            .any(|&i| {
                let e = &self.edges[i];
                e.a[0].min(e.b[0]) <= right
                    && e.a[0].max(e.b[0]) >= left
                    && apart([a, b], [e.a, e.b]) <= reach
            })
    }
}

/// The distance between two straight lines.
fn apart(a: [Xy; 2], b: [Xy; 2]) -> f64 {
    let [from, to] = between(a, b);
    length(less(to, from))
}
