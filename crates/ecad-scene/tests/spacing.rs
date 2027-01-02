//! Clearance and creepage in scenes (PV-SPACE-6): packages with their leads, housings and other boards.

use std::sync::atomic::AtomicBool;

use ecad_field::Transform;
use ecad_model::Board;
use ecad_model::board::{Component, Model3d, ModelSet, Net, Pad, PadKind, PadShape};
use ecad_model::geometry::{Contour, Point, Point3, Size, mm};
use ecad_model::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use ecad_scene::assembly::Pose;
use ecad_scene::spacing::{
    Included, PartNote, SceneConductor, SceneEnd, SceneOn, ScenePath, SceneSpacing, spacing,
    spacing_until,
};
use ecad_scene::{MemoryModels, Scene3dData};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::spacing::SpacingOptions;
use pcb_scene3d::{Material, SceneOptions};

type V3 = [f64; 3];
type Failure = Box<dyn std::error::Error>;

const NOTHING: Included = Included {
    packages: false,
    others: false,
};
const PACKAGES: Included = Included {
    packages: true,
    others: false,
};
const ALL: Included = Included {
    packages: true,
    others: true,
};

/// A file with some blocks.
fn stl(blocks: &[(V3, V3)]) -> Vec<u8> {
    let mut text = String::from("solid blocks\n");
    for (low, high) in blocks {
        let mesh = Mesh::block("", *low, *high);
        for t in mesh.indices.as_chunks::<3>().0 {
            text += "facet normal 0 0 0\nouter loop\n";
            for i in t {
                let [x, y, z] = mesh.positions[*i as usize];
                text += "vertex";
                for v in [x, y, z] {
                    text.push(' ');
                    text += &v.to_string();
                }
                text.push('\n');
            }
            text += "endloop\nendfacet\n";
        }
    }
    text += "endsolid blocks\n";
    text.into_bytes()
}

/// A coupler over 8 mm: a body of 6 × 4 × 3 mm that stands 0.5 mm above the board, and two leads that come out of its ends
/// at the pads of L and N, 8 mm apart from edge to edge. Its board is 40 × 20 mm around the origin.
fn board() -> Board {
    let pad = |number: &str, net, x| Pad {
        component: Some(0),
        number: number.into(),
        kind: PadKind::Smd,
        position: Point::from_mm(x, 0.0),
        shape: PadShape::Rect,
        size: Size::new(mm(2.0), mm(2.0)),
        copper: Some(LayerSpan::on(Layer::TOP_COPPER)),
        net: Some(net),
        ..Pad::default()
    };
    let row = |material, layer, thickness| StackEntry {
        layer,
        material,
        thickness: mm(thickness),
        ..StackEntry::default()
    };
    Board {
        outlines: vec![Contour::rect(
            Point::from_mm(-20.0, -10.0),
            Point::from_mm(20.0, 10.0),
        )],
        stackup: vec![
            row(StackMaterial::Copper, Some(Layer::TOP_COPPER), 0.035),
            row(StackMaterial::Dielectric, None, 1.5),
            row(StackMaterial::Copper, Some(Layer::BOTTOM_COPPER), 0.035),
        ],
        thickness: mm(1.57),
        nets: ["L", "N"].map(Net::new).into(),
        pads: vec![pad("1", 0, -5.0), pad("2", 1, 5.0)],
        components: vec![Component {
            designator: "U1".into(),
            models: vec![
                Model3d::from_path("body.stl"),
                Model3d::from_path("leads.stl"),
            ],
            ..Component::default()
        }],
        ..Board::new(2)
    }
}

fn files() -> MemoryModels {
    let body = stl(&[([-3.0, -2.0, 0.5], [3.0, 2.0, 3.5])]);
    let leads = stl(&[
        ([-5.5, -0.5, 0.0], [-3.0, 0.5, 1.5]),
        ([3.0, -0.5, 0.0], [5.5, 0.5, 1.5]),
    ]);
    let mut models = MemoryModels::default();
    models.files.insert("body.stl".into(), body.into());
    models.files.insert("leads.stl".into(), leads.into());
    models
}

fn scene(board: &Board, has_metal: bool) -> Scene3dData {
    let options = SceneOptions {
        placeholders: false,
        ..SceneOptions::default()
    };
    let mut scene = Scene3dData::build(board, &options, &mut files());
    let own = scene.meshes.iter_mut().filter(|m| m.id.component.is_some());
    if has_metal && let Some(leads) = own.last() {
        leads.metallic = 0.9;
    }
    scene
}

fn net(instance: u32, net: usize) -> SceneEnd {
    SceneEnd::Net { instance, net }
}

