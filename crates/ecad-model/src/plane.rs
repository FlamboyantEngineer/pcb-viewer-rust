//! The copper of negative planes: the layers that store what is taken away.

use std::collections::HashMap;

use crate::board::{Board, Drill, Zone};
use crate::geometry::{BBox, Contour, Point};
use crate::layer::Layer;
use crate::outline::point_in_polygon;

/// Radial clearance of an antipad on a negative plane beyond the hole's edge where
/// [`Board::plane_clearance`] has none: Altium's default power-plane clearance (20 mil).
pub const PLANE_CLEARANCE: i64 = 508_000;

/// Whether `layer` is a negative plane layer (CONTRACT D6): any copper layer listed in
/// `Board.negative_planes`. The 2D drawing and the 3D scene both use this rule.
pub fn is_negative_plane(board: &Board, layer: Layer) -> bool {
    layer.is_copper() && board.negative_planes.contains(&layer)
}

/// Whether `zone` is meant to be copper that the board has no fill for, so that its copper is unknown. A zone on a
/// negative plane needs none.
pub fn lacks_fill(board: &Board, zone: &Zone) -> bool {
    zone.is_copper() && zone.fill.is_empty() && !is_negative_plane(board, zone.layer)
}

/// The plane and its voids on a negative plane layer (CONTRACT D6), computed once for
/// every view so they cannot drift apart. The copper of the layer is the plane area minus
/// everything stored on the layer (tracks, graphics, texts, which each view outlines with
/// its own tessellation) minus [`NegativePlane::antipads`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NegativePlane {
    /// Indices into `Board.zones` of the zones (not keep-outs) on the layer whose outlines
    /// make up the plane, in board order. Empty: the plane is the board area.
    pub zones: Vec<usize>,
    /// Areas removed from the plane, in board coordinates: around the drill of every
    /// drilled pad and every via whose span contains the layer and that is not connected to
    /// the plane. Each is the hole grown radially by [`Board::plane_clearance`], or else by
    /// [`PLANE_CLEARANCE`] (slots grow both ways). Free holes (`Board.holes`, which only the
    /// Gerber reader fills) get none: a Gerber plane image already holds its own antipads and
    /// thermal reliefs.
    pub antipads: Vec<Contour>,
}

/// The plane and antipads of `layer`, or `None` when it is not a negative plane
/// ([`is_negative_plane`]).
///
/// A pad or via is connected to the plane (and gets no antipad) when it has a net and that
/// net is the net of the winning plane zone at its position (see [`plane_zone_beats`]).
/// Everything else is isolated: items with no net, items outside every zone, and every
/// item when the plane has no zone (a board-area plane has no net). Free holes get no
/// antipad (see [`NegativePlane::antipads`]); the hole itself is still drilled.
pub fn negative_plane(board: &Board, layer: Layer) -> Option<NegativePlane> {
    if !is_negative_plane(board, layer) {
        return None;
    }
    let mut zones = PlaneZones::new(board, layer);
    let mut connected = |net: Option<usize>, at: Point| {
        net.is_some() && net == zones.at(at).and_then(|i| board.zones[i].net)
    };
    let clearance = board.plane_clearance.unwrap_or(PLANE_CLEARANCE).max(0);
    let around = clearance.saturating_mul(2);
    let grown = |d: Drill| Drill {
        diameter: d.diameter.saturating_add(around),
        slot_length: d.slot_length.map(|l| l.saturating_add(around)),
        ..d
    };
    let mut antipads = Vec::new();
    for p in &board.pads {
        let Some(d) = p.drill.filter(|d| d.diameter > 0) else {
            continue;
        };
        if p.copper.is_some_and(|c| c.contains(layer))
            && !connected(p.net, d.center(p.position, p.rotation))
        {
            antipads.push(grown(d).contour(p.position, p.rotation));
        }
    }
    for v in board.vias.iter().filter(|v| v.span.contains(layer)) {
        if !connected(v.net, v.position) {
            let r = (v.drill / 2).saturating_add(clearance);
            antipads.push(Contour::circle(v.position, r));
        }
    }
    let zones = zones.indices;
    Some(NegativePlane { zones, antipads })
}

/// The zones that make up a negative plane, to find whose copper is at a point.
pub(crate) struct PlaneZones<'a> {
    board: &'a Board,
    /// Indices into `Board.zones`, in board order.
    indices: Vec<usize>,
    /// Each zone's outline, then its holes: a point in a hole is not in the zone (KP18).
    rings: Vec<(BBox, Vec<Vec<Point>>)>,
    /// Many vias can lie in one split. A pair of zones is compared only once.
    winners: HashMap<(usize, usize), usize>,
}

