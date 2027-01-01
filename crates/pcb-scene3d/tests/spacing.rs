//! Clearance and creepage between nets (PV-SPACE), against lengths worked out by hand.

use std::f64::consts::PI;

use ecad_model::board::{
    Board, Drill, EdgeContour, Hole, Net, Pad, PadKind, PadShape, PlatedEdge, StackRegion, Track,
    Via, ViaProtection, Zone,
};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use pcb_scene3d::math::rotate_y;
use pcb_scene3d::spacing::{
    Spacing, SpacingEnd, SpacingFinder, SpacingNote, SpacingOptions, SpacingPath, Surroundings,
};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
const INNER: Layer = Layer::Copper(1);
/// Height between the outer copper.
const BODY: f64 = 1.5;
/// Height of a foil.
const FOIL: f64 = 0.035;
const L: usize = 0;
const N: usize = 1;
const PE: usize = 2;

fn at(x: f64, y: f64) -> Point {
    Point::from_mm(x, y)
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
    Contour::rect(at(x0, y0), at(x1, y1))
}

fn row(material: StackMaterial, layer: Option<Layer>, thickness: f64) -> StackEntry {
    StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    }
}

/// 40 × 20 mm from the origin with two copper layers 1.5 mm apart and the nets L, N and PE.
fn board() -> Board {
    Board {
        outlines: vec![rect(0.0, 0.0, 40.0, 20.0)],
        stackup: vec![
            row(StackMaterial::Copper, Some(TOP), FOIL),
            row(StackMaterial::Dielectric, None, BODY),
            row(StackMaterial::Copper, Some(BOTTOM), FOIL),
        ],
        thickness: mm(BODY + 2.0 * FOIL),
        nets: ["L", "N", "PE"].map(Net::new).into(),
        ..Board::new(2)
    }
}

/// The same with a third copper layer in the middle.
fn with_inner(mut board: Board) -> Board {
    let half = (BODY - FOIL) / 2.0;
    board.copper_layer_count = 3;
    board.stackup = vec![
        row(StackMaterial::Copper, Some(TOP), FOIL),
        row(StackMaterial::Dielectric, None, half),
        row(StackMaterial::Copper, Some(INNER), FOIL),
        row(StackMaterial::Dielectric, None, half),
        row(StackMaterial::Copper, Some(BOTTOM), FOIL),
    ];
    board
}

/// A rectangle of copper.
fn copper(net: usize, layer: Layer, [x0, y0, x1, y1]: [f64; 4]) -> Zone {
    let outline = rect(x0, y0, x1, y1);
    Zone {
        net: Some(net),
        fill: vec![Polygon::simple(outline.clone())],
        ..Zone::new(layer, outline)
    }
}

fn hole(x: f64, y: f64, diameter: f64) -> Hole {
    Hole {
        position: at(x, y),
        drill: Drill {
            diameter: mm(diameter),
            ..Drill::default()
        },
        ..Hole::default()
    }
}

fn spacing(board: &Board) -> Spacing {
    let finder = SpacingFinder::new(board, &SpacingOptions::default());
    let there = finder.between(L, N).unwrap();
    let back = finder.between(N, L).unwrap();
    for (a, b) in [
        (&there.gap, &back.gap),
        (&there.clearance, &back.clearance),
        (&there.creepage, &back.creepage),
    ] {
        let lengths = [a, b].map(|p| p.as_ref().map_or(-1.0, |p| p.length));
        close(lengths[0], lengths[1], 1e-5);
        a.iter().for_each(consistent);
    }
    if let (Some(air), Some(surface)) = (&there.clearance, &there.creepage) {
        assert!(air.length <= surface.length + 1e-4, "{there:?}");
        let gap = there.gap.as_ref().unwrap().length;
        assert!(gap <= air.length + 1e-4, "{there:?}");
    }
    there
}

/// PV-SPACE-1.3: the length of a path is that of its line.
fn consistent(path: &SpacingPath) {
    let long = |[p, q]: &[[f64; 3]; 2]| {
        let d = [0, 1, 2].map(|i| q[i] - p[i]);
        d.iter().map(|v| v * v).sum::<f64>().sqrt()
    };
    let sum: f64 = path.points.array_windows().map(long).sum();
    close(sum, path.length, 1e-6);
}

