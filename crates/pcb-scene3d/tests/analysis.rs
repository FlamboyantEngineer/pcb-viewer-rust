//! The solids of a board for analysis (PV-SOLID), against dimensions worked out by hand.
#![allow(
    clippy::float_cmp,
    reason = "ids, revisions and values passed through are compared as they are"
)]

mod common;

use std::collections::BTreeSet;
use std::f64::consts::PI;

use common::{
    CAP, EDGE, GND, HEIGHT, IN1, SIG, VCC, WALL, at, board, drilled_pad, track, via, zone,
};
use ecad_model::board::{Board, EdgeContour, HoleFill, PlatedEdge, StackRegion, ValueSource};
use ecad_model::geometry::{Contour, Point, Polygon, mm};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use pcb_scene3d::analysis::{
    Analysis, AnalysisOptions, AnalysisView, EdgeProblem, Finding, HoleRef, Origin, Part, Role,
    Severity, Solid, SolidId, Thickness, build,
};
use pcb_scene3d::math::{cross, dot};
use pcb_scene3d::{SceneOptions, build_scene};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

fn solids(board: &Board) -> Analysis {
    build(board, &AnalysisOptions::default())
}

fn near(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance
}

/// The only solid of a part.
fn only(analysis: &Analysis, part: Part) -> &Solid {
    let id = SolidId {
        region: None,
        part,
        piece: 0,
    };
    let solid = analysis.solid(id).unwrap_or_else(|| panic!("no {id}"));
    let next = SolidId { piece: 1, ..id };
    assert!(analysis.solid(next).is_none(), "{id} has several pieces");
    solid
}

fn index(analysis: &Analysis, part: Part) -> usize {
    let id = only(analysis, part).id;
    analysis.solids.iter().position(|s| s.id == id).unwrap()
}

/// The area two parts share.
fn contact(analysis: &Analysis, a: Part, b: Part) -> f64 {
    let (a, b) = (index(analysis, a), index(analysis, b));
    let pair = [a.min(b), a.max(b)];
    let found = analysis.contacts.iter().find(|c| c.solids == pair);
    found.map_or(0.0, |c| c.area)
}

fn are_joined(analysis: &Analysis, a: Part, b: Part) -> bool {
    analysis.conductor_of(index(analysis, a)).unwrap()
        == analysis.conductor_of(index(analysis, b)).unwrap()
}

/// PV-SOLID-1.2, PV-SOLID-3.2: half a tube, as high as the board, with an open mouth.
#[test]
fn a_castellated_hole_keeps_the_half_of_its_wall_that_is_on_the_board() {
    let a = solids(&board());
    let wall = only(&a, Part::HoleWall(HoleRef::Pad(0)));
    assert_eq!(
        wall.role,
        Role::HoleWall {
            is_castellated: true
        }
    );
    assert_eq!((wall.net, wall.thickness), (Some(SIG), WALL));
    assert!(near(wall.height(), HEIGHT, 1e-9), "{}", wall.height());
    let half = PI / 2.0 * ((0.5 + WALL).powi(2) - 0.25);
    let volume = wall.volume();
    assert!(
        near(volume, half * HEIGHT, 0.01 * half * HEIGHT),
        "{volume}"
    );
    // The copper is on the board side of the hole and nowhere across its mouth.
    let middle = 0.5 + WALL / 2.0;
    assert!(wall.contains([10.0 - middle, 2.0, 0.0]));
    assert!(!wall.contains([10.0 - 0.01, 2.0, 0.0]) && !wall.contains([10.0 + middle, 2.0, 0.0]));
    let (_, hi) = wall.mesh(0).bounds().unwrap();
    assert!(near(f64::from(hi[0]), 10.0, 1e-6), "{hi:?}");
    // Its land ends at the edge and touches the wall along the half circle.
    let land = only(&a, Part::Foil(TOP, Some(SIG)));
    assert!(land.origins.contains(&Origin::Pad(0)) && land.origins.contains(&Origin::Track(0)));
    let shared = contact(
        &a,
        Part::HoleWall(HoleRef::Pad(0)),
        Part::Foil(TOP, Some(SIG)),
    );
    assert!(near(shared, PI * (0.5 + WALL) * 0.035, 1e-4), "{shared}");
    assert!(a.findings.contains(&Finding::Castellated(HoleRef::Pad(0))));
}

