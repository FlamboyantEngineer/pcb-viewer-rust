//! Clearance and creepage on boards with openings of all kinds (PV-SPACE), against a search that tries all ways
//! between places close to each other on every rim.

use std::f64::consts::TAU;

use ecad_model::board::{Board, Drill, EdgeContour, Hole, Net, PlatedEdge, Zone};
use ecad_model::geometry::{Contour, Point, Polygon, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use pcb_scene3d::spacing::{SpacingFinder, SpacingOptions};

type Xy = [f64; 2];
type Box2 = [f64; 4];

const TOP: Layer = Layer::TOP_COPPER;
const INNER: Layer = Layer::Copper(1);
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
/// Height of a face over the middle of the board.
const FACE: f64 = 0.75;
/// Half of the height of the inner foil, which is in the middle of the board.
const HALF: f64 = 0.0175;
const PLATING: f64 = 0.025;
/// The board is divided into cells of this size with one thing in each.
const CELL: f64 = 4.0;
const COLUMNS: usize = 4;
const ROWS: usize = 3;

/// Numbers that look random and are the same each time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, low: f64, high: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        low + (high - low) * ((self.0 >> 11) as f64 / (1_u64 << 53) as f64)
    }

    fn pick(&mut self, count: usize) -> usize {
        (self.roll(0.0, count as f64) as usize).min(count - 1)
    }
}