#[track_caller]
fn close(value: f64, expected: f64, tolerance: f64) {
    assert!(
        (value - expected).abs() <= tolerance,
        "{value} is not {expected}"
    );
}

#[track_caller]
fn length(path: Option<&SpacingPath>) -> f64 {
    path.expect("there is a way").length
}

/// PV-SPACE-1.2, 3.1
#[test]
fn on_a_plain_face_all_three_are_the_gap_between_the_copper() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [5.0, 5.0, 10.0, 10.0]),
        copper(N, TOP, [13.0, 14.0, 20.0, 18.0]),
    ];
    let found = spacing(&board);
    for path in [&found.gap, &found.clearance, &found.creepage] {
        let path = path.as_ref().unwrap();
        close(path.length, 5.0, 1e-6);
        assert_eq!(path.layers, [Some(TOP); 2]);
        assert_eq!(path.points.len(), 2);
        close(path.points[0][0], 10.0, 1e-6);
        close(path.points[1][1], 14.0, 1e-6);
    }
    assert!(found.notes.is_empty(), "{:?}", found.notes);
}

/// PV-SPACE-3.1, 3.2
#[test]
fn creepage_goes_around_a_slot_and_clearance_over_it() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [5.0, 5.0, 10.0, 15.0]),
        copper(N, TOP, [14.0, 5.0, 20.0, 15.0]),
    ];
    // From below the copper up to 1 mm past it.
    board.cutouts = vec![rect(11.0, 2.0, 13.0, 16.0)];
    let found = spacing(&board);
    close(length(found.clearance.as_ref()), 4.0, 1e-6);
    let path = found.creepage.unwrap();
    close(path.length, 2.0 * 2.0_f64.sqrt() + 2.0, 1e-6);
    assert_eq!(path.points.len(), 4, "{path:?}");
    // A slot of a drill does the same with a round end.
    board.cutouts.clear();
    board.holes = vec![Hole {
        drill: Drill {
            diameter: mm(2.0),
            slot_length: Some(mm(30.0)),
            slot_rotation: 90.0,
            ..Drill::default()
        },
        ..hole(12.0, 1.0, 2.0)
    }];
    let found = spacing(&board);
    close(length(found.clearance.as_ref()), 4.0, 1e-6);
    // The slot ends at 16 with its last middle at 15, level with the copper, 2 mm from it.
    let leg = 3.0_f64.sqrt();
    let turn = PI - 2.0 * (1.0_f64 / 2.0).acos();
    close(length(found.creepage.as_ref()), 2.0 * leg + turn, 2e-3);
}

/// PV-SPACE-3.3
#[test]
fn from_one_side_to_the_other_both_go_over_the_nearest_edge() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [2.0, 5.0, 10.0, 8.0]),
        copper(N, BOTTOM, [3.0, 12.0, 10.0, 15.0]),
    ];
    let found = spacing(&board);
    // Unfolded, the edge is a strip of 1.5 between the faces.
    let expected = (2.0 + BODY + 3.0_f64).hypot(4.0);
    close(length(found.creepage.as_ref()), expected, 1e-6);
    close(length(found.clearance.as_ref()), expected, 1e-6);
    close(length(found.gap.as_ref()), 4.0_f64.hypot(BODY), 1e-6);
    let path = found.creepage.unwrap();
    assert_eq!(path.layers, [Some(TOP), Some(BOTTOM)]);
    let heights: Vec<f64> = path.points.iter().map(|p| p[2]).collect();
    assert_eq!(heights, [BODY / 2.0, BODY / 2.0, -BODY / 2.0, -BODY / 2.0]);
}

/// PV-SPACE-3.3
#[test]
fn beside_a_corner_of_the_board_the_way_slants_down_the_wall() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [0.0, 3.0, 2.0, 5.0]),
        copper(N, BOTTOM, [3.0, 0.0, 5.0, 2.0]),
    ];
    let found = spacing(&board);
    // Both nets come to the edge, 3 mm from the corner on two sides of it. A slant down the wall and then
    // over the bottom is shorter than around the corner; the best angle is found by trying.
    let least = length(found.clearance.as_ref());
    let tried = (0..1000).map(|i| {
        let y = f64::from(i) / 1000.0;
        BODY.hypot(y) + 3.0_f64.hypot(1.0 - y)
    });
    close(least, tried.fold(f64::INFINITY, f64::min), 1e-5);
    close(length(found.creepage.as_ref()), least, 1e-5);
}

