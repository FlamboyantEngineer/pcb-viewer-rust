//! Two adjoining stacks, with an internal foil surfacing on the flexible tail.

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_model::board::{Board, Graphic, StackRegion};
use ecad_model::geometry::{Contour, Point, Polygon, Shape, Stroke, mm};
use ecad_model::layer::{Layer, Side, StackEntry, StackMaterial};
use pcb_scene3d::{SceneOptions, build_scene, mat};

fn sample() -> Board {
    use StackMaterial::{Copper, Dielectric, Silkscreen, SolderMask, SolderPaste};

    let row = |material, layer: Option<Layer>, thickness| StackEntry {
        layer,
        material,
        name: layer.map(Layer::key).unwrap_or_default(),
        color: None,
        thickness: mm(thickness),
        ..Default::default()
    };
    let stackup = vec![
        row(SolderPaste, Some(Layer::SolderPaste(Side::Top)), 0.0),
        row(Silkscreen, Some(Layer::Silkscreen(Side::Top)), 0.0),
        row(SolderMask, Some(Layer::SolderMask(Side::Top)), 0.0),
        row(Copper, Some(Layer::TOP_COPPER), 0.05),
        row(Dielectric, None, 0.75),
        row(Copper, Some(Layer::Copper(1)), 0.05),
        row(Dielectric, None, 0.10),
        row(Copper, Some(Layer::BOTTOM_COPPER), 0.05),
        row(SolderMask, Some(Layer::SolderMask(Side::Bottom)), 0.0),
        row(Silkscreen, Some(Layer::Silkscreen(Side::Bottom)), 0.0),
        row(SolderPaste, Some(Layer::SolderPaste(Side::Bottom)), 0.0),
    ];
    let extent = |x0, x1| Contour::rect(Point::from_mm(x0, -5.0), Point::from_mm(x1, 5.0));
    let region = |x0, x1, is_flex, layers: &[StackEntry]| StackRegion {
        name: String::new(),
        stack_name: String::new(),
        polygon: Polygon {
            outline: extent(x0, x1),
            holes: vec![],
        },
        layers: layers.to_vec(),
        materials: vec![String::new(); layers.len()],
        is_flex,
        top: mm(if is_flex { -0.3 } else { 0.5 }),
        bottom: mm(-0.5),
    };
    let graphics = [Layer::TOP_COPPER, Layer::Copper(1), Layer::BOTTOM_COPPER]
        .map(|layer| Graphic {
            layer,
            shape: Shape::Rect {
                min: Point::from_mm(-9.0, -1.0),
                max: Point::from_mm(9.0, 1.0),
                corner_radius: 0,
            },
            stroke: Stroke::default(),
            filled: true,
            component: None,
            net: None,
            clear: false,
            keepout: None,
            id: None,
        })
        .into();
    Board {
        thickness: mm(1.0),
        copper_layer_count: 3,
        outlines: vec![extent(-10.0, 10.0)],
        stack_regions: vec![
            region(-10.0, 0.0, false, &stackup),
            region(0.0, 10.0, true, &stackup[5..8]),
        ],
        stackup,
        graphics,
        ..Board::default()
    }
}

#[test]
fn toggles_follow_physical_order_and_foil_coverage_on_both_sides() {
    let board = sample();
    for side in [Side::Top, Side::Bottom] {
        let drawing = board_drawing(
            &board,
            &BoardOptions {
                side,
                ..BoardOptions::default()
            },
        );
        assert_eq!(drawing.substrate_regions.len(), 1);
        let mut expected: Vec<_> = board
            .stackup
            .iter()
            .filter_map(|row| row.layer.map(Layer::key))
            .collect();
        if side == Side::Top {
            expected.reverse();
        }
        let supplied: Vec<_> = drawing
            .layers
            .iter()
            .filter(|l| expected.contains(&l.key))
            .map(|l| l.key.clone())
            .collect();
        assert_eq!(supplied, expected);
        let x_max = |layer: Layer| {
            drawing
                .layers
                .iter()
                .find(|l| l.key == layer.key())
                .unwrap()
                .items
                .iter()
                .map(|item| item.bounds().max[0])
                .fold(f32::NEG_INFINITY, f32::max)
        };
        assert!(x_max(Layer::TOP_COPPER).abs() < 0.001);
        assert!(x_max(Layer::Copper(1)) > 8.9);
        assert!(x_max(Layer::BOTTOM_COPPER) > 8.9);
    }
}

