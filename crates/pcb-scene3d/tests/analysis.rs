//! The solids of a board for analysis (PV-SOLID), against dimensions worked out by hand.
#![allow(
    clippy::float_cmp,
    reason = "ids, revisions and values passed through are compared as they are"
)]

mod common;

use std::collections::BTreeSet;
use std::f64::consts::PI;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{
    CAP, EDGE, GND, HEIGHT, IN1, SIG, VCC, WALL, at, board, drilled_pad, track, via, zone,
};
use ecad_model::board::{
    Board, EdgeContour, Graphic, HoleFill, PlatedEdge, StackRegion, ValueSource,
};
use ecad_model::geometry::{Contour, Dash, Point, Polygon, Shape, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, Side, StackEntry, StackMaterial};
use pcb_scene3d::analysis::{
    Analysis, AnalysisOptions, AnalysisSnapshot, AnalysisView, EdgeProblem, Finding, HoleRef,
    Origin, Part, Role, Severity, Solid, SolidId, Thickness, build, build_while,
};
use pcb_scene3d::math::{cross, dot};
use pcb_scene3d::{SceneLayer, SceneOptions, SnapshotError, build_scene};

const TOP: Layer = Layer::TOP_COPPER;
const BOTTOM: Layer = Layer::BOTTOM_COPPER;

/// The solids of a board. Those of every board in these tests can be saved and restored (PV-SOLID-8.1).
fn solids(board: &Board) -> Analysis {
    let analysis = build(board, &AnalysisOptions::default());
    let saved = analysis.snapshot().and_then(AnalysisSnapshot::restore);
    assert_eq!(saved.as_ref(), Ok(&analysis));
    analysis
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
    let wall = only(
        &a,
        Part::HoleWall {
            hole: HoleRef::Pad(0),
        },
    );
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
    let land = only(
        &a,
        Part::Foil {
            layer: TOP,
            net: Some(SIG),
        },
    );
    assert!(land.origins.contains(&Origin::Pad(0)) && land.origins.contains(&Origin::Track(0)));
    let shared = contact(
        &a,
        Part::HoleWall {
            hole: HoleRef::Pad(0),
        },
        Part::Foil {
            layer: TOP,
            net: Some(SIG),
        },
    );
    assert!(near(shared, PI * (0.5 + WALL) * 0.035, 1e-4), "{shared}");
    assert!(a.findings.contains(&Finding::Castellated {
        hole: HoleRef::Pad(0)
    }));
}

/// PV-SOLID-3.3, PV-SOLID-3.4
#[test]
fn only_the_named_part_of_an_edge_is_plated() {
    let a = solids(&board());
    let edge = only(&a, Part::Edge { edge: 0 });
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
    let wall = only(&a, Part::Edge { edge: 1 });
    let section = 8.0 * EDGE + PI * EDGE * EDGE;
    let volume = wall.volume();
    assert!(near(volume, section * HEIGHT, 1e-4), "{volume} {section}");
    assert_eq!(wall.rings.len(), 2, "an outline and the opening");
    assert!(wall.contains([-4.0 - EDGE / 2.0, 2.0, 0.0]) && !wall.contains([-3.0, 2.0, 0.0]));
}

