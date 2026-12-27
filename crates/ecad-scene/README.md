# ecad-scene

3D scenes of boards and models without a window: placed instances, the camera, clipping and sections,
picking, alignment by faces and edges, measuring, and clearances. It depends on no user interface and no
graphics library, so a service or an agent gets the same numbers as a person in front of the view.
`ecad-egui` draws these scenes and has the same types under its own paths.

This places a plug on a socket by their faces and measures what is between them:

```rust
use ecad_scene::assembly::{Alignment, Feature, Features, Pose, Relation, Shape, align};
use ecad_scene::contact::clearances;
use ecad_scene::measure::{BodyId, BodyPart, Measurer, Quantity, Query, Subject};
use ecad_scene::{MemoryModels, Scene3dData};
use pcb_scene3d::{Material, Scene, mesh::Mesh};

/// A block that stands on the middle of its underside, in millimetres.
fn block(x: f64, y: f64, height: f64) -> Scene3dData {
    let (x, y) = (x / 2.0, y / 2.0);
    let mut mesh = Mesh::new("block", 0);
    mesh.prism(&[vec![[-x, -y], [x, -y], [x, y], [-x, y]]], 0.0, height);
    let scene = Scene {
        materials: vec![Material::from_srgb_f32("plastic", [0.2, 0.2, 0.2, 1.0], 0.0, 0.6)],
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &ecad_model::Board::default(), &mut MemoryModels::default())
}

/// The face of a part that looks along Z, up with 1 and down with -1.
fn face(all: Vec<Feature>, up: f64) -> Option<Feature> {
    let looks = |f: &Feature| f.shape.normal().is_some_and(|n| n[2] * up > 0.999);
    all.into_iter()
        .find(|f| matches!(f.shape, Shape::Plane { .. }) && looks(f))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    const SOCKET: u32 = 1;
    const PLUG: u32 = 2;
    let mut scene = Scene3dData::default();
    let (at, above) = (Pose::at([0.0; 3]), Pose::at([3.0, 1.0, 12.0]));
    scene.append(&block(20.0, 10.0, 4.0), &at.transform()?, SOCKET, 0)?;
    scene.append(&block(8.0, 6.0, 5.0), &above.transform()?, PLUG, 0)?;

    // The underside of the plug goes 0.2 mm over the top of the socket. Its place along that face stays.
    let mut features = Features::default();
    let top = face(features.all(&scene, SOCKET)?, 1.0).ok_or("the socket has no top")?;
    let under = face(features.all(&scene, PLUG)?, -1.0).ok_or("the plug has no underside")?;
    let how = Alignment::new(Relation::Mate).with_offset(0.2);
    let pivot = scene.instance_pivot(PLUG).ok_or("the plug has no pivot")?;
    let placed = align(&above, pivot, &under.shape, &top.shape, how)?;
    scene.set_instance_pose(PLUG, placed)?;

    // The least distance between the two bodies.
    let body = |instance| BodyId::part(&scene, instance, BodyPart::Whole).map(Subject::Body);
    let query = Query::new(Quantity::Clearance, [body(SOCKET), body(PLUG)].into_iter().flatten());
    let measured = Measurer::default().measure(&scene, &mut features, &query)?;
    assert!((measured.value - 0.2).abs() < 1e-5);

    // All pairs of instances that are nearer than 0.5 mm.
    let settings = pcb_scene3d::contact::Settings { gap: 0.5, ..Default::default() };
    let near = clearances(&scene, settings, &|_| true)?;
    assert_eq!(near.report.pairs.len(), 1);

    // Names go into files and messages as text.
    assert_eq!(top.id.to_string().parse(), Ok(top.id));
    Ok(())
}
```

A name of a face or an edge that was saved holds for the same triangles and the same `Features::VERSION`.
Its [specification](../../specs/ASSEMBLY.md) says how a host checks both.

[`examples/offline.rs`](examples/offline.rs) saves two boards and their analysis in one file with
`Scene3dData::snapshot`, and measures between them where neither the board nor its models are.

| Feature | What it adds |
| --- | --- |
| `serde` | Saves and reads cameras, layers, poses, clips, sections, dimensions, features, names, materials and whole scenes, and writes clearances |
| `step` | Loads STEP models |
| `glb` | Writes a scene as glTF binary for other programs |
| `picture` | Draws a scene without a graphics card |
| `liberation-fonts` | Outline text of a board in Liberation Sans and Serif |

- Specifications: [assemblies](../../specs/ASSEMBLY.md), [measurement](../../specs/MEASURE.md),
  [contacts](../../specs/CONTACTS.md), [3D view](../../specs/VIEW-3D.md),
  [sections](../../specs/FIELDS-SECTIONS.md)
- Part of [PCB Viewer Rust](../../README.md).

Licensed under [MIT](../../LICENSE-MIT) or [Apache-2.0](../../LICENSE-APACHE), at your option.
