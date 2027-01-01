//! Clearance and creepage among boards and bodies (PV-SPACE-5), against lengths worked out by hand.

use std::f64::consts::PI;

use ecad_model::board::{Board, Drill, Hole, Net, Via, Zone};
use ecad_model::geometry::{Contour, Point, Polygon, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use pcb_scene3d::math::{IDENTITY, Mat4, mul, rotate_x, rotate_y, translate};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::spacing::{
    BodyPath, BodySpacing, Conductor, On, SpacingEnd, SpacingFinder, SpacingNote, SpacingOptions,
    Surroundings,
};

type V3 = [f64; 3];
type Triangles = Vec<[V3; 3]>;

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;
/// Height between the outer copper, and half of it.
const BODY: f64 = 1.5;
const FACE: f64 = BODY / 2.0;
const L: usize = 0;
const N: usize = 1;
const PE: usize = 2;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Contour {
    Contour::rect(Point::from_mm(x0, y0), Point::from_mm(x1, y1))
}

/// 40 × 20 mm from the origin with the nets L, N and PE.
fn board(copper: Vec<Zone>) -> Board {
    let row = |material, layer, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    Board {
        outlines: vec![rect(0.0, 0.0, 40.0, 20.0)],
        stackup: vec![
            row(StackMaterial::Copper, Some(TOP), 0.035),
            row(StackMaterial::Dielectric, None, BODY),
            row(StackMaterial::Copper, Some(BOTTOM), 0.035),
        ],
        thickness: mm(BODY + 0.07),
        nets: ["L", "N", "PE"].map(Net::new).into(),
        zones: copper,
        ..Board::new(2)
    }
}

fn copper(net: usize, layer: Layer, [x0, y0, x1, y1]: [f64; 4]) -> Zone {
    let outline = rect(x0, y0, x1, y1);
    Zone {
        net: Some(net),
        fill: vec![Polygon::simple(outline.clone())],
        ..Zone::new(layer, outline)
    }
}

/// L on the left and N on the right, 10 mm apart.
fn two() -> Vec<Zone> {
    vec![
        copper(L, TOP, [5.0, 5.0, 15.0, 15.0]),
        copper(N, TOP, [25.0, 5.0, 35.0, 15.0]),
    ]
}

fn triangles(mesh: &Mesh) -> Triangles {
    let corner = |i: u32| mesh.positions[i as usize].map(f64::from);
    let all = mesh.indices.as_chunks::<3>().0.iter();
    all.map(|t| t.map(corner)).collect()
}

fn block(low: V3, high: V3) -> Triangles {
    triangles(&Mesh::block("", low, high))
}

fn net(board: usize, net: usize) -> SpacingEnd {
    SpacingEnd {
        nets: vec![(board, net)],
        bodies: vec![],
    }
}

fn bodies(bodies: &[usize]) -> SpacingEnd {
    SpacingEnd {
        nets: vec![],
        bodies: bodies.to_vec(),
    }
}

fn consistent(path: &BodyPath) {
    let legs = path.points.array_windows().map(|[a, b]| dist(*a, *b));
    let sum: f64 = legs.sum();
    assert!((sum - path.length).abs() < 1e-4, "{path:?} is {sum} long");
    assert_eq!(path.legs.len() + 1, path.points.len().max(1));
}

fn dist(a: V3, b: V3) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

fn check(found: &BodySpacing) {
    let all = [&found.gap, &found.clearance, &found.creepage];
    let mut least = 0.0;
    for path in all.into_iter().flatten() {
        consistent(path);
        assert!(path.length >= least - 1e-6, "{found:?}");
        least = path.length;
    }
}

fn between(all: &Surroundings<'_>, a: &SpacingEnd, b: &SpacingEnd) -> BodySpacing {
    let found = all.between(a, b);
    check(&found);
    found
}

fn length(path: Option<&BodyPath>) -> f64 {
    path.map_or(f64::NAN, |p| p.length)
}

fn close(value: f64, expected: f64) {
    assert!(
        (value - expected).abs() < 2e-3 * expected.max(1.0),
        "{value} is not {expected}"
    );
}

/// PV-SPACE-5.4
#[test]
fn a_joint_between_a_body_and_the_board_is_a_way() {
    let board = board(two());
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&board, &IDENTITY);
    // It stands on the board across its whole width.
    all.add_body(
        block([19.0, -5.0, FACE - 0.2], [21.0, 25.0, FACE + 4.0]),
        false,
    );
    let found = between(&all, &net(0, L), &net(0, N));
    close(length(found.creepage.as_ref()), 10.0);
    close(length(found.clearance.as_ref()), 10.0);
}

