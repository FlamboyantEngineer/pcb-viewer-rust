//! Shape helpers: boxes, arcs, transforms, inset, JSON.

use std::time::Instant;

use ecad_model::geometry::{
    BBox, Contour, PathSegment, Point, Polygon, Shape, arc_steps, circle_through, flatten_arc_into,
    inset_points, mm, signed_area,
};

fn bbox(x0: f64, y0: f64, x1: f64, y1: f64) -> BBox {
    BBox {
        min: Point::from_mm(x0, y0),
        max: Point::from_mm(x1, y1),
    }
}

fn close(a: BBox, b: BBox) -> bool {
    [
        (a.min.x, b.min.x),
        (a.min.y, b.min.y),
        (a.max.x, b.max.x),
        (a.max.y, b.max.y),
    ]
    .iter()
    .all(|(a, b)| (a - b).abs() <= 1)
}

fn arc(center: Point, start_angle: f64, sweep: f64) -> Shape {
    Shape::Arc {
        center,
        radius: mm(1.0),
        start_angle,
        sweep,
    }
}

fn ellipse(center: Point, rotation: f64) -> Shape {
    Shape::Ellipse {
        center,
        radius_x: mm(10.0),
        radius_y: mm(1.0),
        rotation,
    }
}

/// MG8-5: equal ends with another middle are the circle on that diameter.
#[test]
fn equal_ends_make_a_full_circle() {
    let start = Point::from_mm(60.0, 50.0);
    assert_eq!(
        Shape::arc_through(start, Point::from_mm(40.0, 50.0), start),
        Shape::Arc {
            center: Point::from_mm(50.0, 50.0),
            radius: mm(10.0),
            start_angle: 0.0,
            sweep: 360.0,
        }
    );
    // Without a middle point there is nothing to go round.
    let dot = Shape::Line { start, end: start };
    assert_eq!(Shape::arc_through(start, start, start), dot);
}

/// MG8-8: a contour without segments has no box.
#[test]
fn an_empty_contour_has_an_empty_box() {
    assert_eq!(Contour::default().bbox(), BBox::EMPTY);
    assert_eq!(Shape::Polygon(Polygon::default()).bbox(), BBox::EMPTY);
    let point = Contour::from_points(&[Point::new(5, 5)]);
    assert_eq!(point.bbox(), BBox::EMPTY);
}

/// MG8-9: boxes are those of the true curves.
#[test]
fn boxes_are_tight() {
    let o = Point::ZERO;
    assert_eq!(ellipse(o, 0.0).bbox(), bbox(-10.0, -1.0, 10.0, 1.0));
    assert_eq!(ellipse(o, 90.0).bbox(), bbox(-1.0, -10.0, 1.0, 10.0));
    let half = 50.5f64.sqrt();
    let b = ellipse(o, 45.0).bbox();
    assert!(close(b, bbox(-half, -half, half, half)), "{b:?}");
    let circle = Contour::circle(o, mm(50.0));
    assert_eq!(circle.bbox(), bbox(-50.0, -50.0, 50.0, 50.0));
    for (start_angle, sweep, want) in [
        (30.0, 120.0, bbox(-0.866_025, 0.5, 0.866_025, 1.0)),
        (150.0, -120.0, bbox(-0.866_025, 0.5, 0.866_025, 1.0)),
        (10.0, 20.0, bbox(0.866_025, 0.173_648, 0.984_808, 0.5)),
        (200.0, 350.0, bbox(-1.0, -1.0, 1.0, 1.0)),
        (13.0, -720.0, bbox(-1.0, -1.0, 1.0, 1.0)),
    ] {
        let b = arc(o, start_angle, sweep).bbox();
        assert!(close(b, want), "{start_angle} {sweep}: {b:?}");
    }
    let bezier = |p: [(f64, f64); 4]| {
        Shape::Bezier {
            points: p.map(|p| Point::from_mm(p.0, p.1)),
        }
        .bbox()
    };
    let hump = bezier([(0.0, 0.0), (0.0, 10.0), (10.0, 10.0), (10.0, 0.0)]);
    assert_eq!(hump, bbox(0.0, 0.0, 10.0, 7.5));
    // An S turns twice in y; a straight one not at all.
    let s = bezier([(0.0, 0.0), (1.0, 6.0), (2.0, -6.0), (3.0, 0.0)]);
    assert!(close(s, bbox(0.0, -1.732_051, 3.0, 1.732_051)), "{s:?}");
    let straight = bezier([(0.0, 0.0), (1.0, 1.0), (2.0, 2.0), (3.0, 3.0)]);
    assert_eq!(straight, bbox(0.0, 0.0, 3.0, 3.0));
}

