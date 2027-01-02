//! Copper on the edge of a board: where it is, and how a drawing shows it.

use std::borrow::Cow;

use ecad_model::Board;
use ecad_model::board::{EdgeContour, NetId, PlatedEdge};
use ecad_model::geometry::{Contour, Coord, Point};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::outline::DEFAULT_TOLERANCE;
use ecad_model::plane2d::{Xy, along, distance, less, ring_area, ring_part};

use super::{BoardColors, ByLayer, board_area, fill_layer, kind_of, regions};
use crate::lettering::Fonts;
use crate::{Bounds, DrawLayer, Item, LayerKind, Owner, Prim, Pt, item_hit, len};

/// Key of the layer of plated edges.
pub const EDGE_PLATING_KEY: &str = "edge_plating";

/// Chords of a contour stay this close to it, nanometres.
const CHORD: f64 = 5_000.0;
/// How far inside the edge copper is looked for, millimetres: more than a tool rounds the edge of a zone by, and less
/// than any clearance from the edge.
const INSET: f64 = 0.05;
/// Usual maximum distance between places where copper is looked for, millimetres.
const STEP: f64 = 0.25;
/// Budget for probes along a contour, besides one per chord. Even an implausibly long
/// board must not turn a few coordinates into trillions of point tests.
const PROBES: f64 = 1_000_000.0;
/// How well the end of a plated part is found, millimetres.
const PRECISION: f64 = 0.001;
/// Shortest plated part that copper at the edge stands for, millimetres. Shorter ones are ends of tracks.
const SHORTEST: f64 = 0.5;
/// Least width of a plated edge in a drawing, millimetres. True to scale it would not be seen.
const PEN: f32 = 0.2;

/// How the place of the copper on the edges of a board is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatingPlace {
    /// The source says which edges are plated, or has none that are.
    Stated,
    /// The source says only that edges are plated. They are those that copper reaches on both sides of the board.
    CopperAtEdge,
    /// The source says only that edges are plated, and no copper reaches one on both sides: the whole outline.
    Outline,
}

/// The plated edges of a board, see [`edge_plating`].
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePlating<'a> {
    /// The edges, those of [`Board::plated_edges`] where the source gives them.
    pub edges: Cow<'a, [PlatedEdge]>,
    /// How their place is known.
    pub place: PlatingPlace,
}

/// The plated edges to show for a board.
///
/// A file that says only that the edge is plated (`BuildOptions::edge_plating`) leaves the place to the copper: a
/// fabricator plates an edge where copper of one net runs up to it on the top and on the bottom. Pads do not count, as
/// those of an edge connector end there too. Without such copper it is the whole outline.
///
/// That is an estimate for pictures. [`Board::plated_edges`] keeps only what a source states.
pub fn edge_plating(board: &Board) -> EdgePlating<'_> {
    resolve(board, None)
}

fn resolve<'a>(board: &'a Board, layers: Option<&[DrawLayer]>) -> EdgePlating<'a> {
    let stated = EdgePlating {
        edges: Cow::Borrowed(&board.plated_edges),
        place: PlatingPlace::Stated,
    };
    if !board.build.edge_plating || !board.plated_edges.is_empty() || board.outlines.is_empty() {
        return stated;
    }
    // A board drawing already has the clipped artwork. A standalone estimate
    // (for instance, in 3D) needs just the two outer layers.
    let found = match layers {
        Some(layers) => copper_at_edges(board, layers),
        None => copper_at_edges(board, &outer_layers(board)),
    };
    if !found.is_empty() {
        return EdgePlating {
            edges: Cow::Owned(found),
            place: PlatingPlace::CopperAtEdge,
        };
    }
    let outlines = 0..board.outlines.len();
    EdgePlating {
        edges: outlines
            .map(|i| plated(EdgeContour::Outline(i), None, None))
            .collect(),
        place: PlatingPlace::Outline,
    }
}

fn plated(contour: EdgeContour, part: Option<[Point; 2]>, net: Option<NetId>) -> PlatedEdge {
    PlatedEdge {
        contour,
        part,
        net,
        span: LayerSpan::THROUGH,
        thickness: None,
    }
}

/// The corners of a contour, millimetres, without repeated ones.
fn corners(contour: &Contour) -> Vec<Xy> {
    let mut ring: Vec<Xy> = (contour.flatten(CHORD).into_iter())
        .map(|p| [p.x as f64 / 1e6, p.y as f64 / 1e6])
        .collect();
    ring.dedup();
    if ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    ring
}

