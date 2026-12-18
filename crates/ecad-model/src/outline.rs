//! Turns loose board-edge drawings into closed outlines and cut-outs.
//!
//! Both KiCad (`Edge.Cuts`) and Altium (mechanical outline layers) let users draw the board edge
//! as separate lines and arcs. [`assemble`] chains them end to end into closed [`Contour`]s and
//! sorts them into outer outlines and internal cut-outs by nesting depth.
//!
//! Nesting rule: a contour inside an even number of other contours (0, 2, …) is an outline,
//! inside an odd number a cut-out. So a board drawn inside a cut-out of a panel frame (depth 2)
//! is an outline again: solid board inside the hole. [`board_regions`] pairs each outline with
//! the cut-outs directly inside it and names the cut-out an island sits in, so a consumer can
//! build the board area as the union over outlines of `outline − its own cut-outs`.

use std::collections::HashMap;

use crate::geometry::{BBox, Contour, Coord, PathSegment, Point, Polygon, Shape, flatten_arc_into};

/// The chaining tolerance readers use for board-edge drawings: 10 µm, measured as a Euclidean
/// distance between end points (KiCad's own default epsilon).
pub const DEFAULT_TOLERANCE: Coord = 10_000;

/// Closed outlines and cut-outs built from edge drawings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outlines {
    /// Outer board edges (even nesting depth, including islands inside cut-outs).
    pub outlines: Vec<Contour>,
    /// Holes in the board (odd nesting depth).
    pub cutouts: Vec<Contour>,
    /// Number of drawings (edges) that could not be joined into a closed loop, including the
    /// edges of loops dropped because they enclose no area. Zero when everything closed.
    pub open_segments: usize,
    /// Number of separate open chains those drawings form. A reader reports one diagnostic
    /// when `open_segments > 0`, quoting both counts.
    pub open_chains: usize,
}

#[derive(Clone, Copy, PartialEq)]
struct Edge {
    start: Point,
    end: Point,
    /// `Some((center, sweep))` for arcs drawn from `start` to `end`.
    arc: Option<(Point, f64)>,
}

impl Edge {
    fn line(start: Point, end: Point) -> Edge {
        Edge {
            start,
            end,
            arc: None,
        }
    }

    fn reversed(self) -> Edge {
        Edge {
            start: self.end,
            end: self.start,
            arc: self.arc.map(|(c, s)| (c, -s)),
        }
    }

    fn segment(self) -> PathSegment {
        match self.arc {
            Some((center, sweep)) => PathSegment::Arc {
                center,
                to: self.end,
                sweep,
            },
            None => PathSegment::Line { to: self.end },
        }
    }

    /// The same drawing, regardless of direction.
    fn same_as(&self, other: &Edge) -> bool {
        *self == *other || *self == other.reversed()
    }
}

fn arc_end_points(center: Point, radius: Coord, start_angle: f64, sweep: f64) -> (Point, Point) {
    let at = |deg: f64| {
        let (s, c) = deg.to_radians().sin_cos();
        Point::from_f64(
            center.x as f64 + radius as f64 * c,
            center.y as f64 + radius as f64 * s,
        )
    };
    (at(start_angle), at(start_angle + sweep))
}

/// End points of every edge, bucketed on a grid of the tolerance so that a lookup only looks
/// at the 3 × 3 cells around a point.
struct EndIndex {
    cell: Coord,
    buckets: HashMap<(Coord, Coord), Vec<usize>>,
}

impl EndIndex {
    fn new(edges: &[Edge], tolerance: Coord) -> Self {
        let mut index = EndIndex {
            cell: tolerance.max(1),
            buckets: HashMap::with_capacity(edges.len() * 2),
        };
        for (i, e) in edges.iter().enumerate() {
            let a = index.key(e.start);
            index.buckets.entry(a).or_default().push(i);
            let b = index.key(e.end);
            if b != a {
                index.buckets.entry(b).or_default().push(i);
            }
        }
        index
    }

