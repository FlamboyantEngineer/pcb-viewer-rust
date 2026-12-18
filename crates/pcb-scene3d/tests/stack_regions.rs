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
            .any(|m| m.layer_id() == "bottom_copper" && extends_onto_tail(m))
    );
    assert!(scene.meshes.iter().any(|m| m.layer_id() == "inner_copper_1"
        && extends_onto_tail(m)
        && m.normals.iter().any(|normal| normal[2] < -0.99)));
    assert!(scene.meshes.iter().any(|m| m.layer_id() == "inner_copper_1"
        && extends_onto_tail(m)
        && m.normals.iter().any(|normal| normal[2].abs() < 0.01)));
}
