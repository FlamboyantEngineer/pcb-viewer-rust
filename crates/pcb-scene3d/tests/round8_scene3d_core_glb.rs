//! PV-SCN-4.1 and 5.3: every component is a node of the GLB.
#![cfg(feature = "glb")]

use ecad_model::board::{Board, Component, Model3d, Pad};
use ecad_model::geometry::{Contour, Point, Size, mm};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene, glb::write_glb};
use serde_json::Value;

/// S38-11: with and without a mesh to show, and never with an empty `children`.
#[test]
fn parts_without_a_mesh_keep_their_node() {
    let mut hidden = Model3d::from_path("a.step");
    hidden.visible = false;
    let part = |designator: &str, models| Component {
        designator: designator.into(),
        value: "x".into(),
        models,
        ..Component::default()
    };
    let mut b = Board {
        outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(10.0, 10.0))],
        components: vec![
            part("MP1", Vec::new()),
            part("U1", vec![hidden]),
            part("U2", vec![Model3d::from_path("b.step")]),
        ],
        ..Board::default()
    };
    for component in 1..3 {
        b.pads.push(Pad {
            component: Some(component),
            size: Size::new(mm(1.0), mm(1.0)),
            ..Pad::default()
        });
    }
    for (placeholders, children) in [(true, [0, 0, 1]), (false, [0; 3])] {
        let options = SceneOptions {
            placeholders,
            ..SceneOptions::default()
        };
        let glb = write_glb(&build_scene(&b, &options), &b, &mut NoModels).bytes;
        let length = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
        let doc: Value = serde_json::from_slice(&glb[20..20 + length]).unwrap();
        let nodes = doc["nodes"].as_array().unwrap();
        let parts: Vec<_> = nodes
            .iter()
            .filter(|n| n["extras"]["designator"].is_string())
            .collect();
        let names: Vec<_> = parts.iter().map(|n| n["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["MP1", "U1", "U2"]);
        assert!(parts.iter().all(|n| n["extras"]["value"] == "x"));
        for (part, wanted) in parts.iter().zip(children) {
            match part.get("children") {
                Some(kids) => assert_eq!(kids.as_array().unwrap().len(), wanted.max(1)),
                None => assert_eq!(wanted, 0),
            }
        }
        // Every node is reachable from the root.
        let root = nodes.iter().find(|n| n["name"] == "pcb").unwrap();
        let listed = root["children"].as_array().unwrap();
        for part in parts {
            let index = nodes.iter().position(|n| std::ptr::eq(n, part)).unwrap();
            assert!(listed.iter().any(|v| v == index), "{index}");
        }
    }
}