/// A part across a slot and a post under the board, both so far from its faces.
fn lies_on_the_board(lift: f64, touches: bool) {
    let mut board = board(two());
    board.cutouts = vec![rect(19.0, 2.0, 21.0, 18.0)];
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&board, &IDENTITY);
    let low = FACE + lift;
    all.add_body(block([17.0, 8.0, low], [23.0, 12.0, low + 2.0]), false);
    let across = between(&all, &net(0, L), &net(0, N)).creepage;
    let around = 2.0 * 4.0_f64.hypot(3.0) + 2.0;
    // Up onto the part and down again, straight or on a slant.
    let expected = if touches {
        10.0..=10.0 + 2.0 * lift + 1e-3
    } else {
        around - 1e-3..=around + 1e-3
    };
    let found = length(across.as_ref());
    assert!(expected.contains(&found), "{lift}: {found}");

    // A post under the board belongs to the housing.
    let top = -FACE - lift;
    let post = all.add_body(block([28.0, 16.0, top - 5.0], [30.0, 18.0, top]), false);
    let to_post = between(&all, &net(0, N), &bodies(&[post])).creepage;
    assert_eq!(to_post.is_some(), touches, "{lift}: {to_post:?}");
}

/// PV-SPACE-5.3
#[test]
fn what_lies_on_the_face_touches_the_board() {
    lies_on_the_board(0.0, true);
}

/// PV-SPACE-5.3: a scene seats parts at this height over the face, and a housing holds the outside of the mask.
#[test]
fn what_lies_on_the_solder_mask_touches_the_board() {
    lies_on_the_board(0.07, true);
}

/// PV-SPACE-5.3
#[test]
fn what_is_over_the_solder_mask_does_not_touch_the_board() {
    lies_on_the_board(0.2, false);
}

/// PV-SPACE-5.2, 5.3
#[test]
fn a_package_that_lies_across_a_slot_is_a_bridge() {
    let mut board = board(two());
    board.cutouts = vec![rect(19.0, 2.0, 21.0, 18.0)];
    let bare = SpacingFinder::new(&board, &SpacingOptions::default());
    let bare = bare.between(L, N).unwrap();
    let around = 2.0 * 4.0_f64.hypot(3.0) + 2.0;
    close(bare.creepage.unwrap().length, around);

    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&board, &IDENTITY);
    let part = all.add_body(block([17.0, 8.0, FACE], [23.0, 12.0, FACE + 2.0]), false);
    let found = between(&all, &net(0, L), &net(0, N));
    close(length(found.creepage.as_ref()), 10.0);
    let path = found.creepage.unwrap();
    assert!(path.legs.contains(&On::Body { body: part }), "{path:?}");
    assert_eq!(path.over, []);
    assert_eq!(path.layers, [Some(TOP); 2]);
}

