//! One rule for filled polygons in every view: the inside of the outline by non-zero
//! winding, less the inside of every hole.

use std::time::{Duration, Instant};

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::tess::Mesh2;
use ecad_draw::{DrawLayer, Item, LayerKind, Owner, Prim, Pt, Rgba, point_in_ring};
use ecad_model::Board;
use ecad_model::board::{Graphic, Pad, PadShape, Via, ViaMask, ViaProtection, Zone};
use ecad_model::geometry::{Contour, Coord, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan};

fn p(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

/// The colours of the triangles over `at`, one per coat.
fn coats(mesh: &Mesh2, at: Pt) -> Vec<Rgba> {
    let cross = |a: Pt, b: Pt| (b[0] - a[0]) * (at[1] - a[1]) - (at[0] - a[0]) * (b[1] - a[1]);
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            let s = [cross(a, b), cross(b, c), cross(c, a)];
            s.iter().all(|d| *d > 0.0) || s.iter().all(|d| *d < 0.0)
        })
        .map(|t| mesh.colors[t[0] as usize])
        .collect()
}

fn layer(items: Vec<Item>) -> DrawLayer {
    let red = Rgba::hex(0xff_0000);
    let mut l = DrawLayer::new("top_copper", "c", LayerKind::Copper, red, true);
    l.items = items;
    l
}

fn added(l: &DrawLayer) -> Mesh2 {
    let mut m = Mesh2::default();
    for i in &l.items {
        m.add(&i.prim, l.color);
    }
    m
}

fn square(x: f32, y: f32, w: f32) -> Vec<Pt> {
    vec![[x, y], [x + w, y], [x + w, y + w], [x, y + w]]
}

fn contour(ring: &[Pt]) -> Contour {
    let points: Vec<Point> = ring
        .iter()
        .map(|q| p(f64::from(q[0]), f64::from(q[1])))
        .collect();
    Contour::from_points(&points)
}

fn filled(shape: Shape) -> Graphic {
    Graphic {
        layer: Layer::TOP_COPPER,
        shape,
        stroke: Stroke {
            width: -1,
            ..Stroke::default()
        },
        filled: true,
        component: None,
        net: None,
        clear: false,
        keepout: None,
        id: None,
    }
}

fn zone(layer: Layer, net: usize, outline: Contour, priority: i32) -> Zone {
    Zone {
        layer,
        net: Some(net),
        outline,
        fill: vec![],
        priority,
        holes: vec![],
        keepout: None,
        component: None,
        name: None,
        id: None,
        settings: None,
    }
}

