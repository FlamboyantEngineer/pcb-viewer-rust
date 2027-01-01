//! What the values of a field say without a view (`specs/FIELDS.md`, `specs/FIELDS-DIAGNOSTICS.md`,
//! `specs/FIELDS-REVIEW.md`).

use std::sync::Arc;

use ecad_field::{
    CellMesh, ColorScale, Cuboid, Extreme, FieldInfo, FrameMatch, Grid2, Plane, Reading, Samples,
    Spacing, Stated, Transform, V3, Validity,
};
use ecad_scene::assembly::Pose;
use ecad_scene::field::{
    CellSurface, Difference, DifferenceError, FieldLayer, FieldPlane, LayerPlaces, MarkChoice,
    ResultSurface, SampleId, Sampler, SurfaceMesh, SurfaceSamples,
};
use ecad_scene::{MeshId, Scene3dData};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, Scene};

type Failure = Box<dyn std::error::Error>;

/// The height of the copper, millimetres.
const TOP: f64 = 0.8;

/// A strip of copper from the origin to (10, 4).
fn strip() -> Result<(Scene3dData, MeshId), Failure> {
    let mut mesh = Mesh::new("copper_top", 0).on(pcb_scene3d::SceneLayer::TopCopper);
    let [a, b, c, d] = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]].map(|[x, y]| [x, y, TOP]);
    mesh.triangle(a, b, c);
    mesh.triangle(a, c, d);
    let scene = Scene3dData::board_only(&Scene {
        meshes: vec![mesh],
        ..Scene::default()
    });
    let id = scene.meshes.first().ok_or("no mesh")?.id;
    Ok((scene, id))
}

/// `slope` for each millimetre along X in steps of 1 mm, masked from 4 to 5 mm.
fn grid(slope: f64) -> Result<Arc<Grid2>, Failure> {
    let plane = Plane::across([0.0, 0.0, TOP], [0.0, 0.0, 1.0])?;
    let read = |[x, _, _]: [f64; 3]| {
        if (3.5..5.5).contains(&x) {
            Reading::None(Validity::Masked)
        } else {
            Reading::Value((slope * x) as f32)
        }
    };
    let grid = Grid2::over(&plane, [0.0; 2], [10.0, 4.0], [11, 5], read)?;
    Ok(Arc::new(grid))
}

fn layer(scene: &Scene3dData, mesh: MeshId, slope: f64) -> Result<FieldLayer, Failure> {
    let info = FieldInfo {
        name: "T".into(),
        unit: "K".into(),
        ..FieldInfo::default()
    };
    let mut layer = FieldLayer::new(scene, info, ColorScale::linear(0.0, 30.0)?);
    layer.on_grid(scene, mesh, &grid(slope)?, 0.1)?;
    Ok(layer)
}

/// PV-FIELD-3.10
#[test]
fn hot_spots_gaps_and_a_profile_are_read_without_a_view() -> Result<(), Failure> {
    let (scene, mesh) = strip()?;
    let layer = layer(&scene, mesh, 3.0)?;

    let hottest = layer.hotspots(&scene, Extreme::Highest, 1, 0.0)?;
    let [spot] = hottest.as_slice() else {
        return Err(format!("{} hot spots", hottest.len()).into());
    };
    assert_eq!(
        (spot.reading, spot.mesh),
        (Reading::Value(30.0), Some(mesh))
    );
    assert_eq!(
        (spot.world[0], spot.layer.as_deref()),
        (10.0, Some("top_copper"))
    );

    let gaps = layer.gaps(&scene, 10);
    let [gap] = gaps.regions.as_slice() else {
        return Err(format!("{gaps:?}").into());
    };
    assert_eq!((gap.region.why, gap.region.samples), (Validity::Masked, 10));
    assert_eq!(gap.on, "top_copper");
    assert!(matches!(gap.sample, SampleId::Grid(_)));

    let path = [[0.0, 2.0, TOP], [10.0, 2.0, TOP]];
    let up = [0.0, 0.0, 1.0];
    let along = layer.profile(&scene, None, &path, Spacing::Step(1.0), up, 0.1)?;
    let values: Vec<_> = along.points.iter().map(|p| p.reading().value()).collect();
    let masked = |i: usize| (4..=5).contains(&i);
    for (i, value) in values.iter().enumerate() {
        match value {
            Some(value) => assert!((value - 3.0 * i as f32).abs() < 1e-4, "{i}: {value}"),
            None => assert!(masked(i), "{i} has no value"),
        }
    }
    assert_eq!(values.iter().filter(|v| v.is_none()).count(), 2);

    let places = LayerPlaces::of(&scene, &layer);
    let marks = places.marks(&scene, &layer, &MarkChoice::default())?;
    assert_eq!(marks.note(), "55 samples");
    Ok(())
}