/// PV-SPACE-5.5
#[test]
fn leads_shorten_both_ways_and_metal_on_the_way_is_named() {
    let board = board(two());
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&board, &IDENTITY);
    all.add_body(
        block([15.0, 8.0, FACE + 0.5], [25.0, 12.0, FACE + 3.5]),
        false,
    );
    let left = all.add_body(block([14.0, 9.0, FACE], [17.0, 11.0, FACE + 1.5]), true);
    let right = all.add_body(block([23.0, 9.0, FACE], [26.0, 11.0, FACE + 1.5]), true);
    let mut ends = [net(0, L), net(0, N)];
    ends[0].bodies.push(left);
    ends[1].bodies.push(right);
    let found = between(&all, &ends[0], &ends[1]);
    close(length(found.gap.as_ref()), 6.0);
    close(length(found.clearance.as_ref()), 6.0);
    close(length(found.creepage.as_ref()), 6.0);
    let path = found.creepage.unwrap();
    assert_eq!(
        path.ends,
        [On::Body { body: left }, On::Body { body: right }]
    );

    // A shield around the middle of the body.
    let shield = all.add_body(
        block([19.0, 7.9, FACE + 0.4], [21.0, 12.1, FACE + 3.6]),
        true,
    );
    let found = between(&all, &ends[0], &ends[1]);
    let path = found.creepage.unwrap();
    assert!(path.over.is_empty() || path.over == [Conductor::Body { body: shield }]);
}

fn between_blocks(a: Triangles, b: Triangles, insulator: Triangles) -> BodySpacing {
    let mut all = Surroundings::new(&SpacingOptions::default());
    let a = all.add_body(a, true);
    let b = all.add_body(b, true);
    all.add_body(insulator, false);
    between(&all, &bodies(&[a]), &bodies(&[b]))
}

/// PV-SPACE-5.2
#[test]
fn air_goes_around_a_housing_wall_and_over_its_edge() {
    // A plate stands free between two metal blocks.
    let found = between_blocks(
        block([0.0; 3], [2.0; 3]),
        block([12.0, 0.0, 0.0], [14.0, 2.0, 2.0]),
        block([6.0, -50.0, -30.0], [8.0, 50.0, 5.0]),
    );
    close(length(found.gap.as_ref()), 10.0);
    close(
        length(found.clearance.as_ref()),
        2.0 * 4.0_f64.hypot(3.0) + 2.0,
    );
    assert!(found.creepage.is_none());
}

/// PV-SPACE-5.2
#[test]
fn air_cannot_reach_buried_ends_even_when_the_line_crosses_no_face() {
    let found = between_blocks(
        block([-2.0, 0.0, 0.0], [-1.0, 1.0, 1.0]),
        block([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]),
        block([-3.0, -1.0, -1.0], [3.0, 2.0, 2.0]),
    );
    close(length(found.gap.as_ref()), 2.0);
    assert!(found.clearance.is_none(), "{found:?}");
    assert!(found.creepage.is_none(), "{found:?}");
}

/// PV-SPACE-5.2
#[test]
fn a_way_around_a_round_post_follows_it() {
    let circle: Vec<[f64; 2]> = (0..96)
        .map(|i| {
            let (s, c) = (f64::from(i) * PI / 48.0).sin_cos();
            [3.0 * c, 3.0 * s]
        })
        .collect();
    let mut post = Mesh::new("", 0);
    post.prism(&[circle], -40.0, 40.0);
    let found = between_blocks(
        block([-7.0, -0.001, 0.0], [-6.0, 0.001, 0.1]),
        block([6.0, -0.001, 0.0], [7.0, 0.001, 0.1]),
        triangles(&post),
    );
    // Two tangents from 6 mm and the arc between.
    let tangent = (36.0_f64 - 9.0).sqrt();
    let arc = 3.0 * (PI - 2.0 * (3.0_f64 / 6.0).acos());
    close(length(found.clearance.as_ref()), 2.0 * tangent + arc);
}

