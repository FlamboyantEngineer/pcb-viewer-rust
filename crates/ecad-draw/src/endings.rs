//! Line endings (arrows, circles, squares) on open drawn shapes, as KiCad 11 draws them: the
//! figure sits on the original end
//! point, turned to the outward tangent there, and the line body is shortened under it.

use ecad_model::geometry::{Coord, LineEnding, LineEndingStyle, Shape, Stroke, arc_steps};

use crate::{HAIRLINE, Prim, Pt, TOLERANCE, flatten_shape, len, pt, shape_prims};

/// Primitives for a drawn graphic: [`shape_prims`] for its body, shortened for the stroke's
/// line endings, then the ending figures ([`ending_prims`]). `width` is the drawn stroke width
/// in millimetres as [`shape_prims`] takes it.
pub fn graphic_prims(s: &Shape, stroke: &Stroke, width: f32, filled: bool) -> Vec<Prim> {
    let mut out = body_prims(s, stroke, width, filled);
    out.extend(ending_prims(s, stroke, width));
    out
}

/// The body of a shape: [`shape_prims`], with an open shape (line, arc, polyline, Bézier)
/// shortened at each end by [`LineEnding::shorten_depth`]. A body shorter than its endings'
/// depths is not drawn.
pub fn body_prims(s: &Shape, stroke: &Stroke, width: f32, filled: bool) -> Vec<Prim> {
    let Some(ends) = Ends::of(s, stroke, width) else {
        return shape_prims(s, width, filled);
    };
    let (d0, d1) = (
        ends.depth(stroke.start_ending, LineEnding::shorten_depth),
        ends.depth(stroke.end_ending, LineEnding::shorten_depth),
    );
    if d0 <= 0.0 && d1 <= 0.0 {
        return shape_prims(s, width, filled);
    }
    let body = if matches!(s, Shape::Polyline { .. }) {
        shorten_ends(&ends.points, d0, d1)
    } else {
        trim(&ends.points, d0, d1)
    };
    body.map(|points| Prim::Stroke {
        points,
        width: ends.line,
        closed: false,
    })
    .into_iter()
    .collect()
}

/// The ending figures of an open shape's stroke; empty for closed shapes, unstroked shapes
/// and strokes without endings. Closed figures are filled (and outlined when the ending has
/// a stroke width); an open arrow is two strokes.
pub fn ending_prims(s: &Shape, stroke: &Stroke, width: f32) -> Vec<Prim> {
    let Some(ends) = Ends::of(s, stroke, width) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (ending, at_start) in [(stroke.start_ending, true), (stroke.end_ending, false)] {
        let Some(e) = ending else { continue };
        let (tip, dir) = ends.tangent(s, &e, at_start);
        if let Some(dir) = dir {
            figure(&mut out, &e, ends.line_nm, ends.line, tip, dir);
        }
    }
    out
}

/// An open, stroked shape with endings, flattened.
struct Ends {
    /// The flattened, unshortened body (at least two points, finite).
    points: Vec<Pt>,
    /// Drawn line width, millimetres.
    line: f32,
    /// The same, nanometres, for the model's ending sizes.
    line_nm: Coord,
}

impl Ends {
    fn of(s: &Shape, stroke: &Stroke, width: f32) -> Option<Self> {
        let open = matches!(
            s,
            Shape::Line { .. } | Shape::Arc { .. } | Shape::Polyline { .. } | Shape::Bezier { .. }
        );
        // A NaN or negative width is not stroked; neither body nor endings are drawn then.
        if !open || !stroke.has_endings() || width.is_nan() || width < 0.0 {
            return None;
        }
        let line = if width > 0.0 { width } else { HAIRLINE };
        let mut points = flatten_shape(s).rings.into_iter().next()?;
        points.dedup();
        if points.len() < 2 || points.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        Some(Self {
            points,
            line,
            line_nm: (f64::from(line) * 1e6).round() as Coord,
        })
    }

    fn depth(&self, e: Option<LineEnding>, f: fn(&LineEnding, Coord) -> Coord) -> f32 {
        e.map_or(0.0, |e| len(f(&e, self.line_nm)).max(0.0))
    }

