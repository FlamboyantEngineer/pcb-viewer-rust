//! What the values of a field say without a view (`specs/FIELDS.md`, `specs/FIELDS-DIAGNOSTICS.md`,
//! `specs/FIELDS-REVIEW.md`).

use std::sync::Arc;

use ecad_field::{
    ColorScale, Extreme, FieldInfo, FrameMatch, Grid2, Plane, Reading, Samples, Spacing, Stated,
    Validity,
};
use ecad_scene::field::{
    Difference, FieldLayer, FieldPlane, LayerPlaces, MarkChoice, SampleId, Sampler,
};
use ecad_scene::{MeshId, Scene3dData};
use pcb_scene3d::Scene;
use pcb_scene3d::mesh::Mesh;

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