/// MG8-12: an angle that is not finite counts as 0.
#[test]
fn non_finite_angles_count_as_zero() {
    let at = Point::from_mm(50.0, 40.0);
    let rect = Shape::Rect {
        min: at,
        max: Point::from_mm(51.0, 42.0),
        corner_radius: 0,
    };
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(at.rotated(Point::ZERO, bad), at);
        assert_eq!(rect.mapped(|p| p, bad, false), rect);
        assert_eq!(ellipse(at, bad).bbox(), ellipse(at, 0.0).bbox());
        for (got, want) in [
            (arc(at, bad, 90.0), arc(at, 0.0, 90.0)),
            (ellipse(at, bad), ellipse(at, 0.0)),
        ] {
            for mirrored in [false, true] {
                assert_eq!(
                    got.mapped(|p| p, 0.0, mirrored),
                    want.mapped(|p| p, 0.0, mirrored)
                );
            }
            for (sx, sy) in [(1.0, 1.0), (-2.0, 2.0), (2.0, 1.0)] {
                assert_eq!(got.scaled(sx, sy, 1000.0), want.scaled(sx, sy, 1000.0));
            }
        }
    }
}

/// MG8-13: a quarter turn with a rounding error on either side keeps a rectangle.
#[test]
fn a_rectangle_stays_one_near_a_quarter_turn() {
    let rect = Shape::Rect {
        min: Point::ZERO,
        max: Point::from_mm(2.0, 1.0),
        corner_radius: 0,
    };
    let turned = |a: f64| rect.mapped(|p| p.rotated(Point::ZERO, a), a, false);
    let quarter = 90.0f64;
    for a in [
        quarter.next_up(),
        quarter.next_down(),
        -1e-15,
        360.0f64.next_down(),
    ] {
        assert!(matches!(turned(a), Shape::Rect { .. }), "{a}");
    }
    assert!(matches!(turned(89.99), Shape::Polygon(_)));
}

/// MG8-14: the finer the tolerance, the more chords.
#[test]
fn arc_steps_do_not_fall_with_the_tolerance() {
    let mut last = 0;
    for tolerance in [
        1e6,
        1e5,
        1e4,
        1e3,
        100.0,
        1.0,
        1e-2,
        1e-9,
        1e-300,
        0.0,
        -1.0,
        f64::NAN,
    ] {
        let steps = arc_steps(50e6, 360.0, tolerance);
        assert!(steps >= last, "{tolerance}: {steps} after {last}");
        last = steps;
    }
    assert_eq!(last, 720);
}

/// MG8-16: the closing vertex is never repeated.
#[test]
fn a_contour_closed_twice_flattens_once() {
    let p = [(0, 0), (10, 0), (10, 10), (0, 0), (0, 0)].map(|p| Point::new(p.0, p.1));
    let c = Contour {
        start: p[0],
        segments: p[1..].iter().map(|&to| PathSegment::Line { to }).collect(),
    };
    assert_eq!(c.flatten(1000.0), p[..3]);
}

/// FZ8-15: more than a full turn is one full turn, not chords across the circle.
#[test]
fn a_huge_sweep_is_one_turn() {
    let from = Point::from_mm(5.0, 0.0);
    for sweep in [3.5e38, -3.5e38, 400.0] {
        let mut out = vec![from];
        flatten_arc_into(&mut out, Point::ZERO, from, sweep, 1000.0);
        let area = signed_area(&out) / 1e12 * f64::signum(sweep);
        assert!((area - 78.54).abs() < 0.05, "{sweep}: {area}");
        let length: f64 = out.windows(2).map(|w| w[0].distance(w[1])).sum();
        assert!((length / 1e6 - 31.416).abs() < 0.01, "{sweep}: {length}");
    }
}