/// PV-SOLID-3.5, PV-SOLID-5.2, PV-SOLID-5.3
#[test]
fn a_plane_joins_the_plating_it_reaches_and_no_other_net() {
    let a = solids(&board());
    let plane = Part::Foil {
        layer: IN1,
        net: Some(GND),
    };
    let (edge, cutout) = (Part::Edge { edge: 0 }, Part::Edge { edge: 1 });
    let hole = Part::HoleWall {
        hole: HoleRef::Via(0),
    };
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
    assert!(!are_joined(
        &a,
        Part::Foil {
            layer: BOTTOM,
            net: Some(VCC)
        },
        edge
    ));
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
        Part::HoleWall { hole },
        Part::Fill { hole },
        Part::Cap {
            hole,
            side: Side::Top,
        },
        Part::Cap {
            hole,
            side: Side::Bottom,
        },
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
    assert!(near(top.top, HEIGHT / 2.0, 1e-9) && top.layer == Some(TOP));
    assert!(near(fill.top, top.bottom, 1e-12));
    assert_eq!(
        fill.role,
        Role::Fill {
            material: Some(HoleFill::Insulating)
        }
    );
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
    let part = Part::HoleWall {
        hole: HoleRef::Via(1),
    };
    let wall = only(&a, part);
    assert!(
        near(wall.height(), 0.035 + 0.2 + 0.0175, 1e-9),
        "{}",
        wall.height()
    );
    assert!(are_joined(
        &a,
        part,
        Part::Foil {
            layer: IN1,
            net: Some(GND)
        }
    ));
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
        .filter(|s| {
            matches!(
                s.id.part,
                Part::HoleWall {
                    hole: HoleRef::Pad(1 | 2)
                }
            )
        })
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
            .filter(|s| s.id.part == Part::Edge { edge: 0 })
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
        .filter(|s| s.id.part == Part::Edge { edge: 0 })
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
    let edge = only(&a, Part::Edge { edge: 0 });
    assert!(near(edge.height(), 1.0 + 2.0 * 0.0175, 1e-9));
    assert!(near(
        contact(
            &a,
            Part::Edge { edge: 0 },
            Part::Foil {
                layer: IN1,
                net: Some(GND)
            }
        ),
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
    let wall = only(
        &a,
        Part::HoleWall {
            hole: HoleRef::Pad(0),
        },
    );
    assert_eq!(
        (wall.thickness, wall.thickness_source),
        (0.018, ValueSource::Estimate)
    );
    for what in [
        Thickness::Foil { layer: TOP },
        Thickness::Foil { layer: IN1 },
        Thickness::Dielectric { layer: TOP },
        Thickness::HoleWall,
        Thickness::Cap,
        Thickness::Edge { edge: 0 },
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
        Finding::ViaWithoutDrill { via: 1 },
        Finding::ViaSpan { via: 2 },
        Finding::ZoneWithoutFill { zone: 0 },
        Finding::EdgeWithoutNet { edge: 1 },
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
    let part = Part::Foil {
        layer: IN1,
        net: Some(GND),
    };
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
    let plane = Part::Foil {
        layer: IN1,
        net: Some(GND),
    };
    assert_eq!(
        contact(
            &a,
            plane,
            Part::HoleWall {
                hole: HoleRef::Via(0)
            }
        ),
        0.0
    );
    assert!(are_joined(
        &a,
        plane,
        Part::HoleWall {
            hole: HoleRef::Via(1)
        }
    ));
    assert_eq!(
        only(&a, plane).origins,
        [Origin::Zone(0), Origin::StackRow(2)]
    );
    assert!(!a.findings.contains(&Finding::ZoneWithoutFill { zone: 0 }));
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

fn volume_of(analysis: &Analysis, is_part: impl Fn(Part) -> bool) -> f64 {
    let solids = analysis.solids.iter().filter(|s| is_part(s.id.part));
    solids.map(Solid::volume).sum()
}

/// PV-SOLID-2.1, PV-SOLID-3.6: stacked microvias share the foil between them and nothing else.
#[test]
fn stacked_filled_vias_have_a_whole_fill_each() {
    let micro = |from, to| {
        let mut v = via(GND, at(-6.0, 0.0));
        v.diameter = mm(0.25);
        v.drill = mm(0.1);
        v.span = LayerSpan { from, to };
        v.protection.filled = true;
        v.protection.capped = true;
        v
    };
    let in2 = Layer::Copper(2);
    let stack = [micro(TOP, IN1), micro(IN1, in2)];
    let [upper, lower] = [0.035 + 0.2 + 0.0175, 1.0 + 2.0 * 0.0175];
    for (vias, depths) in [
        (stack.clone(), [upper, lower - 0.0175]),
        (
            [stack[1].clone(), stack[0].clone()],
            [lower, upper - 0.0175],
        ),
    ] {
        let mut b = board();
        b.vias.extend(vias);
        let a = solids(&b);
        for (i, depth) in depths.into_iter().enumerate() {
            let hole = HoleRef::Via(i + 1);
            let own = volume_of(
                &a,
                |p| matches!(p, Part::Fill { hole: h } | Part::Cap { hole: h, .. } if h == hole),
            );
            let expected = PI * 0.05 * 0.05 * depth;
            assert!(
                near(own, expected, 0.02 * expected),
                "{hole}: {own} {expected}"
            );
            only(&a, Part::HoleWall { hole });
        }
        let least = a.solids.iter().map(Solid::volume).fold(1.0, f64::min);
        assert!(least > 1e-8, "{least}");
        // On the axis: in the upper via, in the foil between them and in the lower via.
        for z in [0.6, 0.509, 0.0] {
            let on_axis = |s: &&Solid| s.contains([-6.0, 0.0, z]);
            assert_eq!(a.solids.iter().filter(on_axis).count(), 1, "{z}");
        }
    }
}

/// PV-SOLID-2.2: an open hole comes before the fill of another one.
#[test]
fn an_open_hole_stays_open_where_it_meets_a_filled_one() {
    for open_is_first in [false, true] {
        let mut b = board();
        let mut filled = via(GND, at(-6.0, 0.0));
        filled.protection.filled = true;
        let mut vias = vec![filled, via(GND, at(-5.85, 0.0))];
        if open_is_first {
            vias.reverse();
        }
        b.vias.extend(vias);
        let a = solids(&b);
        let count = |x: f64| {
            let here = |s: &&Solid| s.contains([x, 0.0, 0.0]);
            a.solids.iter().filter(here).count()
        };
        assert_eq!((count(-5.95), count(-6.1)), (0, 1), "{open_is_first}");
    }
}

/// A region with one inner foil: a film, the foil, a film and `below` mm of stiffener.
fn tail(border: f64, below: f64) -> StackRegion {
    let row = |material, layer, t| StackEntry {
        layer,
        material,
        thickness: mm(t),
        ..StackEntry::default()
    };
    let top = HEIGHT / 2.0 - 0.035 - 0.2 + 0.05;
    StackRegion {
        name: "tail".into(),
        stack_name: "flex".into(),
        is_flex: true,
        polygon: Polygon::simple(Contour::rect(at(-10.0, -5.0), at(border, 5.0))),
        layers: vec![
            row(StackMaterial::Adhesive, None, 0.05),
            row(StackMaterial::Copper, Some(IN1), 0.0175),
            row(StackMaterial::Dielectric, None, 0.05),
            row(StackMaterial::Stiffener, None, below),
        ],
        materials: Vec::new(),
        top: mm(top),
        bottom: mm(top - 0.1175 - below),
    }
}

/// PV-SOLID-3.2, PV-SOLID-3.8: the border of a stack region is no edge of the board.
#[test]
fn a_hole_on_the_border_of_a_stack_region_is_whole() {
    let mut b = board();
    b.plating.fill = None;
    b.stack_regions.push(tail(3.0, 0.3));
    let a = solids(&b);
    let hole = HoleRef::Via(0);
    let walls: Vec<_> = (a.solids.iter())
        .filter(|s| s.id.part == Part::HoleWall { hole })
        .collect();
    let sections: BTreeSet<_> = walls.iter().map(|s| s.id.region).collect();
    assert_eq!(sections, BTreeSet::from([None, Some(0)]));
    let whole = Role::HoleWall {
        is_castellated: false,
    };
    assert!(walls.iter().all(|s| s.role == whole));
    assert!(!a.findings.contains(&Finding::Castellated { hole }));
    assert!(a.findings.contains(&Finding::Castellated {
        hole: HoleRef::Pad(0)
    }));
    assert!(
        a.findings.contains(&Finding::FillMaterial { holes: 1 }),
        "{:?}",
        a.findings
    );
}

/// PV-SOLID-2.1, PV-SOLID-5.4
#[test]
fn copper_of_three_nets_in_one_place_is_built_once() {
    let mut b = board();
    for net in [GND, SIG, VCC] {
        let square = Contour::rect(at(-8.0, -4.0), at(-6.0, -2.0));
        b.zones.push(zone(TOP, net, square, vec![]));
    }
    let a = solids(&b);
    let here = |s: &&Solid| s.contains([-7.0, -3.0, HEIGHT / 2.0 - 0.01]);
    assert_eq!(a.solids.iter().filter(here).count(), 1);
    let shared: Vec<_> = (a.findings.iter())
        .filter_map(|f| match f {
            Finding::NetsOverlap { nets, area, .. } => Some((*nets, (area * 1e3).round())),
            _ => None,
        })
        .collect();
    assert_eq!(shared, [([GND, SIG], 4000.0), ([GND, VCC], 4000.0)]);
}

/// PV-SOLID-5.4: one crossing on a plane with many openings changes nothing elsewhere.
#[test]
fn a_track_across_a_plane_takes_only_its_own_area() {
    let mut b = board();
    let place = |i: usize| at(-8.0 + (i % 8) as f64, -3.5 + (i / 8) as f64 * 0.7);
    let holes = (0..24)
        .map(|i| Contour::circle(place(i), mm(0.3)))
        .collect();
    let outline = Contour::rect(at(-9.0, -4.5), at(1.0, -1.0));
    b.nets.extend(vec![b.nets[0].clone(); 24]);
    b.zones.push(zone(BOTTOM, GND, outline, holes));
    b.tracks.clear();
    for i in 0..24 {
        let disc = Contour::circle(place(i), mm(0.1));
        b.zones.push(zone(BOTTOM, 3 + i, disc, vec![]));
    }
    let plain = solids(&b);
    b.tracks
        .push(track(BOTTOM, SIG, at(-0.5, -3.0), at(0.5, -3.0)));
    let crossed = solids(&b);
    let overlaps: Vec<_> = (crossed.findings.iter())
        .filter_map(|f| match f {
            Finding::NetsOverlap { nets, area, .. } => Some((*nets, *area)),
            _ => None,
        })
        .collect();
    let track = 0.2 + PI * 0.01;
    assert_eq!(overlaps.len(), 1);
    assert_eq!(overlaps[0].0, [GND, SIG]);
    assert!(near(overlaps[0].1, track, 1e-3), "{overlaps:?}");
    for solid in &plain.solids {
        let same = crossed.solid(solid.id).unwrap();
        assert!(near(same.volume(), solid.volume(), 1e-7), "{}", solid.id);
        assert!(solid.origins.iter().all(|o| same.origins.contains(o)));
    }
}

/// PV-SOLID-1.2
#[test]
fn round_ends_of_tracks_keep_the_tolerance() {
    let mut b = board();
    b.tracks.clear();
    let mut wide = track(BOTTOM, VCC, at(-5.0, 0.0), at(3.0, 0.0));
    wide.width = mm(5.0);
    b.tracks.push(wide);
    for tolerance in [1e-3, 1e-4] {
        let options = AnalysisOptions {
            tolerance,
            ..AnalysisOptions::default()
        };
        let a = build(&b, &options);
        let foil = a
            .solids
            .iter()
            .find(|s| s.origins.contains(&Origin::Track(0)))
            .unwrap();
        let mesh = foil.mesh(0);
        // The middle of each chord on the right end, which nothing cuts.
        let mut chords = 0;
        for t in mesh.indices.as_chunks::<3>().0 {
            let p = t.map(|i| mesh.positions[i as usize].map(f64::from));
            for (a, b) in [(p[0], p[1]), (p[1], p[2]), (p[2], p[0])] {
                let radius = |p: [f64; 3]| (p[0] - 3.0).hypot(p[1]);
                let is_wall = mesh.normals[t[0] as usize][2] == 0.0;
                let is_level = a[2] == b[2] && a[0].min(b[0]) > 3.0;
                if is_wall && is_level && near(radius(a), 2.5, 1e-5) {
                    let middle = [0, 1, 2].map(|k| f64::midpoint(a[k], b[k]));
                    let away = 2.5 - radius(middle);
                    assert!(away < 1.05 * tolerance, "{away} for {tolerance}");
                    chords += 1;
                }
            }
        }
        assert!(chords > 40, "{chords}");
    }
}

/// PV-SOLID-6.1: the dielectric takes what the assumed foils leave of the board.
#[test]
fn the_assumed_foil_thickness_leaves_the_board_as_high_as_it_is() {
    let mut b = board();
    b.stackup.clear();
    b.thickness = mm(1.6);
    for foil in [0.018, 0.035, 0.07] {
        let options = AnalysisOptions {
            foil,
            ..AnalysisOptions::default()
        };
        let a = build(&b, &options);
        let wall = only(
            &a,
            Part::HoleWall {
                hole: HoleRef::Pad(0),
            },
        );
        // Less the two default coats of solder mask.
        assert!(near(wall.height(), 1.55, 1e-6), "{foil}: {}", wall.height());
        assert!(near(
            only(
                &a,
                Part::Foil {
                    layer: TOP,
                    net: Some(SIG)
                }
            )
            .height(),
            foil,
            1e-9
        ));
    }
}

/// PV-SOLID-6.2
#[test]
fn copper_without_a_width_is_named_and_not_built() {
    let mut b = board();
    b.tracks[1].width = 0;
    let line = |filled, shape| Graphic {
        layer: BOTTOM,
        shape,
        stroke: Stroke::default(),
        filled,
        clear: false,
        net: Some(VCC),
        component: None,
        keepout: None,
        id: None,
    };
    let edge = |x| Shape::Line {
        start: at(x, 4.0),
        end: at(x + 1.0, 4.0),
    };
    let mut dashed = line(false, edge(7.0));
    dashed.stroke.dash = Dash::Dash;
    let square = Shape::Rect {
        min: at(5.0, 2.0),
        max: at(6.0, 3.0),
        corner_radius: 0,
    };
    b.graphics = vec![line(false, edge(5.0)), dashed, line(true, square)];
    let a = solids(&b);
    for origin in [Origin::Track(1), Origin::Graphic(0), Origin::Graphic(1)] {
        assert!(!a.solids.iter().any(|s| s.origins.contains(&origin)));
        let finding = Finding::NoWidth { origin };
        assert!(a.findings.contains(&finding), "{:?}", a.findings);
        assert_eq!(finding.severity(), Severity::Missing);
    }
    let square = |s: &&Solid| s.origins.contains(&Origin::Graphic(2));
    assert!(a.solids.iter().any(|s| square(&s)));
    assert!(!a.findings.contains(&Finding::NoWidth {
        origin: Origin::Graphic(2)
    }));
}

/// PV-SOLID-3.3: a section with one layer of the span has plating over that layer alone.
#[test]
fn an_inner_plated_edge_does_not_grow_over_a_tail_with_one_of_its_layers() {
    let mut b = board();
    b.plated_edges[0].span = LayerSpan {
        from: IN1,
        to: Layer::Copper(2),
    };
    b.stack_regions.push(tail(-5.0, 0.3));
    let a = solids(&b);
    let edge = |region| {
        let id = SolidId {
            region,
            part: Part::Edge { edge: 0 },
            piece: 0,
        };
        a.solid(id).unwrap().height()
    };
    assert!(near(edge(Some(0)), 0.0175, 1e-9), "{}", edge(Some(0)));
    assert!(near(edge(None), 1.0 + 2.0 * 0.0175, 1e-9));
    // One that goes through covers the whole tail.
    b.plated_edges[0].span = LayerSpan::THROUGH;
    let a = solids(&b);
    let tail = (a.solids.iter())
        .find(|s| s.id.region == Some(0) && s.id.part == Part::Edge { edge: 0 })
        .unwrap();
    assert!(near(tail.height(), 0.4175, 1e-6), "{}", tail.height());
}

/// PV-SOLID-6.1
#[test]
fn a_cap_that_had_to_be_thinned_is_named() {
    let mut b = board();
    b.stackup[1].thickness = mm(0.06);
    b.plating.cap = Some(mm(0.04));
    let mut blind = via(GND, at(-6.0, 0.0));
    blind.span = LayerSpan { from: TOP, to: IN1 };
    blind.protection.filled = true;
    blind.protection.capped = true;
    b.vias.push(blind);
    let a = solids(&b);
    let hole = HoleRef::Via(1);
    let cap = only(
        &a,
        Part::Cap {
            hole,
            side: Side::Top,
        },
    );
    let quarter = (0.035 + 0.06 + 0.0175) / 4.0;
    assert!(near(cap.thickness, quarter, 1e-9), "{}", cap.thickness);
    assert_eq!(cap.thickness_source, ValueSource::Estimate);
    let thinned: Vec<_> = (a.findings.iter())
        .filter_map(|f| match f {
            Finding::CapThinned { hole, thickness } => Some((*hole, *thickness)),
            _ => None,
        })
        .collect();
    assert_eq!(thinned, [(hole, cap.thickness)]);
    let whole = only(
        &a,
        Part::Cap {
            hole: HoleRef::Via(0),
            side: Side::Top,
        },
    );
    assert_eq!(whole.thickness_source, ValueSource::File);
}

/// PV-SOLID-4.3: equal pieces of one object keep their numbers.
#[test]
fn equal_islands_keep_their_ids_when_the_board_is_turned() {
    let mut b = board();
    let islands = [at(5.0, -3.0), at(-8.0, -3.0), at(-8.0, 3.0), at(5.0, 3.0)];
    let square = |p: Point| Contour::rect(p, Point::new(p.x + mm(1.0), p.y + mm(1.0)));
    b.zones = vec![zone(TOP, GND, square(islands[0]), vec![])];
    b.zones[0].fill = islands.map(|p| Polygon::simple(square(p))).into();
    b.plated_edges.clear();
    let order = |degrees: f64| {
        let a = solids(&turned(&b, degrees));
        let mut pieces: Vec<_> = (a.solids.iter())
            .filter(|s| {
                s.id.part
                    == Part::Foil {
                        layer: TOP,
                        net: Some(GND),
                    }
            })
            .collect();
        pieces.sort_by_key(|s| s.id.piece);
        let z = HEIGHT / 2.0 - 0.01;
        let holds = |s: &&Solid, p: &Point| {
            let p = Point::new(p.x + mm(0.5), p.y + mm(0.5)).rotated(Point::ZERO, degrees);
            s.contains([p.x as f64 / 1e6, p.y as f64 / 1e6, z])
        };
        let island = |s: &Solid| islands.iter().position(|p| holds(&s, p)).unwrap();
        pieces.into_iter().map(island).collect::<Vec<_>>()
    };
    let plain = order(0.0);
    assert_eq!(plain.len(), 4);
    for degrees in [90.0, 180.0, 37.0, 211.0] {
        assert_eq!(order(degrees), plain, "{degrees}");
    }
}

/// PV-SOLID-8.2
#[test]
fn a_damaged_analysis_is_refused_with_the_reason() {
    let saved = solids(&board()).snapshot().unwrap();
    let refused = |change: fn(&mut AnalysisSnapshot)| {
        let mut changed = saved.clone();
        change(&mut changed);
        changed.restore().err()
    };
    assert_eq!(refused(|_| {}), None);
    let schema = SnapshotError::Schema { found: 7, known: 2 };
    assert_eq!(refused(|s| s.schema = 7), Some(schema));

    let index = refused(|s| s.analysis.contacts[0].solids[1] = 9999);
    assert_eq!(index, Some(SnapshotError::Index("a solid of a contact")));
    let infinite: [fn(&mut AnalysisSnapshot); 4] = [
        |s| s.analysis.thickness = f64::NAN,
        |s| s.analysis.solids[2].top = f64::INFINITY,
        |s| s.analysis.solids[2].rings[0][1][0] = f64::NAN,
        |s| s.analysis.contacts[0].area = f64::NAN,
    ];
    for (i, change) in infinite.into_iter().enumerate() {
        let found = refused(change);
        assert!(
            matches!(found, Some(SnapshotError::NotFinite(_))),
            "{i}: {found:?}"
        );
    }
    let wrong: [fn(&mut AnalysisSnapshot); 8] = [
        |s| s.analysis.solids.swap(0, 1),
        |s| s.analysis.solids[1].id = s.analysis.solids[0].id,
        |s| s.analysis.solids[2].top = s.analysis.solids[2].bottom,
        |s| s.analysis.solids[2].rings.clear(),
        |s| s.analysis.solids[2].rings[0].truncate(2),
        |s| s.analysis.contacts[0].solids.reverse(),
        |s| s.analysis.contacts[1] = s.analysis.contacts[0],
        // A conductor less.
        |s| drop(s.analysis.conductors.pop()),
    ];
    let moved = refused(|s| s.analysis.solids[2].top += 0.01);
    assert_eq!(moved, Some(SnapshotError::Revision));
    for (i, change) in wrong.into_iter().enumerate() {
        let found = refused(change);
        let is_wrong = matches!(found, Some(SnapshotError::Contradiction(_)));
        assert!(is_wrong, "{i}: {found:?}");
    }
}

/// PV-SOLID-1.4
#[test]
fn a_build_that_is_told_to_stop_ends_without_an_analysis() {
    let options = AnalysisOptions::default();
    let asked = AtomicUsize::new(0);
    let stopped = build_while(&board(), &options, &|_| {
        asked.fetch_add(1, Ordering::Relaxed) < 2
    });
    assert_eq!(stopped, None);
    // Each thread asks once more at most.
    assert!(asked.load(Ordering::Relaxed) <= 2 + 8);

    let seen = Mutex::new(Vec::new());
    let whole = build_while(&board(), &options, &|progress| {
        seen.lock().unwrap().push(progress);
        true
    });
    assert_eq!(whole, Some(build(&board(), &options)));
    let seen = seen.into_inner().unwrap();
    assert!(seen.iter().all(|p| p.done < p.total), "{seen:?}");
    assert!(seen.iter().any(|p| p.done > 7), "beyond the seven layers");
}

/// PV-SOLID-3.9
#[test]
fn the_bare_side_of_a_board_has_no_copper() {
    let mut b = Board {
        copper_layer_count: 1,
        thickness: mm(1.6),
        outlines: vec![Contour::rect(at(-5.0, -5.0), at(5.0, 5.0))],
        pads: vec![drilled_pad(GND, at(0.0, 0.0))],
        nets: board().nets,
        ..Board::default()
    };
    let a = solids(&b);
    assert!(a.solids.iter().all(|s| s.layer != Some(BOTTOM)));
    let bottom = Thickness::Foil { layer: BOTTOM };
    let about_bottom =
        |f: &Finding| matches!(f, Finding::AssumedThickness { what, .. } if *what == bottom);
    assert!(!a.findings.iter().any(about_bottom), "{:?}", a.findings);
    let hole = HoleRef::Pad(0);
    let laminate = 1.6 - 0.035 - 2.0 * 0.025;
    let wall = only(&a, Part::HoleWall { hole });
    assert!(near(wall.height(), laminate + 0.035, 1e-9));
    let core = Part::Dielectric {
        below: Some(TOP),
        row: 0,
    };
    let core = only(&a, core);
    assert!(near(core.height(), laminate, 1e-9), "{}", core.height());
    assert!(!core.contains([0.0, 0.0, 0.0]));
    b.copper_layer_count = 2;
    assert!(solids(&b).solids.iter().any(|s| s.layer == Some(BOTTOM)));
}

/// PV-SOLID-6.5
#[test]
fn an_outline_that_encloses_nothing_counts_as_none() {
    let mut b = board();
    b.plated_edges.clear();
    let whole = solids(&b);
    b.outlines.clear();
    let expected = solids(&b);
    assert!(expected.findings.contains(&Finding::NoOutline));
    let line = Contour::from_points(&[at(0.0, 0.0), at(5.0, 0.0)]);
    for outline in [Contour::default(), line.clone()] {
        b.outlines = vec![outline];
        let a = solids(&b);
        assert!(a.findings.contains(&Finding::NoOutline));
        let named = Finding::OutlineWithoutArea { outline: 0 };
        assert!(a.findings.contains(&named), "{:?}", a.findings);
        let sizes = |a: &Analysis| {
            a.solids
                .iter()
                .map(|s| (s.id.part, s.volume()))
                .collect::<Vec<_>>()
        };
        assert_eq!(sizes(&a).len(), sizes(&expected).len());
        for ((part, volume), (other, wanted)) in sizes(&a).into_iter().zip(sizes(&expected)) {
            assert_eq!(part, other);
            assert!(near(volume, wanted, 1e-5), "{part:?} {volume} {wanted}");
        }
    }
    // Beside one that does enclose the board it is named and changes nothing.
    b.outlines = vec![board().outlines[0].clone(), line];
    let a = solids(&b);
    assert_eq!(a.revision, whole.revision);
    assert!(!a.findings.contains(&Finding::NoOutline));
    assert!(
        a.findings
            .contains(&Finding::OutlineWithoutArea { outline: 1 })
    );
}

/// PV-SOLID-7.4
#[test]
fn a_host_can_give_the_solids_its_own_colours_and_switch_their_layers() {
    let a = solids(&board());
    let shade = |i: usize| ecad_model::geometry::Color::rgb((i % 3) as u8 * 40, 0, 0);
    let scene = a.scene_with(|i, _| shade(i));
    assert_eq!(scene.materials.len(), 3);
    for (i, mesh) in scene.meshes.iter().enumerate() {
        let own = pcb_scene3d::Material::srgb("", shade(i), 0.0, 0.6).color;
        assert_eq!(scene.materials[mesh.material].color, own);
    }
    for (mesh, solid) in scene.meshes.iter().zip(&a.solids) {
        let expected = match solid.role {
            Role::Foil => SceneLayer::of(solid.layer.unwrap()).unwrap(),
            // Resin in an inner copper layer goes with it.
            Role::Dielectric => (solid.layer.and_then(SceneLayer::of)).unwrap_or(SceneLayer::Board),
            _ => SceneLayer::Vias,
        };
        assert_eq!(mesh.layer, expected, "{}", mesh.name);
    }
}

/// PV-SOLID-2.4
#[test]
fn the_area_of_a_solid_is_that_of_the_cells_of_a_grid() {
    let a = solids(&board());
    for solid in &a.solids {
        let mut sum = 0.0;
        for i in 0..7 {
            for k in 0..5 {
                let (x, y) = (-10.5 + 3.0 * f64::from(i), -5.1 + 2.1 * f64::from(k));
                sum += solid.area_in([x, y], [x + 3.0, y + 2.1]);
            }
        }
        assert!(near(sum, solid.area(), 1e-9), "{}: {sum}", solid.id);
        assert!(near(solid.volume(), solid.area() * solid.height(), 1e-12));
    }
    let outside = a.solids[0].area_in([50.0, 50.0], [60.0, 60.0]);
    assert!(outside == 0.0 && outside.is_sign_positive());
}

/// PV-SOLID-6.3, PV-SOLID-8.3
#[cfg(feature = "serde")]
#[test]
fn every_finding_has_one_name_in_code_and_in_json() {
    let (hole, layer) = (HoleRef::Via(4), IN1);
    let findings = [
        (Finding::NoOutline, vec![], None),
        (Finding::OutlineWithoutArea { outline: 1 }, vec![], None),
        (
            Finding::AssumedThickness {
                what: Thickness::Dielectric { layer },
                value: 0.1,
            },
            vec![],
            Some(layer),
        ),
        (
            Finding::AssumedThickness {
                what: Thickness::Edge { edge: 2 },
                value: 0.1,
            },
            vec![Origin::PlatedEdge(2)],
            None,
        ),
        (Finding::ResinInGaps { layer }, vec![], Some(layer)),
        (Finding::LayersOverlap { layer }, vec![], Some(layer)),
        (Finding::RegionNotBuilt { region: 0 }, vec![], None),
        (Finding::Castellated { hole }, vec![Origin::Via(4)], None),
        (Finding::FillMaterial { holes: 3 }, vec![], None),
        (Finding::PlugDepth { hole }, vec![Origin::Via(4)], None),
        (
            Finding::CapThinned {
                hole,
                thickness: 0.01,
            },
            vec![Origin::Via(4)],
            None,
        ),
        (Finding::CapWithoutFill { hole }, vec![Origin::Via(4)], None),
        (
            Finding::ViaWithoutDrill { via: 4 },
            vec![Origin::Via(4)],
            None,
        ),
        (Finding::ViaSpan { via: 4 }, vec![Origin::Via(4)], None),
        (Finding::HoleSpan { hole: 5 }, vec![Origin::Hole(5)], None),
        (
            Finding::ZoneWithoutFill { zone: 6 },
            vec![Origin::Zone(6)],
            None,
        ),
        (
            Finding::NoWidth {
                origin: Origin::Track(7),
            },
            vec![Origin::Track(7)],
            None,
        ),
        (
            Finding::PlatedEdge {
                edge: 1,
                problem: EdgeProblem::OffContour { distance: 0.5 },
            },
            vec![Origin::PlatedEdge(1)],
            None,
        ),
        (
            Finding::EdgeWithoutNet { edge: 1 },
            vec![Origin::PlatedEdge(1)],
            None,
        ),
        (
            Finding::CopperWithoutNet { layer, solids: 2 },
            vec![],
            Some(layer),
        ),
        (
            Finding::NetsOverlap {
                layer,
                nets: [0, 1],
                area: 0.3,
            },
            vec![],
            Some(layer),
        ),
        (Finding::NetsJoined { nets: vec![0, 1] }, vec![], None),
        (Finding::CoatingsNotBuilt, vec![], None),
    ];
    for (finding, origins, about) in findings {
        let json = serde_json::to_value(&finding).unwrap();
        assert_eq!(json["kind"], finding.name());
        assert_eq!(serde_json::from_value::<Finding>(json).unwrap(), finding);
        assert_eq!(finding.origins(), origins, "{finding}");
        assert_eq!(finding.layer(), about, "{finding}");
        let severity = finding.severity();
        assert_eq!(serde_json::to_value(severity).unwrap(), severity.name());
    }
    for problem in [
        EdgeProblem::NoContour,
        EdgeProblem::OffContour { distance: 0.5 },
        EdgeProblem::Ambiguous,
        EdgeProblem::Empty,
        EdgeProblem::Span,
        EdgeProblem::NotOnEdge { length: 0.5 },
    ] {
        assert_eq!(
            serde_json::to_value(problem).unwrap()["kind"],
            problem.name()
        );
    }
    let origin = serde_json::to_string(&Origin::PlatedEdge(3)).unwrap();
    assert_eq!(origin, r#"{"kind":"plated_edge","index":3}"#);
    for solid in &solids(&board()).solids {
        let json = serde_json::to_value(solid).unwrap();
        assert_eq!(json["role"]["kind"], solid.role.name());
        assert_eq!(serde_json::from_value::<Solid>(json).unwrap(), *solid);
    }
}

/// PV-SOLID-8.2: as when a number is read back with fewer digits than it was written with.
#[test]
fn a_number_that_lost_its_last_bit_is_told_from_damage() {
    let mut saved = solids(&board()).snapshot().unwrap();
    let x = &mut saved.analysis.solids[0].rings[0][0][0];
    *x = f64::from_bits(x.to_bits() ^ 1);
    let refused = saved.restore().unwrap_err();
    assert_eq!(refused, SnapshotError::Revision);
    assert!(refused.to_string().contains("float_roundtrip"));
}