    fn key(&self, p: Point) -> (Coord, Coord) {
        (p.x.div_euclid(self.cell), p.y.div_euclid(self.cell))
    }

    /// The unused edge with an end point nearest to `at` within `tolerance`, oriented to start
    /// there. Ties go to the lower index, so the result does not depend on hashing.
    fn nearest(
        &self,
        edges: &[Edge],
        used: &[bool],
        at: Point,
        tolerance: Coord,
    ) -> Option<(usize, Edge)> {
        let (kx, ky) = self.key(at);
        let tol = tolerance as f64;
        let mut best: Option<(f64, usize, Edge)> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                let Some(list) = self.buckets.get(&(kx + dx, ky + dy)) else {
                    continue;
                };
                for &i in list {
                    if used[i] {
                        continue;
                    }
                    let e = edges[i];
                    for (d, oriented) in [
                        (e.start.distance(at), e),
                        (e.end.distance(at), e.reversed()),
                    ] {
                        let better = best
                            .is_none_or(|(bd, bi, _)| d.total_cmp(&bd).then(i.cmp(&bi)).is_lt());
                        if d <= tol && better {
                            best = Some((d, i, oriented));
                        }
                    }
                }
            }
        }
        best.map(|(_, i, e)| (i, e))
    }

    /// Edges with an end point in the 3 × 3 cells around `at`.
    fn around(&self, at: Point) -> impl Iterator<Item = usize> + '_ {
        let (kx, ky) = self.key(at);
        (-1..=1)
            .flat_map(move |dx| (-1..=1).map(move |dy| (kx + dx, ky + dy)))
            .filter_map(|k| self.buckets.get(&k))
            .flatten()
            .copied()
    }

    /// Whether an edge other than `skip` and not in `removed` has an end within `tolerance`
    /// of `at`.
    fn touched(
        &self,
        edges: &[Edge],
        removed: &[bool],
        skip: usize,
        at: Point,
        tolerance: f64,
    ) -> bool {
        self.around(at).any(|j| {
            j != skip
                && !removed[j]
                && (edges[j].start.distance(at) <= tolerance
                    || edges[j].end.distance(at) <= tolerance)
        })
    }

    /// Dead-end edges: repeatedly, an edge with an end that no other remaining edge touches
    /// (a stray stub leaving the outline). They can never be part of a closed loop. An arc
    /// that closes on itself is not a dead end.
    fn dead_ends(&self, edges: &[Edge], tolerance: f64) -> Vec<bool> {
        let mut dead = vec![false; edges.len()];
        let mut stack: Vec<usize> = (0..edges.len()).rev().collect();
        while let Some(i) = stack.pop() {
            let e = edges[i];
            if dead[i] || (e.arc.is_some() && e.start.distance(e.end) <= tolerance) {
                continue;
            }
            if [e.start, e.end]
                .into_iter()
                .all(|p| self.touched(edges, &dead, i, p, tolerance))
            {
                continue;
            }
            dead[i] = true;
            stack.extend(self.around(e.start).chain(self.around(e.end)));
        }
        dead
    }
}

fn ellipse_contour(center: Point, rx: Coord, ry: Coord, rotation: f64) -> Contour {
    let steps = crate::geometry::arc_steps(rx.max(ry) as f64, 360.0, 1000.0).max(8);
    let (rs, rc) = rotation.to_radians().sin_cos();
    let points: Vec<Point> = (0..steps)
        .map(|i| {
            let t = std::f64::consts::TAU * i as f64 / steps as f64;
            let (x, y) = (rx as f64 * t.cos(), ry as f64 * t.sin());
            Point::from_f64(
                center.x as f64 + x * rc - y * rs,
                center.y as f64 + x * rs + y * rc,
            )
        })
        .collect();
    Contour::from_points(&points)
}