fn find(
    scene: &Scene3dData,
    boards: &[(u32, &Board)],
    ends: [SceneEnd; 2],
    included: Included,
) -> SceneSpacing {
    spacing(scene, boards, ends, included, &SpacingOptions::default()).expect("both ends are there")
}

fn length(path: Option<&ScenePath>) -> f64 {
    path.map_or(f64::NAN, |p| p.length)
}

fn close(value: f64, expected: f64) {
    assert!((value - expected).abs() < 0.01, "{value} is not {expected}");
}

const PART: SceneOn = SceneOn::Part {
    instance: 0,
    component: Some(0),
};

/// PV-SPACE-6.2, 6.3
#[test]
fn the_leads_of_a_package_count_only_when_packages_do() {
    let board = board();
    let scene = scene(&board, true);
    let ends = [net(0, 0), net(0, 1)];
    let bare = find(&scene, &[(0, &board)], ends, NOTHING);
    close(length(bare.clearance.as_ref()), 8.0);
    close(length(bare.creepage.as_ref()), 8.0);
    assert_eq!(bare.parts, []);

    let found = find(&scene, &[(0, &board)], ends, PACKAGES);
    // From lead to lead, below the body and over it.
    close(length(found.clearance.as_ref()), 6.0);
    close(length(found.creepage.as_ref()), 6.0);
    let creepage = found.creepage.expect("the body joins them");
    assert_eq!(creepage.ends, [PART, PART]);
    assert_eq!(creepage.legs, [PART]);
    assert_eq!(found.parts, []);
}

/// PV-SPACE-6.4
#[test]
fn a_model_without_metal_has_the_leads_that_stand_on_its_pads() {
    let board = board();
    let scene = scene(&board, false);
    let found = find(&scene, &[(0, &board)], [net(0, 0), net(0, 1)], PACKAGES);
    close(length(found.clearance.as_ref()), 6.0);
    let assumed = PartNote::AssumedLeads {
        instance: 0,
        component: 0,
    };
    assert_eq!(found.parts, [assumed]);
}

/// PV-SPACE-6.5
#[test]
fn a_component_without_a_model_or_a_lead_on_its_pad_is_noted() {
    let mut board = board();
    board.components[0].models.clear();
    let bare = scene(&board, false);
    let found = find(&bare, &[(0, &board)], [net(0, 0), net(0, 1)], PACKAGES);
    close(length(found.clearance.as_ref()), 8.0);
    let missing = PartNote::NoModel {
        instance: 0,
        component: 0,
    };
    assert_eq!(found.parts, [missing]);
    // Neither is a part without pads, such as a heat sink, whose file is not there.
    board.components[0].models = vec![Model3d::from_path("lost.stl")];
    board.pads.iter_mut().for_each(|p| p.component = None);
    let lost = scene(&board, false);
    let found = find(&lost, &[(0, &board)], [net(0, 0), net(0, 1)], PACKAGES);
    assert_eq!(found.parts, [missing]);

    let mut board = self::board();
    board.pads[1].position = Point::from_mm(9.0, 0.0);
    let scene = scene(&board, true);
    let found = find(&scene, &[(0, &board)], [net(0, 0), net(0, 1)], PACKAGES);
    let floating = PartNote::NoLeads {
        instance: 0,
        component: 0,
    };
    assert_eq!(found.parts, [floating]);
    // A guessed lead can count for one net even when another lacks a lead.
    let guessed = self::scene(&board, false);
    let mixed = find(&guessed, &[(0, &board)], [net(0, 0), net(0, 1)], PACKAGES);
    let assumed = PartNote::AssumedLeads {
        instance: 0,
        component: 0,
    };
    assert_eq!(mixed.parts, [assumed, floating]);
    // The lead that stands on no pad is no part of N. The way goes along the board below it, which is nearer
    // than over it, so it runs over no conductor.
    let creepage = found.creepage.expect("over the board");
    close(creepage.length, 11.025);
    assert_eq!(creepage.over, []);
}

