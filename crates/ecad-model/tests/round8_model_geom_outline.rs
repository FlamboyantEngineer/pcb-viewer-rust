//! Outline assembly: loops that share edges and corners, notches, curves, cost.

use std::time::Instant;

use ecad_model::geometry::{Contour, Point, Polygon, Shape, mm};
use ecad_model::outline::{
    DEFAULT_TOLERANCE, Outlines, assemble, assemble_counted, bezier_steps, board_polygons,
    board_regions, flatten_bezier,
};

type P = (f64, f64);

fn line(a: P, b: P) -> Shape {
    Shape::Line {
        start: Point::from_mm(a.0, a.1),
        end: Point::from_mm(b.0, b.1),
    }
}

fn points(p: &[P]) -> Vec<Point> {
    p.iter().map(|p| Point::from_mm(p.0, p.1)).collect()
}

fn ring(p: &[P]) -> Vec<Shape> {
    (0..p.len())
        .map(|i| line(p[i], p[(i + 1) % p.len()]))
        .collect()
}

fn corners(x: f64, y: f64, w: f64, h: f64) -> [P; 4] {
    [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
}

fn square(x: f64, y: f64, w: f64, h: f64) -> Vec<Shape> {
    ring(&corners(x, y, w, h))
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Shape {
    Shape::Rect {
        min: Point::from_mm(x, y),
        max: Point::from_mm(x + w, y + h),
        corner_radius: 0,
    }
}

fn polygon(p: &[P]) -> Shape {
    Shape::Polygon(Polygon::simple(Contour::from_points(&points(p))))
}

fn run(shapes: &[Shape]) -> Outlines {
    assemble(shapes, DEFAULT_TOLERANCE)
}

/// Areas in hundredths of a mm², sorted.
fn areas(contours: &[Contour]) -> Vec<i64> {
    let mut a: Vec<i64> = contours
        .iter()
        .map(|c| (c.signed_area().abs() / 1e10).round() as i64)
        .collect();
    a.sort_unstable();
    a
}

/// Outline areas, cut-out areas, open segments.
fn summary(o: &Outlines) -> (Vec<i64>, Vec<i64>, usize) {
    (areas(&o.outlines), areas(&o.cutouts), o.open_segments)
}

/// A fixed sequence of pseudo-random numbers.
struct Seed(u64);

impl Seed {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }

    /// Any order, and either direction for each line and arc.
    fn shuffle(&mut self, shapes: &mut [Shape]) {
        for i in (1..shapes.len()).rev() {
            let j = self.below(i + 1);
            shapes.swap(i, j);
        }
        for s in shapes {
            if self.below(2) == 0 {
                continue;
            }
            match s {
                Shape::Line { start, end } => std::mem::swap(start, end),
                Shape::Arc {
                    start_angle, sweep, ..
                } => {
                    *start_angle += *sweep;
                    *sweep = -*sweep;
                }
                _ => {}
            }
        }
    }
}

/// MG8-1: boards of a panel without gaps, each drawn as its own loop.
#[test]
fn boards_sharing_an_edge_both_close() {
    let mut two = square(0.0, 0.0, 10.0, 10.0);
    two.extend(square(10.0, 0.0, 10.0, 10.0));
    let both = (vec![10_000; 2], vec![], 0);
    assert_eq!(summary(&run(&two)), both);

    let closed = |x: f64| {
        let mut p = points(&corners(x, 0.0, 10.0, 10.0));
        p.push(p[0]);
        Shape::Polyline { points: p }
    };
    assert_eq!(summary(&run(&[closed(0.0), closed(10.0)])), both);

    let mut nine = Vec::new();
    for i in 0..9 {
        let (x, y) = (f64::from(i % 3) * 10.0, f64::from(i / 3) * 10.0);
        nine.extend(square(x, y, 10.0, 10.0));
    }
    let all = (vec![10_000; 9], vec![], 0);
    assert_eq!(summary(&run(&nine)), all);
    // Files may list the lines in any order.
    let mut seed = Seed(1);
    for round in 0..200 {
        seed.shuffle(&mut two);
        assert_eq!(summary(&run(&two)), both, "two, round {round}");
        seed.shuffle(&mut nine);
        assert_eq!(summary(&run(&nine)), all, "nine, round {round}");
    }
}

/// MG8-1: a ring of boards leaves the gap in its middle open, and rounded corners (tangent to
/// the shared edge) do not matter.
#[test]
fn shared_edges_beside_gaps_and_round_corners_close_in_any_order() {
    let mut around = Vec::new();
    for i in (0..9).filter(|&i| i != 4) {
        let (x, y) = (f64::from(i % 3) * 10.0, f64::from(i / 3) * 10.0);
        around.extend(square(x, y, 10.0, 10.0));
    }
    let arc = |cx: f64, cy: f64, start_angle: f64| Shape::Arc {
        center: Point::from_mm(cx, cy),
        radius: mm(1.0),
        start_angle,
        sweep: 90.0,
    };
    let mut pair = Vec::new();
    for x in [0.0, 10.0] {
        pair.extend([
            line((x + 1.0, 0.0), (x + 9.0, 0.0)),
            arc(x + 9.0, 1.0, 270.0),
            line((x + 10.0, 1.0), (x + 10.0, 9.0)),
            arc(x + 9.0, 9.0, 0.0),
            line((x + 9.0, 10.0), (x + 1.0, 10.0)),
            arc(x + 1.0, 9.0, 90.0),
            line((x, 9.0), (x, 1.0)),
            arc(x + 1.0, 1.0, 180.0),
        ]);
    }
    let mut seed = Seed(2);
    for round in 0..100 {
        seed.shuffle(&mut around);
        let want = (vec![10_000; 8], vec![], 0);
        assert_eq!(summary(&run(&around)), want, "round {round}");
        seed.shuffle(&mut pair);
        let want = (vec![9_914; 2], vec![], 0);
        assert_eq!(summary(&run(&pair)), want, "round {round}");
    }
}

/// MG8-1: the second copy of an outline, with one side drawn in two halves, is no open drawing.
#[test]
fn an_outline_drawn_again_with_a_split_edge_is_one() {
    let mut seed = Seed(3);
    let mut s = square(0.0, 0.0, 10.0, 10.0);
    s.extend(ring(&[
        (0.0, 0.0),
        (5.0, 0.0),
        (10.0, 0.0),
        (10.0, 10.0),
        (0.0, 10.0),
    ]));
    for round in 0..100 {
        let want = (vec![10_000], vec![], 0);
        assert_eq!(summary(&run(&s)), want, "round {round}");
        seed.shuffle(&mut s);
    }
    // Three copies, and a stray line drawn twice, which is one open drawing.
    let mut s = [(); 3].map(|()| square(0.0, 0.0, 10.0, 10.0)).concat();
    s.push(line((10.0, 10.0), (15.0, 15.0)));
    s.push(line((15.0, 15.0), (10.0, 10.0)));
    for round in 0..100 {
        let o = run(&s);
        assert_eq!(summary(&o), (vec![10_000], vec![], 1), "round {round}");
        assert_eq!(o.open_chains, 1);
        seed.shuffle(&mut s);
    }
}

/// MG8-2: loops that touch at one corner.
#[test]
fn loops_touching_at_a_corner_close_in_any_order() {
    let mut s = square(0.0, 0.0, 10.0, 10.0);
    s.extend(square(10.0, 10.0, 10.0, 10.0));
    // The third one touches within the tolerance only.
    s.extend(square(20.004, 20.0, 5.0, 5.0));
    let mut seed = Seed(4);
    for round in 0..500 {
        seed.shuffle(&mut s);
        let want = (vec![2_500, 10_000, 10_000], vec![], 0);
        assert_eq!(summary(&run(&s)), want, "round {round}");
    }
}

/// MG8-2: a line that joins two loops costs neither, wherever it is in the file.
#[test]
fn a_line_between_two_loops_costs_neither() {
    let mut nested = square(0.0, 0.0, 20.0, 20.0);
    nested.extend(square(5.0, 5.0, 5.0, 5.0));
    let mut beside = square(0.0, 0.0, 10.0, 10.0);
    beside.extend(square(12.0, 0.0, 10.0, 10.0));
    let cases = [
        (
            nested,
            line((0.0, 0.0), (5.0, 5.0)),
            (vec![40_000], vec![2_500], 1),
        ),
        (
            beside,
            line((10.0, 0.0), (12.0, 0.0)),
            (vec![10_000; 2], vec![], 1),
        ),
    ];
    let mut seed = Seed(5);
    for (loops, bridge, want) in cases {
        for at in 0..=loops.len() {
            let mut s = loops.clone();
            s.insert(at, bridge.clone());
            let o = run(&s);
            assert_eq!(summary(&o), want, "bridge at {at}");
            assert_eq!(o.open_chains, 1);
        }
        let mut s = loops;
        s.push(bridge);
        for round in 0..200 {
            seed.shuffle(&mut s);
            assert_eq!(summary(&run(&s)), want, "round {round}");
        }
    }
}

/// MG8-3: a rectangle flush with an edge or over it is a notch from any start vertex.
#[test]
fn a_notch_is_a_cutout_from_any_start_vertex() {
    let board = rect(0.0, 0.0, 20.0, 20.0);
    for (x, y) in [
        (0.0, 5.0),
        (15.0, 5.0),
        (5.0, 0.0),
        (5.0, 15.0),
        (-2.0, 5.0),
        (17.0, 5.0),
        (5.0, -2.0),
        (5.0, 17.0),
        (15.0, 15.0),
    ] {
        for first in 0..4 {
            let mut c = corners(x, y, 5.0, 5.0);
            c.rotate_left(first);
            let mut s = vec![board.clone()];
            s.extend(ring(&c));
            let o = run(&s);
            let want = (vec![40_000], vec![2_500], 0);
            assert_eq!(summary(&o), want, "({x}, {y}) from {first}");
            assert_eq!(board_polygons(&o.outlines, &o.cutouts)[0].holes.len(), 1);
        }
    }
    // A strip right across, with all of its corners on the edge.
    let o = run(&[board, rect(5.0, 0.0, 5.0, 20.0)]);
    assert_eq!(summary(&o), (vec![40_000], vec![10_000], 0));
}

/// MG8-3: boards that only touch stay two outlines, also in the corner of an L and in a U.
#[test]
fn boards_that_share_an_edge_are_not_nested() {
    let board = rect(0.0, 0.0, 20.0, 20.0);
    let l = polygon(&[
        (0.0, 0.0),
        (20.0, 0.0),
        (20.0, 5.0),
        (5.0, 5.0),
        (5.0, 20.0),
        (0.0, 20.0),
    ]);
    let u = polygon(&[
        (0.0, 0.0),
        (30.0, 0.0),
        (30.0, 20.0),
        (20.0, 20.0),
        (20.0, 10.0),
        (10.0, 10.0),
        (10.0, 20.0),
        (0.0, 20.0),
    ]);
    for pair in [
        [board.clone(), rect(20.0, 5.0, 5.0, 5.0)],
        // Overlapping by less than the tolerance.
        [board, rect(19.995, 5.0, 5.0, 5.0)],
        [l, rect(5.0, 5.0, 10.0, 10.0)],
        [u, rect(10.0, 10.0, 10.0, 10.0)],
    ] {
        assert_eq!(run(&pair).outlines.len(), 2, "{pair:?}");
    }
}

/// MG8-3: a slot across the edge between two boards is a cut-out of both.
#[test]
fn a_slot_across_two_boards_cuts_both() {
    for first in 0..4 {
        let mut slot = corners(8.0, 4.0, 4.0, 2.0);
        slot.rotate_left(first);
        let o = run(&[
            rect(0.0, 0.0, 10.0, 10.0),
            rect(10.0, 0.0, 10.0, 11.0),
            polygon(&slot),
        ]);
        assert_eq!((o.outlines.len(), o.cutouts.len()), (2, 1), "{first}");
        for r in board_regions(&o.outlines, &o.cutouts) {
            assert_eq!(r.cutouts, [0]);
        }
    }
    // A declared cut-out with no vertex in the board still notches it.
    let board = Contour::rect(Point::ZERO, Point::from_mm(20.0, 20.0));
    let far = Contour::rect(Point::from_mm(40.0, 0.0), Point::from_mm(50.0, 20.0));
    let strip = Contour::rect(Point::from_mm(-5.0, 5.0), Point::from_mm(25.0, 6.0));
    let holes: Vec<usize> = board_polygons(&[board, far], &[strip])
        .iter()
        .map(|p| p.holes.len())
        .collect();
    assert_eq!(holes, [1, 0]);
}

/// MG8-3: contours with many points nest like those with few.
#[test]
fn round_boards_and_notches_nest() {
    let circle = |x: f64, r: f64| Shape::Circle {
        center: Point::from_mm(x, 0.0),
        radius: mm(r),
    };
    let o = run(&[circle(0.0, 50.0), circle(30.0, 10.0), circle(49.0, 4.0)]);
    assert_eq!((o.outlines.len(), o.cutouts.len()), (1, 2));
    // Two boards that touch, with a notch where they do.
    let o = run(&[circle(0.0, 50.0), circle(60.0, 10.0), circle(50.0, 3.0)]);
    assert_eq!((o.outlines.len(), o.cutouts.len()), (2, 1));
}

/// MG8-4: different shapes with the same box and area are both kept.
#[test]
fn mirrored_shapes_in_one_box_are_both_kept() {
    let o = run(&[
        polygon(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]),
        polygon(&[(0.0, 0.0), (10.0, 10.0), (0.0, 10.0)]),
    ]);
    assert_eq!(summary(&o), (vec![5_000; 2], vec![], 0));
    let o = run(&[
        rect(-5.0, -5.0, 20.0, 20.0),
        polygon(&[(0.0, 0.0), (1.0, 0.0), (10.0, 10.0), (9.0, 10.0)]),
        polygon(&[(9.0, 0.0), (10.0, 0.0), (1.0, 10.0), (0.0, 10.0)]),
    ]);
    assert_eq!(o.outlines.len() + o.cutouts.len(), 3, "{o:?}");
    // A circle drawn in two ways is still one.
    let half = |start_angle| Shape::Arc {
        center: Point::ZERO,
        radius: mm(50.0),
        start_angle,
        sweep: 180.0,
    };
    let circle = Shape::Circle {
        center: Point::ZERO,
        radius: mm(50.0),
    };
    assert_eq!(run(&[circle, half(37.0), half(217.0)]).outlines.len(), 1);
}