/// Chains `shapes` into closed contours and sorts them into outlines and cut-outs.
///
/// End points closer than `tolerance` (Euclidean distance; readers pass
/// [`DEFAULT_TOLERANCE`]) are joined; at a junction the nearest end point wins. A chain closes
/// once it has left its start by more than `tolerance` and comes back within it, so edges
/// shorter than the tolerance (finely tessellated curves) chain normally. Exact duplicate
/// drawings count once. Closed shapes (circles, rectangles, polygons with their holes,
/// ellipses) are taken as they are. Loops that enclose no area are dropped and their edges
/// counted in [`Outlines::open_segments`]. Runs in time linear in the number of edges, apart
/// from the final nesting test, which is quadratic in the number of closed contours only.
pub fn assemble(shapes: &[Shape], tolerance: Coord) -> Outlines {
    let tolerance = tolerance.max(0);
    let mut closed: Vec<Contour> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    let push_line = |edges: &mut Vec<Edge>, a: Point, b: Point| {
        if a != b {
            edges.push(Edge::line(a, b));
        }
    };
    for shape in shapes {
        match shape {
            Shape::Line { start, end } => push_line(&mut edges, *start, *end),
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                if sweep.abs() >= 359.999 {
                    closed.push(Contour::circle(*center, *radius));
                } else if *radius > 0 && *sweep != 0.0 {
                    let (s, e) = arc_end_points(*center, *radius, *start_angle, *sweep);
                    edges.push(Edge {
                        start: s,
                        end: e,
                        arc: Some((*center, *sweep)),
                    });
                }
            }
            Shape::Circle { center, radius } => closed.push(Contour::circle(*center, *radius)),
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => {
                let lo = Point::new(min.x.min(max.x), min.y.min(max.y));
                let hi = Point::new(min.x.max(max.x), min.y.max(max.y));
                closed.push(Contour::rounded_rect(lo, hi, *corner_radius));
            }
            Shape::Polygon(p) => {
                closed.push(p.outline.clone());
                closed.extend(p.holes.iter().cloned());
            }
            Shape::Polyline { points } => {
                for w in points.windows(2) {
                    push_line(&mut edges, w[0], w[1]);
                }
            }
            Shape::Bezier { points } => {
                let pts = flatten_bezier(points, 24);
                for w in pts.windows(2) {
                    push_line(&mut edges, w[0], w[1]);
                }
            }
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation,
            } => closed.push(ellipse_contour(*center, *radius_x, *radius_y, *rotation)),
        }
    }
    let mut open_segments = 0;
    let mut open_chains = 0;
    closed.retain(|c| !is_degenerate(c, tolerance));

    // A drawing repeated exactly (same ends, same arc) counts once.
    let mut seen: HashMap<(Point, Point), Vec<usize>> = HashMap::new();
    let mut unique: Vec<Edge> = Vec::with_capacity(edges.len());
    for e in edges {
        let key = if e.start <= e.end {
            (e.start, e.end)
        } else {
            (e.end, e.start)
        };
        let list = seen.entry(key).or_default();
        if list.iter().any(|&i| unique[i].same_as(&e)) {
            continue;
        }
        list.push(unique.len());
        unique.push(e);
    }
    let edges = unique;

    let index = EndIndex::new(&edges, tolerance);
    let tol = tolerance as f64;
    // Dead-end edges are set aside first, so that a chain never walks into a stray tail at a
    // corner and loses the loop; they are chained (into open chains) after everything else.
    let dead = index.dead_ends(&edges, tol);
    let mut used = dead.clone();
    let rounds = (0..edges.len()).map(|i| (false, i));
    for (release, first) in rounds.clone().chain(rounds.map(|(_, i)| (i == 0, i))) {
        if release {
            // Second round: the dead ends, now that every loop is taken.
            for (u, &d) in used.iter_mut().zip(&dead) {
                *u &= !d;
            }
        }
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut chain = vec![edges[first]];
        let start = edges[first].start;
        let mut cursor = edges[first].end;
        // Whether the chain has been further than the tolerance from its start.
        let mut left = start.distance(cursor) > tol;
        let closed_loop = loop {
            let gap = cursor.distance(start);
            let next = index.nearest(&edges, &used, cursor, tolerance);
            if gap <= tol && left {
                // Back at the start: only go on while that brings the end closer still.
                match next {
                    Some((i, e)) if e.end.distance(start) < gap => {
                        used[i] = true;
                        chain.push(e);
                        cursor = e.end;
                        continue;
                    }
                    _ => break true,
                }
            }
            let Some((i, e)) = next else {
                break gap <= tol && (chain.len() > 1 || chain[0].arc.is_some());
            };
            used[i] = true;
            chain.push(e);
            cursor = e.end;
            left |= start.distance(cursor) > tol;
        };
        if closed_loop {
            let mut segments: Vec<PathSegment> = chain.iter().map(|e| e.segment()).collect();
            // Snap the last vertex onto the start so the loop closes exactly.
            match segments.last_mut() {
                Some(PathSegment::Line { to } | PathSegment::Arc { to, .. }) => *to = start,
                None => {}
            }
            let contour = Contour { start, segments };
            if !is_degenerate(&contour, tolerance) {
                closed.push(contour);
                continue;
            }
        }
        // Also follow the chain backwards from its start, so one open run counts as one chain
        // whichever of its edges came first.
        let mut back = start;
        while let Some((i, e)) = index.nearest(&edges, &used, back, tolerance) {
            used[i] = true;
            chain.push(e);
            back = e.end;
        }
        open_segments += chain.len();
        open_chains += 1;
    }

    dedup_closed(&mut closed, tolerance);
    let mut out = classify(closed);
    out.open_segments = open_segments;
    out.open_chains = open_chains;
    out
}