    /// The end point and the outward unit tangent there, of the unshortened shape.
    fn tangent(&self, s: &Shape, e: &LineEnding, at_start: bool) -> (Pt, Option<Pt>) {
        let p = &self.points;
        let tip = if at_start { p[0] } else { p[p.len() - 1] };
        let dir = match s {
            Shape::Arc {
                start_angle, sweep, ..
            } if start_angle.is_finite() && sweep.is_finite() && *sweep != 0.0 => {
                // The exact tangent at the end, not along the shortened body (KiCad keeps a
                // quarter arc's arrow square to the axes).
                let a = if at_start {
                    *start_angle
                } else {
                    start_angle + sweep
                }
                .to_radians();
                let (sin, cos) = (a.sin() as f32, a.cos() as f32);
                let motion = if *sweep > 0.0 {
                    [-sin, cos]
                } else {
                    [sin, -cos]
                };
                Some(if at_start {
                    [-motion[0], -motion[1]]
                } else {
                    motion
                })
            }
            Shape::Bezier { points } => {
                // From the point the ending's depth back along the curve to the end point;
                // with no depth, from the neighbouring control point.
                let d = len(e.orientation_depth(self.line_nm)).max(0.0);
                let back = if d > 0.0 {
                    let along = if at_start {
                        point_along(p.iter().copied(), d)
                    } else {
                        point_along(p.iter().rev().copied(), d)
                    };
                    unit(sub(tip, along))
                } else {
                    None
                };
                back.or_else(|| {
                    let c = if at_start { points[1] } else { points[2] };
                    unit(sub(tip, pt(c)))
                })
                .or_else(|| self.segment_tangent(at_start))
            }
            _ => self.segment_tangent(at_start),
        };
        (tip, dir)
    }

    fn segment_tangent(&self, at_start: bool) -> Option<Pt> {
        let p = &self.points;
        let n = p.len();
        if at_start {
            unit(sub(p[0], p[1]))
        } else {
            unit(sub(p[n - 1], p[n - 2]))
        }
    }
}

fn sub(a: Pt, b: Pt) -> Pt {
    [a[0] - b[0], a[1] - b[1]]
}

fn unit(v: Pt) -> Option<Pt> {
    let l = v[0].hypot(v[1]);
    (l > 0.0 && l.is_finite()).then(|| [v[0] / l, v[1] / l])
}