/// MG8-5: a full circle in the start, mid, end form is a round board.
#[test]
fn a_circle_by_three_points_is_an_outline() {
    let start = Point::from_mm(60.0, 50.0);
    let arc = Shape::arc_through(start, Point::from_mm(40.0, 50.0), start);
    let circle = Shape::Circle {
        center: Point::from_mm(50.0, 50.0),
        radius: mm(10.0),
    };
    assert_eq!(run(&[arc]), run(&[circle]));
}

/// MG8-6: many lines from one point.
#[test]
fn a_star_of_lines_is_not_quadratic() {
    let far = |i: usize| Point::new(100_000_000 + i as i64 * 20_000, 50_000_000);
    let n = 40_000;
    for outward in [true, false] {
        let s: Vec<Shape> = (0..n)
            .map(|i| {
                let (start, end) = if outward {
                    (Point::ZERO, far(i))
                } else {
                    (far(i), Point::ZERO)
                };
                Shape::Line { start, end }
            })
            .collect();
        let t = Instant::now();
        let o = run(&s);
        assert_eq!((o.outlines.len(), o.open_segments), (0, n));
        assert!(t.elapsed().as_secs_f64() < 15.0, "{:?}", t.elapsed());
    }
    // A fan of triangles that all meet at one point.
    let mut s = Vec::new();
    for i in 0..2_000 {
        let (a, b) = (far(2 * i), far(2 * i + 1));
        for (start, end) in [(Point::ZERO, a), (a, b), (b, Point::ZERO)] {
            s.push(Shape::Line { start, end });
        }
    }
    Seed(6).shuffle(&mut s);
    let o = run(&s);
    assert_eq!((o.outlines.len(), o.open_segments), (2_000, 0));
}