/// Drops a closed contour that repeats an earlier one (a shape pasted in place, or a rectangle
/// also drawn as four lines): the same bounds within `tolerance` and the same area within the
/// band `tolerance` wide along its bounds.
fn dedup_closed(closed: &mut Vec<Contour>, tolerance: Coord) {
    let tol = tolerance.max(1);
    let mut kept: Vec<(BBox, f64)> = Vec::with_capacity(closed.len());
    closed.retain(|c| {
        let b = c.bbox();
        let area = c.signed_area().abs();
        let slack = 2.0 * tol as f64 * (b.width() + b.height()) as f64;
        let near = |a: Coord, b: Coord| (a - b).abs() <= tol;
        let repeat = kept.iter().any(|(k, ka)| {
            near(k.min.x, b.min.x)
                && near(k.min.y, b.min.y)
                && near(k.max.x, b.max.x)
                && near(k.max.y, b.max.y)
                && (ka - area).abs() <= slack
        });
        if !repeat {
            kept.push((b, area));
        }
        !repeat
    });
}

/// A loop that encloses no area worth a board edge (less than a tolerance square).
fn is_degenerate(contour: &Contour, tolerance: Coord) -> bool {
    let limit = (tolerance as f64).powi(2).max(1.0);
    contour.signed_area().abs() < limit
}

/// Nesting of a set of contours: for each, the index of the smallest contour that contains it
/// (its parent) and its depth. Containment is tested at the contour's first vertex, and only
/// a contour of larger area can contain another, so two coincident contours (a shape drawn
/// twice) do not count as nested in each other.
fn nesting(contours: &[&Contour]) -> Vec<(Option<usize>, usize)> {
    let flat: Vec<(Vec<Point>, BBox, f64)> = contours
        .iter()
        .map(|c| {
            let points = c.flatten(1000.0);
            let mut b = BBox::EMPTY;
            for p in &points {
                b.include(*p);
            }
            let area = crate::geometry::signed_area(&points).abs();
            (points, b, area)
        })
        .collect();
    let containers: Vec<Vec<usize>> = flat
        .iter()
        .enumerate()
        .map(|(i, (points, _, area))| {
            let Some(&probe) = points.first() else {
                return Vec::new();
            };
            flat.iter()
                .enumerate()
                .filter(|(j, (other, b, other_area))| {
                    *j != i
                        && other_area > area
                        && probe.x >= b.min.x
                        && probe.x <= b.max.x
                        && probe.y >= b.min.y
                        && probe.y <= b.max.y
                        && point_in_polygon(probe, other)
                })
                .map(|(j, _)| j)
                .collect()
        })
        .collect();
    containers
        .iter()
        .map(|list| {
            let depth = list.len();
            // The parent is the container that is itself the most deeply nested.
            let parent = list.iter().copied().max_by_key(|&j| containers[j].len());
            (parent, depth)
        })
        .collect()
}