fn narrow(p: Xy) -> Pt {
    p.map(|v| v as f32)
}

fn outer_layers(board: &Board) -> [DrawLayer; 2] {
    let (area, by_layer) = (board_area(board), ByLayer::new(board));
    [Side::Top, Side::Bottom].map(|side| {
        let layer = Layer::outer_copper(side);
        let color = BoardColors::kicad().layer(board, layer, side);
        let mut drawn = DrawLayer::new(layer.key(), "", kind_of(layer), color, true);
        drawn.layer = Some(layer);
        fill_layer(
            &mut drawn,
            board,
            &by_layer,
            layer,
            &area,
            &Fonts::default(),
        );
        regions::clip(board, layer, &mut drawn);
        drawn
    })
}

/// The parts of all contours that copper of one net reaches on both sides.
fn copper_at_edges(board: &Board, layers: &[DrawLayer]) -> Vec<PlatedEdge> {
    let outlines = board.outlines.iter().enumerate();
    let cutouts = board.cutouts.iter().enumerate();
    let contours: Vec<_> = outlines
        .map(|(i, c)| (EdgeContour::Outline(i), corners(c)))
        .chain(cutouts.map(|(i, c)| (EdgeContour::Cutout(i), corners(c))))
        .filter(|(_, ring)| ring.len() > 2)
        .collect();
    let edges: Vec<Bounds> = contours
        .iter()
        .flat_map(|(_, ring)| ring.iter().zip(ring.iter().cycle().skip(1)))
        .map(|(a, b)| Bounds::of([narrow(*a), narrow(*b)]).expand(2.0 * INSET as f32))
        .collect();
    let sides = [Layer::TOP_COPPER, Layer::BOTTOM_COPPER].map(|layer| {
        let drawn = layers.iter().find(|l| l.layer == Some(layer));
        let items = drawn.into_iter().flat_map(|l| &l.items);
        let near = |bounds: &Bounds| edges.iter().any(|e| e.intersects(bounds));
        let copper = items
            .filter(|i| is_run_of_copper(i))
            .map(|i| (i.bounds(), i));
        Foil(copper.filter(|(bounds, _)| near(bounds)).collect())
    });
    if sides.iter().any(|foil| foil.0.is_empty()) {
        return Vec::new();
    }
    contours
        .iter()
        .flat_map(|(contour, ring)| Walk::new(*contour, ring, &sides).parts())
        .collect()
}

/// Whether an item of a copper layer is copper, or takes it away, and is neither a land nor a text.
fn is_run_of_copper(item: &Item) -> bool {
    !item.keepout
        && !item.lettering
        && !matches!(item.owner, Some(Owner::Pad(_) | Owner::Via(_)))
        && !matches!(item.prim, Prim::Text { .. } | Prim::Image { .. })
}

/// Copper at a place, with the net that it has.
#[derive(Clone, Copy, PartialEq)]
struct Copper(Option<NetId>);

/// The copper of an outer layer near the edges.
struct Foil<'a>(Vec<(Bounds, &'a Item)>);

impl Foil<'_> {
    fn copper_at(&self, p: Pt) -> Option<Copper> {
        let mut hit = (self.0.iter().rev())
            .filter(|(bounds, item)| bounds.contains(p) && item_hit(item, p, 0.0));
        let (_, top) = hit.next()?;
        (!top.clear).then_some(Copper(top.net))
    }
}

/// A way around a contour.
struct Walk<'a> {
    contour: EdgeContour,
    ring: &'a [Xy],
    /// The distance from the start to each corner, and last to the start again.
    reached: Vec<f64>,
    /// 1 when the board is to the left of the way, -1 when it is to the right.
    inside: f64,
    sides: &'a [Foil<'a>; 2],
}

impl<'a> Walk<'a> {
    fn new(contour: EdgeContour, ring: &'a [Xy], sides: &'a [Foil<'a>; 2]) -> Self {
        let mut reached = vec![0.0];
        let mut way = 0.0;
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            way += distance(*a, *b);
            reached.push(way);
        }
        let is_left = (ring_area(ring) > 0.0) == matches!(contour, EdgeContour::Outline(_));
        Self {
            contour,
            ring,
            reached,
            inside: if is_left { 1.0 } else { -1.0 },
            sides,
        }
    }

    fn length(&self) -> f64 {
        self.reached.last().copied().unwrap_or_default()
    }