/// MG8-10: a Bézier edge stays within 1 µm of the curve.
#[test]
fn a_bezier_edge_follows_its_curve() {
    let p =
        [(0.0, 0.0), (0.0, 130.0), (100.0, 130.0), (100.0, 0.0)].map(|p| Point::from_mm(p.0, p.1));
    let steps = bezier_steps(&p, 1000.0);
    let o = run(&[Shape::Bezier { points: p }, line((100.0, 0.0), (0.0, 0.0))]);
    let edge = o.outlines[0].flatten(1.0);
    assert_eq!(edge.len(), steps + 1);
    let worst = flatten_bezier(&p, steps * 8)
        .iter()
        .enumerate()
        .map(|(i, q)| {
            let k = (i / 8).min(steps - 1);
            let (chord, off) = (edge[k + 1] - edge[k], *q - edge[k]);
            let (dx, dy) = (chord.x as f64, chord.y as f64);
            (off.x as f64 * dy - off.y as f64 * dx).abs() / dx.hypot(dy)
        })
        .fold(0.0, f64::max);
    assert!(worst < 1002.0, "{worst} nm");
    assert_eq!(bezier_steps(&[Point::ZERO; 4], 1000.0), 1);
    assert_eq!(bezier_steps(&p, 0.0), 720);
    assert_eq!(bezier_steps(&p, f64::NAN), 720);
}