/// PV-SPACE-3.4
#[test]
fn air_that_has_to_go_around_a_corner_bends_there() {
    let mut board = with_inner(board());
    // Both show in the wall only, 1 and 2 mm from the corner on two sides of it.
    board.zones = vec![
        copper(L, INNER, [0.0, 1.0, 0.5, 3.0]),
        copper(N, INNER, [2.0, 0.0, 4.0, 0.5]),
    ];
    let found = spacing(&board);
    close(length(found.clearance.as_ref()), 3.0, 1e-4);
    close(length(found.creepage.as_ref()), 3.0, 1e-4);
    assert_eq!(found.clearance.unwrap().points.len(), 3);
}

/// PV-SPACE-3.3
#[test]
fn through_a_hole_clearance_goes_straight_and_creepage_around_its_wall() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [15.0, 9.5, 18.0, 10.5]),
        copper(N, BOTTOM, [22.0, 9.5, 25.0, 10.5]),
    ];
    board.holes = vec![hole(20.0, 10.0, 2.0)];
    let found = spacing(&board);
    let air = found.clearance.unwrap();
    // 1 mm to the hole on each side and slanting through it.
    close(air.length, 2.0 + 2.0_f64.hypot(BODY), 2e-3);
    let surface = found.creepage.unwrap();
    // Not all of the way around: the legs reach the rim beside the nearest place.
    let half = 2.0 + PI.hypot(BODY);
    assert!(surface.length < half, "{surface:?}");
    let least = |turn: f64| {
        // From (-2, y) with y up to 0.5 to the rim at an angle from the left.
        let (y, x) = turn.sin_cos();
        (2.0 - x).hypot((y - 0.5).max(0.0))
    };
    let tried = (0..1500).flat_map(|i| (0..150).map(move |k| (i, k)));
    let expected = tried
        .map(|(i, k)| {
            let (a, b) = (f64::from(i) / 1000.0, f64::from(k) / 100.0);
            least(a) + least(b) + (PI - a - b).hypot(BODY)
        })
        .fold(f64::INFINITY, f64::min);
    close(surface.length, expected, 3e-3);
    assert_eq!(surface.over, []);
}

/// PV-SPACE-3.5
#[test]
fn a_plated_hole_of_another_net_is_a_way_and_is_named_unless_it_is_filled() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [15.0, 9.0, 18.0, 11.0]),
        copper(N, BOTTOM, [15.0, 9.0, 18.0, 11.0]),
        copper(PE, TOP, [21.0, 5.0, 22.0, 15.0]),
    ];
    let via = Via {
        net: Some(PE),
        ..Via::new(at(20.0, 10.0), mm(1.0), mm(0.5))
    };
    board.vias = vec![via.clone()];
    let found = spacing(&board);
    let path = found.creepage.unwrap();
    close(path.length, 2.0 * 1.75 + BODY, 1e-3);
    assert_eq!(path.over, [Some(PE)]);
    close(length(found.clearance.as_ref()), 2.0 * 1.75 + BODY, 1e-3);
    close(length(found.gap.as_ref()), BODY, 1e-6);

    let filled = ViaProtection {
        filled: true,
        ..ViaProtection::default()
    };
    board.vias = vec![Via {
        protection: filled,
        ..via
    }];
    let found = spacing(&board);
    // The nearest edge is 9 mm away.
    close(length(found.creepage.as_ref()), 18.0 + BODY, 1e-6);
    assert_eq!(found.creepage.unwrap().over, []);
}

/// PV-SPACE-2.4
#[test]
fn copper_of_another_net_on_the_way_is_named() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [5.0, 5.0, 10.0, 15.0]),
        copper(N, TOP, [14.0, 5.0, 20.0, 15.0]),
        copper(PE, BOTTOM, [11.0, 1.0, 13.0, 19.0]),
    ];
    assert_eq!(spacing(&board).creepage.unwrap().over, []);
    board.tracks = vec![Track {
        net: Some(PE),
        ..Track::new(
            TOP,
            mm(0.5),
            Shape::Line {
                start: at(12.0, 1.0),
                end: at(12.0, 19.0),
            },
        )
    }];
    let path = spacing(&board).creepage.unwrap();
    close(path.length, 4.0, 1e-6);
    assert_eq!(path.over, [Some(PE)]);
}

