use super::*;
use crate::board::{Drill, Graphic, Jumper, Net, Pad, PadKind, Track, Via, Zone};
use crate::geometry::{Contour, Polygon, Shape, Size, Stroke, mm};
use crate::layer::{Layer, LayerSpan};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

/// A pad of 1 mm on one layer.
fn pad(layer: Layer, x: f64, y: f64) -> Pad {
    Pad {
        kind: PadKind::Smd,
        position: at(x, y),
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(LayerSpan::on(layer)),
        net: Some(0),
        ..Pad::default()
    }
}

/// A pad through the board with a hole of 0.5 mm.
fn through(x: f64, y: f64, plated: bool) -> Pad {
    Pad {
        copper: Some(LayerSpan::THROUGH),
        drill: Some(Drill {
            diameter: mm(0.5),
            plated,
            ..Drill::default()
        }),
        ..pad(TOP, x, y)
    }
}

fn track(layer: Layer, start: Point, end: Point) -> Track {
    Track {
        net: Some(0),
        ..Track::new(layer, mm(0.2), Shape::Line { start, end })
    }
}

fn via(x: f64, y: f64, span: LayerSpan) -> Via {
    Via {
        span,
        net: Some(0),
        ..Via::new(at(x, y), mm(0.6), mm(0.3))
    }
}

fn square(from: (f64, f64), to: (f64, f64)) -> Polygon {
    Polygon::simple(Contour::rect(at(from.0, from.1), at(to.0, to.1)))
}

fn pour(layer: Layer, fill: Vec<Polygon>) -> Zone {
    Zone {
        net: Some(0),
        fill,
        ..Zone::new(layer, Contour::rect(at(-50.0, -50.0), at(50.0, 50.0)))
    }
}

fn board(pads: Vec<Pad>) -> Board {
    let net = |name: &str| Net::new(name);
    Board {
        copper_layer_count: 4,
        nets: vec![net("A"), net("B")],
        pads,
        ..Board::default()
    }
}

fn open(board: &Board) -> Vec<(Point, Point)> {
    let lines = Ratsnest::of(board).open;
    lines.iter().map(|c| (c.from, c.to)).collect()
}

/// PV-RAT-1.1: a line leads to the nearest copper, of the same net only.
#[test]
fn pads_without_copper_between_them_are_joined_by_the_shortest_lines() {
    let mut b = board(vec![
        pad(TOP, 0.0, 0.0),
        pad(BOTTOM, 9.0, 0.0),
        pad(TOP, 4.0, 0.0),
        pad(TOP, 4.0, 3.0),
    ]);
    b.pads[3].net = Some(1);
    let first = (at(0.0, 0.0), at(4.0, 0.0));
    assert_eq!(open(&b), [first, (at(4.0, 0.0), at(9.0, 0.0))]);
    b.pads[2].net = None;
    assert_eq!(open(&b), [(at(0.0, 0.0), at(9.0, 0.0))]);
}

/// PV-RAT-1.2: a line starts at the loose end of a track, and a routed net has none.
#[test]
fn a_track_shortens_the_line_and_a_whole_one_removes_it() {
    let mut b = board(vec![pad(TOP, 0.0, 0.0), pad(TOP, 9.0, 0.0)]);
    b.tracks.push(track(TOP, at(0.0, 0.0), at(6.0, 0.0)));
    assert_eq!(open(&b), [(at(6.0, 0.0), at(9.0, 0.0))]);
    b.tracks.push(track(BOTTOM, at(6.0, 0.0), at(9.0, 0.0)));
    assert_eq!(open(&b).len(), 2, "copper on the other side joins nothing");
    b.tracks[1].layer = TOP;
    assert_eq!(open(&b), []);
    // It touches the pad's edge, not its centre.
    b.tracks[1] = track(TOP, at(6.0, 0.0), at(8.45, 0.0));
    assert_eq!(open(&b), []);
    b.tracks[1] = track(TOP, at(6.0, 0.0), at(8.35, 0.0));
    assert_eq!(open(&b), [(at(8.35, 0.0), at(9.0, 0.0))]);
}

