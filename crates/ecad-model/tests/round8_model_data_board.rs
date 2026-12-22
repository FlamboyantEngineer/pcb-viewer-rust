//! Corner cases of the board model: pad margins, bounds, angles that are not finite and nets.
use ecad_model::board::*;
use ecad_model::geometry::*;
use ecad_model::layer::*;
use ecad_model::outline::point_in_polygon;

const MM2: f64 = 1e12;

fn pad(shape: PadShape, w: f64, h: f64) -> Pad {
    Pad {
        shape,
        size: Size::new(mm(w), mm(h)),
        ..Pad::default()
    }
}

fn grown(p: &Pad, margin: f64) -> Vec<Polygon> {
    p.placed_polygons(&p.surface_geometry(Side::Top), mm(margin))
}

fn area(polys: &[Polygon]) -> f64 {
    polys
        .iter()
        .map(|p| {
            p.outline.signed_area().abs()
                - p.holes.iter().map(|h| h.signed_area().abs()).sum::<f64>()
        })
        .sum::<f64>()
        / MM2
}

fn covers(polys: &[Polygon], x: f64, y: f64) -> bool {
    let p = Point::from_mm(x, y);
    let inside = |c: &Contour| point_in_polygon(p, &c.flatten(100.0));
    polys
        .iter()
        .any(|q| inside(&q.outline) != q.holes.iter().any(inside))
}

/// Whether two edges of a closed loop cross at an inner point of both.
fn crosses(ring: &[Point]) -> bool {
    let side = |a: Point, b: Point, p: Point| {
        (b.x - a.x) as f64 * (p.y - a.y) as f64 - (b.y - a.y) as f64 * (p.x - a.x) as f64
    };
    let edge = |i: usize| (ring[i], ring[(i + 1) % ring.len()]);
    (0..ring.len()).any(|i| {
        (i + 1..ring.len()).any(|j| {
            let ((a, b), (c, d)) = (edge(i), edge(j));
            side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
        })
    })
}

/// Every edge of `moved` is parallel to an edge of `copper` and `distance` nanometres outside it.
fn assert_edges_moved(copper: &[Point], moved: &[Point], distance: f64) {
    for (i, &a) in moved.iter().enumerate() {
        let b = moved[(i + 1) % moved.len()];
        let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
        let len = dx.hypot(dy);
        let found = (0..copper.len()).any(|k| {
            let (p, q) = (copper[k], copper[(k + 1) % copper.len()]);
            let (ex, ey) = ((q.x - p.x) as f64, (q.y - p.y) as f64);
            let e = ex.hypot(ey);
            let turn = (dx * ey - dy * ex) / (len * e);
            let off = ((a.x - p.x) as f64 * ey - (a.y - p.y) as f64 * ex) / e;
            turn.abs() < 1e-4 && dx * ex + dy * ey > 0.0 && (off - distance).abs() < 5.0
        });
        assert!(found, "edge {a:?} {b:?} of {moved:?}");
    }
}

fn trapezoid(delta: f64) -> Pad {
    let delta = Size::new(mm(delta), 0);
    pad(PadShape::Trapezoid { delta }, 1.0, 1.0)
}

#[test]
fn a_margin_moves_every_side_of_a_trapezoid_in_parallel() {
    for (delta, margin) in [
        (0.9, -0.1),
        (1.0, -0.05),
        (0.5, 0.1),
        (0.4, -0.2),
        (-0.4, 0.2),
    ] {
        let p = trapezoid(delta);
        let copper = grown(&p, 0.0)[0].outline.flatten(1.0);
        let got = grown(&p, margin);
        let ring = got[0].outline.flatten(1.0);
        assert!(!crosses(&ring), "{delta} {margin}: {ring:?}");
        assert_edges_moved(&copper, &ring, margin * 1e6);
    }
    // The sharp tips of a triangle are clipped as they grow; its slanted side, from (-0.5, 1)
    // to (0.5, 0), still moves by the margin.
    let got = grown(&trapezoid(1.0), 0.1);
    let reach = got[0]
        .outline
        .flatten(1.0)
        .iter()
        .map(|p| ((p.x + p.y) as f64 - 5e5) / std::f64::consts::SQRT_2)
        .fold(f64::MIN, f64::max);
    assert!((reach - 1e5).abs() < 5.0, "{reach}");
    // The long side keeps its opening after half the mean height is gone.
    let delta = Size::new(mm(0.9), 0);
    let flared = pad(PadShape::Trapezoid { delta }, 10.0, 1.0);
    let rest = grown(&flared, -0.5);
    assert!(area(&rest) > 0.1, "{rest:?}");
    let gone = grown(&trapezoid(0.9), -0.5);
    assert!(gone.is_empty(), "{gone:?}");
}