#[test]
fn mask_and_top_copper_end_at_the_step_but_shared_foils_continue() {
    let scene = build_scene(&sample(), &SceneOptions::default());
    let [r, g, b, a] = scene.materials[mat::FLEX].color;
    assert!(r > g && g > b && a > 0.0 && a < 1.0);
    let bounds = |material| {
        scene
            .meshes
            .iter()
            .find(|m| m.name == "board_faces" && m.material == material)
            .unwrap()
            .bounds()
            .unwrap()
    };
    // Each region's laminate is its structural span minus the 0.05 mm outer foils (S3-13).
    let (lo, hi) = bounds(mat::FLEX);
    assert!(lo[0].abs() < 0.001);
    assert!((lo[2] + 0.45).abs() < 0.001);
    assert!((hi[2] + 0.35).abs() < 0.001);
    let (lo, hi) = bounds(mat::LAMINATE);
    assert!(hi[0].abs() < 0.001);
    assert!((lo[2] + 0.45).abs() < 0.001);
    assert!((hi[2] - 0.45).abs() < 0.001);
    // The outer foils' surfaces are the structural bounds.
    let copper = |name: &str, x: f32| {
        scene
            .meshes
            .iter()
            .filter(|m| m.name == name)
            .flat_map(|m| m.positions.iter())
            .find(|p| p[0] * x > 0.0 && p[0].abs() > 0.001)
            .map(|p| p[2])
    };
    assert!((copper("copper_top", -5.0).unwrap() - 0.5).abs() < 1e-5);
    assert!((copper("copper_bottom", 5.0).unwrap() + 0.5).abs() < 1e-5);
    assert!((copper("inner_copper_1", 5.0).unwrap() + 0.3).abs() < 1e-5);

    for name in ["mask_top", "mask_bottom", "copper_top"] {
        let max = scene
            .meshes
            .iter()
            .filter(|m| m.name == name)
            .map(|m| m.bounds().unwrap().1[0])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(max.abs() < 0.001, "{name} ended at x={max}");
    }
    assert!(scene.meshes.iter().any(|m| {
        m.name == "inner_copper_1"
            && m.positions
                .iter()
                .any(|p| p[0] > 8.9 && (p[2] + 0.3).abs() < 1e-5)
    }));
    assert!(scene.meshes.iter().any(|m| {
        m.name == "copper_bottom"
            && m.positions
                .iter()
                .any(|p| p[0] > 8.9 && (p[2] + 0.5).abs() < 1e-5)
    }));
}

#[test]
fn exposed_inner_foil_keeps_its_toggle_and_physical_bottom_coating() {
    let mut board = sample();
    let flex = &mut board.stack_regions[1];
    flex.layers = board.stackup[3..=5].to_vec();
    flex.layers.push(board.stackup[8].clone());
    flex.materials.resize(flex.layers.len(), String::new());
    flex.top = mm(0.5);
    flex.bottom = mm(-0.35);
    let scene = build_scene(&board, &SceneOptions::default());
    let extends_onto_tail = |m: &pcb_scene3d::mesh::Mesh| m.positions.iter().any(|v| v[0] > 8.9);
    assert!(
        scene
            .meshes
            .iter()
            .any(|m| m.name == "mask_bottom" && extends_onto_tail(m))
    );
    assert!(
        !scene
            .meshes
            .iter()
            .any(|m| m.name == "mask_top" && extends_onto_tail(m))
    );
    assert!(
        !scene
            .meshes
            .iter()
            .any(|m| m.layer.id() == "bottom_copper" && extends_onto_tail(m))
    );
    assert!(scene.meshes.iter().any(|m| m.layer.id() == "inner_copper_1"
        && extends_onto_tail(m)
        && m.normals.iter().any(|normal| normal[2] < -0.99)));
    assert!(scene.meshes.iter().any(|m| m.layer.id() == "inner_copper_1"
        && extends_onto_tail(m)
        && m.normals.iter().any(|normal| normal[2].abs() < 0.01)));
}

/// Whether a horizontal triangle of `name` covers the board point `(x, 0)` (millimetres,
/// board coordinates).
fn covers_at(scene: &pcb_scene3d::Scene, name: &str, x: f32) -> bool {
    let x = x - (scene.origin.x as f64 / 1e6) as f32;
    let y = -(scene.origin.y as f64 / 1e6) as f32;
    scene.meshes.iter().filter(|m| m.name == name).any(|mesh| {
        mesh.indices.as_chunks::<3>().0.iter().any(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            if (a[2] - b[2]).abs() > 1e-6 || (b[2] - c[2]).abs() > 1e-6 {
                return false;
            }
            let edge =
                |p: [f32; 3], q: [f32; 3]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
            let d = [edge(a, b), edge(b, c), edge(c, a)];
            let area = d.iter().sum::<f32>();
            area.abs() > 1e-8 && d.iter().all(|v| *v * area.signum() >= -1e-7)
        })
    })
}

