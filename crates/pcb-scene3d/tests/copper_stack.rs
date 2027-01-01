//! Copper stack, drilling and layer visibility checks on synthetic boards in millimetres.

use ecad_model::board::{Board, Drill, Graphic, Hole, Pad, PadKind, PadShape, Track, Via, Zone};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Scene, SceneOptions, build_scene, mat};

const TOP: Layer = Layer::TOP_COPPER;
const IN1: Layer = Layer::Copper(1);
const IN2: Layer = Layer::Copper(2);
const BOT: Layer = Layer::BOTTOM_COPPER;
/// Laminate face of the 1.6 mm board without a stack-up: the default outer copper
/// (0.035 mm) and mask (0.025 mm) are inside the board thickness (S3-13).
const FACE: f32 = 0.74;
/// Outer surface of the default outer copper.
const COPPER: f32 = 0.775;

fn board() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 4,
        outlines: vec![Contour::rect(
            Point::from_mm(-10.0, -6.0),
            Point::from_mm(10.0, 6.0),
        )],
        ..Board::default()
    }
}

fn via(x: f64, from: Layer, to: Layer) -> Via {
    Via {
        span: LayerSpan { from, to },
        mask: [ecad_model::board::ViaMask::Open { diameter: mm(1.2) }; 2],
        ..Via::new(Point::from_mm(x, 0.0), mm(1.2), mm(0.6))
    }
}

