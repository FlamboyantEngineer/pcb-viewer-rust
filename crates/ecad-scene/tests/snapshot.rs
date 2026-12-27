//! Scenes and their analysis saved and restored without their files (`specs/VIEW-3D.md` PV-V3D-8,
//! `specs/ANALYSIS-GEOMETRY.md` PV-SOLID-8).
#![cfg(all(feature = "serde", feature = "step"))]
#![allow(
    clippy::float_cmp,
    reason = "a restored scene has the numbers of the saved one to the last bit"
)]

use std::fmt::Write as _;
use std::sync::Arc;

use ecad_field::Transform;
use ecad_model::Board;
use ecad_model::board::{
    Component, Drill, Hole, Model3d, ModelFormat, Net, Track, Via, ViaMask, ViaProtection,
};
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_scene::assembly::{Feature, Features, Pose};
use ecad_scene::contact::clearances;
use ecad_scene::internal::{Candidate, Picker};
use ecad_scene::measure::{BodyId, BodyPart, Measurer, Quantity, Query, Subject};
use ecad_scene::snapshot::{SceneSnapshot, SnapshotError};
use ecad_scene::{MemoryModels, MeshId, PreparedModel, Scene3dData};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::analysis::{Analysis, AnalysisOptions, AnalysisSnapshot, build};
use pcb_scene3d::contact::Settings;
use pcb_scene3d::feature::Revision;
use pcb_scene3d::loaders::{FileLoader, ModelError, read_bytes};

type Failure = Box<dyn std::error::Error>;

/// 24 × 14 × 5 mm with walls of 1 mm, open at the top, written by Open CASCADE.
const TRAY: &[u8] = include_bytes!("models/tray.step");

/// The numbers of the instances.
const LOWER: u32 = 3;
const UPPER: u32 = 5;
const CASE: u32 = 9;

/// The components of the board.
const FRONT: usize = 0;
const REAR: usize = 1;

/// A block that stands on the middle of its underside, as an STL file.
fn block([x, y, z]: [f32; 3]) -> String {
    let corner = |i: usize| {
        let side = |bit: usize, half: f32| if i & bit == 0 { -half } else { half };
        let up = if i & 4 == 0 { 0.0 } else { z };
        [side(1, x / 2.0), side(2, y / 2.0), up]
    };
    let faces = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let mut text = "solid block\n".to_owned();
    for [a, b, c, d] in faces {
        for triangle in [[a, b, c], [a, c, d]] {
            text += "facet normal 0 0 0\nouter loop\n";
            for [x, y, z] in triangle.map(corner) {
                let _ = writeln!(text, "vertex {x} {y} {z}");
            }
            text += "endloop\nendfacet\n";
        }
    }
    text + "endsolid block\n"
}

/// 20 × 10 mm around the origin with a part on each side, a hole of 2 mm at (0, 3), a net that a via
/// joins from the top to the bottom, another one on the top, and a part whose model is nowhere.
fn board() -> Board {
    let at = Point::from_mm;
    let part = |x, side, path: &str| Component {
        position: at(x, -1.0),
        side,
        models: vec![Model3d::from_path(path)],
        ..Component::default()
    };
    let track = |layer, net, from: [f64; 2], to: [f64; 2]| Track {
        layer,
        width: mm(0.3),
        shape: Shape::Line {
            start: at(from[0], from[1]),
            end: at(to[0], to[1]),
        },
        net: Some(net),
        component: None,
    };
    let net = |name: &str| Net {
        name: name.into(),
        class: None,
    };
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(at(-10.0, -5.0), at(10.0, 5.0))],
        nets: vec![net("SIG"), net("GND")],
        components: vec![
            part(-6.0, Side::Top, "parts/front.stl"),
            part(6.0, Side::Bottom, "parts/rear.stl"),
            part(0.0, Side::Top, "parts/lost.stl"),
        ],
        holes: vec![Hole {
            position: at(0.0, 3.0),
            drill: Drill {
                diameter: mm(2.0),
                ..Drill::default()
            },
            span: None,
            protection: ViaProtection::default(),
        }],
        vias: vec![Via {
            position: at(2.0, 0.0),
            diameter: mm(0.6),
            drill: mm(0.3),
            span: LayerSpan::THROUGH,
            net: Some(0),
            mask: [ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
        }],
        tracks: vec![
            track(Layer::TOP_COPPER, 0, [2.0, 0.0], [8.0, 3.0]),
            track(Layer::BOTTOM_COPPER, 0, [2.0, 0.0], [-8.0, 3.0]),
            track(Layer::TOP_COPPER, 1, [2.0, -3.0], [8.0, -3.0]),
        ],
        ..Board::default()
    }
}