/// The depth range of the vertices of `name` within 1 mm of board `x`.
fn shaft_at(scene: &pcb_scene3d::Scene, name: &str, x: f32) -> Option<(f32, f32)> {
    let x = x - (scene.origin.x as f64 / 1e6) as f32;
    let z: Vec<f32> = scene
        .meshes
        .iter()
        .filter(|m| m.name == name)
        .flat_map(|m| m.positions.iter())
        .filter(|p| (p[0] - x).abs() < 1.0)
        .map(|p| p[2])
        .collect();
    let lo = z.iter().copied().reduce(f32::min)?;
    let hi = z.iter().copied().reduce(f32::max)?;
    Some((lo, hi))
}

/// S4-3, S4-4: a through via keeps its `Top..Bottom` span in a section that lacks the top
/// copper, and is drilled and plated there between the foils it crosses; a section with a
/// single foil (a one-sided tail) drills and plates its through holes from the foil through
/// its laminate.
#[test]
fn through_drills_reach_sections_that_lack_some_of_their_layers() {
    use ecad_model::board::{Drill, Pad, PadKind, PadShape, Via, ViaMask, ViaProtection};
    use ecad_model::geometry::Size;
    use ecad_model::layer::LayerSpan;
    let mut board = sample();
    board.outlines = vec![Contour::rect(
        Point::from_mm(-10.0, -5.0),
        Point::from_mm(15.0, 5.0),
    )];
    // A third section: only the bottom copper on its film.
    let mut tail = board.stack_regions[1].clone();
    tail.polygon.outline = Contour::rect(Point::from_mm(10.0, -5.0), Point::from_mm(15.0, 5.0));
    tail.layers = board.stackup[6..8].to_vec();
    tail.materials = vec![String::new(); tail.layers.len()];
    tail.top = mm(-0.35);
    board.stack_regions.push(tail);
    let via = |x: f64| Via {
        position: Point::from_mm(x, 0.0),
        diameter: mm(0.8),
        drill: mm(0.4),
        span: LayerSpan::THROUGH,
        net: None,
        mask: [ViaMask::Covered; 2],
        layer_diameters: Vec::new(),
        protection: ViaProtection::default(),
        component: None,
        id: None,
    };
    let pad = |x: f64| Pad {
        position: Point::from_mm(x, 0.0),
        shape: PadShape::Circle,
        size: Size::new(mm(1.2), mm(1.2)),
        kind: PadKind::ThroughHole,
        mask: [true; 2],
        drill: Some(Drill {
            diameter: mm(0.6),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    };
    board.vias = vec![via(-5.0), via(5.0), via(12.0)];
    board.pads = vec![pad(-7.0), pad(7.0), pad(13.5)];
    let scene = build_scene(&board, &SceneOptions::default());
    let near = |(lo, hi): (f32, f32), want: (f32, f32)| {
        (lo - want.0).abs() < 1e-4 && (hi - want.1).abs() < 1e-4
    };
    // Rigid section: through the whole board.
    assert!(!covers_at(&scene, "board_faces", -5.0));
    let rigid = shaft_at(&scene, "via_barrels", -5.0).expect("rigid barrel");
    assert!(near(rigid, (-0.5, 0.5)), "{rigid:?}");
    // Flexible section (In1 and Bottom): drilled between those foils.
    for name in ["board_faces", "inner_copper_1", "copper_bottom"] {
        assert!(!covers_at(&scene, name, 5.0), "{name} covers the flex via");
    }
    assert!(covers_at(&scene, "inner_copper_1", 5.35), "flex via land");
    let flex = shaft_at(&scene, "via_barrels", 5.0).expect("flex barrel");
    assert!(near(flex, (-0.5, -0.3)), "{flex:?}");
    // Single-foil section: the via and the pad go through the film and are plated from the
    // foil to the laminate's top face.
    for x in [12.0, 13.5] {
        assert!(!covers_at(&scene, "board_faces", x), "laminate at {x}");
        assert!(!covers_at(&scene, "copper_bottom", x), "copper at {x}");
    }
    let tail_via = shaft_at(&scene, "via_barrels", 12.0).expect("tail barrel");
    assert!(near(tail_via, (-0.5, -0.35)), "{tail_via:?}");
    let tail_pad = shaft_at(&scene, "hole_plating", 13.5).expect("tail plating");
    assert!(near(tail_pad, (-0.5, -0.35)), "{tail_pad:?}");
}

#[test]
fn structural_films_set_uniform_board_thickness_and_inner_foil_depth() {
    let mut board = sample();
    board.stack_regions.clear();
    board.thickness = mm(1.3);
    for (index, material, thickness) in [
        (6, StackMaterial::Stiffener, 0.1),
        (4, StackMaterial::Adhesive, 0.2),
    ] {
        board.stackup.insert(
            index,
            StackEntry {
                material,
                thickness: mm(thickness),
                ..StackEntry::default()
            },
        );
    }
    let scene = build_scene(&board, &SceneOptions::default());
    // The 1.3 mm stack includes two 0.05 mm outer foils. Above the
    // inner foil lie 0.2 mm of adhesive and 0.75 mm of dielectric.
    let (lo, hi) = shaft_at(&scene, "inner_copper_1", -9.0).unwrap();
    assert!((hi + 0.375).abs() < 1e-5 && (lo + 0.375).abs() < 1e-5);
    let (lo, hi) = shaft_at(&scene, "board_faces", -10.0).unwrap();
    assert!((lo + 0.6).abs() < 1e-5 && (hi - 0.6).abs() < 1e-5);
}

#[test]
fn blind_drills_do_not_become_through_holes_when_a_foil_ends_at_a_step() {
    use ecad_model::board::{Drill, Hole};
    use ecad_model::layer::LayerSpan;
    let mut board = sample();
    let blind = LayerSpan {
        from: Layer::TOP_COPPER,
        to: Layer::Copper(1),
    };
    for (x, span) in [(-5.0, blind), (5.0, blind), (8.0, LayerSpan::THROUGH)] {
        board.holes.push(Hole {
            position: Point::from_mm(x, 0.0),
            drill: Drill {
                diameter: mm(0.6),
                plated: true,
                ..Drill::default()
            },
            span: Some(span),
            ..Hole::default()
        });
    }
    let scene = build_scene(&board, &SceneOptions::default());
    // The blind span crosses two rigid foils but just one on the tail.
    assert!(shaft_at(&scene, "hole_plating", -5.0).is_some());
    assert!(shaft_at(&scene, "hole_plating", 5.0).is_none());
    assert!(shaft_at(&scene, "hole_plating", 8.0).is_some());
    for mesh in ["board_faces", "inner_copper_1", "copper_bottom"] {
        assert!(covers_at(&scene, mesh, 5.0), "spurious hole in {mesh}");
        assert!(!covers_at(&scene, mesh, 8.0), "missing drill in {mesh}");
    }
}

#[test]
fn a_flex_only_region_still_clips_the_primary_top_foil() {
    let mut board = sample();
    board.stack_regions.remove(0);
    let drawing = board_drawing(&board, &BoardOptions::default());
    let top = drawing.layer("top_copper").unwrap().bounds();
    assert!(top.min[0] < -8.9 && top.max[0].abs() < 0.001, "{top:?}");
    let scene = build_scene(&board, &SceneOptions::default());
    assert!(covers_at(&scene, "copper_top", -5.0));
    assert!(!covers_at(&scene, "copper_top", 5.0));
}

/// S6-6: a through hole pierces every structural layer of its section, also a stiffener or
/// a film above the section's top foil, not only the laminate between its outer foils.
#[test]
fn a_through_hole_pierces_a_stiffener_above_the_top_foil() {
    use StackMaterial::{Copper, Dielectric, Stiffener};
    use ecad_model::board::{Drill, Hole};
    let row = |material, layer: Option<Layer>, thickness| StackEntry {
        layer,
        material,
        name: layer.map(Layer::key).unwrap_or_default(),
        color: None,
        thickness: mm(thickness),
        ..Default::default()
    };
    for cover in [Stiffener, Dielectric] {
        let layers = vec![
            row(cover, None, 0.2),
            row(Copper, Some(Layer::TOP_COPPER), 0.05),
            row(Dielectric, None, 0.1),
            row(Copper, Some(Layer::BOTTOM_COPPER), 0.05),
        ];
        let outline = Contour::rect(Point::from_mm(-10.0, -5.0), Point::from_mm(10.0, 5.0));
        let board = Board {
            thickness: mm(0.4),
            copper_layer_count: 2,
            outlines: vec![outline.clone()],
            stack_regions: vec![StackRegion {
                name: String::new(),
                stack_name: String::new(),
                is_flex: true,
                polygon: Polygon::simple(outline),
                materials: vec![String::new(); layers.len()],
                layers: layers.clone(),
                top: mm(0.2),
                bottom: mm(-0.2),
            }],
            stackup: layers,
            holes: vec![Hole {
                position: Point::from_mm(0.0, 0.0),
                drill: Drill {
                    diameter: mm(1.0),
                    ..Drill::default()
                },
                ..Hole::default()
            }],
            ..Board::default()
        };
        let scene = build_scene(&board, &SceneOptions::default());
        assert!(covers_at(&scene, "board_faces", 2.0), "{cover:?}: no body");
        assert!(
            !covers_at(&scene, "board_faces", 0.0),
            "{cover:?}: the hole is closed"
        );
        // The body reaches the top of the cover, and the hole goes through all of it.
        let top = scene
            .meshes
            .iter()
            .filter(|m| m.name == "board_faces")
            .flat_map(|m| m.positions.iter())
            .map(|p| p[2])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((top - 0.2).abs() < 1e-4, "{cover:?}: {top}");
    }
}
