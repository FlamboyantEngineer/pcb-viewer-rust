//! Turns loose board-edge drawings into closed outlines and cut-outs.
//!
//! Both KiCad (`Edge.Cuts`) and Altium (mechanical outline layers) let users draw the board edge
//! as separate lines and arcs. [`assemble`] chains them end to end into closed [`Contour`]s and
//! sorts them into outer outlines and internal cut-outs by nesting depth.

use crate::geometry::{Contour, Coord, PathSegment, Point, Shape, flatten_arc_into};

/// Closed outlines and cut-outs built from edge drawings.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outlines {
    /// Outer board edges (even nesting depth).
    pub outlines: Vec<Contour>,
    /// Holes in the board (odd nesting depth).
    pub cutouts: Vec<Contour>,
    /// Number of drawings that could not be joined into a closed loop.
    pub open_segments: usize,
}

#[derive(Clone, Copy)]
struct Edge {
    start: Point,
    end: Point,
    /// `Some((center, sweep))` for arcs drawn from `start` to `end`.
    arc: Option<(Point, f64)>,
}

impl Edge {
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

fn near(a: Point, b: Point, tolerance: Coord) -> bool {
    (a.x - b.x).abs() <= tolerance && (a.y - b.y).abs() <= tolerance
}

/// Chains `shapes` into closed contours. Endpoints closer than `tolerance` are joined.
pub fn assemble(shapes: &[Shape], tolerance: Coord) -> Outlines {
    let mut closed: Vec<Contour> = Vec::new();
    let mut edges: Vec<Edge> = Vec::new();
    for shape in shapes {
        match shape {
            Shape::Line { start, end } => {
                if start != end {
                    edges.push(Edge {
                        start: *start,
                        end: *end,
                        arc: None,
                    });
                }
            }
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                if sweep.abs() >= 359.999 {
                    closed.push(Contour::circle(*center, *radius));
                } else {
                    let (s, e) = arc_end_points(*center, *radius, *start_angle, *sweep);
                    edges.push(Edge {
                        start: s,
                        end: e,
                        arc: Some((*center, *sweep)),
                    });
                }
            }
            Shape::Circle { center, radius } => closed.push(Contour::circle(*center, *radius)),
            Shape::Rect { min, max, .. } => closed.push(Contour::rect(*min, *max)),
            Shape::Polygon(p) => closed.push(p.outline.clone()),
            Shape::Polyline { points } => {
                for w in points.windows(2) {
                    edges.push(Edge {
                        start: w[0],
                        end: w[1],
                        arc: None,
                    });
                }
            }
            Shape::Bezier { points } => {
                let pts = flatten_bezier(points, 24);
                for w in pts.windows(2) {
                    edges.push(Edge {
                        start: w[0],
                        end: w[1],
                        arc: None,
                    });
                }
            }
            Shape::Ellipse { .. } => {}
        }
    }

    let mut used = vec![false; edges.len()];
    let mut open_segments = 0;
    for first in 0..edges.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut chain = vec![edges[first]];
        let start = edges[first].start;
        let mut cursor = edges[first].end;
        let mut closed_loop = near(cursor, start, tolerance);
        while !closed_loop {
            let next = (0..edges.len()).filter(|&i| !used[i]).find_map(|i| {
                if near(edges[i].start, cursor, tolerance) {
                    Some((i, edges[i]))
                } else if near(edges[i].end, cursor, tolerance) {
                    Some((i, edges[i].reversed()))
                } else {
                    None
                }
            });
            let Some((i, edge)) = next else { break };
            used[i] = true;
            chain.push(edge);
            cursor = edge.end;
            closed_loop = near(cursor, start, tolerance);
        }
        if closed_loop && (chain.len() > 1 || chain[0].arc.is_some()) {
            let mut segments: Vec<PathSegment> = chain.iter().map(|e| e.segment()).collect();
            // Snap the last vertex onto the start so the loop closes exactly.
            match segments.last_mut() {
                Some(PathSegment::Line { to } | PathSegment::Arc { to, .. }) => *to = start,
                None => {}
            }
            closed.push(Contour { start, segments });
        } else {
            open_segments += chain.len();
        }
    }

    classify(closed, open_segments)
}

fn classify(contours: Vec<Contour>, open_segments: usize) -> Outlines {
    let flat: Vec<Vec<Point>> = contours.iter().map(|c| c.flatten(1000.0)).collect();
    let mut out = Outlines {
        open_segments,
        ..Outlines::default()
    };
    for (i, contour) in contours.into_iter().enumerate() {
        let Some(&probe) = flat[i].first() else {
            continue;
        };
        let depth = flat
            .iter()
            .enumerate()
            .filter(|(j, other)| *j != i && point_in_polygon(probe, other))
            .count();
        if depth % 2 == 0 {
            out.outlines.push(contour);
        } else {
            out.cutouts.push(contour);
        }
    }
    out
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

/// Flattens a [`Shape::Arc`] into points, start to end.
pub fn arc_points(
    center: Point,
    radius: Coord,
    start_angle: f64,
    sweep: f64,
    tolerance: f64,
) -> Vec<Point> {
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
    }
}