/// PV-SPACE-5.1, 5.7
#[test]
fn from_a_net_to_a_housing_the_way_goes_over_the_spacer() {
    let board = board(vec![copper(L, BOTTOM, [5.0, 5.0, 15.0, 15.0])]);
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&board, &IDENTITY);
    let case = all.add_body(
        block([-10.0, -10.0, -12.0], [50.0, 30.0, -FACE - 6.0]),
        true,
    );
    let found = between(&all, &net(0, L), &bodies(&[case]));
    close(length(found.clearance.as_ref()), 6.0);
    assert!(found.creepage.is_none());
    all.add_body(block([20.0, 8.0, -FACE - 6.0], [24.0, 12.0, -FACE]), false);
    let found = between(&all, &net(0, L), &bodies(&[case]));
    close(length(found.creepage.as_ref()), 5.0 + 6.0);
    let path = found.creepage.unwrap();
    assert_eq!(path.ends, [On::Board { board: 0 }, On::Body { body: case }]);
    assert_eq!(path.layers, [Some(BOTTOM), None]);
}

/// PV-SPACE-5.1
#[test]
fn two_boards_at_an_angle_have_a_clearance_between_them() {
    let first = board(two());
    let second = board(two());
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&first, &IDENTITY);
    // The second one lies above the first, turned upside down.
    let place = mul(&translate(0.0, 20.0, 10.0), &rotate_x(180.0));
    all.add_board(&second, &place);
    let found = between(&all, &net(0, L), &net(1, L));
    close(length(found.clearance.as_ref()), 10.0 - BODY);
    let found = between(&all, &net(0, L), &net(1, N));
    close(
        length(found.clearance.as_ref()),
        10.0_f64.hypot(10.0 - BODY),
    );
    assert!(found.creepage.is_none());
}

/// PV-SPACE-5.2
#[test]
fn a_board_through_a_slot_blocks_the_way_across_it() {
    let mut main = board(two());
    main.cutouts = vec![rect(19.0, 2.0, 21.0, 18.0)];
    let mut rib = board(vec![]);
    rib.outlines = vec![rect(-5.0, 2.0, 5.0, 18.0)];
    for bridged in [0.0, 3.0] {
        let mut all = Surroundings::new(&SpacingOptions {
            bridged,
            ..SpacingOptions::default()
        });
        all.add_board(&main, &IDENTITY);
        all.add_board(&rib, &mul(&translate(20.0, 0.0, 0.0), &rotate_y(90.0)));
        let found = between(&all, &net(0, L), &net(0, N));
        // The nearer edge is 3 mm beyond the copper, closer than the top of the rib.
        close(length(found.gap.as_ref()), 10.0);
        close(
            length(found.clearance.as_ref()),
            2.0 * (5.0 - FACE).hypot(3.0) + BODY,
        );
        assert!(length(found.creepage.as_ref()) <= 12.01, "{found:?}");
    }
}

/// PV-SPACE-5.1
#[test]
fn what_is_assumed_of_another_board_is_noted_however_far_away_it_is() {
    let own = board(two());
    let bare = Board {
        outlines: Vec::new(),
        stackup: Vec::new(),
        ..board(two())
    };
    for up in [3.0, 300.0] {
        let mut all = Surroundings::new(&SpacingOptions::default());
        all.add_board(&own, &IDENTITY);
        all.add_board(&bare, &translate(0.0, 0.0, up));
        let found = between(&all, &net(0, L), &net(0, N));
        assert_eq!(
            found.notes,
            [
                (1, SpacingNote::NoOutline),
                (1, SpacingNote::AssumedHeights)
            ],
            "{up} mm up"
        );
    }
}

/// PV-SPACE-5.5
#[test]
fn copper_of_another_net_under_a_way_is_named_with_its_board() {
    let mut zones = two();
    zones.push(copper(PE, TOP, [19.0, 0.0, 21.0, 20.0]));
    let board = board(zones);
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&board, &moved_up());
    let found = between(&all, &net(0, L), &net(0, N));
    let path = found.creepage.unwrap();
    close(path.length, 10.0);
    assert_eq!(
        path.over,
        [Conductor::Copper {
            board: 0,
            net: Some(PE)
        }]
    );
    assert!((path.points[0][2] - FACE - 7.0).abs() < 1e-6);
}

fn moved_up() -> Mat4 {
    translate(3.0, 4.0, 7.0)
}

