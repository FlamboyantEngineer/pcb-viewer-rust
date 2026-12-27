//! Two copies of one populated board, the first at 40 % over the second (`specs/VIEW-3D.md`, PV-V3D-7).

mod fixture;
#[cfg(target_os = "linux")]
#[path = "fixture/screen.rs"]
#[expect(
    unsafe_code,
    dead_code,
    reason = "a context of OpenGL is made and read by hand, and not all of it is used here"
)]
mod screen;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::{AlignPicks, AlignStep, Feature, FeatureId, Features, Pose, Shape};
use ecad_egui::contact::clearances;
use ecad_egui::material::{Assignment, Material, MaterialMap};
use ecad_egui::measure::{BodyId, BodyPart, Quantity, Query, Subject};
use ecad_egui::{Clip, InstanceLook, MeshId, Scene3dData, Scene3dEvents, Scene3dView, ViewPreset};
use ecad_field::Plane;
use ecad_model::Board;
use ecad_model::board::{Component, Drill, Hole, Model3d, Pad, Track, ViaProtection};
use ecad_model::geometry::{Color, Contour, Shape as Line, Size, mm};
use ecad_model::layer::Layer;
use egui::{Event, Modifiers, PointerButton, Pos2};
use fixture::{Harness, p};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::contact::Settings;
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelLoader};
use pcb_scene3d::mesh::Mesh;
#[cfg(target_os = "linux")]
use screen::{Api, Screen};

const FADED: u32 = 1;
const SOLID: u32 = 2;
/// How high the first copy is over the second.
const OVER: f64 = 12.0;
/// How far the second copy is aside, so that its hole is not under that of the first.
const ASIDE: f64 = 8.0;

/// A body of 6 by 4 by 2 mm.
struct Chip;

impl ModelLoader for Chip {
    fn try_load(&mut self, _: &Model3d) -> Result<LoadedModel, ModelError> {
        let grey = Color::rgb(60, 60, 70);
        Ok(LoadedModel {
            materials: vec![pcb_scene3d::Material::srgb("grey", grey, 0.0, 0.5)],
            meshes: vec![Mesh::block("body", [-3.0, -2.0, 0.0], [3.0, 2.0, 2.0])],
        })
    }
}

/// 40 × 30 mm around the origin with a chip at (-10, 0), a bare pad at (10, 8), a covered track along
/// y = -8 and a hole of 5 mm at (10, 0).
fn board() -> Board {
    Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(-20.0, -15.0), p(20.0, 15.0))],
        components: vec![Component {
            designator: "U1".into(),
            position: p(-10.0, 0.0),
            models: vec![Model3d::from_path("chip")],
            ..Component::default()
        }],
        pads: vec![Pad {
            position: p(10.0, 8.0),
            size: Size::new(mm(6.0), mm(6.0)),
            mask: [true, false],
            ..Pad::default()
        }],
        tracks: vec![Track {
            layer: Layer::TOP_COPPER,
            width: mm(5.0),
            shape: Line::Line {
                start: p(-10.0, -8.0),
                end: p(10.0, -8.0),
            },
            net: None,
            component: None,
            id: None,
        }],
        holes: vec![Hole {
            position: p(10.0, 0.0),
            drill: Drill {
                diameter: mm(5.0),
                ..Drill::default()
            },
            span: None,
            protection: ViaProtection::default(),
            component: None,
            id: None,
        }],
        ..Board::default()
    }
}

fn scene() -> Scene3dData {
    let one = Scene3dData::build(&board(), &SceneOptions::default(), &mut Chip);
    let place = |x, z| Pose::at([x, 0.0, z]).transform().unwrap();
    Scene3dData::assembled([
        (FADED, &one, place(0.0, OVER)),
        (SOLID, &one, place(ASIDE, 0.0)),
    ])
    .unwrap()
}

fn faded() -> InstanceLook {
    InstanceLook {
        opacity: 0.4,
        ..InstanceLook::default()
    }
}

/// Copper is given to the foils and the plating, and resin to all else.
fn materials(scene: &Scene3dData) -> Arc<MaterialMap> {
    let [copper, resin] = ["copper", "resin"].map(|id| Material::new(id, id));
    let regions = scene.regions();
    let is_copper = |id: MeshId| scene.mesh(id).is_some_and(|m| m.surface.is_copper());
    let give = regions.iter().map(|region| {
        let has_copper = region.parts.iter().any(|part| is_copper(part.mesh));
        Assignment::new(region, if has_copper { &copper } else { &resin })
    });
    let assignments = give.collect();
    Arc::new(MaterialMap {
        materials: vec![copper, resin],
        assignments,
        ..MaterialMap::default()
    })
}

struct Shown {
    h: Harness,
    view: Scene3dView,
}