/// PV-SPACE-2.3
#[test]
fn copper_inside_the_board_has_a_gap_only_until_an_edge_opens_it() {
    let mut board = with_inner(board());
    board.zones = vec![
        copper(L, INNER, [5.0, 5.0, 10.0, 10.0]),
        copper(N, TOP, [5.0, 5.0, 10.0, 10.0]),
    ];
    let half = (BODY - FOIL) / 2.0;
    let found = spacing(&board);
    let gap = found.gap.unwrap();
    close(gap.length, half, 1e-6);
    assert_eq!(gap.layers, [Some(INNER), Some(TOP)]);
    assert!(found.clearance.is_none() && found.creepage.is_none());

    let mut all = Surroundings::new(&SpacingOptions::default());
    let id = all.add_board(&board, &rotate_y(90.0));
    let [a, b] = [L, N].map(|net| SpacingEnd {
        nets: vec![(id, net)],
        ..SpacingEnd::default()
    });
    let placed = all.between(&a, &b).gap.unwrap();
    assert_eq!(placed.layers, gap.layers);
    close(placed.length, gap.length, 1e-6);

    // The inner copper now comes to the left edge, 5 mm from the other net.
    board.zones[0] = copper(L, INNER, [0.0, 5.0, 10.0, 10.0]);
    let found = spacing(&board);
    for path in [found.clearance.unwrap(), found.creepage.unwrap()] {
        close(path.length, 5.0 + half, 1e-6);
        assert_eq!(path.layers, [Some(INNER), Some(TOP)]);
    }

    // Two nets on one inner layer that both come to the edge.
    board.zones[1] = copper(N, INNER, [0.0, 12.0, 10.0, 15.0]);
    let found = spacing(&board);
    close(length(found.creepage.as_ref()), 2.0, 1e-4);
    close(length(found.clearance.as_ref()), 2.0, 1e-4);
}

/// PV-SPACE-2.1
#[test]
fn a_net_is_on_both_faces_with_its_plated_holes_and_edges() {
    let mut board = board();
    let size = Size {
        width: mm(2.0),
        height: mm(2.0),
    };
    board.pads = vec![Pad {
        kind: PadKind::ThroughHole,
        position: at(10.0, 10.0),
        shape: PadShape::Rect,
        size,
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        net: Some(L),
        ..Pad::default()
    }];
    board.zones = vec![copper(N, BOTTOM, [14.0, 9.0, 20.0, 11.0])];
    let found = spacing(&board);
    close(length(found.creepage.as_ref()), 3.0, 1e-6);
    close(length(found.clearance.as_ref()), 3.0, 1e-6);

    board.pads.clear();
    board.plated_edges = vec![PlatedEdge {
        contour: EdgeContour::Outline(0),
        part: Some([at(40.0, 0.0), at(40.0, 20.0)]),
        net: Some(L),
        span: LayerSpan::THROUGH,
        thickness: Some(mm(0.025)),
    }];
    let found = spacing(&board);
    close(length(found.creepage.as_ref()), 20.0 - 0.025, 1e-6);
    close(length(found.gap.as_ref()), 20.0 - 0.025, 1e-6);
}

/// PV-SPACE-3.6
#[test]
fn a_slot_narrower_than_the_width_to_bridge_is_crossed() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [5.0, 5.0, 10.0, 15.0]),
        copper(N, TOP, [13.0, 5.0, 20.0, 15.0]),
    ];
    board.cutouts = vec![rect(11.0, 2.0, 11.8, 18.0)];
    let creepage = |bridged| {
        let options = SpacingOptions {
            bridged,
            ..SpacingOptions::default()
        };
        let found = SpacingFinder::new(&board, &options).between(L, N).unwrap();
        length(found.creepage.as_ref())
    };
    assert!(creepage(0.0) > 6.0);
    assert!(creepage(0.7) > 6.0);
    close(creepage(1.0), 3.0, 1e-6);
}

/// PV-SPACE-3.7
#[test]
fn between_two_boards_there_is_air_and_no_surface() {
    let mut board = board();
    board.outlines = vec![rect(0.0, 0.0, 10.0, 20.0), rect(12.0, 0.0, 22.0, 20.0)];
    board.zones = vec![
        copper(L, TOP, [2.0, 5.0, 9.0, 10.0]),
        copper(N, BOTTOM, [15.0, 5.0, 20.0, 10.0]),
    ];
    let found = spacing(&board);
    assert!(found.creepage.is_none());
    close(
        length(found.clearance.as_ref()),
        1.0 + 2.0_f64.hypot(BODY) + 3.0,
        1e-6,
    );
}