/// PV-FIELD-3.10, PV-FIELD-43.1
#[test]
fn two_runs_are_compared_without_a_view() -> Result<(), Failure> {
    let (scene, mesh) = strip()?;
    let [a, b] = [layer(&scene, mesh, 3.0)?, layer(&scene, mesh, 2.0)?].map(Arc::new);
    let stated = Stated {
        same_quantity: true,
        registered: true,
        frames: FrameMatch::ANY,
    };
    let made = Difference::new(&scene, &a, &b, stated, 0.0)?;
    assert_eq!((made.coverage().both, made.coverage().neither), (45, 10));
    assert_eq!(made.layer().stats().bounds, Some((0.0, 10.0)));
    let worst = made.layer().hotspots(&scene, Extreme::Highest, 1, 0.0)?;
    let there = made.read(&scene, worst.first().ok_or("no difference")?);
    let there = there.ok_or("nothing at its place")?;
    assert_eq!(there.a, Reading::Value(30.0));
    assert_eq!(there.b, Reading::Value(20.0));
    assert_eq!(there.difference, Reading::Value(10.0));
    Ok(())
}

/// PV-FIELD-3.10: values on a plane, which no mesh has.
#[test]
fn a_plane_is_read_without_a_view() -> Result<(), Failure> {
    let (scene, _) = strip()?;
    let scale = ColorScale::linear(0.0, 30.0)?;
    let plane = FieldPlane::grid(&scene, FieldInfo::default(), scale, &grid(3.0)?)?;
    let plane = Arc::new(plane);
    assert_eq!(
        (plane.stats().valid, plane.gaps(&scene, 10).regions.len()),
        (45, 1)
    );
    let hottest = plane.hotspots(&scene, Extreme::Highest, 1, 0.0)?;
    let readings: Vec<_> = hottest.iter().map(|p| (p.mesh, p.reading)).collect();
    assert_eq!(readings, [(None, Reading::Value(30.0))]);
    Ok(())
}

/// PV-FIELD-3.8: a mesh of the board that has no points does not count for the size of the grid.
#[test]
fn a_grid_covers_the_board_whatever_mesh_has_no_points() -> Result<(), Failure> {
    let (mut scene, mesh) = strip()?;
    let sampled = |scene: &Scene3dData| {
        let info = FieldInfo::default();
        let mut layer = FieldLayer::new(scene, info, ColorScale::linear(0.0, 10.0)?);
        let mut places = Vec::new();
        Sampler::new(11, 1.0).put(&mut layer, scene, [mesh], |points| {
            places.extend(points);
            Samples::new(places.iter().map(|p| p[0] as f32).collect::<Vec<_>>())
        })?;
        Ok::<_, Failure>(places)
    };
    let before = sampled(&scene)?;
    assert_eq!(before.len(), 11 * 5);
    let mut bare = scene.meshes.first().ok_or("no mesh")?.clone();
    bare.id.index += 1;
    bare.bounds = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    (bare.vertices, bare.indices) = (Arc::default(), Arc::default());
    scene.meshes.push(bare);
    assert_eq!(sampled(&scene)?, before);
    Ok(())
}

