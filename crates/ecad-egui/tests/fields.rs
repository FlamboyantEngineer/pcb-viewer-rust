//! Fields on surfaces: values against formulas, what hides what, and what is refused.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_egui::field::{
    FieldLayer, Pin, Probe, ResultSurface, SampleId, Sampler, SurfaceMesh, SurfaceSamples,
};
use ecad_egui::scene3d::{CpuMesh, Scene3dData, Scene3dView, SceneLayer, ViewPreset};
use ecad_egui::{Clip, DrawingView, Highlight, MeshId, Projection, Surroundings};
use ecad_field::{
    ColorScale, FieldError, FieldInfo, FrameId, Grid2, Plane, Reading, Samples, Transform, V3,
    Validity,
};
use ecad_model::Board;
use ecad_model::board::{Component, Drill, Pad, PadKind, PadShape, Track};
use ecad_model::geometry::{Contour, Shape, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, Side};
use fixture::{Harness, p};
use pcb_scene3d::loaders::NoModels;
use pcb_scene3d::{SceneOptions, build_scene};

/// Exact on any flat triangle.
fn linear([x, y, z]: V3) -> f32 {
    (x + 2.0 * y - 3.0 * z) as f32
}

/// How far a value may be from the formula: vertices are kept in single precision.
const PRECISION: f32 = 2e-5;

/// A board away from the origin, wide copper on both sides, a plated and an unplated hole in it and
/// one part on each side.
fn board() -> Board {
    let mut b = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(100.0, -40.0), p(130.0, -20.0))],
        ..Board::default()
    };
    for layer in [Layer::TOP_COPPER, Layer::BOTTOM_COPPER] {
        b.tracks.push(Track {
            layer,
            width: mm(8.0),
            shape: Shape::Line {
                start: p(104.0, -30.0),
                end: p(126.0, -30.0),
            },
            net: None,
            component: None,
            id: None,
        });
    }
    for (x, kind) in [(110.0, PadKind::NonPlated), (120.0, PadKind::ThroughHole)] {
        b.pads.push(Pad {
            position: p(x, -30.0),
            shape: PadShape::Circle,
            size: Size::new(mm(3.0), mm(3.0)),
            drill: Some(Drill {
                diameter: mm(2.0),
                ..Drill::default()
            }),
            copper: Some(LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::BOTTOM_COPPER,
            }),
            kind,
            ..Pad::default()
        });
    }
    for (x, side) in [(115.0, Side::Top), (106.0, Side::Bottom)] {
        let component = Some(b.components.len());
        b.components.push(Component {
            designator: format!("U{x}"),
            position: p(x, -30.0),
            side,
            ..Component::default()
        });
        let layer = if side == Side::Top {
            Layer::TOP_COPPER
        } else {
            Layer::BOTTOM_COPPER
        };
        b.pads.push(Pad {
            component,
            position: p(x, -30.0),
            size: Size::new(mm(2.0), mm(2.0)),
            copper: Some(LayerSpan {
                from: layer,
                to: layer,
            }),
            ..Pad::default()
        });
    }
    b
}

fn scene() -> Scene3dData {
    let b = board();
    Scene3dData::from_scene(
        &build_scene(&b, &SceneOptions::default()),
        &b,
        &mut NoModels,
    )
}

fn empty(scene: &Scene3dData) -> FieldLayer {
    let info = FieldInfo {
        id: "f".into(),
        name: "linear".into(),
        unit: "V".into(),
        frame: FrameId::default(),
    };
    FieldLayer::new(scene, info, ColorScale::linear(-60.0, 60.0).unwrap())
}

fn copper(mesh: &CpuMesh) -> bool {
    let layer = mesh.requires_layer().or_else(|| mesh.layer_id());
    layer.is_some_and(|l| l == "vias" || l.ends_with("_copper"))
}

/// `f` at every vertex of the meshes that `on` picks.
fn at_vertices(
    scene: &Scene3dData,
    on: impl Fn(&CpuMesh) -> bool,
    f: impl Fn(V3) -> f32,
) -> FieldLayer {
    let mut layer = empty(scene);
    for m in scene.meshes.iter().filter(|m| on(m)) {
        let values: Vec<f32> = m.scene_points().map(&f).collect();
        layer
            .on_vertices(scene, m.id, Samples::new(values))
            .unwrap();
    }
    layer
}

struct Shown {
    harness: Harness,
    view: Scene3dView,
}

impl Shown {
    fn new(scene: Arc<Scene3dData>, layers: Vec<FieldLayer>) -> Self {
        let mut view = Scene3dView::new(scene);
        view.camera.preset(ViewPreset::Top);
        view.set_fields(layers.into_iter().map(Arc::new).collect());
        let mut shown = Self {
            harness: Harness::new(),
            view,
        };
        shown.frame();
        shown
    }