fn apart(a: Xy, b: Xy) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// A multiple of the unit of a board.
fn rounded(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// The wall of an opening, or the edge of the board.
struct Ring {
    corners: Vec<Xy>,
    /// From the lowest to the highest place of the wall.
    low: f64,
    high: f64,
    is_outline: bool,
    /// Whether it is so narrow that creepage goes straight across.
    is_filled: bool,
}

/// What a wall goes up to or down to.
#[derive(Clone, Copy, PartialEq)]
enum Plane {
    Top,
    Bottom,
    Floor(usize),
}

impl Ring {
    fn new(corners: Vec<Xy>, low: f64, high: f64) -> Self {
        Self {
            corners,
            low,
            high,
            is_outline: false,
            is_filled: false,
        }
    }

    fn sides(&self) -> impl Iterator<Item = [Xy; 2]> {
        let next = self.corners.iter().cycle().skip(1);
        self.corners.iter().zip(next).map(|(a, b)| [*a, *b])
    }

    fn length(&self) -> f64 {
        self.sides().map(|[a, b]| apart(a, b)).sum()
    }

    /// Places on it no farther apart than `step`, each with how far along it is.
    fn places(&self, step: f64) -> Vec<(Xy, f64)> {
        let mut places = Vec::new();
        let mut done = 0.0;
        for [a, b] in self.sides() {
            let count = (apart(a, b) / step).ceil();
            for i in 0..count as usize {
                let t = i as f64 / count;
                let at = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                places.push((at, done + apart(a, b) * t));
            }
            done += apart(a, b);
        }
        places
    }

    fn at(&self, along: f64) -> Xy {
        let mut left = along;
        for [a, b] in self.sides() {
            let long = apart(a, b);
            if left <= long {
                let t = left / long;
                return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            }
            left -= long;
        }
        self.corners[0]
    }

    /// The parts of it in a box, as distances along it.
    fn within(&self, [x0, y0, x1, y1]: Box2) -> Vec<[f64; 2]> {
        let mut found = Vec::new();
        let mut done = 0.0;
        for [a, b] in self.sides() {
            let way = [b[0] - a[0], b[1] - a[1]];
            let (mut from, mut to) = (0.0_f64, 1.0_f64);
            for (i, low, high) in [(0, x0, x1), (1, y0, y1)] {
                if way[i].abs() < 1e-12 {
                    if a[i] < low - 1e-9 || a[i] > high + 1e-9 {
                        to = -1.0;
                    }
                } else {
                    let (s, t) = ((low - a[i]) / way[i], (high - a[i]) / way[i]);
                    from = from.max(s.min(t));
                    to = to.min(s.max(t));
                }
            }
            let long = apart(a, b);
            if (to - from) * long > 1e-4 {
                found.push([done + from * long, done + to * long]);
            }
            done += long;
        }
        found
    }

    /// The way around between two places.
    fn run(&self, a: f64, b: f64) -> f64 {
        let ahead = (a - b).abs();
        ahead.min(self.length() - ahead)
    }

    /// Whether a straight line goes through the inside. The corners go to the left.
    fn bars(&self, a: Xy, b: Xy) -> bool {
        let way = [b[0] - a[0], b[1] - a[1]];
        let (mut from, mut to) = (0.0_f64, 1.0_f64);
        for [p, q] in self.sides() {
            let long = apart(p, q);
            let normal = [(p[1] - q[1]) / long, (q[0] - p[0]) / long];
            let off = (a[0] - p[0]) * normal[0] + (a[1] - p[1]) * normal[1] - 1e-6;
            let slope = way[0] * normal[0] + way[1] * normal[1];
            if slope.abs() < 1e-12 {
                if off <= 0.0 {
                    return false;
                }
            } else if slope > 0.0 {
                from = from.max(-off / slope);
            } else {
                to = to.min(-off / slope);
            }
        }
        (to - from) * way[0].hypot(way[1]) > 1e-6
    }
}

/// The copper of a net.
#[derive(Default)]
struct Copper {
    /// Rectangles on the top and the bottom.
    faces: [Vec<Box2>; 2],
    /// On walls: the ring, a part of it, and the lowest and the highest place.
    walls: Vec<(usize, [f64; 2], [f64; 2])>,
}

/// A place on a rim.
struct Node {
    at: Xy,
    along: f64,
    ring: usize,
    plane: Plane,
    z: f64,
}

struct World {
    rings: Vec<Ring>,
    nodes: Vec<Node>,
}

fn nearest_in(p: Xy, [x0, y0, x1, y1]: Box2) -> Xy {
    [p[0].clamp(x0, x1), p[1].clamp(y0, y1)]
}

/// Places around a rectangle.
fn around([x0, y0, x1, y1]: Box2) -> Vec<Xy> {
    let parts = (0..=30).map(|i| f64::from(i) / 30.0);
    let sides = parts.flat_map(|t| {
        let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
        [[x, y0], [x, y1], [x0, y], [x1, y]]
    });
    sides.collect()
}

impl World {
    fn new(rings: Vec<Ring>, step: f64) -> Self {
        let mut nodes = Vec::new();
        for (i, ring) in rings.iter().enumerate() {
            for (at, along) in ring.places(step) {
                for z in [ring.low, ring.high] {
                    let plane = if z == FACE {
                        Plane::Top
                    } else if z == -FACE {
                        Plane::Bottom
                    } else {
                        Plane::Floor(i)
                    };
                    nodes.push(Node {
                        at,
                        along,
                        ring: i,
                        plane,
                        z,
                    });
                }
            }
        }
        Self { rings, nodes }
    }

    fn is_open(&self, face: usize, a: Xy, b: Xy) -> bool {
        let mut there = self
            .rings
            .iter()
            .filter(|r| !r.is_outline && !r.is_filled && [r.high == FACE, r.low == -FACE][face]);
        !there.any(|r| r.bars(a, b))
    }

    /// From a rectangle on a face to a place there.
    fn over(&self, face: usize, from: Box2, p: Xy, in_air: bool) -> f64 {
        let near = nearest_in(p, from);
        if in_air || self.is_open(face, near, p) {
            return apart(near, p);
        }
        let others = around(from).into_iter();
        let open = others.filter(|q| self.is_open(face, *q, p));
        open.map(|q| apart(q, p)).fold(f64::INFINITY, f64::min)
    }

    /// Between two places of one wall, with the height between them.
    fn along(&self, ring: usize, a: (Xy, f64), b: (Xy, f64), height: f64, in_air: bool) -> f64 {
        let ring = &self.rings[ring];
        let flat = if ring.is_filled || in_air && !ring.is_outline {
            apart(a.0, b.0)
        } else {
            ring.run(a.1, b.1)
        };
        flat.hypot(height)
    }

    /// From the copper on a wall to a place on the same one.
    fn off_wall(
        &self,
        (ring, [from, to], [low, high]): (usize, [f64; 2], [f64; 2]),
        p: (Xy, f64),
        z: f64,
        in_air: bool,
    ) -> f64 {
        let height = (low - z).max(z - high).max(0.0);
        if (from..=to).contains(&p.1) {
            return height;
        }
        let count = if in_air {
            ((to - from) / 0.05).ceil()
        } else {
            1.0
        };
        let places = (0..=count as usize).map(|i| from + (to - from) * i as f64 / count);
        places
            .map(|s| self.along(ring, (self.rings[ring].at(s), s), p, height, in_air))
            .fold(f64::INFINITY, f64::min)
    }

    fn to_node(&self, copper: &Copper, node: &Node, in_air: bool) -> f64 {
        let mut least = f64::INFINITY;
        let face = match node.plane {
            Plane::Top => Some(0),
            Plane::Bottom => Some(1),
            Plane::Floor(_) => None,
        };
        for &own in face.iter().flat_map(|f| &copper.faces[*f]) {
            least = least.min(self.over(face.unwrap_or(0), own, node.at, in_air));
        }
        for wall in copper.walls.iter().filter(|w| w.0 == node.ring) {
            least = least.min(self.off_wall(*wall, (node.at, node.along), node.z, in_air));
        }
        least
    }

    fn step(&self, a: &Node, b: &Node, in_air: bool) -> f64 {
        let flat = apart(a.at, b.at);
        let mut least = f64::INFINITY;
        if a.plane == b.plane {
            let is_free = in_air
                || match a.plane {
                    Plane::Top => self.is_open(0, a.at, b.at),
                    Plane::Bottom => self.is_open(1, a.at, b.at),
                    Plane::Floor(_) => true,
                };
            if is_free {
                least = flat;
            }
        }
        if a.ring == b.ring {
            let (from, to) = ((a.at, a.along), (b.at, b.along));
            least = least.min(self.along(a.ring, from, to, a.z - b.z, in_air));
        }
        least
    }

    /// The way with no place on a rim between its ends.
    fn direct(&self, from: &Copper, to: &Copper, in_air: bool) -> f64 {
        let mut least = f64::INFINITY;
        for face in 0..2 {
            for (a, b) in from.faces[face]
                .iter()
                .flat_map(|a| to.faces[face].iter().map(move |b| (a, b)))
            {
                let (dx, dy) = (
                    (a[0] - b[2]).max(b[0] - a[2]),
                    (a[1] - b[3]).max(b[1] - a[3]),
                );
                if in_air {
                    least = least.min(dx.max(0.0).hypot(dy.max(0.0)));
                } else {
                    let places = around(*b).into_iter();
                    least = places
                        .map(|p| self.over(face, *a, p, false))
                        .fold(least, f64::min);
                }
            }
        }
        for &(ring, [s, t], [low, high]) in &to.walls {
            for own in from.walls.iter().filter(|w| w.0 == ring) {
                let count = ((t - s) / 0.05).ceil();
                for i in 0..=count as usize {
                    let at = s + (t - s) * i as f64 / count;
                    let place = (self.rings[ring].at(at), at);
                    for z in [low, high, own.2[0].clamp(low, high)] {
                        least = least.min(self.off_wall(*own, place, z, in_air));
                    }
                }
            }
        }
        least
    }

    fn shortest(&self, from: &Copper, to: &Copper, in_air: bool) -> f64 {
        let mut least = self.direct(from, to, in_air);
        let ahead: Vec<f64> = (self.nodes.iter())
            .map(|n| self.to_node(to, n, in_air))
            .collect();
        let mut cost: Vec<f64> = (self.nodes.iter())
            .map(|n| self.to_node(from, n, in_air))
            .collect();
        let mut open: Vec<usize> = (0..cost.len()).collect();
        while let Some(k) = (0..open.len()).min_by(|a, b| cost[open[*a]].total_cmp(&cost[open[*b]]))
        {
            let i = open.swap_remove(k);
            if cost[i] >= least {
                break;
            }
            least = least.min(cost[i] + ahead[i]);
            for &k in &open {
                let flat = apart(self.nodes[i].at, self.nodes[k].at);
                if cost[i] + flat < cost[k].min(least) {
                    let way = cost[i] + self.step(&self.nodes[i], &self.nodes[k], in_air);
                    cost[k] = cost[k].min(way);
                }
            }
        }
        least
    }
}

fn contour(corners: &[Xy]) -> Contour {
    let points: Vec<Point> = corners
        .iter()
        .map(|[x, y]| Point::from_mm(*x, *y))
        .collect();
    Contour::from_points(&points)
}

fn zone(net: usize, layer: Layer, [x0, y0, x1, y1]: Box2) -> Zone {
    let outline = Contour::rect(Point::from_mm(x0, y0), Point::from_mm(x1, y1));
    Zone {
        net: Some(net),
        fill: vec![Polygon::simple(outline.clone())],
        ..Zone::new(layer, outline)
    }
}

fn row(material: StackMaterial, layer: Option<Layer>, thickness: f64) -> StackEntry {
    StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    }
}