/// PV-SOLID-3.3, PV-SOLID-3.4
#[test]
fn only_the_named_part_of_an_edge_is_plated() {
    let a = solids(&board());
    let edge = only(&a, Part::Edge(0));
    assert_eq!((edge.role, edge.net), (Role::EdgePlating, Some(GND)));
    let volume = edge.volume();
    assert!(near(volume, 6.0 * EDGE * HEIGHT, 1e-6), "{volume}");
    let (lo, hi) = edge.mesh(0).bounds().unwrap();
    let expected = [
        [-6.0, -5.0, -HEIGHT / 2.0],
        [0.0, -5.0 + EDGE, HEIGHT / 2.0],
    ];
    for (found, expected) in [lo, hi].iter().zip(expected) {
        for (f, e) in found.iter().zip(expected) {
            assert!(near(f64::from(*f), e, 1e-6), "{lo:?} {hi:?}");
        }
    }
    // The rest of the outline is bare: just inside of it there is laminate, no copper.
    for [x, y] in [
        [1.0, -4.99],
        [-7.0, -4.99],
        [-9.99, 0.0],
        [0.0, 4.99],
        [9.99, -3.0],
    ] {
        let here: Vec<_> = a
            .solids
            .iter()
            .filter(|s| s.contains([x, y, 0.0]))
            .collect();
        assert!(
            here.len() == 1 && here[0].role == Role::Dielectric,
            "{x} {y}"
        );
    }
}

/// PV-SOLID-3.3: around a cut-out the corners stay round by the thickness.
#[test]
fn a_plated_cut_out_has_a_closed_wall_of_even_thickness() {
    let a = solids(&board());
    let wall = only(&a, Part::Edge(1));
    let section = 8.0 * EDGE + PI * EDGE * EDGE;
    let volume = wall.volume();
    assert!(near(volume, section * HEIGHT, 1e-4), "{volume} {section}");
    assert_eq!(wall.prisms.len(), 1);
    assert_eq!(
        wall.prisms[0].region[0].len(),
        2,
        "an outline and the opening"
    );
    assert!(wall.contains([-4.0 - EDGE / 2.0, 2.0, 0.0]) && !wall.contains([-3.0, 2.0, 0.0]));
}

/// PV-SOLID-3.5, PV-SOLID-5.2, PV-SOLID-5.3
#[test]
fn a_plane_joins_the_plating_it_reaches_and_no_other_net() {
    let a = solids(&board());
    let plane = Part::Foil(IN1, Some(GND));
    let (edge, cutout) = (Part::Edge(0), Part::Edge(1));
    let hole = Part::HoleWall(HoleRef::Via(0));
    let shared = contact(&a, plane, edge);
    // Along the plating and at its two ends.
    let around = 6.0 + 2.0 * EDGE;
    assert!(near(shared, around * 0.0175, 1e-6), "{shared}");
    assert!(near(
        contact(&a, plane, cutout),
        (8.0 + 2.0 * PI * EDGE) * 0.0175,
        1e-5
    ));
    assert!(are_joined(&a, plane, edge) && are_joined(&a, plane, cutout));
    // The via passes through the plane's opening.
    assert_eq!(contact(&a, plane, hole), 0.0);
    assert!(!are_joined(&a, plane, hole));
    // VCC runs past the plated edge without reaching it.
    assert!(!are_joined(&a, Part::Foil(BOTTOM, Some(VCC)), edge));
    let nets: Vec<_> = a.conductors.iter().map(|c| c.nets.clone()).collect();
    assert_eq!(
        nets,
        [vec![SIG], vec![GND], vec![VCC]],
        "{:?}",
        a.conductors
    );
    assert!(
        !a.findings
            .iter()
            .any(|f| matches!(f, Finding::NetsJoined { .. }))
    );
}