/// PV-RAT-1.2: an arc is copper along its curve.
#[test]
fn an_arc_joins_what_it_passes() {
    let mut b = board(vec![
        pad(TOP, 5.0, 0.0),
        pad(TOP, 0.0, 5.0),
        pad(TOP, -5.0, 0.0),
    ]);
    b.tracks.push(Track {
        shape: Shape::Arc {
            center: at(0.0, 0.0),
            radius: mm(5.0),
            start_angle: 0.0,
            sweep: 180.0,
        },
        ..track(TOP, at(0.0, 0.0), at(0.0, 0.0))
    });
    assert_eq!(open(&b), []);
}

/// PV-RAT-1.3: a via joins the layers of its span and no other.
#[test]
fn a_via_joins_the_layers_that_it_reaches() {
    let mut b = board(vec![pad(TOP, 0.0, 0.0), pad(BOTTOM, 9.0, 0.0)]);
    b.tracks.push(track(TOP, at(0.0, 0.0), at(5.0, 0.0)));
    b.tracks.push(track(BOTTOM, at(5.0, 0.0), at(9.0, 0.0)));
    let middle = at(5.0, 0.0);
    assert_eq!(open(&b), [(middle, middle)], "a line without length");
    b.vias.push(via(5.0, 0.0, LayerSpan::THROUGH));
    assert_eq!(open(&b), []);
    b.vias[0].span = LayerSpan {
        from: TOP,
        to: Layer::Copper(1),
    };
    assert_eq!(open(&b), [(middle, middle)]);
}

/// PV-RAT-1.3: only a plated hole joins the lands of a pad.
#[test]
fn an_unplated_hole_joins_nothing() {
    let mut b = board(vec![
        through(0.0, 0.0, true),
        pad(TOP, 5.0, 0.0),
        pad(BOTTOM, 0.0, 5.0),
    ]);
    b.copper_layer_count = 2;
    b.tracks.push(track(TOP, at(0.0, 0.0), at(5.0, 0.0)));
    b.tracks.push(track(BOTTOM, at(0.0, 0.0), at(0.0, 5.0)));
    assert_eq!(open(&b), []);
    b.pads[0] = through(0.0, 0.0, false);
    assert_eq!(open(&b), [(at(0.0, 0.0), at(0.0, 0.0))]);
}

/// PV-RAT-1.4: a pour joins what lies on its copper, each island for itself.
#[test]
fn the_islands_of_a_pour_are_pieces_of_their_own() {
    let mut b = board(vec![
        pad(TOP, 0.0, 0.0),
        pad(TOP, 9.0, 9.0),
        pad(TOP, 20.0, 5.0),
    ]);
    b.zones
        .push(pour(TOP, vec![square((-1.0, -1.0), (10.0, 10.0))]));
    assert_eq!(open(&b), [(at(10.0, 10.0), at(20.0, 5.0))]);
    // The pour goes round the pad without touching it.
    b.zones[0].fill[0]
        .holes
        .push(Contour::rect(at(8.0, 8.0), at(9.9, 9.9)));
    assert_eq!(open(&b).len(), 2);
    b.zones[0].fill = vec![
        square((-1.0, -1.0), (4.0, 4.0)),
        square((6.0, 6.0), (21.0, 10.0)),
    ];
    assert_eq!(open(&b).len(), 2);
    b.zones[0].fill = Vec::new();
    assert_eq!(open(&b).len(), 2, "an outline alone is no copper");
}

