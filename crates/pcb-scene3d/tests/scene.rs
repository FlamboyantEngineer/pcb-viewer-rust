//! Builds a scene for a small hand-made board and checks the GLB it writes.

use ecad_model::board::{
    Board, Component, Drill, Graphic, Model3d, ModelFormat, ModelSource, Pad, PadCopper, PadKind,
    PadShape, Track,
};
use ecad_model::geometry::{Contour, Point, Point3, Polygon, Shape, Size, Stroke, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene, glb::write_glb, math};

/// Laminate face of the 1.6 mm board without a stack-up (default copper 0.035 mm and mask
/// 0.025 mm inside the board thickness, S3-13).
const FACE: f32 = 0.74;
/// Where parts sit: the paste top, 0.04 mm over the outer copper surface (0.775 mm).
const SEAT: f64 = 0.815;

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
            copper: Some(LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::TOP_COPPER,
            }),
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
    assert!((hi[2] - FACE).abs() < 1e-4 && (lo[2] + FACE).abs() < 1e-4);

    // R1 gets a placeholder over its pads; J1's extruded body hangs below the board.
    let r1 = &scene.components[0];
    assert!(r1.models.is_empty() && r1.placeholder.is_some());
    let j1 = &scene.components[1];
    let body = j1.models[0].generated.as_ref().unwrap();
    let mut body = body.clone();
    body.transform(&j1.transform);
    let (lo, hi) = body.bounds().unwrap();
    assert!(
        (f64::from(hi[2]) + SEAT).abs() < 1e-4,
        "top of body on the bottom paste: {hi:?}"
    );
    assert!(
        (f64::from(lo[2]) + SEAT + 2.0).abs() < 1e-4,
        "body 2 mm below: {lo:?}"
    );
    assert!((lo[0] - 4.0).abs() < 1e-4 && (hi[0] - 6.0).abs() < 1e-4);

    // Bottom frame Rz(90)·Rx(180): the footprint flips about its own X axis, so local +X maps
    // to board +Y and local +Y to board +X for a 90 degree component, and Z points down.
    let p = math::apply(&j1.transform, [1.0, 0.0, 0.0]);
    assert!((p[0] - 5.0).abs() < 1e-9 && (p[1] - 1.0).abs() < 1e-9 && (p[2] + SEAT).abs() < 1e-9);
    let p = math::apply(&j1.transform, [0.0, 1.0, 1.0]);
    assert!((p[0] - 6.0).abs() < 1e-9 && p[1].abs() < 1e-9 && (p[2] + SEAT + 1.0).abs() < 1e-9);
    // A proper rotation: no mirrored winding.
    assert!((det3(&j1.transform) - 1.0).abs() < 1e-12);
}

/// Determinant of the rotation part of a column-major 4 × 4 matrix.
fn det3(m: &math::Mat4) -> f64 {
    let a = |r: usize, c: usize| m[c * 4 + r];
    a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1))
        - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0))
}