/// PV-SOLID-3.6
#[test]
fn a_filled_and_capped_via_is_a_tube_with_a_fill_between_two_caps() {
    let a = solids(&board());
    let hole = HoleRef::Via(0);
    let [wall, fill, top, bottom] = [
        Part::HoleWall(hole),
        Part::Fill(hole),
        Part::Cap(hole, Side::Top),
        Part::Cap(hole, Side::Bottom),
    ]
    .map(|p| only(&a, p));
    let disc = PI * 0.15 * 0.15;
    for (solid, expected) in [
        (wall, PI * ((0.15 + WALL).powi(2) - 0.15 * 0.15) * HEIGHT),
        (fill, disc * (HEIGHT - 2.0 * CAP)),
        (top, disc * CAP),
        (bottom, disc * CAP),
    ] {
        let volume = solid.volume();
        assert!(
            near(volume, expected, 0.02 * expected),
            "{}: {volume} {expected}",
            solid.id
        );
    }
    assert!(near(top.depths().1, HEIGHT / 2.0, 1e-9) && top.layer == Some(TOP));
    assert!(near(fill.depths().1, top.depths().0, 1e-12));
    assert_eq!(fill.role, Role::Fill(Some(HoleFill::Insulating)));
    // Cap and wall meet around the hole, cap and fill over its section.
    let around = contact(&a, wall.id.part, top.id.part);
    assert!(near(around, 2.0 * PI * 0.15 * CAP, 2e-4), "{around}");
    assert!(near(
        contact(&a, fill.id.part, top.id.part),
        disc,
        0.01 * disc
    ));
    // An insulating fill belongs to no conductor; a conductive one joins the via's.
    assert_eq!(a.conductor_of(index(&a, fill.id.part)), None);
    let mut paste = board();
    paste.plating.fill = Some(HoleFill::Conductive);
    let b = solids(&paste);
    assert!(are_joined(&b, wall.id.part, fill.id.part));
    // Without a cap the fill is flush with the copper.
    paste.vias[0].protection.capped = false;
    let c = solids(&paste);
    assert!(near(only(&c, fill.id.part).height(), HEIGHT, 1e-9));
}

/// PV-SOLID-2.1: every point of the stack is in one body, or in a hole or beside outer copper.
#[test]
fn bodies_fill_the_board_once() {
    let b = board();
    let a = solids(&b);
    let mut state = 1u64;
    let mut random = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as f64 / (1u64 << 31) as f64
    };
    let mut seen = [0; 2];
    for _ in 0..20_000 {
        // Dense around the plated places.
        let [cx, cy, r] = [
            [0.0, 0.0, 10.0],
            [3.0, 0.0, 0.5],
            [9.7, 2.0, 0.7],
            [-3.0, 2.0, 1.1],
        ][(random() * 4.0) as usize];
        let x = cx + (random() * 2.0 - 1.0) * r;
        let y = cy + (random() * 2.0 - 1.0) * r.min(5.0);
        let z = (random() - 0.5) * HEIGHT;
        let is_on_board = x.abs() < 10.0 && y.abs() < 5.0;
        let is_cut = (x + 3.0).abs() < 1.0 && (y - 2.0).abs() < 1.0;
        let from_edge = ((x - 10.0).hypot(y - 2.0) - 0.5).abs();
        if from_edge < 2e-3 {
            continue;
        }
        let is_open = !is_on_board || is_cut || (x - 10.0).hypot(y - 2.0) < 0.5;
        let count = a.solids.iter().filter(|s| s.contains([x, y, z])).count();
        let is_outer = z.abs() > HEIGHT / 2.0 - 0.035;
        let expected = usize::from(!is_open);
        assert!(
            count == expected || (is_outer && count < expected),
            "{count} at {x} {y} {z}"
        );
        seen[count] += 1;
    }
    assert!(seen.iter().all(|n| *n > 1000), "{seen:?}");
    // The dielectrics alone: the core is the board less its openings and plating.
    let core = Part::Dielectric {
        below: Some(IN1),
        row: 0,
    };
    let half = PI / 2.0 * (0.5 + WALL).powi(2);
    let hole = PI * (0.15 + WALL).powi(2);
    let section = 200.0 - 4.0 - half - hole - 6.0 * EDGE - 8.0 * EDGE - PI * EDGE * EDGE;
    let volume = only(&a, core).volume();
    assert!(near(volume, section, 5e-3), "{volume} {section}");
}

