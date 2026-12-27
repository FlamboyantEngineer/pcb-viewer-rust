//! Where inner foils sit when the stack-up is only partly usable.

use ecad_model::board::{Board, Graphic};
use ecad_model::geometry::{Contour, Point, Shape, Stroke, mm};
use ecad_model::layer::{Layer, StackEntry, StackMaterial};
use pcb_scene3d::{Scene, SceneOptions, build_scene};

fn z(scene: &Scene, name: &str) -> f32 {
    let mesh = scene.meshes.iter().find(|m| m.name == name).expect(name);
    let (lo, hi) = mesh.bounds().expect(name);
    assert!((hi[2] - lo[2]).abs() < 1e-6, "{name} is not flat");
    lo[2]
}

/// S4-7: copper rows with no dielectric thickness give no body (the board thickness does),
/// so they must not place the inner foils either: those are spaced evenly through the body
/// instead of piling up under the top face.
#[test]
fn copper_rows_without_dielectric_thickness_space_inner_foils_evenly() {
    use StackMaterial::{Copper, Dielectric};
    let row = |material, layer: Option<Layer>, t: f64| StackEntry {
        layer,
        material,
        thickness: mm(t),
        name: String::new(),
        color: None,
        dielectric_constant: None,
        loss_tangent: None,
        ..StackEntry::default()
    };
    let copper = |l| row(Copper, Some(l), 0.035);
    let layers = [
        Layer::TOP_COPPER,
        Layer::Copper(1),
        Layer::Copper(2),
        Layer::BOTTOM_COPPER,
    ];
    let without_rows = layers.map(copper).to_vec();
    let zero_rows = vec![
        copper(layers[0]),
        row(Dielectric, None, 0.0),
        copper(layers[1]),
        row(Dielectric, None, 0.0),
        copper(layers[2]),
        row(Dielectric, None, 0.0),
        copper(layers[3]),
    ];
    for stackup in [without_rows, zero_rows] {
        let b = Board {
            thickness: mm(1.6),
            copper_layer_count: 4,
            stackup,
            outlines: vec![Contour::rect(
                Point::from_mm(-10.0, -10.0),
                Point::from_mm(10.0, 10.0),
            )],
            graphics: layers
                .map(|layer| Graphic {
                    layer,
                    shape: Shape::Rect {
                        min: Point::from_mm(-5.0, -5.0),
                        max: Point::from_mm(5.0, 5.0),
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
                .to_vec(),
            ..Board::default()
        };
        let scene = build_scene(&b, &SceneOptions::default());
        // Body: 1.6 less 2 × (0.035 copper + 0.025 mask) = 1.48 mm, laminate faces ±0.74.
        let third = 1.48 / 3.0;
        let inner = [z(&scene, "inner_copper_1"), z(&scene, "inner_copper_2")];
        for (got, want) in inner.into_iter().zip([0.74 - third, 0.74 - 2.0 * third]) {
            assert!((f64::from(got) - want).abs() < 1e-4, "{inner:?}");
        }
    }
}
