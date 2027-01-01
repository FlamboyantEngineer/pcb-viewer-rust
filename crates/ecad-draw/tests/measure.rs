//! What is measured in a drawing (PV-DRAW-10).

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::measure::{Gap, Object, Snap};
use ecad_draw::{DrawLayer, Drawing, Item, LayerKind, Owner, Prim, Pt, Rgba};
use ecad_model::Board;
use ecad_model::board::{Drill, Hole, Pad, PadShape, Track, Via, Zone};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan};

fn p(x: f64, y: f64) -> Point {
    Point::new(mm(x), mm(y))
}

fn pad(x: f64, shape: PadShape, size: [f64; 2], net: Option<usize>) -> Pad {
    Pad {
        position: p(x, 5.0),
        shape,
        size: Size::new(mm(size[0]), mm(size[1])),
        copper: Some(LayerSpan::on(Layer::TOP_COPPER)),
        net,
        ..Pad::default()
    }
}

fn hole(diameter: f64) -> Drill {
    Drill {
        diameter: mm(diameter),
        ..Drill::default()
    }
}

fn track(from: Point, to: Point, layer: Layer) -> Track {
    Track::new(
        layer,
        mm(0.2),
        Shape::Line {
            start: from,
            end: to,
        },
    )
}

/// A board of 30 x 20 mm: two square pads and a round one at y = 5, a via, tracks on both sides and a zone
/// with a hole around a small track, and two holes.
fn drawing() -> Drawing {
    let mut board = Board {
        outlines: vec![Contour::rect(p(0.0, 0.0), p(30.0, 20.0))],
        copper_layer_count: 2,
        ..Board::default()
    };
    let net = Some(board.intern_net("A"));
    board.pads = vec![
        pad(5.0, PadShape::Rect, [1.0, 2.0], net),
        pad(8.0, PadShape::Rect, [1.0, 2.0], None),
        pad(12.0, PadShape::Circle, [1.0, 1.0], None),
    ];
    board.vias.push(Via::new(p(15.0, 5.0), mm(0.6), mm(0.3)));
    board.tracks = vec![
        track(p(5.0, 9.0), p(15.0, 9.0), Layer::TOP_COPPER),
        track(p(10.0, 3.0), p(20.0, 3.0), Layer::BOTTOM_COPPER),
        track(p(23.0, 15.0), p(25.0, 15.0), Layer::TOP_COPPER),
    ];
    let mut zone = Zone::new(
        Layer::TOP_COPPER,
        Contour::rect(p(20.0, 12.0), p(28.0, 18.0)),
    );
    zone.fill = vec![Polygon {
        outline: Contour::rect(p(20.0, 12.0), p(28.0, 18.0)),
        holes: vec![Contour::rect(p(22.0, 14.0), p(26.0, 16.0))],
    }];
    board.zones.push(zone);
    board.holes = vec![
        Hole {
            position: p(3.0, 17.0),
            drill: hole(3.0),
            ..Hole::default()
        },
        Hole {
            position: p(8.0, 17.0),
            drill: hole(0.4),
            ..Hole::default()
        },
    ];
    board_drawing(&board, &BoardOptions::default())
}

fn at(d: &Drawing, at: Pt, prefer: Option<&str>) -> Object {
    d.object_at(&d.item_bounds(), at, 0.05, prefer, &|l| l.visible)
        .unwrap_or_else(|| panic!("nothing at {at:?}"))
}

fn gap(d: &Drawing, a: Pt, b: Pt) -> Option<Gap> {
    let first = at(d, a, None);
    let second = at(d, b, Some(&first.layer));
    let gap = d.gap(&d.item_bounds(), &first, &second);
    let back = d.gap(&d.item_bounds(), &second, &first);
    assert_eq!(gap.map(|g| g.distance), back.map(|g| g.distance));
    gap
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 2e-6
}