/// PV-SOLID-2.3: checked from the triangles, not from the prisms they were made of.
#[test]
fn meshes_are_closed_and_have_the_volume_of_their_solid() {
    let a = solids(&board());
    for solid in &a.solids {
        let mesh = solid.mesh(0);
        let point = |i: u32| mesh.positions[i as usize].map(f64::from);
        let (mut volume, mut sum) = (0.0, [0.0; 3]);
        for t in mesh.indices.as_chunks::<3>().0 {
            let [p, q, r] = t.map(point);
            volume += dot(p, cross(q, r)) / 6.0;
            let n = cross(
                [q[0] - p[0], q[1] - p[1], q[2] - p[2]],
                [r[0] - p[0], r[1] - p[1], r[2] - p[2]],
            );
            sum = [sum[0] + n[0], sum[1] + n[1], sum[2] + n[2]];
        }
        let expected = solid.volume();
        let tolerance = 1e-4 + 1e-4 * expected;
        assert!(
            near(volume, expected, tolerance),
            "{}: {volume} {expected}",
            solid.id
        );
        assert!(sum.iter().all(|v| v.abs() < 1e-3), "{}: {sum:?}", solid.id);
    }
}

fn turned(board: &Board, degrees: f64) -> Board {
    let turn = |p: Point| p.rotated(Point::ZERO, degrees);
    let ring = |c: &Contour| c.mapped(turn, false);
    let mut b = board.clone();
    b.outlines = b.outlines.iter().map(ring).collect();
    b.cutouts = b.cutouts.iter().map(ring).collect();
    for pad in &mut b.pads {
        pad.position = turn(pad.position);
        pad.rotation += degrees;
    }
    for via in &mut b.vias {
        via.position = turn(via.position);
    }
    for track in &mut b.tracks {
        track.shape = track.shape.mapped(turn, degrees, false);
    }
    for zone in &mut b.zones {
        zone.outline = ring(&zone.outline);
        for polygon in &mut zone.fill {
            polygon.outline = ring(&polygon.outline);
            polygon.holes = polygon.holes.iter().map(ring).collect();
        }
    }
    for edge in &mut b.plated_edges {
        edge.part = edge.part.map(|ends| ends.map(turn));
    }
    b
}

/// PV-SOLID-4.1, PV-SOLID-4.3
#[test]
fn a_turned_copy_has_the_same_ids_volumes_and_contacts() {
    let mut plain = board();
    // Two pieces of one net on one layer, so that the pieces have an order to keep.
    plain
        .tracks
        .push(track(BOTTOM, VCC, at(-8.0, 4.0), at(-6.0, 4.0)));
    plain
        .tracks
        .push(track(BOTTOM, VCC, at(4.0, 4.0), at(6.0, 4.0)));
    let a = solids(&plain);
    assert_eq!(a, solids(&plain), "the same board gives the same solids");
    for degrees in [90.0, 180.0, 37.0] {
        let b = solids(&turned(&plain, degrees));
        let ids = |a: &Analysis| a.solids.iter().map(|s| s.id).collect::<Vec<_>>();
        assert_eq!(ids(&a), ids(&b), "{degrees}");
        assert_ne!(a.revision, b.revision);
        for (s, t) in a.solids.iter().zip(&b.solids) {
            assert_eq!((s.net, &s.origins), (t.net, &t.origins), "{}", s.id);
            assert!(
                near(s.volume(), t.volume(), 1e-4 + 1e-4 * s.volume()),
                "{}",
                s.id
            );
        }
        let pairs = |a: &Analysis| a.contacts.iter().map(|c| c.solids).collect::<Vec<_>>();
        assert_eq!(pairs(&a), pairs(&b), "{degrees}");
        assert_eq!(a.conductors, b.conductors, "{degrees}");
    }
}

/// PV-SOLID-4.1
#[test]
fn ids_are_unique_and_readable() {
    let a = solids(&board());
    let names: BTreeSet<_> = a.solids.iter().map(|s| s.id.to_string()).collect();
    assert_eq!(names.len(), a.solids.len());
    for name in [
        "foil/top_copper/net:1#0",
        "wall/via:0#0",
        "cap/via:0/top#0",
        "edge/1#0",
    ] {
        assert!(names.contains(name), "{name} is not in {names:?}");
    }
}

