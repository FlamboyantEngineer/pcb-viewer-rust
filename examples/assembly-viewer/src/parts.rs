//! The geometry of the example: an imported board and two simple bodies made here.

use std::f64::consts::TAU;

use ecad_egui::assembly::{FeatureKind, Pose, Shape, SuppliedFeature};
use ecad_egui::scene3d::Scene3dData;
use ecad_field::FieldError;
use ecad_model::{Board, Design};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::mesh::{Mesh, Xy, circle};
use pcb_scene3d::{Material, Scene, SceneOptions, build_scene};

use crate::document::Part;

/// An `ecad-model` design as JSON. `examples/boards/README.md` tells where it comes from.
const SNAPSHOT: &str = include_str!("../../boards/sensor-module.json");

/// The first copy of the board.
pub const BOARD_1: u32 = 1;
/// The second copy of the board.
pub const BOARD_2: u32 = 2;
/// The enclosure.
pub const ENCLOSURE: u32 = 3;
/// The standoff.
pub const STANDOFF: u32 = 4;

/// The height of the standoff and the radii of its outside and of its bore, millimetres.
const POST: [f64; 3] = [5.0, 2.5, 1.1];

/// Why the scene cannot be made.
#[derive(Debug)]
pub enum SceneError {
    /// The snapshot is not a design as JSON.
    Json(serde_json::Error),
    /// The design has no board.
    NoBoard,
    /// An instance cannot be placed.
    Place(FieldError),
}

impl std::fmt::Display for SceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(error) => write!(f, "the board snapshot cannot be read: {error}"),
            Self::NoBoard => write!(f, "the snapshot has no board"),
            Self::Place(error) => write!(f, "an instance cannot be placed: {error}"),
        }
    }
}

impl std::error::Error for SceneError {}

fn rectangle(x: f64, y: f64) -> Vec<Xy> {
    vec![[-x, -y], [x, -y], [x, y], [-x, y]]
}

fn body(mesh: Mesh, color: [f32; 4], metallic: f32) -> Scene3dData {
    let scene = Scene {
        materials: vec![Material::from_srgb_f32("body", color, metallic, 0.45)],
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels)
}

/// An open box around a board, with its frame in the middle of its floor.
fn enclosure() -> Scene3dData {
    let (outer, inner) = (rectangle(21.0, 14.5), rectangle(19.0, 12.5));
    let mut mesh = Mesh::new("enclosure", 0);
    mesh.wall(&outer, -2.0, 11.0, true);
    mesh.wall(&inner, 0.0, 11.0, false);
    mesh.flat(&[outer.clone(), inner.clone()], 11.0, true);
    mesh.flat(&[inner], 0.0, true);
    mesh.flat(&[outer], -2.0, false);
    body(mesh, [0.42, 0.45, 0.52, 1.0], 0.1)
}

/// A round post with a bore, with its frame in the middle of its foot.
fn standoff() -> Scene3dData {
    let [height, outside, bore] = POST;
    let mut mesh = Mesh::new("standoff", 0);
    let ring = |radius| circle([0.0, 0.0], radius, 48);
    mesh.prism(&[ring(outside), ring(bore)], 0.0, height);
    body(mesh, [0.86, 0.72, 0.42, 1.0], 0.9)
}

/// What a host knows about the standoff from its drawing: the rim of the bore at the top. The viewer
/// calls such a feature exact, and those it finds in triangles inferred.
pub fn standoff_features() -> Vec<SuppliedFeature> {
    let [height, _, bore] = POST;
    let rim = (0..=48).map(|i| {
        let angle = f64::from(i) / 48.0 * TAU;
        [bore * angle.cos(), bore * angle.sin(), height]
    });
    vec![SuppliedFeature {
        number: 1,
        kind: FeatureKind::Edge,
        shape: Shape::Circle {
            center: [0.0, 0.0, height],
            axis: [0.0, 0.0, 1.0],
            radius: bore,
        },
        triangles: Vec::new(),
        outline: vec![rim.collect()],
    }]
}

/// The scene with all four instances, and the parts of the document. The scene has no board of its
/// own, so that every instance can be moved.
///
/// # Errors
/// [`SceneError`] when the snapshot holds no board.
pub fn scene() -> Result<(Scene3dData, Vec<Part>), SceneError> {
    let design: Design = serde_json::from_str(SNAPSHOT).map_err(SceneError::Json)?;
    let board = design.board.ok_or(SceneError::NoBoard)?;
    let built = build_scene(&board, &SceneOptions::default());
    let all = Scene3dData::from_scene(&built, &board, &mut NoModels);
    // The boxes that stand for mounting holes and test points would cover them.
    let has_body = |c: usize| {
        let pads = board.pads.iter().filter(|p| p.component == Some(c));
        pads.count() > 1
    };
    let one = all.filtered(|mesh| mesh.component.is_none_or(has_body));
    let count = board.components.len();
    let (enclosure, standoff) = (enclosure(), standoff());
    let mut scene = Scene3dData::default();
    let mut parts = Vec::new();
    for (instance, name, data, position) in [
        (BOARD_1, "Board 1", &one, [-20.0, 20.0, 0.0]),
        (BOARD_2, "Board 2", &one, [20.0, 20.0, 0.0]),
        (ENCLOSURE, "Enclosure", &enclosure, [0.0, -16.0, 0.0]),
        (STANDOFF, "Standoff", &standoff, [32.0, -12.0, 0.0]),
    ] {
        let pose = Pose::at(position);
        let place = pose.transform().map_err(SceneError::Place)?;
        let first = count * instance as usize;
        (scene.append(data, &place, instance, first)).map_err(SceneError::Place)?;
        parts.push(Part {
            instance,
            name,
            pose,
            locked: false,
        });
    }
    Ok((scene, parts))
}
