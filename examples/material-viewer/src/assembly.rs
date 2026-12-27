//! The scene: two copies of a small board, the first one in a metal housing with a gasket and a lid.
//! All of it is made here, so every dimension is known.

use ecad_egui::Scene3dData;
use ecad_field::{FieldError, Transform};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelSource, Pad, Track};
use ecad_model::geometry::{Color, Contour, Point, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelLoader};
use pcb_scene3d::mesh::{Mesh, Xy, circle, rectangle};
use pcb_scene3d::{Material, SceneOptions, build_scene};

/// Half the size of the chip's body, and its height.
const CHIP: f64 = 6.0;
const CHIP_HEIGHT: f64 = 1.4;
/// Half the outer and inner size of the housing.
pub const OUTER: Xy = [24.0, 19.0];
const INNER: Xy = [21.5, 16.5];
/// Heights: the bottom, the floor, the rim and the top of the gasket.
const BOTTOM: f64 = -5.0;
const FLOOR: f64 = -4.0;
const RIM: f64 = 3.0;
/// Where the gasket ends and the lid begins.
pub const LID: f64 = 3.6;
/// The corners the board stands on, and the radius of the bosses there.
pub const BOSSES: [Xy; 4] = [[-17.0, -12.0], [17.0, -12.0], [17.0, 12.0], [-17.0, 12.0]];
pub const BOSS: f64 = 2.0;
/// Where the second board is, and its number.
pub const COPY: u32 = 1;
const COPY_AT: Xy = [50.0, 0.0];

/// The assembly with what cannot be read from its meshes.
#[derive(Debug, Clone)]
pub struct Assembly {
    /// The scene.
    pub data: Scene3dData,
    /// How many triangles of the mesh `housing` are metal. The rest are the gasket: the two are one
    /// mesh, as in a model that was exported in one piece.
    pub metal: u32,
    /// The height of the bosses, on which the board stands, and of the top of the chip.
    pub board_bottom: f64,
    /// See [`Self::board_bottom`].
    pub chip_top: f64,
}

/// A rectangle around the origin.
fn around([x, y]: Xy) -> Vec<Xy> {
    rectangle([-x, -y], [x, y])
}

fn block(mesh: &mut Mesh, from: Xy, to: Xy, low: f64, high: f64) {
    mesh.prism(&[rectangle(from, to)], low, high);
}

/// The models of the board, by the name of their file.
struct Models;

impl ModelLoader for Models {
    fn try_load(&mut self, model: &Model3d) -> Result<LoadedModel, ModelError> {
        let ModelSource::Path { path } = &model.source else {
            return Err(ModelError::NotFound);
        };
        let colors = [
            Material::srgb("body", Color::rgb(38, 38, 42), 0.0, 0.7),
            Material::srgb("metal", Color::rgb(190, 192, 196), 0.8, 0.4),
            Material::srgb("ceramic", Color::rgb(182, 142, 96), 0.0, 0.6),
        ];
        let meshes = match path.as_str() {
            "chip" => chip(),
            "capacitor" => {
                let mut body = Mesh::new("dielectric", 2);
                block(&mut body, [-1.2, -0.8], [1.2, 0.8], 0.0, 1.2);
                let mut ends = Mesh::new("terminals", 1);
                block(&mut ends, [-1.6, -0.8], [-1.2, 0.8], 0.0, 1.2);
                block(&mut ends, [1.2, -0.8], [1.6, 0.8], 0.0, 1.2);
                vec![body, ends]
            }
            _ => return Err(ModelError::NotFound),
        };
        Ok(LoadedModel {
            materials: colors.into(),
            meshes,
        })
    }
}

/// A chip in a package: the moulded body, the die in it and the leads.
fn chip() -> Vec<Mesh> {
    let mut body = Mesh::new("mould", 0);
    block(&mut body, [-CHIP; 2], [CHIP; 2], 0.15, CHIP_HEIGHT);
    let mut die = Mesh::new("die", 1);
    block(&mut die, [-2.0; 2], [2.0; 2], 0.5, 0.8);
    let mut leads = Mesh::new("leads", 1);
    for k in -2..=2_i32 {
        let at = f64::from(k) * 2.0;
        for side in [-1.0, 1.0] {
            let (near, far) = (side * (CHIP - 1.0), side * (CHIP + 2.0));
            let (low, high) = (f64::min(near, far), f64::max(near, far));
            block(&mut leads, [low, at - 0.4], [high, at + 0.4], 0.0, 0.3);
            block(&mut leads, [at - 0.4, low], [at + 0.4, high], 0.0, 0.3);
        }
    }
    vec![body, die, leads]
}

fn point([x, y]: Xy) -> Point {
    Point::new(mm(x), mm(y))
}