    fn frame(&mut self) -> ecad_egui::Scene3dEvents {
        let mut events = ecad_egui::Scene3dEvents::default();
        let view = &mut self.view;
        self.harness
            .frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    /// The probe where a scene point is on the screen.
    fn at(&mut self, p: [f32; 3]) -> Option<Probe> {
        self.frame();
        let at = self.view.project(p).unwrap();
        self.view.probe_at(at)
    }
}

fn is_linear(probe: &Probe) {
    let v = probe.reading.value().expect("a value");
    let want = linear(probe.world);
    assert!((v - want).abs() < PRECISION, "{v} is not {want}: {probe:?}");
}

#[test]
fn a_linear_field_is_read_exactly_from_every_side_and_in_both_projections() {
    let data = Arc::new(scene());
    let layer = at_vertices(&data, |_| true, linear);
    let mut shown = Shown::new(Arc::clone(&data), vec![layer]);
    let mut read = 0;
    for projection in [Projection::Perspective, Projection::Parallel] {
        for (yaw, pitch) in [(-90.0, 89.9), (-90.0, -89.9), (30.0, 40.0), (200.0, -25.0)] {
            shown.view.camera.projection = projection;
            shown.view.camera.yaw = yaw;
            shown.view.camera.pitch = pitch;
            shown.view.fit();
            shown.frame();
            for x in 0..30_u8 {
                for y in 0..20_u8 {
                    let at = egui::pos2(f32::from(x) * 26.0 + 5.0, f32::from(y) * 29.0 + 5.0);
                    if let Some(probe) = shown.view.probe_at(at) {
                        is_linear(&probe);
                        let on = shown.view.project(probe.world.map(|v| v as f32)).unwrap();
                        assert!(on.distance(at) < 0.1, "{on:?} is not under {at:?}");
                        read += 1;
                    }
                }
            }
        }
    }
    assert!(read > 800, "{read}");
}

#[test]
fn a_hole_and_bare_board_have_no_value_of_the_copper_beside_them() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data), vec![at_vertices(&data, copper, linear)]);
    let on_copper = shown.at([-8.0, 2.0, 0.8]).unwrap();
    is_linear(&on_copper);
    assert!(on_copper.world[2] > 0.7);
    assert!(on_copper.interpolated);
    assert_eq!(on_copper.field.as_ref().unwrap().unit, "V");
    // The unplated hole at x = 110 and laminate beside the track.
    let hole = shown.at([-5.0, 0.0, 0.8]);
    assert!(
        hole.is_none_or(|h| h.field.is_none()),
        "seen through the hole"
    );
    let laminate = shown.at([0.0, 8.0, 0.8]).unwrap();
    assert_eq!(laminate.field, None);
    assert_eq!(laminate.reading, Reading::None(Validity::Missing));
}

#[test]
fn what_hides_a_field_follows_the_surroundings_and_the_switches() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data), vec![at_vertices(&data, copper, linear)]);
    let under_part = [0.0, 0.0, 0.8];
    let body = shown.at(under_part).unwrap();
    assert_eq!((body.mesh.unwrap().component, body.field), (Some(0), None));
    for around in [
        Surroundings::Ghost(0.2),
        Surroundings::Hidden,
        Surroundings::Through,
    ] {
        shown.view.surroundings = around;
        let probe = shown.at(under_part).unwrap();
        is_linear(&probe);
        assert!(probe.world[2] > 0.7, "{around:?} reads the near side");
    }
    shown.view.surroundings = Surroundings::Solid;
    shown.view.show_components = false;
    is_linear(&shown.at(under_part).unwrap());

    // A hidden layer takes its values with it, and what it hid is seen.
    let on_top = [-8.0, 2.0, 0.8];
    is_linear(&shown.at(on_top).unwrap());
    shown.view.layers.set(SceneLayer::TopCopper, false);
    assert_eq!(shown.at(on_top).unwrap().field, None);
    shown.view.layers.isolate(SceneLayer::BottomCopper);
    is_linear(&shown.at(on_top).unwrap());
    assert!(shown.at(on_top).unwrap().world[2] < -0.7);
    shown.view.layers.set_all(true);

    // With the top copper filtered out the values of the bottom stay those of the bottom.
    let bottom = data.filtered(|m| {
        let layer = m.requires_layer().or_else(|| m.layer_id());
        layer != Some("top_copper") && layer != Some("board") && layer != Some("top_soldermask")
    });
    shown.view.set_data(Arc::new(bottom));
    let below = shown.at([-8.0, 2.0, -0.8]).unwrap();
    is_linear(&below);
    assert!(below.world[2] < -0.7, "{below:?}");
    shown.view.show_copper = false;
    shown.view.show_board = false;
    assert_eq!(shown.at([-8.0, 2.0, -0.8]), None, "a hidden layer");
}

/// PV-FIELD-3
#[test]
fn a_point_is_visible_through_an_opening_and_not_behind_a_body() {
    let data = Arc::new(scene());
    let of_part = data.meshes.iter().filter(|m| m.component == Some(0));
    let part: Vec<MeshId> = of_part.map(|m| m.id).collect();
    let mut shown = Shown::new(Arc::clone(&data), Vec::new());
    let pad = [0.0, 0.0, 0.8];
    let beside = [-8.0, 2.0, 0.8];
    let below = [-8.0, 2.0, -0.8];
    let mut seen = |view: &mut dyn FnMut(&mut Scene3dView)| {
        view(&mut shown.view);
        shown.frame();
        [pad, beside, below].map(|p| shown.view.is_visible(p))
    };
    for projection in [Projection::Perspective, Projection::Parallel] {
        let from_top = seen(&mut |v| {
            v.camera.projection = projection;
            v.camera.preset(ViewPreset::Top);
            v.clip = None;
            v.show_components = true;
        });
        assert_eq!(from_top, [false, true, false], "{projection:?}");
        // Half of the part is cut away, with the pad below it.
        let half = Plane::across([0.0, 0.5, 0.0], [0.0, -1.0, 0.0]).unwrap();
        let open = seen(&mut |v| v.clip = Some(Clip::new(half).only(part.clone())));
        assert_eq!(open, [true, true, false], "{projection:?}");
        let no_parts = seen(&mut |v| {
            v.clip = None;
            v.show_components = false;
        });
        assert_eq!(no_parts, [true, true, false], "{projection:?}");
        let from_below = seen(&mut |v| v.camera.preset(ViewPreset::Bottom));
        assert_eq!(from_below, [false, false, true], "{projection:?}");
    }
    shown.view.camera.target = [500.0, 0.0, 0.0];
    shown.frame();
    assert!(!shown.view.is_visible(beside), "outside the picture");
    // Nothing hides these points, but they are beyond the depths that are drawn.
    shown.view.camera.target = [0.0; 3];
    shown.view.camera.preset(ViewPreset::Top);
    for (projection, far) in [
        (Projection::Perspective, -1e4),
        (Projection::Parallel, -1e4),
        (Projection::Parallel, 1e4),
    ] {
        shown.view.camera.projection = projection;
        shown.view.camera.distance = 100.0;
        shown.frame();
        let front = [beside[0], beside[1], 5.0];
        assert!(shown.view.is_visible(front), "{projection:?}");
        let off = [0.0, 0.0, far];
        shown.view.show_board = false;
        shown.view.show_copper = false;
        shown.frame();
        assert!(!shown.view.is_visible(off), "{projection:?} {far}");
        (shown.view.show_board, shown.view.show_copper) = (true, true);
    }
}