/// MG8-7: neither a long straight run nor many vanishing edges take quadratic time.
#[test]
fn inset_is_not_quadratic() {
    let n = 40_000;
    let mut p: Vec<Point> = (0..n)
        .map(|i| {
            let a = std::f64::consts::PI * f64::from(i) / f64::from(n);
            Point::from_mm(1000.0 * a.cos(), 1000.0 * a.sin())
        })
        .collect();
    p.extend((0..n).map(|i| Point::new(-1_000_000_000 + i64::from(i) * 1000, 0)));
    let t = Instant::now();
    let out = inset_points(&p, 1000).expect("a half disc");
    assert!(out.len() > 30_000, "{}", out.len());
    // Small half circles that close up as the edge moves.
    let bumps = 4_000;
    let mut p = Vec::new();
    for k in 0..bumps {
        for j in 0..=10 {
            let a = std::f64::consts::PI * (1.0 - f64::from(j) / 10.0);
            let x = f64::from(k) * 2.0 + 1.0 + a.cos();
            p.push(Point::from_mm(x, a.sin()));
        }
    }
    p.push(Point::from_mm(f64::from(bumps) * 2.0, -50.0));
    p.push(Point::from_mm(0.0, -50.0));
    p.reverse();
    let _ = inset_points(&p, mm(1.2));
    assert!(t.elapsed().as_secs_f64() < 15.0, "{:?}", t.elapsed());
}

/// MG8-7: the results are those of the plain algorithm, which computes everything each time.
#[test]
fn inset_matches_the_plain_algorithm() {
    let mut seed = 99u64;
    let mut below = |n: i64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as i64 % n
    };
    let (mut some, mut none) = (0, 0);
    for round in 0..4_000 {
        // Loops round the origin, half of them on a coarse grid (collinear and repeated points,
        // tabs, spikes).
        let n = 3 + below(14);
        let grid = if round % 2 == 0 { 500_000.0 } else { 1.0 };
        let p: Vec<Point> = (0..n)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / n as f64;
                let r = 1.0 + below(5_000_000) as f64;
                let snap = |v: f64| (v / grid).round() * grid;
                Point::from_f64(snap(r * a.cos()), snap(r * a.sin()))
            })
            .collect();
        let distance = below(1_500_000) - 500_000;
        let got = inset_points(&p, distance);
        assert_eq!(got, plain_inset(&p, distance), "{distance} {p:?}");
        if got.is_some() {
            some += 1;
        } else {
            none += 1;
        }
    }
    assert!(some > 200 && none > 200, "{some} {none}");
}

/// [`inset_points`] without its bookkeeping: what it did before it was made fast.
fn plain_inset(points: &[Point], distance: i64) -> Option<Vec<Point>> {
    type V = (f64, f64);
    let cross = |a: V, b: V| a.0 * b.1 - a.1 * b.0;
    let dot = |a: V, b: V| a.0 * b.0 + a.1 * b.1;
    let mut pts = points.to_vec();
    pts.dedup();
    while pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    while pts.len() >= 3 {
        let n = pts.len();
        let flat = (0..n).find(|&i| {
            let (ab, bc) = (pts[i] - pts[(i + n - 1) % n], pts[(i + 1) % n] - pts[i]);
            i128::from(ab.x) * i128::from(bc.y) == i128::from(ab.y) * i128::from(bc.x)
        });
        let Some(i) = flat else { break };
        pts.remove(i);
    }
    let area = signed_area(&pts);
    if area.abs() < 0.5 {
        return None;
    }
    if distance == 0 {
        return Some(pts);
    }
    let (d, ccw, n) = (distance as f64, area > 0.0, pts.len());
    let mut lines: Vec<(V, V)> = (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
            let len = dx.hypot(dy);
            let u = (dx / len, dy / len);
            let inward = if ccw { (-u.1, u.0) } else { (u.1, -u.0) };
            ((a.x as f64 + inward.0 * d, a.y as f64 + inward.1 * d), u)
        })
        .collect();
    'again: loop {
        let n = lines.len();
        if n < 3 {
            return None;
        }
        let mut verts: Vec<V> = Vec::new();
        for k in 0..n {
            let before = (k + n - 1) % n;
            let ((pa, ua), (pb, ub)) = (lines[before], lines[k]);
            let den = cross(ua, ub);
            if den.abs() >= 1e-12 {
                let t = cross((pb.0 - pa.0, pb.1 - pa.1), ub) / den;
                verts.push((pa.0 + ua.0 * t, pa.1 + ua.1 * t));
            } else if dot(ua, ub) < 0.0 {
                lines.remove(before.max(k));
                lines.remove(before.min(k));
                continue 'again;
            } else {
                verts.push(pb);
            }
        }
        let (worst, len) = (0..n)
            .map(|k| {
                let (a, b) = (verts[k], verts[(k + 1) % n]);
                (k, dot((b.0 - a.0, b.1 - a.1), lines[k].1))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        if len <= 1e-6 {
            lines.remove(worst);
            continue;
        }
        let mut out = Vec::new();
        for k in 0..n {
            let (v, before) = (verts[k], (k + n - 1) % n);
            let (ua, ub) = (lines[before].1, lines[k].1);
            let turn = cross(ua, ub);
            let cos_half = f64::midpoint(1.0, dot(ua, ub)).max(0.0).sqrt();
            let sin_half = f64::midpoint(1.0, -dot(ua, ub)).max(0.0).sqrt();
            let limit = 2.0 * d.abs();
            if d < 0.0 && turn.abs() > 0.0 && (turn > 0.0) == ccw && d.abs() > limit * cos_half {
                let near = |j: usize| {
                    let (a, b) = (verts[j], verts[(j + 1) % n]);
                    (b.0 - a.0).hypot(b.1 - a.1) / 2.0
                };
                let back = ((d.abs() / cos_half - limit) / sin_half)
                    .min(near(before))
                    .min(near(k));
                out.push(Point::from_f64(v.0 - ua.0 * back, v.1 - ua.1 * back));
                out.push(Point::from_f64(v.0 + ub.0 * back, v.1 + ub.1 * back));
            } else {
                out.push(Point::from_f64(v.0, v.1));
            }
        }
        out.dedup();
        let a = signed_area(&out);
        return (a.abs() >= 1.0 && (a > 0.0) == ccw).then_some(out);
    }
}