/// PV-RAT-1.4: an island that nothing else is on misses no connection.
#[test]
fn pours_alone_ask_for_no_connection() {
    let mut b = board(vec![pad(TOP, 0.0, 0.0), pad(TOP, 9.0, 0.0)]);
    b.tracks.push(track(TOP, at(0.0, 0.0), at(9.0, 0.0)));
    let island = square((20.0, 20.0), (25.0, 25.0));
    b.zones.push(pour(TOP, vec![island]));
    b.zones
        .push(pour(TOP, vec![square((24.0, 24.0), (30.0, 30.0))]));
    assert_eq!(open(&b), []);
    b.vias.push(via(22.0, 22.0, LayerSpan::THROUGH));
    assert_eq!(open(&b).len(), 1);
}

/// PV-RAT-1.4: a negative plane is copper as far as its outline, and lines on it are gaps.
#[test]
fn a_negative_plane_joins_the_holes_through_it() {
    let plane = Layer::Copper(1);
    let mut b = board(vec![through(0.0, 0.0, true), through(9.0, 0.0, true)]);
    b.zones.push(pour(plane, Vec::new()));
    assert_eq!(open(&b).len(), 1);
    b.negative_planes.push(plane);
    assert_eq!(open(&b), []);
    b.zones.clear();
    b.tracks.push(track(plane, at(0.0, 0.0), at(9.0, 0.0)));
    assert_eq!(open(&b).len(), 1);
}

/// PV-RAT-1.4: a hole in a split of another net is isolated from the plane around it, as it is drawn.
#[test]
fn a_split_isolates_the_holes_in_it() {
    let plane = Layer::Copper(1);
    let split = |net, half: f64| Zone {
        net: Some(net),
        ..Zone::new(
            plane,
            Contour::rect(at(9.0 - half, -half), at(9.0 + half, half)),
        )
    };
    let mut b = board(vec![through(0.0, 0.0, true), through(9.0, 0.0, true)]);
    b.vias.push(via(20.0, 0.0, LayerSpan::THROUGH));
    b.negative_planes.push(plane);
    b.zones = vec![pour(plane, Vec::new()), split(1, 4.0)];
    assert_eq!(open(&b), [(at(0.0, 0.0), at(9.0, 0.0))]);
    let pads = |b: &Board| {
        let islands = copper_islands(b).into_iter().filter(|i| i.net == 0);
        islands.map(|i| i.items).collect::<Vec<_>>()
    };
    let around = vec![Owner::Pad(0), Owner::Via(0), Owner::Zone(0)];
    assert_eq!(pads(&b), [around.clone(), vec![Owner::Pad(1)]]);

    // Copper of the first net again, inside the split.
    b.zones.push(split(0, 2.0));
    assert_eq!(pads(&b), [around, vec![Owner::Pad(1), Owner::Zone(2)]]);
    // Without the split between them both are one plane.
    b.zones[1].net = Some(0);
    assert_eq!(open(&b), []);
    // A split of the same net that reaches over the edge of the other.
    b.zones = vec![split(0, 5.0), pour(plane, Vec::new())];
    b.zones[1].outline = Contour::rect(at(-5.0, -1.0), at(30.0, 1.0));
    assert_eq!(open(&b), []);
}

/// A rectangle of a net on a negative plane, without a fill.
fn plane_zone(net: usize, priority: i32, from: (f64, f64), to: (f64, f64)) -> Zone {
    Zone {
        net: Some(net),
        priority,
        ..Zone::new(
            Layer::Copper(1),
            Contour::rect(at(from.0, from.1), at(to.0, to.1)),
        )
    }
}

/// Vias of the first net on a negative plane of some zones.
fn on_plane(zones: Vec<Zone>, vias: &[(f64, f64)]) -> Board {
    let mut b = board(Vec::new());
    b.copper_layer_count = 4;
    b.negative_planes.push(Layer::Copper(1));
    b.zones = zones;
    let vias = vias.iter().map(|&(x, y)| via(x, y, LayerSpan::THROUGH));
    b.vias = vias.collect();
    b
}

