//! The bodies on the bench, made from the dimensions that are measured again.

use std::f64::consts::PI;

use ecad_egui::assembly::Pose;
use ecad_egui::scene3d::Scene3dData;
use ecad_field::{FieldError, Transform};
use ecad_model::Board;
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::math::{mul, rotate_y, rotate_z, translate};
use pcb_scene3d::mesh::{Mesh, circle};
use pcb_scene3d::{Material, Scene};

/// Two copies of a block of 10 mm, with a gap of 10 mm between them.
pub const BLOCKS: [u32; 2] = [1, 2];
/// A plate with a hole.
pub const PLATE: u32 = 3;
/// A third copy of the block, standing on a corner over the first one.
pub const TIPPED: u32 = 4;
/// A ball that is known as triangles only.
pub const BALL: u32 = 5;
/// A post with eight sides, which may be meant as a round one.
pub const NUT: u32 = 6;

/// The side of a block, and the gap between the two.
pub(crate) const SIDE: f64 = 10.0;
/// Width, depth and thickness of the plate.
pub(crate) const SIZE: [f64; 3] = [30.0, 20.0, 3.0];
/// The diameter of its hole, and where that is from the middle.
pub(crate) const HOLE: f64 = 3.2;
pub(crate) const HOLE_AT: [f64; 2] = [8.0, 4.0];
/// How far the corner of the tipped block is over the first one.
pub(crate) const OBLIQUE: f64 = 0.7;
/// The radius of the ball.
pub(crate) const ROUND: f64 = 4.0;

/// What a part is called on the screen.
#[must_use]
pub fn name(instance: u32) -> &'static str {
    match instance {
        1 => "Block A",
        2 => "Block B",
        PLATE => "Plate",
        TIPPED => "Tipped block",
        BALL => "Ball (mesh only)",
        NUT => "Eight-sided post",
        _ => "Part",
    }
}

fn solid(mesh: Mesh, color: [f32; 4]) -> Scene3dData {
    let scene = Scene {
        materials: vec![Material::from_srgb_f32("part", color, 0.2, 0.5)],
        meshes: vec![mesh],
        ..Scene::default()
    };
    Scene3dData::from_scene(&scene, &Board::default(), &mut NoModels)
}

fn rectangle(x: f64, y: f64) -> Vec<[f64; 2]> {
    let (x, y) = (x / 2.0, y / 2.0);
    vec![[-x, -y], [x, -y], [x, y], [-x, y]]
}

fn ball() -> Mesh {
    let mut mesh = Mesh::new("ball", 0);
    let at = |i: u32, k: u32| {
        let (a, b) = (
            PI * f64::from(i) / 24.0,
            2.0 * PI * f64::from(k % 48) / 48.0,
        );
        [a.sin() * b.cos(), a.sin() * b.sin(), a.cos()].map(|v| v * ROUND)
    };
    for i in 0..24 {
        for k in 0..48 {
            let [a, b, c, d] = [at(i, k), at(i + 1, k), at(i + 1, k + 1), at(i, k + 1)];
            if i < 23 {
                mesh.triangle(a, b, c);
            }
            if i > 0 {
                mesh.triangle(a, c, d);
            }
        }
    }
    mesh
}

/// The scene. Built again it has the same parts with new revisions, as after a replaced model.
///
/// # Errors
/// None with the numbers above.
pub fn bench() -> Result<Scene3dData, FieldError> {
    let mut block = Mesh::new("block", 0);
    block.prism(&[rectangle(SIDE, SIDE)], -SIDE / 2.0, SIDE / 2.0);
    let block = solid(block, [0.55, 0.65, 0.80, 1.0]);
    let mut plate = Mesh::new("plate", 0);
    let hole = circle(HOLE_AT, HOLE / 2.0, 64);
    plate.prism(&[rectangle(SIZE[0], SIZE[1]), hole], 0.0, SIZE[2]);
    let mut nut = Mesh::new("post", 0);
    nut.prism(&[circle([0.0, 0.0], 3.0, 8)], 0.0, 6.0);

    let at = |position| Pose::at(position).transform();
    let half = SIDE / 2.0;
    // Its middle over the first block, with one corner straight down.
    let corner = mul(
        &rotate_y((1.0 / 3f64.sqrt()).acos().to_degrees()),
        &rotate_z(45.0),
    );
    let up = translate(-SIDE * 2.0, 0.0, half + half * 3f64.sqrt() + OBLIQUE);
    let parts = [
        (&block, at([-SIDE * 2.0, 0.0, 0.0])?, BLOCKS[0]),
        (&block, at([0.0, 0.0, 0.0])?, BLOCKS[1]),
        (
            &solid(plate, [0.75, 0.70, 0.55, 1.0]),
            at([30.0, 0.0, -half])?,
            PLATE,
        ),
        (&block, Transform::new(mul(&up, &corner))?, TIPPED),
        (
            &solid(ball(), [0.80, 0.50, 0.45, 1.0]),
            at([0.0, 20.0, ROUND - half])?,
            BALL,
        ),
        (
            &solid(nut, [0.50, 0.72, 0.55, 1.0]),
            at([-SIDE * 2.0, 20.0, -half])?,
            NUT,
        ),
    ];
    let mut scene = Scene3dData::default();
    for (part, place, instance) in &parts {
        scene.append(part, place, *instance, 0)?;
    }
    Ok(scene)
}
