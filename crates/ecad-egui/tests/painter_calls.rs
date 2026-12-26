//! What a frame of the 3D view costs in calls of OpenGL and in uploads, counted by a driver that does
//! nothing else.

#[path = "fixture/driver.rs"]
mod driver;
mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use driver::{CALLS, DRAWS, driver};
use ecad_egui::assembly::Pose;
use ecad_egui::scene3d::CpuMesh;
use ecad_egui::{Scene3dData, Scene3dView};
use egui_glow::Painter;
use pcb_scene3d::mesh::{Mesh, circle};
use pcb_scene3d::{Material, SceneOptions, loaders::NoModels};

/// Whether another frame was asked for, the calls and the draw calls of a frame.
fn frame(
    painter: &mut Painter,
    ctx: &egui::Context,
    view: &mut Scene3dView,
) -> (bool, usize, usize) {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        view.show(ui, &BTreeSet::new());
    });
    out.textures_delta.clear();
    let shapes = ctx.tessellate(out.shapes, 1.0);
    let before = (CALLS.get(), DRAWS.get());
    painter.paint_primitives([1200, 900], 1.0, &shapes);
    let asks = ctx.has_requested_repaint();
    (asks, CALLS.get() - before.0, DRAWS.get() - before.1)
}

fn painter() -> Painter {
    Painter::new(driver(), "", None, false).unwrap()
}

fn assembly(part: &Scene3dData, count: u32) -> Scene3dData {
    let place = |i: u32| {
        Pose::at([0.0, 0.0, f64::from(i) * 20.0])
            .transform()
            .unwrap()
    };
    Scene3dData::assembled((1..=count).map(|i| (i, part, place(i)))).unwrap()
}

/// PV-V3D-4.13
#[test]
fn copies_cost_no_calls_of_their_own() {
    let mut painter = painter();
    let options = SceneOptions::default();
    let board = Scene3dData::build(&fixture::board(8, 5), &options, &mut NoModels);
    let mut cost = |count: u32| {
        let mut view = Scene3dView::new(Arc::new(assembly(&board, count)));
        let ctx = egui::Context::default();
        frame(&mut painter, &ctx, &mut view);
        let (_, calls, draws) = frame(&mut painter, &ctx, &mut view);
        (calls, draws)
    };
    let (one, five) = (cost(1), cost(5));
    assert!(one.1 > 5, "something is drawn: {one:?}");
    assert_eq!(one, five);
}

/// PV-V3D-4.13
#[test]
fn a_see_through_mesh_sets_only_what_the_last_one_had_not() {
    let mut painter = painter();
    let mut part = Mesh::new("part", 0);
    part.prism(&[circle([0.0, 0.0], 4.0, 16)], 0.0, 5.0);
    let clear = Material::from_srgb_f32("clear", [0.7, 0.7, 0.7, 0.5], 0.0, 0.5);
    let part = Scene3dData::from_meshes([(part, clear)]);
    let mut cost = |count: u32| {
        let mut view = Scene3dView::new(Arc::new(assembly(&part, count)));
        let ctx = egui::Context::default();
        frame(&mut painter, &ctx, &mut view);
        frame(&mut painter, &ctx, &mut view)
    };
    let (few, many) = (cost(10), cost(110));
    assert_eq!(many.2 - few.2, 200, "the far and the near side of each");
    // The row, and for each side which faces are left out and the draw call.
    assert_eq!(many.1 - few.1, 100 * 5, "{few:?} {many:?}");
}

/// PV-V3D-1.5
#[test]
fn a_second_view_of_a_scene_uploads_nothing() {
    let mut painter = painter();
    let options = SceneOptions::default();
    let board = Scene3dData::build(&fixture::board(4, 3), &options, &mut NoModels);
    let data = Arc::new(board);
    let mut views = [0, 1].map(|_| Scene3dView::new(Arc::clone(&data)));
    for view in &mut views {
        frame(&mut painter, &egui::Context::default(), view);
    }
    assert!(views[0].uploads().geometry > 0);
    assert_eq!(views[1].uploads().geometry, 0);
    assert_eq!(views[0].gpu_memory().scene, views[1].gpu_memory().scene);
    // The other one keeps what both use, and another context has nothing of it.
    let [first, mut second] = views;
    drop(first);
    let ctx = egui::Context::default();
    frame(&mut painter, &ctx, &mut second);
    assert_eq!(second.uploads().geometry, 0);
    frame(&mut self::painter(), &ctx, &mut second);
    assert!(second.uploads().geometry > 0);
}

/// PV-V3D-1.6
#[test]
fn a_huge_scene_is_uploaded_over_several_frames() {
    let mut painter = painter();
    let mut part = Mesh::new("part", 0);
    part.prism(&[circle([0.0, 0.0], 4.0, 16)], 0.0, 5.0);
    let look = Material::from_srgb_f32("gray", [0.7, 0.7, 0.7, 1.0], 0.0, 0.5);
    let mut data = Scene3dData::from_meshes([(part, look)]);
    // Three meshes of 40 MB, of which two together are more than one frame takes.
    let many = 10_000_000;
    let mesh = data.meshes.remove(0);
    let copy = |_| CpuMesh {
        indices: vec![0; many].into(),
        ..mesh.clone()
    };
    data.meshes = (0..3).map(copy).collect();
    let bytes = (many * 4 + size_of_val(&*mesh.vertices)) as u64;
    let mut view = Scene3dView::new(Arc::new(data));
    let ctx = egui::Context::default();
    let mut drawn = Vec::new();
    for done in 1..=3 {
        let (asks, _, draws) = frame(&mut painter, &ctx, &mut view);
        assert_eq!(view.uploads().geometry, done * bytes);
        assert!(asks || done == 3, "the rest is asked for after {done}");
        drawn.push(draws);
    }
    assert!(drawn.is_sorted_by(|a, b| a < b), "{drawn:?}");
    let after = [0; 4].map(|_| frame(&mut painter, &ctx, &mut view).0);
    assert!(!after[3], "nothing is asked for in the end");
    assert_eq!(view.uploads().geometry, 3 * bytes);
}