impl<'a> PlaneZones<'a> {
    pub(crate) fn new(board: &'a Board, layer: Layer) -> Self {
        let zones = board.zones.iter().enumerate();
        let indices: Vec<usize> = zones
            .filter(|(_, z)| z.layer == layer && z.keepout.is_none())
            .map(|(i, _)| i)
            .collect();
        let rings = indices.iter().map(|&i| {
            let rings = flat_area(&board.zones[i]);
            let outline = rings.first().into_iter().flatten();
            (outline.copied().collect(), rings)
        });
        Self {
            board,
            rings: rings.collect(),
            indices,
            winners: HashMap::new(),
        }
    }

    /// The zones, by index into the board.
    pub(crate) fn indices(&self) -> &[usize] {
        &self.indices
    }

    /// The box of each zone's outline, and the rings of [`zone_area`].
    pub(crate) fn rings(&self) -> impl Iterator<Item = &(BBox, Vec<Vec<Point>>)> {
        self.rings.iter()
    }

    /// The zone that wins at a point (see [`plane_zone_beats`]).
    pub(crate) fn at(&mut self, p: Point) -> Option<usize> {
        // The cheap box test first: most zones are far from the hole.
        let zones = self.indices.iter().zip(&self.rings);
        let there = zones.filter(|(_, (bounds, rings))| bounds.contains(p) && in_area(p, rings));
        let there: Vec<usize> = there.map(|(&i, _)| i).collect();
        self.winner(there)
    }

    /// The zone that wins over the others, which are in board order.
    pub(crate) fn winner(&mut self, zones: impl IntoIterator<Item = usize>) -> Option<usize> {
        let (board, winners) = (self.board, &mut self.winners);
        zones.into_iter().reduce(|i, j| {
            *winners
                .entry((i, j))
                .or_insert_with(|| if plane_zone_beats(board, j, i) { j } else { i })
        })
    }
}

/// The rings of a plane zone's area: its outline, then its holes (KP18), which are not
/// part of the plane. Every view draws a [`NegativePlane`] zone from these rings by the rule
/// of `ecad_draw::tess::resolve_fill` (the inside of the outline by non-zero winding, less the
/// inside of every hole), and [`negative_plane`] finds the plane net at a point with the same rule.
pub fn zone_area(zone: &Zone) -> impl Iterator<Item = &Contour> {
    std::iter::once(&zone.outline).chain(&zone.holes)
}

/// Whether `p` is inside a ring by the rule every fill is drawn by: in it by the even-odd
/// rule (which also settles points on the edge), or where it winds more than once.
fn in_outline(p: Point, ring: &[Point]) -> bool {
    if point_in_polygon(p, ring) {
        return true;
    }
    let mut turns = 0i64;
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        if (a.y > p.y) != (b.y > p.y) {
            let t = (p.y as f64 - a.y as f64) / (b.y as f64 - a.y as f64);
            if (p.x as f64) < a.x as f64 + t * (b.x as f64 - a.x as f64) {
                turns += if b.y > a.y { 1 } else { -1 };
            }
        }
    }
    turns != 0
}

/// Whether `p` is inside the outline, the first of the rings, and in no hole, the others.
fn in_area(p: Point, rings: &[Vec<Point>]) -> bool {
    rings.split_first().is_some_and(|(outline, holes)| {
        in_outline(p, outline) && !holes.iter().any(|h| in_outline(p, h))
    })
}

/// The rings of [`zone_area`] as points.
fn flat_area(zone: &Zone) -> Vec<Vec<Point>> {
    zone_area(zone)
        .map(|c| c.flatten(PLANE_TOLERANCE))
        .collect()
}

/// Chord tolerance for the zone outlines used to find the plane net at a point, nanometres.
const PLANE_TOLERANCE: f64 = 1_000.0;

