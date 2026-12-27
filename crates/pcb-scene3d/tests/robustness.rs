//! Hostile input: non-finite and overflowing board values, and crafted model files, must
//! neither panic nor abort, and must not put NaN or infinity into the scene.

use std::fmt::Write as _;

use ecad_model::board::{Board, Component, Graphic, Model3d, ModelFormat, ModelSource, Track};
use ecad_model::geometry::{Color, Contour, Point, Shape, Stroke, mm};
use ecad_model::layer::Layer;
use pcb_scene3d::loaders::read_bytes;
use pcb_scene3d::{SceneOptions, build_scene};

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
            id: None,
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
            id: None,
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
        #[cfg(feature = "glb")]
        {
            use pcb_scene3d::{glb::write_glb, loaders::NoModels};
            let glb = write_glb(&scene, &b, &mut NoModels).bytes;
            let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
            let json = std::str::from_utf8(&glb[20..20 + json_len]).unwrap();
            assert!(!json.contains("null"), "{v}: {json}");
        }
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
    assert!(read_bytes(stl("1").as_bytes(), ModelFormat::Stl).is_ok());
    assert!(read_bytes(stl("1.0E300").as_bytes(), ModelFormat::Stl).is_err());
}

fn vrml_shape() -> &'static str {
    "Shape { geometry IndexedFaceSet { coord Coordinate { point [0 0 0, 1 0 0, 0 1 0] } coordIndex [0 1 2 -1] } }"
}

/// Parses on a thread with the default 2 MiB stack of a spawned thread, as a model loading
/// thread would, so that unbounded recursion fails the test instead of passing on the
/// larger main stack.
fn parse_on_thread(text: String) -> (Option<usize>, std::time::Duration) {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let start = std::time::Instant::now();
            let tris = pcb_scene3d::vrml::read(text.as_bytes(), 2.54).map(|m| {
                m.meshes
                    .iter()
                    .map(pcb_scene3d::mesh::Mesh::triangle_count)
                    .sum()
            });
            (tris.ok(), start.elapsed())
        })
        .unwrap()
        .join()
        .unwrap()
}

/// S4-5: nesting deeper than the reader follows is refused, not a stack overflow; ordinary
/// nesting still reads.
#[test]
fn deeply_nested_vrml_is_refused_without_overflowing_the_stack() {
    let nested = |levels: usize| {
        format!(
            "#VRML V2.0 utf8\n{}{}{}",
            "Group { children [ ".repeat(levels),
            vrml_shape(),
            " ] }".repeat(levels)
        )
    };
    assert_eq!(parse_on_thread(nested(100)).0, Some(1));
    // The shape, face set and coordinate take the last three levels.
    assert_eq!(parse_on_thread(nested(253)).0, Some(1));
    assert_eq!(parse_on_thread(nested(254)).0, None);
    let (tris, time) = parse_on_thread(nested(20_000));
    assert_eq!(tris, None);
    assert!(time.as_secs() < 2, "{time:?}");
    // A chain of definitions nests through `USE` rather than in the text.
    let mut chain = format!("#VRML V2.0 utf8\nDEF a0 {}\n", vrml_shape());
    for i in 1..2_000 {
        writeln!(chain, "DEF a{i} Group {{ children [ USE a{} ] }}", i - 1).unwrap();
    }
    assert_eq!(parse_on_thread(chain).0, None);
}

/// Rebinding a name can leave a long chain owned only by the last definition.
/// Rejecting it must also be safe when the parser releases the graph.
#[test]
fn rejected_vrml_drops_a_long_use_chain_on_a_worker_stack() {
    let mut chain = String::from("#VRML V2.0 utf8\nDEF item Group {}\n");
    chain.push_str(&"DEF item Group { children USE item }\n".repeat(20_000));
    assert_eq!(parse_on_thread(chain).0, None);
}

/// S4-5: `USE` shares a definition, and a model that multiplies a few hundred bytes into
/// millions of triangles is refused quickly instead of exhausting memory.
#[test]
fn a_vrml_use_bomb_is_refused_quickly() {
    let bomb = |levels: usize| {
        let mut s = format!("#VRML V2.0 utf8\nDEF a0 {}\n", vrml_shape());
        for i in 1..=levels {
            write!(s, "DEF a{i} Group {{ children [").unwrap();
            for _ in 0..10 {
                write!(s, " USE a{}", i - 1).unwrap();
            }
            s.push_str(" ] }\n");
        }
        s
    };
    // Modest instancing reads: 1 + 10 + 100 shapes.
    assert_eq!(parse_on_thread(bomb(2)).0, Some(111));
    for levels in [6, 7, 9] {
        let (tris, time) = parse_on_thread(bomb(levels));
        assert_eq!(tris, None, "{levels} levels");
        assert!(time.as_secs() < 2, "{levels} levels: {time:?}");
    }
}

/// S6-7: each visit of a shape transforms all of its points, so they count against the work
/// budget like its face indices: a reused shape with a long, mostly unused point list is
/// refused quickly.
#[test]
fn a_vrml_use_bomb_of_a_shape_with_many_points_is_refused_quickly() {
    let points = "0 0 0, ".repeat(20_000);
    let bomb = |levels: usize| {
        let mut s = format!(
            "#VRML V2.0 utf8\nDEF a0 Shape {{ geometry IndexedFaceSet {{ coord Coordinate \
             {{ point [1 0 0, 0 1 0, {points}] }} coordIndex [0 1 2 -1] }} }}\n"
        );
        for i in 1..=levels {
            write!(s, "DEF a{i} Group {{ children [").unwrap();
            for _ in 0..10 {
                write!(s, " USE a{}", i - 1).unwrap();
            }
            s.push_str(" ] }\n");
        }
        s
    };
    // A few instances still read.
    assert_eq!(parse_on_thread(bomb(1)).0, Some(11));
    for levels in [3, 6] {
        let (tris, time) = parse_on_thread(bomb(levels));
        assert_eq!(tris, None, "{levels} levels");
        assert!(time.as_secs() < 2, "{levels} levels: {time:?}");
    }
}

/// S6-4: a STEP record nested far deeper than any real file is refused, not a stack
/// overflow in the exchange parser, on a model loading thread's stack.
#[cfg(feature = "step")]
#[test]
fn a_deeply_nested_step_record_is_refused_without_overflowing_the_stack() {
    let nested = |levels: usize| {
        format!(
            "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\n\
             FILE_NAME('a','',(''),(''),'','','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\n\
             ENDSEC;\nDATA;\n/* ((((( */\n#1 = FOO('((((', {}1{});\nENDSEC;\nEND-ISO-10303-21;\n",
            "(".repeat(levels),
            ")".repeat(levels)
        )
    };
    let text = nested(20_000);
    let (model, time) = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let start = std::time::Instant::now();
            (
                pcb_scene3d::step::read(text.as_bytes(), 0.01).ok(),
                start.elapsed(),
            )
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(model.is_none(), "{model:?}");
    assert!(time.as_secs() < 2, "{time:?}");
}