/// Numbers that look random and are the same each time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, from: f64, to: f64) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        from + (to - from) * ((self.0 >> 33) as f64 / (1_u64 << 31) as f64)
    }
}

/// The board as nothing but triangles has the lengths that the search for boards finds, which are exact.
fn compare(board: &Board) {
    let exact = SpacingFinder::new(board, &SpacingOptions::default());
    let exact = exact.between(L, N).unwrap();

    let ring = |c: &Contour| {
        let b = c.bbox();
        let at = |v: i64| v as f64 / 1e6;
        vec![
            [at(b.min.x), at(b.min.y)],
            [at(b.max.x), at(b.min.y)],
            [at(b.max.x), at(b.max.y)],
            [at(b.min.x), at(b.max.y)],
        ]
    };
    let mut solid = Mesh::new("", 0);
    let mut rings = vec![ring(&board.outlines[0])];
    rings.extend(board.cutouts.iter().map(ring));
    solid.prism(&rings, -FACE, FACE);
    let mut all = Surroundings::new(&SpacingOptions::default());
    let mut ends = Vec::new();
    for zone in &board.zones {
        let z = if zone.layer == TOP { FACE } else { -FACE };
        let mut flat = Mesh::new("", 0);
        flat.flat(&[ring(&zone.outline)], z, true);
        ends.push(bodies(&[all.add_body(triangles(&flat), true)]));
    }
    all.add_body(triangles(&solid), false);
    let found = between(&all, &ends[0], &ends[1]);
    for (name, exact, found) in [
        ("clearance", exact.clearance, found.clearance),
        ("creepage", exact.creepage, found.creepage),
    ] {
        let (exact, found) = (exact.unwrap().length, found.unwrap().length);
        assert!(found > exact - 1e-3, "{name} {found} is less than {exact}");
        assert!(
            found < exact * 1.0005 + 1e-3,
            "{name} {found} is more than {exact}"
        );
    }
}

/// Boards with up to five openings as bodies, of which only those from `first` on are compared.
fn compare_from(first: usize, count: usize) {
    let mut dice = Dice(7);
    for round in 0..first + count {
        let spots = [[5.0, 5.0], [35.0, 15.0], [5.0, 15.0], [35.0, 5.0]];
        let mut zones = Vec::new();
        for net in [L, N] {
            let spot = spots[(net * 2 + round) % 4];
            let (x, y) = (spot[0] + dice.roll(-4.0, 2.0), spot[1]);
            let y = y + dice.roll(-3.0, 3.0);
            let layer = if dice.roll(0.0, 1.0) > 0.5 {
                TOP
            } else {
                BOTTOM
            };
            let size = dice.roll(0.5, 1.8);
            zones.push(copper(net, layer, [x, y, x + size, y + size]));
        }
        let mut board = board(zones);
        for column in 0..5 {
            let x = 7.0 + 6.0 * f64::from(column) + dice.roll(-1.0, 1.0);
            let y = dice.roll(1.0, 9.0);
            let tall = dice.roll(2.0, 9.0);
            let hole = rect(x, y, x + dice.roll(0.5, 3.0), y + tall);
            let is_clear = board.zones.iter().all(|z| {
                let (a, b) = (z.outline.bbox(), hole.bbox());
                a.max.x < b.min.x || b.max.x < a.min.x || a.max.y < b.min.y || b.max.y < a.min.y
            });
            if is_clear {
                board.cutouts.push(hole);
            }
        }
        if round >= first {
            compare(&board);
        }
    }
}

/// PV-SPACE-5.6
#[test]
fn a_board_given_as_a_body_has_the_lengths_of_the_exact_search() {
    compare_from(0, 10);
}

/// PV-SPACE-5.6
#[test]
fn more_boards_given_as_a_body_have_the_lengths_of_the_exact_search() {
    compare_from(10, 10);
}