/// PV-FIELD-3.8
#[test]
fn copper_layers_that_nearly_touch_have_the_values_of_their_own_heights() -> Result<(), Failure> {
    use pcb_scene3d::SceneLayer::{BottomCopper, InnerCopper, TopCopper, TopMask};
    let flat = |name: &str, layer, z: f64| {
        let mut mesh = Mesh::new(name, 0).on(layer);
        let [a, b, c, d] =
            [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]].map(|[x, y]| [x, y, z]);
        mesh.triangle(a, b, c);
        mesh.triangle(a, c, d);
        mesh
    };
    let low = [0.0, 0.0, -0.05];
    let mut scene = Scene3dData::board_only(&Scene {
        meshes: vec![
            flat("copper_top", TopCopper, 0.05),
            flat("mask_top", TopMask, 0.07),
            flat("copper_in1", InnerCopper(1), -0.03),
            flat("copper_bottom", BottomCopper, -0.05),
            Mesh::block("board_faces", low, [10.0, 4.0, 0.05]),
        ],
        thickness: 0.1,
        ..Scene::default()
    });
    let body = scene.meshes.last_mut().ok_or("no body")?;
    body.surface = ecad_scene::Surface::Laminate;
    for lift in [0.0, 30.0] {
        let there = Pose::at([0.0, 0.0, lift]).transform()?;
        let scene = Scene3dData::assembled([(3, &scene, there)])?;
        // The lowest and the highest point of each question, for two meshes in one layer of values.
        let asked = |second: usize| {
            let scale = ColorScale::linear(-1.0, 1.0)?;
            let mut layer = FieldLayer::new(&scene, FieldInfo::default(), scale);
            let meshes = [0, second].map(|i| scene.meshes[i].id);
            let mut asked = Vec::new();
            Sampler::new(11, 1.0).put(&mut layer, &scene, meshes, |points| {
                let heights: Vec<f32> = points.map(|p| (p[2] - lift) as f32).collect();
                let ends = [f32::min, f32::max].map(|of| heights.iter().copied().reduce(of));
                asked.push(ends.map(|z| (z.unwrap_or(f32::NAN) * 1000.0).round() as i32));
                Samples::new(heights)
            })?;
            Ok::<_, Failure>(asked)
        };
        let top = [50, 50];
        assert_eq!(asked(1)?, [top], "the mask has the values of its copper");
        assert_eq!(asked(2)?, [top, [-30, -30]]);
        assert_eq!(asked(3)?, [top, [-50, -50]]);
        assert_eq!(asked(4)?, [top, [-50, 50]], "the body has both faces");
    }
    Ok(())
}

/// What a layer says at a point of a surface that looks along `normal`.
fn read_at(
    layer: &FieldLayer,
    scene: &Scene3dData,
    [at, beside]: [V3; 2],
    normal: V3,
) -> Result<Option<f32>, Failure> {
    let path = [at, beside];
    let along = layer.profile(scene, None, &path, Spacing::Count(2), normal, 1e-3)?;
    Ok(along.points.first().ok_or("no point")?.reading().value())
}

/// PV-FIELD-1.12: single precision puts the sides of these blocks outside of cells of the same size.
#[test]
fn a_body_as_large_as_its_cell_has_the_value_of_the_cell_on_all_sides() -> Result<(), Failure> {
    let material = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
    let info = FieldInfo {
        id: "t".into(),
        name: "T".into(),
        unit: "K".into(),
        ..FieldInfo::default()
    };
    let turned = Pose {
        position: [31.0, -7.0, 12.0],
        rotation: [20.0, -50.0, 70.0],
    };
    for size in [[10.0, 8.0, 1.6], [20.2, 10.4, 0.79], [4.0, 2.0, 1.0]] {
        let half = size.map(|v| v / 2.0);
        let block = Mesh::block("block", half.map(|v| -v), half);
        let one = Scene3dData::from_meshes([(block, material.clone())]);
        for pose in [Pose::default(), turned] {
            let place = pose.transform()?;
            let mut scene = Scene3dData::default();
            scene.append(&one, &place, 1, 0)?;
            let axes = Transform::IDENTITY.axes().map(|a| place.direction(a));
            let cell = |z: f64, height: f64| Cuboid {
                center_mm: place.point([0.0, 0.0, z]),
                axes,
                size_mm: [size[0], size[1], height],
            };
            // The block, and the air over it.
            let cells = vec![cell(0.0, size[2]), cell(half[2] + 1.5, 3.0)];
            let cells = CellMesh::new(scene.revision(), cells)?;
            let values = Samples::new(vec![90.0, 25.0]);
            let field = cells.field(scene.revision(), info.clone(), values)?;
            let block = scene.meshes.first().ok_or("no block")?.id;
            let surface = CellSurface::new(&scene, &cells, [block])?;
            let layer = surface.layer(&scene, &field, ColorScale::linear(0.0, 100.0)?)?;
            for axis in 0..3 {
                for side in [-1.0, 1.0] {
                    let on = |share: f64| {
                        let mut p = half.map(|v| v * share);
                        p[axis] = side * half[axis];
                        place.point(p)
                    };
                    let mut normal = [0.0; 3];
                    normal[axis] = side;
                    let normal = place.direction(normal);
                    let value = read_at(&layer, &scene, [on(0.3), on(0.31)], normal)?;
                    assert_eq!(value, Some(90.0), "{size:?}, axis {axis}, side {side}");
                }
            }
        }
    }
    Ok(())
}

