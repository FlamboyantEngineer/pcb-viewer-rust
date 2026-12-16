//! Copper stack, drilling and layer visibility checks on synthetic boards in millimetres.

use ecad_model::board::{Board, Drill, Graphic, Pad, PadKind, PadShape, Track, Via, Zone};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Scene, SceneOptions, build_scene};

const TOP: Layer = Layer::TOP_COPPER;
const IN1: Layer = Layer::Copper(1);
const IN2: Layer = Layer::Copper(2);
const BOT: Layer = Layer::BOTTOM_COPPER;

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
        position: Point::from_mm(x, 0.0),
        drill: mm(0.6),
        diameter: mm(1.2),
        span: LayerSpan { from, to },
        net: None,
        tented: [false; 2],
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
fn via_group_owns_every_ring_and_only_spans_crossed_foils() {
    let mut b = board();
    b.vias = vec![
        via(0.0, BOT, TOP),
        via(3.0, TOP, IN1),
        via(-3.0, IN2, IN1),
        via(6.0, IN2, BOT),
        via(-6.0, TOP, Layer::Copper(8)),
    ];
    let scene = build_scene(&b, &SceneOptions::default());
    let rings = mesh(&scene, "via_rings");
    let barrels = mesh(&scene, "via_barrels");
    assert_eq!(rings.layer_id(), "vias");
    assert_eq!(barrels.layer_id(), "vias");
    let through = depths(rings, 0.0);
    assert_eq!(through.len(), 4);
    assert!(through[0] < -0.8 && through[3] > 0.8);
    assert!(near(through[1], -0.8 / 3.0 + 0.001));
    assert!(near(through[2], 0.8 / 3.0 + 0.001));
    for (x, range) in [(0.0, 0..4), (3.0, 2..4), (-3.0, 1..3), (6.0, 0..2)] {
        let expected = &through[range];
        assert_eq!(depths(rings, x), expected);
        assert_eq!(
            depths(barrels, x),
            [expected[0], expected[expected.len() - 1]]
        );
        for z in expected {
            assert!(covers(rings, x + 0.5, 0.0, *z));
            assert!(!covers(rings, x, 0.0, *z));
        }
    }
    assert_eq!(depths(rings, -6.0), Vec::<f32>::new());
    let faces = mesh(&scene, "board_faces");
    for (x, top, bottom) in [
        (0.0, false, false),
        (3.0, false, true),
        (-3.0, true, true),
        (6.0, true, false),
        (-6.0, true, true),
    ] {
        assert_eq!(covers(faces, x, 0.0, 0.8), top);
        assert_eq!(covers(faces, x, 0.0, -0.8), bottom);
    }
    // Switching off vias must not leave any rings attached to the copper groups.
    assert!(
        scene
            .meshes
            .iter()
            .all(|m| matches!(m.layer_id(), "board" | "vias"))
    );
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
        });
    }
    let outline = Contour::rect(Point::from_mm(-8.0, -3.0), Point::from_mm(8.0, 3.0));
    b.zones.push(Zone {
        layer: IN1,
        net: None,
        outline: outline.clone(),
        fill: vec![Polygon::simple(outline.clone())],
        priority: 0,
        keepout: false,
        component: None,
        name: None,
    });
    b.graphics.push(Graphic {
        layer: IN2,
        shape: Shape::Polygon(Polygon::simple(outline)),
        stroke: Stroke::default(),
        filled: true,
        component: None,
        net: None,
        clear: false,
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
        assert_eq!(foil.layer_id(), layer);
        assert!(foil.positions.iter().all(|p| near(p[2], z)));
        assert_eq!(covers(foil, 4.0, 0.0, z), filled);
        assert!(!covers(foil, -4.0, 0.0, z));
        assert!(!covers(foil, -3.7, 0.0, z));
        assert!(covers(foil, -3.3, 0.0, z));
    }
    assert_eq!(mesh(&scene, "hole_plating").layer_id(), "vias");
    assert!(near(depths(mesh(&scene, "via_barrels"), 4.0)[0], 0.501));
}