fn mesh<'a>(scene: &'a Scene, name: &str) -> &'a Mesh {
    scene
        .meshes
        .iter()
        .find(|m| m.name == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

fn depths(m: &Mesh, x: f32) -> Vec<f32> {
    let mut z: Vec<_> = m
        .positions
        .iter()
        .filter(|p| (p[0] - x).abs() < 0.7)
        .map(|p| p[2])
        .collect();
    z.sort_by(f32::total_cmp);
    z.dedup_by(|a, b| near(*a, *b));
    z
}

// A ray perpendicular to a foil must not hit the centres of traversing drills.
fn covers(m: &Mesh, x: f32, y: f32, z: f32) -> bool {
    m.indices.as_chunks::<3>().0.iter().any(|triangle| {
        let [a, b, c] = triangle.map(|i| m.positions[i as usize]);
        if !near(a[2], z) || !near(b[2], z) || !near(c[2], z) {
            return false;
        }
        let edge =
            |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
        let side = [edge(a, b), edge(b, c), edge(c, a)];
        let area = side.iter().sum::<f32>();
        area.abs() > 1e-8 && side.iter().all(|s| s * area.signum() > -1e-7)
    })
}

#[test]
fn via_barrels_meet_lands_on_only_the_crossed_foils() {
    let mut b = board();
    b.vias = vec![
        via(0.0, BOT, TOP),
        via(3.0, TOP, IN1),
        via(-3.0, IN2, IN1),
        via(6.0, IN2, BOT),
        via(-6.0, TOP, Layer::Copper(8)),
    ];
    let scene = build_scene(&b, &SceneOptions::default());
    let foils = [
        "copper_top",
        "inner_copper_1",
        "inner_copper_2",
        "copper_bottom",
    ]
    .map(|name| mesh(&scene, name));
    let z = foils.map(|foil| foil.positions[0][2]);
    let barrels = mesh(&scene, "via_barrels");
    assert_eq!(barrels.layer.id(), "vias");
    assert_eq!(barrels.material, mat::COPPER);
    assert!(barrels.normals.iter().all(|n| near(n[2], 0.0)));
    assert!(z[0] > FACE && z[3] < -FACE);
    assert!(near(z[1], FACE / 3.0) && near(z[2], -FACE / 3.0));
    for (x, range) in [(0.0, 0..4), (3.0, 0..2), (-3.0, 1..3), (6.0, 2..4)] {
        assert_eq!(depths(barrels, x), [z[range.end - 1], z[range.start]]);
        for (i, foil) in foils.iter().enumerate() {
            assert_eq!(foil.material, mat::COPPER);
            assert_eq!(covers(foil, x + 0.5, 0.0, z[i]), range.contains(&i));
            assert!(!covers(foil, x, 0.0, z[i]));
        }
    }
    assert_eq!(depths(barrels, -6.0), Vec::<f32>::new());
    // Without a known depth the via keeps the lands of its span, undrilled, as in 2D.
    for (i, (foil, layer)) in foils.iter().zip([TOP, IN1, IN2, BOT]).enumerate() {
        assert_eq!(
            covers(foil, -6.0, 0.0, z[i]),
            b.vias[4].land_on(layer).is_some()
        );
    }
    assert!(
        scene
            .meshes
            .iter()
            .filter(|m| m.layer.id() == "vias")
            .all(|m| m.name == "via_barrels")
    );
    let faces = mesh(&scene, "board_faces");
    for (x, top, bottom) in [
        (0.0, false, false),
        (3.0, false, true),
        (-3.0, true, true),
        (6.0, true, false),
        (-6.0, true, true),
    ] {
        assert_eq!(covers(faces, x, 0.0, FACE), top);
        assert_eq!(covers(faces, x, 0.0, -FACE), bottom);
    }
    let edges = mesh(&scene, "board_edges");
    assert_eq!(faces.material, mat::LAMINATE);
    assert_eq!(edges.material, mat::LAMINATE);
    assert!(!covers(faces, 0.306, 0.0, FACE));
    assert!(covers(faces, 0.32, 0.0, FACE));
    for (x, low, high) in [
        (0.0, -FACE, FACE),
        (3.0, z[1], FACE),
        (-3.0, z[2], z[1]),
        (6.0, -FACE, z[2]),
    ] {
        let levels = depths(edges, x);
        assert_eq!(levels.first(), Some(&low));
        assert_eq!(levels.last(), Some(&high));
        assert_eq!(covers(faces, x, 0.0, low), low > -FACE);
        assert_eq!(covers(faces, x, 0.0, high), high < FACE);
    }
}

#[test]
fn pours_and_pad_walls_respect_real_inner_depths_and_mounting_holes() {
    let mut b = board();
    for (layer, thickness) in [
        (Some(TOP), 0.1),
        (None, 0.15),
        (Some(IN1), 0.1),
        (None, 0.8),
        (Some(IN2), 0.1),
        (None, 0.25),
        (Some(BOT), 0.1),
    ] {
        b.stackup.push(StackEntry {
            layer,
            thickness: mm(thickness),
            material: if layer.is_some() {
                StackMaterial::Copper
            } else {
                StackMaterial::Dielectric
            },
            name: String::new(),
            color: None,
            ..Default::default()
        });
    }
    let outline = Contour::rect(Point::from_mm(-8.0, -3.0), Point::from_mm(8.0, 3.0));
    b.zones.push(Zone {
        fill: vec![Polygon::simple(outline.clone())],
        ..Zone::new(IN1, outline.clone())
    });
    b.graphics.push(Graphic {
        filled: true,
        ..Graphic::new(
            IN2,
            Shape::Polygon(Polygon::simple(outline)),
            Stroke::default(),
        )
    });
    b.vias.push(via(4.0, TOP, IN1));
    b.pads.push(Pad {
        position: Point::from_mm(-4.0, 0.0),
        size: Size::new(mm(2.0), mm(2.0)),
        kind: PadKind::ThroughHole,
        shape: PadShape::Circle,
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    let scene = build_scene(&b, &SceneOptions::default());
    for (layer, z, filled) in [
        ("inner_copper_1", 0.5, false),
        ("inner_copper_2", -0.4, true),
    ] {
        let foil = mesh(&scene, layer);
        assert_eq!(foil.layer.id(), layer);
        assert!(foil.positions.iter().all(|p| near(p[2], z)));
        assert_eq!(covers(foil, 4.0, 0.0, z), filled);
        assert!(!covers(foil, -4.0, 0.0, z));
        assert!(!covers(foil, -3.7, 0.0, z));
        assert!(covers(foil, -3.3, 0.0, z));
    }
    assert_eq!(mesh(&scene, "hole_plating").layer.id(), "vias");
    assert!(near(depths(mesh(&scene, "via_barrels"), 4.0)[0], 0.5));
}

#[test]
fn tracks_and_via_in_pad_keep_the_drill_open_on_both_faces() {
    let mut b = board();
    b.vias.push(via(0.0, TOP, BOT));
    b.vias.push(via(4.0, TOP, BOT));
    b.vias[1].mask[1] = ecad_model::board::ViaMask::Covered;
    b.pads.push(Pad {
        size: Size::new(mm(1.8), mm(1.8)),
        shape: PadShape::Rect,
        mask: [true, true],
        ..Pad::default()
    });
    for layer in [TOP, BOT] {
        b.tracks.push(Track::new(
            layer,
            mm(0.45),
            Shape::Line {
                start: Point::from_mm(-1.0, 0.0),
                end: Point::from_mm(2.0, 0.0),
            },
        ));
    }
    let scene = build_scene(&b, &SceneOptions::default());
    for (tag, sign) in [("top", 1.0), ("bottom", -1.0)] {
        let copper = mesh(&scene, &format!("copper_{tag}"));
        let finish = mesh(&scene, &format!("finish_{tag}"));
        let copper_z = copper.positions[0][2];
        assert!(near(sign * copper_z, COPPER));
        assert!(sign * finish.positions[0][2] > sign * copper_z);
        for foil in [copper, finish] {
            let z = foil.positions[0][2];
            assert_eq!(foil.layer.id(), format!("{tag}_copper"));
            assert!(!covers(foil, 0.0, 0.0, z));
            assert!(covers(foil, 0.7, 0.0, z));
            assert!(foil.normals.iter().all(|n| sign * n[2] > 0.99));
        }
        let mask = mesh(&scene, &format!("mask_{tag}"));
        assert_eq!(mask.layer.id(), format!("{tag}_soldermask"));
        assert_eq!(
            covers(mask, 4.0, 0.0, mask.positions[0][2]),
            tag == "bottom"
        );
    }
}

#[test]
fn slotted_drill_cuts_only_its_rotated_footprint_and_leaves_no_pad_disc() {
    let mut b = board();
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        position: Point::from_mm(1.0, 2.0),
        rotation: 90.0,
        shape: PadShape::Oval,
        size: Size::new(mm(3.0), mm(1.0)),
        drill: Some(Drill {
            diameter: mm(1.0),
            slot_length: Some(mm(3.0)),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    b.graphics.push(Graphic {
        filled: true,
        ..Graphic::new(
            IN1,
            Shape::Rect {
                min: Point::from_mm(-2.0, -1.0),
                max: Point::from_mm(4.0, 5.0),
                corner_radius: 0,
            },
            Stroke::default(),
        )
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let foil = mesh(&scene, "inner_copper_1");
    assert!(!covers(foil, 1.0, 3.2, foil.positions[0][2]));
    assert!(covers(foil, 2.2, 2.0, foil.positions[0][2]));
    assert!(
        !scene
            .meshes
            .iter()
            .any(|m| m.layer.id() == "inner_copper_2")
    );
    let plating = mesh(&scene, "hole_plating");
    let (lo, hi) = plating.bounds().unwrap();
    assert!(near(lo[0], 0.5) && near(hi[0], 1.5));
    assert!(near(lo[1], 0.5) && near(hi[1], 3.5));
    assert_eq!(plating.material, mat::COPPER);
    let faces = mesh(&scene, "board_faces");
    for z in [FACE, -FACE] {
        assert!(!covers(faces, 1.506, 2.0, z));
        assert!(covers(faces, 1.52, 2.0, z));
        assert!(!covers(faces, 1.0, 3.506, z));
        assert!(covers(faces, 1.0, 3.52, z));
    }
}

#[test]
fn dense_drills_leave_the_expected_copper_area_and_winding() {
    let mut b = board();
    for i in 0..12 {
        for j in 0..8 {
            let mut v = via(-8.25 + 1.5 * f64::from(i), IN1, BOT);
            v.position.y = mm(-4.2 + 1.2 * f64::from(j));
            b.vias.push(v);
        }
    }
    for layer in [TOP, IN1, BOT] {
        b.graphics.push(Graphic {
            filled: true,
            ..Graphic::new(
                layer,
                Shape::Rect {
                    min: Point::from_mm(-9.0, -5.0),
                    max: Point::from_mm(9.0, 5.0),
                    corner_radius: 0,
                },
                Stroke::default(),
            )
        });
    }
    let scene = build_scene(&b, &SceneOptions::default());
    // Each bore is a regular 18-gon of radius 0.3 mm: the 1.2 mm land around it needs 18
    // sides to be round within 0.01 mm.
    let remaining = 180.0 - 96.0 * 9.0 * 0.3 * 0.3 * (std::f64::consts::PI / 9.0).sin();
    for (name, expected) in [
        ("copper_top", 180.0),
        ("inner_copper_1", remaining),
        ("copper_bottom", -remaining),
    ] {
        let foil = mesh(&scene, name);
        let area: f64 = foil
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| foil.positions[i as usize].map(f64::from));
                ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
            })
            .sum();
        assert!(
            (area - expected).abs() < 0.0001,
            "{name}: {area} vs {expected}"
        );
    }
}

#[test]
fn negative_plane_skips_through_lands_and_via_rings_but_keeps_the_barrel() {
    let mut b = board();
    b.negative_planes.push(IN2);
    let pad = Pad {
        kind: PadKind::ThroughHole,
        position: Point::ZERO,
        shape: PadShape::Circle,
        size: Size::new(mm(2.0), mm(2.0)),
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    };
    b.pads.push(pad);
    // A single-layer pad on the same foil is not an implicit through land.
    b.pads.push(Pad {
        position: Point::from_mm(-3.0, 0.0),
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        copper: Some(LayerSpan::on(IN2)),
        ..Pad::default()
    });
    b.vias = vec![via(3.0, TOP, BOT), via(6.0, TOP, IN2)];
    let scene = build_scene(&b, &SceneOptions::default());
    for (layer, ring) in [
        ("copper_top", true),
        ("inner_copper_1", true),
        ("inner_copper_2", false),
        ("copper_bottom", true),
    ] {
        let foil = mesh(&scene, layer);
        let z = foil.positions[0][2];
        assert_eq!(covers(foil, 0.75, 0.0, z), ring);
        assert!(!covers(foil, 0.0, 0.0, z));
        assert_eq!(covers(foil, -3.0, 0.0, z), layer == "inner_copper_2");
        assert_eq!(covers(foil, 3.5, 0.0, z), ring);
        assert_eq!(covers(foil, 6.5, 0.0, z), ring && layer != "copper_bottom");
    }
    let barrel = mesh(&scene, "via_barrels");
    let plane_z = mesh(&scene, "inner_copper_2").positions[0][2];
    assert!(near(depths(barrel, 6.0)[0], plane_z));
    b.negative_planes.clear();
    let positive = build_scene(&b, &SceneOptions::default());
    assert!(covers(
        mesh(&positive, "inner_copper_2"),
        0.75,
        0.0,
        plane_z
    ));
    for x in [3.5, 6.5] {
        assert!(covers(mesh(&positive, "inner_copper_2"), x, 0.0, plane_z));
    }
}

#[test]
fn a_negative_plane_is_its_zone_minus_drawn_items_and_foreign_net_antipads() {
    // D6, S3-5: a plane zone with an outline and no fill, a pull-back track along its edge,
    // and two through vias: one on the plane's net, one on another net.
    let mut b = board();
    let gnd = b.intern_net("GND");
    let sig = b.intern_net("SIG");
    b.negative_planes.push(IN1);
    b.zones.push(Zone {
        net: Some(gnd),
        ..Zone::new(
            IN1,
            Contour::rect(Point::from_mm(-8.0, -5.0), Point::from_mm(8.0, 5.0)),
        )
    });
    b.tracks.push(Track::new(
        IN1,
        mm(1.0),
        Shape::Line {
            start: Point::from_mm(-8.0, 4.0),
            end: Point::from_mm(8.0, 4.0),
        },
    ));
    b.vias = vec![
        Via {
            net: Some(gnd),
            ..via(-4.0, TOP, BOT)
        },
        Via {
            net: Some(sig),
            ..via(4.0, TOP, BOT)
        },
    ];
    let scene = build_scene(&b, &SceneOptions::default());
    let plane = mesh(&scene, "inner_copper_1");
    let z = plane.positions[0][2];
    // Copper inside the outline away from everything; none on the track or outside the zone.
    assert!(covers(plane, 0.0, 0.0, z));
    assert!(covers(plane, 0.0, -4.0, z));
    assert!(!covers(plane, 0.0, 4.0, z));
    assert!(!covers(plane, 9.0, 0.0, z));
    // The same-net via is joined to the plane (only its drill is open); the other is isolated
    // by an antipad of its drill radius plus the shared plane clearance (0.3 + 0.508 mm).
    assert!(!covers(plane, -4.0, 0.0, z));
    assert!(covers(plane, -4.0 + 0.5, 0.0, z));
    assert!(!covers(plane, 4.0 + 0.5, 0.0, z));
    assert!(!covers(plane, 4.0 + 0.75, 0.0, z));
    assert!(covers(plane, 4.0 + 0.9, 0.0, z));
}

/// Count the 2D triangles of `mesh` that contain `at` (on an edge included).
fn coats_2d(mesh: &ecad_draw::tess::Mesh2, at: [f32; 2]) -> usize {
    let cross =
        |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (at[1] - a[1]) - (at[0] - a[0]) * (b[1] - a[1]);
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            // A probe on a shared edge counts, as in `covers`.
            let sides = [cross(a, b), cross(b, c), cross(c, a)];
            let area = sides.iter().sum::<f32>();
            area.abs() > 1e-8 && sides.iter().all(|s| s * area.signum() > -1e-7)
        })
        .count()
}

#[test]
fn negative_planes_cover_the_same_points_in_2d_and_3d() {
    // D6: one rule for both views. An inner plane with two zones of different nets and
    // priorities, an outer plane with no zone (board area, no net), pads, vias, a free hole
    // and a split track. Probes avoid drills (3D drills every hole, the 2D layer does not)
    // and stay well away from edges.
    let mut b = board();
    let gnd = b.intern_net("GND");
    let pwr = b.intern_net("PWR");
    b.negative_planes.extend([IN1, TOP]);
    let zone = |net, x0: f64, x1: f64, priority| Zone {
        net: Some(net),
        priority,
        ..Zone::new(
            IN1,
            Contour::rect(Point::from_mm(x0, -5.0), Point::from_mm(x1, 5.0)),
        )
    };
    // PWR overlaps GND on 0..2 and wins there by priority. The GND zone has a hole (KP18):
    // no plane copper there in either view, through the shared `zone_area` rule.
    let mut ground = zone(gnd, -9.0, 2.0, 0);
    ground.holes.push(Contour::rect(
        Point::from_mm(-8.5, -2.0),
        Point::from_mm(-7.0, -0.5),
    ));
    b.zones.extend([ground, zone(pwr, 0.0, 9.0, 1)]);
    b.tracks.push(Track::new(
        IN1,
        mm(0.4),
        Shape::Line {
            start: Point::from_mm(-9.0, -3.5),
            end: Point::from_mm(9.0, -3.5),
        },
    ));
    let at = |x, y, net| Via {
        position: Point::from_mm(x, y),
        net,
        ..via(0.0, TOP, BOT)
    };
    b.vias = vec![
        at(-6.0, 0.0, Some(gnd)), // joined to the GND zone
        at(-3.0, 0.0, Some(pwr)), // isolated in the GND zone
        at(1.0, 0.0, Some(gnd)),  // isolated: PWR wins at this point
        at(1.0, 3.0, Some(pwr)),  // joined to PWR
        at(5.0, 0.0, None),       // no net: always isolated
    ];
    b.pads.push(Pad {
        kind: PadKind::ThroughHole,
        position: Point::from_mm(5.0, 3.0),
        shape: PadShape::Circle,
        size: Size::new(mm(1.6), mm(1.6)),
        drill: Some(Drill {
            diameter: mm(0.8),
            plated: true,
            ..Drill::default()
        }),
        net: Some(gnd),
        ..Pad::default()
    });
    b.holes.push(Hole {
        position: Point::from_mm(-6.0, 3.0),
        drill: Drill {
            diameter: mm(1.0),
            ..Drill::default()
        },
        ..Hole::default()
    });
    // D4-2: on a negative plane a dark graphic removes copper and a later clear graphic
    // inside it restores it, in both views and on both planes.
    for layer in [IN1, TOP] {
        for (min, max, clear) in [
            ((-5.0, 1.5), (-3.5, 4.5), false),
            ((-4.6, 2.5), (-3.9, 3.5), true),
        ] {
            b.graphics.push(Graphic {
                filled: true,
                clear,
                ..Graphic::new(
                    layer,
                    Shape::Rect {
                        min: Point::from_mm(min.0, min.1),
                        max: Point::from_mm(max.0, max.1),
                        corner_radius: 0,
                    },
                    Stroke::default(),
                )
            });
        }
    }
    let probes: [([f32; 2], [bool; 2]); 18] = [
        // [inner plane, outer plane]
        ([-7.5, 1.5], [true, true]),     // open plane
        ([-7.75, -1.25], [false, true]), // in the GND zone's hole
        ([-7.75, -0.2], [true, true]),   // just outside it
        ([0.0, 5.5], [false, true]),     // outside the zones (inner); board area (outer)
        ([-6.5, 0.0], [true, false]),    // joined GND via; outer plane has no net
        ([-2.5, 0.0], [false, false]),   // PWR via in GND
        ([-3.0, 0.7], [false, false]),
        ([1.5, 0.0], [false, false]), // GND via where PWR wins
        ([1.5, 3.0], [true, false]),  // PWR via on PWR
        ([5.5, 0.0], [false, false]), // via with no net
        ([5.0, 0.95], [true, true]),  // just outside that antipad (0.808 mm)
        ([5.6, 3.0], [false, false]), // GND pad on PWR
        ([5.0, 4.05], [true, true]),  // beyond its antipad (0.4 + 0.508)
        ([-6.8, 3.0], [true, true]),  // beside a free hole: no antipad (D4-1)
        ([3.0, -3.5], [false, true]), // split track on the inner plane only
        ([3.0, -3.0], [true, true]),
        ([-4.8, 2.0], [false, false]), // dark graphic (D4-2)
        ([-4.25, 3.0], [true, true]),  // clear graphic inside it restores the plane
    ];

    let drawing = ecad_draw::board::board_drawing(&b, &ecad_draw::board::BoardOptions::default());
    let scene = build_scene(&b, &SceneOptions::default());
    for (index, (layer, name)) in [(IN1, "inner_copper_1"), (TOP, "copper_top")]
        .into_iter()
        .enumerate()
    {
        let flat = ecad_draw::tess::Mesh2::board_layer(drawing.layer(&layer.key()).unwrap());
        let foil = mesh(&scene, name);
        let z = foil.positions[0][2];
        for ([x, y], expected) in probes {
            let in_2d = coats_2d(&flat, [x, y]) > 0;
            let in_3d = covers(foil, x, y, z);
            assert_eq!(in_2d, expected[index], "2D {name} at ({x}, {y})");
            assert_eq!(in_3d, expected[index], "3D {name} at ({x}, {y})");
        }
    }
}

#[test]
fn unplated_pads_and_mechanical_holes_are_cut_at_the_finished_diameter() {
    let mut b = board();
    b.pads.push(Pad {
        kind: PadKind::NonPlated,
        position: Point::from_mm(-3.0, 0.0),
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    b.holes.push(Hole {
        position: Point::from_mm(3.0, 1.0),
        drill: Drill {
            diameter: mm(1.0),
            // A free hole's offset is in board axes (there is no hole rotation any more).
            offset: Point::from_mm(0.0, -1.0),
            ..Drill::default()
        },
        ..Hole::default()
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let faces = mesh(&scene, "board_faces");
    assert!(scene.meshes.iter().all(|m| m.layer.id() != "vias"));
    for x in [-3.0, 3.0] {
        for z in [-FACE, FACE] {
            assert!(!covers(faces, x + 0.49, 0.0, z));
            assert!(covers(faces, x + 0.503, 0.0, z));
        }
    }
}

#[test]
fn overlapping_cutouts_notches_and_concave_edges_share_the_same_walls_and_faces() {
    let mut b = board();
    let p = Point::from_mm;
    b.outlines = vec![Contour::from_points(&[
        p(-10.0, -6.0),
        p(-10.0, 6.0),
        p(2.0, 6.0),
        p(2.0, 3.0),
        p(10.0, 3.0),
        p(10.0, -6.0),
    ])];
    b.cutouts = vec![
        Contour::rect(p(-12.0, -1.0), p(-8.0, 1.0)),
        Contour::rect(p(-2.0, -2.0), p(1.0, 1.0)),
        Contour::rect(p(-1.0, -1.0), p(2.0, 2.0)),
    ];
    let scene = build_scene(&b, &SceneOptions::default());
    let faces = mesh(&scene, "board_faces");
    let edges = mesh(&scene, "board_edges");
    for z in [-FACE, FACE] {
        for (x, y) in [
            (6.0, 4.0),
            (-9.0, 0.0),
            (0.0, 0.0),
            (1.5, 1.5),
            (-1.5, -1.5),
        ] {
            assert!(!covers(faces, x, y, z));
        }
        for (x, y) in [(6.0, 2.0), (-7.0, 0.0), (1.5, -1.5), (-1.5, 1.5)] {
            assert!(covers(faces, x, y, z));
        }
    }
    assert!(edges.positions.iter().all(|p| p[0] >= -10.0));
    // Opposite corners inside the overlapping cutouts must leave no wall.
    for (x, y) in [(-1.0, -1.0), (1.0, 1.0)] {
        assert!(
            !edges
                .positions
                .iter()
                .any(|p| near(p[0], x) && near(p[1], y))
        );
    }
    for (x, y) in [(-1.0, 1.0), (1.0, -1.0), (-8.0, 1.0), (-8.0, -1.0)] {
        assert!(
            edges
                .positions
                .iter()
                .any(|p| near(p[0], x) && near(p[1], y))
        );
    }
}

#[test]
fn shaft_walls_end_at_routed_edges_without_closing_castellations() {
    let mut b = board();
    b.cutouts.push(Contour::rect(
        Point::from_mm(-2.0, -2.0),
        Point::from_mm(2.0, 2.0),
    ));
    b.vias = vec![via(10.0, TOP, BOT), via(11.0, TOP, BOT), via(0.0, TOP, BOT)];
    b.holes.push(Hole {
        position: Point::from_mm(2.0, 0.0),
        drill: Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        },
        ..Hole::default()
    });
    let scene = build_scene(&b, &SceneOptions::default());
    // A via on the perimeter opens to the right; a hole on the cutout opens left.
    for (name, x, lo, hi) in [
        ("via_barrels", 10.0, 9.7, 10.0),
        ("hole_plating", 2.0, 2.0, 2.5),
    ] {
        let shaft = mesh(&scene, name);
        let (min, max) = shaft.bounds().unwrap();
        assert!(near(min[0], lo) && near(max[0], hi));
        for (p, n) in shaft.positions.iter().zip(&shaft.normals) {
            assert!((p[0] - x) * n[0] + p[1] * n[1] < 0.0);
        }
        assert!(shaft.indices.as_chunks::<3>().0.iter().all(|tri| {
            tri.iter()
                .any(|&i| !near(shaft.positions[i as usize][0], x))
        }));
    }
}

/// S3-13: KiCad's `demos/video` stack-up (4 × 35 µm copper, 3 × 480.066 µm dielectric,
/// 2 × 10 µm mask, 1.600198 mm in all). The laminate is the dielectric plus the inner copper,
/// the outer foils have the authored thickness, the mask surfaces are the board thickness
/// apart and parts sit on the paste over the outer copper.
#[test]
fn the_body_is_dielectric_and_inner_copper_and_parts_sit_on_the_outer_layers() {
    use ecad_model::board::Component;
    use ecad_model::layer::Side;
    let mut b = board();
    b.thickness = mm(1.600_198);
    let row = |material, layer, t| StackEntry {
        layer,
        material,
        thickness: mm(t),
        name: String::new(),
        color: None,
        ..Default::default()
    };
    b.stackup = vec![
        row(
            StackMaterial::SolderMask,
            Some(Layer::SolderMask(Side::Top)),
            0.01,
        ),
        row(StackMaterial::Copper, Some(TOP), 0.035),
        row(StackMaterial::Dielectric, None, 0.480_066),
        row(StackMaterial::Copper, Some(IN1), 0.035),
        row(StackMaterial::Dielectric, None, 0.480_066),
        row(StackMaterial::Copper, Some(IN2), 0.035),
        row(StackMaterial::Dielectric, None, 0.480_066),
        row(StackMaterial::Copper, Some(BOT), 0.035),
        row(
            StackMaterial::SolderMask,
            Some(Layer::SolderMask(Side::Bottom)),
            0.01,
        ),
    ];
    b.pads.push(Pad {
        size: Size::new(mm(1.0), mm(1.0)),
        shape: PadShape::Rect,
        mask: [true, true],
        ..Pad::default()
    });
    b.tracks.push(Track::new(
        TOP,
        mm(0.5),
        Shape::Line {
            start: Point::from_mm(-5.0, 3.0),
            end: Point::from_mm(5.0, 3.0),
        },
    ));
    b.components.push(Component {
        designator: "U1".into(),
        position: Point::from_mm(2.0, 0.0),
        side: Side::Bottom,
        ..Component::default()
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let (lo, hi) = mesh(&scene, "board_faces").bounds().unwrap();
    assert!((hi[2] - 0.755_099).abs() < 1e-5 && (lo[2] + 0.755_099).abs() < 1e-5);
    for (name, z) in [
        ("copper_top", 0.790_099_f64),
        ("copper_bottom", -0.790_099),
        ("mask_relief_top", 0.800_099),
        ("mask_top", 0.795_099),
        ("inner_copper_1", 0.755_099 - 0.035 / 2.0 - 0.480_066),
    ] {
        let m = mesh(&scene, name);
        assert!(
            m.positions
                .iter()
                .filter(|p| f64::from(p[2]) * z > 0.0)
                .any(|p| (f64::from(p[2]) - z).abs() < 1e-5),
            "{name} not at {z}"
        );
    }
    let (_, hi) = mesh(&scene, "copper_top").bounds().unwrap();
    assert!((f64::from(hi[2]) - 0.790_099).abs() < 1e-5);
    // The bottom part's frame: 0.04 mm of paste below the bottom copper.
    let u1 = &scene.components[0];
    assert!(
        (u1.transform[14] + 0.830_099).abs() < 1e-9,
        "{}",
        u1.transform[14]
    );
}

fn keepout_line(layer: Layer, from: [f64; 2], to: [f64; 2], width: f64) -> Graphic {
    Graphic {
        keepout: Some(ecad_model::board::KeepOut::ALL),
        ..Graphic::new(
            layer,
            Shape::Line {
                start: Point::from_mm(from[0], from[1]),
                end: Point::from_mm(to[0], to[1]),
            },
            Stroke {
                width: mm(width),
                ..Stroke::default()
            },
        )
    }
}

#[test]
fn keepout_graphics_are_never_copper_and_never_cut_a_negative_plane() {
    // S3-1 (round 3): as in 2D, a keep-out line on a copper layer adds no copper (so no mask
    // relief) and does not remove a negative plane's copper.
    let mut b = board();
    b.graphics
        .push(keepout_line(TOP, [-5.0, 2.0], [5.0, 2.0], 0.5));
    b.negative_planes.push(IN1);
    b.zones.push(Zone {
        net: Some(1),
        ..Zone::new(
            IN1,
            Contour::rect(Point::from_mm(-8.0, -5.0), Point::from_mm(8.0, 5.0)),
        )
    });
    b.graphics
        .push(keepout_line(IN1, [0.0, -5.0], [0.0, 5.0], 1.0));
    let scene = build_scene(&b, &SceneOptions::default());
    assert!(scene.meshes.iter().all(|m| m.name != "copper_top"));
    assert!(scene.meshes.iter().all(|m| m.name != "mask_relief_top"));
    let plane = mesh(&scene, "inner_copper_1");
    let z = plane.positions[0][2];
    assert!(covers(plane, 0.0, 0.5, z));
}

#[test]
fn a_blind_hole_from_a_drill_file_stops_at_the_end_of_its_span() {
    // S3-2 (round 3): a plated Top..In1 hole leaves the bottom pour and bottom mask whole and
    // its wall ends at In1.
    let mut b = board();
    b.zones.push(Zone {
        net: Some(3),
        fill: vec![Polygon::simple(Contour::rect(
            Point::from_mm(-8.0, -5.0),
            Point::from_mm(8.0, 5.0),
        ))],
        ..Zone::new(
            BOT,
            Contour::rect(Point::from_mm(-8.0, -5.0), Point::from_mm(8.0, 5.0)),
        )
    });
    b.holes.push(Hole {
        position: Point::from_mm(0.0, 0.0),
        drill: Drill {
            diameter: mm(1.0),
            plated: true,
            ..Default::default()
        },
        span: Some(LayerSpan { from: TOP, to: IN1 }),
        ..Hole::default()
    });
    // Some In1 copper away from the hole, to read the foil's height.
    b.tracks.push(Track::new(
        IN1,
        mm(0.5),
        Shape::Line {
            start: Point::from_mm(5.0, -3.0),
            end: Point::from_mm(7.0, -3.0),
        },
    ));
    let scene = build_scene(&b, &SceneOptions::default());
    assert!(
        covers(mesh(&scene, "copper_bottom"), 0.0, 0.0, -COPPER),
        "bottom copper drilled"
    );
    let film = mesh(&scene, "mask_bottom");
    let z = film.positions[0][2];
    assert!(covers(film, 0.0, 0.0, z), "bottom mask opened");
    let plating = mesh(&scene, "hole_plating");
    let (lo, hi) = plating.bounds().expect("plating");
    let in1 = mesh(&scene, "inner_copper_1").positions[0][2];
    assert!(near(hi[2], COPPER), "{hi:?}");
    assert!(near(lo[2], in1), "{lo:?} vs In1 at {in1}");
    // A span whose ends are not in the stack is drilled through, as before.
    b.holes[0].span = Some(LayerSpan {
        from: TOP,
        to: Layer::Copper(9),
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let (lo, _) = mesh(&scene, "hole_plating").bounds().expect("plating");
    assert!(near(lo[2], -COPPER), "{lo:?}");
}

#[test]
fn a_slot_across_an_oval_keeps_the_exposed_ends_on_both_faces() {
    let mut b = board();
    for (x, plated) in [(-3.0, false), (3.0, true)] {
        b.pads.push(Pad {
            position: Point::from_mm(x, 0.0),
            kind: if plated {
                PadKind::ThroughHole
            } else {
                PadKind::NonPlated
            },
            shape: PadShape::Oval,
            size: Size::new(mm(3.0), mm(1.0)),
            drill: Some(Drill {
                diameter: mm(1.0),
                slot_length: Some(mm(3.0)),
                slot_rotation: 90.0,
                plated,
                ..Drill::default()
            }),
            ..Pad::default()
        });
    }
    let scene = build_scene(&b, &SceneOptions::default());
    for (name, z) in [("copper_top", COPPER), ("copper_bottom", -COPPER)] {
        let foil = mesh(&scene, name);
        for x in [-3.0, 3.0] {
            assert!(covers(foil, x + 1.0, 0.0, z));
            assert!(!covers(foil, x, 0.0, z));
        }
    }
}

#[test]
fn via_with_only_per_layer_lands_still_has_a_barrel() {
    let mut b = board();
    let mut v = via(0.0, TOP, BOT);
    v.diameter = 0;
    v.layer_diameters = vec![(TOP, mm(1.2)), (BOT, mm(1.2))];
    b.vias.push(v);
    let scene = build_scene(&b, &SceneOptions::default());
    assert!(covers(mesh(&scene, "copper_top"), 0.5, 0.0, COPPER));
    assert!(!covers(mesh(&scene, "board_faces"), 0.0, 0.0, FACE));
    assert_eq!(depths(mesh(&scene, "via_barrels"), 0.0), [-COPPER, COPPER]);
}

#[test]
fn a_clear_graphic_erases_zone_fills_and_tracks_drawn_before_it() {
    // S6-1: as in 2D, a positive layer is its zone fills and tracks, then its graphics in
    // order (a clear one erases everything before it), then pads, which nothing erases. The
    // board is not centred on the origin: 3D probes are at (x - 10, y - 5).
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(0.0, 0.0),
            Point::from_mm(20.0, 10.0),
        )],
        ..Board::default()
    };
    let pour = Contour::rect(Point::from_mm(1.0, 1.0), Point::from_mm(9.0, 9.0));
    b.zones.push(Zone {
        net: Some(0),
        fill: vec![Polygon::simple(pour.clone())],
        ..Zone::new(TOP, pour)
    });
    b.tracks.push(Track {
        net: Some(0),
        ..Track::new(
            TOP,
            mm(1.0),
            Shape::Line {
                start: Point::from_mm(11.0, 5.0),
                end: Point::from_mm(19.0, 5.0),
            },
        )
    });
    b.pads.push(Pad {
        position: Point::from_mm(7.0, 8.0),
        shape: PadShape::Rect,
        size: Size::new(mm(1.0), mm(1.0)),
        net: Some(0),
        ..Pad::default()
    });
    for (x, y) in [(5.0, 5.0), (15.0, 5.0), (7.0, 8.0)] {
        b.graphics.push(Graphic {
            filled: true,
            clear: true,
            ..Graphic::new(
                TOP,
                Shape::Circle {
                    center: Point::from_mm(x, y),
                    radius: mm(1.5),
                },
                Stroke::default(),
            )
        });
    }
    let probes: [([f32; 2], bool); 6] = [
        ([5.0, 5.0], false),  // the pour under a clear disc
        ([3.0, 3.0], true),   // the pour beside it
        ([15.0, 5.0], false), // the track under a clear disc
        ([12.0, 5.0], true),  // the track beside it
        ([7.0, 8.0], true),   // a pad under a clear disc
        ([7.0, 6.8], false),  // the pour around that pad, under the disc
    ];
    let drawing = ecad_draw::board::board_drawing(&b, &ecad_draw::board::BoardOptions::default());
    let flat = ecad_draw::tess::Mesh2::board_layer(drawing.layer(&TOP.key()).unwrap());
    let scene = build_scene(&b, &SceneOptions::default());
    let overlay = pcb_scene3d::build_net_overlay(
        &b,
        &SceneOptions::default(),
        &pcb_scene3d::NetFilter::all(0),
    );
    for ([x, y], expected) in probes {
        assert_eq!(coats_2d(&flat, [x, y]) > 0, expected, "2D at ({x}, {y})");
        for (what, built) in [("scene", &scene), ("net overlay", &overlay)] {
            let foil = mesh(built, "copper_top");
            assert_eq!(
                covers(foil, x - 10.0, y - 5.0, COPPER),
                expected,
                "{what} at ({x}, {y})"
            );
        }
    }
}

/// PV-CONV-7.4: the letters, or the plate without them, are the same in both views.
#[test]
fn text_takes_the_same_out_of_a_negative_plane_in_2d_and_3d() {
    use ecad_model::board::BoardText;
    use ecad_model::geometry::{Text, TextMetrics, TextStyle};
    let copper = |text: Option<BoardText>| {
        let mut b = board();
        b.negative_planes.push(IN1);
        b.texts.extend(text);
        let options = ecad_draw::board::BoardOptions::default();
        let drawing = ecad_draw::board::board_drawing(&b, &options);
        let flat = ecad_draw::tess::Mesh2::board_layer(drawing.layer(&IN1.key()).unwrap());
        let scene = build_scene(&b, &SceneOptions::default());
        let foil = mesh(&scene, "inner_copper_1");
        let z = (foil.positions.iter()).fold(f32::NEG_INFINITY, |z, p| z.max(p[2]));
        let area = |[a, b, c]: [[f32; 2]; 3]| {
            let [u, v] = [b, c].map(|p| [p[0] - a[0], p[1] - a[1]].map(f64::from));
            (u[0] * v[1] - u[1] * v[0]).abs() / 2.0
        };
        let in_2d = flat.indices.as_chunks::<3>().0.iter();
        let in_2d = in_2d.map(|t| area(t.map(|i| flat.positions[i as usize])));
        let in_3d = foil.indices.as_chunks::<3>().0.iter();
        let in_3d = in_3d
            .map(|t| t.map(|i| foil.positions[i as usize]))
            .filter(|t| t.iter().all(|p| (p[2] - z).abs() < 1e-5))
            .map(|t| area(t.map(|p| [p[0], p[1]])));
        [in_2d.sum::<f64>(), in_3d.sum()]
    };
    let whole = copper(None);
    for font in [None, Some("Arial")] {
        for metrics in [TextMetrics::KiCad, TextMetrics::Altium] {
            for knockout in [false, true] {
                let style = TextStyle {
                    height: mm(2.0),
                    font: font.map(str::to_owned),
                    metrics,
                    ..TextStyle::default()
                };
                let text = Text {
                    style,
                    ..Text::new("HELLO", Point::ZERO)
                };
                let text = BoardText {
                    knockout,
                    ..BoardText::new(IN1, text)
                };
                let left = copper(Some(text));
                let [flat, solid] = [0, 1].map(|i| whole[i] - left[i]);
                let what = format!("{font:?} {metrics:?} {knockout}: {flat} {solid}");
                assert!(flat > 2.0, "{what}");
                assert!((flat - solid).abs() < 0.01 * flat, "{what}");
            }
        }
    }
}