/// PV-ASM-1.4, PV-ASM-1.6, PV-FIELD-3.3: the value at a place of a board never becomes that of another
/// place.
#[test]
fn values_go_along_with_their_board_and_triangles_of_a_host_wait() -> Result<(), Failure> {
    let (board, _) = strip()?;
    let mut scene = Scene3dData::default();
    let start = Pose::at([2.0, 1.0, 5.0]);
    scene.append(&board, &start.transform()?, 1, 0)?;
    scene.append(&board, &Pose::at([60.0, 0.0, 0.0]).transform()?, 2, 10)?;
    let [mesh, other] = [0, 1].map(|i| scene.meshes[i].id);
    // The places of the first board by its own X, which is not that of the scene.
    let own_x = |p: V3| (p[0] - 2.0) as f32;
    let layer = || -> Result<FieldLayer, Failure> {
        let scale = ColorScale::linear(0.0, 10.0)?;
        Ok(FieldLayer::new(&scene, FieldInfo::default(), scale))
    };
    let plane = Plane::across([0.0, 0.0, 5.0 + TOP], [0.0, 0.0, 1.0])?;
    let read = |p: V3| Reading::Value(own_x(p));
    let grid = Grid2::over(&plane, [2.0, 1.0], [12.0, 5.0], [11, 5], read)?;
    let mut on_grid = layer()?;
    on_grid.on_grid(&scene, mesh, &Arc::new(grid), 0.1)?;
    let mut on_vertices = layer()?;
    let corners = scene.mesh(mesh).ok_or("no mesh")?.scene_points();
    on_vertices.on_vertices(
        &scene,
        mesh,
        Samples::new(corners.map(own_x).collect::<Vec<_>>()),
    )?;
    let sampler = Sampler::new(11, 1.0);
    let ask = |points: &mut dyn ExactSizeIterator<Item = V3>| {
        Samples::new(points.map(own_x).collect::<Vec<_>>())
    };
    let mut sampled = layer()?;
    sampler.put(&mut sampled, &scene, [mesh, other], ask)?;
    let surface = SurfaceMesh::divided(&scene, mesh, 1.0)?;
    let mut divided = layer()?;
    let values = Samples::new(surface.points().map(own_x).collect::<Vec<_>>());
    divided.on(&scene, &surface, SurfaceSamples::Vertices(values))?;
    let mut of_host = layer()?;
    let triangles = ResultSurface {
        name: "results",
        positions: &[[2.0, 1.0, 5.8], [22.0, 1.0, 5.8], [2.0, 21.0, 5.8]],
        indices: &[0, 1, 2],
        transform: Transform::IDENTITY,
        on: Some(mesh),
    };
    let seven = SurfaceSamples::Triangles(Samples::new(vec![7.0]));
    of_host.on_surface(&scene, &triangles, seven)?;
    let stated = Stated {
        same_quantity: true,
        registered: true,
        frames: FrameMatch::ANY,
    };
    let zero = |layer: &FieldLayer| {
        let layer = Arc::new(layer.clone());
        Difference::new(&scene, &layer, &layer, stated, 0.0)
    };
    let zeros = [zero(&on_grid)?, zero(&divided)?];

    let mut now = scene.clone();
    let away = [
        Pose::at([7.0, 1.0, 5.0]),
        Pose {
            position: [-30.0, 4.0, 9.0],
            rotation: [20.0, 180.0, 75.0],
        },
        start,
    ];
    for pose in away {
        now.set_instance_pose(1, pose)?;
        let place = pose.transform()?;
        let at = |x: f64| {
            let on = [x, x + 0.01].map(|x| place.point([x, 2.0, TOP]));
            (on, place.direction([0.0, 0.0, 1.0]))
        };
        for x in [0.5, 2.0, 7.0, 9.5] {
            let (on, up) = at(x);
            for layer in [&on_grid, &on_vertices, &sampled, &divided] {
                let value = read_at(layer, &now, on, up)?.ok_or("no value")?;
                assert!(
                    (value - x as f32).abs() < 1e-3,
                    "{value} at {x} in {pose:?}"
                );
            }
            let value = read_at(&of_host, &now, on, up)?;
            assert_eq!(value, (pose == start).then_some(7.0), "{pose:?}");
        }
        for (layer, zero) in [&on_grid, &divided].into_iter().zip(&zeros) {
            let hottest = layer.hotspots(&now, Extreme::Highest, 1, 0.0)?;
            let hottest = hottest.first().ok_or("no hot spot")?;
            let own = place.inverse().point(hottest.world);
            assert!((own[0] - 10.0).abs() < 1e-4, "{own:?}");
            let both = zero.read(&now, hottest).ok_or("nothing there")?;
            assert_eq!((both.a, both.b), (hottest.reading, hottest.reading));
        }
        // The board that stays has the values of its place all the time.
        let on = [[62.0, 2.0, TOP], [62.1, 2.0, TOP]];
        let value = read_at(&sampled, &now, on, [0.0, 0.0, 1.0])?;
        assert_eq!(value, Some(60.0), "{pose:?}");
    }
    Ok(())
}