/// PV-FIELD-3.8
#[test]
fn a_function_that_bends_is_read_everywhere_on_copper_and_on_bodies() {
    let bends = |[x, y, z]: V3| ((x * 1.1).sin() + (y * 0.9).cos() * 2.0 + z * z) as f32;
    let data = Arc::new(scene());
    let sampler = Sampler::new(601, 0.1);
    let mut asked = 0;
    let mut made = |lift: f32| {
        let on = |m: &&CpuMesh| copper(m) || m.component.is_some();
        let on = data.meshes.iter().filter(on).map(|m| m.id);
        let mut layer = empty(&data);
        let values = |points: &mut dyn ExactSizeIterator<Item = V3>| {
            asked += 1;
            Samples::new(points.map(|p| bends(p) + lift).collect::<Vec<f32>>())
        };
        sampler.put(&mut layer, &data, on, values).unwrap();
        layer
    };
    let layer = made(0.0);
    let mut shown = Shown::new(Arc::clone(&data), vec![layer]);
    let body = data.meshes.iter().find(|m| m.component == Some(0)).unwrap();
    let (lo, hi) = body.bounds;
    let side = [
        hi[0],
        f32::midpoint(lo[1], hi[1]) + 0.07,
        f32::midpoint(lo[2], hi[2]),
    ];
    let places = [
        ([-8.0, 2.0, 0.8], 89.0),
        ([7.0, -3.0, 0.8], 40.0),
        (side, 5.0),
    ];
    for lift in [0.0, 1.0] {
        shown.view.set_fields(vec![Arc::new(made(lift))]);
        for (place, pitch) in places {
            (shown.view.camera.yaw, shown.view.camera.pitch) = (0.0, pitch);
            let probe = shown.at(place).unwrap();
            let value = probe.reading.value().unwrap();
            assert!(
                (value - lift - bends(probe.world)).abs() < 0.01,
                "{probe:?}"
            );
        }
    }
    let on_faces = ["top_copper", "bottom_copper"];
    let grids = data.meshes.iter().filter_map(CpuMesh::layer_id);
    let flat = grids.filter(|l| on_faces.contains(l)).count();
    let others = data
        .meshes
        .iter()
        .filter(|m| copper(m) || m.component.is_some());
    assert!(
        asked <= 3 * (others.count() - flat + 2),
        "one grid for each face: {asked}"
    );
    let nowhere = [MeshId::default(); 1].map(|m| MeshId { index: 999, ..m });
    let put = sampler.put(&mut empty(&data), &data, nowhere, |_| Samples::new(vec![]));
    assert!(matches!(put, Err(FieldError::Index { .. })));
}

/// PV-FIELD-3.6
#[test]
fn every_side_of_a_body_has_values_of_its_own_place() {
    // A field that bends: corners alone would give a flat colour on each side.
    let bends = |[x, y, z]: V3| {
        ((x * 1.1).sin() + (y * 0.9).cos() * 2.0 + z * z + x * 0.7 + y * 0.3) as f32
    };
    let data = Arc::new(scene());
    let body = data.meshes.iter().find(|m| m.component == Some(0)).unwrap();
    let fine = SurfaceMesh::divided(&data, body.id, 0.1).unwrap();
    assert!(fine.is_divided());
    assert_eq!(fine.mesh(), Some(body.id));
    let layer_at = |lift: f32| {
        let mut layer = empty(&data);
        let values: Vec<f32> = fine.points().map(|p| bends(p) + lift).collect();
        layer
            .on(&data, &fine, SurfaceSamples::Vertices(Samples::new(values)))
            .unwrap();
        layer
    };
    let mut shown = Shown::new(Arc::clone(&data), vec![layer_at(0.0)]);
    let (lo, hi) = body.bounds;
    let middle = [0, 1, 2].map(|k| f32::midpoint(lo[k], hi[k]));
    let sides = [
        (0, lo[0], 180.0, 5.0),
        (0, hi[0], 0.0, 5.0),
        (1, lo[1], -90.0, 5.0),
        (1, hi[1], 90.0, 5.0),
        (2, hi[2], 0.0, 89.0),
    ];
    let mut read = Vec::new();
    for (axis, at, yaw, pitch) in sides {
        (shown.view.camera.yaw, shown.view.camera.pitch) = (yaw, pitch);
        let mut point = middle;
        // Off the middle, where no corner and no diagonal is.
        point = [0, 1, 2].map(|k| point[k] + (hi[k] - lo[k]) * [0.13, 0.21, 0.17][k]);
        point[axis] = at;
        let probe = shown.at(point).unwrap();
        assert_eq!(probe.mesh, Some(body.id), "side {axis} at {at}");
        let value = probe.reading.value().unwrap();
        assert!((value - bends(probe.world)).abs() < 0.01, "{probe:?}");
        assert!((probe.world[axis] - f64::from(at)).abs() < 1e-3);
        read.push(value);
    }
    let apart = |a: &f32, b: &f32| (a - b).abs() > 0.05;
    assert!((1..5).all(|i| read[..i].iter().all(|v| apart(v, &read[i]))));

    // The next frame has other values on the same triangles.
    let again = layer_at(1.0);
    shown.view.set_fields(vec![Arc::new(again)]);
    let top = [middle[0] + 0.1, middle[1] + 0.1, hi[2]];
    let probe = shown.at(top).unwrap();
    let value = probe.reading.value().unwrap();
    assert!((value - 1.0 - bends(probe.world)).abs() < 0.01);
    // It goes with its body.
    shown.view.show_components = false;
    assert_eq!(shown.at(top).unwrap().field, None);

    assert!(
        !SurfaceMesh::divided(&data, body.id, 1e3)
            .unwrap()
            .is_divided()
    );
    for step in [0.0, -1.0, f64::NAN] {
        let made = SurfaceMesh::divided(&data, body.id, step);
        assert_eq!(made.unwrap_err(), FieldError::Range);
    }
    let tiny = SurfaceMesh::divided(&data, body.id, 1e-4);
    assert_eq!(tiny.unwrap_err(), FieldError::Size);
}