/// A board with an opening or nothing in each cell, and the copper of two nets on faces and in walls.
fn board(dice: &mut Dice) -> (Board, Vec<Ring>, [Copper; 2]) {
    let size = [COLUMNS as f64 * CELL, ROWS as f64 * CELL];
    let core = FACE - HALF;
    let mut board = Board {
        copper_layer_count: 3,
        stackup: vec![
            row(StackMaterial::Copper, Some(TOP), 0.035),
            row(StackMaterial::Dielectric, None, core),
            row(StackMaterial::Copper, Some(INNER), 2.0 * HALF),
            row(StackMaterial::Dielectric, None, core),
            row(StackMaterial::Copper, Some(BOTTOM), 0.035),
        ],
        thickness: mm(2.0 * FACE + 0.07),
        nets: ["L", "N"].map(Net::new).into(),
        ..Board::new(2)
    };
    let edge = vec![[0.0, 0.0], [size[0], 0.0], size, [0.0, size[1]]];
    board.outlines = vec![contour(&edge)];
    let mut rings = vec![Ring {
        is_outline: true,
        ..Ring::new(edge, -FACE, FACE)
    }];
    let mut copper: [Copper; 2] = Default::default();
    // The cells that the nets have something in. Both can show in one wall.
    let cells = COLUMNS * ROWS;
    let own: Vec<[usize; 2]> = (0..2)
        .map(|_| [dice.pick(cells), dice.pick(cells)])
        .collect();
    for cell in 0..cells {
        let (column, line) = (cell % COLUMNS, cell / COLUMNS);
        let middle = [(column as f64 + 0.5) * CELL, (line as f64 + 0.5) * CELL];
        let nets: Vec<usize> = (0..2).filter(|n| own[*n].contains(&cell)).collect();
        let kind = dice.pick(10);
        let radius = rounded(dice.roll(0.5, 1.7));
        let ring = match kind {
            0..=3 => {
                let count = 3 + dice.pick(4);
                let turn = dice.roll(0.0, TAU);
                let corner = |i: usize| {
                    let (sin, cos) = (turn + TAU * i as f64 / count as f64).sin_cos();
                    [middle[0] + radius * cos, middle[1] + radius * sin].map(rounded)
                };
                let corners: Vec<Xy> = (0..count).map(corner).collect();
                board.cutouts.push(contour(&corners));
                Some(Ring::new(corners, -FACE, FACE))
            }
            4 | 5 => {
                let half = rounded(dice.roll(0.1, 0.4));
                let [x, y] = middle;
                let corners = vec![
                    [x - half, y - 1.8],
                    [x + half, y - 1.8],
                    [x + half, y + 1.8],
                    [x - half, y + 1.8],
                ];
                board.cutouts.push(contour(&corners));
                Some(Ring::new(corners, -FACE, FACE))
            }
            6 | 7 => {
                let is_top = dice.pick(2) == 0;
                board.holes.push(Hole {
                    position: Point::from_mm(middle[0], middle[1]),
                    drill: Drill {
                        diameter: mm(2.0 * radius),
                        ..Drill::default()
                    },
                    span: Some(LayerSpan {
                        from: if is_top { TOP } else { INNER },
                        to: if is_top { INNER } else { BOTTOM },
                    }),
                    ..Hole::default()
                });
                let corner = |i: i32| {
                    let (sin, cos) = (TAU * f64::from(i) / 180.0).sin_cos();
                    [middle[0] + radius * cos, middle[1] + radius * sin]
                };
                let corners = (0..180).map(corner).collect();
                let (low, high) = if is_top { (-HALF, FACE) } else { (-FACE, HALF) };
                Some(Ring::new(corners, low, high))
            }
            _ => None,
        };
        let number = rings.len();
        let has_ring = ring.is_some();
        rings.extend(ring);
        for net in nets {
            // The two halves of a cell, so that the nets do not touch.
            let side = [-1.0, 1.0][net];
            let (from, to) = (rounded(dice.roll(0.15, 0.6)), rounded(dice.roll(0.7, 1.9)));
            let wide = rounded(dice.roll(0.2, 1.8));
            let (x0, x1) = (middle[0] + side * from, middle[0] + side * to);
            let area = [
                rounded(x0.min(x1)),
                rounded(middle[1] - wide),
                rounded(x0.max(x1)),
                rounded(middle[1] + wide * 0.7),
            ];
            if has_ring {
                let on = rings[number].within(area);
                copper[net]
                    .walls
                    .extend(on.into_iter().map(|part| (number, part, [-HALF, HALF])));
                board.zones.push(zone(net, INNER, area));
            } else if line == 0 && kind == 8 {
                // At the edge of the board, inside or plated.
                let (low, high) = (area[0], area[2]);
                if dice.pick(2) == 0 {
                    board.zones.push(zone(net, INNER, [low, 0.0, high, 1.0]));
                    copper[net].walls.push((0, [low, high], [-HALF, HALF]));
                } else {
                    board.plated_edges.push(PlatedEdge {
                        contour: EdgeContour::Outline(0),
                        part: Some([Point::from_mm(low, 0.0), Point::from_mm(high, 0.0)]),
                        net: Some(net),
                        span: LayerSpan::THROUGH,
                        thickness: Some(mm(PLATING)),
                    });
                    copper[net].walls.push((0, [low, high], [-FACE, FACE]));
                    for face in &mut copper[net].faces {
                        face.push([low, 0.0, high, PLATING]);
                    }
                }
            } else {
                let face = dice.pick(2);
                board.zones.push(zone(net, [TOP, BOTTOM][face], area));
                copper[net].faces[face].push(area);
            }
        }
    }
    (board, rings, copper)
}

