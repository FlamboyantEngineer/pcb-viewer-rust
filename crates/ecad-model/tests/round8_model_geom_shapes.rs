//! Shape helpers: boxes, arcs, transforms, inset, JSON.

use std::time::Instant;

use ecad_model::geometry::{Point, Shape, inset_points, mm, signed_area};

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