/// PV-SPACE-5.6: hundreds of holes divide a face into thin triangles, and the way over it is straight all the same.
#[test]
fn a_face_full_of_holes_has_the_lengths_of_the_exact_search() {
    let mut dice = Dice(3);
    let mut board = board(vec![
        copper(L, TOP, [1.0, 8.0, 3.0, 10.0]),
        copper(N, TOP, [37.0, 11.0, 39.0, 13.0]),
    ]);
    for column in 0..22 {
        for row in 0..12 {
            let x = 4.0 + 1.45 * f64::from(column) + dice.roll(0.0, 0.7);
            let y = 1.0 + 1.5 * f64::from(row) + dice.roll(0.0, 0.7);
            board.cutouts.push(rect(x, y, x + 0.6, y + 0.6));
        }
    }
    compare(&board);
}

/// PV-SPACE-5.1, 5.6: two ways over the face are nearly the same length here, and the order of the ends does not count.
#[test]
fn another_board_makes_no_creepage_longer() {
    const INNER: Layer = Layer::Copper(1);
    let mut board = board(vec![copper(L, INNER, [1.6839, 5.6113, 4.2839, 7.2491])]);
    let row = |material, layer, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    board.copper_layer_count = 3;
    board.stackup = vec![
        row(StackMaterial::Copper, Some(TOP), 0.035),
        row(StackMaterial::Dielectric, None, 0.7325),
        row(StackMaterial::Copper, Some(INNER), 0.035),
        row(StackMaterial::Dielectric, None, 0.7325),
        row(StackMaterial::Copper, Some(BOTTOM), 0.035),
    ];
    let outline = [
        [0.0, 0.0],
        [6.0302, 0.0],
        [6.0302, 4.4042],
        [7.8048, 4.4042],
        [7.8048, 0.0],
        [15.0, 0.0],
        [15.0, 15.0],
        [0.0, 15.0],
    ];
    board.outlines = vec![Contour::from_points(
        &outline.map(|[x, y]| Point::from_mm(x, y)),
    )];
    board.cutouts = vec![
        rect(1.2717, 0.8792, 4.3313, 2.6152),
        rect(11.4718, 1.2095, 14.2424, 2.3353),
        rect(12.7662, 7.4955, 13.0702, 8.9687),
    ];
    let span = LayerSpan {
        from: TOP,
        to: INNER,
    };
    board.holes = vec![Hole {
        position: Point::from_mm(2.9839, 6.9113),
        drill: Drill {
            diameter: mm(0.7375),
            ..Drill::default()
        },
        span: Some(span),
        ..Hole::default()
    }];
    let via = |net, x, y, drill, span| Via {
        net: Some(net),
        span,
        ..Via::new(Point::from_mm(x, y), mm(drill + 0.3), mm(drill))
    };
    board.vias = vec![
        via(N, 7.4324, 13.0944, 0.3, span),
        via(PE, 12.4472, 12.2826, 0.4693, LayerSpan::THROUGH),
    ];
    let other = self::board(vec![]);
    for height in [3.0, 300.0] {
        let mut all = Surroundings::new(&SpacingOptions::default());
        all.add_board(&other, &translate(0.0, 0.0, height));
        let own = all.add_board(&board, &IDENTITY);
        let ends = [net(own, L), net(own, N)];
        for [a, b] in [[&ends[0], &ends[1]], [&ends[1], &ends[0]]] {
            let found = length(between(&all, a, b).creepage.as_ref());
            assert!((found - 7.6819).abs() < 4e-3, "{found} at {height}");
        }
    }
}

/// PV-SPACE-5.6
#[test]
fn a_way_over_a_box_unfolds_it() {
    // The spider and the fly in a room of 30 × 12 × 12, here on the outside of a box: 40 and not 42.
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_body(block([0.0, 0.0, 0.0], [30.0, 12.0, 12.0]), false);
    let dot = |x: f64, z: f64| vec![[[x, 6.0, z], [x, 6.0 + 1e-4, z], [x, 6.0, z + 1e-4]]];
    let spider = all.add_body(dot(0.0, 11.0), true);
    let fly = all.add_body(dot(30.0, 1.0), true);
    let found = between(&all, &bodies(&[spider]), &bodies(&[fly]));
    let length = length(found.creepage.as_ref());
    assert!((length - 40.0).abs() < 0.01, "{length}");
}