#[test]
fn each_way_to_give_samples_reads_its_own_sample() {
    let data = Arc::new(scene());
    let mesh = (data.meshes.iter())
        .filter(|m| copper(m) && m.bounds.0[2] > 0.7)
        .max_by_key(|m| m.indices.len())
        .unwrap();
    let triangles = mesh.indices.len() / 3;
    let by_index: Vec<f32> = (0..triangles).map(|i| i as f32).collect();
    let mut flat = empty(&data);
    flat.on_triangles(&data, mesh.id, Samples::new(by_index))
        .unwrap();
    let mut cells = empty(&data);
    let of_triangle: Vec<u32> = (0..triangles as u32).map(|i| i % 3).collect();
    let values = Samples::new(vec![10.0, 20.0, 30.0]);
    cells.on_cells(&data, mesh.id, values, of_triangle).unwrap();
    let place = [-8.0, 2.0, 0.8];
    let mut shown = Shown::new(Arc::clone(&data), vec![flat]);
    let first = shown.at(place).unwrap();
    assert_eq!(first.sample, Some(SampleId::Triangle(first.primitive)));
    assert_eq!(first.reading, Reading::Value(first.primitive as f32));
    assert!(!first.interpolated);
    shown.view.set_fields(vec![Arc::new(cells)]);
    let second = shown.view.read_again(&first).unwrap();
    let cell = first.primitive % 3;
    assert_eq!(second.sample, Some(SampleId::Cell(cell)));
    assert_eq!(second.reading, Reading::Value((cell + 1) as f32 * 10.0));
    assert_eq!(second.world, first.world);

    // A grid with a masked half.
    let plane = Plane::across([0.0, 0.0, 0.8], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&plane, [-15.0, -10.0], [15.0, 10.0], [61, 41], |p| {
        if p[1] < -0.2 {
            Reading::None(Validity::Masked)
        } else {
            Reading::Value(linear([p[0], p[1], 0.0]))
        }
    });
    let grid = Arc::new(grid.unwrap());
    let mut on_grid = empty(&data);
    for m in data.meshes.iter().filter(|m| copper(m)) {
        on_grid.on_grid(&data, m.id, &grid, 0.1).unwrap();
    }
    shown.view.set_fields(vec![Arc::new(on_grid)]);
    let probe = shown.at(place).unwrap();
    let flat = linear([probe.world[0], probe.world[1], 0.0]);
    assert!((probe.reading.value().unwrap() - flat).abs() < PRECISION);
    let masked = shown.at([-8.0, -2.0, 0.8]).unwrap();
    assert_eq!(masked.reading, Reading::None(Validity::Masked));
    // The bottom copper is out of the grid's reach.
    shown.view.camera.preset(ViewPreset::Bottom);
    let far = shown.at([-8.0, 2.0, -0.8]).unwrap();
    assert_eq!(far.reading, Reading::None(Validity::Missing));
}

#[test]
fn a_corner_without_a_value_takes_the_triangle_and_zero_does_not() {
    let data = Arc::new(scene());
    let mut layer = empty(&data);
    for m in data.meshes.iter().filter(|m| copper(m)) {
        let readings = m.positions().map(|[x, _, _]| {
            if x > 0.0 {
                Reading::None(Validity::Missing)
            } else {
                Reading::Value(0.0)
            }
        });
        layer
            .on_vertices(&data, m.id, Samples::from_readings(readings))
            .unwrap();
    }
    let mut shown = Shown::new(data, vec![layer]);
    let mut seen = BTreeSet::new();
    for x in [-13.0_f32, -12.0, -11.0, 9.0, 11.0, 12.5] {
        let Some(probe) = shown.at([x, 0.5, 0.8]) else {
            continue;
        };
        let mesh = shown.view.data().mesh(probe.mesh.unwrap()).unwrap();
        let corners = mesh.indices.as_chunks::<3>().0[probe.primitive as usize];
        let missing = (corners.iter()).any(|i| mesh.vertices[*i as usize * 6] > 0.0);
        let want = if missing {
            Reading::None(Validity::Missing)
        } else {
            Reading::Value(0.0)
        };
        assert_eq!(probe.reading, want, "at {x}");
        seen.insert(missing);
    }
    assert_eq!(seen.len(), 2, "both kinds were read");
}