/// PV-DRAW-10.1
#[test]
fn the_place_that_is_meant_is_found() {
    let d = drawing();
    let bounds = d.item_bounds();
    let near = |at: Pt| {
        let place = d.place_near(&bounds, at, 0.3, &|l| l.visible);
        (place.snap, place.at)
    };
    for (pointer, snap, at) in [
        ([5.1, 5.1], Some(Snap::Center), [5.0, 5.0]),
        ([12.1, 5.0], Some(Snap::Center), [12.0, 5.0]),
        ([15.0, 5.1], Some(Snap::Center), [15.0, 5.0]),
        ([5.45, 5.9], Some(Snap::Corner), [5.5, 6.0]),
        ([5.45, 5.1], Some(Snap::Middle), [5.5, 5.0]),
        ([5.1, 9.1], Some(Snap::End), [5.0, 9.0]),
        ([10.1, 9.0], Some(Snap::Middle), [10.0, 9.0]),
        ([12.0, 9.02], Some(Snap::Line), [12.0, 9.0]),
        ([12.0, 9.09], Some(Snap::Edge), [12.0, 9.1]),
        ([0.1, 0.1], Some(Snap::Corner), [0.0, 0.0]),
        // Holes of the board, one larger than the reach and one smaller.
        ([3.1, 17.05], Some(Snap::Center), [3.0, 17.0]),
        ([8.05, 17.02], Some(Snap::Center), [8.0, 17.0]),
        ([10.0, 15.0], None, [10.0, 15.0]),
    ] {
        let (found, place) = near(pointer);
        assert_eq!(found, snap, "{pointer:?}");
        let far = (place[0] - at[0]).hypot(place[1] - at[1]);
        assert!(far < 1e-5, "{pointer:?}: {place:?}");
    }
}

/// PV-DRAW-10.1: the chords of a curve have neither corners nor middles, however small it is.
#[test]
fn a_small_arc_is_one_line() {
    for radius in [0.05, 0.1, 0.14, 0.2, 0.5] {
        let arc = Shape::Arc {
            center: p(0.0, 0.0),
            radius: mm(radius),
            start_angle: 0.0,
            sweep: 270.0,
        };
        let board = Board {
            tracks: vec![Track::new(Layer::TOP_COPPER, mm(0.02), arc)],
            ..Board::default()
        };
        let d = board_drawing(&board, &BoardOptions::default());
        let bounds = d.item_bounds();
        for degrees in (20..250).step_by(3) {
            let (y, x) = f64::from(degrees).to_radians().sin_cos();
            let on = [x * radius, y * radius].map(|v| v as f32);
            let place = d.place_near(&bounds, on, radius as f32 * 0.1, &|l| l.visible);
            assert_eq!(place.snap, Some(Snap::Line), "{radius} at {degrees}");
        }
    }
}

/// PV-DRAW-10.5
#[test]
fn a_place_is_there_whatever_else_lies_on_it() {
    let d = drawing();
    let bounds = d.item_bounds();
    let find = |at: Pt, snap: Snap| {
        let place = d.place_near(&bounds, at, 0.3, &|l| l.visible);
        assert_eq!(place.snap, Some(snap));
        place
    };
    let center = find([5.0, 5.0], Snap::Center);
    let mut end = find([5.0, 9.0], Snap::End);
    assert!(d.has_place(&bounds, &center, 1e-3) && d.has_place(&bounds, &end, 1e-3));
    // No end is in the middle of a pad, and nothing at all beside the track.
    end.at = center.at;
    assert!(!d.has_place(&bounds, &end, 1e-3));
    end.at = [5.0, 9.002];
    assert!(!d.has_place(&bounds, &end, 1e-3));
    // A track that ends in a pad has its end there, though the centre says more.
    let mut more = d.clone();
    more.layers[0].items.push(Item::new(Prim::Stroke {
        points: vec![center.at, [5.0, 7.0]],
        width: 0.1,
        closed: false,
    }));
    end.at = center.at;
    assert!(more.has_place(&more.item_bounds(), &end, 1e-3));
}