fn board() -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 4,
        outlines: vec![Contour::rect(point([-20.0, -15.0]), point([20.0, 15.0]))],
        ..Board::default()
    };
    let part = |designator: &str, at: Xy, model: &str| Component {
        designator: designator.into(),
        position: point(at),
        models: vec![Model3d::from_path(model)],
        ..Component::default()
    };
    b.components = vec![
        part("U1", [-4.0, 0.0], "chip"),
        part("C1", [12.0, 5.0], "capacitor"),
        part("C2", [12.0, -5.0], "capacitor"),
    ];
    let pad = |component: Option<usize>, at: Xy, size: Xy, layer: Layer| Pad {
        component,
        position: point(at),
        size: Size::new(mm(size[0]), mm(size[1])),
        copper: Some(LayerSpan {
            from: layer,
            to: layer,
        }),
        mask: [true; 2],
        ..Pad::default()
    };
    for k in -2..=2_i32 {
        let at = f64::from(k) * 2.0;
        for side in [-7.2, 7.2] {
            let top = Layer::TOP_COPPER;
            b.pads.push(pad(Some(0), [side - 4.0, at], [2.0, 1.0], top));
            b.pads.push(pad(Some(0), [at - 4.0, side], [1.0, 2.0], top));
        }
    }
    for (part, y) in [(1, 5.0), (2, -5.0)] {
        for x in [10.5, 13.5] {
            b.pads
                .push(pad(Some(part), [x, y], [1.2, 2.0], Layer::TOP_COPPER));
        }
    }
    for at in BOSSES {
        b.pads.push(pad(None, at, [4.0, 4.0], Layer::BOTTOM_COPPER));
    }
    for (layer, from, to) in [
        (Layer::TOP_COPPER, [3.2, 4.0], [10.5, 5.0]),
        (Layer::TOP_COPPER, [3.2, -4.0], [10.5, -5.0]),
        (Layer::Copper(1), [-16.0, 0.0], [16.0, 0.0]),
        (Layer::Copper(2), [0.0, -12.0], [0.0, 12.0]),
    ] {
        b.tracks.push(Track {
            layer,
            width: mm(0.8),
            shape: Shape::Line {
                start: point(from),
                end: point(to),
            },
            net: None,
            component: None,
            id: None,
        });
    }
    debug_assert!(b.components.iter().all(|c| c.side == Side::Top));
    b
}

/// The housing with its gasket, and how many triangles are the housing's.
fn housing(board_bottom: f64) -> (Mesh, u32) {
    let (outer, inner) = (around(OUTER), around(INNER));
    let bosses = BOSSES.map(|at| circle(at, BOSS, 32));
    let mut mesh = Mesh::new("housing", 0);
    mesh.flat(std::slice::from_ref(&outer), BOTTOM, false);
    mesh.wall(&outer, BOTTOM, RIM, true);
    mesh.flat(&[outer, inner.clone()], RIM, true);
    mesh.wall(&inner, FLOOR, RIM, false);
    let floor: Vec<Vec<Xy>> = std::iter::once(inner).chain(bosses.clone()).collect();
    mesh.flat(&floor, FLOOR, true);
    for boss in bosses {
        mesh.wall(&boss, FLOOR, board_bottom, true);
        mesh.flat(&[boss], board_bottom, true);
    }
    let metal = mesh.triangle_count() as u32;
    let ring = [OUTER.map(|v| v - 0.5), INNER.map(|v| v + 0.5)].map(around);
    mesh.prism(&ring, RIM, LID);
    (mesh, metal)
}

impl Assembly {
    /// Makes the assembly with a lid this thick, in millimetres.
    ///
    /// # Errors
    /// When the second board cannot be placed, which no thickness causes.
    pub fn new(lid: f64) -> Result<Self, FieldError> {
        let board = board();
        let mut scene = build_scene(&board, &SceneOptions::default());
        let one = Scene3dData::from_scene(&scene, &board, &mut Models);
        let board_bottom = one.bounds.0[2].into();
        let chip_top = one.components.get(&0).map_or(LID, |b| b.1[2].into());
        let first = scene.materials.len();
        for (name, color) in [
            ("housing", Color::rgb(168, 172, 178)),
            ("lid", Color::rgb(150, 156, 166)),
            ("gap pad", Color::rgb(118, 160, 190)),
        ] {
            let finish = if name == "gap pad" { 0.0 } else { 0.7 };
            scene
                .materials
                .push(Material::srgb(name, color, finish, 0.45));
        }
        let (mut case, metal) = housing(board_bottom);
        case.material = first;
        let mut cover = Mesh::new("lid", first + 1);
        cover.prism(&[around(OUTER)], LID, LID + lid);
        let mut pad = Mesh::new("gap pad", first + 2);
        block(&mut pad, [-9.0, -5.0], [1.0, 5.0], chip_top, LID);
        scene.meshes.extend([case, cover, pad]);
        let mut data = Scene3dData::from_scene(&scene, &board, &mut Models);
        let to = Transform::new([
            0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, COPY_AT[0], COPY_AT[1],
            0.0, 1.0,
        ])?;
        // The scene has no other instance, so the number is free.
        data.append(&one, &to, COPY, board.components.len())
            .map_err(|_| FieldError::Range)?;
        Ok(Self {
            data,
            metal,
            board_bottom,
            chip_top,
        })
    }
}