/// PV-SPACE-6.3
#[test]
fn metal_that_a_creepage_path_runs_over_is_named() -> Result<(), Failure> {
    let mut board = board();
    board.cutouts = vec![Contour::rect(
        Point::from_mm(-1.0, -9.0),
        Point::from_mm(1.0, 9.0),
    )];
    let own = scene(&board, true);
    // A bar fills the slot and ends with the faces of the board, so the way straight over it is the shortest.
    for (metallic, conducts) in [(0.9, true), (0.0, false)] {
        let bar = Mesh::block("bar", [-1.0, -9.0, -0.75], [1.0, 9.0, 0.75]);
        let material = Material::from_srgb_f32("bar", [0.5, 0.5, 0.5, 1.0], metallic, 0.5);
        let bar = Scene3dData::from_meshes([(bar, material)]);
        let parts = [
            (1, &own, Transform::IDENTITY),
            (2, &bar, Transform::IDENTITY),
        ];
        let all = Scene3dData::assembled(parts)?;
        let housing = Included {
            packages: false,
            others: true,
        };
        let found = find(&all, &[(1, &board)], [net(1, 0), net(1, 1)], housing);
        let creepage = found.creepage.expect("over the bar");
        close(creepage.length, 8.0);
        let bar = SceneConductor::Part {
            instance: 2,
            component: None,
        };
        let over = conducts.then_some(bar);
        assert_eq!(creepage.over, Vec::from_iter(over));
    }
    Ok(())
}

/// PV-SPACE-6.5
#[test]
fn a_missing_analysis_model_is_reported_even_without_pads() {
    let mut board = board();
    let mount = Component {
        analysis_models: vec![Model3d::from_path("missing.stl")],
        ..Component::default()
    };
    board.components.push(mount.clone());
    board.components.push(Component {
        do_not_populate: true,
        ..mount
    });
    let options = SceneOptions {
        models: ModelSet::Analysis,
        ..SceneOptions::default()
    };
    let scene = Scene3dData::build(&board, &options, &mut files());
    let found = find(&scene, &[(0, &board)], [net(0, 0), net(0, 1)], PACKAGES);
    assert!(found.parts.contains(&PartNote::NoModel {
        instance: 0,
        component: 1
    }));
    assert!(!found.parts.contains(&PartNote::NoModel {
        instance: 0,
        component: 2
    }));
}

/// A lid of `metallic` material over the whole board, 6 mm above its middle.
fn lid(metallic: f32) -> Scene3dData {
    let mesh = Mesh::block("lid", [-25.0, -15.0, 6.0], [25.0, 15.0, 8.0]);
    let material = Material::from_srgb_f32("lid", [0.5, 0.5, 0.5, 1.0], metallic, 0.5);
    Scene3dData::from_meshes([(mesh, material)])
}

/// PV-SPACE-6.1, 6.6
#[test]
fn a_housing_can_be_an_end_and_its_place_counts() -> Result<(), Failure> {
    let board = board();
    let own = scene(&board, true);
    let lid = lid(0.9);
    let housing = SceneEnd::Part {
        instance: 7,
        component: None,
    };
    for up in [0.0, 2.5] {
        let there = Pose::at([0.0, 0.0, up]).transform()?;
        let board_at = Pose::at([3.0, -2.0, 0.0]).transform()?;
        let all = Scene3dData::assembled([(4, &own, board_at), (7, &lid, there)])?;
        let boards = [(4, &board)];
        let found = find(&all, &boards, [net(4, 0), housing], ALL);
        // The leads are 1.5 mm high. A model stands on the solder mask.
        let lead = 0.825 + 1.5;
        close(length(found.clearance.as_ref()), 6.0 + up - lead);
        assert!(found.creepage.is_none(), "nothing holds the lid");
        let bare = find(&all, &boards, [net(4, 0), housing], NOTHING);
        close(length(bare.clearance.as_ref()), 6.0 + up - 0.75);
        let end = bare.clearance.map(|c| c.ends[1]);
        let part = SceneOn::Part {
            instance: 7,
            component: None,
        };
        assert_eq!(end, Some(part));
    }
    Ok(())
}

/// PV-SPACE-6.2
#[test]
fn a_barrier_of_the_housing_is_in_the_way_only_when_others_count() -> Result<(), Failure> {
    let mut board = board();
    board.components.clear();
    board.pads.iter_mut().for_each(|p| p.component = None);
    board.cutouts = vec![Contour::rect(
        Point::from_mm(-1.0, -9.0),
        Point::from_mm(1.0, 9.0),
    )];
    let own = scene(&board, false);
    // It stands in the slot and fills it.
    let mesh = Mesh::block("rib", [-1.0, -9.0, -4.0], [1.0, 9.0, 4.75]);
    let material = Material::from_srgb_f32("rib", [0.2, 0.2, 0.2, 1.0], 0.0, 0.5);
    let rib = Scene3dData::from_meshes([(mesh, material)]);
    let parts = [
        (1, &own, Transform::IDENTITY),
        (2, &rib, Transform::IDENTITY),
    ];
    let all = Scene3dData::assembled(parts)?;
    let ends = [net(1, 0), net(1, 1)];
    for bridged in [0.0, 3.0] {
        let options = SpacingOptions {
            bridged,
            ..SpacingOptions::default()
        };
        let measure = |parts| spacing(&all, &[(1, &board)], ends, parts, &options).unwrap();
        let bare = measure(PACKAGES);
        close(length(bare.clearance.as_ref()), 8.0);
        if bridged > 0.0 {
            close(length(bare.creepage.as_ref()), 8.0);
        }
        let found = measure(ALL);
        // From the pads, 3 mm away, over the rib of 4 mm. Only the gap goes through it.
        close(length(found.gap.as_ref()), 8.0);
        close(
            length(found.clearance.as_ref()),
            2.0 * 3.0_f64.hypot(4.0) + 2.0,
        );
        // Along its foot, or around the end of the slot, or over it: 3 + 4 + 2 + 4 + 3.
        let creepage = length(found.creepage.as_ref());
        assert!(creepage > 12.0 && creepage < 16.01, "{bridged}: {creepage}");
    }
    Ok(())
}