#[test]
fn tracks_and_via_in_pad_keep_the_drill_open_on_both_faces() {
    let mut b = board();
    b.vias.push(via(0.0, TOP, BOT));
    b.vias[0].tented[1] = true;
    b.pads.push(Pad {
        size: Size::new(mm(1.8), mm(1.8)),
        shape: PadShape::Rect,
        mask: [true, true],
        ..Pad::default()
    });
    for layer in [TOP, BOT] {
        b.tracks.push(Track {
            layer,
            width: mm(0.45),
            shape: Shape::Line {
                start: Point::from_mm(-1.0, 0.0),
                end: Point::from_mm(2.0, 0.0),
            },
            net: None,
            component: None,
        });
    }
    let scene = build_scene(&b, &SceneOptions::default());
    for (tag, sign) in [("top", 1.0), ("bottom", -1.0)] {
        for (kind, height) in [("copper", 0.818), ("finish", 0.83)] {
            let foil = mesh(&scene, &format!("{kind}_{tag}"));
            assert_eq!(foil.layer_id(), format!("{tag}_copper"));
            assert!(!covers(foil, 0.0, 0.0, sign * height));
            assert!(covers(foil, 0.7, 0.0, sign * height));
            assert!(foil.normals.iter().all(|n| sign * n[2] > 0.99));
        }
    }
    let tent = mesh(&scene, "via_tents");
    let z = depths(mesh(&scene, "via_barrels"), 0.0)[0];
    assert!(z < -0.83 && z > -0.833);
    assert!(covers(tent, 0.0, 0.0, z));
    assert!(!covers(tent, 0.0, 0.0, -z));
    assert_eq!(mesh(&scene, "via_covered").layer_id(), "vias");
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
        layer: IN1,
        shape: Shape::Rect {
            min: Point::from_mm(-2.0, -1.0),
            max: Point::from_mm(4.0, 5.0),
            corner_radius: 0,
        },
        stroke: Stroke::default(),
        filled: true,
        component: None,
        net: None,
        clear: false,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let foil = mesh(&scene, "inner_copper_1");
    assert!(!covers(foil, 1.0, 3.2, foil.positions[0][2]));
    assert!(covers(foil, 2.2, 2.0, foil.positions[0][2]));
    assert!(
        !scene
            .meshes
            .iter()
            .any(|m| m.layer_id() == "inner_copper_2")
    );
    let plating = mesh(&scene, "hole_plating");
    let (lo, hi) = plating.bounds().unwrap();
    assert!(near(lo[0], 0.5) && near(hi[0], 1.5));
    assert!(near(lo[1], 0.5) && near(hi[1], 3.5));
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
            layer,
            shape: Shape::Rect {
                min: Point::from_mm(-9.0, -5.0),
                max: Point::from_mm(9.0, 5.0),
                corner_radius: 0,
            },
            stroke: Stroke::default(),
            filled: true,
            component: None,
            net: None,
            clear: false,
        });
    }
    let scene = build_scene(&b, &SceneOptions::default());
    // Each bore is a regular 16-gon of radius 0.3 mm.
    let remaining = 180.0 - 96.0 * 8.0 * 0.3 * 0.3 * (std::f64::consts::PI / 8.0).sin();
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
        copper: LayerSpan { from: IN2, to: IN2 },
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
    }
    let rings = mesh(&scene, "via_rings");
    let barrel = mesh(&scene, "via_barrels");
    assert_eq!(depths(rings, 3.0).len(), 3);
    assert_eq!(depths(rings, 6.0).len(), 2);
    let plane_z = mesh(&scene, "inner_copper_2").positions[0][2];
    assert!(near(depths(barrel, 6.0)[0], plane_z + 0.001));
    assert!(depths(rings, 6.0).iter().all(|&z| z > 0.0));

    b.negative_planes.clear();
    let positive = build_scene(&b, &SceneOptions::default());
    assert!(covers(
        mesh(&positive, "inner_copper_2"),
        0.75,
        0.0,
        plane_z
    ));
    assert_eq!(depths(mesh(&positive, "via_rings"), 3.0).len(), 4);
}