fn classify(contours: Vec<Contour>) -> Outlines {
    let refs: Vec<&Contour> = contours.iter().collect();
    let nest = nesting(&refs);
    let mut out = Outlines::default();
    for (contour, (_, depth)) in contours.into_iter().zip(nest) {
        if depth % 2 == 0 {
            out.outlines.push(contour);
        } else {
            out.cutouts.push(contour);
        }
    }
    out
}

/// One piece of solid board: an outline and the cut-outs directly inside it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoardRegion {
    /// Index into the outlines.
    pub outline: usize,
    /// Indices into the cut-outs that lie directly inside this outline (not inside a deeper
    /// island).
    pub cutouts: Vec<usize>,
    /// For an island (an outline inside a cut-out, such as a board in a panel frame), the
    /// index of the cut-out it sits in; `None` for a top-level outline.
    pub inside_cutout: Option<usize>,
}

/// Pairs every outline with the cut-outs directly inside it, following the nesting rule of
/// this module (even depth outline, odd depth cut-out), for outlines and cut-outs as stored in
/// a [`crate::Board`]. The board area is the union over the returned regions of
/// `outline − its cut-outs`; islands inside cut-outs are separate regions, so they stay solid.
/// One region per outline, in outline order.
pub fn board_regions(outlines: &[Contour], cutouts: &[Contour]) -> Vec<BoardRegion> {
    let all: Vec<&Contour> = outlines.iter().chain(cutouts).collect();
    let nest = nesting(&all);
    let n = outlines.len();
    let mut regions: Vec<BoardRegion> = (0..n)
        .map(|i| BoardRegion {
            outline: i,
            cutouts: Vec::new(),
            inside_cutout: nest[i].0.filter(|&p| p >= n).map(|p| p - n),
        })
        .collect();
    for (k, (parent, _)) in nest.iter().enumerate().skip(n) {
        if let Some(p) = parent.filter(|&p| p < n) {
            regions[p].cutouts.push(k - n);
        }
    }
    regions
}

/// The board area as polygons: one [`Polygon`] per outline with its direct cut-outs as holes
/// (see [`board_regions`]). Islands inside cut-outs come out as polygons of their own.
pub fn board_polygons(outlines: &[Contour], cutouts: &[Contour]) -> Vec<Polygon> {
    board_regions(outlines, cutouts)
        .into_iter()
        .map(|r| Polygon {
            outline: outlines[r.outline].clone(),
            holes: r.cutouts.iter().map(|&c| cutouts[c].clone()).collect(),
        })
        .collect()
}