/// PV-SOLID-5.4, PV-SOLID-6.1
#[test]
fn copper_of_two_nets_in_one_place_is_reported_and_not_built_twice() {
    let mut b = board();
    // A VCC track that crosses the SIG track, and one that runs into the plated edge.
    b.tracks.push(track(TOP, VCC, at(6.0, -1.0), at(6.0, 3.0)));
    b.tracks
        .push(track(TOP, VCC, at(-3.0, -4.0), at(-3.0, -5.0)));
    let a = solids(&b);
    let overlap = a.findings.iter().find_map(|f| match f {
        Finding::NetsOverlap { layer, nets, area } => Some((*layer, *nets, *area)),
        _ => None,
    });
    let (layer, nets, area) = overlap.expect("the crossing is found");
    assert_eq!((layer, nets), (TOP, [SIG, VCC]));
    // 0.2 mm wide each, the SIG track rises 2 mm over 6.5 mm.
    let expected = 0.04 / (6.5 / 6.5_f64.hypot(2.0));
    assert!(near(area, expected, 1e-3), "{area} {expected}");
    let joined: Vec<_> = (a.findings.iter())
        .filter_map(|f| match f {
            Finding::NetsJoined { nets } => Some(nets.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(joined, [vec![SIG, VCC], vec![GND, VCC]]);
    let copper = |s: &&Solid| s.contains([6.0, 0.923, HEIGHT / 2.0 - 0.01]);
    assert_eq!(a.solids.iter().filter(copper).count(), 1);
}

/// PV-SOLID-5.1: 1 µm apart is apart.
#[test]
fn copper_that_only_comes_close_is_not_joined() {
    let mut b = board();
    b.zones.push(zone(
        TOP,
        GND,
        Contour::rect(at(-8.0, -4.0), at(-7.0, -3.0)),
        vec![],
    ));
    b.zones.push(zone(
        TOP,
        VCC,
        Contour::rect(at(-6.999, -4.0), at(-6.0, -3.0)),
        vec![],
    ));
    // This one touches the first in a single point.
    b.zones.push(zone(
        TOP,
        SIG,
        Contour::rect(at(-9.0, -3.0), at(-8.0, -2.0)),
        vec![],
    ));
    let a = solids(&b);
    assert!(
        !a.findings
            .iter()
            .any(|f| matches!(f, Finding::NetsJoined { .. })),
        "{:?}",
        a.findings
    );
}

/// PV-SOLID-3.1, PV-SOLID-3.2: the wall of a blind via ends with the copper it lands on.
#[test]
fn a_blind_via_reaches_from_the_top_to_its_inner_layer() {
    let mut b = board();
    let mut blind = via(GND, at(-6.0, 0.0));
    blind.span = LayerSpan { from: TOP, to: IN1 };
    b.vias.push(blind);
    let a = solids(&b);
    let part = Part::HoleWall(HoleRef::Via(1));
    let wall = only(&a, part);
    assert!(
        near(wall.height(), 0.035 + 0.2 + 0.0175, 1e-9),
        "{}",
        wall.height()
    );
    assert!(are_joined(&a, part, Part::Foil(IN1, Some(GND))));
    let core = Part::Dielectric {
        below: Some(IN1),
        row: 0,
    };
    assert!(
        only(&a, core).contains([-6.0, 0.0, 0.0]),
        "the core is whole below it"
    );
}

/// PV-SOLID-3.2
#[test]
fn holes_that_run_into_each_other_leave_no_wall_in_the_opening() {
    let mut b = board();
    b.pads.push(drilled_pad(VCC, at(6.0, -2.0)));
    b.pads.push(drilled_pad(VCC, at(6.6, -2.0)));
    let a = solids(&b);
    let walls: Vec<_> = (a.solids.iter())
        .filter(|s| matches!(s.id.part, Part::HoleWall(HoleRef::Pad(1 | 2))))
        .collect();
    assert_eq!(walls.len(), 2);
    let count = |x: f64, y: f64| walls.iter().filter(|s| s.contains([x, y, 0.0])).count();
    // The wall of the first hole would stand at x = 6.51, inside the second one.
    assert_eq!(count(6.0 + 0.5 + WALL / 2.0, -2.0), 0);
    assert_eq!(count(6.0 - 0.5 - WALL / 2.0, -2.0), 1);
    assert!(are_joined(&a, walls[0].id.part, walls[1].id.part));
}

/// PV-SOLID-3.7
#[test]
fn an_unplated_hole_has_no_copper_on_its_wall() {
    let mut b = board();
    b.pads[0].drill.as_mut().unwrap().plated = false;
    let a = solids(&b);
    assert!(!a.solids.iter().any(|s| matches!(
        s.role,
        Role::HoleWall {
            is_castellated: true
        }
    )));
    let is_copper = |x: f64| {
        let conducts = |s: &&Solid| s.role == Role::Foil && s.contains([x, 2.0, -0.75]);
        a.solids.iter().find(conducts).is_some()
    };
    // The land reaches the hole itself, not the wall it would have.
    assert!(is_copper(9.2) && is_copper(9.49) && !is_copper(9.7));
}

fn problem(board: &Board, edge: usize) -> Option<EdgeProblem> {
    let findings = solids(board).findings;
    findings.into_iter().find_map(|f| match f {
        Finding::PlatedEdge { edge: e, problem } if e == edge => Some(problem),
        _ => None,
    })
}

/// PV-SOLID-3.3, PV-SOLID-6.2
#[test]
fn plated_edges_that_make_no_sense_are_refused_with_the_reason() {
    assert_eq!(problem(&board(), 0), None);
    let with = |contour, part, span| {
        let mut b = board();
        b.plated_edges[0] = PlatedEdge {
            contour,
            part,
            span,
            ..b.plated_edges[0].clone()
        };
        let volume = (solids(&b).solids.iter())
            .filter(|s| s.id.part == Part::Edge(0))
            .map(Solid::volume)
            .sum::<f64>();
        (problem(&b, 0), volume)
    };
    let through = LayerSpan::THROUGH;
    let outline = EdgeContour::Outline(0);
    let lower = Some([at(-6.0, -5.0), at(0.0, -5.0)]);
    assert_eq!(
        with(EdgeContour::Outline(3), None, through),
        (Some(EdgeProblem::NoContour), 0.0)
    );
    let empty = Some([at(0.0, -5.0); 2]);
    assert_eq!(
        with(outline, empty, through),
        (Some(EdgeProblem::Empty), 0.0)
    );
    let missing = LayerSpan {
        from: TOP,
        to: Layer::Copper(9),
    };
    assert_eq!(
        with(outline, lower, missing),
        (Some(EdgeProblem::Span), 0.0)
    );
    let (Some(EdgeProblem::OffContour { distance }), 0.0) =
        with(outline, Some([at(-6.0, -4.0), at(0.0, -5.0)]), through)
    else {
        panic!("an end inside the board is refused");
    };
    assert!(near(distance, 1.0, 1e-9), "{distance}");
    // The direction of the contour decides which way around a part goes.
    let (none, back) = with(outline, Some([at(0.0, -5.0), at(-6.0, -5.0)]), through);
    assert_eq!(none, None);
    // Around three sides and two halves, less the mouth of the castellated hole, with four corners.
    let section = (60.0 - 6.0 - 2.0 * (0.5 + WALL)) * EDGE - 4.0 * EDGE * EDGE;
    assert!(near(back, section * HEIGHT, 1e-3), "{back}");
}

/// PV-SOLID-3.3: a contour that touches itself.
#[test]
fn an_end_where_the_contour_passes_twice_is_ambiguous() {
    let mut b = board();
    let eight = [
        (0.0, 0.0),
        (2.0, 0.0),
        (2.0, 2.0),
        (0.0, 0.0),
        (-2.0, 0.0),
        (-2.0, -2.0),
    ];
    b.outlines = vec![Contour::from_points(&eight.map(|(x, y)| at(x, y)))];
    b.cutouts.clear();
    b.plated_edges.truncate(1);
    b.plated_edges[0].part = Some([at(0.0, 0.0), at(2.0, 2.0)]);
    assert_eq!(problem(&b, 0), Some(EdgeProblem::Ambiguous));
}

/// PV-SOLID-3.4: a notch over the edge takes the plating with it.
#[test]
fn plating_stays_off_a_part_of_the_contour_that_is_no_edge() {
    let mut b = board();
    b.cutouts
        .push(Contour::rect(at(-4.0, -6.0), at(-2.0, -4.0)));
    let a = solids(&b);
    let volume: f64 = (a.solids.iter())
        .filter(|s| s.id.part == Part::Edge(0))
        .map(Solid::volume)
        .sum();
    assert!(near(volume, 4.0 * EDGE * HEIGHT, 1e-6), "{volume}");
    let Some(EdgeProblem::NotOnEdge { length }) = problem(&b, 0) else {
        panic!("the lost part is reported");
    };
    assert!(near(length, 2.0, 1e-6), "{length}");
    assert!(
        !a.solids
            .iter()
            .any(|s| s.contains([-3.0, -4.01, 0.0]) && s.role == Role::EdgePlating)
    );
}

/// PV-SOLID-3.3: plating between two layers only.
#[test]
fn an_edge_can_be_plated_between_inner_layers() {
    let mut b = board();
    b.plated_edges[0].span = LayerSpan {
        from: IN1,
        to: Layer::Copper(2),
    };
    let a = solids(&b);
    let edge = only(&a, Part::Edge(0));
    assert!(near(edge.height(), 1.0 + 2.0 * 0.0175, 1e-9));
    assert!(near(
        contact(&a, Part::Edge(0), Part::Foil(IN1, Some(GND))),
        (6.0 + 2.0 * EDGE) * 0.0175,
        1e-6
    ));
}

/// PV-SOLID-6.1, PV-SOLID-6.3
#[test]
fn missing_dimensions_are_taken_from_the_options_and_named() {
    let mut b = board();
    b.stackup.clear();
    b.plating = ecad_model::board::Plating::default();
    let options = AnalysisOptions {
        foil: 0.07,
        hole_wall: 0.018,
        ..AnalysisOptions::default()
    };
    let a = build(&b, &options);
    let wall = only(&a, Part::HoleWall(HoleRef::Pad(0)));
    assert_eq!(
        (wall.thickness, wall.thickness_source),
        (0.018, ValueSource::Estimate)
    );
    for what in [
        Thickness::Foil(TOP),
        Thickness::Foil(IN1),
        Thickness::Dielectric(TOP),
        Thickness::HoleWall,
        Thickness::Cap,
        Thickness::Edge(0),
    ] {
        let named =
            |f: &Finding| matches!(f, Finding::AssumedThickness { what: w, .. } if *w == what);
        assert!(a.findings.iter().any(named), "{what:?}: {:?}", a.findings);
    }
    assert!(a.findings.contains(&Finding::FillMaterial { holes: 1 }));
    assert!(a.solids.iter().all(|s| s.volume() > 0.0));
    // The same board with every dimension assumes none.
    let full = solids(&board());
    let assumed = |f: &&Finding| matches!(f, Finding::AssumedThickness { .. });
    assert_eq!(full.findings.iter().find(assumed), None);
    assert!(
        full.solids
            .iter()
            .all(|s| s.thickness_source == ValueSource::File)
    );
}

/// PV-SOLID-6.2
#[test]
fn vias_and_zones_without_their_data_are_named() {
    let mut b = board();
    let mut hollow = via(GND, at(0.0, -2.0));
    hollow.drill = 0;
    let mut lost = via(GND, at(1.0, -2.0));
    lost.span = LayerSpan {
        from: TOP,
        to: Layer::Copper(7),
    };
    b.vias.extend([hollow, lost]);
    b.zones[0].fill.clear();
    b.plated_edges[1].net = None;
    let a = solids(&b);
    for finding in [
        Finding::ViaWithoutDrill(1),
        Finding::ViaSpan(2),
        Finding::ZoneWithoutFill(0),
        Finding::EdgeWithoutNet(1),
    ] {
        assert!(
            a.findings.contains(&finding),
            "{finding:?}: {:?}",
            a.findings
        );
        assert!(finding.severity() > Severity::Assumed && !finding.to_string().is_empty());
    }
}

/// PV-SOLID-6.4
#[test]
fn an_empty_or_damaged_board_does_not_panic() {
    let empty = solids(&Board::default());
    assert!(empty.solids.is_empty() && empty.findings.contains(&Finding::NoOutline));
    let mut b = board();
    b.stackup[2].thickness = mm(-3.0);
    b.stackup[3].thickness = 0;
    b.vias[0].drill = i64::MAX;
    b.pads[0].rotation = f64::NAN;
    b.plated_edges[0].thickness = Some(i64::MAX);
    b.plating.hole_wall = Some(-5);
    let options = AnalysisOptions {
        tolerance: f64::NAN,
        foil: -1.0,
        hole_wall: f64::INFINITY,
        cap: 0.0,
        edge: f64::NAN,
    };
    let a = build(&b, &options);
    assert!(a.solids.iter().all(|s| s.volume().is_finite()));
}

/// PV-SOLID-3.8: the copper of a flexible tail goes on from the board into it.
#[test]
fn copper_is_joined_across_the_border_of_a_stack_region() {
    let mut b = board();
    let row = |material, layer, t| StackEntry {
        layer,
        material,
        thickness: mm(t),
        ..StackEntry::default()
    };
    // The first inner layer with 0.05 mm of film on both sides, at its height in the board.
    let top = HEIGHT / 2.0 - 0.035 - 0.2 + 0.05;
    b.stack_regions.push(StackRegion {
        name: "tail".into(),
        stack_name: "flex".into(),
        is_flex: true,
        polygon: Polygon::simple(Contour::rect(at(-10.0, -5.0), at(-5.0, 5.0))),
        layers: vec![
            row(StackMaterial::Adhesive, None, 0.05),
            row(StackMaterial::Copper, Some(IN1), 0.0175),
            row(StackMaterial::Dielectric, None, 0.05),
        ],
        materials: Vec::new(),
        top: mm(top),
        bottom: mm(top - 0.1175),
    });
    let a = solids(&b);
    let part = Part::Foil(IN1, Some(GND));
    let id = |region| SolidId {
        region,
        part,
        piece: 0,
    };
    let place = |region| a.solids.iter().position(|s| s.id == id(region)).unwrap();
    let (tail, main) = (place(Some(0)), place(None));
    assert_eq!(a.conductor_of(tail), a.conductor_of(main));
    let shared = a
        .contacts
        .iter()
        .find(|c| c.solids == [main.min(tail), main.max(tail)])
        .unwrap();
    assert!(
        near(shared.area, (9.5 - EDGE) * 0.0175, 1e-6),
        "{}",
        shared.area
    );
    let film = |s: &&Solid| s.id.region == Some(0) && s.role == Role::Dielectric;
    let height: f64 = a
        .solids
        .iter()
        .filter(film)
        .filter(|s| s.layer.is_none())
        .map(Solid::height)
        .sum();
    assert!(near(height, 0.1, 1e-6), "{height}");
}

/// PV-SOLID-3.5: a plane drawn as its gaps.
#[test]
fn a_negative_plane_keeps_its_clearance_around_other_nets() {
    let mut b = board();
    b.negative_planes.push(IN1);
    b.zones[0].fill.clear();
    b.vias.push(via(GND, at(-6.0, 0.0)));
    let a = solids(&b);
    let plane = Part::Foil(IN1, Some(GND));
    assert_eq!(contact(&a, plane, Part::HoleWall(HoleRef::Via(0))), 0.0);
    assert!(are_joined(&a, plane, Part::HoleWall(HoleRef::Via(1))));
    assert_eq!(
        only(&a, plane).origins,
        [Origin::Zone(0), Origin::StackRow(2)]
    );
    assert!(!a.findings.contains(&Finding::ZoneWithoutFill(0)));
}

/// PV-SOLID-7.1, PV-SOLID-7.2
#[test]
fn each_view_has_one_mesh_for_each_solid_in_the_frame_of_the_scene() {
    let b = board();
    let a = solids(&b);
    let picture = build_scene(&b, &SceneOptions::default());
    for view in [
        AnalysisView::Roles,
        AnalysisView::Conductors,
        AnalysisView::Quality,
    ] {
        let scene = a.scene(view);
        assert_eq!(
            (scene.origin, scene.thickness),
            (picture.origin, picture.thickness)
        );
        assert_eq!(scene.meshes.len(), a.solids.len());
        for (mesh, solid) in scene.meshes.iter().zip(&a.solids) {
            assert_eq!(mesh.name, solid.id.to_string());
            assert!(!mesh.is_empty() && mesh.material < scene.materials.len());
        }
    }
    // One colour for each conductor.
    let scene = a.scene(AnalysisView::Conductors);
    for (i, c) in a.conductors.iter().enumerate() {
        let colors: BTreeSet<_> = c.solids.iter().map(|&s| scene.meshes[s].material).collect();
        assert_eq!(colors.len(), 1, "conductor {i}");
    }
}