    /// The point at a distance from the start, and the direction there.
    fn at(&self, way: f64) -> (Xy, Xy) {
        let way = way.rem_euclid(self.length());
        let after = self.reached.partition_point(|r| *r <= way);
        let i = after.saturating_sub(1).min(self.ring.len() - 1);
        let (a, b) = (self.ring[i], self.ring[(i + 1) % self.ring.len()]);
        let size = distance(a, b);
        let direction = less(b, a).map(|v| v / size);
        (along(a, direction, way - self.reached[i]), direction)
    }

    /// The copper of one net on both sides of the board.
    fn found(&self, way: f64) -> Option<Copper> {
        let (p, [dx, dy]) = self.at(way);
        let p = narrow(along(p, [-dy, dx], self.inside * INSET));
        let [top, bottom] = self.sides;
        match (top.copper_at(p)?.0, bottom.copper_at(p)?.0) {
            (Some(a), Some(b)) if a != b => None,
            (a, b) => Some(Copper(a.or(b))),
        }
    }

    /// Where what is found changes between two places with different copper.
    fn change(&self, mut from: f64, mut to: f64, start: Option<Copper>) -> f64 {
        while to - from > PRECISION {
            let middle = from.midpoint(to);
            if middle <= from || middle >= to {
                break;
            }
            if self.found(middle) == start {
                from = middle;
            } else {
                to = middle;
            }
        }
        from.midpoint(to)
    }

    fn parts(&self) -> Vec<PlatedEdge> {
        let length = self.length();
        if length < SHORTEST {
            return Vec::new();
        }
        let spacing = STEP.max(length / PROBES);
        let places = self.reached.array_windows::<2>().flat_map(|&[from, to]| {
            let count = ((to - from) / spacing).ceil().max(1.0);
            let step = (to - from) / count;
            (0..count as usize).map(move |k| from + (k as f64 + 0.5) * step)
        });
        let mut probes = places.map(|way| (way, self.found(way)));
        let Some((first, copper)) = probes.next() else {
            return Vec::new();
        };
        // Each change, with what follows it. The last one before the start goes on over the start.
        let mut changes = Vec::new();
        let mut previous = (first, copper);
        for (way, next) in probes.chain([(first + length, copper)]) {
            if previous.1 != next {
                changes.push((self.change(previous.0, way, previous.1), next));
            }
            previous = (way, next);
        }
        if changes.is_empty() {
            return copper
                .map(|copper| plated(self.contour, None, copper.0))
                .into_iter()
                .collect();
        }
        let after = changes.iter().cycle().skip(1);
        let parts = changes.iter().zip(after).filter_map(|(from, to)| {
            let Copper(net) = from.1?;
            let size = (to.0 - from.0).rem_euclid(length);
            let ends = [from.0, to.0].map(|way| {
                let [x, y] = self.at(way).0;
                Point::new((x * 1e6).round() as Coord, (y * 1e6).round() as Coord)
            });
            (size >= SHORTEST).then(|| plated(self.contour, Some(ends), net))
        });
        parts.collect()
    }
}

/// The plated edges of `board` as lines along its contours, `None` without one that has a place.
pub(super) fn layer(
    board: &Board,
    colors: &BoardColors,
    layers: &[DrawLayer],
) -> Option<DrawLayer> {
    let plating = resolve(board, Some(layers));
    let name = match plating.place {
        PlatingPlace::Stated => "Edge plating",
        PlatingPlace::CopperAtEdge | PlatingPlace::Outline => "Edge plating (estimated)",
    };
    let mut layer = DrawLayer::new(
        EDGE_PLATING_KEY,
        name,
        LayerKind::Outline,
        colors.edge_plating,
        true,
    );
    let lines = plating.edges.iter();
    layer.items = lines.filter_map(|edge| line(board, edge)).collect();
    (!layer.items.is_empty()).then_some(layer)
}

fn line(board: &Board, edge: &PlatedEdge) -> Option<Item> {
    let contour = edge.contour.get(board)?;
    let ring = corners(contour);
    let path = match edge.part {
        None if ring.len() > 2 => ring,
        None => return None,
        Some(ends) => {
            let ends = ends.map(|p| [p.x as f64 / 1e6, p.y as f64 / 1e6]);
            let tolerance = (DEFAULT_TOLERANCE as f64 + CHORD) / 1e6;
            ring_part(&ring, ends, tolerance).ok()?
        }
    };
    let thickness = edge.thickness.or(board.plating.edge).map_or(0.0, len);
    let stroke = Prim::Stroke {
        points: path.into_iter().map(narrow).collect(),
        width: thickness.max(PEN),
        closed: edge.part.is_none(),
    };
    Some(Item::new(stroke).net(edge.net))
}