fn lerp(a: Pt, b: Pt, t: f32) -> Pt {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// The point `d` along a polyline from its first point (its last point when shorter).
fn point_along(mut points: impl Iterator<Item = Pt>, d: f32) -> Pt {
    let Some(mut prev) = points.next() else {
        return [0.0, 0.0];
    };
    let mut left = d;
    for p in points {
        let l = dist(prev, p);
        if l >= left && l > 0.0 {
            return lerp(prev, p, left / l);
        }
        left -= l;
        prev = p;
    }
    prev
}

fn dist(a: Pt, b: Pt) -> f32 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

fn length(points: &[Pt]) -> f32 {
    points.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// A path with `d0` cut off its start and `d1` off its end, measured along it (KiCad's
/// segment, arc and Bézier shortening); `None` when nothing is left.
fn trim(points: &[Pt], d0: f32, d1: f32) -> Option<Vec<Pt>> {
    let total = length(points);
    if d0 + d1 >= total {
        return None;
    }
    let (from, to) = (d0, total - d1);
    let mut out = Vec::new();
    let mut at = 0.0_f32;
    for w in points.windows(2) {
        let l = dist(w[0], w[1]);
        let s = at;
        at += l;
        if l <= 0.0 || at < from {
            continue;
        }
        if out.is_empty() {
            out.push(lerp(w[0], w[1], ((from - s) / l).clamp(0.0, 1.0)));
        }
        if at >= to {
            out.push(lerp(w[0], w[1], ((to - s) / l).clamp(0.0, 1.0)));
            break;
        }
        out.push(w[1]);
    }
    (out.len() >= 2).then_some(out)
}

/// A polyline with its first point moved `d0` towards the second and its last point `d1`
/// towards the one before, never past them; `None` when a
/// two-point polyline is no longer than both depths.
fn shorten_ends(points: &[Pt], d0: f32, d1: f32) -> Option<Vec<Pt>> {
    let n = points.len();
    if n == 2 {
        return trim(points, d0, d1);
    }
    let mut out = points.to_vec();
    let move_towards = |a: Pt, b: Pt, d: f32| {
        let l = dist(a, b);
        if d <= 0.0 {
            a
        } else if l > d {
            lerp(a, b, d / l)
        } else {
            b
        }
    };
    out[0] = move_towards(points[0], points[1], d0);
    out[n - 1] = move_towards(points[n - 1], points[n - 2], d1);
    out.dedup();
    (out.len() >= 2).then_some(out)
}

/// Pushes the figure of `e` for its end point `at`, turned to face `dir`.
fn figure(out: &mut Vec<Prim>, e: &LineEnding, line_nm: Coord, line: f32, at: Pt, dir: Pt) {
    let (length, width) = e.effective_size(line_nm);
    let size = [len(length), len(width)];
    if !(size[0] > 0.0 && size[1] > 0.0) {
        return;
    }
    let points: Vec<Pt> = unit_figure(e.style, size)
        .into_iter()
        .map(|[along, across]| {
            let (x, y) = (along * size[0], across * size[1]);
            [
                at[0] + dir[0] * x - dir[1] * y,
                at[1] + dir[1] * x + dir[0] * y,
            ]
        })
        .collect();
    let closed = e.style != LineEndingStyle::OpenArrow;
    let own_pen = Some(len(e.stroke_width)).filter(|pen| *pen > 0.0);
    // A filled figure needs no outline; the open one is nothing but its outline.
    let pen = if closed {
        own_pen
    } else {
        own_pen.or(Some(line))
    };
    let fill = closed.then(|| Prim::Fill {
        rings: vec![points.clone()],
    });
    out.extend(pen.map(|width| Prim::Stroke {
        points,
        width,
        closed,
    }));
    out.extend(fill);
}

/// The corners of a figure one unit long and one wide: X along the line, away from it, with
/// the end point at the origin. `size` is what it will be scaled to, in millimetres.
fn unit_figure(style: LineEndingStyle, size: [f32; 2]) -> Vec<Pt> {
    match style {
        // Both arrows are the same two sides from the tip.
        LineEndingStyle::Arrow | LineEndingStyle::OpenArrow => {
            vec![[-1.0, -0.5], [0.0, 0.0], [-1.0, 0.5]]
        }
        LineEndingStyle::Square => vec![[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]],
        LineEndingStyle::Circle => {
            // Whole quarters, so that the figure reaches its full length and width.
            let radius = f64::from(size[0].max(size[1])) / 2.0 * 1e6;
            let steps = 4 * arc_steps(radius, 90.0, TOLERANCE).max(3);
            (0..steps)
                .map(|i| {
                    let (sin, cos) = (i as f32 / steps as f32 * std::f32::consts::TAU).sin_cos();
                    [cos / 2.0, sin / 2.0]
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::geometry::{Point, mm};

    fn ended(style: LineEndingStyle) -> Stroke {
        Stroke {
            width: mm(0.2),
            end_ending: Some(LineEnding::new(style)),
            ..Stroke::default()
        }
    }

    fn close(a: Pt, b: Pt) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    #[test]
    fn an_arrow_sits_on_the_end_and_shortens_the_line() {
        let line = Shape::Line {
            start: Point::from_mm(0.0, 0.0),
            end: Point::from_mm(10.0, 0.0),
        };
        let prims = graphic_prims(&line, &ended(LineEndingStyle::Arrow), 0.2, false);
        let [Prim::Stroke { points, .. }, Prim::Fill { rings }] = &prims[..] else {
            panic!("{prims:?}");
        };
        // 5 × 0.2 mm long and wide; the body stops at the arrow's base.
        assert!(
            close(points[0], [0.0, 0.0]) && close(points[1], [9.0, 0.0]),
            "{points:?}"
        );
        same_corners(&rings[0], &[[10.0, 0.0], [9.0, 0.5], [9.0, -0.5]]);
    }

    #[test]
    fn an_open_arrow_keeps_the_line_whole_and_strokes_its_legs() {
        let line = Shape::Line {
            start: Point::from_mm(0.0, 0.0),
            end: Point::from_mm(0.0, 10.0),
        };
        let mut stroke = ended(LineEndingStyle::OpenArrow);
        stroke.start_ending = stroke.end_ending.take();
        let prims = graphic_prims(&line, &stroke, 0.2, false);
        let [
            Prim::Stroke { points, .. },
            Prim::Stroke {
                points: legs,
                width,
                ..
            },
        ] = &prims[..]
        else {
            panic!("{prims:?}");
        };
        assert!(close(points[0], [0.0, 0.0]) && close(points[1], [0.0, 10.0]));
        // At the start the outward tangent points down: the legs reach back up to y = 1.
        assert!(close(legs[1], [0.0, 0.0]), "{legs:?}");
        same_corners(legs, &[[0.0, 0.0], [-0.5, 1.0], [0.5, 1.0]]);
        assert!((width - 0.2).abs() < 1e-6);
    }

    #[test]
    fn arc_endings_follow_the_exact_tangent_and_trim_by_arc_length() {
        // A quarter arc from (10, 0) to (0, 10) counter-clockwise: the end tangent points -X.
        let arc = Shape::Arc {
            center: Point::ZERO,
            radius: mm(10.0),
            start_angle: 0.0,
            sweep: 90.0,
        };
        let stroke = Stroke {
            end_ending: Some(LineEnding {
                length: mm(2.0),
                width: mm(1.0),
                ..LineEnding::new(LineEndingStyle::Square)
            }),
            ..ended(LineEndingStyle::Arrow)
        };
        let prims = graphic_prims(&arc, &stroke, 0.2, false);
        let Prim::Stroke { points, .. } = &prims[0] else {
            panic!("{prims:?}");
        };
        // Square: shortened by half its length, 1 mm of arc.
        let end = points[points.len() - 1];
        let a = end[1].atan2(end[0]).to_degrees();
        assert!((a - (90.0 - 1.0_f32 / 10.0 * 57.29578)).abs() < 0.05, "{a}");
        let Prim::Fill { rings } = &prims[1] else {
            panic!("{prims:?}");
        };
        // 2 mm along the -X tangent, 1 mm across, centred on the end point (0, 10).
        same_corners(
            &rings[0],
            &[[-1.0, 9.5], [-1.0, 10.5], [1.0, 10.5], [1.0, 9.5]],
        );
    }

    #[test]
    fn a_polyline_shortens_only_its_end_segments_and_unstroked_shapes_have_no_ends() {
        let poly = Shape::Polyline {
            points: vec![
                Point::from_mm(0.0, 0.0),
                Point::from_mm(0.5, 0.0),
                Point::from_mm(0.5, 5.0),
            ],
        };
        let mut stroke = ended(LineEndingStyle::Circle);
        stroke.start_ending = Some(LineEnding {
            length: mm(4.0),
            ..LineEnding::new(LineEndingStyle::Arrow)
        });
        let body = body_prims(&poly, &stroke, 0.2, false);
        let [Prim::Stroke { points, .. }] = &body[..] else {
            panic!("{body:?}");
        };
        // The 4 mm arrow stops at the first corner; the circle takes 0.5 mm off the end.
        assert!(close(points[0], [0.5, 0.0]), "{points:?}");
        assert!(close(points[points.len() - 1], [0.5, 4.5]), "{points:?}");
        let none = ending_prims(&poly, &stroke, -1.0);
        assert!(none.is_empty(), "{none:?}");
        let closed = Shape::Circle {
            center: Point::ZERO,
            radius: mm(1.0),
        };
        let none = ending_prims(&closed, &stroke, 0.2);
        assert!(none.is_empty(), "{none:?}");
        assert_eq!(
            body_prims(&closed, &stroke, 0.2, false),
            shape_prims(&closed, 0.2, false)
        );
    }

    #[test]
    fn endings_longer_than_the_line_leave_only_the_figures() {
        let line = Shape::Line {
            start: Point::from_mm(0.0, 0.0),
            end: Point::from_mm(1.0, 0.0),
        };
        let mut stroke = ended(LineEndingStyle::Arrow);
        stroke.start_ending = stroke.end_ending;
        let prims = graphic_prims(&line, &stroke, 0.2, false);
        assert_eq!(prims.len(), 2, "{prims:?}");
        assert!(prims.iter().all(|p| matches!(p, Prim::Fill { .. })));
    }

    /// Both lists hold the same points, in any order.
    #[track_caller]
    fn same_corners(got: &[Pt], want: &[Pt]) {
        assert!(
            want.iter().all(|w| got.iter().any(|g| close(*g, *w)))
                && got.iter().all(|g| want.iter().any(|w| close(*g, *w))),
            "got {got:?}, want {want:?}"
        );
    }

    fn slanted() -> Shape {
        // A 3-4-5 line: the outward direction at its end is (0.6, 0.8).
        Shape::Line {
            start: Point::from_mm(1.0, 2.0),
            end: Point::from_mm(7.0, 10.0),
        }
    }

    fn with_end(ending: LineEnding) -> Stroke {
        Stroke {
            width: mm(0.25),
            end_ending: Some(ending),
            ..Stroke::default()
        }
    }

    /// `along` back from the end of [`slanted`] and `across` to its left, millimetres.
    fn from_end(along: f32, across: f32) -> [f32; 2] {
        [
            7.0 + 0.6 * along - 0.8 * across,
            10.0 + 0.8 * along + 0.6 * across,
        ]
    }

    /// PV-DRAW-6.2, 6.3: every figure on a slanted line, with its own length and width.
    #[test]
    fn ending_figures_are_placed_on_the_end_along_the_line() {
        let sized = |style| LineEnding {
            length: mm(3.0),
            width: mm(1.0),
            ..LineEnding::new(style)
        };
        let filled = |style| {
            let prims = ending_prims(&slanted(), &with_end(sized(style)), 0.25);
            let [Prim::Fill { rings }] = &prims[..] else {
                panic!("{style:?}: {prims:?}");
            };
            assert_eq!(rings.len(), 1);
            rings[0].clone()
        };
        same_corners(
            &filled(LineEndingStyle::Arrow),
            &[
                from_end(0.0, 0.0),
                from_end(-3.0, 0.5),
                from_end(-3.0, -0.5),
            ],
        );
        same_corners(
            &filled(LineEndingStyle::Square),
            &[
                from_end(1.5, 0.5),
                from_end(1.5, -0.5),
                from_end(-1.5, -0.5),
                from_end(-1.5, 0.5),
            ],
        );
        // The circle is an ellipse: every corner lies on it and it reaches all four extremes.
        let ring = filled(LineEndingStyle::Circle);
        for p in &ring {
            let d = [p[0] - 7.0, p[1] - 10.0];
            let (along, across) = (0.6 * d[0] + 0.8 * d[1], 0.6 * d[1] - 0.8 * d[0]);
            let r = (along / 1.5).hypot(across / 0.5);
            assert!((r - 1.0).abs() < 1e-3, "{r}");
        }
        for (along, across) in [(1.5, 0.0), (-1.5, 0.0), (0.0, 0.5), (0.0, -0.5)] {
            let want = from_end(along, across);
            assert!(ring.iter().any(|p| close(*p, want)), "{want:?}: {ring:?}");
        }
        // The open arrow is one stroke through the tip, with the line's own pen.
        let prims = ending_prims(
            &slanted(),
            &with_end(sized(LineEndingStyle::OpenArrow)),
            0.25,
        );
        let [
            Prim::Stroke {
                points,
                width,
                closed: false,
            },
        ] = &prims[..]
        else {
            panic!("{prims:?}");
        };
        assert_eq!(points.len(), 3);
        assert!(close(points[1], [7.0, 10.0]) && (width - 0.25).abs() < 1e-6);
        same_corners(
            points,
            &[
                from_end(0.0, 0.0),
                from_end(-3.0, 0.5),
                from_end(-3.0, -0.5),
            ],
        );
    }

    /// PV-DRAW-6.4: a figure with a pen of its own is filled and outlined with it; an open arrow
    /// is stroked with it.
    #[test]
    fn an_ending_with_its_own_pen_is_outlined() {
        for style in [
            LineEndingStyle::Arrow,
            LineEndingStyle::Circle,
            LineEndingStyle::Square,
        ] {
            let e = LineEnding {
                stroke_width: mm(0.1),
                ..LineEnding::new(style)
            };
            let prims = ending_prims(&slanted(), &with_end(e), 0.25);
            let [
                Prim::Stroke {
                    points,
                    width,
                    closed: true,
                },
                Prim::Fill { rings },
            ] = &prims[..]
            else {
                panic!("{style:?}: {prims:?}");
            };
            assert!((width - 0.1).abs() < 1e-6);
            assert_eq!(points, &rings[0]);
        }
        let e = LineEnding {
            stroke_width: mm(0.1),
            ..LineEnding::new(LineEndingStyle::OpenArrow)
        };
        let prims = ending_prims(&slanted(), &with_end(e), 0.25);
        assert!(
            matches!(&prims[..], [Prim::Stroke { width, closed: false, .. }] if (width - 0.1).abs() < 1e-6),
            "{prims:?}"
        );
    }

    /// PV-DRAW-6.5: how much of the line each figure covers.
    #[test]
    fn a_line_stops_under_its_ending() {
        let stops_at = |style, stroke_width: f64| {
            let e = LineEnding {
                length: mm(2.0),
                width: mm(1.0),
                stroke_width: mm(stroke_width),
                style,
            };
            let body = body_prims(&slanted(), &with_end(e), 0.25, false);
            let [Prim::Stroke { points, .. }] = &body[..] else {
                panic!("{body:?}");
            };
            points[points.len() - 1]
        };
        for (style, pen, cut) in [
            (LineEndingStyle::Arrow, 0.0, 2.0),
            (LineEndingStyle::Arrow, 0.4, 1.8),
            (LineEndingStyle::Circle, 0.0, 1.0),
            (LineEndingStyle::Square, 0.4, 0.8),
            (LineEndingStyle::Square, 5.0, 0.0),
            (LineEndingStyle::OpenArrow, 0.4, 0.0),
        ] {
            let (got, want) = (stops_at(style, pen), from_end(-cut, 0.0));
            assert!(close(got, want), "{style:?} {pen}: {got:?} {want:?}");
        }
    }
}