/// MG8-11: closed shapes without an area are counted.
#[test]
fn flat_closed_shapes_are_counted() {
    let shapes = [
        rect(0.0, 0.0, 20.0, 20.0),
        rect(5.0, 5.0, 5.0, 0.0),
        Shape::Circle {
            center: Point::from_mm(5.0, 5.0),
            radius: 0,
        },
        polygon(&[(1.0, 1.0), (4.0, 4.0)]),
    ];
    let (o, flat) = assemble_counted(&shapes, DEFAULT_TOLERANCE);
    assert_eq!((summary(&o), flat), ((vec![40_000], vec![], 0), 3));
    assert_eq!(run(&shapes), o);
    assert_eq!(assemble_counted(&shapes[..1], DEFAULT_TOLERANCE).1, 0);
}

/// MG8-12: angles that are not finite count as 0.
#[test]
fn non_finite_angles_count_as_zero_in_an_outline() {
    let ellipse = |rotation| Shape::Ellipse {
        center: Point::from_mm(50.0, 40.0),
        radius_x: mm(2.0),
        radius_y: mm(1.0),
        rotation,
    };
    assert_eq!(run(&[ellipse(f64::NAN)]), run(&[ellipse(0.0)]));
    assert_eq!(run(&[ellipse(f64::NAN)]).outlines.len(), 1);
    let arc = |start_angle, sweep| Shape::Arc {
        center: Point::ZERO,
        radius: mm(5.0),
        start_angle,
        sweep,
    };
    let chord = line((-5.0, 0.0), (5.0, 0.0));
    let half = run(&[arc(f64::INFINITY, 180.0), chord.clone()]);
    assert_eq!(half, run(&[arc(0.0, 180.0), chord]));
    assert_eq!(half.outlines.len(), 1);
    for sweep in [f64::NAN, f64::INFINITY] {
        assert_eq!(run(&[arc(0.0, sweep)]), Outlines::default());
    }
}

