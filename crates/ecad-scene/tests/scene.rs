//! What a program without a window does with a scene (`specs/VIEW-3D.md`, `specs/ASSEMBLY.md`,
//! `specs/MEASURE.md`, `specs/CONTACTS.md`).

use std::sync::Arc;

use ecad_model::Board;
use ecad_scene::assembly::{Features, Pose};
use ecad_scene::contact::clearances;
use ecad_scene::measure::{
    Annotations, BodyId, BodyPart, MeasureError, MeasureEvent, MeasureSession, MeasureSettings,
    MeasureStage, Measurer, PickFilter, Quantity, Query, Subject,
};
use ecad_scene::{
    InstanceLook, MemoryModels, OrbitCamera, Projection, Raycaster, Scene3dData, SceneState, Wake,
    ray_box,
};
use pcb_scene3d::contact::{Class, Settings};
use pcb_scene3d::loaders::LoadedModel;
use pcb_scene3d::math::translate;
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, Scene};

type Failure = Box<dyn std::error::Error>;

/// A block of 10 mm on each side around its origin.
fn block() -> Scene3dData {
    let mut mesh = Mesh::new("block", 0);
    let ring = [[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]];
    mesh.prism(&[ring.to_vec()], -5.0, 5.0);
    let scene = Scene {
        materials: vec![Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3)],
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut MemoryModels::default())
}

/// Blocks with these numbers, in a row along X with their middles this far from the origin.
fn row(places: &[(u32, f64)]) -> Result<Scene3dData, Failure> {
    let mut scene = Scene3dData::default();
    for &(instance, x) in places {
        let place = Pose::at([x, 0.0, 0.0]).transform()?;
        scene.append(&block(), &place, instance, 0)?;
    }
    Ok(scene)
}

fn is_near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}

/// PV-V3D-2.19
#[test]
fn an_instance_has_a_box_in_the_scene_and_in_its_own_frame() -> Result<(), Failure> {
    let mut scene = row(&[(1, 0.0), (2, 30.0)])?;
    let quarter = Pose::at([30.0, 7.0, 0.0]).turned([0.0, 0.0, 1.0], 45.0, [30.0, 7.0, 0.0]);
    scene.set_instance_pose(2, quarter)?;

    let (low, high) = scene.instance_bounds(2).ok_or("no box")?;
    let half = 5.0 * 2.0_f32.sqrt();
    assert!(is_near(low, [30.0 - half, 7.0 - half, -5.0]), "{low:?}");
    assert!(is_near(high, [30.0 + half, 7.0 + half, 5.0]), "{high:?}");
    let (low, high) = scene.instance_own_bounds(2).ok_or("no box")?;
    assert!(is_near(low, [-5.0; 3]) && is_near(high, [5.0; 3]));
    assert_eq!(scene.instance_bounds(3), None);
    assert_eq!(scene.instance_own_bounds(3), None);
    Ok(())
}

/// PV-V3D-3.15
#[test]
fn a_ray_from_the_eye_meets_what_the_camera_looks_at() -> Result<(), Failure> {
    let scene = row(&[(1, 40.0), (2, 80.0)])?;
    let bounds = scene.instance_bounds(1).ok_or("no box")?;
    let mut camera = OrbitCamera::default();
    camera.fit(bounds);
    let (eye, direction) = (camera.eye(), camera.direction());

    let length = direction.iter().map(|v| v * v).sum::<f32>().sqrt();
    assert!((length - 1.0).abs() < 1e-5);
    let (near, far) = ray_box(eye, direction, &bounds).ok_or("the ray misses")?;
    assert!(0.0 < near && near < far);
    let on = |t: f32| std::array::from_fn(|i| eye[i] + t * direction[i]);
    // The middle of the box is on the ray.
    let along = (0..3).map(|i| (camera.target[i] - eye[i]) * direction[i]);
    assert!(is_near(on(along.sum()), [40.0, 0.0, 0.0]));
    // Away from it there is nothing.
    assert_eq!(ray_box(eye, direction.map(|v| -v), &bounds), None);
    Ok(())
}