/// PV-SPACE-6.1
#[test]
fn an_end_that_is_not_there_has_no_answer() {
    let board = board();
    let scene = scene(&board, true);
    let options = SpacingOptions::default();
    let ask = |a, b| spacing(&scene, &[(0, &board)], [a, b], ALL, &options);
    let part = |instance| SceneEnd::Part {
        instance,
        component: None,
    };
    assert_eq!(ask(net(0, 0), net(0, 0)), None);
    assert_eq!(ask(net(0, 0), net(0, 9)), None);
    assert_eq!(ask(net(3, 0), net(0, 0)), None);
    assert_eq!(ask(net(0, 0), part(3)), None);
}

/// PV-SPACE-6.1, 6.5
#[test]
fn a_board_that_is_not_in_the_scene_is_left_out() {
    let board = board();
    let scene = scene(&board, true);
    let options = SpacingOptions::default();
    let ask = |boards: &[(u32, &Board)], a| spacing(&scene, boards, [a, net(0, 1)], ALL, &options);
    let alone = ask(&[(0, &board)], net(0, 0));
    assert!(alone.is_some());
    let both = [(7, &board), (0, &board)];
    assert_eq!(ask(&both, net(0, 0)), alone);
    assert_eq!(ask(&both, net(7, 0)), None);
}

/// PV-SPACE-1.7
#[test]
fn a_search_that_is_stopped_has_no_answer() {
    let board = board();
    let scene = scene(&board, true);
    let find = |stop: bool| {
        spacing_until(
            &scene,
            &[(0, &board)],
            [net(0, 0), net(0, 1)],
            PACKAGES,
            &SpacingOptions::default(),
            &AtomicBool::new(stop),
        )
    };
    assert_eq!(find(true), None);
    close(length(find(false).and_then(|s| s.clearance).as_ref()), 6.0);
}

/// PV-V3D-2.12: a board whose component gets another model keeps its own meshes.
#[test]
fn other_components_are_put_on_the_same_board() {
    let options = SceneOptions {
        placeholders: false,
        ..SceneOptions::default()
    };
    let before = Scene3dData::build(&board(), &options, &mut files());
    let mut changed = board();
    changed.components[0].models = vec![Model3d {
        offset: Point3 {
            x: mm(1.0),
            y: 0,
            z: mm(2.0),
        },
        ..Model3d::from_path("body.stl")
    }];
    let files = files();
    let parts = pcb_scene3d::build_components(&changed, &options);
    assert!(parts.meshes.is_empty());
    let now = before.with_components(&parts, &changed, &mut |model| {
        let read = files.try_load_with(model, |bytes, format| {
            pcb_scene3d::loaders::read_bytes(bytes, format)
        });
        read.map(Into::into)
    });
    let whole = Scene3dData::build(&changed, &options, &mut files.clone());
    assert_eq!(now.meshes.len(), whole.meshes.len());
    for (a, b) in now.meshes.iter().zip(&whole.meshes) {
        assert_eq!((a.id, a.bounds), (b.id, b.bounds));
        assert_eq!((&a.vertices, &a.indices), (&b.vertices, &b.indices));
        assert_eq!((a.transform, a.color), (b.transform, b.color));
    }
    assert_eq!((now.bounds, now.origin), (whole.bounds, whole.origin));
    assert_eq!(now.components, whole.components);
    assert_ne!(now.revision(), before.revision());
    let own = now.meshes.iter().filter(|m| m.component.is_none());
    for (a, b) in own.zip(&before.meshes) {
        assert!(std::sync::Arc::ptr_eq(&a.vertices, &b.vertices));
    }
}