/// Whether plane zone `j` wins over plane zone `i` on a negative plane.
/// Higher priority wins. Altium split-plane islands can have the same priority as
/// their host and occur in either order. A strictly nested island owns its copper.
/// Keep the later zone for other ties, including partial overlaps.
pub fn plane_zone_beats(board: &Board, j: usize, i: usize) -> bool {
    let zones = &board.zones;
    if zones[j].priority != zones[i].priority || i == j {
        return zones[j].priority > zones[i].priority;
    }
    // Only an earlier island can overturn the file-order fallback.
    let earlier = &zones[j.min(i)];
    let later = &zones[j.max(i)];
    let a = earlier.outline.bbox();
    let b = later.outline.bbox();
    if a.is_empty()
        || a.min.x <= b.min.x
        || a.min.y <= b.min.y
        || a.max.x >= b.max.x
        || a.max.y >= b.max.y
    {
        return j > i;
    }
    // Crossing or touching any boundary rules out a split.
    if lies_within(&flat_area(earlier), &flat_area(later)) {
        j < i
    } else {
        j > i
    }
}

/// Whether the area of `island`, an outline and its holes, lies in that of `host` without touching its edge.
fn lies_within(island: &[Vec<Point>], host: &[Vec<Point>]) -> bool {
    let corner = |ring: &Vec<Point>| ring.first().copied();
    let edges = |ring: &[Point]| -> Vec<[Point; 2]> {
        let next = ring.iter().cycle().skip(1);
        ring.iter().zip(next).map(|(&a, &b)| [a, b]).collect()
    };
    let around: Vec<[Point; 2]> = host.iter().flat_map(|r| edges(r)).collect();
    island.first().and_then(corner).is_some_and(|p| in_area(p, host))
        // A hole of the host in the island is board that the island covers and the host does not.
        && !host.iter().skip(1).filter_map(corner).any(|p| in_area(p, island))
        && !island.iter().flat_map(|r| edges(r)).any(|e| around.iter().any(|f| edges_meet(e, *f)))
}

/// Whether two edges have a point in common.
fn edges_meet([a, b]: [Point; 2], [c, d]: [Point; 2]) -> bool {
    let apart = |a: i64, b: i64, c: i64, d: i64| a.max(b) < c.min(d) || c.max(d) < a.min(b);
    if apart(a.x, b.x, c.x, d.x) || apart(a.y, b.y, c.y, d.y) {
        return false;
    }
    let side = |p: Point, q: Point, r: Point| {
        let (px, py) = (i128::from(p.x), i128::from(p.y));
        let (qx, qy) = (i128::from(q.x) - px, i128::from(q.y) - py);
        (qx * (i128::from(r.y) - py) - qy * (i128::from(r.x) - px)).signum()
    };
    // Their boxes meet, so edges on one line meet too.
    side(a, b, c) * side(a, b, d) <= 0 && side(c, d, a) * side(c, d, b) <= 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::KeepOut;
    use crate::geometry::Polygon;

    fn square(x: i64, y: i64, size: i64) -> Vec<Point> {
        [(0, 0), (size, 0), (size, size), (0, size)]
            .map(|(dx, dy)| Point::new(x + dx, y + dy))
            .to_vec()
    }

    #[test]
    fn a_zone_lacks_a_fill_only_where_it_should_have_one() {
        let board = Board {
            negative_planes: vec![Layer::Copper(1)],
            ..Board::default()
        };
        let zone = |layer| Zone::new(layer, Contour::rect(Point::ZERO, Point::new(9, 9)));
        assert!(lacks_fill(&board, &zone(Layer::TOP_COPPER)));
        assert!(!lacks_fill(&board, &zone(Layer::Copper(1))), "a plane");
        assert!(!lacks_fill(&board, &zone(Layer::BoardOutline)), "no copper");
        let filled = Zone {
            fill: vec![Polygon::default()],
            ..zone(Layer::TOP_COPPER)
        };
        assert!(!lacks_fill(&board, &filled));
        let keepout = Zone {
            keepout: Some(KeepOut::ALL),
            ..zone(Layer::TOP_COPPER)
        };
        assert!(!lacks_fill(&board, &keepout));
    }

    #[test]
    fn an_island_lies_strictly_in_its_host() {
        let host = [square(0, 0, 100), square(40, 40, 20)];
        assert!(lies_within(&[square(10, 10, 20)], &host));
        let beside = square(200, 200, 20);
        let touching = square(0, 10, 20);
        let in_the_hole = square(45, 45, 5);
        let around_the_hole = square(30, 30, 40);
        let over_the_edge = square(90, 90, 20);
        for ring in [
            beside,
            touching,
            in_the_hole,
            around_the_hole,
            over_the_edge,
        ] {
            assert!(!lies_within(std::slice::from_ref(&ring), &host), "{ring:?}");
        }
        // The island leaves the hole of its host open.
        assert!(lies_within(
            &[square(30, 30, 40), square(35, 35, 30)],
            &host
        ));
    }
}