/// Whether a line goes through the inside of a box.
fn goes_through(from: V3, to: V3, (low, high): (V3, V3)) -> bool {
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for i in 0..3 {
        let way = to[i] - from[i];
        let (a, b) = (low[i] + 1e-6 - from[i], high[i] - 1e-6 - from[i]);
        if way.abs() < 1e-12 {
            if a > 0.0 || b < 0.0 {
                return false;
            }
        } else {
            enter = enter.max((a / way).min(b / way));
            leave = leave.min((a / way).max(b / way));
        }
    }
    enter < leave
}

/// The shortest way over places on the edges of boxes, each line asked of each box.
fn by_all_lines(from: V3, to: V3, boxes: &[(V3, V3)]) -> f64 {
    const PARTS: u32 = 24;
    let mut places = vec![from, to];
    for (low, high) in boxes {
        for axis in 0..3 {
            for corner in 0..4 {
                for part in 0..=PARTS {
                    let mut p = *low;
                    p[axis] += (high[axis] - low[axis]) * f64::from(part) / f64::from(PARTS);
                    for (bit, other) in [(1, (axis + 1) % 3), (2, (axis + 2) % 3)] {
                        if corner & bit != 0 {
                            p[other] = high[other];
                        }
                    }
                    places.push(p);
                }
            }
        }
    }
    let mut cost = vec![f64::INFINITY; places.len()];
    let mut is_done = vec![false; places.len()];
    cost[0] = 0.0;
    loop {
        let open = (0..places.len()).filter(|i| !is_done[*i]);
        let next = open.min_by(|a, b| {
            let least = |i: usize| cost[i] + dist(places[i], to);
            least(*a).total_cmp(&least(*b))
        });
        let at = next.unwrap();
        if at == 1 {
            return cost[1];
        }
        is_done[at] = true;
        for other in 0..places.len() {
            let whole = cost[at] + dist(places[at], places[other]);
            let is_free = || {
                !boxes
                    .iter()
                    .any(|b| goes_through(places[at], places[other], *b))
            };
            if whole < cost[other] && is_free() {
                cost[other] = whole;
            }
        }
    }
}

/// PV-SPACE-5.6
#[test]
fn air_among_boxes_is_as_short_as_trying_every_line() {
    let mut dice = Dice(11);
    for _ in 0..6 {
        let mut all = Surroundings::new(&SpacingOptions::default());
        let mut boxes: Vec<(V3, V3)> = Vec::new();
        for i in 0..4 {
            let x = 2.0 + 4.0 * f64::from(i);
            let low = [x, dice.roll(-8.0, -0.5), dice.roll(-8.0, -0.5)];
            let high = [
                x + dice.roll(0.5, 3.5),
                dice.roll(0.5, 8.0),
                dice.roll(0.5, 8.0),
            ];
            boxes.push((low, high));
            all.add_body(block(low, high), i % 2 == 0);
        }
        let dot = |x: f64| vec![[[x, 0.0, 0.0], [x, 1e-5, 0.0], [x, 0.0, 1e-5]]];
        let ends = [0.0, 20.0].map(|x| bodies(&[all.add_body(dot(x), true)]));
        let found = length(between(&all, &ends[0], &ends[1]).clearance.as_ref());
        let tried = by_all_lines([0.0; 3], [20.0, 0.0, 0.0], &boxes);
        assert!(found < tried + 1e-3, "{found} is more than {tried}");
        assert!(found > tried * 0.99, "{found} is less than {tried}");
    }
}