/// PV-DRAW-10.5
#[test]
fn an_object_is_found_again_under_another_number() {
    let d = drawing();
    let bounds = d.item_bounds();
    let first = at(&d, [5.2, 5.5], None);
    let around = d.object_bounds(&first).expect("a pad");
    let again = |d: &Drawing, object: &Object| {
        let found = d.object_again(&d.item_bounds(), object, &around, 1e-3);
        found.map(|o| o.owner)
    };
    assert_eq!(again(&d, &first), Some(Some(Owner::Pad(0))));
    // The number of a pad that is elsewhere.
    let other = at(&d, [8.2, 5.5], None);
    assert_eq!(other.owner, Some(Owner::Pad(1)));
    assert_eq!(again(&d, &other), Some(Some(Owner::Pad(0))));
    // A track is no pad, wherever it is.
    let track = at(&d, [10.0, 9.0], None);
    assert_eq!(again(&d, &track), None);
    let zone = at(&d, [21.0, 13.0], None);
    let size = d.object_bounds(&zone).expect("a zone");
    assert_eq!(d.object_again(&bounds, &zone, &size, 1e-3), Some(zone));
}

/// PV-DRAW-10.1: what is hidden is not found, nor missing connections and texts.
#[test]
fn only_what_is_shown_is_taken() {
    let mut d = drawing();
    let hidden = d.place_near(&d.item_bounds(), [5.1, 5.1], 0.3, &|_| false);
    assert_eq!(hidden.snap, None);
    let mut lines = DrawLayer::new("lines", "Lines", LayerKind::Ratsnest, Rgba::hex(0), true);
    lines.items.push(Item::new(Prim::Stroke {
        points: vec![[2.0, 15.0], [4.0, 15.0]],
        width: 0.1,
        closed: false,
    }));
    d.layers.push(lines);
    let bounds = d.item_bounds();
    let place = d.place_near(&bounds, [2.0, 15.0], 0.3, &|_| true);
    assert_eq!(place.snap, None);
    let object = d.object_at(&bounds, [3.0, 15.0], 0.05, None, &|_| true);
    assert_eq!(object, None);
}

/// PV-DRAW-10.2
#[test]
fn the_smallest_object_is_found_and_the_layer_of_the_first_goes_before() {
    let d = drawing();
    let owner = |p, prefer| at(&d, p, prefer).owner;
    assert_eq!(owner([5.2, 5.5], None), Some(Owner::Pad(0)));
    // In the hole of the via, and on the ring around it.
    assert_eq!(at(&d, [15.0, 5.0], None).layer, "top_copper");
    assert_eq!(owner([15.25, 5.0], None), Some(Owner::Via(0)));
    assert_eq!(at(&d, [15.0, 5.0], Some("top_copper")).layer, "top_copper");
    assert_eq!(owner([21.0, 13.0], None), Some(Owner::Zone(0)));
    // In the hole of the zone there is nothing.
    let bounds = d.item_bounds();
    let empty = d.object_at(&bounds, [24.0, 14.4], 0.05, None, &|l| l.visible);
    assert_eq!(empty, None);
}

/// PV-DRAW-10.2: the copper of a pad or a via is meant in its hole too, where it is shown.
#[test]
fn a_land_is_found_in_its_own_hole() {
    let drilled = |x| Pad {
        copper: Some(LayerSpan::THROUGH),
        drill: Some(hole(1.0)),
        ..pad(x, PadShape::Circle, [1.7, 1.7], None)
    };
    let via = |x| Via::new(p(x, 5.0), mm(1.7), mm(1.0));
    let board = Board {
        copper_layer_count: 2,
        pads: vec![drilled(5.0), drilled(7.54)],
        vias: vec![via(12.0), via(14.54)],
        holes: vec![Hole {
            position: p(18.0, 5.0),
            drill: hole(1.0),
            ..Hole::default()
        }],
        ..Board::default()
    };
    let d = board_drawing(&board, &BoardOptions::default());
    let bounds = d.item_bounds();
    for [a, b] in [[5.0, 7.54], [12.0, 14.54]] {
        for aside in [0.0, 0.7] {
            let [a, b] = [a, b].map(|x| at(&d, [x + aside, 5.0], None));
            assert_eq!(a.layer, "top_copper");
            let gap = d.gap(&bounds, &a, &b).expect("two lands").distance;
            assert!((gap - 0.84).abs() < 1e-3, "{gap}");
        }
        // The layer that is preferred, and what is left without the copper.
        assert_eq!(at(&d, [a, 5.0], Some("holes")).layer, "holes");
        let bare = d.object_at(&bounds, [a, 5.0], 0.05, None, &|l| {
            l.kind != LayerKind::Copper
        });
        assert_eq!(bare.expect("a hole").layer, "holes");
    }
    assert_eq!(at(&d, [18.0, 5.0], None).owner, Some(Owner::Hole(0)));
}