/// PV-RAT-1.4: two zones of one net hang together where their copper does, also when a split takes the corners of one that
/// lie in the other.
#[test]
fn zones_of_a_plane_join_beside_a_split() {
    let plane = || plane_zone(0, 0, (0.0, 0.0), (12.0, 12.0));
    let bar = vec![
        plane(),
        plane_zone(1, 1, (8.0, 4.0), (10.0, 9.0)),
        plane_zone(0, 0, (9.0, 6.0), (14.0, 8.0)),
    ];
    assert_eq!(open(&on_plane(bar, &[(11.0, 7.0), (2.0, 2.0)])), []);
    let corner = vec![
        plane(),
        plane_zone(1, 1, (8.0, 4.0), (10.0, 8.0)),
        plane_zone(0, 0, (9.0, 6.0), (12.0, 12.0)),
    ];
    assert_eq!(open(&on_plane(corner, &[(11.0, 9.0), (2.0, 2.0)])), []);
}

/// PV-RAT-1.4, PV-RAT-1.9: a split from edge to edge parts the plane, at any angle and with the rounding of a file.
#[test]
fn a_split_from_edge_to_edge_parts_a_plane() {
    let zones = vec![
        plane_zone(0, 0, (0.0, 0.0), (12.0, 12.0)),
        plane_zone(1, 1, (5.0, 0.0), (7.0, 12.0)),
    ];
    let b = on_plane(zones, &[(2.0, 6.0), (10.0, 6.0)]);
    assert_eq!(open(&b), [(at(2.0, 6.0), at(10.0, 6.0))]);
    let islands = copper_islands(&b).into_iter().filter(|i| i.net == 0);
    let islands: Vec<_> = islands.map(|i| i.items).collect();
    assert_eq!(
        islands,
        [0, 1].map(|via| vec![Owner::Via(via), Owner::Zone(0)])
    );
    for degrees in (0..180).map(f64::from) {
        let turned = |p: Point| p.rotated(at(3.0, 4.0), degrees);
        for stops_short in [false, true] {
            let mut b = b.clone();
            if stops_short {
                b.zones[1].outline = Contour::rect(at(5.0, 0.0), at(7.0, 11.99));
            }
            for zone in &mut b.zones {
                zone.outline = zone.outline.mapped(turned, false);
            }
            for via in &mut b.vias {
                via.position = turned(via.position);
            }
            let missing = usize::from(!stops_short);
            assert_eq!(open(&b).len(), missing, "{degrees} {stops_short}");
        }
    }
}

/// PV-RAT-1.2, PV-RAT-1.4: zones of a plane up to 1 µm apart are one piece, and a line to a part of a zone ends on that part.
#[test]
fn a_line_ends_on_the_part_of_a_plane_that_it_joins() {
    let beside = |gap: f64| {
        vec![
            plane_zone(0, 0, (0.0, 0.0), (5.0, 9.0)),
            plane_zone(0, 0, (5.0 + gap, 0.0), (9.0, 9.0)),
        ]
    };
    for (gap, missing) in [(0.0, 0), (0.001, 0), (0.01, 1)] {
        let b = on_plane(beside(gap), &[(2.0, 6.0), (8.0, 6.0)]);
        assert_eq!(open(&b).len(), missing, "{gap}");
    }
    // The left part has the nearer corner and no hole, so the pad on top misses the right one.
    let zones = vec![
        plane_zone(0, 0, (0.0, 0.0), (20.0, 4.0)),
        plane_zone(1, 1, (5.0, 0.0), (7.0, 4.0)),
    ];
    let mut b = on_plane(zones, &[(19.0, 2.0)]);
    b.pads = vec![pad(TOP, 6.5, 0.0)];
    assert_eq!(open(&b), [(at(6.5, 0.0), at(19.0, 2.0))]);
}