/// PV-V3D-3.15: the farthest corner is a twentieth from the border of the picture, whatever its shape.
#[test]
fn points_fill_a_view_of_any_shape() {
    let corners: [[f32; 3]; 8] = std::array::from_fn(|i| {
        let side = |bit: usize, size: f32| if i & bit == 0 { -size } else { size };
        [30.0 + side(1, 40.0), side(2, 12.0), 5.0 + side(4, 3.0)]
    });
    for projection in [Projection::Perspective, Projection::Parallel] {
        for aspect in [0.4, 1.0, 2.5] {
            let mut camera = OrbitCamera::default();
            camera.projection = projection;
            camera.fit_points(corners, aspect);
            let matrix = camera.view_proj(aspect, 1.0, 10_000.0);
            let farthest = corners.iter().fold(0.0_f32, |most, p| {
                let row = |i: usize| {
                    matrix[i] * p[0] + matrix[4 + i] * p[1] + matrix[8 + i] * p[2] + matrix[12 + i]
                };
                most.max((row(0) / row(3)).abs())
                    .max((row(1) / row(3)).abs())
            });
            assert!(
                (farthest - 1.0 / 1.05).abs() < 1e-3,
                "{projection:?} {aspect} {farthest}"
            );
        }
    }
}

/// PV-ASM-4.7
#[test]
fn the_names_of_meshes_and_features_are_text_and_come_back() -> Result<(), Failure> {
    let scene = row(&[(3, 0.0)])?;
    let feature = Features::default().all(&scene, 3)?;
    for feature in feature {
        assert_eq!(feature.id.to_string().parse(), Ok(feature.id));
        assert_eq!(feature.id.mesh.to_string().parse(), Ok(feature.id.mesh));
    }
    for name in [
        "3/b/0/face12@1f",
        "3/17/2/edge0@0",
        "1/b/0/given7@ffffffffffffffff",
    ] {
        let id: ecad_scene::assembly::FeatureId = name.parse()?;
        assert_eq!(id.to_string(), name);
    }
    for wrong in [
        "",
        "3/b/0",
        "3/b/0/face@1",
        "3/b/0/side1@1",
        "3/b/0/face1",
        "b/b/0/face1@1",
    ] {
        let read = wrong.parse::<ecad_scene::assembly::FeatureId>();
        assert!(read.is_err(), "{wrong} was read as {read:?}");
    }
    for wrong in ["", "3", "3/b", "3/-/0", "3/b/0/1"] {
        assert!(wrong.parse::<ecad_scene::MeshId>().is_err(), "{wrong}");
    }
    Ok(())
}

/// PV-V3D-7.1
#[test]
fn a_look_tells_what_it_leaves_to_be_seen() {
    let seen = |look: InstanceLook| [None, Some(0), Some(1)].map(|c| look.shows(c));
    let all = InstanceLook::default;
    assert_eq!(seen(all()), [true; 3]);
    let hidden_components = [1].into();
    let without = InstanceLook {
        hidden_components,
        ..all()
    };
    assert_eq!(seen(without), [true, true, false]);
    let bare = InstanceLook {
        board_visible: false,
        ..all()
    };
    assert_eq!(seen(bare), [false, true, true]);
    let hidden = InstanceLook {
        visible: false,
        ..all()
    };
    assert_eq!(seen(hidden), [false; 3]);
    let clear = InstanceLook {
        opacity: 0.0,
        ..all()
    };
    assert_eq!(seen(clear), [false; 3]);
}

/// PV-CONTACT-6.8
#[test]
fn clearances_name_the_near_pairs_of_different_instances() -> Result<(), Failure> {
    let mut scene = row(&[(1, 0.0), (2, 10.05), (4, 100.0)])?;
    let found = clearances(&scene, Settings::default(), &|_| true)?;
    let whole = |i| BodyId::part(&scene, i, BodyPart::Board);
    assert_eq!(
        found.bodies.iter().copied().map(Some).collect::<Vec<_>>(),
        [whole(1), whole(2), whole(4)]
    );
    let [pair] = &found.report.pairs[..] else {
        return Err("one pair is near".into());
    };
    assert_eq!(pair.bodies, [0, 1]);
    assert_eq!(pair.bodies.map(|b| found.body(b)), [whole(1), whole(2)]);
    assert_eq!(found.body(3), None);
    assert_eq!(pair.class, Class::WithinTolerance);
    assert_eq!(found.report.separated_by_box, 2);

    // It follows a move.
    scene.set_instance_pose(2, Pose::at([50.0, 0.0, 0.0]))?;
    let apart = clearances(&scene, Settings::default(), &|_| true)?;
    assert!(apart.report.pairs.is_empty() && apart.report.is_finished());

    let wrong = Settings {
        gap: -1.0,
        ..Settings::default()
    };
    assert!(clearances(&scene, wrong, &|_| true).is_err());
    Ok(())
}

