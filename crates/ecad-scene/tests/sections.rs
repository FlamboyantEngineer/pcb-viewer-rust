//! Sections through a scene without a view (`specs/FIELDS-SECTIONS.md` PV-FIELD-24 and 26).

use std::cell::Cell;

use ecad_field::Plane;
use ecad_model::Board;
use ecad_model::board::Track;
use ecad_model::geometry::{Contour, Point, Shape, mm};
use ecad_model::layer::Layer;
use ecad_scene::assembly::{Axis, Pose};
use ecad_scene::section::{
    AxisSection, HeightOf, PlaneEvent, SectionBody, SectionPlane, SectionTool, cut_scene,
    layer_heights,
};
use ecad_scene::{MemoryModels, OrbitCamera, Scene3dData, SceneLayer, ViewPreset};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{Material, SceneOptions};

type Failure = Box<dyn std::error::Error>;

/// The length of the outlines and the area of the inside.
fn size(body: &SectionBody) -> (f64, f64) {
    let length = body.lines.iter().map(|line| {
        let next = line.points.iter().cycle().skip(1);
        let sides = line.points.iter().zip(next);
        let sides = sides.take(line.points.len() - usize::from(!line.closed));
        sides
            .map(|(a, b)| (a[0] - b[0]).hypot(a[1] - b[1]))
            .sum::<f64>()
    });
    let area = body.faces.iter().map(|[a, b, c]| {
        ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0
    });
    (length.sum(), area.sum())
}

/// 20 × 10 mm and 1.6 mm thick, with a track of 1 mm on the top along X and one on the bottom.
fn board() -> Scene3dData {
    let track = |layer| Track {
        layer,
        width: mm(1.0),
        shape: Shape::Line {
            start: Point::from_mm(-5.0, 0.0),
            end: Point::from_mm(5.0, 0.0),
        },
        net: None,
        component: None,
        id: None,
    };
    let corner = |x, y| Point::from_mm(x, y);
    let board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(corner(-10.0, -5.0), corner(10.0, 5.0))],
        tracks: vec![track(Layer::TOP_COPPER), track(Layer::BOTTOM_COPPER)],
        ..Board::default()
    };
    Scene3dData::build(
        &board,
        &SceneOptions::default(),
        &mut MemoryModels::default(),
    )
}

/// PV-FIELD-24.12
#[test]
fn each_body_in_a_plane_has_its_outline_and_its_inside() -> Result<(), Failure> {
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.7, 1.0], 0.9, 0.3);
    let block = Mesh::block("block", [-5.0; 3], [5.0; 3]);
    let block = Scene3dData::from_meshes([(block, metal)]);
    let mut scene = Scene3dData::default();
    for (instance, x) in [(1, 0.0), (2, 30.0), (3, 60.0)] {
        // The last one lies behind the plane.
        let y = if instance == 3 { 20.0 } else { 0.0 };
        scene.append(&block, &Pose::at([x, y, 0.0]).transform()?, instance, 0)?;
    }
    let plane = Plane::across([0.0; 3], [0.0, -1.0, 0.0])?;
    let bodies = cut_scene(&scene, &plane, &|| true).ok_or("it was not stopped")?;
    let names: Vec<_> = bodies.iter().map(|b| b.mesh.instance).collect();
    assert_eq!(names, [1, 2]);
    for (body, x) in bodies.iter().zip([0.0, 30.0]) {
        let (length, area) = size(body);
        assert!((length - 40.0).abs() < 1e-6, "{length}");
        assert!((area - 100.0).abs() < 1e-4, "{area}");
        assert!(body.lines.iter().all(|line| line.closed));
        let mut points = body.lines.iter().flat_map(|line| &line.points);
        assert!(points.all(|p| (p[0] - x).abs() < 5.0 + 1e-6), "{body:?}");
    }
    Ok(())
}

/// PV-FIELD-24.12, PV-FIELD-24.5
#[test]
fn a_foil_in_a_plane_is_as_thick_as_the_board_says() -> Result<(), Failure> {
    let scene = board();
    let across = Plane::across([0.0; 3], [1.0, 0.0, 0.0])?;
    let bodies = cut_scene(&scene, &across, &|| true).ok_or("it was not stopped")?;
    let layers = bodies.iter().map(|b| scene.mesh(b.mesh).map(|m| m.layer));
    let layers: Vec<_> = layers.collect::<Option<_>>().ok_or("no such mesh")?;
    let place = |layer| layers.iter().position(|l| *l == layer).ok_or("not there");
    let (board, copper) = (place(SceneLayer::Board)?, place(SceneLayer::TopCopper)?);
    assert!(board < copper, "the copper is painted over the laminate");
    let (_, area) = size(&bodies[copper]);
    assert!(
        (area - 0.035).abs() < 1e-4,
        "1 mm wide and 0.035 mm thick: {area}"
    );
    assert!(bodies[copper].lines.iter().all(|line| !line.closed));
    Ok(())
}