/// PV-RAT-1.5: copper graphics with a net carry it, filled or as lines.
#[test]
fn graphics_on_copper_join_too() {
    let mut b = board(vec![pad(TOP, 0.0, 0.0), pad(TOP, 9.0, 0.0)]);
    let graphic = |shape, filled| Graphic {
        filled,
        net: Some(0),
        ..Graphic::new(
            TOP,
            shape,
            Stroke {
                width: mm(0.2),
                ..Stroke::default()
            },
        )
    };
    let circle = Shape::Circle {
        center: at(4.5, 0.0),
        radius: mm(4.5),
    };
    let shapes = [
        circle.clone(),
        Shape::Rect {
            min: at(-1.0, -1.0),
            max: at(10.0, 1.0),
            corner_radius: 0,
        },
        Shape::Ellipse {
            center: at(4.5, 0.0),
            radius_x: mm(4.5),
            radius_y: mm(2.0),
            rotation: 0.0,
        },
        Shape::Polygon(square((0.0, -1.0), (9.0, 1.0))),
        Shape::Polyline {
            points: vec![at(0.0, 0.0), at(4.0, 4.0), at(9.0, 0.0)],
        },
        Shape::Bezier {
            points: [at(0.0, 0.0), at(3.0, 4.0), at(6.0, 4.0), at(9.0, 0.0)],
        },
    ];
    for shape in shapes {
        b.graphics = vec![graphic(shape.clone(), true)];
        assert_eq!(open(&b), [], "{shape:?}");
        b.graphics[0].clear = true;
        assert_eq!(open(&b).len(), 1, "a gap in the copper: {shape:?}");
    }
    // The line of an open circle passes over the pads at its sides, not over one in its middle.
    b.graphics = vec![graphic(circle, false)];
    assert_eq!(open(&b), []);
    b.pads.push(pad(TOP, 4.5, 0.0));
    assert_eq!(open(&b).len(), 1);
}

/// PV-RAT-1.6: a jumper joins its pads. Its wire is shown where the source tool shows it.
#[test]
fn jumpers_join_their_pads_and_have_lines_of_their_own() {
    let mut b = board(vec![
        pad(TOP, 0.0, 0.0),
        pad(TOP, 9.0, 0.0),
        pad(TOP, 0.0, 3.0),
        pad(TOP, 9.0, 3.0),
    ]);
    b.pads[2].net = Some(1);
    b.pads[3].net = Some(1);
    b.jumpers.push(Jumper {
        pads: vec![0, 1, 2, 3, 99],
        drawn: false,
    });
    assert_eq!(Ratsnest::of(&b), Ratsnest::default());
    b.jumpers[0].drawn = true;
    let wire = |net, y| Connection {
        net,
        from: at(0.0, y),
        to: at(9.0, y),
        from_owner: Owner::Pad(2 * net),
        to_owner: Owner::Pad(2 * net + 1),
    };
    let lines = Ratsnest::of(&b);
    assert_eq!(lines.open, []);
    assert_eq!(lines.jumpers, [wire(0, 0.0), wire(1, 3.0)]);
}

/// PV-RAT-1.1: the lines have the least total length, whatever the order of the copper.
#[test]
fn the_lines_are_a_shortest_tree() {
    // A plain generator, so that a failure can be repeated.
    let mut seed = 7_u64;
    let mut next = |range: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % range
    };
    let length = |a: Point, b: Point| ((a.x - b.x) as f64).hypot((a.y - b.y) as f64);
    for count in [2, 3, 9, 40, 300] {
        // On a grid, so that many lines have one length.
        let places: Vec<Point> = (0..count)
            .map(|_| at(next(40) as f64 * 2.0, next(40) as f64 * 2.0))
            .collect();
        let mut b = board(
            places
                .iter()
                .map(|p| pad(TOP, p.x as f64 / 1e6, p.y as f64 / 1e6))
                .collect(),
        );
        let lines = open(&b);
        // Prim's way, with pads at one place as one.
        let mut left: Vec<Point> = places;
        left.sort_unstable();
        left.dedup();
        let mut tree = vec![left.remove(0)];
        let mut least = 0.0;
        let pieces = left.len();
        while !left.is_empty() {
            let near = |p: &Point| tree.iter().map(|q| length(*p, *q)).fold(f64::MAX, f64::min);
            let (i, d) = left
                .iter()
                .map(near)
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            tree.push(left.remove(i));
            least += d;
        }
        assert_eq!(lines.len(), pieces);
        let total: f64 = lines.iter().map(|(a, b)| length(*a, *b)).sum();
        assert!((total - least).abs() < 1.0, "{count}: {total} for {least}");
        b.pads.reverse();
        assert_eq!(open(&b), lines, "the order of the pads does not matter");
    }
}