/// PV-DRAW-10.2: a pad goes before the track that ends in it, as where it is selected.
#[test]
fn a_pad_is_found_where_a_track_ends_in_it() {
    let bottom = LayerSpan::on(Layer::BOTTOM_COPPER);
    let board = Board {
        copper_layer_count: 2,
        pads: vec![
            pad(5.0, PadShape::Rect, [1.0, 2.0], None),
            Pad {
                copper: Some(bottom),
                ..pad(10.0, PadShape::Rect, [1.0, 2.0], None)
            },
        ],
        tracks: vec![
            track(p(5.0, 5.0), p(5.3, 5.0), Layer::TOP_COPPER),
            track(p(5.0, 5.0), p(5.2, 5.0), Layer::BOTTOM_COPPER),
            track(p(10.0, 5.0), p(10.3, 5.0), Layer::BOTTOM_COPPER),
            track(p(10.0, 6.5), p(10.0, 5.5), Layer::TOP_COPPER),
        ],
        ..Board::default()
    };
    let d = board_drawing(&board, &BoardOptions::default());
    let owner = |p, prefer| at(&d, p, prefer).owner;
    assert_eq!(owner([5.0, 5.0], None), Some(Owner::Pad(0)));
    assert_eq!(
        owner([5.0, 5.0], Some("bottom_copper")),
        Some(Owner::Track(1))
    );
    // A pad of the other side goes before the tracks there and not before those in front.
    assert_eq!(owner([10.0, 5.0], None), Some(Owner::Pad(1)));
    assert_eq!(owner([10.0, 5.7], None), Some(Owner::Track(3)));
}

/// PV-DRAW-10.3
#[test]
fn the_least_distance_is_from_edge_to_edge() {
    let d = drawing();
    for (a, b, distance) in [
        // Square to square, square to round, round to round.
        ([5.0, 5.0], [8.0, 5.0], 2.0),
        ([8.0, 5.0], [12.0, 5.0], 3.0),
        ([12.0, 5.0], [15.25, 5.0], 2.2),
        // The end of a pad to the side of a track, and to the edge of the board where that is nearest.
        ([5.0, 5.0], [10.0, 9.0], 2.9),
        ([5.0, 5.0], [0.0, 10.0], 4.0),
        // The holes of the zone count: the track in it is as far from it as from the edge of the hole.
        ([24.0, 15.0], [21.0, 13.0], 0.9),
        // Across the corner of a pad.
        ([8.0, 5.0], [21.0, 13.0], 11.5_f64.hypot(6.0)),
    ] {
        let found = gap(&d, a, b).expect("two objects");
        assert!(close(found.distance, distance), "{a:?} {b:?}: {found:?}");
        assert_eq!(found.tolerance, 0.0);
        let apart = (found.to[0] - found.from[0]).hypot(found.to[1] - found.from[1]);
        assert!((f64::from(apart) - distance).abs() < 1e-5, "{found:?}");
    }
}