/// FZ8-14: no coordinate, size or angle makes a helper panic.
#[test]
fn extreme_numbers_do_not_panic() {
    let ends = [i64::MIN, -1, 0, 1_000_000, i64::MAX];
    let angles = [0.0, 33.0, -720.0, 1e300, f64::NAN, f64::INFINITY];
    for (a, b) in ends.iter().flat_map(|&a| ends.map(|b| (a, b))) {
        let (p, q) = (Point::new(a, b), Point::new(b, a));
        let _ = (p + q, p - q, -p, p.angle_from(q), p.distance(q));
        let _ = circle_through(p, q, Point::ZERO);
        let _ = inset_points(&[p, q, Point::ZERO], a);
        let mut shapes = vec![
            Shape::arc_through(p, q, p),
            Shape::arc_through(p, q, Point::ZERO),
            Shape::arc_from_points(p, q, Point::ZERO, true),
            Shape::Circle {
                center: p,
                radius: a,
            },
            Shape::Polygon(Polygon::simple(Contour::circle(p, b))),
            Shape::Polygon(Polygon::simple(Contour::rounded_rect(p, q, b))),
            Shape::Bezier {
                points: [p, q, Point::ZERO, q],
            },
        ];
        for angle in angles {
            shapes.push(Shape::Arc {
                center: p,
                radius: b,
                start_angle: angle,
                sweep: angle,
            });
            shapes.push(Shape::Ellipse {
                center: p,
                radius_x: a,
                radius_y: b,
                rotation: angle,
            });
        }
        for s in &shapes {
            let _ = (s.bbox(), s.translated(q));
            let _ = s.scaled(2.0, -1.0, 1000.0).bbox();
            for angle in angles {
                let _ = s.mapped(|v| v.rotated(q, angle), angle, true).bbox();
            }
        }
    }
}

/// MG8-15: an embedded model whose base64 text is cut off is an error, not a shorter model.
#[cfg(feature = "serde")]
#[test]
fn cut_off_base64_is_an_error() {
    let read = |data: &str| {
        let json = format!(r#"{{"kind":"embedded","name":"a","format":"step","data":"{data}"}}"#);
        serde_json::from_str::<ecad_model::board::ModelSource>(&json)
    };
    assert!(read("TWFu").is_ok(), "{:?}", read("TWFu"));
    assert!(read("TWE").is_ok(), "{:?}", read("TWE"));
    assert!(read("TWFuT").is_err(), "{:?}", read("TWFuT"));
}

#[test]
fn an_area_does_not_depend_on_where_the_shape_lies() {
    // Coordinates of 100 mm multiply to more than a float can hold to the last digit.
    let (w, h) = (300_002, 500_006);
    let corners = [(0, 0), (w, 0), (w, h), (0, h)];
    for (x, y) in [
        (0, 0),
        (mm(123.456_789), mm(-98.765_431)),
        (-1_999_999_999, 1_999_999_997),
    ] {
        let mut ring = corners.map(|(dx, dy)| Point::new(x + dx, y + dy));
        assert_eq!(signed_area(&ring), w as f64 * h as f64, "at {x}, {y}");
        ring.reverse();
        assert_eq!(signed_area(&ring), -(w as f64 * h as f64), "at {x}, {y}");
    }
}