/// PV-RAT-1.7: a board without nets or copper has no lines, and odd figures do no harm.
#[test]
fn empty_and_damaged_boards_have_no_lines() {
    assert_eq!(Ratsnest::of(&Board::default()), Ratsnest::default());
    let mut b = board(vec![pad(TOP, 0.0, 0.0), pad(TOP, 0.0, 0.0)]);
    b.pads[1].size = Size::new(0, 0);
    b.pads[1].rotation = f64::NAN;
    b.zones.push(pour(TOP, vec![Polygon::default()]));
    b.graphics.push(Graphic {
        net: Some(0),
        ..Graphic::new(
            TOP,
            Shape::Polyline { points: Vec::new() },
            Stroke::default(),
        )
    });
    let lines = open(&b);
    assert!(lines.iter().all(|(a, b)| a == b), "{lines:?}");
}

/// PV-RAT-1.8: the ends of a line are objects, also where only a via is missing.
#[test]
fn a_line_names_what_it_would_join() {
    let owners = |b: &Board| -> Vec<(Owner, Owner)> {
        let open = Ratsnest::of(b).open;
        open.iter().map(|c| (c.from_owner, c.to_owner)).collect()
    };
    let mut b = board(vec![pad(TOP, 9.0, 0.0), pad(TOP, 0.0, 0.0)]);
    assert_eq!(owners(&b), [(Owner::Pad(1), Owner::Pad(0))]);
    // The track ends on the first pad, and that is what its end is named after.
    b.tracks.push(track(TOP, at(9.0, 0.0), at(9.0, 5.0)));
    assert_eq!(owners(&b), [(Owner::Pad(1), Owner::Pad(0))]);

    let mut b = board(Vec::new());
    b.tracks = vec![
        track(TOP, at(0.0, 0.0), at(5.0, 5.0)),
        track(BOTTOM, at(5.0, 5.0), at(9.0, 5.0)),
    ];
    let line = Ratsnest::of(&b).open[0];
    assert_eq!((line.from, line.to), (at(5.0, 5.0), at(5.0, 5.0)));
    assert_eq!(owners(&b), [(Owner::Track(0), Owner::Track(1))]);
    b.tracks.swap(0, 1);
    assert_eq!(owners(&b), [(Owner::Track(0), Owner::Track(1))]);
}

/// PV-RAT-1.5: a large ellipse reaches as far as it is drawn, also between the corners of a coarse polygon.
#[test]
fn copper_that_touches_a_large_ellipse_is_joined_to_it() {
    let ellipse = |filled| Graphic {
        net: Some(0),
        filled,
        ..Graphic::new(
            TOP,
            Shape::Ellipse {
                center: Point::ZERO,
                radius_x: mm(10.0),
                radius_y: mm(10.0),
                rotation: 0.0,
            },
            Stroke::default(),
        )
    };
    // A track of 0.2 mm that leads away from the edge, whose end is `gap` millimetres beside it.
    let pieces = |filled, gap: f64| {
        let end = |r: f64| Point::from_mm(r, 0.0).rotated(Point::ZERO, 2.5);
        let mut b = board(Vec::new());
        b.graphics.push(ellipse(filled));
        b.tracks.push(track(TOP, end(10.1 + gap), end(12.0)));
        copper_islands(&b).len()
    };
    for filled in [true, false] {
        assert_eq!(pieces(filled, -0.002), 1, "2 µm into the ellipse");
        assert_eq!(pieces(filled, 0.003), 2, "3 µm away from it");
    }
}

