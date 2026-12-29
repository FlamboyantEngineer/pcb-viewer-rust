//! Writes scenes as GLB and reads the JSON and buffers back.

use ecad_model::board::{Board, Component, Model3d, ModelFormat, ModelSet, ModelSource, Pad};
use ecad_model::geometry::{Color, Contour, Point, Size, mm};
use ecad_model::layer::Side;
use pcb_scene3d::glb::{GlbWriter, write_glb, write_model};
use pcb_scene3d::loaders::{LoadedModel, ModelError, NoModels, read_bytes};
use pcb_scene3d::{Material, SceneOptions, build_scene};
use serde_json::Value;

/// A board with a resistor drawn as a placeholder over its pad and a part with an extruded body.
fn board() -> Board {
    let extruded = Model3d {
        source: ModelSource::Extruded {
            outline: Contour::rect(Point::from_mm(14.0, 4.0), Point::from_mm(16.0, 6.0)),
            standoff: 0,
            height: mm(2.0),
            color: None,
        },
        format: ModelFormat::Extruded,
        ..Model3d::from_path("")
    };
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
        components: vec![
            Component {
                designator: "R1".into(),
                value: "10k".into(),
                position: Point::from_mm(5.0, 5.0),
                ..Component::default()
            },
            Component {
                designator: "J1".into(),
                position: Point::from_mm(15.0, 5.0),
                side: Side::Bottom,
                models: vec![extruded],
                ..Component::default()
            },
        ],
        pads: vec![Pad {
            component: Some(0),
            position: Point::from_mm(5.0, 5.0),
            size: Size::new(mm(0.8), mm(0.9)),
            ..Pad::default()
        }],
        ..Board::default()
    }
}

/// The JSON chunk of a GLB, and what follows it.
fn parts(glb: &[u8]) -> (Value, &[u8]) {
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    assert_eq!(&glb[16..20], b"JSON");
    let doc = serde_json::from_slice(&glb[20..20 + len]).unwrap();
    (doc, &glb[20 + len..])
}

