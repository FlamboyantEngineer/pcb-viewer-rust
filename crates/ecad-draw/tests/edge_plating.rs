//! Plated edges in a board drawing (PV-DRAW-9).

use ecad_draw::board::{
    BoardColors, BoardOptions, EDGE_PLATING_KEY, HOLES_KEY, PlatingPlace, board_drawing,
    edge_plating,
};
use ecad_draw::{Prim, Rgba};
use ecad_model::Board;
use ecad_model::board::{
    Drill, EdgeContour, Hole, Net, NetId, Pad, PadKind, PadShape, PlatedEdge, Track, Zone,
};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};

const GND: NetId = 0;
const SIG: NetId = 1;
const BOTH: [Layer; 2] = [Layer::TOP_COPPER, Layer::BOTTOM_COPPER];

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn zone(layer: Layer, net: Option<NetId>, from: Point, to: Point) -> Zone {
    let outline = Contour::rect(from, to);
    Zone {
        net,
        fill: vec![Polygon::simple(outline.clone())],
        ..Zone::new(layer, outline)
    }
}

/// 20 × 10 mm with a cut-out of 4 × 4 mm in the middle, and a hole. Its source says that the edge is plated.
fn board() -> Board {
    let mut board = Board {
        outlines: vec![Contour::rect(at(0.0, 0.0), at(20.0, 10.0))],
        cutouts: vec![Contour::rect(at(8.0, 3.0), at(12.0, 7.0))],
        nets: ["GND", "SIG"].map(Net::new).into(),
        copper_layer_count: 2,
        holes: vec![Hole {
            position: at(3.0, 5.0),
            drill: Drill {
                diameter: mm(1.0),
                ..Drill::default()
            },
            ..Hole::default()
        }],
        ..Board::default()
    };
    board.build.edge_plating = true;
    board
}

/// The estimated parts in millimetres, each with its net.
fn parts(board: &Board) -> Vec<(EdgeContour, [[f64; 2]; 2], Option<NetId>)> {
    let plating = edge_plating(board);
    assert_eq!(plating.place, PlatingPlace::CopperAtEdge);
    let ends = |e: &PlatedEdge| {
        e.part
            .expect("a part")
            .map(|p| [p.x, p.y].map(|v| v as f64 / 1e6))
    };
    plating
        .edges
        .iter()
        .map(|e| (e.contour, ends(e), e.net))
        .collect()
}

fn is_near(found: [[f64; 2]; 2], wanted: [[f64; 2]; 2]) -> bool {
    found
        .as_flattened()
        .iter()
        .zip(wanted.as_flattened())
        .all(|(a, b)| (a - b).abs() < 0.002)
}

fn assert_whole_edge(board: &Board, place: PlatingPlace, contour: EdgeContour, net: Option<NetId>) {
    let plating = edge_plating(board);
    assert_eq!(plating.place, place);
    assert_eq!(plating.edges.len(), 1);
    let edge = &plating.edges[0];
    assert_eq!((edge.contour, edge.part, edge.net), (contour, None, net));
}

/// PV-DRAW-9.4: even a complete contour must meet the minimum length.
#[test]
fn a_short_cutout_does_not_qualify_even_when_both_faces_reach_it() {
    let mut b = board();
    b.cutouts.push(Contour::rect(at(4.0, 3.0), at(4.1, 3.1)));
    b.zones = BOTH
        .map(|layer| zone(layer, Some(GND), at(2.0, 2.0), at(13.0, 8.0)))
        .into();
    assert_whole_edge(
        &b,
        PlatingPlace::CopperAtEdge,
        EdgeContour::Cutout(0),
        Some(GND),
    );
    for side in [Side::Top, Side::Bottom] {
        let drawing = board_drawing(
            &b,
            &BoardOptions {
                side,
                ..BoardOptions::default()
            },
        );
        let edges = drawing.layer(EDGE_PLATING_KEY).unwrap();
        assert_eq!(edges.items.len(), 1);
        assert_eq!(edges.items[0].net, Some(GND));
    }
}