/// How much longer the clearance and the creepage that are found are than those by trying, with the latter.
fn compare(seed: u64, step: f64, tolerance: f64) -> [Option<(f64, f64)>; 2] {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ (seed << 20));
    let (board, rings, copper) = board(&mut dice);
    let world = World::new(rings, step);
    let options = SpacingOptions {
        tolerance,
        ..SpacingOptions::default()
    };
    let finder = SpacingFinder::new(&board, &options);
    let found = finder.between(0, 1).unwrap();
    [(found.clearance, true), (found.creepage, false)].map(|(found, in_air)| {
        let tried = world.shortest(&copper[0], &copper[1], in_air);
        let found = found.map_or(f64::INFINITY, |p| p.length);
        (tried.is_finite() || found.is_finite()).then_some((found - tried, tried))
    })
}

/// The same for the creepage where slots, and notches that the board gets between its cells, are bridged.
fn compare_bridged(seed: u64, step: f64) -> Option<(f64, f64)> {
    let mut dice = Dice(0x9E37_79B9_7F4A_7C15 ^ (seed << 20));
    let (mut board, mut rings, copper) = board(&mut dice);
    for ring in &mut rings {
        let [low, high] = [f64::min, f64::max].map(|f| {
            let corners = ring.corners.iter().copied();
            corners
                .reduce(|a, b| [f(a[0], b[0]), f(a[1], b[1])])
                .unwrap()
        });
        // No opening but the upright slots is as long as that and narrow.
        ring.is_filled =
            ring.corners.len() == 4 && high[0] - low[0] < 0.9 && high[1] - low[1] > 3.5;
    }
    let size = [COLUMNS as f64 * CELL, ROWS as f64 * CELL];
    let mut edge = vec![[0.0, 0.0]];
    for i in 1..COLUMNS {
        let (x, deep) = (i as f64 * CELL, dice.roll(0.5, 3.0));
        let notch = [[-0.08, 0.0], [-0.08, deep], [0.08, deep], [0.08, 0.0]];
        edge.extend(notch.map(|p| [x + p[0], p[1]].map(rounded)));
    }
    edge.extend([[size[0], 0.0], size, [0.0, size[1]]]);
    board.outlines = vec![contour(&edge)];
    let options = SpacingOptions {
        tolerance: 2e-4,
        bridged: 1.0,
    };
    let finder = SpacingFinder::new(&board, &options);
    let found = finder.between(0, 1).unwrap().creepage;
    let found = found.map_or(f64::INFINITY, |p| p.length);
    let tried = World::new(rings, step).shortest(&copper[0], &copper[1], false);
    (tried.is_finite() || found.is_finite()).then_some((found - tried, tried))
}