/// The case as a scene of its own.
fn case() -> Result<Scene3dData, Failure> {
    let model = read_bytes(TRAY, ModelFormat::Step)?;
    let bodies = model.meshes.into_iter().map(|mesh| {
        let material = model.materials.get(mesh.material).cloned();
        Some((mesh, material?))
    });
    let bodies: Option<Vec<_>> = bodies.collect();
    Ok(Scene3dData::from_meshes(bodies.ok_or("no material")?))
}

/// The board twice, the upper one turned over, in a case. The models come from files that are gone when this
/// returns. The front part is 4 × 3 × 1.5 mm and the rear one 3 × 3 × 1 mm.
fn assembly(name: &str) -> Result<Scene3dData, Failure> {
    let folder = std::env::temp_dir().join(format!("snapshot-{name}-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("parts"))?;
    std::fs::write(folder.join("parts/front.stl"), block([4.0, 3.0, 1.5]))?;
    std::fs::write(folder.join("parts/rear.stl"), block([3.0, 3.0, 1.0]))?;
    let mut loader = FileLoader::new(&folder);
    let board = Scene3dData::build(&board(), &SceneOptions::default(), &mut loader);
    std::fs::remove_dir_all(&folder)?;
    assert_eq!(board.missing_models, ["parts/lost.stl"]);

    let mut scene = Scene3dData::default();
    let over = Pose {
        position: [0.5, -0.25, 7.0],
        rotation: [180.0, 0.0, 10.0],
    };
    scene.append(&board, &Transform::IDENTITY, LOWER, 0)?;
    scene.append(&board, &over.transform()?, UPPER, 3)?;
    let below = Pose::at([0.0, 0.0, -4.0]);
    scene.append(&case()?, &below.transform()?, CASE, 6)?;
    scene.set_instance_pivot(UPPER, [1.0, 2.0, 0.5])?;
    // The scene of one board tells which models are missing, and a host brings that along.
    scene.missing_models.clone_from(&board.missing_models);
    Ok(scene)
}

fn text(scene: &Scene3dData) -> Result<String, Failure> {
    Ok(serde_json::to_string(&scene.snapshot()?)?)
}

fn read(text: &str) -> Result<Scene3dData, Failure> {
    Ok(serde_json::from_str::<SceneSnapshot>(text)?.restore()?)
}

type Struck = Option<(MeshId, Option<usize>, u32, f64)>;

/// What a ray along Z meets first: the mesh, its component in the scene, the triangle and the distance.
fn struck(scene: &Scene3dData, [x, y]: [f64; 2], from: f64) -> Struck {
    let all = scene.meshes.iter().map(|mesh| Candidate::<()> {
        mesh,
        clip: None,
        cut_face: false,
        parts: Vec::new(),
    });
    let direction = [0.0, 0.0, -from.signum()];
    let (distance, spot, on) = Picker::default().place(all, [x, y, from], direction)?;
    Some((on.mesh.id, on.mesh.component, spot.triangle, distance))
}

fn assert_same(now: &Scene3dData, before: &Scene3dData) {
    assert_eq!(now.meshes.len(), before.meshes.len());
    for (a, b) in now.meshes.iter().zip(&before.meshes) {
        assert_eq!((a.id, &a.name, a.component), (b.id, &b.name, b.component));
        assert!(
            a.vertices == b.vertices && a.indices == b.indices,
            "{}",
            a.id
        );
        assert_eq!(a.transform, b.transform, "{}", a.id);
        assert_eq!(a.bounds, b.bounds, "{}", a.id);
        assert_eq!((a.color, a.surface), (b.color, b.surface), "{}", a.id);
        assert_eq!((a.metallic, a.roughness), (b.metallic, b.roughness));
        assert_eq!((a.layer, a.requires), (b.layer, b.requires), "{}", a.id);
    }
    assert_eq!(now.bounds, before.bounds);
    assert_eq!(
        (now.origin, now.thickness),
        (before.origin, before.thickness)
    );
    assert_eq!(now.components, before.components);
    assert_eq!(now.missing_models, before.missing_models);
    assert_eq!(now.revision(), before.revision());
    assert_eq!(now.arrangement(), before.arrangement());
    assert_eq!(now.instances(), before.instances());
    for i in before.instances() {
        assert_eq!(now.instance_pose(i), before.instance_pose(i));
        assert_eq!(now.instance_transform(i), before.instance_transform(i));
        assert_eq!(now.instance_pivot(i), before.instance_pivot(i));
        assert_eq!(now.instance_revision(i), before.instance_revision(i));
        assert_eq!(now.instance_own_bounds(i), before.instance_own_bounds(i));
    }
    for component in 0..8 {
        let sides = [now, before].map(|scene| scene.mounted_side(component));
        assert_eq!(sides[0], sides[1], "{component}");
    }
}

/// PV-V3D-8.1, PV-V3D-8.3
#[test]
fn an_assembly_comes_back_without_its_files() -> Result<(), Failure> {
    let before = assembly("whole")?;
    let now = read(&text(&before)?)?;
    assert_same(&now, &before);
    assert_ne!(now.generation(), before.generation(), "the view uploads it");
    assert_eq!(now.mounted_side(REAR), Some(Side::Bottom));
    assert_eq!(now.mounted_side(REAR + 3), Some(Side::Top), "turned over");
    // The two boards have one set of buffers, as before.
    let shares = |scene: &Scene3dData| {
        let own = scene.meshes.iter().filter(|m| m.id.instance == LOWER);
        own.filter(|m| {
            let other = MeshId {
                instance: UPPER,
                ..m.id
            };
            let other = scene.mesh(other);
            other.is_some_and(|other| Arc::ptr_eq(&m.vertices, &other.vertices))
        })
        .count()
    };
    assert!(shares(&before) > 5);
    assert_eq!(shares(&now), shares(&before));
    // Saving it again gives the same file.
    assert_eq!(text(&now)?, text(&before)?);
    Ok(())
}

/// PV-V3D-8.3
#[test]
fn picks_and_features_of_a_restored_assembly_are_the_same() -> Result<(), Failure> {
    let before = assembly("picks")?;
    let now = read(&text(&before)?)?;
    let lower = |component| (LOWER, component);
    let upper = |component| (UPPER, component);
    // From above the upper board is seen, from below the case; its floor hides the rest.
    let (above, below) = (50.0, -50.0);
    for (at, from, on) in [
        ([6.0, 0.5], above, upper(Some(REAR))),
        ([-3.0, -3.0], above, upper(None)),
        ([0.0, 0.0], below, (CASE, None)),
        // Through the hole of the upper board, on the lower one.
        ([1.021, -3.204], above, lower(None)),
        ([11.5, 0.0], above, (CASE, None)),
    ] {
        let found = struck(&now, at, from);
        assert_eq!(found, struck(&before, at, from), "{at:?}");
        let (mesh, ..) = found.ok_or("the ray misses")?;
        assert_eq!((mesh.instance, mesh.component), on, "{at:?}");
    }
    // Through the hole of the lower board alone nothing is met.
    let alone = now.filtered(|m| m.id.instance == LOWER);
    assert_eq!(struck(&alone, [0.0, 3.0], above), None);
    let rear = struck(&alone, [6.0, -1.0], below).ok_or("no rear part")?;
    assert_eq!((rear.0.component, rear.1), (Some(REAR), Some(REAR)));
    let front = struck(&alone, [-6.0, -1.0], above).ok_or("no front part")?;
    assert_eq!((front.0.component, front.1), (Some(FRONT), Some(FRONT)));

    // Names that were saved before are found, at the same places.
    let mut known = Features::default();
    for instance in [LOWER, UPPER, CASE] {
        for feature in Features::default().all(&before, instance)? {
            let name = feature.id.to_string().parse()?;
            let found: Feature = known.get(&now, name)?;
            assert_eq!(found, feature);
        }
    }
    Ok(())
}

/// PV-V3D-8.3
#[test]
fn clearances_of_a_restored_assembly_are_the_same() -> Result<(), Failure> {
    let before = assembly("clearances")?;
    let mut now = read(&text(&before)?)?;
    let settings = Settings {
        gap: 5.0,
        ..Settings::default()
    };
    let near = |scene: &Scene3dData| -> Result<_, Failure> {
        let found = clearances(scene, settings, &|_| true)?;
        let pairs = found.report.pairs.iter().map(|pair| {
            let bodies = pair.bodies.map(|b| found.body(b));
            (bodies, pair.class, pair.separation)
        });
        Ok(pairs.collect::<Vec<_>>())
    };
    assert!(near(&before)?.len() > 3);
    assert_eq!(near(&now)?, near(&before)?);

    // The rear part of the lower board over the floor of the case.
    let gap = |scene: &Scene3dData| -> Result<f64, Failure> {
        let rear = BodyId::part(scene, LOWER, BodyPart::Component(REAR));
        let floor = BodyId::part(scene, CASE, BodyPart::Whole);
        let bodies = [rear, floor].into_iter().flatten().map(Subject::Body);
        let query = Query::new(Quantity::Clearance, bodies);
        let mut features = Features::default();
        Ok(Measurer::default()
            .measure(scene, &mut features, &query)?
            .value)
    };
    let was = gap(&before)?;
    assert!((was - 1.15).abs() < 0.05, "{was}");
    assert_eq!(gap(&now)?, was);
    // It is a scene like any other: it can be moved.
    now.set_instance_pose(CASE, Pose::at([0.0, 0.0, -4.5]))?;
    assert!((gap(&now)? - was - 0.5).abs() < 1e-5);
    Ok(())
}

/// PV-V3D-8.4: the layers and parts that were left out are still counted.
#[test]
fn a_scene_without_some_of_its_parts_comes_back_so() -> Result<(), Failure> {
    let whole = assembly("filtered")?;
    let is_rear = |id: MeshId| id.instance == LOWER && id.component == Some(REAR);
    let mut before = whole.filtered(|m| !is_rear(m.id) && m.id.instance != CASE);
    let mut now = read(&text(&before)?)?;
    assert_same(&now, &before);
    assert_eq!(now.bounds, whole.bounds);
    for scene in [&mut now, &mut before] {
        scene.set_instance_pose(LOWER, Pose::at([0.0, 40.0, 0.0]))?;
    }
    assert_same(&now, &before);

    // Also what is on the laminate of a board that is instance 0.
    let mut one = Scene3dData::build(
        &board(),
        &SceneOptions::default(),
        &mut MemoryModels::default(),
    );
    one = one.filtered(|m| m.surface == ecad_scene::Surface::Laminate);
    one.append(&case()?, &Pose::at([0.0, 0.0, -4.0]).transform()?, 1, 9)?;
    let now = read(&text(&one)?)?;
    assert_same(&now, &one);
    let bare =
        |scene: &Scene3dData| -> Result<_, Failure> { Ok(Features::default().all(scene, 0)?) };
    assert_eq!(bare(&now)?, bare(&one)?);
    Ok(())
}

/// PV-V3D-8.4
#[test]
fn an_assembly_is_saved_where_it_was_before_a_drag() -> Result<(), Failure> {
    let rest = assembly("drag")?;
    let mut dragged = rest.clone();
    let away = Pose::at([0.0, 80.0, 0.0]);
    dragged.place_instance(UPPER, away.transform()?, away, false)?;
    assert_ne!(dragged.arrangement(), rest.arrangement());
    let now = read(&text(&dragged)?)?;
    assert_same(&now, &rest);
    assert_eq!(dragged.instance_pose(UPPER), Some(away), "not changed");
    Ok(())
}

/// PV-V3D-8.5
#[test]
fn the_reason_for_a_missing_model_is_saved() -> Result<(), Failure> {
    let mut damaged = board();
    damaged.components[FRONT].models = vec![Model3d::from_path("a.step")];
    let mut models = MemoryModels::default();
    models
        .files
        .insert("a.step".into(), Arc::new(b"no STEP".into()));
    let before = Scene3dData::build(&damaged, &SceneOptions::default(), &mut models);
    let now = read(&text(&before)?)?;
    assert_same(&now, &before);
    let lost = now.missing_reason("parts/lost.stl");
    assert_eq!(lost, Some(ModelError::NotFound));
    let reason = now.missing_reason("a.step").ok_or("no reason")?;
    assert_ne!(reason, ModelError::NotFound);
    assert_eq!(before.missing_reason("a.step"), Some(reason));
    Ok(())
}

/// PV-V3D-8.6
#[test]
fn a_restored_mesh_leads_to_the_file_of_its_model() -> Result<(), Failure> {
    let files = [("a.stl", [4.0, 3.0, 1.5]), ("b.stl", [1.0, 1.0, 3.0])];
    let mut models = MemoryModels::default();
    for (name, size) in files {
        let bytes = Arc::new(block(size).into_bytes());
        models.files.insert(name.into(), bytes);
    }
    let mut board = board();
    board.components[FRONT].models = files.map(|(name, _)| Model3d::from_path(name)).into();
    let before = Scene3dData::build(&board, &SceneOptions::default(), &mut models);
    let now = read(&text(&before)?)?;

    let source = |mesh: &ecad_scene::CpuMesh| {
        let component = board.components.get(mesh.id.component?)?;
        component.models.iter().find_map(|model| {
            let decode = |bytes: &[u8], format| {
                let model = PreparedModel::from(read_bytes(bytes, format)?);
                Ok((model, Revision::of(bytes)))
            };
            let (model, revision) = models.try_load_with(model, decode).ok()?;
            model.has(mesh).then_some(revision)
        })
    };
    let own = now.meshes.iter().filter(|m| m.component == Some(FRONT));
    let found: Vec<_> = own.map(source).collect();
    let expected = files.map(|(_, size)| Some(Revision::of(block(size).as_bytes())));
    assert_eq!(found, expected);
    Ok(())
}

/// PV-V3D-8.7
#[test]
fn a_new_scene_never_has_the_revision_of_a_restored_one() -> Result<(), Failure> {
    let mut saved = assembly("revisions")?.snapshot()?;
    // Another process was further.
    saved.revision += 1000;
    let expected = saved.revision;
    assert_eq!(saved.restore()?.revision(), expected);
    let new = case()?;
    assert!(new.revision() > expected);
    // JavaScript keeps whole numbers up to here.
    assert!(new.revision() < 1 << 53);
    Ok(())
}

fn refused(saved: &SceneSnapshot, change: impl Fn(&mut SceneSnapshot)) -> Option<SnapshotError> {
    let mut changed = saved.clone();
    change(&mut changed);
    changed.restore().err()
}

/// PV-V3D-8.2
#[test]
fn a_damaged_snapshot_is_refused_with_the_reason() -> Result<(), Failure> {
    let saved = assembly("damaged")?.snapshot()?;
    assert_eq!(refused(&saved, |_| {}), None);
    let schema = refused(&saved, |s| s.schema = 2);
    let expected = SnapshotError::Schema { found: 2, known: 1 };
    assert_eq!(schema, Some(expected));

    let is_index = |e| matches!(e, Some(SnapshotError::Index(_)));
    assert!(is_index(refused(&saved, |s| s.meshes[0].geometry = 9999)));
    assert!(is_index(refused(&saved, |s| {
        let mut indices = s.geometry[0].indices.to_vec();
        indices[4] = (s.geometry[0].vertices.len() / 6) as u32;
        s.geometry[0].indices = indices.into();
    })));

    let is_not_finite = |e| matches!(e, Some(SnapshotError::NotFinite(_)));
    let infinite: [fn(&mut SceneSnapshot); 9] = [
        |s| {
            let mut vertices = s.geometry[0].vertices.to_vec();
            vertices[7] = f32::NAN;
            s.geometry[0].vertices = vertices.into();
        },
        |s| s.origin[1] = f32::INFINITY,
        |s| s.thickness = f32::NAN,
        |s| s.bounds = Some(([f32::NEG_INFINITY; 3], [0.0; 3])),
        |s| s.meshes[1].transform[12] = f32::NAN,
        |s| s.meshes[1].color[3] = f32::NAN,
        |s| s.instances[1].placement[13] = f64::NAN,
        |s| s.instances[1].pivot[0] = f64::INFINITY,
        |s| s.instances[0].parts[0].transform[0] = f32::INFINITY,
    ];
    for (i, change) in infinite.into_iter().enumerate() {
        let found = refused(&saved, change);
        assert!(is_not_finite(found), "{i}: {found:?}");
    }

    let contradicts = |e| matches!(e, Some(SnapshotError::Contradiction(_)));
    let wrong: [fn(&mut SceneSnapshot); 11] = [
        |s| s.geometry[0].indices = [0, 1].into(),
        |s| s.geometry[0].vertices = [0.0; 7].into(),
        |s| s.meshes[1].id = s.meshes[0].id,
        |s| s.bounds = Some(([1.0; 3], [0.0; 3])),
        |s| s.instances[1].instance = s.instances[0].instance,
        |s| s.instances[1].instance = 0,
        |s| s.instances[0].parts[0].id.instance = UPPER,
        |s| s.instances[0].parts[0].id = s.instances[0].parts[1].id,
        |s| s.instances[1].placement = [0.0; 16],
        |s| s.instances[1].placement[12] += 0.01,
        |s| s.instances[1].pose = Some(Pose::at([1e30, 0.0, 0.0])),
    ];
    for (i, change) in wrong.into_iter().enumerate() {
        let found = refused(&saved, change);
        assert!(contradicts(found), "{i}: {found:?}");
    }

    // A scene that a host has damaged is not saved in the first place.
    let mut scene = case()?;
    scene.meshes[0].indices = [0, 1, 9999].into();
    assert_eq!(
        scene.snapshot(),
        Err(SnapshotError::Index("a corner of a triangle"))
    );
    Ok(())
}

/// PV-V3D-8.1
#[test]
fn an_empty_scene_comes_back() -> Result<(), Failure> {
    let nothing = Scene3dData::assembled([])?;
    assert_same(&read(&text(&nothing)?)?, &nothing);
    let none = case()?.filtered(|_| false);
    let now = read(&text(&none)?)?;
    assert_same(&now, &none);
    Ok(())
}

fn analysis_text(analysis: &Analysis) -> Result<String, Failure> {
    Ok(serde_json::to_string(&analysis.snapshot()?)?)
}

/// PV-SOLID-8.1
#[test]
fn conductors_come_back_with_the_names_of_their_solids() -> Result<(), Failure> {
    let before = build(&board(), &AnalysisOptions::default());
    let saved: AnalysisSnapshot = serde_json::from_str(&analysis_text(&before)?)?;
    let now = saved.restore()?;
    assert_eq!(now, before);
    // The via joins the two tracks of its net, and the other track is apart.
    let conductor = |layer: &str, net| {
        let own = now.conductors.iter().position(|c| {
            c.nets == [net]
                && c.solids.iter().any(|i| {
                    let id = now.solids.get(*i).map(|s| s.id.to_string());
                    id.is_some_and(|id| id.contains(layer))
                })
        });
        own.ok_or(format!("no copper of net {net} on {layer}"))
    };
    let top = conductor("top_copper", 0)?;
    assert_eq!(top, conductor("bottom_copper", 0)?);
    assert_ne!(top, conductor("top_copper", 1)?);
    Ok(())
}