#[test]
fn bottom_models_keep_their_kicad_world_placement() {
    use math::{mul, rotate_x, rotate_y, rotate_z, scale, translate};
    // A KiCad bottom footprint's model, with the values as the file writes them.
    let (offset, rotation) = ([1.0, 2.0, 3.0], [10.0, 20.0, 30.0]);
    let mut b = board();
    b.components.push(Component {
        designator: "K1".into(),
        position: Point::from_mm(12.0, 3.0),
        rotation: 30.0,
        side: Side::Bottom,
        models: vec![Model3d {
            offset: Point3 {
                x: mm(offset[0]),
                y: mm(offset[1]),
                z: mm(offset[2]),
            },
            rotation,
            scale: [1.0, 2.0, 3.0],
            ..Model3d::from_path("part.step")
        }],
        ..Component::default()
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let k1 = scene
        .components
        .iter()
        .find(|c| c.designator == "K1")
        .unwrap();
    let world = mul(&k1.transform, &k1.models[0].transform);
    // The placement before the bottom frame became Rz·Rx(180): frame Rz·Ry(180), and the
    // reader stored the model with a half turn about Z and the X/Y offset negated.
    let model = |o: [f64; 3], r: [f64; 3]| {
        mul(
            &translate(o[0], o[1], o[2]),
            &mul(
                &mul(&rotate_z(r[2]), &mul(&rotate_y(r[1]), &rotate_x(r[0]))),
                &scale(1.0, 2.0, 3.0),
            ),
        )
    };
    let at = [2.0, -2.0, -SEAT]; // (12, 3) from the scene origin (10, 5), bottom seat
    let old_frame = mul(
        &mul(&translate(at[0], at[1], at[2]), &rotate_z(30.0)),
        &rotate_y(180.0),
    );
    let old = mul(
        &old_frame,
        &model(
            [-offset[0], -offset[1], offset[2]],
            [rotation[0], rotation[1], rotation[2] + 180.0],
        ),
    );
    for (a, e) in world.iter().zip(old) {
        assert!((a - e).abs() < 1e-9, "{world:?} vs {old:?}");
    }
    assert!((det3(&k1.transform) - 1.0).abs() < 1e-12);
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
        frame: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let silk = scene
        .meshes
        .iter()
        .find(|m| m.name == "silkscreen_top")
        .expect("silkscreen mesh");
    let (lo, hi) = silk.bounds().unwrap();
    // Text sits on the top mask (0.8 mm), around its anchor (scene origin is the board centre).
    assert!(lo[2] > 0.8 && hi[2] < 0.81, "{lo:?} {hi:?}");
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
    let root = &nodes[doc["scenes"][0]["nodes"][0].as_u64().unwrap() as usize];
    assert_eq!(root["scale"], serde_json::json!([0.001, 0.001, 0.001]));
    assert_eq!(root["extras"]["units"], "m");
    assert_eq!(root["extras"]["thickness_mm"], 1.6);
    let legacy = pcb_scene3d::glb::write_glb_legacy_mm(&scene, &b, &mut NoModels);
    let len = u32::from_le_bytes(legacy[12..16].try_into().unwrap()) as usize;
    let old: serde_json::Value = serde_json::from_slice(&legacy[20..20 + len]).unwrap();
    let old_root = &old["nodes"][old["scenes"][0]["nodes"][0].as_u64().unwrap() as usize];
    assert!(old_root.get("scale").is_none());
    assert_eq!(old_root["extras"]["units"], "mm");
    assert_eq!(&legacy[20 + len..], &glb[20 + json_len..]);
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

#[test]
fn rotated_bottom_pad_and_stencil_align_in_both_views() {
    let mut b = board();
    let face = PadCopper {
        shape: PadShape::Custom {
            polygons: vec![Polygon {
                outline: Contour::rect(Point::from_mm(-1.0, -0.5), Point::from_mm(1.0, 0.5)),
                holes: vec![Contour::circle(Point::ZERO, mm(0.1))],
            }],
        },
        size: Size::new(mm(2.0), mm(1.0)),
        offset: Point::from_mm(2.0, 1.0),
    };
    let pad = Pad {
        component: Some(1),
        position: Point::from_mm(15.0, 5.0),
        rotation: 90.0,
        layer_overrides: vec![(Layer::BOTTOM_COPPER, face.clone())],
        copper: Some(LayerSpan {
            from: Layer::BOTTOM_COPPER,
            to: Layer::BOTTOM_COPPER,
        }),
        mask: [false, true],
        paste: [false, true],
        ..Default::default()
    };
    // The footprint angle is already included in the absolute pad angle.
    // The local offset (2, 1) becomes (-1, 2) and the hole follows the offset.
    let primitives = ecad_draw::board::pad_prims(&pad, &face, 0);
    let ecad_draw::Prim::Fill { rings } = &primitives[0] else {
        panic!("pad fill")
    };
    assert_eq!(rings.len(), 2);
    let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6;
    assert!(near(rings[0][0], [14.5, 6.0]), "{:?}", rings[0][0]);
    assert!(near(rings[1][0], [14.0, 7.1]), "{:?}", rings[1][0]);
    b.pads = vec![pad];
    b.graphics.push(Graphic {
        layer: Layer::SolderPaste(Side::Top),
        shape: Shape::Polygon(Polygon::simple(Contour::rect(
            Point::from_mm(2.0, 2.0),
            Point::from_mm(3.0, 4.0),
        ))),
        stroke: Stroke::default(),
        filled: true,
        component: Some(0),
        net: None,
        clear: false,
        keepout: None,
    });
    let scene = build_scene(&b, &SceneOptions::default());
    let mesh = |name: &str| scene.meshes.iter().find(|m| m.name == name).unwrap();
    for layer in ["finish_bottom", "paste_bottom"] {
        let (lo, hi) = mesh(layer).bounds().unwrap();
        // The same board coordinates, relative to the (10, 5) scene centre.
        assert_eq!(lo[..2], [3.5, 1.0]);
        assert_eq!(hi[..2], [4.5, 3.0]);
        assert!(hi[2] < -FACE);
    }
    let (lo, hi) = mesh("paste_top").bounds().unwrap();
    assert_eq!(lo[..2], [-8.0, -3.0]);
    assert_eq!(hi[..2], [-7.0, -1.0]);
    assert!(lo[2] > FACE);
}

#[test]
fn face_specific_pad_margins_and_stencil_only_pads() {
    let mut b = board();
    let mut pad = Pad {
        position: Point::from_mm(5.0, 5.0),
        shape: PadShape::Octagon,
        size: Size::new(mm(2.0), mm(1.0)),
        layer_overrides: vec![(
            Layer::BOTTOM_COPPER,
            PadCopper {
                shape: PadShape::RoundRect {
                    corner_radius: mm(0.2),
                },
                offset: Point::from_mm(0.5, 0.0),
                size: Size::new(mm(1.0), mm(1.0)),
            },
        )],
        mask: [true; 2],
        paste: [false, true],
        paste_margin: Some(mm(-0.1)),
        ..Default::default()
    };
    let top = pad.surface_geometry(Side::Top);
    assert_eq!(top.polygons()[0].outline.start, Point::from_mm(-0.75, -0.5));
    let bottom = pad.surface_geometry(Side::Bottom);
    let grown = pad.placed_polygons(&bottom, mm(0.1));
    assert_eq!(grown[0].outline.start, Point::from_mm(5.2, 4.4));
    assert_eq!(
        pad.placed_polygons(&bottom, mm(-0.5)),
        Vec::<Polygon>::new()
    );
    b.pads = vec![pad.clone()];
    pad.copper = Some(LayerSpan {
        from: Layer::BOTTOM_COPPER,
        to: Layer::BOTTOM_COPPER,
    });
    pad.position = Point::from_mm(8.0, 4.0);
    pad.paste = [true, false];
    pad.paste_margin = None;
    b.pads.push(pad);
    let scene = build_scene(&b, &SceneOptions::default());
    let bounds = |name: &str| {
        scene
            .meshes
            .iter()
            .find(|m| m.name == name)
            .unwrap()
            .bounds()
            .unwrap()
    };
    let (lo, hi) = bounds("paste_bottom");
    assert_eq!(lo[..2], [-4.9, -0.4]);
    assert_eq!(hi[..2], [-4.1, 0.4]);
    let (lo, hi) = bounds("paste_top");
    assert_eq!(lo[..2], [-3.0, -1.5]);
    assert_eq!(hi[..2], [-1.0, -0.5]);
}

/// Whether a triangle of `mesh` facing up at height `z` covers the scene point `(x, y)`.
fn covers_up(mesh: &pcb_scene3d::mesh::Mesh, x: f64, y: f64, z: f32) -> bool {
    let inside = |t: [[f32; 3]; 3]| {
        let s = |a: [f32; 3], b: [f32; 3]| {
            (f64::from(b[0]) - f64::from(a[0])) * (y - f64::from(a[1]))
                - (f64::from(b[1]) - f64::from(a[1])) * (x - f64::from(a[0]))
        };
        let (d1, d2, d3) = (s(t[0], t[1]), s(t[1], t[2]), s(t[2], t[0]));
        !((d1 < 0.0 || d2 < 0.0 || d3 < 0.0) && (d1 > 0.0 || d2 > 0.0 || d3 > 0.0))
    };
    mesh.indices.as_chunks::<3>().0.iter().any(|t| {
        let tri = t.map(|i| mesh.positions[i as usize]);
        tri.iter().all(|p| (p[2] - z).abs() < 1e-4) && inside(tri)
    })
}

#[test]
fn a_board_inside_a_panel_frame_cut_out_stays_solid() {
    // Frame 0..100, slot 10..90, board 20..80: the inner board is an island in the cut-out.
    let rect = |a: f64, b: f64| Contour::rect(Point::from_mm(a, a), Point::from_mm(b, b));
    let b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![rect(0.0, 100.0), rect(20.0, 80.0)],
        cutouts: vec![rect(10.0, 90.0)],
        ..Board::default()
    };
    let scene = build_scene(&b, &SceneOptions::default());
    assert_eq!(scene.origin, Point::from_mm(50.0, 50.0));
    let faces = scene
        .meshes
        .iter()
        .find(|m| m.name == "board_faces")
        .unwrap();
    assert!(covers_up(faces, 0.0, 0.0, FACE), "inner board centre");
    assert!(covers_up(faces, -45.0, 0.0, FACE), "frame");
    assert!(!covers_up(faces, -35.0, 0.0, FACE), "slot");
}

#[test]
fn empty_inputs_build_an_empty_scene_and_a_valid_glb() {
    fn no_empty_arrays(v: &serde_json::Value) {
        match v {
            serde_json::Value::Array(a) => {
                assert!(!a.is_empty(), "empty array in the scene JSON");
                a.iter().for_each(no_empty_arrays);
            }
            serde_json::Value::Object(o) => o.values().for_each(no_empty_arrays),
            _ => {}
        }
    }
    // S3-10, CX12: no geometry at all; a part on such a board stays near the origin.
    let scene = build_scene(&Board::default(), &SceneOptions::default());
    assert!(scene.meshes.is_empty() && scene.components.is_empty());
    assert_eq!(scene.origin, Point::ZERO);
    let lone = Board {
        components: vec![Component {
            position: Point::from_mm(3.0, 4.0),
            ..Component::default()
        }],
        ..Board::default()
    };
    let scene = build_scene(&lone, &SceneOptions::default());
    let at = math::apply(&scene.components[0].transform, [0.0; 3]);
    assert!(at.iter().all(|v| v.abs() < 10.0), "{at:?}");

    let glb = write_glb(
        &pcb_scene3d::Scene::default(),
        &Board::default(),
        &mut NoModels,
    );
    let total = u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize;
    assert_eq!(total, glb.len());
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    assert_eq!(glb.len(), 20 + json_len, "no BIN chunk without data");
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    no_empty_arrays(&doc);
    assert!(doc.get("buffers").is_none() && doc.get("meshes").is_none());
    assert_eq!(doc["nodes"].as_array().unwrap().len(), 1);
}

#[test]
fn model_opacity_reaches_the_glb_material() {
    // S3-12: a loaded model with `opacity 0.5` gets a blended material at half alpha; the
    // same file shown opaque elsewhere keeps its own material.
    struct One;
    impl pcb_scene3d::loaders::ModelLoader for One {
        fn load(&mut self, _: &Model3d) -> Option<pcb_scene3d::loaders::LoadedModel> {
            pcb_scene3d::loaders::parse_stl(
                b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n                                        ",
            )
        }
    }
    let mut b = board();
    b.components[0].models = vec![Model3d {
        opacity: 0.5,
        ..Model3d::from_path("m.stl")
    }];
    b.components[1].models = vec![Model3d::from_path("m.stl")];
    let scene = build_scene(&b, &SceneOptions::default());
    let glb = write_glb(&scene, &b, &mut One);
    let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
    let instances: Vec<_> = doc["meshes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|mesh| mesh["name"] == "m.stl")
        .map(|mesh| &mesh["primitives"][0])
        .collect();
    assert_eq!(instances.len(), 2);
    assert_ne!(instances[0]["material"], instances[1]["material"]);
    assert_eq!(instances[0]["attributes"], instances[1]["attributes"]);
    assert_eq!(instances[0]["indices"], instances[1]["indices"]);
    let alphas: Vec<f64> = doc["materials"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["name"] == "stl")
        .map(|m| {
            let a = m["pbrMetallicRoughness"]["baseColorFactor"][3]
                .as_f64()
                .unwrap();
            assert_eq!(a < 1.0, m["alphaMode"] == "BLEND");
            a
        })
        .collect();
    assert_eq!(alphas, [0.5, 1.0]);
}

#[test]
fn extruded_bodies_combine_opacity_with_both_default_and_explicit_colours() {
    let mut b = board();
    let mut body = b.components[1].models[0].clone();
    body.opacity = 0.5;
    b.components[1].models.push(body.clone());
    if let ModelSource::Extruded { color, .. } = &mut body.source {
        *color = Some(ecad_model::geometry::Color::rgba(10, 20, 30, 102));
    }
    b.components[1].models.push(body);
    let scene = build_scene(&b, &SceneOptions::default());
    for (model, alpha) in scene.components[1].models.iter().zip([1.0, 0.5, 0.2]) {
        let mesh = model.generated.as_ref().unwrap();
        assert!((scene.materials[mesh.material].color[3] - alpha).abs() < 1e-6);
    }
    let glb = write_glb(&scene, &b, &mut NoModels);
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
    for alpha in [0.5, 0.2] {
        assert!(doc["materials"].as_array().unwrap().iter().any(|m| {
            m["alphaMode"] == "BLEND"
                && m["pbrMetallicRoughness"]["baseColorFactor"][3]
                    .as_f64()
                    .is_some_and(|v| (v - alpha).abs() < 1e-6)
        }));
    }
}

#[test]
fn glb_omits_unavailable_attributes_and_rejects_invalid_triangles() {
    use pcb_scene3d::{Scene, mesh::Mesh};
    let mut triangle = Mesh::new("triangle", 17);
    triangle.triangle([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
    triangle.normals.clear();
    let mut broken = triangle.clone();
    broken.indices[1] = 3;
    let mut invalid = triangle.clone();
    invalid.positions[2][1] = f32::NAN;
    let scene = Scene {
        meshes: vec![triangle, broken, invalid],
        ..Scene::default()
    };
    let glb = write_glb(&scene, &Board::default(), &mut NoModels);
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    let doc: serde_json::Value = serde_json::from_slice(&glb[20..20 + len]).unwrap();
    assert_eq!(doc["meshes"].as_array().unwrap().len(), 1);
    let p = &doc["meshes"][0]["primitives"][0];
    assert!(p.get("material").is_none());
    assert!(p["attributes"].get("NORMAL").is_none());
    assert_eq!(doc["accessors"].as_array().unwrap().len(), 2);
}

#[test]
fn bodies_of_one_colour_share_one_material() {
    // S3-16: twenty extruded bodies in two colours add two materials, not twenty.
    let mut b = board();
    b.components.clear();
    for i in 0..20 {
        let x = f64::from(i);
        b.components.push(Component {
            designator: format!("U{i}"),
            position: Point::from_mm(x, 5.0),
            models: vec![Model3d {
                source: ModelSource::Extruded {
                    outline: Contour::rect(Point::from_mm(x, 4.0), Point::from_mm(x + 0.5, 6.0)),
                    standoff: 0,
                    height: mm(1.0),
                    color: Some(if i % 2 == 0 {
                        ecad_model::geometry::Color::rgb(10, 10, 10)
                    } else {
                        ecad_model::geometry::Color::rgb(200, 0, 0)
                    }),
                },
                format: ModelFormat::Extruded,
                ..Model3d::from_path("")
            }],
            ..Component::default()
        });
    }
    let plain = build_scene(&board(), &SceneOptions::default())
        .materials
        .len();
    let scene = build_scene(&b, &SceneOptions::default());
    assert_eq!(scene.materials.len(), plain + 2);
}