#[test]
fn a_trapezoid_with_two_margins_never_crosses() {
    for delta in [
        Size::new(mm(0.9), 0),
        Size::new(0, mm(0.9)),
        Size::new(0, -mm(0.9)),
    ] {
        let p = pad(PadShape::Trapezoid { delta }, 1.0, 1.0);
        let c = p.surface_geometry(Side::Top);
        for (x, y) in [(-0.1, -0.2), (-0.2, -0.1), (-0.3, 0.1), (0.1, -0.3)] {
            let got = p.placed_polygons_per_axis(&c, mm(x), mm(y));
            let ring = got[0].outline.flatten(1.0);
            assert!(!crosses(&ring), "{delta:?} {x} {y}: {ring:?}");
            assert!(got[0].outline.signed_area() > 0.0, "{ring:?}");
        }
    }
}

#[test]
fn a_radius_does_not_change_how_four_cut_corners_shrink() {
    let cut = |chamfer: f64, corners: [bool; 4], radius: f64| {
        let shape = PadShape::Chamfered {
            chamfer: mm(chamfer),
            corners,
            corner_radius: mm(radius),
        };
        pad(shape, 1.0, 1.0)
    };
    let sharp = area(&grown(&cut(0.5, [true; 4], 0.0), -0.1));
    let round = area(&grown(&cut(0.5, [true; 4], 0.25), -0.1));
    assert!((sharp - round).abs() < 1e-6, "{sharp} {round}");
    // Three cuts and one round corner.
    let p = cut(0.45, [true, true, true, false], 0.25);
    let copper = grown(&p, 0.0)[0].outline.flatten(1.0);
    for margin in [-0.1, -0.2, -0.3] {
        let exact = signed_area(&inset_points(&copper, mm(-margin)).unwrap()) / MM2;
        let got = area(&grown(&p, margin));
        assert!((got - exact).abs() < 1e-3, "{margin}: {got} {exact}");
    }
    let gone = grown(&p, -0.5);
    assert!(gone.is_empty(), "{gone:?}");
    // Arcs stay while the cuts do not meet.
    let arcs = grown(&p, -0.01);
    let has_arc = arcs[0]
        .outline
        .segments
        .iter()
        .any(|s| matches!(s, PathSegment::Arc { .. }));
    assert!(has_arc, "{arcs:?}");
}

fn custom(ring: &[(f64, f64)]) -> Pad {
    let pts: Vec<Point> = ring.iter().map(|&(x, y)| Point::from_mm(x, y)).collect();
    let polygons = vec![Polygon::simple(Contour::from_points(&pts))];
    pad(PadShape::Custom { polygons }, 0.5, 0.5)
}

/// A 4 mm square with a 2 mm square hole, as one outline that runs through a slit along y = 0.
const KEYHOLE: [(f64, f64); 12] = [
    (2.0, 0.0),
    (2.0, 2.0),
    (-2.0, 2.0),
    (-2.0, -2.0),
    (2.0, -2.0),
    (2.0, 0.0),
    (1.0, 0.0),
    (1.0, -1.0),
    (-1.0, -1.0),
    (-1.0, 1.0),
    (1.0, 1.0),
    (1.0, 0.0),
];

#[test]
fn a_slit_to_a_hole_stays_closed_under_a_margin() {
    // The ring starts anywhere, runs either way, and one wall of the slit may be split.
    let mut variants: Vec<Vec<(f64, f64)>> = (0..KEYHOLE.len())
        .map(|i| [&KEYHOLE[i..], &KEYHOLE[..i]].concat())
        .collect();
    variants.push(KEYHOLE.iter().rev().copied().collect());
    let mut split = KEYHOLE.to_vec();
    split.insert(6, (1.4, 0.0));
    variants.push(split);
    for ring in &variants {
        let p = custom(ring);
        for margin in [0.1, -0.1] {
            let g = grown(&p, margin);
            assert_eq!(g.len(), 1, "{ring:?} {margin}");
            assert_eq!(g[0].holes.len(), 1, "{ring:?} {margin}");
            for (x, y) in [(1.5, 0.03), (1.5, -0.03), (1.5, 0.0001), (1.5, 1.5)] {
                assert!(covers(&g, x, y), "{ring:?} {margin} ({x}, {y})");
            }
            assert!(!covers(&g, 0.0, 0.0), "{ring:?} {margin}");
            let want = (4.0 + 2.0 * margin).powi(2) - (2.0 - 2.0 * margin).powi(2);
            assert!((area(&g) - want).abs() < 1e-6, "{} {want}", area(&g));
        }
        // Copper thinner than twice the shrinking margin is gone.
        let gone = grown(&p, -0.6);
        assert!(gone.is_empty(), "{gone:?}");
        // The authored shape stays as it is without a margin.
        let PadShape::Custom { polygons } = &p.shape else {
            unreachable!()
        };
        assert_eq!(&grown(&p, 0.0), polygons);
    }
}