impl Shown {
    fn frame(&mut self) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        let view = &mut self.view;
        self.h
            .frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    fn at(&self, place: [f32; 3]) -> Pos2 {
        self.view.project(place).unwrap()
    }

    /// The instance, the component, the height and whether it is a cut face, of what a click tells.
    fn clicked(&mut self, place: [f32; 3]) -> (u32, Option<usize>, f64, bool) {
        // The handles of what the last click has selected take the pointer.
        self.view.select_instance(None).unwrap();
        let pos = self.at(place);
        self.h.hover(pos.x, pos.y);
        self.frame();
        let [_, end] = [true, false].map(|pressed| {
            self.h.event(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            self.frame()
        });
        let hit = end.clicked.flatten();
        let hit = hit.unwrap_or_else(|| panic!("nothing at {place:?}"));
        (hit.mesh.instance, hit.component, hit.world[2], hit.cut_face)
    }
}

/// What a host relies on beside the picture: the geometry, its names and places, and the contacts.
fn facts(scene: &Scene3dData) -> impl PartialEq + use<> {
    let meshes = scene.meshes.iter().map(|m| {
        let buffers = (m.vertices.as_ptr() as usize, m.indices.as_ptr() as usize);
        (m.id, buffers, m.transform.map(f32::to_bits), m.color)
    });
    let features = [FADED, SOLID].map(|i| Features::default().all(scene, i).unwrap());
    let settings = Settings {
        gap: 20.0,
        ..Settings::default()
    };
    let near = clearances(scene, settings, &|_| true).unwrap();
    let pairs = near.report.pairs.iter();
    (
        (scene.revision(), scene.arrangement()),
        [FADED, SOLID].map(|i| (scene.instance_revision(i), scene.instance_pose(i))),
        meshes.collect::<Vec<_>>(),
        features,
        pairs
            .map(|pair| (pair.bodies, pair.class, pair.separation))
            .collect::<Vec<_>>(),
    )
}

/// The outer face of a board that looks up with 1 and down with -1.
fn face(scene: &Scene3dData, instance: u32, up: f64) -> FeatureId {
    let all = Features::default().all(scene, instance).unwrap();
    let height = |f: &Feature| match f.shape {
        Shape::Plane { point, normal } if f.id.mesh.component.is_none() && normal[2] * up > 0.9 => {
            Some(point[2] * up)
        }
        _ => None,
    };
    let outer = all.iter().filter_map(|f| Some((f.id, height(f)?)));
    outer.max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0
}

/// Picks, a measurement, an alignment, a cut and the materials of the scene as it is shown now.
fn used(shown: &mut Shown) -> impl PartialEq + std::fmt::Debug + use<> {
    let chip = [-10.0, 0.0, OVER as f32 + 2.8];
    let on_chip = shown.clicked(chip);
    assert_eq!((on_chip.0, on_chip.1), (FADED, Some(0)));
    let through = shown.clicked([11.3, 0.0, 0.8]);
    assert_eq!((through.0, through.1), (SOLID, None), "through the hole");

    let bodies = [
        BodyId::part(shown.view.data(), FADED, BodyPart::Board),
        BodyId::part(shown.view.data(), SOLID, BodyPart::Component(0)),
    ];
    let query = Query::new(
        Quantity::Clearance,
        bodies.into_iter().flatten().map(Subject::Body),
    );
    let measured = shown.view.measure_now(&query).unwrap().value;
    assert!(
        (measured - (OVER - 0.8 - 0.8 - 2.0)).abs() < 0.2,
        "{measured}"
    );

    let [under_first, over_second] = [
        face(shown.view.data(), FADED, -1.0),
        face(shown.view.data(), SOLID, 1.0),
    ];
    shown.view.set_aligning(true).unwrap();
    let offered = shown.view.eligible_features().unwrap().len();
    let step = shown.view.align_pick(under_first).unwrap();
    assert_eq!(step, AlignStep::Target);
    let step = shown.view.align_pick(over_second).unwrap();
    assert_eq!(step, AlignStep::Ready);
    let picks = shown.view.align_state().unwrap().picks;
    let AlignPicks::Both { result, .. } = picks else {
        panic!("{picks:?}");
    };
    let aligned = result.unwrap();
    shown.view.set_aligning(false).unwrap();

    let map = materials(shown.view.data());
    shown.view.set_materials(Some(map));
    let checked = shown.view.checked_materials().unwrap();
    assert_eq!(checked.problems(), []);
    let colors = [0, 1].map(|m| shown.view.material_color(m).unwrap());
    let in_colors = shown.clicked(chip);
    shown.view.set_materials(None);

    let level = Plane::across([0.0, 0.0, OVER + 1.8], [0.0, 0.0, 1.0]).unwrap();
    shown.view.clip = Some(Clip::new(level));
    shown.frame();
    let cut = shown.clicked([-10.0, 0.0, OVER as f32 + 1.8]);
    assert!(cut.0 == FADED && cut.3, "{cut:?}");
    shown.view.clip = None;
    shown.frame();
    (
        [on_chip, through, in_colors, cut],
        (measured, offered, aligned, colors),
    )
}

/// PV-V3D-7.3, PV-V3D-7.6
#[test]
fn a_faded_copy_of_a_board_is_used_as_the_opaque_one() {
    let mut shown = Shown {
        h: Harness::new(),
        view: Scene3dView::new(Arc::new(scene())),
    };
    shown.view.set_assembly_editing(true);
    shown.view.camera.preset(ViewPreset::Top);
    shown.frame();
    shown.frame();
    let (before, use_before) = (facts(shown.view.data()), used(&mut shown));

    let generation = shown.view.data().generation();
    shown.view.set_instance_look(FADED, faded());
    shown.frame();
    assert_eq!(shown.view.data().generation(), generation);
    assert!(facts(shown.view.data()) == before, "faded");
    assert_eq!(used(&mut shown), use_before);

    // Beside its hole it takes the pointer, unless the host lets that through.
    let beside = [13.5, 6.0, 0.8];
    assert_eq!(shown.clicked(beside).0, FADED);
    let ghost = InstanceLook {
        pickable: false,
        ..faded()
    };
    shown.view.set_instance_look(FADED, ghost);
    assert_eq!(shown.clicked(beside).0, SOLID);
    let clear = InstanceLook {
        opacity: 0.0,
        ..InstanceLook::default()
    };
    shown.view.set_instance_look(FADED, clear);
    assert_eq!(
        shown.clicked(beside).0,
        SOLID,
        "what is not seen is not picked"
    );

    shown.view.set_instance_look(FADED, InstanceLook::default());
    shown.frame();
    assert!(facts(shown.view.data()) == before, "opaque again");
    assert_eq!(used(&mut shown), use_before);
}

/// PV-V3D-7.3: laminate, mask, bare and covered copper, a part, its materials and its cut faces.
#[cfg(target_os = "linux")]
#[test]
fn what_is_behind_is_seen_through_all_of_a_faded_board() {
    let Some(mut screen) = Screen::new(Api::Desktop) else {
        return;
    };
    // Nothing but the background is behind the places that are looked at.
    let mut data = scene();
    let aside = Pose::at([0.0, 40.0, 0.0]);
    data.set_instance_pose(SOLID, aside).unwrap();
    let map = materials(&data);
    let mut view = Scene3dView::new(Arc::new(data));
    view.camera.preset(ViewPreset::Top);
    let (top, chip) = (OVER as f32 + 0.8, OVER as f32 + 2.8);
    let places = [
        ("mask", [0.0, 3.0, top]),
        ("covered copper", [0.0, -8.0, top]),
        ("bare copper", [10.0, 8.0, top]),
        ("part", [-10.0, 0.0, chip]),
    ];
    let half = Plane::across([0.0, 0.0, OVER], [0.0, 0.0, 1.0]).unwrap();
    let cut_places = [("laminate", [0.0, 3.0, OVER as f32])];
    for (what, map, clip, places) in [
        ("as it is", None, None, &places[..]),
        ("in materials", Some(map), None, &places[..]),
        ("cut", None, Some(Clip::new(half)), &cut_places[..]),
    ] {
        view.set_materials(map);
        view.clip = clip;
        // How much of the background is seen at each place, from 0 to 1, and the picture.
        let mut picture = |opacity: f32| {
            let look = InstanceLook {
                opacity,
                ..InstanceLook::default()
            };
            view.set_instance_look(FADED, look);
            let [dark, light] = [egui::Color32::BLACK, egui::Color32::WHITE].map(|background| {
                view.background = background;
                screen.picture(&mut view, &BTreeSet::new())
            });
            let clear = places.iter().map(|(_, place)| {
                let at = view.project(*place).unwrap();
                let [dark, light] = [&dark, &light].map(|p| f32::from(p.at(at)[1]));
                (light - dark) / 255.0
            });
            (clear.collect::<Vec<_>>(), dark)
        };
        let (solid, first) = picture(1.0);
        let (part, _) = picture(0.4);
        let (little, _) = picture(0.1);
        let (gone, _) = picture(0.0);
        let (_, last) = picture(1.0);
        assert_eq!(first.differs(&last, 0), 0, "{what}: opaque again");
        for (i, (name, _)) in places.iter().enumerate() {
            let clear = [solid[i], part[i], little[i], gone[i]];
            assert_eq!([solid[i], gone[i]], [0.0, 1.0], "{what} {name}");
            // Several layers lie over each other, and each of them takes its share.
            assert!((0.02..0.65).contains(&part[i]), "{what} {name}: {clear:?}");
            assert!(2.0 * part[i] < little[i], "{what} {name}: {clear:?}");
        }
    }
}