/// PV-CONTACT-6.8: parts of one instance stand on each other and are not told.
#[test]
fn clearances_leave_out_the_pairs_within_an_instance() -> Result<(), Failure> {
    let mut mesh = Mesh::new("package", 0);
    let ring = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
    mesh.prism(&[ring.to_vec()], 5.0, 6.0);
    let mut scene = Scene {
        materials: vec![Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3)],
        ..Scene::default()
    };
    for component in 0..2 {
        scene.components.push(pcb_scene3d::ComponentNode {
            component,
            designator: format!("U{component}"),
            side: ecad_model::layer::Side::Top,
            transform: translate(0.0, 0.0, 0.0),
            models: Vec::new(),
            placeholder: Some(mesh.clone()),
        });
    }
    let board = Board {
        components: vec![ecad_model::board::Component::default(); 2],
        ..Board::default()
    };
    let part = Scene3dData::from_scene(&scene, &board, &mut MemoryModels::default());
    let mut assembly = Scene3dData::default();
    assembly.append(&part, &Pose::at([0.0; 3]).transform()?, 1, 0)?;
    // PV-SCN-4.6: boxes of one size are one body at two places.
    let [first, second] = assembly.meshes.as_slice() else {
        return Err(format!("{} meshes", assembly.meshes.len()).into());
    };
    assert!(Arc::ptr_eq(&first.vertices, &second.vertices));
    assert!(Arc::ptr_eq(&first.indices, &second.indices));
    let found = clearances(&assembly, Settings::default(), &|_| true)?;
    assert_eq!(found.bodies.len(), 2);
    assert_eq!((found.report.pairs.len(), found.report.left_out), (0, 1));
    Ok(())
}

/// PV-V3D-2.14
#[test]
fn a_model_file_is_a_scene_of_its_own() {
    let paint = |name: &str, color| Material::from_srgb_f32(name, color, 0.25, 0.5);
    let (red, blue) = ([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.5]);
    let meshes = [(1, 0.0), (0, 2.0), (9, 4.0)].map(|(material, x)| {
        let mut mesh = Mesh::block("body", [x, 0.0, 0.0], [x + 1.0, 1.0, 1.0]);
        mesh.material = material;
        mesh
    });
    let model = LoadedModel {
        materials: vec![paint("red", red), paint("copper_top", blue)],
        meshes: meshes.to_vec(),
    };
    let scene = Scene3dData::from_model(model);
    let shade = |color: [f32; 4]| color.map(|v| (v * 1e4).round());
    let colors: Vec<_> = scene.meshes.iter().map(|m| shade(m.color)).collect();
    assert_eq!(colors, [blue, red, [0.7, 0.7, 0.7, 1.0]].map(shade));
    assert!(scene.meshes.iter().all(ecad_scene::CpuMesh::is_model));
    assert_eq!(scene.bounds, ([0.0; 3], [5.0, 1.0, 1.0]));
    let names: Vec<_> = scene.meshes.iter().map(|m| m.id.index).collect();
    assert_eq!(names, [0, 1, 2]);
}

#[cfg(feature = "serde")]
mod saved {
    use super::{Failure, row};
    use ecad_scene::assembly::{Feature, Features, Shape};
    use ecad_scene::measure::{
        Anchor, Annotations, BodyId, BodyPart, Direction, MeasureError, Measurer, Quantity, Query,
        Spot, Subject,
    };
    use ecad_scene::section::{Facing, SectionPlane};