/// Even-odd point in polygon test on a vertex loop.
pub fn point_in_polygon(p: Point, poly: &[Point]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let (px, py) = (p.x as f64, p.y as f64);
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = (poly[i].x as f64, poly[i].y as f64);
        let (xj, yj) = (poly[j].x as f64, poly[j].y as f64);
        if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Samples a cubic Bézier into `steps + 1` points.
pub fn flatten_bezier(points: &[Point; 4], steps: usize) -> Vec<Point> {
    let steps = steps.max(1);
    (0..=steps)
        .map(|i| {
            let t = i as f64 / steps as f64;
            let u = 1.0 - t;
            let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
            let x: f64 = points.iter().zip(w).map(|(p, w)| p.x as f64 * w).sum();
            let y: f64 = points.iter().zip(w).map(|(p, w)| p.y as f64 * w).sum();
            Point::from_f64(x, y)
        })
        .collect()
}

/// Flattens a [`Shape::Arc`] into points, start to end. Only the centre for an arc whose
/// start angle or sweep is not finite.
pub fn arc_points(
    center: Point,
    radius: Coord,
    start_angle: f64,
    sweep: f64,
    tolerance: f64,
) -> Vec<Point> {
    if !start_angle.is_finite() || !sweep.is_finite() {
        return vec![center];
    }
    let (from, _) = arc_end_points(center, radius, start_angle, sweep);
    let mut pts = vec![from];
    flatten_arc_into(&mut pts, center, from, sweep, tolerance);
    pts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::mm;

    fn line(ax: f64, ay: f64, bx: f64, by: f64) -> Shape {
        Shape::Line {
            start: Point::from_mm(ax, ay),
            end: Point::from_mm(bx, by),
        }
    }

    #[test]
    fn chains_shuffled_and_reversed_lines() {
        let shapes = vec![
            line(10.0, 0.0, 10.0, 10.0),
            line(0.0, 0.0, 10.0, 0.0),
            line(0.0, 10.0, 0.0, 0.0),
            line(0.0, 10.0, 10.0, 10.0), // reversed
            Shape::Circle {
                center: Point::from_mm(5.0, 5.0),
                radius: mm(1.0),
            },
        ];
        let o = assemble(&shapes, 1000);
        assert_eq!(o.outlines.len(), 1);
        assert_eq!(o.cutouts.len(), 1);
        assert_eq!(o.open_segments, 0);
        assert!((o.outlines[0].signed_area().abs() - 100.0e12).abs() < 1.0e9);
    }

    #[test]
    fn rounded_corner_with_arc() {
        let shapes = vec![
            line(0.0, 0.0, 9.0, 0.0),
            Shape::arc_from_points(
                Point::from_mm(9.0, 1.0),
                Point::from_mm(9.0, 0.0),
                Point::from_mm(10.0, 1.0),
                true,
            ),
            line(10.0, 1.0, 10.0, 10.0),
            line(10.0, 10.0, 0.0, 10.0),
            line(0.0, 10.0, 0.0, 0.0),
        ];
        let o = assemble(&shapes, 1000);
        assert_eq!(o.outlines.len(), 1, "{o:?}");
        assert_eq!(o.open_segments, 0);
    }

    #[test]
    fn open_chain_is_reported() {
        let o = assemble(&[line(0.0, 0.0, 1.0, 0.0), line(1.0, 0.0, 1.0, 1.0)], 1000);
        assert_eq!(o.outlines.len(), 0);
        assert_eq!(o.open_segments, 2);
        assert_eq!(o.open_chains, 1);
    }

    #[test]
    fn three_sides_in_any_order_are_one_open_chain() {
        let o = assemble(
            &[
                line(10.0, 0.0, 10.0, 10.0),
                line(0.0, 0.0, 10.0, 0.0),
                line(10.0, 10.0, 0.0, 10.0),
            ],
            DEFAULT_TOLERANCE,
        );
        assert_eq!(
            (o.outlines.len(), o.open_segments, o.open_chains),
            (0, 3, 1)
        );
    }

    #[test]
    fn tolerance_is_euclidean() {
        // The last corner misses by 8 µm on both axes: 11.3 µm apart.
        let shapes = |gap: f64| {
            vec![
                line(0.0, 0.0, 10.0, 0.0),
                line(10.0, 0.0, 10.0, 10.0),
                line(10.0, 10.0, 0.0, 10.0),
                line(0.0, 10.0, gap, gap),
            ]
        };
        let o = assemble(&shapes(0.008), DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.open_segments), (0, 4));
        let o = assemble(&shapes(0.006), DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.open_segments), (1, 0));
    }

    fn ring(n: usize, radius_mm: f64) -> Vec<Shape> {
        let at = |i: usize| {
            let a = std::f64::consts::TAU * (i % n) as f64 / n as f64;
            Point::from_mm(radius_mm * a.cos(), radius_mm * a.sin())
        };
        // Shuffle deterministically so chaining cannot rely on input order.
        (0..n)
            .map(|i| (i * 7919) % n)
            .map(|i| Shape::Line {
                start: at(i),
                end: at(i + 1),
            })
            .collect()
    }

    #[test]
    fn edges_shorter_than_the_tolerance_still_close() {
        // 80 000 strokes of 3.9 µm (GB29) around a 50 mm circle.
        let o = assemble(&ring(80_000, 50.0), DEFAULT_TOLERANCE);
        assert_eq!(
            o.outlines.len(),
            1,
            "{:?}",
            (o.open_segments, o.open_chains)
        );
        assert_eq!(o.open_segments, 0);
    }

    #[test]
    fn chaining_is_not_quadratic() {
        let started = std::time::Instant::now();
        let o = assemble(&ring(32_000, 500.0), DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.open_segments), (1, 0));
        // The quadratic version took 15 s for this in a debug build.
        assert!(
            started.elapsed().as_secs_f64() < 5.0,
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn duplicate_and_zero_area_loops_are_not_outlines() {
        // A segment drawn twice is one open drawing, not a closed loop of area 0.
        let o = assemble(
            &[line(0.0, 0.0, 5.0, 0.0), line(5.0, 0.0, 0.0, 0.0)],
            DEFAULT_TOLERANCE,
        );
        assert_eq!(
            (o.outlines.len(), o.open_segments, o.open_chains),
            (0, 1, 1)
        );
        // There and back along two different drawings encloses nothing either.
        let o = assemble(
            &[
                line(0.0, 0.0, 5.0, 0.0),
                line(5.0, 0.0, 9.0, 0.0),
                line(9.0, 0.0, 0.0, 0.0),
            ],
            DEFAULT_TOLERANCE,
        );
        assert_eq!((o.outlines.len(), o.open_segments), (0, 3));
    }

    #[test]
    fn polygon_holes_and_ellipses_are_kept() {
        let poly = Shape::Polygon(crate::geometry::Polygon {
            outline: Contour::rect(Point::ZERO, Point::from_mm(20.0, 20.0)),
            holes: vec![Contour::rect(
                Point::from_mm(5.0, 5.0),
                Point::from_mm(8.0, 8.0),
            )],
        });
        let ellipse = Shape::Ellipse {
            center: Point::from_mm(14.0, 14.0),
            radius_x: mm(3.0),
            radius_y: mm(1.0),
            rotation: 30.0,
        };
        let o = assemble(&[poly, ellipse], DEFAULT_TOLERANCE);
        assert_eq!((o.outlines.len(), o.cutouts.len()), (1, 2));
        let area = o.cutouts[1].signed_area().abs();
        let want = std::f64::consts::PI * 3.0e12;
        assert!((area - want).abs() / want < 0.01, "{area}");
    }

    #[test]
    fn islands_in_cutouts_stay_board() {
        // Panel frame 0..100, slot 10..90, board 20..80 with its own hole 40..60 (S3-6).
        let rect = |a: f64, b: f64| Shape::Rect {
            min: Point::from_mm(a, a),
            max: Point::from_mm(b, b),
            corner_radius: 0,
        };
        let o = assemble(
            &[
                rect(20.0, 80.0),
                rect(0.0, 100.0),
                rect(40.0, 60.0),
                rect(10.0, 90.0),
            ],
            DEFAULT_TOLERANCE,
        );
        assert_eq!((o.outlines.len(), o.cutouts.len()), (2, 2));
        let regions = board_regions(&o.outlines, &o.cutouts);
        let frame = o
            .outlines
            .iter()
            .position(|c| c.bbox().width() == mm(100.0))
            .unwrap();
        let board = 1 - frame;
        let slot = o
            .cutouts
            .iter()
            .position(|c| c.bbox().width() == mm(80.0))
            .unwrap();
        let hole = 1 - slot;
        assert_eq!(regions[frame].cutouts, [slot]);
        assert_eq!(regions[frame].inside_cutout, None);
        assert_eq!(regions[board].cutouts, [hole]);
        assert_eq!(regions[board].inside_cutout, Some(slot));
        let polys = board_polygons(&o.outlines, &o.cutouts);
        assert_eq!(polys.len(), 2);
        assert_eq!(polys[board].holes.len(), 1);
    }

    /// M4-4: a closed outline drawn twice (pasted in place, or as a shape and as lines) is one
    /// outline, not two cut-outs of each other.
    #[test]
    fn a_closed_outline_drawn_twice_is_one_outline() {
        let rect = Shape::Rect {
            min: Point::ZERO,
            max: Point::from_mm(10.0, 10.0),
            corner_radius: 0,
        };
        let rounded = Shape::Rect {
            min: Point::ZERO,
            max: Point::from_mm(10.0, 10.0),
            corner_radius: mm(1.0),
        };
        let poly = Shape::Polygon(crate::geometry::Polygon::simple(Contour::rect(
            Point::ZERO,
            Point::from_mm(10.0, 10.0),
        )));
        let lines = [
            line(0.0, 0.0, 10.0, 0.0),
            line(10.0, 0.0, 10.0, 10.0),
            line(10.0, 10.0, 0.0, 10.0),
            line(0.0, 10.0, 0.0, 0.0),
        ];
        let circle = Shape::Circle {
            center: Point::from_mm(5.0, 5.0),
            radius: mm(5.0),
        };
        let mut rect_and_lines = vec![rect.clone()];
        rect_and_lines.extend(lines);
        for shapes in [
            vec![rect.clone(), rect],
            vec![poly.clone(), poly],
            vec![rounded.clone(), rounded],
            rect_and_lines,
            vec![circle.clone(), circle],
        ] {
            let o = assemble(&shapes, DEFAULT_TOLERANCE);
            assert_eq!((o.outlines.len(), o.cutouts.len()), (1, 0), "{shapes:?}");
        }
        // Coincident contours are not nested in each other even when both are kept.
        let c = Contour::rect(Point::ZERO, Point::from_mm(10.0, 10.0));
        let regions = board_regions(&[c.clone(), c], &[]);
        assert!(
            regions.iter().all(|r| r.inside_cutout.is_none()),
            "{regions:?}"
        );
    }

    /// M4-6: a stray segment leaving a corner of the outline does not cost the outline,
    /// wherever it comes in the drawing order.
    #[test]
    fn a_tail_at_a_corner_keeps_the_outline_in_any_order() {
        let square = [
            line(0.0, 0.0, 10.0, 0.0),
            line(10.0, 0.0, 10.0, 10.0),
            line(10.0, 10.0, 0.0, 10.0),
            line(0.0, 10.0, 0.0, 0.0),
        ];
        let tail = line(0.0, 0.0, -5.0, -3.0);
        for at in 0..=square.len() {
            let mut shapes = square.to_vec();
            shapes.insert(at, tail.clone());
            let o = assemble(&shapes, DEFAULT_TOLERANCE);
            assert_eq!(
                (o.outlines.len(), o.open_segments, o.open_chains),
                (1, 1, 1),
                "tail at {at}"
            );
        }
        // A two-edge tail is one open chain of two segments.
        let mut shapes = vec![line(-5.0, -3.0, -8.0, -3.0), tail];
        shapes.extend(square);
        let o = assemble(&shapes, DEFAULT_TOLERANCE);
        assert_eq!(
            (o.outlines.len(), o.open_segments, o.open_chains),
            (1, 2, 1)
        );
    }
}