#[test]
fn a_result_surface_lies_on_top_and_goes_with_the_mesh_it_belongs_to() {
    let data = Arc::new(scene());
    let on = (data.meshes.iter())
        .find(|m| m.layer_id() == Some("top_copper"))
        .unwrap()
        .id;
    // A square of its own triangles, a quarter turned and moved to the copper's height.
    let turn = Transform::new([
        0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, -9.0, 1.0, 0.84, 1.0,
    ])
    .unwrap();
    let positions = [
        [-2.0, -2.0, 0.0],
        [2.0, -2.0, 0.0],
        [2.0, 2.0, 0.0],
        [-2.0, 2.0, 0.0],
    ];
    let surface = ResultSurface {
        name: "result",
        positions: &positions,
        indices: &[0, 1, 2, 0, 2, 3],
        transform: turn,
        on: Some(on),
    };
    let values = positions.map(|p| linear(turn.point(p.map(f64::from))));
    let mut layer = empty(&data);
    layer
        .on_surface(
            &data,
            &surface,
            SurfaceSamples::Vertices(Samples::new(values.to_vec())),
        )
        .unwrap();
    let mut shown = Shown::new(Arc::clone(&data), vec![layer]);
    let probe = shown.at([-8.0, 2.0, 0.84]).unwrap();
    is_linear(&probe);
    assert_eq!((probe.mesh, &*probe.name), (Some(on), "result"));
    let again = shown.view.read_again(&probe).unwrap();
    assert_eq!(again, probe);
    let without = data.filtered(|m| m.id != on);
    shown.view.set_data(Arc::new(without));
    assert!(
        shown
            .at([-8.0, 2.0, 0.84])
            .is_none_or(|p| p.field.is_none())
    );

    let mut layer = empty(&data);
    let broken = ResultSurface {
        indices: &[0, 1, 4],
        ..surface
    };
    let samples = || SurfaceSamples::Vertices(Samples::new(vec![0.0; 4]));
    assert_eq!(
        layer.on_surface(&data, &broken, samples()),
        Err(FieldError::Index { index: 4, len: 4 })
    );
    let nowhere = ResultSurface {
        on: Some(MeshId { instance: 9, ..on }),
        ..surface
    };
    assert!(layer.on_surface(&data, &nowhere, samples()).is_err());
}

#[test]
fn a_second_board_turned_over_has_values_of_its_own() {
    let one = scene();
    let mut both = one.clone();
    // Half a turn about X, then a move: the bottom faces up.
    let over = Transform::new([
        1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 5.0, 40.0, 3.0, 1.0,
    ])
    .unwrap();
    both.append(&one, &over, 1, 100).unwrap();
    assert!(both.append(&one, &over, 1, 200).is_err(), "taken");
    assert!(both.append(&one, &over, 0, 200).is_err(), "the scene's own");
    assert_ne!(both.revision(), one.revision());
    assert_eq!(both.meshes.len(), 2 * one.meshes.len());
    let both = Arc::new(both);
    // The second board alone has the field.
    let layer = at_vertices(&both, |m| m.id.instance == 1 && copper(m), linear);
    let mut shown = Shown::new(Arc::clone(&both), vec![layer]);
    let probe = shown.at([-3.0, 38.0, 3.8]).unwrap();
    is_linear(&probe);
    assert_eq!(probe.mesh.unwrap().instance, 1);
    assert_eq!(
        probe.layer.as_deref().map(|l| l.starts_with("bottom")),
        Some(true)
    );
    let back = over.inverse().point(probe.world);
    for k in 0..3 {
        assert!((back[k] - probe.local[k]).abs() < 1e-5, "{probe:?}");
    }
    let first = shown.at([-8.0, 2.0, 0.8]).unwrap();
    assert_eq!((first.mesh.unwrap().instance, first.field), (0, None));
    // Its parts are picked by their own numbers, and hidden by its own board.
    let part = shown.view.project([-4.0, 40.0, 3.9]).unwrap();
    shown.harness.hover(part.x, part.y);
    assert_eq!(shown.frame().hovered.unwrap().component, Some(101));
    let far = shown.view.project([5.0, 40.0, 2.0]).unwrap();
    shown.harness.hover(far.x, far.y);
    assert_eq!(shown.frame().hovered.unwrap().component, None);
}

#[test]
fn data_that_does_not_fit_the_scene_is_refused() {
    let data = scene();
    let id = data.meshes[0].id;
    let n = data.meshes[0].positions().len();
    let mut layer = empty(&data);
    let some = |n| Samples::new(vec![0.0; n]);
    assert_eq!(
        layer.on_vertices(&data, id, some(n - 1)),
        Err(FieldError::Length {
            expected: n,
            got: n - 1
        })
    );
    assert!(layer.on_triangles(&data, id, some(1)).is_err());
    let triangles = data.meshes[0].indices.len() / 3;
    let mut of = vec![0; triangles];
    of[triangles - 1] = 2;
    assert_eq!(
        layer.on_cells(&data, id, some(2), of),
        Err(FieldError::Index { index: 2, len: 2 })
    );
    let nobody = MeshId {
        component: Some(77),
        ..id
    };
    assert!(layer.on_vertices(&data, nobody, some(n)).is_err());
    // The same board built again is another revision, unless the host says otherwise.
    let again = scene();
    assert_eq!(
        layer.on_vertices(&again, id, some(n)),
        Err(FieldError::Revision)
    );
    let (a, b) = (scene().with_revision(7), scene().with_revision(7));
    let mut named = empty(&a);
    named.on_vertices(&b, id, some(n)).unwrap();
    assert!(layer.stats().bounds.is_none(), "nothing refused was kept");
}

#[test]
fn a_layer_of_another_revision_is_not_shown() {
    let data = Arc::new(scene());
    let layer = at_vertices(&data, copper, linear);
    let mut shown = Shown::new(Arc::clone(&data), vec![layer]);
    let probe = shown.at([-8.0, 2.0, 0.8]).unwrap();
    shown.view.set_data(Arc::new(scene()));
    assert_eq!(shown.at([-8.0, 2.0, 0.8]), None);
    let layer = Arc::clone(&shown.view.fields()[0]);
    assert!(!shown.view.field_is_current(&layer));
    shown.view.set_data(data);
    assert_eq!(shown.at([-8.0, 2.0, 0.8]), Some(probe));
}