/// PV-DRAW-9.1
#[test]
fn a_stated_edge_is_a_copper_line_under_the_holes() {
    let mut b = board();
    b.build.edge_plating = false;
    assert!(
        board_drawing(&b, &BoardOptions::default())
            .layer(EDGE_PLATING_KEY)
            .is_none()
    );
    let edge = |contour, part| PlatedEdge {
        contour,
        part,
        net: Some(GND),
        span: LayerSpan::THROUGH,
        thickness: None,
    };
    b.plated_edges = vec![
        edge(
            EdgeContour::Outline(0),
            Some([at(15.0, 0.0), at(20.0, 4.0)]),
        ),
        edge(EdgeContour::Cutout(0), None),
    ];
    let drawing = board_drawing(&b, &BoardOptions::default());
    let keys: Vec<&str> = drawing.layers.iter().map(|l| l.key.as_str()).collect();
    assert_eq!(keys[keys.len() - 2..], [EDGE_PLATING_KEY, HOLES_KEY]);
    let layer = drawing.layer(EDGE_PLATING_KEY).unwrap();
    assert!(layer.visible && layer.name == "Edge plating");
    let lines: Vec<_> = (layer.items.iter())
        .map(|i| match &i.prim {
            Prim::Stroke {
                points,
                width,
                closed,
            } => (points.clone(), *width, *closed, i.net),
            other => panic!("{other:?}"),
        })
        .collect();
    let corner = vec![[15.0, 0.0], [20.0, 0.0], [20.0, 4.0]];
    assert_eq!(lines[0], (corner, 0.2, false, Some(GND)));
    assert_eq!((lines[1].0.len(), lines[1].2), (4, true));
}

/// PV-DRAW-9.1, 2.14: its colour is an option, and it stays when the board is turned over.
#[test]
fn the_line_has_the_colour_of_the_options_from_either_side() {
    let b = board();
    let options = |side| BoardOptions {
        side,
        colors: BoardColors {
            edge_plating: Rgba::hex(0x12_3456),
            ..BoardColors::kicad()
        },
        ..BoardOptions::default()
    };
    let below = board_drawing(&b, &options(Side::Bottom));
    let layer = below.layer(EDGE_PLATING_KEY).unwrap();
    assert_eq!(layer.color, Rgba::hex(0x12_3456));
    let turned = board_drawing(&b, &BoardOptions::default()).seen_from(&b, &options(Side::Bottom));
    assert_eq!(turned, below);
}

/// PV-DRAW-9.2
#[test]
fn a_choice_of_layers_has_it_with_the_outline() {
    let drawing = board_drawing(&board(), &BoardOptions::default());
    let layer = drawing.layer(EDGE_PLATING_KEY).unwrap();
    assert!(layer.is_chosen(None, true));
    assert!(layer.is_chosen(Some(&[Layer::BoardOutline]), false));
    assert!(!layer.is_chosen(Some(&BOTH), true));
}

/// PV-DRAW-9.3, 9.6
#[test]
fn what_the_source_states_goes_before_an_estimate() {
    let mut b = board();
    b.zones = BOTH
        .map(|l| zone(l, Some(GND), at(0.0, 0.0), at(20.0, 2.0)))
        .into();
    b.plated_edges = vec![PlatedEdge {
        contour: EdgeContour::Cutout(0),
        part: None,
        net: None,
        span: LayerSpan::THROUGH,
        thickness: None,
    }];
    let plating = edge_plating(&b);
    assert_eq!(plating.place, PlatingPlace::Stated);
    assert_eq!(*plating.edges, *b.plated_edges);
    b.plated_edges.clear();
    b.build.edge_plating = false;
    assert!(
        edge_plating(&b).edges.is_empty(),
        "copper alone says nothing"
    );
}

