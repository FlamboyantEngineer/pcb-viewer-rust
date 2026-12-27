//! An assembly with its analysis in one file, opened again where the board and its models are not.
//!
//! `python3 scripts/clean-build.py run --locked -p ecad-scene --example offline --features serde,step`

use std::sync::Arc;

use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelFormat, Net, Track};
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::layer::{Layer, Side};
use ecad_scene::assembly::{Features, Pose};
use ecad_scene::measure::{BodyId, BodyPart, Measurer, Quantity, Query, Subject};
use ecad_scene::{CpuMesh, MemoryModels, PreparedModel, Scene3dData, SceneSnapshot};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::analysis::{AnalysisOptions, AnalysisSnapshot, build};
use pcb_scene3d::feature::Revision;
use pcb_scene3d::loaders::read_bytes;
use serde::{Deserialize, Serialize};

type Failure = Box<dyn std::error::Error>;

const TRAY: &[u8] = include_bytes!("../tests/models/tray.step");
const MODEL: &str = "models/tray.step";
const LOWER: u32 = 1;
const UPPER: u32 = 2;

/// What this host keeps in one file.
#[derive(Serialize, Deserialize)]
struct Saved {
    scene: SceneSnapshot,
    /// The two boards are the same, so one analysis is enough.
    analysis: AnalysisSnapshot,
    /// The revision of each model file of each component of the board, by which the host finds the file.
    models: Vec<Vec<Revision>>,
}

/// 40 × 30 mm with a part on the bottom, whose model is a STEP file, and a track.
fn board() -> Board {
    let at = Point::from_mm;
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(at(-20.0, -15.0), at(20.0, 15.0))],
        nets: vec![Net {
            name: "SIG".into(),
            class: None,
        }],
        tracks: vec![Track {
            layer: Layer::TOP_COPPER,
            width: mm(0.3),
            shape: Shape::Line {
                start: at(-10.0, 0.0),
                end: at(10.0, 0.0),
            },
            net: Some(0),
            component: None,
        }],
        components: vec![Component {
            side: Side::Bottom,
            models: vec![Model3d::from_path(MODEL)],
            ..Component::default()
        }],
        ..Board::default()
    }
}

/// Builds the assembly from its files and gives the text to be saved.
fn save(files: &MemoryModels) -> Result<String, Failure> {
    let board = board();
    let part = Scene3dData::build(&board, &SceneOptions::default(), &mut files.clone());
    let mut scene = Scene3dData::default();
    for (instance, z) in [(LOWER, 0.0), (UPPER, 12.0)] {
        let place = Pose::at([0.0, 0.0, z]).transform()?;
        scene.append(&part, &place, instance, 0)?;
    }
    let revision = |model: &Model3d| {
        // The file that is read is the one that the scene shows, whatever the board calls it.
        let decode = |bytes: &[u8], format| read_bytes(bytes, format).map(|_| Revision::of(bytes));
        files.try_load_with(model, decode)
    };
    let models = board.components.iter().map(|component| {
        let own = component.models.iter();
        own.map(revision).collect::<Result<Vec<_>, _>>()
    });
    Ok(serde_json::to_string(&Saved {
        scene: scene.snapshot()?,
        analysis: build(&board, &AnalysisOptions::default()).snapshot()?,
        models: models.collect::<Result<_, _>>()?,
    })?)
}

/// The least distance between the lower board and the part under the upper one.
fn gap(scene: &Scene3dData) -> Result<f64, Failure> {
    let board = BodyId::part(scene, LOWER, BodyPart::Board);
    let part = BodyId::part(scene, UPPER, BodyPart::Component(0));
    let bodies = [board, part].into_iter().flatten().map(Subject::Body);
    let query = Query::new(Quantity::Clearance, bodies);
    let measured = Measurer::default().measure(scene, &mut Features::default(), &query)?;
    Ok(measured.value)
}

fn main() -> Result<(), Failure> {
    let mut files = MemoryModels::default();
    files.files.insert(MODEL.into(), Arc::new(TRAY.to_vec()));
    let text = save(&files)?;
    drop(files);
    println!("saved {} kB", text.len() / 1024);

    // From here on there is only the text.
    let saved: Saved = serde_json::from_str(&text)?;
    let scene = saved.scene.restore()?;
    let analysis = saved.analysis.restore()?;
    println!(
        "restored {} meshes in instances {:?}, {} solids in {} conductors",
        scene.meshes.len(),
        scene.instances(),
        analysis.solids.len(),
        analysis.conductors.len()
    );
    println!("the tray is {:.2} mm over the lower board", gap(&scene)?);

    // Which file a mesh is from: that of its component, or the one of several that has it.
    let tray = PreparedModel::from(read_bytes(TRAY, ModelFormat::Step)?);
    let is_tray = |mesh: &&CpuMesh| tray.has(mesh);
    let mesh = scene.meshes.iter().find(is_tray).ok_or("no tray")?;
    let own = mesh.id.component.and_then(|c| saved.models.get(c));
    let revision = own.and_then(|own| own.first()).ok_or("no file")?;
    println!("mesh {} is from the file {revision}", mesh.id);
    assert_eq!(*revision, Revision::of(TRAY));
    Ok(())
}
