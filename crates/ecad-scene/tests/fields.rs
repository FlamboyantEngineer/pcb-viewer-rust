//! What the values of a field say without a view (`specs/FIELDS.md`, `specs/FIELDS-DIAGNOSTICS.md`,
//! `specs/FIELDS-REVIEW.md`).

use std::sync::Arc;

use ecad_field::{
    CellMesh, ColorScale, Cuboid, Extreme, FieldInfo, FrameMatch, Grid2, Plane, Reading, Samples,
    Spacing, Stated, Transform, V3, Validity,
};
use ecad_scene::assembly::Pose;
use ecad_scene::field::{
    CellSurface, Difference, FieldLayer, FieldPlane, LayerPlaces, MarkChoice, SampleId, Sampler,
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
