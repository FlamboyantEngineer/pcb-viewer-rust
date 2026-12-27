//! Boards put together in one scene (`specs/VIEW-3D.md` PV-V3D-2, `specs/ASSEMBLY.md`).

use ecad_field::{Transform, V3};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, Track};
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::layer::Layer;
use ecad_scene::assembly::{AssemblyError, Pose};
use ecad_scene::{MemoryModels, Scene3dData};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::ModelError;

type Failure = Box<dyn std::error::Error>;

/// A spot of copper on the board, in its coordinates.
const SPOT: [f64; 2] = [112.0, 44.0];

/// 40 × 20 mm around (100, 50) with one spot of copper on the top and a part whose model is nowhere.
fn board() -> Scene3dData {
    let spot = |x| Point::from_mm(x, SPOT[1]);
    let board = Board {
        thickness: mm(1.6),
        outlines: vec![Contour::rect(
            Point::from_mm(80.0, 40.0),
            Point::from_mm(120.0, 60.0),
        )],
        tracks: vec![Track {
            layer: Layer::TOP_COPPER,
            width: mm(1.0),
            shape: Shape::Line {
                start: spot(SPOT[0] - 0.1),
                end: spot(SPOT[0] + 0.1),
            },
            net: None,
            component: None,
        }],
        components: vec![Component {
            models: vec![Model3d::from_path("a/b.step")],
            ..Component::default()
        }],
        ..Board::default()
    };
    Scene3dData::build(
        &board,
        &SceneOptions::default(),
        &mut MemoryModels::default(),
    )
}

/// PV-V3D-2.20
#[test]
fn an_assembly_tells_which_models_of_its_boards_are_missing() -> Result<(), Failure> {
    let board = board();
    assert_eq!(board.missing_models, ["a/b.step"]);
    let mut appended = Scene3dData::default();
    let there = Pose::at([0.0, 0.0, 10.0]).transform()?;
    appended.append(&board, &Transform::IDENTITY, 1, 0)?;
    appended.append(&board, &there, 2, 1)?;
    let parts = [(1, &board, Transform::IDENTITY), (2, &board, there)];
    for scene in [appended, Scene3dData::assembled(parts)?] {
        assert_eq!(scene.missing_models, ["a/b.step"], "once for both copies");
        assert_eq!(scene.missing_reason("a/b.step"), Some(ModelError::NotFound));
    }
    Ok(())
}

/// PV-V3D-2.17
#[test]
fn an_instance_number_is_given_once() -> Result<(), Failure> {
    let board = board();
    let mut scene = Scene3dData::default();
    let mut add = |number| scene.append(&board, &Transform::IDENTITY, number, 0);
    assert_eq!(add(1), Ok(()));
    assert_eq!(add(1), Err(AssemblyError::InstanceTaken));
    assert_eq!(add(0), Err(AssemblyError::InstanceTaken));
    let twice = [7, 7].map(|number| (number, &board, Transform::IDENTITY));
    let twice = Scene3dData::assembled(twice).err();
    assert_eq!(twice, Some(AssemblyError::InstanceTaken));
    Ok(())
}

fn is_near(a: V3, b: V3) -> bool {
    a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
}

/// PV-V3D-2.21
#[test]
fn each_board_of_an_assembly_keeps_its_own_coordinates() -> Result<(), Failure> {
    let board = board();
    let mut scene = Scene3dData::default();
    let turned = Pose {
        position: [50.0, -5.0, 12.0],
        rotation: [0.0, 0.0, 90.0],
    };
    scene.append(&board, &Transform::IDENTITY, 1, 0)?;
    scene.append(&board, &turned.transform()?, 2, 1)?;
    scene.set_instance_pose(1, Pose::at([-60.0, 0.0, 3.0]))?;

    for instance in [1, 2] {
        let at = [SPOT[0], SPOT[1], 0.8];
        let seen = scene.from_board_of(instance, at).ok_or("no board")?;
        let copper = scene.meshes.iter().find(|m| {
            m.id.instance == instance && m.layer_id() == Some("top_copper") && m.vertices[5] > 0.5
        });
        let (low, high) = copper.ok_or("no copper")?.bounds;
        for k in 0..3 {
            let middle = f64::from(low[k] + high[k]) / 2.0;
            assert!((seen[k] - middle).abs() < 0.05, "{seen:?} {low:?} {high:?}");
        }
        let back = scene.to_board_of(instance, seen).ok_or("no board")?;
        assert!(is_near(back, at), "{back:?}");
        let (origin, thickness) = scene.instance_board(instance).ok_or("no board")?;
        assert!(is_near(
            [origin[0], origin[1], thickness].map(f64::from),
            [100.0, 50.0, 1.6]
        ));
    }
    // There is no board that the scene began with.
    assert_eq!(scene.instance_board(0), None);
    assert_eq!(scene.to_board_of(0, [0.0; 3]), None);
    let own = board.from_board_of(0, [SPOT[0], SPOT[1], 0.0]);
    assert!(is_near(own.ok_or("no board")?, [12.0, -6.0, 0.0]));
    Ok(())
}

/// PV-V3D-2.21, PV-V3D-8.3
#[cfg(feature = "serde")]
#[test]
fn a_saved_assembly_keeps_the_coordinates_of_its_boards() -> Result<(), Failure> {
    let board = board();
    let there = Pose::at([5.0, 0.0, 9.0]).transform()?;
    let scene = Scene3dData::assembled([(4, &board, there)])?;
    let text = serde_json::to_string(&scene.snapshot()?)?;
    let read = |text: &str| -> Result<Scene3dData, Failure> {
        let saved: ecad_scene::SceneSnapshot = serde_json::from_str(text)?;
        Ok(saved.restore()?)
    };
    assert_eq!(read(&text)?.instance_board(4), scene.instance_board(4));

    // A file from before the boards had them.
    let mut old: serde_json::Value = serde_json::from_str(&text)?;
    let instance = old["instances"][0].as_object_mut().ok_or("no instance")?;
    assert!(instance.remove("origin").is_some() && instance.remove("thickness").is_some());
    let old = read(&old.to_string())?;
    assert_eq!(old.instance_board(4), Some(([0.0; 2], 0.0)));
    assert_eq!(old.meshes.len(), scene.meshes.len());
    Ok(())
}