#[test]
fn writes_valid_glb() {
    let b = board();
    let scene = build_scene(&b, &SceneOptions::default());
    let glb = write_glb(&scene, &b, &mut NoModels).bytes;
    assert_eq!(&glb[0..4], b"glTF");
    let total = u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize;
    assert_eq!(total, glb.len());
    let (doc, bin) = parts(&glb);
    let bin_len = u32::from_le_bytes(bin[..4].try_into().unwrap());
    assert_eq!(doc["buffers"][0]["byteLength"], bin_len);
    let nodes = doc["nodes"].as_array().unwrap();
    let root = &nodes[doc["scenes"][0]["nodes"][0].as_u64().unwrap() as usize];
    assert_eq!(root["scale"], serde_json::json!([0.001, 0.001, 0.001]));
    assert_eq!(root["extras"]["units"], "m");
    assert_eq!(root["extras"]["thickness_mm"], 1.6);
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
fn an_empty_scene_is_a_valid_glb() {
    fn no_empty_arrays(v: &Value) {
        match v {
            Value::Array(a) => {
                assert!(!a.is_empty(), "empty array in the scene JSON");
                a.iter().for_each(no_empty_arrays);
            }
            Value::Object(o) => o.values().for_each(no_empty_arrays),
            _ => {}
        }
    }
    let glb = write_glb(
        &pcb_scene3d::Scene::default(),
        &Board::default(),
        &mut NoModels,
    )
    .bytes;
    let total = u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize;
    assert_eq!(total, glb.len());
    let (doc, bin) = parts(&glb);
    assert!(bin.is_empty(), "no BIN chunk without data");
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
        fn try_load(&mut self, _: &Model3d) -> Result<LoadedModel, ModelError> {
            pcb_scene3d::loaders::parse_stl(
                b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n                                        ",
                1.0,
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
    let glb = write_glb(&scene, &b, &mut One).bytes;
    let (doc, _) = parts(&glb);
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
fn a_translucent_body_gets_a_blended_material() {
    let mut b = board();
    let mut body = b.components[1].models[0].clone();
    body.opacity = 0.5;
    b.components[1].models.push(body.clone());
    if let ModelSource::Extruded { color, .. } = &mut body.source {
        *color = Some(Color::rgba(10, 20, 30, 102));
    }
    b.components[1].models.push(body);
    let scene = build_scene(&b, &SceneOptions::default());
    let glb = write_glb(&scene, &b, &mut NoModels).bytes;
    let (doc, _) = parts(&glb);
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
    let glb = write_glb(&scene, &Board::default(), &mut NoModels).bytes;
    let (doc, _) = parts(&glb);
    assert_eq!(doc["meshes"].as_array().unwrap().len(), 1);
    let p = &doc["meshes"][0]["primitives"][0];
    assert!(p.get("material").is_none());
    assert!(p["attributes"].get("NORMAL").is_none());
    assert_eq!(doc["accessors"].as_array().unwrap().len(), 2);
}

/// A material value that is not finite would be written as `null`, which is not valid glTF.
#[test]
fn crafted_materials_do_not_put_null_into_the_json() {
    struct Crafted(&'static str);
    impl pcb_scene3d::loaders::ModelLoader for Crafted {
        fn try_load(&mut self, _: &Model3d) -> Result<LoadedModel, ModelError> {
            let text = format!(
                "#VRML V2.0 utf8
                Shape {{ appearance Appearance {{ material Material {{ {} }} }}
                  geometry IndexedFaceSet {{ coord Coordinate {{ point [0 0 0, 1 0 0, 0 1 0] }}
                    coordIndex [0,1,2,-1] }} }}",
                self.0
            );
            read_bytes(text.as_bytes(), ModelFormat::Wrl)
        }
    }
    let mut b = board();
    b.components[0].models = vec![Model3d::from_path("m.wrl")];
    for field in ["transparency +nan", "shininess -nan"] {
        let scene = build_scene(&b, &SceneOptions::default());
        let glb = write_glb(&scene, &b, &mut Crafted(field)).bytes;
        let (doc, _) = parts(&glb);
        assert!(doc.to_string().contains("vrml0"), "{field}: not loaded");
        assert!(!doc.to_string().contains("null"), "{field}: {doc}");
    }
}

/// PV-SCN-4.5: a part shows its models of the chosen set, and those for rendering without others.
#[test]
fn the_scene_places_the_models_of_the_chosen_set() {
    let part = |shown: &str, detailed: &[&str]| Component {
        models: vec![Model3d::from_path(shown)],
        analysis_models: detailed.iter().map(|p| Model3d::from_path(p)).collect(),
        ..Component::default()
    };
    let b = Board {
        components: vec![
            part("a.step", &["body.step", "die.step"]),
            part("b.step", &[]),
        ],
        ..Board::default()
    };
    let shown = |models: ModelSet| {
        let options = SceneOptions {
            models,
            ..SceneOptions::default()
        };
        let mut scene = build_scene(&b, &options);
        scene.repeated_models_first(&b);
        let mut files = Files(Vec::new());
        write_glb(&scene, &b, &mut files);
        files.0
    };
    let default = SceneOptions::default().models;
    assert_eq!(shown(default), ["a.step", "b.step"]);
    assert_eq!(
        shown(ModelSet::Analysis),
        ["body.step", "die.step", "b.step"]
    );
}

/// Notes the files a scene asks for.
struct Files(Vec<String>);

impl pcb_scene3d::loaders::ModelLoader for Files {
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        if let ModelSource::Path { path } = &model.source {
            self.0.push(path.clone());
        }
        Err(ModelError::NotFound)
    }
}

/// PV-SCN-5.6
#[test]
fn a_glb_names_the_models_it_lacks() {
    let mut board = board();
    let lost = Model3d::from_path("lost.wrl");
    board.components[1].models.extend([lost.clone(), lost]);
    let glb = write_glb(
        &build_scene(&board, &SceneOptions::default()),
        &board,
        &mut NoModels,
    );
    let failed: Vec<_> = glb
        .failed
        .iter()
        .map(|f| (f.component, &*f.path, f.error))
        .collect();
    assert_eq!(failed, [(1, "lost.wrl", ModelError::Unknown); 2]);
    // The body beside them is there.
    let (doc, _) = parts(&glb.bytes);
    let nodes = doc["nodes"].as_array().unwrap();
    let part = nodes.iter().find(|n| n["name"] == "J1").unwrap();
    assert_eq!(part["children"].as_array().map(Vec::len), Some(1));

    let whole = write_glb(
        &build_scene(&self::board(), &SceneOptions::default()),
        &self::board(),
        &mut NoModels,
    );
    assert_eq!(whole.failed, []);
}

/// PV-SCN-5.7
#[test]
fn one_model_file_is_a_glb() {
    let stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
    let model = read_bytes(stl, ModelFormat::Stl).unwrap();
    let glb = write_model(&model, "part");
    let (doc, _) = parts(&glb);
    let nodes = doc["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 2, "the model below the root");
    assert_eq!(
        (&nodes[0]["name"], &nodes[0]["mesh"]),
        (&"part".into(), &0.into())
    );
    assert_eq!(
        doc["accessors"][0]["max"],
        serde_json::json!([1.0, 1.0, 0.0])
    );
    let (empty, _) = parts(&write_model(&LoadedModel::default(), "none"));
    assert_eq!(
        (empty["nodes"].as_array().map(Vec::len), empty.get("meshes")),
        (Some(1), None)
    );
}

/// PV-SCN-5.8
#[test]
fn geometry_used_twice_is_stored_once() {
    let corners = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    let mut glb = GlbWriter::new();
    let face = glb
        .geometry(&corners, &[[0.0, 0.0, 1.0]; 3], &[0, 1, 2])
        .unwrap();
    assert_eq!(glb.geometry(&corners, &[], &[0, 1, 3]), None);
    let color = |c| Material::from_srgb_f32("", c, 0.0, 0.5);
    let (red, blue) = (color([1.0, 0.0, 0.0, 1.0]), color([0.0, 0.0, 1.0, 1.0]));
    let at = |x| pcb_scene3d::math::translate(x, 0.0, 0.0);
    glb.node("a", &[(face, &red)], &at(0.0));
    glb.node("b", &[(face, &red)], &at(5.0));
    glb.node("c", &[(face, &blue)], &at(9.0));
    glb.node("nothing", &[], &at(0.0));
    glb.node("nowhere", &[(face, &red)], &at(f64::NAN));
    let (doc, _) = parts(&glb.finish());
    let count = |key: &str| doc[key].as_array().map(Vec::len);
    assert_eq!(count("nodes"), Some(4));
    assert_eq!((count("meshes"), count("materials")), (Some(2), Some(2)));
    assert_eq!(count("bufferViews"), Some(3));
}

/// PV-SCN-5.8
#[test]
fn models_share_equal_materials() {
    struct Red;
    impl pcb_scene3d::loaders::ModelLoader for Red {
        fn try_load(&mut self, _: &Model3d) -> Result<LoadedModel, ModelError> {
            let text = "#VRML V2.0 utf8
                Shape { appearance Appearance { material Material { diffuseColor 1 0 0 } }
                  geometry IndexedFaceSet { coord Coordinate { point [0 0 0, 1 0 0, 0 1 0] }
                    coordIndex [0,1,2,-1] } }";
            read_bytes(text.as_bytes(), ModelFormat::Wrl)
        }
    }
    let clear = Model3d {
        opacity: 0.5,
        ..Model3d::from_path("b.wrl")
    };
    let mut b = board();
    b.components[0].models = vec![Model3d::from_path("a.wrl")];
    b.components[1].models = vec![Model3d::from_path("b.wrl"), clear];
    let scene = build_scene(&b, &SceneOptions::default());
    let glb = write_glb(&scene, &b, &mut Red).bytes;
    let (doc, _) = parts(&glb);
    let meshes = doc["meshes"].as_array().unwrap().iter();
    let models = meshes.filter(|m| m["name"] == "a.wrl" || m["name"] == "b.wrl");
    let used: Vec<_> = models.map(|m| &m["primitives"][0]["material"]).collect();
    let [a, b, clear] = used[..] else {
        panic!("{used:?}");
    };
    assert_eq!(a, b);
    assert_ne!(a, clear);
    let materials = doc["materials"].as_array().unwrap();
    for (i, material) in materials.iter().enumerate() {
        assert!(!materials[..i].contains(material), "{material} twice");
    }
}