#[test]
fn models_that_load_later_get_the_values_given_for_them() {
    let b = Arc::new(board());
    let built = Arc::new(build_scene(&b, &SceneOptions::default()));
    let first = Arc::new(Scene3dData::board_only(&built));
    let mut batches = Arc::clone(&first).component_batches(built, b);
    let mut last = Arc::clone(&first);
    while let Some((data, _, _)) = batches.next_batch(&mut NoModels, 1) {
        last = data;
    }
    assert_eq!(first.revision(), last.revision());
    let layer = at_vertices(&last, |_| true, linear);
    let mut shown = Shown::new(first, vec![layer]);
    is_linear(&shown.at([-8.0, 2.0, 0.8]).unwrap());
    shown.view.set_data(last);
    let body = shown.at([0.0, 0.0, 1.5]).unwrap();
    assert_eq!(body.mesh.unwrap().component, Some(0));
    is_linear(&body);
}

#[test]
fn the_2d_view_reads_what_the_3d_view_reads() {
    let data = Arc::new(scene());
    let layer = Arc::new(at_vertices(&data, copper, linear));
    let mut shown = Shown::new(Arc::clone(&data), vec![(*layer).clone()]);
    for (side, preset) in [
        (Side::Top, ViewPreset::Top),
        (Side::Bottom, ViewPreset::Bottom),
    ] {
        let options = BoardOptions {
            side,
            ..BoardOptions::default()
        };
        let mut flat = DrawingView::new(Arc::new(board_drawing(&board(), &options)));
        flat.set_fields(&data, vec![Arc::clone(&layer)]);
        let mut harness = Harness::new();
        harness.frame_only(|ui| {
            flat.show(ui, &Highlight::default(), &[]);
        });
        shown.view.camera.preset(preset);
        for at in [[-8.0_f32, 2.0], [7.0, -3.0]] {
            let z = if side == Side::Top { 0.8 } else { -0.8 };
            let deep = shown.at([at[0], at[1], z]).unwrap();
            let [x, y] = [deep.world[0], deep.world[1]].map(|v| v as f32);
            let board = data.to_board([x, y, 0.0]);
            let probe = flat.probe_at([board[0], board[1]]).unwrap();
            assert_eq!(probe.mesh, deep.mesh, "{side:?}");
            let (a, b) = (probe.reading.value(), deep.reading.value());
            assert!((a.unwrap() - b.unwrap()).abs() < 1e-3);
        }
        // Through the hole and beside the copper there is nothing.
        let hole = data.to_board([-5.0, 0.0, 0.0]);
        assert_eq!(flat.probe_at([hole[0], hole[1]]), None);
        let near = if side == Side::Top {
            "top_copper"
        } else {
            "bottom_copper"
        };
        flat.visible.insert(near.into(), false);
        let at = data.to_board([-8.0, 2.0, 0.0]);
        let other = flat.probe_at([at[0], at[1]]).unwrap();
        assert_eq!(other.world[2] < 0.0, side == Side::Top, "the far side");
        // Under the pointer the event has the same.
        let screen = flat.camera.to_screen(harness_rect(), [at[0], at[1]]);
        harness.hover(screen.x, screen.y);
        let mut event = None;
        harness.frame_only(|ui| event = flat.show(ui, &Highlight::default(), &[]).probe);
        let event = event.unwrap();
        assert_eq!(event.mesh, other.mesh);
    }
}

fn harness_rect() -> egui::Rect {
    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0))
}

#[test]
fn clicks_give_probes_and_pins_and_a_view_with_a_field_is_idle() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data), vec![at_vertices(&data, copper, linear)]);
    let at = shown.view.project([-8.0, 2.0, 0.8]).unwrap();
    shown.harness.hover(at.x, at.y);
    let hovered = shown.frame().probe.unwrap();
    shown.harness.click(at.x, at.y);
    let events = shown.frame();
    assert_eq!(events.probe_clicked.as_ref(), Some(&hovered));
    assert_eq!(events.pin_clicked, None);
    shown.view.pins.push(Pin {
        probe: hovered,
        label: "1".into(),
    });
    shown.frame();
    shown.harness.click(at.x + 2.0, at.y);
    assert_eq!(shown.frame().pin_clicked, Some(0));
    let mut delays = Vec::new();
    for _ in 0..40 {
        shown.frame();
        delays.push(shown.harness.ctx.has_requested_repaint());
    }
    assert!(!delays[39], "idle frames ask for more: {delays:?}");
    // Without a field there is nothing to probe.
    shown.view.set_fields(Vec::new());
    assert_eq!(shown.frame().probe, None);
}

#[test]
fn a_scene_gets_the_same_mesh_names_each_time() {
    let (a, b) = (scene(), scene());
    let ids = |s: &Scene3dData| s.meshes.iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(ids(&a), ids(&b));
    let all: BTreeSet<_> = ids(&a).into_iter().collect();
    assert_eq!(all.len(), a.meshes.len(), "each its own");
    let filtered = a.filtered(copper);
    for m in &filtered.meshes {
        let was = a.mesh(m.id).unwrap();
        assert!(Arc::ptr_eq(&was.vertices, &m.vertices));
        assert_eq!(was.name, m.name);
    }
}

/// A probe and its place in the scene when it was taken.
fn stays(again: Option<Probe>, first: &Probe) -> Probe {
    let again = again.expect("the place is still there");
    for k in 0..3 {
        let off = (again.world[k] - first.world[k]).abs();
        assert!(off < 1e-3, "{again:?} is not where {first:?} was");
    }
    assert_eq!(again.mesh, first.mesh);
    again
}