    fn back<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T) -> Result<T, Failure> {
        Ok(serde_json::from_str(&serde_json::to_string(value)?)?)
    }

    /// PV-MEAS-7.13
    #[test]
    fn a_saved_query_measures_the_same_in_a_scene_that_was_built_again() -> Result<(), Failure> {
        let first = row(&[(1, 0.0), (2, 25.0)])?;
        let mut features = Features::default();
        let found = features.all(&first, 1)?;
        let name = |is_it: fn(&Shape) -> bool| found.iter().find(|f| is_it(&f.shape)).map(|f| f.id);
        let face = name(|s| matches!(s, Shape::Plane { .. })).ok_or("no face")?;
        let edge = name(|s| matches!(s, Shape::Line { .. })).ok_or("no edge")?;
        let body = |i| BodyId::part(&first, i, BodyPart::Whole).map(Subject::Body);
        let anchor = Anchor::new(&first, 2, [25.0, 0.0, 0.0]).ok_or("no anchor")?;
        let queries = [
            Query::new(
                Quantity::Clearance,
                [body(1), body(2)].into_iter().flatten(),
            ),
            Query::new(
                Quantity::Along(Direction::Feature(face)),
                [Subject::Spot(edge, Spot::Middle), Subject::Point(anchor)],
            ),
            Query::new(Quantity::Area, [Subject::Feature(face)]),
        ];
        // The second time the numbers are others and so is the revision.
        let again = row(&[(8, 25.0), (7, 0.0)])?;
        let now = |i| Some(i + 6);
        for query in queries {
            let read = back(&query)?;
            assert_eq!(read, query);
            let read = read.rebound(&again, now).ok_or("an instance is gone")?;
            assert!(read.instances().iter().all(|i| [7, 8].contains(i)));
            let mut measurer = Measurer::default();
            let before = measurer.measure(&first, &mut features, &query)?;
            let after = measurer.measure(&again, &mut features, &read)?;
            assert!((before.value - after.value).abs() < 1e-9, "{query:?}");
            assert_eq!(query.rebound(&again, |_| None), None);
        }
        Ok(())
    }

    /// PV-MEAS-7.13: a dimension comes back with its value, or with the reason why it has none.
    #[test]
    fn a_dimension_is_saved_with_its_value() -> Result<(), Failure> {
        let scene = row(&[(1, 0.0), (2, 25.0)])?;
        let mut features = Features::default();
        let found = features.all(&scene, 1)?;
        let is_edge = |f: &&Feature| matches!(f.shape, Shape::Line { .. });
        let edge = found.iter().find(is_edge).ok_or("no edge")?.id;
        let planes =
            || (found.iter()).filter(|f| f.shape.normal().is_some_and(|n| n[2].abs() < 0.5));
        let faces = planes().map(|f| Subject::Feature(f.id)).collect::<Vec<_>>();
        let body = |i| BodyId::instance(&scene, i).map(Subject::Body);
        let queries = [
            Query::new(Quantity::Area, [faces[0]]),
            Query::new(Quantity::Angle, faces[..2].iter().copied()),
            Query::new(
                Quantity::Distance,
                [Spot::Start, Spot::End].map(|spot| Subject::Spot(edge, spot)),
            ),
            Query::new(
                Quantity::Clearance,
                [body(1), body(2)].into_iter().flatten(),
            ),
        ];
        let mut dimensions = Annotations::default();
        for query in &queries {
            let measured = Measurer::default().measure(&scene, &mut features, query)?;
            dimensions.add(&scene, measured);
        }
        assert_eq!(back(&dimensions.all().to_vec())?, dimensions.all());

        let alone = std::sync::Arc::new(scene.filtered(|mesh| mesh.id.instance == 1));
        dimensions.settle(&alone, &mut features);
        let gone = dimensions.all().last().ok_or("no dimension")?;
        assert_eq!(gone.result, Err(MeasureError::UnknownFeature));
        assert_eq!(back(gone)?, *gone);
        Ok(())
    }

    /// PV-ASM-4.7: the names are text in a file too.
    #[test]
    fn names_are_saved_as_text() -> Result<(), Failure> {
        let id: ecad_scene::assembly::FeatureId = "3/b/0/face12@1f".parse()?;
        assert_eq!(serde_json::to_string(&id)?, "\"3/b/0/face12@1f\"");
        assert_eq!(back(&id)?, id);
        assert_eq!(serde_json::to_string(&id.mesh)?, "\"3/b/0\"");
        assert!(serde_json::from_str::<ecad_scene::MeshId>("\"3\"").is_err());
        Ok(())
    }

    /// PV-FIELD-26.8
    #[test]
    fn a_section_is_saved_with_its_side() -> Result<(), Failure> {
        let plane = SectionPlane {
            facing: Facing::Xz,
            offset: 2.5,
            ..SectionPlane::default()
        };
        assert_eq!(back(&plane)?, plane);
        // What a file does not name is as it is at first.
        assert_eq!(
            serde_json::from_str::<SectionPlane>("{}")?,
            SectionPlane::default()
        );
        Ok(())
    }
}

/// A wavy sheet of `2 * n * n` triangles over the square from 0 to 60 mm.
fn sheet(n: u32) -> Scene3dData {
    let mut mesh = Mesh::new("sheet", 0);
    let at = |i: u32, k: u32| {
        let [x, y] = [i, k].map(|v| f64::from(v) * 60.0 / f64::from(n));
        [x, y, (x * 0.7).sin() * (y * 0.5).cos()]
    };
    for i in 0..n {
        for k in 0..n {
            mesh.triangle(at(i, k), at(i + 1, k), at(i + 1, k + 1));
            mesh.triangle(at(i, k), at(i + 1, k + 1), at(i, k + 1));
        }
    }
    let metal = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
    Scene3dData::from_meshes([(mesh, metal)])
}