/// MG8-17: edges shorter than the tolerance at the closing corner belong to the loop.
#[test]
fn a_sharp_corner_of_short_edges_is_not_open() {
    let o = run(&ring(&[
        (0.0, 0.0),
        (10.0, 0.0),
        (10.0, 10.0),
        (0.008, 0.001),
        (0.0085, -0.003),
    ]));
    assert_eq!(
        (o.outlines.len(), o.open_segments, o.open_chains),
        (1, 0, 0)
    );
}

/// FZ8-14: any coordinate is allowed.
#[test]
fn extreme_coordinates_do_not_panic() {
    let ends = [i64::MIN, i64::MIN + 1, -1, 0, i64::MAX];
    for (a, b) in ends.iter().flat_map(|&a| ends.map(|b| (a, b))) {
        let (p, q) = (Point::new(a, b), Point::new(b, 5));
        let shapes = [
            Shape::Line { start: p, end: q },
            Shape::Line { start: q, end: p },
            Shape::Line {
                start: p,
                end: Point::ZERO,
            },
            Shape::Circle {
                center: p,
                radius: b,
            },
            Shape::Arc {
                center: q,
                radius: a,
                start_angle: 10.0,
                sweep: 200.0,
            },
            Shape::Rect {
                min: p,
                max: q,
                corner_radius: a,
            },
            Shape::Ellipse {
                center: p,
                radius_x: a,
                radius_y: b,
                rotation: 20.0,
            },
            Shape::Bezier {
                points: [p, q, Point::ZERO, p],
            },
            rect(0.0, 0.0, 5.0, 5.0),
        ];
        for tolerance in [i64::MIN, 0, DEFAULT_TOLERANCE, i64::MAX] {
            let o = assemble(&shapes, tolerance);
            let _ = board_polygons(&o.outlines, &o.cutouts);
        }
    }
}

