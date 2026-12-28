//! What is measured in a drawing (PV-DRAW-10).

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::measure::{Gap, Object, Snap};
use ecad_draw::{DrawLayer, Drawing, Item, LayerKind, Owner, Prim, Pt, Rgba};
use ecad_model::Board;
use ecad_model::board::{Pad, PadShape, Track, Via, Zone};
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
        copper: Some(LayerSpan {
            from: Layer::TOP_COPPER,
            to: Layer::TOP_COPPER,
        }),
        net,
        ..Pad::default()
    }
}

fn track(from: Point, to: Point, layer: Layer) -> Track {
    Track {
        layer,
        width: mm(0.2),
        shape: Shape::Line {
            start: from,
            end: to,
        },
        net: None,
        component: None,
        id: None,
    }
}

/// A board of 30 x 20 mm: two square pads and a round one at y = 5, a via, tracks on both sides and a zone
/// with a hole around a small track.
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
        ([10.0, 15.0], None, [10.0, 15.0]),
    ] {
        let (found, place) = near(pointer);
        assert_eq!(found, snap, "{pointer:?}");
        let far = (place[0] - at[0]).hypot(place[1] - at[1]);
        assert!(far < 1e-5, "{pointer:?}: {place:?}");
    }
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
    // The hole of the via, and the ring around it.
    assert_eq!(at(&d, [15.0, 5.0], None).layer, "holes");
    assert_eq!(owner([15.25, 5.0], None), Some(Owner::Via(0)));
    assert_eq!(at(&d, [15.0, 5.0], Some("top_copper")).layer, "top_copper");
    assert_eq!(owner([21.0, 13.0], None), Some(Owner::Zone(0)));
    // In the hole of the zone there is nothing.
    let bounds = d.item_bounds();
    let empty = d.object_at(&bounds, [24.0, 14.4], 0.05, None, &|l| l.visible);
    assert_eq!(empty, None);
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
    let hole = at(&d, [15.0, 5.0], None);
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
