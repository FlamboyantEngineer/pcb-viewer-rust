//! What a ray meets, without a view (`specs/VIEW-3D.md` PV-V3D-3.16).

use ecad_field::{Plane, V3};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use ecad_model::geometry::{Contour, Point, mm};
use ecad_scene::assembly::{Features, Pose, Shape};
use ecad_scene::measure::{Direction, Measurer, Quantity, Query, Subject};
use ecad_scene::{Clip, Hit, InstanceLook, Raycaster, Scene3dData, SceneLayer, SceneState};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelLoader};
use pcb_scene3d::mesh::Mesh;

type Failure = Box<dyn std::error::Error>;

const DOWN: V3 = [0.0, 0.0, -1.0];
const UP: V3 = [0.0, 0.0, 1.0];

/// Blocks of 4 × 4 mm that are as high as their names say.
struct Blocks;

impl ModelLoader for Blocks {
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        let ecad_model::board::ModelSource::Path { path } = &model.source else {
            return Err(ModelError::NotFound);
        };
        let height = path.parse().map_err(|_| ModelError::NotFound)?;
        Ok(LoadedModel {
            meshes: vec![Mesh::block("block", [-2.0, -2.0, 0.0], [2.0, 2.0, height])],
            ..LoadedModel::default()
        })
    }
}

/// 20 × 10 mm around the origin with a low part and a high one at the same place, and nothing on the
/// right half.
fn board() -> Scene3dData {
    let part = |height: &str| Component {
        position: Point::from_mm(-5.0, 0.0),
        models: vec![Model3d::from_path(height)],
        ..Component::default()
    };
    let board = Board {
        thickness: mm(1.6),
        outlines: vec![Contour::rect(
            Point::from_mm(-10.0, -5.0),
            Point::from_mm(10.0, 5.0),
        )],
        components: vec![part("1"), part("3")],
        ..Board::default()
    };
    Scene3dData::build(&board, &SceneOptions::default(), &mut Blocks)
}

/// A state in which the board of instance 0 does without these parts.
fn without(parts: &[usize]) -> SceneState {
    let mut look = InstanceLook::default();
    look.hidden_components.extend(parts);
    let mut state = SceneState::default();
    state.instances.insert(0, look);
    state
}

/// PV-V3D-3.16
#[test]
fn a_ray_finds_the_part_that_is_seen_and_the_face_on_it() -> Result<(), Failure> {
    let scene = board();
    let mut raycaster = Raycaster::default();
    let above = [-5.5, 0.5, 20.0];
    let mut from_above = |state: &SceneState| -> Result<Hit, Failure> {
        let hit = raycaster.pick(&scene, state, None, above, DOWN);
        Ok(hit.ok_or("nothing is there")?)
    };
    let high = from_above(&SceneState::default())?;
    assert_eq!((high.component, high.cut_face), (Some(1), false));
    assert_eq!([high.world[0], high.world[1]], [above[0], above[1]]);
    let low = from_above(&without(&[1]))?;
    assert_eq!(low.component, Some(0));
    assert!((high.world[2] - low.world[2] - 2.0).abs() < 1e-5);
    let bare = from_above(&without(&[0, 1]))?;
    assert_eq!((bare.component, bare.mesh.component), (None, None));
    assert_eq!(
        scene.mesh(bare.mesh).map(|m| m.layer),
        Some(SceneLayer::TopMask)
    );

    // The two faces are measured by their names.
    let mut features = Features::default();
    let mut face = |hit: Hit| -> Result<_, Failure> {
        let triangle = hit.triangle.ok_or("no triangle")?;
        Ok(features.face_at(&scene, hit.mesh, triangle, hit.world)?)
    };
    let (top, step) = (face(high)?, face(low)?);
    assert!(matches!(top.shape, Shape::Plane { normal, .. } if normal[2] > 0.999));
    let query = Query::new(
        Quantity::Along(Direction::Z),
        [top, step].map(|f| Subject::Feature(f.id)),
    );
    let measured = Measurer::default().measure(&scene, &mut features, &query)?;
    assert!((measured.value - 2.0).abs() < 1e-5);
    Ok(())
}

/// PV-V3D-3.16, PV-V3D-3.4
#[test]
fn the_length_of_the_direction_does_not_change_what_blocks_a_ray() {
    let scene = board();
    let mut raycaster = Raycaster::default();
    let state = SceneState::default();
    let mut from_below =
        |z| raycaster.pick(&scene, &state, None, [-5.5, 0.5, -20.0], [0.0, 0.0, z]);
    let first = from_below(1.0).expect("the board below the components");
    assert_eq!(first.component, None);
    for z in [1e-300, 1e8, 1e300] {
        assert_eq!(from_below(z), Some(first));
    }
    for z in [0.0, f64::INFINITY, f64::NAN] {
        assert_eq!(from_below(z), None);
    }
}

