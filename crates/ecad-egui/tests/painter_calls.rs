//! What a frame of the 3D view costs in calls of OpenGL and in uploads, counted by a driver that does
//! nothing else.

#[path = "fixture/driver.rs"]
mod driver;
mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use driver::{BUFFERS, BYTES, CALLS, DRAWS, driver};
use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::assembly::Pose;
use ecad_egui::scene3d::CpuMesh;
use ecad_egui::section::{Section, SectionView};
use ecad_egui::{DrawingView, FieldLayer, FieldPlane, Highlight, Scene3dData, Scene3dView};
use ecad_field::{ColorScale, FieldInfo, Grid2, Plane, Reading, Samples};
use egui_glow::Painter;
use pcb_scene3d::mesh::{Mesh, circle};
use pcb_scene3d::{Material, SceneOptions, loaders::NoModels};

/// Paints a frame with what `show` puts in it.
fn paint(painter: &mut Painter, ctx: &egui::Context, show: &mut dyn FnMut(&mut egui::Ui)) {
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| show(ui));
    out.textures_delta.clear();
    let shapes = ctx.tessellate(out.shapes, 1.0);
    painter.paint_primitives([1200, 900], 1.0, &shapes);
}

/// Whether another frame was asked for, the calls and the draw calls of a frame.
fn frame(
    painter: &mut Painter,
    ctx: &egui::Context,
    view: &mut Scene3dView,
) -> (bool, usize, usize) {
    let before = (CALLS.get(), DRAWS.get());
    paint(painter, ctx, &mut |ui| {
        view.show(ui, &BTreeSet::new());
    });
    let asks = ctx.has_requested_repaint();
    (asks, CALLS.get() - before.0, DRAWS.get() - before.1)
}

fn new_painter() -> Painter {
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
    let mut painter = new_painter();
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
    let mut painter = new_painter();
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
    let mut painter = new_painter();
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
    frame(&mut new_painter(), &ctx, &mut second);
    assert!(second.uploads().geometry > 0);
}

/// PV-V3D-1.6
#[test]
fn a_huge_scene_is_uploaded_over_several_frames() {
    let mut painter = new_painter();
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

/// Values on the board of a scene.
fn values(scene: &Scene3dData) -> Arc<FieldLayer> {
    let scale = ColorScale::linear(0.0, 1.0).unwrap();
    let mut layer = FieldLayer::new(scene, FieldInfo::default(), scale);
    for mesh in on_board(scene) {
        let samples = Samples::new(vec![0.5; mesh.positions().len()]);
        layer.on_vertices(scene, mesh.id, samples).unwrap();
    }
    Arc::new(layer)
}

fn on_board(scene: &Scene3dData) -> impl Iterator<Item = &CpuMesh> {
    let meshes = scene.meshes.iter();
    meshes.filter(|m| m.id.component.is_none() && m.name.contains("copper"))
}

/// The bytes of these meshes, of those that share their buffers once.
fn bytes_of<'a>(meshes: impl Iterator<Item = &'a CpuMesh>) -> isize {
    let mut known = BTreeSet::new();
    let own = meshes.filter(|m| known.insert(m.vertices.as_ptr()));
    let bytes = own.map(|m| size_of_val(&*m.vertices) + size_of_val(&*m.indices));
    bytes.sum::<usize>() as isize
}

/// Bytes uploaded by a frame of a 2D view, those of egui's own shapes among them.
fn flat_frame(painter: &mut Painter, ctx: &egui::Context, view: &mut DrawingView) -> isize {
    let before = BYTES.get();
    paint(painter, ctx, &mut |ui| {
        view.show(ui, &Highlight::default(), &[]);
    });
    BYTES.get() - before
}

fn drawing_view(scene: &Arc<Scene3dData>) -> DrawingView {
    let drawing = board_drawing(&fixture::board(4, 3), &BoardOptions::default());
    let mut view = DrawingView::new(Arc::new(drawing));
    view.set_fields(scene, vec![values(scene)]);
    view
}