/// Outline and holes, and points that must or must not be copper.
type Case = (&'static str, Vec<Vec<Pt>>, Vec<(Pt, bool)>);

fn cases() -> Vec<Case> {
    let pentagram: Vec<Pt> = (0..5)
        .map(|i| {
            let a = (90.0 + 144.0 * i as f32).to_radians();
            [5.0 + 4.0 * a.cos(), 5.0 + 4.0 * a.sin()]
        })
        .collect();
    let mut turned = square(4.0, 4.0, 4.0);
    turned.reverse();
    vec![
        (
            "a bow-tie",
            vec![vec![[0.0, 0.0], [4.0, 2.0], [4.0, 0.0], [0.0, 2.0]]],
            vec![
                ([0.3, 1.0], true),
                ([3.7, 1.0], true),
                ([2.0, 0.2], false),
                ([2.0, 1.8], false),
            ],
        ),
        (
            "a bow-tie with a point where it crosses",
            vec![vec![
                [0.0, 0.0],
                [2.0, 1.0],
                [4.0, 2.0],
                [4.0, 0.0],
                [2.0, 1.0],
                [0.0, 2.0],
            ]],
            vec![([0.3, 1.0], true), ([3.7, 1.0], true), ([2.0, 0.2], false)],
        ),
        (
            "a five-pointed star, whose middle is wound twice",
            vec![pentagram],
            vec![([5.1, 5.0], true), ([5.0, 8.0], true), ([5.0, 1.5], false)],
        ),
        (
            "holes that overlap",
            vec![
                square(0.0, 0.0, 10.0),
                square(2.0, 2.0, 4.0),
                square(4.0, 4.0, 4.0),
            ],
            vec![
                ([5.1, 5.0], false),
                ([3.1, 3.0], false),
                ([7.1, 7.0], false),
                ([1.1, 1.0], true),
            ],
        ),
        (
            "holes that overlap and wind opposite ways",
            vec![square(0.0, 0.0, 10.0), square(2.0, 2.0, 4.0), turned],
            vec![([5.1, 5.0], false), ([3.1, 3.0], false), ([1.1, 1.0], true)],
        ),
        (
            "a hole given twice",
            vec![
                square(0.0, 0.0, 10.0),
                square(2.0, 2.0, 4.0),
                square(2.0, 2.0, 4.0),
            ],
            vec![([4.1, 4.0], false), ([1.1, 1.0], true)],
        ),
        (
            "a hole in a hole",
            vec![
                square(0.0, 0.0, 10.0),
                square(2.0, 2.0, 6.0),
                square(4.0, 4.0, 2.0),
            ],
            vec![([5.1, 5.0], false), ([3.1, 3.0], false), ([1.1, 1.0], true)],
        ),
        (
            "holes across the edge and beside the outline",
            vec![
                square(0.0, 0.0, 10.0),
                square(8.0, 2.0, 4.0),
                square(12.0, 7.0, 2.0),
            ],
            vec![
                ([9.1, 3.0], false),
                ([11.1, 3.0], false),
                ([13.1, 8.0], false),
                ([7.1, 3.0], true),
            ],
        ),
    ]
}

#[test]
fn polygons_that_cross_or_overlap_cover_the_same_area_everywhere() {
    for (name, rings, points) in cases() {
        // A display list a caller made: every mesh.
        let raw = layer(vec![Item::new(Prim::Fill {
            rings: rings.clone(),
        })]);
        // The same polygon as a graphic, a zone fill and a custom pad of a board. The display
        // list is then right for renderers that fill by the even-odd rule, too.
        let polygon = Polygon {
            outline: contour(&rings[0]),
            holes: rings[1..].iter().map(|r| contour(r)).collect(),
        };
        let mut graphic = Board::default();
        graphic
            .graphics
            .push(filled(Shape::Polygon(polygon.clone())));
        let mut pour = Board::default();
        let mut z = zone(Layer::TOP_COPPER, 0, polygon.outline.clone(), 0);
        z.fill = vec![polygon.clone()];
        pour.zones.push(z);
        let mut pad = Board::default();
        pad.pads.push(Pad {
            size: Size::new(mm(1.0), mm(1.0)),
            shape: PadShape::Custom {
                polygons: vec![polygon],
            },
            copper: Some(LayerSpan::THROUGH),
            ..Pad::default()
        });
        let mut layers = vec![("raw", raw)];
        for (what, b) in [("graphic", graphic), ("zone", pour), ("pad", pad)] {
            let d = board_drawing(&b, &BoardOptions::default());
            let l = d.layer("top_copper").expect("copper").clone();
            for (at, copper) in &points {
                let odd = l
                    .items
                    .iter()
                    .filter_map(|i| match &i.prim {
                        Prim::Fill { rings } => Some(rings),
                        _ => None,
                    })
                    .filter(|r| r.iter().filter(|r| point_in_ring(r, *at)).count() % 2 == 1)
                    .count();
                assert_eq!(odd, usize::from(*copper), "{name}, {what}: list at {at:?}");
            }
            layers.push((what, l));
        }
        for (what, l) in &layers {
            let (coat, plain) = (Mesh2::board_layer(l), added(l));
            for (at, copper) in &points {
                let want = usize::from(*copper);
                assert_eq!(coats(&coat, *at).len(), want, "{name}, {what}: coat {at:?}");
                assert_eq!(
                    coats(&plain, *at).len(),
                    want,
                    "{name}, {what}: mesh {at:?}"
                );
            }
        }
    }
}

#[test]
fn a_crossing_zone_is_picked_where_it_has_copper() {
    for (name, rings, points) in cases() {
        let mut b = Board::default();
        let mut z = zone(Layer::TOP_COPPER, 0, contour(&rings[0]), 0);
        z.fill = vec![Polygon {
            outline: contour(&rings[0]),
            holes: rings[1..].iter().map(|r| contour(r)).collect(),
        }];
        b.zones.push(z);
        let d = board_drawing(&b, &BoardOptions::default());
        for (at, copper) in points {
            let hit = d.hit(at, 0.0, |l| l.visible).contains(&Owner::Zone(0));
            assert_eq!(hit, copper, "{name}: {at:?}");
        }
    }
}

/// A hole joined to the outline by a cut (how fills without holes are often stored) touches
/// itself but does not cross: it stays the one ring it is.
#[test]
fn a_ring_that_only_touches_itself_keeps_its_points() {
    let ring = vec![
        [0.0, 0.0],
        [10.0, 0.0],
        [10.0, 5.0],
        [7.0, 5.0],
        [7.0, 3.0],
        [3.0, 3.0],
        [3.0, 7.0],
        [7.0, 7.0],
        [7.0, 5.0],
        [10.0, 5.0],
        [10.0, 10.0],
        [0.0, 10.0],
    ];
    let mut b = Board::default();
    let shape = Shape::Polygon(Polygon::simple(contour(&ring)));
    b.graphics.push(filled(shape));
    let d = board_drawing(&b, &BoardOptions::default());
    let l = d.layer("top_copper").expect("copper");
    let [
        Item {
            prim: Prim::Fill { rings },
            ..
        },
    ] = &l.items[..]
    else {
        panic!("{:?}", l.items);
    };
    assert_eq!(rings, &vec![ring]);
    let m = Mesh2::board_layer(l);
    assert_eq!(coats(&m, [5.1, 5.0]).len(), 0);
    assert_eq!(coats(&m, [8.1, 4.0]).len(), 1);
}

const PLANE: Layer = Layer::Copper(1);

fn plane_board() -> Board {
    Board {
        copper_layer_count: 4,
        negative_planes: vec![PLANE],
        ..Board::default()
    }
}

fn plane_layer(b: &Board) -> DrawLayer {
    let d = board_drawing(b, &BoardOptions::default());
    d.layer("inner1_copper").expect("the plane").clone()
}

/// Without a board outline, too, a plane cut in two is two pieces of copper.
#[test]
fn both_halves_of_a_split_plane_are_drawn_without_an_outline() {
    let mut b = plane_board();
    let rect = |x0, y0, x1, y1| Contour::rect(p(x0, y0), p(x1, y1));
    b.zones.push(zone(PLANE, 0, rect(0.0, 0.0, 30.0, 10.0), 0));
    b.zones
        .push(zone(PLANE, 1, rect(12.0, -1.0, 15.0, 11.0), 1));
    let l = plane_layer(&b);
    let m = Mesh2::board_layer(&l);
    for x in [5.0, 13.0, 25.0] {
        assert_eq!(coats(&m, [x, 5.1]).len(), 1, "x = {x}");
    }
    for i in &l.items {
        assert!(
            matches!(&i.prim, Prim::Fill { rings } if rings.len() == 1),
            "{i:?}"
        );
    }
}

/// The zones of a negative plane follow the same rule, and so does the net found at a via.
#[test]
fn plane_zones_that_cross_themselves_are_drawn_by_the_same_rule() {
    for outlined in [false, true] {
        for (name, rings, points) in cases() {
            let mut b = plane_board();
            if outlined {
                b.outlines.push(Contour::rect(p(-5.0, -5.0), p(20.0, 20.0)));
            }
            let mut z = zone(PLANE, 0, contour(&rings[0]), 0);
            z.holes = rings[1..].iter().map(|r| contour(r)).collect();
            b.zones.push(z);
            let m = Mesh2::board_layer(&plane_layer(&b));
            for (at, copper) in points {
                let n = coats(&m, at).len();
                assert_eq!(n, usize::from(copper), "{name}: {at:?}");
                b.vias = vec![Via {
                    position: p(f64::from(at[0]), f64::from(at[1])),
                    diameter: mm(0.2),
                    drill: mm(0.1),
                    net: Some(0),
                    span: LayerSpan::THROUGH,
                    mask: [ViaMask::Covered; 2],
                    layer_diameters: vec![],
                    protection: ViaProtection::default(),
                    component: None,
                    id: None,
                }];
                let plane = ecad_draw::board::negative_plane(&b, PLANE).expect("a plane");
                assert_eq!(plane.antipads.is_empty(), copper, "{name}: via {at:?}");
            }
        }
    }
}

/// Zones that lie apart are not compared outline by outline, and each is drawn as it is.
#[test]
fn a_plane_of_many_zones_that_lie_apart_is_drawn_quickly() {
    let (cols, rows) = (30, 20);
    let mut b = plane_board();
    b.outlines
        .push(Contour::rect(p(-1.0, -1.0), p(200.0, 200.0)));
    for i in 0..cols * rows {
        let (x, y) = (f64::from(i % cols) * 5.0, f64::from(i / cols) * 5.0);
        let outline = Contour::rounded_rect(p(x, y), p(x + 4.0, y + 4.0), mm(1.0));
        b.zones.push(zone(PLANE, i as usize, outline, 0));
    }
    let t = Instant::now();
    let l = plane_layer(&b);
    let took = t.elapsed();
    assert_eq!(l.items.len(), (cols * rows) as usize);
    // Every pair of outlines against each other took close to a minute in a debug build.
    assert!(took < Duration::from_secs(12), "{took:?}");
}

/// A zone beside the board, in a cut-out or across the edge is cut to the board.
#[test]
fn plane_zones_end_at_the_board() {
    let mut b = plane_board();
    let rect = |x: f64, y: f64, w: f64| Contour::rect(p(x, y), p(x + w, y + w));
    b.outlines.push(rect(0.0, 0.0, 20.0));
    b.cutouts.push(rect(5.0, 5.0, 10.0));
    for (i, z) in [
        rect(30.0, 0.0, 5.0),
        rect(8.0, 8.0, 2.0),
        rect(1.0, 1.0, 2.0),
        rect(17.0, 17.0, 5.0),
    ]
    .into_iter()
    .enumerate()
    {
        b.zones.push(zone(PLANE, i, z, 0));
    }
    let m = Mesh2::board_layer(&plane_layer(&b));
    for (at, n) in [
        ([32.1, 2.0], 0),
        ([9.1, 9.0], 0),
        ([2.1, 2.0], 1),
        ([18.1, 18.0], 1),
        ([21.1, 21.0], 0),
    ] {
        assert_eq!(coats(&m, at).len(), n, "{at:?}");
    }
}

/// A pour whose holes are joined to its edge by cuts costs its own size.
#[test]
fn a_pour_with_its_holes_joined_by_cuts_is_quick() {
    let (cols, rows) = (60, 40);
    let mut ring: Vec<Pt> = vec![[0.0, 0.0]];
    // One comb of cuts per row, from the left edge through every hole of the row.
    for y in 0..rows {
        let y = y as f32 * 2.0 + 1.0;
        let mut back = Vec::new();
        ring.push([0.0, y]);
        for x in 0..cols {
            let x = x as f32 * 2.0 + 1.0;
            ring.extend([[x - 0.5, y], [x, y - 0.5], [x + 0.5, y]]);
            back.extend([[x + 0.5, y], [x, y + 0.5], [x - 0.5, y]]);
        }
        back.dedup();
        ring.extend(back.chunks(3).rev().flat_map(|c| c.iter().copied()));
        ring.push([0.0, y]);
    }
    let (w, h) = (cols as f32 * 2.0, rows as f32 * 2.0);
    ring.extend([[0.0, h], [w, h], [w, 0.0]]);
    let mut b = Board::default();
    let shape = Shape::Polygon(Polygon::simple(contour(&ring)));
    b.graphics.push(filled(shape));
    let t = Instant::now();
    let d = board_drawing(&b, &BoardOptions::default());
    let l = d.layer("top_copper").expect("copper");
    let m = Mesh2::board_layer(l);
    let took = t.elapsed();
    assert_eq!(coats(&m, [3.05, 3.02]).len(), 0);
    assert_eq!(coats(&m, [2.05, 2.02]).len(), 1);
    assert_eq!(l.items.len(), 1);
    assert!(took < Duration::from_secs(12), "{took:?}");
}

/// Coordinates at the ends of the number range draw without a panic, and every vertex is a
/// number.
#[test]
fn coordinates_at_the_ends_of_the_range_draw() {
    for v in [Coord::MIN, Coord::MAX, -100_000_000_000, 100_000_000_000] {
        let mut b = plane_board();
        let far = Point::new(v, v);
        b.outlines.push(Contour::rect(p(0.0, 0.0), p(10.0, 10.0)));
        b.zones
            .push(zone(PLANE, 0, contour(&square(1.0, 1.0, 5.0)), 0));
        let tri = Contour::from_points(&[p(0.0, 0.0), p(5.0, 0.0), far]);
        b.zones.push(zone(PLANE, 1, tri.clone(), 1));
        b.graphics
            .push(filled(Shape::Polygon(Polygon::simple(tri))));
        b.graphics.push(filled(Shape::Rect {
            min: Point::ZERO,
            max: far,
            corner_radius: 0,
        }));
        b.graphics.push(filled(Shape::Bezier {
            points: [Point::ZERO, far, p(1.0, 1.0), far],
        }));
        b.graphics.push(filled(Shape::Ellipse {
            center: far,
            radius_x: v,
            radius_y: mm(1.0),
            rotation: 30.0,
        }));
        b.graphics.push(filled(Shape::Circle {
            center: far,
            radius: v,
        }));
        b.graphics.push(filled(Shape::Line {
            start: Point::ZERO,
            end: far,
        }));
        for g in &mut b.graphics {
            g.stroke.width = v;
        }
        let d = board_drawing(&b, &BoardOptions::default());
        for l in &d.layers {
            for m in [Mesh2::board_layer(l), added(l)] {
                assert!(
                    m.positions.iter().flatten().all(|v| v.is_finite()),
                    "{v}: {}",
                    l.key
                );
            }
        }
    }
}