/// PV-DRAW-9.4
#[test]
fn copper_of_one_net_on_both_sides_tells_which_edges_are_plated() {
    let mut b = board();
    // Past the edge on top and up to it below, over the right corner; the bottom is shorter at the left.
    b.zones = vec![
        zone(BOTH[0], Some(GND), at(5.0, -0.5), at(20.5, 2.0)),
        zone(BOTH[1], Some(GND), at(7.0, 0.0), at(20.0, 2.0)),
        // On one side only.
        zone(BOTH[0], Some(GND), at(2.0, 8.0), at(6.0, 10.0)),
        // Two nets.
        zone(BOTH[0], Some(GND), at(10.0, 8.0), at(14.0, 10.0)),
        zone(BOTH[1], Some(SIG), at(10.0, 8.0), at(14.0, 10.0)),
        // Kept back from the edge.
        zone(BOTH[0], Some(GND), at(0.3, 3.0), at(2.0, 8.0)),
        zone(BOTH[1], Some(GND), at(0.3, 3.0), at(2.0, 8.0)),
    ];
    let found = parts(&b);
    assert_eq!(found.len(), 1, "{found:?}");
    let (contour, ends, net) = found[0];
    assert_eq!((contour, net), (EdgeContour::Outline(0), Some(GND)));
    assert!(is_near(ends, [[7.0, 0.0], [20.0, 2.0]]), "{ends:?}");
    let drawing = board_drawing(&b, &BoardOptions::default());
    let layer = drawing.layer(EDGE_PLATING_KEY).unwrap();
    assert_eq!(layer.name, "Edge plating (estimated)");
    assert_eq!(b.plated_edges, [], "only what is stated");
}

/// PV-DRAW-9.4: a part over the place where the contour starts is one, and a whole contour has no ends. Outlines can run
/// either way.
#[test]
fn a_part_goes_on_over_the_start_of_a_contour() {
    let mut b = board();
    for is_turned in [false, true] {
        b.zones = BOTH
            .map(|l| zone(l, None, at(0.0, 0.0), at(3.0, 4.0)))
            .into();
        let found = parts(&b);
        assert_eq!(found.len(), 1, "{found:?}");
        let mut wanted = [[0.0, 4.0], [3.0, 0.0]];
        if is_turned {
            wanted.reverse();
        }
        assert!(is_near(found[0].1, wanted), "{found:?}");
        b.zones = BOTH
            .map(|l| zone(l, Some(GND), at(7.0, 2.0), at(13.0, 8.0)))
            .into();
        assert_whole_edge(
            &b,
            PlatingPlace::CopperAtEdge,
            EdgeContour::Cutout(0),
            Some(GND),
        );
        for contour in b.outlines.iter_mut().chain(&mut b.cutouts) {
            let mut corners = contour.flatten(1.0);
            corners.dedup();
            corners.reverse();
            *contour = Contour::from_points(&corners);
        }
    }
}

/// PV-DRAW-9.4, 9.5: contacts of an edge connector and the ends of tracks are no plating.
#[test]
fn pads_and_ends_of_tracks_at_the_edge_do_not_count() {
    let mut b = board();
    b.pads = (BOTH.iter())
        .map(|&layer| Pad {
            kind: PadKind::Connector,
            position: at(5.0, 1.0),
            shape: PadShape::Rect,
            size: Size {
                width: mm(2.0),
                height: mm(2.0),
            },
            copper: Some(LayerSpan {
                from: layer,
                to: layer,
            }),
            net: Some(GND),
            ..Pad::default()
        })
        .collect();
    b.tracks = (BOTH.iter())
        .map(|&layer| {
            let line = Shape::Line {
                start: at(15.0, 2.0),
                end: at(15.0, 0.0),
            };
            Track {
                net: Some(SIG),
                ..Track::new(layer, mm(0.3), line)
            }
        })
        .collect();
    assert_whole_edge(&b, PlatingPlace::Outline, EdgeContour::Outline(0), None);
    b.outlines.clear();
    assert!(edge_plating(&b).edges.is_empty(), "no edge to plate");
}