/// PV-FIELD-5.6
#[test]
fn a_pin_keeps_its_place_when_the_triangles_change() {
    let data = Arc::new(scene());
    let body = data.meshes.iter().find(|m| m.component == Some(0)).unwrap();
    let fine = |step: f64| {
        let surface = SurfaceMesh::divided(&data, body.id, step).unwrap();
        let values: Vec<f32> = surface.points().map(linear).collect();
        let mut layer = empty(&data);
        layer
            .on(
                &data,
                &surface,
                SurfaceSamples::Vertices(Samples::new(values)),
            )
            .unwrap();
        Arc::new(layer)
    };
    let corners = Arc::new(at_vertices(&data, |m| m.id == body.id, linear));
    let copper_only = Arc::new(at_vertices(&data, copper, linear));
    let states = [
        (vec![fine(0.25)], true),
        (Vec::new(), false),
        (vec![Arc::clone(&corners)], true),
        (vec![fine(0.1)], true),
        (vec![copper_only], false),
        (vec![fine(0.25)], true),
        (vec![corners], true),
    ];
    let mut shown = Shown::new(Arc::clone(&data), Vec::new());
    let hi = body.bounds.1;
    for start in [0, 2, 3] {
        shown.view.set_fields(states[start].0.clone());
        let first = shown.at([0.31, 0.17, hi[2]]).unwrap();
        is_linear(&first);
        let mut pin = first.clone();
        for (layers, has_value) in &states {
            shown.view.set_fields(layers.clone());
            pin = stays(shown.view.read_again(&pin), &first);
            assert_eq!(pin.field.is_some(), *has_value);
            if *has_value {
                is_linear(&pin);
            }
        }
    }
    // A place that is no longer on the body has nothing to read.
    let mut gone = shown.at([0.31, 0.17, hi[2]]).unwrap();
    gone.local[2] += 1.0;
    assert_eq!(shown.view.read_again(&gone), None);
}

/// PV-FIELD-5.4
#[test]
fn a_field_under_a_part_drawn_as_lines_is_probed() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data), vec![at_vertices(&data, copper, linear)]);
    let under_part = [0.0, 0.0, 0.8];
    assert_eq!(shown.at(under_part).unwrap().field, None);
    let at = shown.view.project(under_part).unwrap();
    shown.harness.hover(at.x, at.y);
    assert_eq!(shown.frame().probe.unwrap().field, None);
    shown.view.wireframe = true;
    let events = shown.frame();
    is_linear(&events.probe.unwrap());
    let hovered = events.hovered.unwrap().component;
    assert_eq!(hovered, Some(0), "parts are picked by their faces");
    assert!(shown.view.is_visible(under_part.map(f64::from)));
    // A part with values of its own is seen by its faces.
    let on_parts = at_vertices(&data, |m| m.component.is_some(), linear);
    shown.view.set_fields(vec![Arc::new(on_parts)]);
    let probe = shown.at(under_part).unwrap();
    is_linear(&probe);
    assert_eq!(probe.mesh.unwrap().component, Some(0));
}

/// PV-FIELD-4.3
#[test]
fn a_part_is_hovered_only_when_the_surroundings_let_it_be_seen() {
    let data = Arc::new(scene());
    let of_the_bottom = at_vertices(&data, |m| m.component == Some(1), linear);
    let mut shown = Shown::new(Arc::clone(&data), vec![of_the_bottom]);
    let mut hovered = |around: Surroundings, at: [f32; 3]| {
        shown.view.surroundings = around;
        let at = shown.view.project(at).unwrap();
        shown.harness.hover(at.x, at.y);
        shown.frame().hovered.and_then(|hit| hit.component)
    };
    let (top, bottom) = ([0.0, 0.0, 0.8], [-9.0, 0.0, -0.8]);
    for (around, on_top, below) in [
        (Surroundings::Solid, Some(0), None),
        (Surroundings::Hidden, None, Some(1)),
        (Surroundings::Ghost(0.2), Some(0), Some(1)),
        (Surroundings::Ghost(0.0), None, Some(1)),
        (Surroundings::Ghost(1.0), Some(0), None),
        (Surroundings::Through, Some(0), Some(1)),
    ] {
        assert_eq!(hovered(around, bottom), below, "{around:?}");
        assert_eq!(hovered(around, top), on_top, "{around:?}");
    }
    // Without a move of the pointer.
    assert_eq!(hovered(Surroundings::Hidden, top), None);
    assert_eq!(hovered(Surroundings::Solid, top), Some(0));
}

/// PV-FIELD-5.6
#[test]
fn a_pin_that_is_not_in_the_picture_is_not_clicked() {
    let data = Arc::new(scene());
    let mut shown = Shown::new(Arc::clone(&data), vec![at_vertices(&data, copper, linear)]);
    let place = [-8.0, 2.0, 0.8];
    let probe = shown.at(place).unwrap();
    let layer = data.mesh(probe.mesh.unwrap()).unwrap().layer;
    shown.view.pins.push(Pin {
        probe,
        label: "1".into(),
    });
    let at = shown.view.project(place).unwrap();
    let mut clicked = |change: &mut dyn FnMut(&mut Scene3dView)| {
        change(&mut shown.view);
        shown.frame();
        shown.harness.click(at.x, at.y);
        shown.frame().pin_clicked
    };
    assert_eq!(clicked(&mut |_| {}), Some(0));
    assert_eq!(clicked(&mut |v| v.layers.set(layer, false)), None);
    let left = Plane::across([0.0; 3], [-1.0, 0.0, 0.0]).unwrap();
    let opened = clicked(&mut |v| {
        v.layers.set_all(true);
        v.clip = Some(Clip::new(left));
    });
    assert_eq!(opened, None);
    let with_materials = clicked(&mut |v| {
        v.clip = None;
        v.set_materials(Some(Arc::default()));
        v.material_view.active = true;
    });
    assert_eq!(with_materials, None);
    assert_eq!(clicked(&mut |v| v.material_view.active = false), Some(0));
}