/// That what is found is no longer than by trying, and not shorter by more than `less`.
#[track_caller]
fn check(seed: u64, more: impl IntoIterator<Item = Option<(f64, f64)>>, less: f64) {
    for (more, tried) in more.into_iter().flatten() {
        assert!(
            more <= 5e-4 * tried + 1e-3,
            "{more} longer than {tried} on board {seed}"
        );
        assert!(more >= -less, "{more} shorter than {tried} on board {seed}");
    }
}

/// PV-SPACE-2.3, 3.3, 3.8, 3.9, 3.10
#[test]
fn no_way_by_places_on_the_rims_is_shorter_than_the_one_found() {
    // Round openings have 180 sides here, and as many or more on the board.
    for seed in 1..=6 {
        check(seed, compare(seed, 0.4, 2e-4), 0.1);
    }
}

/// PV-SPACE-3.8
#[test]
fn a_long_way_along_edges_is_the_shortest_one() {
    check(7008, compare(7008, 0.4, 1e-3), 0.1);
}

/// PV-SPACE-3.8
#[test]
fn of_two_ways_of_nearly_the_same_length_the_shorter_one_is_found() {
    for seed in [8253, 8579] {
        check(seed, compare(seed, 0.4, 2e-4), 0.1);
    }
}

/// PV-SPACE-3.6, 3.9: copper in the walls of two openings, or of one and an edge, with narrow ones between. The corners of wide
/// openings are bridged too, which the ways tried here leave out.
#[test]
fn narrow_openings_are_crossed_at_any_height_on_the_way_between_others() {
    check(5, [compare_bridged(5, 0.4)], 0.1);
}

/// PV-SPACE-3.6, 3.9
#[test]
fn narrow_openings_are_crossed_on_the_way_over_the_whole_board() {
    check(45, [compare_bridged(45, 0.4)], 0.1);
}

/// PV-SPACE-3.6, 3.9
#[test]
fn a_wall_is_one_below_and_above_where_another_opening_ends() {
    check(111, [compare_bridged(111, 0.4)], 0.1);
}
