//! VRML corner cases: line ends, materials and hostile input.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use pcb_scene3d::loaders::{LoadedModel, ModelError};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::vrml;

fn parse(text: &str) -> Result<LoadedModel, ModelError> {
    vrml::read(text.as_bytes(), vrml::UNIT_MM)
}

fn triangles(m: &LoadedModel) -> usize {
    m.meshes.iter().map(Mesh::triangle_count).sum()
}

/// Parses VRML on another thread and fails when that takes longer than `seconds`.
fn vrml_within(seconds: u64, what: &str, text: String) -> Result<LoadedModel, ModelError> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let start = Instant::now();
        let model = parse(&text);
        let _ = send.send((model, start.elapsed()));
    });
    let (model, time) = receive
        .recv_timeout(Duration::from_secs(seconds))
        .unwrap_or_else(|_| panic!("{what}: still reading after {seconds} s"));
    println!("{what}: {time:?}");
    model
}

fn face_set(fields: &str, points: &str, index: &str) -> String {
    format!(
        "#VRML V2.0 utf8\nDEF a Shape {{ geometry IndexedFaceSet {{ {fields} \
         coord Coordinate {{ point [{points}] }} coordIndex [{index}] }} }}\n"
    )
}

/// SM8-19: a comment ends at any of the line ends VRML names.
#[test]
fn vrml_reads_with_any_line_end() {
    let text = face_set("", "0 0 0, 1 0 0, 0 1 0", "0 1 2 -1");
    for end in ["\n", "\r\n", "\r"] {
        let model = parse(&text.replace('\n', end)).unwrap();
        assert_eq!(triangles(&model), 1, "{end:?}");
    }
}

/// SM8-20: one colour with two values of `shininess` is two materials, in either order.
#[test]
fn vrml_materials_that_differ_in_shininess_stay_apart() {
    let shape = |shininess: f64| {
        format!(
            "Shape {{ appearance Appearance {{ material Material {{ diffuseColor .5 .5 .5 \
             shininess {shininess} }} }} geometry IndexedFaceSet {{ coord Coordinate {{ point \
             [0 0 0, 1 0 0, 0 1 0] }} coordIndex [0 1 2 -1] }} }}\n"
        )
    };
    for order in [[0.0, 0.8], [0.8, 0.0]] {
        let text = format!(
            "#VRML V2.0 utf8\n{}{}{}",
            shape(order[0]),
            shape(order[1]),
            shape(order[0])
        );
        let model = parse(&text).unwrap();
        let roughness: Vec<f32> = model.materials.iter().map(|m| m.roughness).collect();
        assert_eq!(roughness.len(), 2, "{roughness:?}");
        for (got, shininess) in roughness.iter().zip(order) {
            let want = 1.0 - shininess as f32;
            assert!((got - want).abs() < 1e-6, "{roughness:?}");
        }
        assert_eq!(model.meshes[0].triangle_count(), 2);
    }
}

/// A cone of `n` faces around one hub, `rise` high.
fn hub(n: usize, rise: f64) -> String {
    let mut points = format!("0 0 {rise}");
    let mut index = String::new();
    for i in 0..n {
        let a = i as f64 / n as f64 * std::f64::consts::TAU;
        write!(points, ", {:.5} {:.5} 0", a.cos(), a.sin()).unwrap();
        write!(index, "0,{},{},-1,", i + 1, (i + 1) % n + 1).unwrap();
    }
    face_set("creaseAngle 0.5", &points, &index)
}

/// SM8-14: smoothing costs the square of the faces at a point; past the budget the shape is
/// drawn flat instead of holding the reader for minutes.
#[test]
fn smoothing_many_faces_at_one_point_is_bounded() {
    // An ordinary hub is smoothed: its normal at the hub is the axis, on every face.
    let model = vrml_within(20, "hub of 100", hub(100, 0.2)).unwrap();
    let mesh = &model.meshes[0];
    let at_hub = |mesh: &Mesh| -> Vec<f32> {
        let pairs = mesh.positions.iter().zip(&mesh.normals);
        pairs
            .filter(|(p, _)| p[0].abs() < 1e-6 && p[1].abs() < 1e-6)
            .map(|(_, n)| n[2])
            .collect()
    };
    let up = at_hub(mesh);
    assert_eq!(up.len(), 100);
    assert!(up.iter().all(|z| *z > 0.999), "{up:?}");
    let large = vrml_within(30, "hub of 32000", hub(32_000, 0.2)).unwrap();
    assert_eq!(triangles(&large), 32_000);
    let up = at_hub(&large.meshes[0]);
    assert!(up.iter().all(|z| *z < 0.99), "flat faces lean");
}

/// SM8-14: faces that name one point three times are no faces, however often they are reused.
#[test]
fn faces_of_one_point_cost_nothing() {
    let mut text = face_set("creaseAngle 1", "0 0 0", &"0 0 0 -1 ".repeat(4_000));
    text.push_str(&"USE a\n".repeat(19));
    assert_eq!(vrml_within(20, "one point", text), Err(ModelError::Empty));
    // The faces around them keep their numbers and are still drawn.
    let text = face_set("", "0 0 0, 1 0 0, 0 1 0", "0 0 0 -1 0 1 0 1 -1 0 1 2 -1");
    assert_eq!(triangles(&parse(&text).unwrap()), 1);
}

/// SM8-14: one tangled face of many corners ends in time.
#[test]
fn a_face_with_very_many_corners_is_bounded() {
    let mut points = String::new();
    let mut index = String::new();
    let mut state = 12_345_u64;
    let mut random = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 40) as f64 / 16_777_216.0
    };
    for i in 0..80_000 {
        write!(points, "{:.4} {:.4} 0,", random(), random()).unwrap();
        write!(index, "{i} ").unwrap();
    }
    let model = vrml_within(30, "80000 corners", face_set("", &points, &index)).unwrap();
    assert_eq!(triangles(&model), 79_998);
}