/// PV-FIELD-3.8: what a `Sampler` keeps of a body is where the body is when it is asked again.
#[test]
fn a_sampler_asks_for_the_places_of_a_body_that_moved() -> Result<(), Failure> {
    let material = Material::from_srgb_f32("metal", [0.7; 4], 0.9, 0.3);
    let block = Mesh::block("block", [0.0; 3], [10.0, 4.0, 2.0]);
    let one = Scene3dData::from_meshes([(block, material)]);
    let mut scene = Scene3dData::default();
    scene.append(&one, &Transform::IDENTITY, 1, 0)?;
    let body = scene.meshes.first().ok_or("no body")?.id;
    let sampler = Sampler::new(11, 1.0);
    for x in [0.0, 50.0, -20.0] {
        scene.set_instance_pose(1, Pose::at([x, 0.0, 0.0]))?;
        let info = FieldInfo::default();
        let mut layer = FieldLayer::new(&scene, info, ColorScale::linear(0.0, 100.0)?);
        sampler.put(&mut layer, &scene, [body], |points| {
            Samples::new(points.map(|p| p[0] as f32).collect::<Vec<_>>())
        })?;
        let on = [[x + 3.3, 2.0, 2.0], [x + 3.4, 2.0, 2.0]];
        let value = read_at(&layer, &scene, on, [0.0, 0.0, 1.0])?.ok_or("no value")?;
        assert!((f64::from(value) - x - 3.3).abs() < 1e-3, "{value} at {x}");
    }
    Ok(())
}

/// Three strips along X. The first instance lies between the other two.
fn strips() -> Result<Scene3dData, Failure> {
    let (board, _) = strip()?;
    let mut scene = Scene3dData::default();
    for (instance, x) in [(1, 20.0), (2, 0.0), (3, 90.0)] {
        scene.append(&board, &Pose::at([x, 0.0, 0.0]).transform()?, instance, 0)?;
    }
    Ok(scene)
}

/// PV-FIELD-43.10: the grid of a `Sampler` spans all boards, and is the same again after a board between
/// others has moved.
#[test]
fn two_runs_made_before_and_after_a_move_have_no_difference_on_grids() -> Result<(), Failure> {
    let stated = Stated {
        same_quantity: true,
        registered: true,
        frames: FrameMatch::ANY,
    };
    let sampler = Sampler::new(101, 1.0);
    let run = |scene: &Scene3dData, on: &[MeshId], divides: bool| -> Result<_, Failure> {
        let info = FieldInfo::default();
        let mut layer = FieldLayer::new(scene, info, ColorScale::linear(0.0, 300.0)?);
        let along = |p: V3| (3.0 * p[0]) as f32;
        if divides {
            for id in on {
                let surface = SurfaceMesh::divided(scene, *id, 1.0)?;
                let values = surface.points().map(along).collect::<Vec<_>>();
                layer.on(
                    scene,
                    &surface,
                    SurfaceSamples::Vertices(Samples::new(values)),
                )?;
            }
        } else {
            sampler.put(&mut layer, scene, on.iter().copied(), |points| {
                Samples::new(points.map(along).collect::<Vec<_>>())
            })?;
        }
        Ok(Arc::new(layer))
    };
    let before = strips()?;
    let all: Vec<MeshId> = before.meshes.iter().map(|m| m.id).collect();
    let others: Vec<MeshId> = all.iter().copied().filter(|m| m.instance != 1).collect();
    let mut after = before.clone();
    after.set_instance_pose(1, Pose::at([40.0, 0.0, 0.0]))?;
    for divides in [false, true] {
        let a = run(&before, &all, divides)?;
        let refused = Difference::new(&after, &a, &run(&after, &all, divides)?, stated, 0.0);
        assert_eq!(refused.err(), Some(DifferenceError::Revision), "{divides}");
        // Both of one place, shown at another one.
        let same = Difference::new(&after, &a, &run(&before, &all, divides)?, stated, 0.0)?;
        assert_eq!(same.layer().stats().bounds, Some((0.0, 0.0)));
        // The boards that stayed are compared.
        let a = run(&before, &others, divides)?;
        let made = Difference::new(&after, &a, &run(&after, &others, divides)?, stated, 0.0)?;
        assert_eq!(made.layer().stats().bounds, Some((0.0, 0.0)));
        assert_eq!(made.apart(), 0);
        let on = [[92.0, 2.0, TOP], [92.1, 2.0, TOP]];
        let value = read_at(made.layer(), &after, on, [0.0, 0.0, 1.0])?;
        assert_eq!(value, Some(0.0), "{divides}");
    }

    // The same place by other angles has other last bits, while another board moved on.
    let turned = |rotation| Pose {
        position: [20.0, 0.0, 0.0],
        rotation,
    };
    let (mut first, mut back) = (before.clone(), before);
    first.set_instance_pose(1, turned([0.0, 0.0, 37.3]))?;
    back.set_instance_pose(1, turned([180.0, 180.0, 37.3 - 180.0]))?;
    back.set_instance_pose(2, Pose::at([0.0, 30.0, 0.0]))?;
    assert_ne!(first.instance_transform(1), back.instance_transform(1));
    let of_board = grid(3.0)?;
    let run = |scene: &Scene3dData| -> Result<_, Failure> {
        let scale = ColorScale::linear(0.0, 30.0)?;
        let mut layer = FieldLayer::new(scene, FieldInfo::default(), scale);
        let there = of_board.placed(&scene.instance_transform(1))?;
        layer.on_grid(scene, all[0], &Arc::new(there), 0.1)?;
        Ok(Arc::new(layer))
    };
    Difference::new(&back, &run(&first)?, &run(&back)?, stated, 1e-9)?;
    Ok(())
}