/// PV-ASM-1.6
#[test]
fn a_moved_board_takes_its_pin_along_and_leaves_its_plane() {
    let one = scene();
    let place = |x: f64| ecad_egui::assembly::Pose::at([x, 0.0, 0.0]);
    let mut both = Scene3dData::default();
    for (instance, x) in [(1, -20.0), (2, 20.0)] {
        let at = place(x).transform().unwrap();
        both.append(&one, &at, instance, 10 * instance as usize)
            .unwrap();
    }
    let both = Arc::new(both);
    let level = Plane::across([20.0, 0.0, 4.0], [0.0, 0.0, 1.0]).unwrap();
    let grid = Grid2::over(&level, [-3.0; 2], [3.0; 2], [2, 2], |_| Reading::Value(7.0));
    let plane = ecad_egui::FieldPlane::grid(
        &both,
        FieldInfo::default(),
        ColorScale::linear(0.0, 10.0).unwrap(),
        &Arc::new(grid.unwrap()),
    );
    let of_second = at_vertices(&both, |m| m.id.instance == 2 && copper(m), linear);
    let mut shown = Shown::new(Arc::clone(&both), vec![of_second]);
    shown.view.camera.projection = Projection::Parallel;
    shown.view.set_field_planes(vec![Arc::new(plane.unwrap())]);
    let (on_plane, on_board) = ([20.0, 0.0, 4.0], [12.0, 2.0, 0.8]);
    let in_air = shown.at(on_plane).unwrap();
    assert_eq!(in_air.reading, Reading::Value(7.0));
    let probe = shown.at(on_board).unwrap();
    assert_eq!(probe.mesh.unwrap().instance, 2);
    shown.view.pins = [probe, in_air]
        .map(|probe| Pin {
            probe,
            label: String::new(),
        })
        .to_vec();
    let clicked = |shown: &mut Shown, p: [f32; 3]| {
        shown.frame();
        let at = shown.view.project(p).unwrap();
        shown.harness.click(at.x, at.y);
        shown.frame().pin_clicked
    };
    assert_eq!(clicked(&mut shown, on_board), Some(0));
    assert_eq!(clicked(&mut shown, on_plane), Some(1));

    shown.view.set_instance_pose(2, place(26.0)).unwrap();
    let left = shown.at(on_plane).unwrap();
    assert!(left.world[2] < 1.0, "the board below: {left:?}");
    assert_eq!(clicked(&mut shown, on_plane), None);
    assert_eq!(clicked(&mut shown, on_board), None);
    assert_eq!(clicked(&mut shown, [18.0, 2.0, 0.8]), Some(0));

    shown.view.set_instance_pose(2, place(20.0)).unwrap();
    assert_eq!(shown.at(on_plane).unwrap().reading, Reading::Value(7.0));
    assert_eq!(clicked(&mut shown, on_board), Some(0));
    assert_eq!(clicked(&mut shown, on_plane), Some(1));
}

/// PV-FIELD-2.7
#[test]
fn a_low_legend_keeps_the_names_of_its_signs() {
    let scale = ColorScale::linear(0.0, 1.0).unwrap();
    let samples = Samples::new(vec![-1.0, 0.5, 2.0, f32::NAN]);
    let stats = ecad_field::Stats::of(samples.iter());
    let mut harness = Harness::new();
    let mut texts = Vec::new();
    let mut height = 0.0;
    for _ in 0..2 {
        let shapes = harness.shapes(|ui| {
            let legend = ecad_egui::color_legend(ui, "Heat", &scale, Some(&stats), 30.0);
            height = legend.rect.height();
        });
        texts = fixture::written(&shapes);
    }
    for word in ["Heat", "above", "below", "not a number"] {
        assert!(texts.iter().any(|t| t == word), "{word} in {texts:?}");
    }
    assert!((60.0..160.0).contains(&height), "{height}");
}

/// PV-FIELD-2.7: a legend is as wide as its longest text, so that none is cut.
#[test]
fn a_legend_has_room_for_its_texts() {
    fn cut(shape: &egui::Shape) -> bool {
        match shape {
            egui::Shape::Text(text) => text.galley.elided,
            egui::Shape::Vec(all) => all.iter().any(cut),
            _ => false,
        }
    }
    let title = "Convective heat transfer coefficient";
    let scale = ColorScale::linear(0.0, 1.0).unwrap().with_unit("W/(m²·K)");
    let stats = ecad_field::Stats::of(Samples::new(vec![0.5, 2.0]).iter());
    let mut harness = Harness::new();
    let mut size = egui::Vec2::ZERO;
    for title in ["Heat", title] {
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = harness.shapes(|ui| {
                let legend = ecad_egui::color_legend(ui, title, &scale, Some(&stats), 160.0);
                size = legend.rect.size();
            });
        }
        assert!(!shapes.iter().any(|s| cut(&s.shape)), "{title}");
    }
    assert!(size.x > 150.0, "{size:?}");
}

/// PV-FIELD-2.7
#[cfg(feature = "legend")]
#[test]
fn a_legend_that_lies_down_is_low_and_has_the_same_names() {
    let scale = ColorScale::linear(0.0, 1.0).unwrap();
    let stats = ecad_field::Stats::of(Samples::new(vec![0.5, 2.0]).iter());
    let mut harness = Harness::new();
    let mut texts = Vec::new();
    let mut size = egui::Vec2::ZERO;
    for _ in 0..2 {
        let shapes = harness.shapes(|ui| {
            size = ecad_egui::field::color_strip(ui, "Heat", &scale, Some(&stats), 240.0)
                .rect
                .size();
        });
        texts = fixture::written(&shapes);
    }
    for word in ["Heat", "0", "1", "above"] {
        assert!(texts.iter().any(|t| t == word), "{word} in {texts:?}");
    }
    assert!((size.x - 240.0).abs() < 0.5 && size.y < 90.0, "{size:?}");
}