#[test]
fn slits_to_several_holes_and_islands_are_cut() {
    // Two holes in a row: the second slit starts at the far side of the first hole.
    let chain = [
        (-5.0, -2.0),
        (5.0, -2.0),
        (5.0, 2.0),
        (-5.0, 2.0),
        (-5.0, 0.0),
        (-4.0, 0.0),
        (-4.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
        (1.0, 0.0),
        (1.0, 1.0),
        (4.0, 1.0),
        (4.0, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
        (-1.0, 0.0),
        (-1.0, -1.0),
        (-4.0, -1.0),
        (-4.0, 0.0),
        (-5.0, 0.0),
    ];
    for margin in [0.1, -0.1] {
        let g = grown(&custom(&chain), margin);
        assert_eq!((g.len(), g[0].holes.len()), (1, 2), "{g:?}");
        assert!(covers(&g, 0.0, 0.02) && covers(&g, -4.5, 0.02), "{g:?}");
        assert!(!covers(&g, -2.5, 0.0) && !covers(&g, 2.5, 0.0), "{g:?}");
    }
    // Two squares joined by a line without width are two pieces.
    let pair = [
        (-3.0, -1.0),
        (-1.0, -1.0),
        (-1.0, 0.0),
        (1.0, 0.0),
        (1.0, -1.0),
        (3.0, -1.0),
        (3.0, 1.0),
        (1.0, 1.0),
        (1.0, 0.0),
        (-1.0, 0.0),
        (-1.0, 1.0),
        (-3.0, 1.0),
    ];
    let g = grown(&custom(&pair), 0.1);
    assert_eq!(g.len(), 2, "{g:?}");
    assert!((area(&g) - 2.0 * 2.2 * 2.2).abs() < 1e-6, "{g:?}");
}

#[test]
fn an_angle_that_is_not_finite_counts_as_zero() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mk = |rotation: f64, slot_rotation: f64| {
            let mut p = pad(PadShape::Rect, 2.0, 1.0);
            p.position = Point::from_mm(10.0, 10.0);
            p.rotation = rotation;
            p.drill = Some(Drill {
                diameter: mm(0.5),
                slot_length: Some(mm(1.5)),
                slot_rotation,
                offset: Point::from_mm(0.2, 0.0),
                ..Drill::default()
            });
            p
        };
        let good = mk(0.0, 0.0);
        let hole = |p: &Pad| p.drill.unwrap().contour(p.position, p.rotation);
        for p in [mk(bad, 0.0), mk(0.0, bad), mk(bad, bad)] {
            assert_eq!(grown(&p, 0.0), grown(&good, 0.0));
            assert_eq!(hole(&p), hole(&good));
            let board = |p: Pad| Board {
                pads: vec![p],
                ..Board::default()
            };
            assert_eq!(board(p.clone()).bbox(), board(good.clone()).bbox());
            let land = PadCopper {
                shape: PadShape::Rect,
                size: Size::new(mm(1.0), mm(0.1)),
                offset: Point::from_mm(0.2, 0.0),
            };
            assert!(land.within_hole(&p.drill.unwrap()));
        }
        // A finite slot angle still counts on a pad whose own angle is not.
        assert_eq!(hole(&mk(bad, 90.0)), hole(&mk(0.0, 90.0)));
        let part = |rotation| Component {
            position: Point::from_mm(10.0, 10.0),
            rotation,
            ..Component::default()
        };
        let p = Point::from_mm(1.0, 2.0);
        assert_eq!(part(bad).local_to_board(p), part(0.0).local_to_board(p));
        assert_eq!(part(bad).board_to_local(p), part(0.0).board_to_local(p));
    }
}