/// PV-V3D-1.5
#[test]
fn a_2d_view_shares_the_copper_of_the_3d_view() {
    let options = SceneOptions::default();
    let board = Scene3dData::build(&fixture::board(4, 3), &options, &mut NoModels);
    let data = Arc::new(board);
    let copper = bytes_of(on_board(&data));
    assert!(copper > 1000, "{copper}");

    // Alone it uploads the copper itself, and a 3D view that comes later does not.
    let mut alone = new_painter();
    let ctx = egui::Context::default();
    let mut flat = drawing_view(&data);
    let first = flat_frame(&mut alone, &ctx, &mut flat);
    let still = flat_frame(&mut alone, &ctx, &mut flat);
    assert!(first - still > copper, "the copper and its values");
    let mut round = Scene3dView::new(Arc::clone(&data));
    frame(&mut alone, &egui::Context::default(), &mut round);
    let all = bytes_of(data.meshes.iter());
    assert_eq!(round.uploads().geometry as isize, all - copper);

    // Beside a 3D view it uploads its values only.
    let mut painter = new_painter();
    let empty = BUFFERS.get();
    let mut round = Scene3dView::new(Arc::clone(&data));
    frame(&mut painter, &egui::Context::default(), &mut round);
    assert_eq!(round.uploads().geometry as isize, all);
    let mut flat = drawing_view(&data);
    let ctx = egui::Context::default();
    let beside = flat_frame(&mut painter, &ctx, &mut flat);
    assert_eq!(first - beside, copper);

    // It keeps the copper when the 3D view is closed, and the last view to close frees it.
    let both = BUFFERS.get();
    drop(round);
    assert_eq!(flat_frame(&mut painter, &ctx, &mut flat), still);
    assert!(BUFFERS.get() < both, "what only the 3D view had is freed");
    // A layer that is switched off lets go of its copper at once.
    let held = BUFFERS.get();
    flat.set_fields(&data, Vec::new());
    flat_frame(&mut painter, &ctx, &mut flat);
    assert!(BUFFERS.get() < held);
    drop(flat);
    ecad_egui::free_dropped(painter.gl());
    assert_eq!(BUFFERS.get(), empty);
}

/// PV-V3D-1.5
#[test]
fn shared_copper_is_uploaded_anew_for_another_context_and_for_another_shape() {
    let options = SceneOptions::default();
    let board = Scene3dData::build(&fixture::board(4, 3), &options, &mut NoModels);
    let mut data = Arc::new(board.with_revision(7));
    let mut painter = new_painter();
    let ctx = egui::Context::default();
    let mut flat = drawing_view(&data);
    let layer = values(&data);
    flat.set_fields(&data, vec![Arc::clone(&layer)]);
    let first = flat_frame(&mut painter, &ctx, &mut flat);
    let still = flat_frame(&mut painter, &ctx, &mut flat);
    // The context was lost, and the host made another one.
    let mut painter = new_painter();
    assert_eq!(flat_frame(&mut painter, &ctx, &mut flat), first);
    assert_eq!(flat_frame(&mut painter, &ctx, &mut flat), still);

    // One mesh of the scene is changed in place, as many vertices as before.
    let is_copper = |m: &&mut CpuMesh| m.id.component.is_none() && m.name.contains("copper");
    let meshes = &mut Arc::make_mut(&mut data).meshes;
    let mesh = meshes.iter_mut().find(is_copper).unwrap();
    let moved: Vec<f32> = mesh.vertices.iter().map(|v| v + 1.0).collect();
    mesh.vertices = moved.into();
    let changed = bytes_of(std::iter::once(&*mesh));
    flat.set_fields(&data, vec![layer]);
    assert_eq!(flat_frame(&mut painter, &ctx, &mut flat), still + changed);
    assert_eq!(flat_frame(&mut painter, &ctx, &mut flat), still);
}

/// PV-V3D-1.5
#[test]
fn section_views_share_the_surface_of_their_values() {
    let options = SceneOptions::default();
    let board = Scene3dData::build(&fixture::board(4, 3), &options, &mut NoModels);
    let data = Arc::new(board);
    let plane = Plane::across([0.0; 3], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&plane, [0.0; 2], [20.0, 10.0], [5, 3], |_| {
        Reading::Value(0.5)
    });
    let scale = ColorScale::linear(0.0, 1.0).unwrap();
    let info = FieldInfo::default();
    let values = FieldPlane::grid(&data, info, scale, &Arc::new(grid.unwrap())).unwrap();
    let values = Arc::new(values);
    let mut painter = new_painter();
    let ctx = egui::Context::default();
    let empty = BUFFERS.get();
    let mut uploaded = |view: &mut SectionView| {
        let before = BYTES.get();
        paint(&mut painter, &ctx, &mut |ui| {
            let section = Section {
                scene: &data,
                plane: &plane,
                field: Some(&values),
                pins: &[],
            };
            view.show(ui, &section);
        });
        BYTES.get() - before
    };
    let [mut one, mut two] = [(); 2].map(|()| SectionView::default());
    let (first, second) = (uploaded(&mut one), uploaded(&mut two));
    // Four corners of six numbers, and two triangles.
    assert_eq!(first - second, 4 * 24 + 6 * 4);
    drop(one);
    let alone = uploaded(&mut two);
    assert_eq!(uploaded(&mut two), alone, "it still has the surface");
    drop(two);
    ecad_egui::free_dropped(painter.gl());
    assert_eq!(BUFFERS.get(), empty);
}