/// PV-FIELD-24.12
#[test]
fn a_cut_that_takes_several_steps_is_whole_or_stopped() -> Result<(), Failure> {
    // More triangles than one step reads.
    let mut mesh = Mesh::new("sheets", 0);
    for i in 0..80_000_u32 {
        let x = f64::from(i) * 0.01;
        let ring = vec![[x, 0.0], [x + 0.005, 0.0], [x + 0.005, 1.0], [x, 1.0]];
        mesh.prism(&[ring], 0.0, 1.0);
    }
    let metal = Material::from_srgb_f32("metal", [0.7, 0.7, 0.7, 1.0], 0.9, 0.3);
    let scene = Scene3dData::from_meshes([(mesh, metal)]);
    let steps = Cell::new(0);
    let count = || {
        steps.set(steps.get() + 1);
        true
    };
    // Through some of them only.
    let plane = Plane::across([0.0, 0.0, 0.5], [1.0, 0.0, 1.0])?;
    let whole = cut_scene(&scene, &plane, &count).ok_or("it was not stopped")?;
    assert!(
        steps.get() > 1 && !whole.is_empty(),
        "{} steps",
        steps.get()
    );
    assert_eq!(cut_scene(&scene, &plane, &|| false), None);
    let last = steps.get();
    steps.set(0);
    let stop = || {
        steps.set(steps.get() + 1);
        steps.get() < last
    };
    assert_eq!(cut_scene(&scene, &plane, &stop), None, "stopped on the way");
    Ok(())
}

/// PV-FIELD-26.3
#[test]
fn every_level_board_has_its_heights() -> Result<(), Failure> {
    let board = board();
    let up = |z| Pose::at([0.0, 0.0, z]);
    let over = Pose {
        position: [0.0, 0.0, 10.0],
        rotation: [180.0, 0.0, 30.0],
    };
    let steep = Pose {
        position: [40.0, 0.0, 0.0],
        rotation: [0.0, 90.0, 0.0],
    };
    let scene = Scene3dData::assembled([
        (1, &board, up(0.0).transform()?),
        (2, &board, over.transform()?),
        (3, &board, steep.transform()?),
    ])?;
    let copper = |layer: &str| HeightOf::Copper(layer.into());
    let (top, bottom) = (copper("top_copper"), copper("bottom_copper"));
    let own = layer_heights(&board);
    assert_eq!(own.iter().map(|h| h.instance).max(), Some(0));
    let high = own.iter().find(|h| h.of == top).ok_or("no top")?.z;
    assert!(high > 0.7);
    let heights = layer_heights(&scene);
    let expected = [
        (bottom.clone(), 2, 10.0 + high),
        (HeightOf::Middle, 2, 10.0),
        (top.clone(), 2, 10.0 - high),
        (top, 1, high),
        (HeightOf::Middle, 1, 0.0),
        (bottom, 1, -high),
    ];
    assert_eq!(heights.len(), expected.len(), "{heights:?}");
    for (height, (of, instance, z)) in heights.iter().zip(expected) {
        assert_eq!((&height.of, height.instance), (&of, instance));
        assert!((height.z - z).abs() < 1e-6, "{height:?}");
    }
    assert_eq!(heights[3].to_string(), "Top copper of instance 1");
    assert_eq!(copper("inner_copper_2").to_string(), "Inner copper 2");
    Ok(())
}

/// PV-FIELD-26.3
#[test]
fn a_section_snaps_to_a_height_of_the_host() -> Result<(), Failure> {
    let mut section = SectionPlane::default();
    let plane = section.plane()?.moved(7.93);
    section.follow(&PlaneEvent::Previewed { plane, reach: 0.1 }, &[3.0, 8.0]);
    assert!((section.offset - 8.0).abs() < 1e-12);
    Ok(())
}

/// PV-FIELD-26.10
#[test]
fn a_drag_of_the_switched_section_is_one_change_and_escape_is_none() -> Result<(), Failure> {
    let scene = board();
    let mut camera = OrbitCamera::default();
    camera.preset(ViewPreset::Front);
    let mut tool = SectionTool::default();
    assert_eq!(tool.clip(), None);
    assert!(!tool.follow(&[PlaneEvent::Began]), "nothing is cut");
    tool.toggle(&scene, &camera);
    let first = tool.section().ok_or("not cut")?;
    assert_eq!(first, AxisSection::through_middle(Axis::Y, &scene, &camera));
    assert!(tool.has_handles());

    let place = |offset| AxisSection { offset, ..first }.plane();
    let preview = |plane| PlaneEvent::Previewed { plane, reach: 0.0 };
    assert!(!tool.follow(&[PlaneEvent::Began, preview(place(1.0)?)]));
    assert!(!tool.follow(&[preview(place(2.0)?)]));
    assert_eq!(tool.section(), Some(first), "not before the hand lets go");
    let seen = tool.clip().ok_or("not cut")?;
    assert_eq!(seen.planes().next(), Some(&place(2.0)?));
    // The host gives what it has saved in every frame, and the drag goes on.
    tool.set(Some(first));
    let (from, to) = (place(first.offset)?, place(2.0)?);
    assert!(tool.follow(&[PlaneEvent::Committed { from, to }]));
    let moved = tool.section().ok_or("not cut")?;
    assert_eq!(
        moved,
        AxisSection {
            offset: 2.0,
            ..first
        }
    );

    let cancelled = PlaneEvent::Cancelled { plane: to };
    assert!(!tool.follow(&[PlaneEvent::Began, preview(place(3.0)?), cancelled]));
    assert_eq!(tool.shown(), Some(moved));

    // Off, and on again where it was.
    tool.toggle(&scene, &camera);
    assert_eq!((tool.section(), tool.clip()), (None, None));
    assert!(!tool.has_handles());
    tool.toggle(&scene, &camera);
    assert_eq!(tool.section(), Some(moved));
    tool.set_handles(false);
    assert!(!tool.has_handles() && tool.clip().is_some());
    Ok(())
}