/// PV-SPACE-1.1, 2.2, 2.5
#[test]
fn what_is_missing_or_assumed_is_noted_and_unknown_nets_have_no_answer() {
    let mut board = Board::new(2);
    board.nets = vec![Net::new("L"), Net::new("N")];
    board.zones = vec![
        copper(L, TOP, [5.0, 5.0, 10.0, 10.0]),
        copper(N, TOP, [12.0, 5.0, 20.0, 10.0]),
    ];
    board.zones[1].fill.clear();
    board.stack_regions = vec![StackRegion {
        name: "Tail".into(),
        stack_name: "Flex".into(),
        is_flex: true,
        polygon: Polygon::simple(rect(0.0, 0.0, 2.0, 2.0)),
        layers: vec![row(StackMaterial::Copper, Some(TOP), FOIL)],
        materials: Vec::new(),
        top: mm(0.1),
        bottom: mm(0.0),
    }];
    let finder = SpacingFinder::new(&board, &SpacingOptions::default());
    let found = finder.between(L, N).unwrap();
    assert_eq!(
        found.notes,
        [
            SpacingNote::NoOutline,
            SpacingNote::AssumedHeights,
            SpacingNote::StackRegions,
            SpacingNote::ZoneWithoutFill { zone: 1 },
        ]
    );
    assert!(found.gap.is_none() && found.clearance.is_none() && found.creepage.is_none());
    assert!(finder.between(L, L).is_none() && finder.between(L, 7).is_none());
    let empty = Board::default();
    let finder = SpacingFinder::new(&empty, &SpacingOptions::default());
    assert!(finder.between(0, 1).is_none());
}

/// PV-SPACE-1.4
#[test]
fn copper_that_touches_is_0_apart() {
    let mut board = board();
    board.zones = vec![
        copper(L, TOP, [5.0, 5.0, 10.0, 10.0]),
        copper(N, TOP, [6.0, 6.0, 7.0, 7.0]),
    ];
    let found = spacing(&board);
    close(length(found.gap.as_ref()), 0.0, 0.0);
    close(length(found.clearance.as_ref()), 0.0, 0.0);
    close(length(found.creepage.as_ref()), 0.0, 0.0);
}

/// PV-SPACE-3.6
#[test]
fn a_wider_bridge_never_makes_a_way_over_a_wide_opening_longer() {
    // The opening stays, as it is far wider than what is bridged. The short way is down its long side.
    for turned in [0.0_f64, 17.0, 33.0, 71.0] {
        for corner in [90.0_f64, 84.0, 66.0] {
            let (sin, cos) = turned.to_radians().sin_cos();
            let place = |x: f64, y: f64| at(30.0 + x * cos - y * sin, 30.0 + x * sin + y * cos);
            let slant = 8.0 / corner.to_radians().tan();
            let mut board = board();
            board.outlines = vec![rect(0.0, 0.0, 60.0, 60.0)];
            board.cutouts = vec![Contour::from_points(&[
                place(-4.0, -10.0 - slant),
                place(4.0, -10.0),
                place(4.0, 10.0),
                place(-4.0, 10.0 - slant),
            ])];
            let pad = |net, layer, y| Track {
                net: Some(net),
                ..Track::new(
                    layer,
                    mm(1.0),
                    Shape::Line {
                        start: place(6.5, y),
                        end: place(6.5, y + 0.5),
                    },
                )
            };
            board.tracks = vec![pad(L, TOP, -2.0), pad(N, BOTTOM, 2.0)];
            let creepage = |bridged| {
                let options = SpacingOptions {
                    bridged,
                    ..SpacingOptions::default()
                };
                let found = SpacingFinder::new(&board, &options).between(L, N).unwrap();
                length(found.creepage.as_ref())
            };
            let open = creepage(0.0);
            for bridged in [1.5, 1.8, 2.0, 4.0] {
                let found = creepage(bridged);
                assert!(
                    found <= open + 1e-6,
                    "{found} with {bridged} and {open} without, turned by {turned} with {corner}"
                );
            }
        }
    }
}