/// MD8-10: a cut-out that surrounds a whole outline leaves it solid; one that lies across its
/// edge, however large, is a notch, and one beside it is nothing.
#[test]
fn a_cutout_in_no_outline_notches_what_it_crosses() {
    let square = |x0: f64, y0: f64, x1: f64, y1: f64| {
        Contour::rect(Point::from_mm(x0, y0), Point::from_mm(x1, y1))
    };
    let outlines = [square(0.0, 0.0, 10.0, 10.0)];
    for (cutout, notch) in [
        (square(-5.0, -5.0, 15.0, 15.0), false),
        (square(-5.0, -5.0, 10.0, 15.0), false),
        (square(-20.0, -20.0, 5.0, 30.0), true),
        (square(9.0, -5.0, 12.0, 15.0), true),
        (square(20.0, 0.0, 30.0, 10.0), false),
    ] {
        let r = &board_regions(&outlines, std::slice::from_ref(&cutout))[0];
        assert!(r.cutouts.is_empty(), "{cutout:?}");
        assert_eq!(r.notches.len(), usize::from(notch), "{cutout:?}");
        let holes = &board_polygons(&outlines, &[cutout])[0].holes;
        assert_eq!(holes.len(), usize::from(notch));
    }
}

#[test]
fn an_open_outline_says_where_its_gap_is() {
    // PV-BOARD-2.7
    let short = 20.0 - 0.02;
    let shapes = [
        line((0.0, 0.0), (30.0, 0.0)),
        line((30.0, 20.0), (0.0, 20.0)),
        line((30.0, 0.0), (30.0, short)),
        line((0.0, 20.0), (0.0, 0.0)),
    ];
    let o = run(&shapes);
    assert_eq!((o.open_segments, o.open_chains), (4, 1));
    let mut gap = o.open[0];
    gap.sort_by_key(|p| p.y);
    assert_eq!(
        gap,
        [Point::from_mm(30.0, short), Point::from_mm(30.0, 20.0)]
    );
    assert_eq!(run(&square(0.0, 0.0, 30.0, 20.0)).open.len(), 0);
}