/// PV-ASM-1.4, PV-FIELD-40.1: the places of one frame hold for the next one, which was made after the
/// board had moved.
#[test]
fn places_hold_for_frames_made_before_and_after_a_move() -> Result<(), Failure> {
    let mut scene = strips()?;
    let id = scene.meshes.first().ok_or("no mesh")?.id;
    let of_board = grid(3.0)?;
    let surface = SurfaceMesh::divided(&scene, id, 1.0)?;
    let frame = |scene: &Scene3dData, divides: bool| -> Result<FieldLayer, Failure> {
        let info = FieldInfo::default();
        let mut layer = FieldLayer::new(scene, info, ColorScale::linear(0.0, 30.0)?);
        if divides {
            let values = Samples::new(vec![4.0; surface.points().len()]);
            layer.on(scene, &surface, SurfaceSamples::Vertices(values))?;
        } else {
            let there = of_board.placed(&scene.instance_transform(1))?;
            layer.on_grid(scene, id, &Arc::new(there), 0.1)?;
        }
        Ok(layer)
    };
    let poses = [[20.0, -50.0, 70.0], [-31.0, 12.0, 5.0], [77.0, 3.0, 141.0]];
    let mut frames = Vec::new();
    for rotation in poses {
        let position = [33.3, -7.7, 12.1];
        scene.set_instance_pose(1, Pose { position, rotation })?;
        frames.push([frame(&scene, false)?, frame(&scene, true)?]);
    }
    let place = scene.instance_transform(1);
    let path = [1.5, 9.5].map(|x| place.point([x, 2.0, TOP]));
    let up = place.direction([0.0, 0.0, 1.0]);
    for kind in 0..2 {
        let first = &frames[0][kind];
        let places = LayerPlaces::of(&scene, first);
        let along = first.profile_places(&scene, None, &path, Spacing::Count(9), up, 0.1)?;
        let values = |layer: &FieldLayer| -> Result<Vec<_>, Failure> {
            let profile = along.read(&scene, layer)?;
            let values = profile.points.iter().map(|p| p.reading().value());
            Ok(values
                .map(|v| v.map(|v| (v * 1000.0).round() as i32))
                .collect())
        };
        for layer in frames.iter().map(|f| &f[kind]) {
            assert!(places.fits(&scene, layer), "{kind}");
            let hottest = places.hotspots(&scene, layer, Extreme::Highest, 1, 0.0)?;
            assert_eq!(hottest.len(), 1);
            assert_eq!(places.gaps(&scene, layer, 9)?.regions.len(), 1 - kind);
            assert_eq!(values(layer)?, values(first)?);
        }
    }
    Ok(())
}