/// PV-MEAS-7.12: a window of another kind measures large bodies without waiting for them.
#[test]
fn a_window_without_the_view_has_the_value_of_large_bodies_some_frames_later() -> Result<(), Failure>
{
    let mut scene = Scene3dData::default();
    for (instance, z) in [(1, 0.0), (2, 5.0)] {
        let place = Pose::at([0.0, 0.0, z]).transform()?;
        scene.append(&sheet(40), &place, instance, 0)?;
    }
    let scene = Arc::new(scene);
    let part = |i| BodyId::instance(&scene, i).map(Subject::Body);
    let [Some(low), Some(high)] = [1, 2].map(part) else {
        return Err("no bodies".into());
    };
    let (mut features, mut dimensions) = (Features::default(), Annotations::default());
    let mut settings = MeasureSettings::default();
    settings.quantity = Quantity::Clearance;
    let mut session = MeasureSession::default();
    let (say, woken) = std::sync::mpsc::channel();
    let wake: Wake = Arc::new(move || {
        // The test may be over when a thread that was told to stop ends.
        let _ = say.send(());
    });

    let mut stage = MeasureStage::new(&scene, &mut features, &settings, &mut dimensions);
    session.click(&mut stage, Ok(low));
    session.hover(&mut stage, Ok(Some(high)));
    let picture = session.picture(&[]);
    assert_eq!((picture.picks, picture.hovered), (&[low][..], Some(high)));
    let mut stage = MeasureStage::new(&scene, &mut features, &settings, &mut dimensions);
    session.click(&mut stage, Ok(high));
    assert_eq!(dimensions.all()[0].result, Err(MeasureError::Pending));
    assert_eq!(
        dimensions.take_events(),
        [low, high].map(MeasureEvent::Picked)
    );
    let measured = loop {
        if !dimensions.wants_frame() {
            woken.recv()?;
        }
        dimensions.turn(&scene, &mut features, &wake);
        let mut stage = MeasureStage::new(&scene, &mut features, &settings, &mut dimensions);
        session.refresh(&mut stage);
        if let Some(event) = dimensions.take_events().pop() {
            break event;
        }
    };
    let query = Query::new(Quantity::Clearance, [low, high]);
    let measurement = Measurer::default().measure(&scene, &mut Features::default(), &query)?;
    assert_eq!(measured, MeasureEvent::Measured { id: 1, measurement });
    Ok(())
}

/// PV-MEAS-7.15
#[test]
fn what_can_be_measured_and_picked_is_listed_with_names() {
    let quantities = Quantity::COMMON.map(|q| q.label());
    let filters = PickFilter::ALL.map(PickFilter::label);
    for names in [&quantities[..], &filters[..]] {
        let different: std::collections::BTreeSet<_> = names.iter().collect();
        assert_eq!(different.len(), names.len(), "{names:?}");
        assert!(names.iter().all(|name| !name.is_empty()));
    }
}

/// PV-V3D-2.23: a mesh without triangles before a lead takes neither its place nor its pin, and both are kept in a
/// snapshot.
#[test]
fn a_click_on_a_lead_finds_its_pin() -> Result<(), Failure> {
    let metal = Material::from_srgb_f32("lead", [0.7, 0.7, 0.7, 1.0], 0.9, 0.35);
    let plastic = Material::from_srgb_f32("body", [0.1, 0.1, 0.1, 1.0], 0.0, 0.6);
    let lead = |x: f64, pin: &str| Mesh {
        pin: Some(pin.into()),
        ..Mesh::block("lead", [x - 1.0, -1.0, 0.0], [x + 1.0, 1.0, 1.0])
    };
    let mut body = Mesh::block("body", [-2.0, 3.0, 0.0], [2.0, 5.0, 2.0]);
    body.material = 1;
    let missing = Mesh {
        pin: Some("7".into()),
        ..Mesh::new("lead", 0)
    };
    let model = LoadedModel {
        materials: vec![metal, plastic],
        meshes: vec![lead(-5.0, "1"), missing, lead(5.0, "A2"), body],
    };
    let scene = Scene3dData::from_model(model);
    let mut rays = Raycaster::default();
    let mut found = |scene: &Scene3dData, x: f64, y: f64| {
        let hit = rays.pick(
            scene,
            &SceneState::default(),
            None,
            [x, y, 20.0],
            [0.0, 0.0, -1.0],
        );
        let mesh = scene.mesh(hit?.mesh)?;
        Some((mesh.pin.as_deref().map(str::to_owned), mesh.metallic > 0.5))
    };
    let restored = scene.snapshot()?.restore()?;
    for scene in [&scene, &restored] {
        assert_eq!(found(scene, -5.0, 0.0), Some((Some("1".into()), true)));
        assert_eq!(found(scene, 5.0, 0.0), Some((Some("A2".into()), true)));
        assert_eq!(found(scene, 0.0, 4.0), Some((None, false)));
    }
    Ok(())
}