/// PV-SPACE-5.2
#[test]
fn air_goes_over_the_edge_of_a_board_of_any_size() {
    for size in [12.0, 40.0, 100.0, 300.0] {
        let middle = size / 2.0;
        let pad = [size - 4.9, middle - 1.0, size - 2.9, middle + 1.0];
        let mut board = board(vec![copper(L, TOP, pad)]);
        board.outlines = vec![rect(0.0, 0.0, size, size)];
        let mut all = Surroundings::new(&SpacingOptions::default());
        all.add_board(&board, &IDENTITY);
        // Beside the edge and 5 mm lower than the pad.
        let low = [size + 7.1, middle - 3.0, -20.0];
        let case = all.add_body(block(low, [size + 10.0, middle + 3.0, FACE - 5.0]), true);
        let found = between(&all, &net(0, L), &bodies(&[case]));
        close(length(found.clearance.as_ref()), 2.9 + 7.1_f64.hypot(5.0));
    }
}

/// PV-SPACE-2.4, 5.5
#[test]
fn a_way_over_the_bare_side_of_a_board_runs_over_no_copper() {
    let mut board = board(vec![copper(PE, TOP, [15.0, 5.0, 25.0, 15.0])]);
    board.copper_layer_count = 1;
    board.stackup.pop();
    for (side, over) in [
        (
            1.0,
            vec![Conductor::Copper {
                board: 0,
                net: Some(PE),
            }],
        ),
        (-1.0, vec![]),
    ] {
        let mut all = Surroundings::new(&SpacingOptions::default());
        all.add_board(&board, &IDENTITY);
        let [a, b] = [10.0, 28.0].map(|x| {
            let (low, high) = if side > 0.0 {
                (FACE, 3.0)
            } else {
                (-3.0, -FACE)
            };
            all.add_body(block([x, 9.0, low], [x + 2.0, 11.0, high]), true)
        });
        let found = between(&all, &bodies(&[a]), &bodies(&[b]))
            .creepage
            .unwrap();
        close(found.length, 16.0);
        assert_eq!(found.over, over, "{found:?}");
    }
}

/// PV-SPACE-3.6, 5.3
#[test]
fn a_bridge_among_bodies_crosses_narrow_openings_and_no_wide_ones() {
    let mut board = board(two());
    board.cutouts = vec![rect(16.0, 2.0, 16.8, 18.0), rect(19.0, 1.0, 23.0, 19.0)];
    let options = SpacingOptions {
        bridged: 1.0,
        ..SpacingOptions::default()
    };
    let alone = SpacingFinder::new(&board, &options).between(L, N).unwrap();
    let alone = alone.creepage.unwrap().length;
    let mut all = Surroundings::new(&options);
    all.add_board(&board, &IDENTITY);
    // A small part that changes nothing.
    all.add_body(block([17.0, 9.0, FACE], [18.0, 10.0, 1.5]), false);
    let found = between(&all, &net(0, L), &net(0, N));
    close(length(found.creepage.as_ref()), alone);
    assert!(alone > 11.0, "{alone} goes around the wide one");
}

/// PV-SPACE-5.1
#[test]
fn a_question_takes_in_what_was_added_since_the_last_one() {
    let board = board(two());
    let mut all = Surroundings::new(&SpacingOptions::default());
    all.add_board(&board, &IDENTITY);
    let ask = |all: &Surroundings<'_>| between(all, &net(0, L), &net(0, N));
    let alone = ask(&all);
    close(length(alone.clearance.as_ref()), 10.0);
    // Far from both nets, so it changes nothing.
    all.add_body(
        block([5.0, 5.0, FACE + 30.0], [35.0, 15.0, FACE + 31.0]),
        true,
    );
    let with_far = ask(&all);
    assert_eq!(with_far, alone);
    // The end is not there before its body is.
    let wire = bodies(&[1]);
    assert!(between(&all, &net(0, L), &wire).gap.is_none());
    let low = FACE + 2.0;
    assert_eq!(
        all.add_body(block([9.0, 9.0, low], [11.0, 11.0, low + 1.0]), true),
        1
    );
    close(
        length(between(&all, &net(0, L), &wire).clearance.as_ref()),
        2.0,
    );
}