/// PV-DRAW-10.4: a via is measured on the layer of what it is measured to.
#[test]
fn a_via_is_on_both_sides_of_the_board() {
    let d = drawing();
    let bounds = d.item_bounds();
    let via = at(&d, [15.25, 5.0], Some("top_copper"));
    let below = at(&d, [12.0, 3.0], None);
    assert_eq!(
        (via.layer.as_str(), below.layer.as_str()),
        ("top_copper", "bottom_copper")
    );
    let found = d.gap(&bounds, &via, &below).expect("both are there");
    assert!(close(found.distance, 1.6), "{found:?}");
    // The same via on the other side is no other thing, and its hole is one.
    let again = at(&d, [15.25, 5.0], Some("bottom_copper"));
    assert_eq!(d.gap(&bounds, &via, &again), None);
    let hole = at(&d, [15.0, 5.0], Some("holes"));
    assert_eq!(d.gap(&bounds, &via, &hole).map(|g| g.distance), Some(0.0));
}

/// PV-DRAW-10.3
#[test]
fn what_overlaps_touches() {
    let square = |x: f32, s: f32| Prim::Fill {
        rings: vec![vec![[x, 0.0], [x + s, 0.0], [x + s, s], [x, s]]],
    };
    let mut layer = DrawLayer::new("a", "A", LayerKind::Copper, Rgba::hex(0), true);
    let prims = [
        square(0.0, 10.0),
        square(2.0, 1.0),
        square(9.0, 3.0),
        square(13.0, 1.0),
    ];
    for (i, prim) in prims.into_iter().enumerate() {
        layer
            .items
            .push(Item::new(prim).owner(Some(Owner::Graphic(i))));
    }
    let d = Drawing::new(vec![layer], Rgba::hex(0));
    let distance = |a, b| gap(&d, a, b).map(|g| g.distance);
    // One within the other, one across its edge, and one beside it.
    assert_eq!(distance([1.0, 1.0], [2.5, 0.5]), Some(0.0));
    assert_eq!(distance([1.0, 1.0], [11.0, 1.0]), Some(0.0));
    assert_eq!(distance([1.0, 1.0], [13.5, 0.5]), Some(3.0));
}

/// PV-DRAW-10.4: copper that was taken away again is not there.
#[test]
fn clear_items_take_away_from_what_lies_under_them() {
    let circle = |center, radius| Prim::Circle {
        center,
        radius,
        width: 0.0,
    };
    let mut layer = DrawLayer::new("a", "A", LayerKind::Copper, Rgba::hex(0), true);
    let area = Prim::Fill {
        rings: vec![vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]]],
    };
    let mut gone = Item::new(circle([10.0, 10.0], 3.0));
    gone.clear = true;
    layer.items = vec![
        Item::new(area).owner(Some(Owner::Zone(0))),
        gone,
        Item::new(circle([10.0, 10.0], 1.0)).owner(Some(Owner::Pad(0))),
    ];
    let d = Drawing::new(vec![layer], Rgba::hex(0));
    let found = gap(&d, [10.0, 10.0], [2.0, 2.0]).expect("the pad and the plane");
    assert!((found.distance - 2.0).abs() < 0.005, "{found:?}");
    // The edge of what was taken away is a curve drawn as chords.
    assert_eq!(found.tolerance, 0.005);
    let bounds = d.item_bounds();
    let empty = d.object_at(&bounds, [10.0, 12.0], 0.05, None, &|_| true);
    assert_eq!(empty, None);
}

/// PV-DRAW-10.3: large outlines are compared box by box, with the same result as edge by edge.
#[test]
fn many_edges_give_the_distance_of_the_nearest_two() {
    let wave = |y: f32, n: usize| {
        let points = (0..n).map(|i| {
            let x = i as f32 * 0.05;
            [x, y + (x * 1.7).sin() * 0.8]
        });
        points.collect::<Vec<Pt>>()
    };
    let mut layer = DrawLayer::new("a", "A", LayerKind::Copper, Rgba::hex(0), true);
    let lines = [
        wave(0.0, 900),
        wave(3.0, 700)
            .into_iter()
            .map(|[x, y]| [x, y - x * 0.01])
            .collect(),
    ];
    for (i, points) in lines.iter().enumerate() {
        let line = Prim::Stroke {
            points: points.clone(),
            width: 0.1,
            closed: false,
        };
        layer
            .items
            .push(Item::new(line).owner(Some(Owner::Track(i))));
    }
    let d = Drawing::new(vec![layer], Rgba::hex(0));
    let found = gap(&d, lines[0][3], lines[1][3]).expect("two lines");
    let least = lines[0]
        .iter()
        .map(|p| ecad_draw::dist_to_polyline(&lines[1], false, *p));
    let back = lines[1]
        .iter()
        .map(|p| ecad_draw::dist_to_polyline(&lines[0], false, *p));
    let least = least.chain(back).fold(f32::INFINITY, f32::min) - 0.1;
    assert!(
        (found.distance - f64::from(least)).abs() < 1e-4,
        "{found:?} {least}"
    );
}

