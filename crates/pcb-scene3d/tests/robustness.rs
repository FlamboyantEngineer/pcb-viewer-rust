//! Hostile input: non-finite and overflowing board values, and crafted model files, must
//! neither panic nor abort, and must not put NaN or infinity into the scene.

use ecad_model::board::{Board, Component, Graphic, Model3d, ModelFormat, ModelSource, Track};
use ecad_model::geometry::{Color, Contour, Point, Shape, Stroke, mm};
use ecad_model::layer::Layer;
use pcb_scene3d::loaders::{NoModels, load_bytes};
use pcb_scene3d::{SceneOptions, build_scene, glb::write_glb};

fn board() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(-10.0, -10.0),
            Point::from_mm(10.0, 10.0),
        )],
        ..Board::default()
    }
}

/// S4-6: a non-finite ellipse rotation, an `i64::MAX` stroke width and non-finite component
/// and model angles, scales and opacity build without panic, with finite frames.
#[test]
fn non_finite_and_overflowing_values_build_a_finite_scene() {
    for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut b = board();
        b.graphics.push(Graphic {
            layer: Layer::TOP_COPPER,
            shape: Shape::Ellipse {
                center: Point::ZERO,
                radius_x: mm(2.0),
                radius_y: mm(1.0),
                rotation: v,
            },
            stroke: Stroke {
                width: mm(0.1),
                ..Stroke::default()
            },
            filled: true,
            component: None,
            net: None,
            clear: false,
            keepout: None,
        });
        b.tracks.push(Track {
            layer: Layer::TOP_COPPER,
            width: i64::MAX,
            shape: Shape::Line {
                start: Point::ZERO,
                end: Point::from_mm(1.0, 0.0),
            },
            net: None,
            component: None,
        });
        let mut loaded = Model3d::from_path("a.wrl");
        loaded.rotation = [v, 0.0, v];
        loaded.scale = [v, 1.0, 1.0];
        loaded.opacity = v;
        let body = Model3d {
            source: ModelSource::Extruded {
                outline: Contour::rect(Point::ZERO, Point::from_mm(1.0, 1.0)),
                standoff: 0,
                height: mm(1.0),
                color: Some(Color::rgb(10, 20, 30)),
            },
            opacity: v,
            ..Model3d::from_path("x")
        };
        b.components.push(Component {
            rotation: v,
            models: vec![loaded, body],
            ..Component::default()
        });
        let scene = build_scene(&b, &SceneOptions::default());
        for c in &scene.components {
            assert!(c.transform.iter().all(|x| x.is_finite()), "{v}: {c:?}");
            for m in &c.models {
                assert!(m.transform.iter().all(|x| x.is_finite()), "{v}: {m:?}");
                assert!((m.opacity - 1.0).abs() < f32::EPSILON, "{v}: {m:?}");
            }
        }
        // A non-finite opacity is opaque on a generated body too.
        let body = scene
            .materials
            .iter()
            .find(|m| m.name.starts_with("body_"))
            .expect("body material");
        assert!((body.color[3] - 1.0).abs() < f32::EPSILON, "{v}: {body:?}");
        for mesh in &scene.meshes {
            assert!(
                mesh.positions.iter().flatten().all(|x| x.is_finite()),
                "{v}: {}",
                mesh.name
            );
        }
        let glb = write_glb(&scene, &b, &mut NoModels);
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let json = std::str::from_utf8(&glb[20..20 + json_len]).unwrap();
        assert!(!json.contains("null"), "{v}: {json}");
    }
}

/// S4-6: a model coordinate beyond `f32` would give infinite bounds; it is not loaded.
#[test]
fn a_model_with_coordinates_beyond_f32_is_not_loaded() {
    let stl = |x: &str| {
        format!(
            "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {x} 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n"
        )
    };
    assert!(load_bytes(stl("1").as_bytes(), ModelFormat::Stl).is_some());
    assert!(load_bytes(stl("1.0E300").as_bytes(), ModelFormat::Stl).is_none());
}
