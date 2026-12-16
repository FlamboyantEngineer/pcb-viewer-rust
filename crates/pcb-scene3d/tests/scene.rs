//! Builds a scene for a small hand-made board and checks the GLB it writes.

use ecad_model::board::{
    Board, Component, Drill, Model3d, ModelFormat, ModelSource, Pad, PadKind, PadShape, Track,
};
use ecad_model::geometry::{Contour, Point, Point3, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene, glb::write_glb, math};

fn board() -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::from_mm(0.0, 0.0),
            Point::from_mm(20.0, 10.0),
        )],
        ..Board::default()
    };
    b.components.push(Component {
        designator: "R1".into(),
        value: "10k".into(),
        footprint: "R_0603".into(),
        position: Point::from_mm(5.0, 5.0),
        ..Component::default()
    });
    b.components.push(Component {
        designator: "J1".into(),
        position: Point::from_mm(15.0, 5.0),
        rotation: 90.0,
        side: Side::Bottom,
        models: vec![Model3d {
            source: ModelSource::Extruded {
                outline: Contour::rect(Point::from_mm(14.0, 4.0), Point::from_mm(16.0, 6.0)),
                standoff: 0,
                height: mm(2.0),
                color: None,
            },
            format: ModelFormat::Extruded,
            offset: Point3::default(),
            rotation: [0.0; 3],
            scale: [1.0; 3],
            opacity: 1.0,
            visible: true,
        }],
        ..Component::default()
    });
    for (i, x) in [4.2, 5.8].into_iter().enumerate() {
        b.pads.push(Pad {
            component: Some(0),
            number: (i + 1).to_string(),
            position: Point::from_mm(x, 5.0),
            shape: PadShape::RoundRect {
                corner_radius: mm(0.1),
            },
            size: Size::new(mm(0.8), mm(0.9)),
            copper: LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::TOP_COPPER,
            },
            mask: [true, false],
            ..Pad::default()
        });
    }
    b.pads.push(Pad {
        component: Some(1),
        number: "1".into(),
        kind: PadKind::ThroughHole,
        position: Point::from_mm(15.0, 5.0),
        shape: PadShape::Circle,
        size: Size::new(mm(1.7), mm(1.7)),
        mask: [true, true],
        drill: Some(Drill {
            diameter: mm(1.0),
            plated: true,
            ..Drill::default()
        }),
        ..Pad::default()
    });
    b.tracks.push(Track {
        layer: Layer::TOP_COPPER,
        width: mm(0.25),
        shape: Shape::Line {
            start: Point::from_mm(5.8, 5.0),
            end: Point::from_mm(15.0, 5.0),
        },
        net: None,
        component: None,
    });
    b
}

#[test]
fn builds_board_meshes_and_component_frames() {
    let b = board();
    let scene = build_scene(&b, &SceneOptions::default());
    assert!((scene.thickness - 1.6).abs() < 1e-9);
    assert_eq!(scene.origin, Point::from_mm(10.0, 5.0));
    let names: Vec<&str> = scene.meshes.iter().map(|m| m.name.as_str()).collect();
    for want in [
        "board_faces",
        "board_edges",
        "copper_top",
        "finish_top",
        "finish_bottom",
        "hole_plating",
    ] {
        assert!(names.contains(&want), "missing {want} in {names:?}");
    }
    let faces = &scene.meshes[0];
    let (lo, hi) = faces.bounds().unwrap();
    assert!((lo[0] + 10.0).abs() < 1e-4 && (hi[0] - 10.0).abs() < 1e-4);
    assert!((hi[2] - 0.8).abs() < 1e-4 && (lo[2] + 0.8).abs() < 1e-4);

    // R1 gets a placeholder over its pads; J1's extruded body hangs below the board.
    let r1 = &scene.components[0];
    assert!(r1.models.is_empty() && r1.placeholder.is_some());
    let j1 = &scene.components[1];
    let body = j1.models[0].generated.as_ref().unwrap();
    let mut body = body.clone();
    body.transform(&j1.transform);
    let (lo, hi) = body.bounds().unwrap();
    assert!(
        (hi[2] + 0.8).abs() < 1e-4,
        "top of body at board bottom: {hi:?}"
    );
    assert!((lo[2] + 2.8).abs() < 1e-4, "body 2 mm below: {lo:?}");
    assert!((lo[0] - 4.0).abs() < 1e-4 && (hi[0] - 6.0).abs() < 1e-4);

    // Bottom frame: local +X maps to board -Y for a 90 degree component (Rz(90) * Ry(180)).
    let p = math::apply(&j1.transform, [1.0, 0.0, 0.0]);
    assert!((p[0] - 5.0).abs() < 1e-9 && (p[1] + 1.0).abs() < 1e-9 && (p[2] + 0.8).abs() < 1e-9);
}

#[test]
fn draws_silkscreen_text() {
    let mut b = board();
    let text = ecad_model::geometry::Text {
        text: "R1".into(),
        position: Point::from_mm(5.0, 7.0),
        rotation: 0.0,
        style: ecad_model::geometry::TextStyle {
            height: mm(1.0),
            ..Default::default()
        },
        visible: true,
    };
    b.texts.push(ecad_model::board::BoardText {
        layer: Layer::Silkscreen(Side::Top),
        text,
        role: ecad_model::board::TextRole::Plain,
        component: Some(0),
        knockout: false,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let silk = scene
        .meshes
        .iter()
        .find(|m| m.name == "silkscreen_top")
        .expect("silkscreen mesh");
    let (lo, hi) = silk.bounds().unwrap();
    // Text sits on the top face, around its anchor (scene origin is the board centre).
    assert!(lo[2] > 0.8 && hi[2] < 0.9);
    assert!(lo[0] > -5.5 && hi[0] < -2.5, "{lo:?} {hi:?}");
    assert!(lo[1] > 1.5 && hi[1] < 3.5, "{lo:?} {hi:?}");
}

#[test]
fn writes_valid_glb() {
    let b = board();
    let scene = build_scene(&b, &SceneOptions::default());
    let glb = write_glb(&scene, &b, &mut NoModels);
    assert_eq!(&glb[0..4], b"glTF");
    let total = u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize;
    assert_eq!(total, glb.len());
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    assert_eq!(&glb[16..20], b"JSON");
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let bin_len = u32::from_le_bytes(glb[20 + json_len..24 + json_len].try_into().unwrap());
    assert_eq!(doc["buffers"][0]["byteLength"], bin_len);
    let nodes = doc["nodes"].as_array().unwrap();
    let r1 = nodes.iter().find(|n| n["name"] == "R1").unwrap();
    assert_eq!(r1["extras"]["value"], "10k");
    assert_eq!(r1["extras"]["side"], "top");
    assert!(nodes.iter().any(|n| n["name"] == "J1"));
    // Every accessor points at a view inside the buffer.
    for a in doc["accessors"].as_array().unwrap() {
        let v = &doc["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
        let end = v["byteOffset"].as_u64().unwrap() + v["byteLength"].as_u64().unwrap();
        assert!(end <= u64::from(bin_len));
    }
}