/// PV-V3D-3.16, PV-V3D-3.4
#[test]
fn a_ray_from_below_meets_the_board_before_its_parts() -> Result<(), Failure> {
    let scene = board();
    let mut raycaster = Raycaster::default();
    let below = [-5.5, 0.5, -20.0];
    let mut state = SceneState::default();
    let hit = raycaster
        .pick(&scene, &state, None, below, UP)
        .ok_or("nothing")?;
    assert_eq!(hit.component, None);
    // A layer that is hidden is passed.
    state.show_board = false;
    let hit = raycaster.pick(&scene, &state, None, below, UP);
    assert_eq!(
        hit.ok_or("nothing")?.component,
        Some(1),
        "the last of two at one place"
    );
    let beside = raycaster.pick(&scene, &state, None, [5.0, 0.0, -20.0], UP);
    assert_eq!(beside, None);
    // An instance that lets the ray through is passed too.
    let mut state = SceneState::default();
    let ghost = InstanceLook {
        pickable: false,
        ..InstanceLook::default()
    };
    state.instances.insert(0, ghost);
    assert_eq!(raycaster.pick(&scene, &state, None, below, UP), None);
    Ok(())
}

/// PV-V3D-3.16, PV-FIELD-24.3
#[test]
fn a_ray_meets_what_a_clip_leaves_and_its_cut_faces() -> Result<(), Failure> {
    let scene = board();
    let high = scene.components.get(&1).ok_or("no part")?.1[2];
    let middle = f64::from(high) - 1.0;
    let mut raycaster = Raycaster::default();
    let state = SceneState::default();
    let mut at = |z: f64, state: &SceneState| -> Result<Option<Hit>, Failure> {
        let clip = Clip::new(Plane::across([0.0, 0.0, z], UP)?);
        Ok(raycaster.pick(&scene, state, Some(&clip), [-5.5, 0.5, 20.0], DOWN))
    };
    let hit = at(middle, &state)?.ok_or("nothing")?;
    assert_eq!(
        (hit.component, hit.cut_face, hit.triangle),
        (Some(1), true, None)
    );
    assert!((hit.world[2] - middle).abs() < 1e-4);
    // Another plane, another part and another scene are not answered from what was kept.
    let lower = at(middle - 0.5, &state)?.ok_or("nothing")?;
    assert!((lower.world[2] - middle + 0.5).abs() < 1e-4);
    let other = at(middle, &without(&[1]))?.ok_or("nothing")?;
    assert_eq!((other.component, other.cut_face), (Some(0), false));
    let whole = raycaster.pick(&scene, &state, None, [-5.5, 0.5, 20.0], DOWN);
    assert!((whole.ok_or("nothing")?.world[2] - f64::from(high)).abs() < 1e-4);
    Ok(())
}

/// PV-V3D-3.16
#[test]
fn a_distant_ray_cannot_pick_a_surface_just_above_the_cut() -> Result<(), Failure> {
    let scene = board();
    let top = scene.components.get(&1).ok_or("no part")?.1[2];
    let z = f64::from(top) - 0.001;
    let clip = Clip::new(Plane::across([0.0, 0.0, z], UP)?);
    let mut caster = Raycaster::default();
    for height in [20.0, 2000.0] {
        let from = [-5.5, 0.5, height];
        let hit = caster
            .pick(&scene, &SceneState::default(), Some(&clip), from, DOWN)
            .ok_or("no cut face")?;
        assert_eq!((hit.component, hit.cut_face), (Some(1), true));
        assert!((hit.world[2] - z).abs() < 1e-4);
    }
    Ok(())
}

/// PV-V3D-3.16
#[test]
fn a_hit_names_the_instance_where_it_is_now() -> Result<(), Failure> {
    let board = board();
    let mut scene = Scene3dData::default();
    scene.append(&board, &Pose::at([0.0; 3]).transform()?, 1, 0)?;
    scene.append(&board, &Pose::at([50.0, 0.0, 0.0]).transform()?, 2, 2)?;
    let mut raycaster = Raycaster::default();
    let mut at = |scene: &Scene3dData, x| {
        let hit = raycaster.pick(scene, &SceneState::default(), None, [x, 0.5, 90.0], DOWN);
        hit.map(|hit| (hit.mesh.instance, hit.mesh.component, hit.component))
    };
    assert_eq!(at(&scene, 44.5), Some((2, Some(1), Some(3))));
    assert_eq!(at(&scene, 5.0), Some((1, None, None)));
    scene.set_instance_pose(2, Pose::at([0.0, 0.0, 30.0]))?;
    assert_eq!(at(&scene, 44.5), None);
    assert_eq!(at(&scene, -5.5), Some((2, Some(1), Some(3))));
    Ok(())
}
