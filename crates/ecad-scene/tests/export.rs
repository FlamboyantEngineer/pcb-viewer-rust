//! Finished scenes as files for other programs and as pictures.
#![cfg(all(feature = "glb", feature = "picture"))]

use std::collections::BTreeSet;

use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat, ModelSource};
use ecad_model::geometry::{Color, Contour, Point, mm};
use ecad_scene::assembly::Pose;
use ecad_scene::{InstanceLook, Scene3dData, SceneState};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::picture::{BACKGROUND, PictureError, View};
use pcb_scene3d::{Material, SceneOptions};
use serde_json::{Value, json};

fn document(glb: &[u8]) -> Value {
    let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
    serde_json::from_slice(&glb[20..20 + len]).unwrap()
}

fn block(color: [f32; 4]) -> Scene3dData {
    let body = Mesh::block("block", [0.0; 3], [2.0, 3.0, 4.0]);
    Scene3dData::from_meshes([(body, Material::from_srgb_f32("", color, 0.0, 0.5))])
}

/// A board of 1.6 mm with a red and a blue body on it.
fn board() -> Scene3dData {
    let part = |x: f64, color| Component {
        models: vec![Model3d {
            source: ModelSource::Extruded {
                outline: Contour::rect(Point::from_mm(x - 1.0, -1.0), Point::from_mm(x + 1.0, 1.0)),
                standoff: 0,
                height: mm(2.0),
                color: Some(color),
            },
            format: ModelFormat::Extruded,
            ..Model3d::from_path("")
        }],
        ..Component::default()
    };
    let board = Board {
        thickness: mm(1.6),
        outlines: vec![Contour::rect(
            Point::from_mm(-9.0, -9.0),
            Point::from_mm(9.0, 9.0),
        )],
        components: vec![
            part(-4.0, Color::rgb(220, 20, 20)),
            part(4.0, Color::rgb(20, 20, 220)),
        ],
        ..Board::default()
    };
    Scene3dData::build(&board, &SceneOptions::default(), &mut NoModels)
}

/// PV-V3D-9.1, PV-V3D-9.2
#[test]
fn copies_share_their_vertices_and_what_is_hidden_is_not_in_the_file() {
    let part = block([0.8, 0.1, 0.1, 1.0]);
    let at = |x: f64| Pose::at([x, 0.0, 0.0]).transform().unwrap();
    let mut scene = Scene3dData::assembled([(1, &part, at(0.0)), (2, &part, at(20.0))]).unwrap();
    let doc = document(&scene.to_glb(&SceneState::default()));
    let nodes = doc["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), 3, "two blocks and the root");
    assert_eq!(
        (&nodes[0]["name"], &nodes[0]["mesh"]),
        (&json!("block"), &nodes[1]["mesh"])
    );
    let x = |node: &Value| node["matrix"][12].as_f64();
    assert_eq!((x(&nodes[0]), x(&nodes[1])), (Some(0.0), Some(20.0)));
    assert_eq!(doc["bufferViews"].as_array().map(Vec::len), Some(3));

    // The second one half seen: another material on the same vertices.
    let mut state = SceneState::default();
    state.instances.insert(
        2,
        InstanceLook {
            opacity: 0.5,
            ..InstanceLook::default()
        },
    );
    let doc = document(&scene.to_glb(&state));
    let alpha = &doc["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"][3];
    assert_eq!(
        (alpha, &doc["materials"][1]["alphaMode"]),
        (&json!(0.5), &json!("BLEND"))
    );
    assert_eq!(doc["bufferViews"].as_array().map(Vec::len), Some(3));

    // A board under them, one of whose parts is left out.
    scene.append(&board(), &at(0.0), 3, 0).unwrap();
    let count = |state: &SceneState| {
        document(&scene.to_glb(state))["nodes"]
            .as_array()
            .map_or(0, Vec::len)
    };
    let all = count(&SceneState::default());
    let hidden_components = BTreeSet::from([1]);
    let mut state = SceneState::default();
    state.instances.insert(
        3,
        InstanceLook {
            hidden_components,
            ..InstanceLook::default()
        },
    );
    assert_eq!(count(&state), all - 1);
    state.show_components = false;
    assert_eq!(
        count(&state),
        scene.meshes.iter().filter(|m| !m.is_model()).count() + 1
    );
}

const TOP: View = View {
    turn: 0.0,
    tilt: 0.0,
    board: false,
};

/// PV-V3D-9.3
#[test]
fn a_scene_is_drawn_as_its_state_shows_it() {
    let scene = board();
    let draw = |state: &SceneState, view| scene.picture(state, &[view], 60, BACKGROUND);
    let has = |state: &SceneState, view, is: fn(&[u8; 4]) -> bool| {
        let picture = draw(state, view).unwrap();
        picture.rgba.as_chunks::<4>().0.iter().any(is)
    };
    let red = |p: &[u8; 4]| p[0] > 100 && p[1] < 80 && p[2] < 80;
    let blue = |p: &[u8; 4]| p[2] > 100 && p[0] < 80 && p[1] < 80;
    let all = SceneState::default();
    assert!(has(&all, TOP, red) && has(&all, TOP, blue));
    let hidden_components = BTreeSet::from([1]);
    let mut state = SceneState::default();
    state.instances.insert(
        0,
        InstanceLook {
            hidden_components,
            ..InstanceLook::default()
        },
    );
    assert!(has(&state, TOP, red) && !has(&state, TOP, blue));
    let corner = |view| draw(&all, view).unwrap().rgba[..4] == BACKGROUND;
    assert!(
        corner(TOP) && !corner(View { board: true, ..TOP }),
        "the board is around the parts"
    );

    // Nothing but the board: it fills the picture. And nothing at all.
    state.show_components = false;
    assert_ne!(
        draw(&state, TOP).unwrap().rgba[(30 * 60 + 30) * 4..][..4],
        BACKGROUND
    );
    state.layers.set_all(false);
    assert_eq!(draw(&state, TOP), Err(PictureError::NoModel(None)));
}