/// PV-RAT-1.9: what a pour joins hangs together.
#[test]
fn islands_list_the_copper_that_hangs_together() {
    let mut b = board(vec![
        pad(TOP, 0.0, 0.0),
        pad(TOP, 9.0, 0.0),
        pad(TOP, 30.0, 0.0),
        pad(TOP, 0.0, 20.0),
    ]);
    b.pads[3].net = Some(1);
    b.zones = vec![pour(
        TOP,
        vec![
            square((-1.0, -1.0), (10.0, 1.0)),
            square((40.0, 40.0), (45.0, 45.0)),
        ],
    )];
    let islands = copper_islands(&b);
    let islands: Vec<_> = islands.iter().map(|i| (i.net, &i.items[..])).collect();
    let expected: [(usize, &[Owner]); 4] = [
        (0, &[Owner::Pad(0), Owner::Pad(1), Owner::Zone(0)]),
        (0, &[Owner::Pad(2)]),
        (0, &[Owner::Zone(0)]),
        (1, &[Owner::Pad(3)]),
    ];
    assert_eq!(islands, expected);
}

/// PV-RAT-1.10
#[cfg(feature = "serde")]
#[test]
fn lines_are_json_with_their_ends() {
    let lines = Ratsnest::of(&board(vec![pad(TOP, 0.0, 0.0), pad(TOP, 9.0, 0.0)]));
    let json = serde_json::to_value(&lines).unwrap();
    assert_eq!(json["open"][0]["to_owner"], "pad-1", "{json}");
    assert_eq!(serde_json::from_value::<Ratsnest>(json).unwrap(), lines);
}

/// Two combs of different nets across each other, each with a number of teeth. The one of the second net wins.
fn crossing_combs(teeth: i32) -> Board {
    let (pitch, end) = (300.0 / f64::from(teeth), 300.0);
    // The teeth hang together beside the other comb.
    let back = [(end, -1.0), (0.0, -1.0)];
    let tooth = |i: i32| {
        let from = f64::from(i) * pitch;
        let to = from + pitch / 2.0;
        [(from, 1.0), (from, end), (to, end), (to, 1.0)]
    };
    let comb: Vec<_> = (0..teeth).flat_map(tooth).chain(back).collect();
    let zone = |net, points: Vec<Point>| Zone {
        net: Some(net),
        priority: i32::try_from(net).unwrap(),
        ..Zone::new(Layer::Copper(1), Contour::from_points(&points))
    };
    let upright = comb.iter().map(|&(x, y)| at(x, y)).collect();
    let level = comb.iter().map(|&(x, y)| at(y, x)).collect();
    on_plane(vec![zone(0, upright), zone(1, level)], &[])
}

/// PV-RAT-1.4, PV-LIMIT-1.2: two zones that cross more often than can be looked at are one piece each.
#[test]
fn zones_that_cross_too_often_stay_whole() {
    let parts = |b: &Board, net| copper_islands(b).iter().filter(|i| i.net == net).count();
    let few = crossing_combs(4);
    // The winning comb hangs together. It leaves four pieces of each tooth of the other, and one of its back.
    assert_eq!([parts(&few, 0), parts(&few, 1)], [17, 1]);

    let mut many = crossing_combs(5000);
    assert!(many.zones[0].outline.segments.len() >= 20_000);
    // A hole joins the zone that wins at its centre.
    many.vias = vec![
        via(150.015, 150.045, LayerSpan::THROUGH),
        via(90.015, 90.015, LayerSpan::THROUGH),
    ];
    let islands = copper_islands(&many).into_iter();
    let islands: Vec<_> = islands.map(|i| (i.net, i.items)).collect();
    let whole = [
        (0, vec![Owner::Via(0), Owner::Zone(0)]),
        (0, vec![Owner::Via(1)]),
        (1, vec![Owner::Zone(1)]),
    ];
    assert_eq!(islands, whole);
}