/// PV-DRAW-10.1, PV-DRAW-10.5: the side of a line ends at a bend where the next leg begins.
#[test]
fn an_edge_at_a_bend_is_on_the_outline_of_the_ink() {
    for (points, closed) in [
        (vec![[0.0, 10.0], [0.0, 0.0], [10.0, 0.0]], false),
        (vec![[3.0, 10.0], [0.0, 0.0], [10.0, 0.0]], false),
        (vec![[0.0, 3.0], [0.0, 0.0], [4.0, 0.0]], true),
    ] {
        let width = 0.4;
        let mut d = board_drawing(&Board::default(), &BoardOptions::default());
        let mut layer = DrawLayer::new("line", "Line", LayerKind::Other, Rgba::hex(0), true);
        layer.items.push(Item::new(Prim::Stroke {
            points: points.clone(),
            width,
            closed,
        }));
        d.layers.push(layer);
        let bounds = d.item_bounds();
        let mut edges = 0;
        for i in 0..120 {
            for k in 0..120 {
                let pointer = [i, k].map(|v| v as f32 * 0.0073 - 0.43);
                let place = d.place_near(&bounds, pointer, 0.1, &|_| true);
                if place.snap != Some(Snap::Edge) {
                    continue;
                }
                edges += 1;
                let far = ecad_draw::dist_to_polyline(&points, closed, place.at);
                assert!((far - width / 2.0).abs() < 2e-4, "{pointer:?}: {place:?}");
                assert!(d.has_place(&bounds, &place, 1e-3), "{pointer:?}: {place:?}");
            }
        }
        assert!(edges > 1000, "{edges}");
    }
}

/// PV-DRAW-10.1, PV-DRAW-10.5: the inner side of a tight arc has its edge all along, across its chords.
#[test]
fn the_inner_edge_of_a_tight_arc_has_no_gaps() {
    for (radius, width, depth) in [
        (0.5, 0.5, 0.06),
        (0.5, 0.5, 0.11),
        (0.3, 0.25, 0.03),
        (0.5, 0.9, 0.06),
        (1.0, 0.25, 0.03),
        (5.0, 0.2, 0.03),
    ] {
        let arc = Shape::Arc {
            center: p(0.0, 0.0),
            radius: mm(radius),
            start_angle: 0.0,
            sweep: 90.0,
        };
        let board = Board {
            tracks: vec![Track::new(Layer::TOP_COPPER, mm(width), arc)],
            ..Board::default()
        };
        let d = board_drawing(&board, &BoardOptions::default());
        let bounds = d.item_bounds();
        let inner = radius - width / 2.0;
        for i in 0..2000 {
            let (s, c) = (5.0 + f64::from(i) * 0.04_f64).to_radians().sin_cos();
            let pointer = [c, s].map(|v| (v * (inner + depth)) as f32);
            // The ends and the middle of a line go before its edge.
            let place = d.place_near(&bounds, pointer, depth as f32 * 2.0, &|l| l.visible);
            let what = format!("{radius} {width} {depth}: {pointer:?} {place:?}");
            if matches!(place.snap, Some(Snap::End | Snap::Middle)) {
                continue;
            }
            assert_eq!(place.snap, Some(Snap::Edge), "{what}");
            let far = f64::from(place.at[0]).hypot(place.at[1].into());
            assert!((far - inner).abs() < 0.006, "{what}");
            assert!(d.has_place(&bounds, &place, 1e-3), "{what}");
        }
    }
}
