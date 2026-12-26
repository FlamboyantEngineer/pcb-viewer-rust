//! Materials and interfaces in the 3D view: which solid has what, what a map says that no longer
//! holds, and what clicks and the legend do.

mod fixture;

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_egui::assembly::Pose;
use ecad_egui::field::{FieldLayer, Probe};
use ecad_egui::material::{
    Assignment, Basis, Channel, Checked, Coloring, ContactPatch, Feature, GeometryRevision, Group,
    Interface, InterfaceSide, Link, Material, MaterialEvent, MaterialMap, Others, Part, Problem,
    Region, RegionId, RegionState, material_legend,
};
use ecad_egui::scene3d::{Scene3dData, Scene3dEvents, Scene3dView, SceneLayer, ViewPreset};
use ecad_egui::{Clip, MeshId};
use ecad_field::{ColorScale, FieldInfo, Plane, Samples, Transform};
use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use ecad_model::geometry::{Color, Contour, mm};
use egui::accesskit::Role;
use egui::{Color32, Modifiers, PointerButton, Pos2, pos2};
use fixture::host::Host;
use fixture::p;
use pcb_scene3d::loaders::{LoadedModel, ModelLoader};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{SceneOptions, build_scene};

/// The triangles of a block.
const BLOCK: u32 = 12;

fn block(mesh: &mut Mesh, [x, y, z]: [f64; 3], [a, b, c]: [f64; 3]) {
    mesh.prism(&[vec![[x, y], [a, y], [a, b], [x, b]]], z, c);
}

/// A package with a die in its mould, and one lead on each side.
struct Chip;

impl ModelLoader for Chip {
    fn load(&mut self, _: &Model3d) -> Option<LoadedModel> {
        let mut mould = Mesh::new("mould", 0);
        block(&mut mould, [-3.0, -3.0, 0.2], [3.0, 3.0, 2.0]);
        let mut die = Mesh::new("die", 0);
        block(&mut die, [-1.0, -1.0, 0.6], [1.0, 1.0, 1.0]);
        let mut leads = Mesh::new("leads", 0);
        block(&mut leads, [-6.0, -1.0, 0.0], [-3.0, 1.0, 0.3]);
        block(&mut leads, [3.0, -1.0, 0.0], [6.0, 1.0, 0.3]);
        Some(LoadedModel {
            materials: vec![pcb_scene3d::Material::srgb(
                "grey",
                Color::rgb(90, 90, 90),
                0.0,
                0.5,
            )],
            meshes: vec![mould, die, leads],
        })
    }
}

/// How far the second copy of the board is from the first.
const COPY: f64 = 40.0;

/// Two copies of a board of 24 x 20 mm with a chip in its middle. Beside the first lies a tray of two
/// blocks in one mesh, and on it a plate this thick.
fn scene(plate: f64) -> Scene3dData {
    let board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(p(-12.0, -10.0), p(12.0, 10.0))],
        components: vec![Component {
            designator: "U1".into(),
            models: vec![Model3d::from_path("chip")],
            ..Component::default()
        }],
        ..Board::default()
    };
    let mut scene = build_scene(&board, &SceneOptions::default());
    let one = Scene3dData::from_scene(&scene, &board, &mut Chip);
    let grey = scene.materials.len();
    scene.materials.push(pcb_scene3d::Material::srgb(
        "steel",
        Color::rgb(150, 150, 150),
        0.5,
        0.5,
    ));
    let mut tray = Mesh::new("tray", grey);
    block(&mut tray, [-10.0, 12.0, 0.0], [0.0, 18.0, 2.0]);
    block(&mut tray, [0.0, 12.0, 0.0], [10.0, 18.0, 2.0]);
    let mut cover = Mesh::new("plate", grey);
    block(&mut cover, [-4.0, 13.0, 2.0], [-1.0, 17.0, 2.0 + plate]);
    scene.meshes.extend([tray, cover]);
    let mut data = Scene3dData::from_scene(&scene, &board, &mut Chip);
    let mut aside = *Transform::IDENTITY.matrix();
    aside[12] = COPY;
    let aside = Transform::new(aside).unwrap();
    data.append(&one, &aside, 1, 1).unwrap();
    data
}

fn mesh_id(scene: &Scene3dData, instance: u32, name: &str) -> MeshId {
    let mut meshes = scene.meshes.iter();
    let found = meshes.find(|m| m.id.instance == instance && &*m.name == name);
    found.unwrap_or_else(|| panic!("no mesh {name}")).id
}

/// The region that the scene gives a mesh of a chip, or a body.
fn own(scene: &Scene3dData, instance: u32, name: &str) -> Region {
    let id = mesh_id(scene, instance, name);
    let regions = scene.regions();
    let mut found = regions.into_iter();
    let part = Part::from(id);
    found
        .find(|r| r.parts == [part.clone()])
        .unwrap_or_else(|| panic!("no region {name}"))
}

fn some(mesh: MeshId, triangles: std::ops::Range<u32>) -> Part {
    Part {
        mesh,
        triangles: Some(triangles.collect()),
    }
}

fn named(mesh: MeshId, feature: Feature) -> RegionId {
    RegionId {
        instance: mesh.instance,
        component: mesh.component,
        feature,
    }
}

/// The two blocks of the tray.
fn halves(scene: &Scene3dData) -> [Region; 2] {
    let mesh = mesh_id(scene, 0, "tray");
    [(1, "left", 0..BLOCK), (2, "right", BLOCK..2 * BLOCK)].map(|(n, name, triangles)| {
        let id = named(mesh, Feature::Solid(n));
        Region::new(scene, id, name, vec![some(mesh, triangles)]).unwrap()
    })
}

fn materials() -> Vec<Material> {
    ["copper", "alloy", "steel", "rubber", "epoxy", "silicon"]
        .map(|id| Material::new(id, id))
        .into()
}

fn give(region: &Region, material: &str) -> Assignment {
    Assignment::new(region, &Material::new(material, material))
}

/// Copper leads on one copy, alloy leads on the other, and a tray of steel and rubber.
fn map(scene: &Scene3dData) -> MaterialMap {
    let [left, right] = halves(scene);
    let mut assignments = vec![
        give(&own(scene, 0, "leads"), "copper"),
        give(&own(scene, 1, "leads"), "alloy"),
        give(&left, "steel"),
        give(&right, "rubber"),
        give(&own(scene, 0, "plate"), "steel"),
    ];
    for instance in [0, 1] {
        assignments.push(give(&own(scene, instance, "die"), "silicon"));
        assignments.push(Assignment {
            basis: Basis::Estimated,
            ..give(&own(scene, instance, "mould"), "epoxy")
        });
    }
    let sides = [
        InterfaceSide::faces(scene, own(scene, 0, "plate").id, {
            vec![mesh_id(scene, 0, "plate").into()]
        })
        .unwrap(),
        InterfaceSide::whole(&left),
    ];
    let square = [[-4.0, 13.0], [-1.0, 13.0], [-1.0, 17.0], [-4.0, 17.0]];
    let polygon = square.map(|[x, y]| [x, y, 2.0]).to_vec();
    let interfaces = vec![Interface {
        id: 7,
        name: "plate on tray".into(),
        patch: Some(ContactPatch::new(scene, &sides, vec![polygon])),
        sides,
        electrical: Link::Isolated,
        thermal: Link::Resistance {
            value: 0.4,
            unit: "K/W".into(),
        },
        provenance: None,
    }];
    MaterialMap {
        materials: materials(),
        regions: [left, right].into(),
        assignments,
        interfaces,
    }
}

fn state(checked: &Checked, id: RegionId) -> RegionState {
    checked.region(id).expect("region").state
}

/// The name of the material of a region.
fn material<'a>(map: &'a MaterialMap, checked: &Checked, id: RegionId) -> Option<&'a str> {
    let place = checked.region(id).expect("region").material?;
    Some(&map.materials[place].id)
}

/// A view from above, shown once.
struct Shown {
    host: Host,
    view: Scene3dView,
}

impl Shown {
    fn new(scene: Scene3dData, map: MaterialMap) -> Self {
        let mut view = Scene3dView::new(Arc::new(scene));
        view.set_materials(Some(Arc::new(map)));
        view.material_view.active = true;
        view.camera.preset(ViewPreset::Top);
        let mut shown = Self {
            host: Host::new(),
            view,
        };
        shown.frame();
        shown
    }

    fn frame(&mut self) -> Scene3dEvents {
        let mut events = None;
        let view = &mut self.view;
        self.host
            .frame(|ui| events = Some(view.show(ui, &BTreeSet::new())));
        events.expect("shown")
    }

    fn at(&self, x: f32, y: f32, z: f32) -> Pos2 {
        self.view.project([x, y, z]).expect("in front of the eye")
    }

    fn region(&mut self, x: f32, y: f32, z: f32) -> Option<RegionId> {
        let at = self.at(x, y, z);
        self.view.region_at(at)
    }

    /// Clicks, and does with the events what a host usually does.
    fn click(&mut self, at: Pos2, keys: Modifiers) -> (Scene3dEvents, Option<MaterialEvent>) {
        self.host.press(at, PointerButton::Primary, keys);
        let events = self.frame();
        let change = self.view.material_view.follow(&events);
        (events, change)
    }
}

/// PV-MAT-1.1, PV-MAT-2.1: two copies of one model share their buffers and nothing else.
#[test]
fn copies_of_one_model_have_materials_of_their_own() {
    let scene = scene(1.0);
    let map = map(&scene);
    let [first, second] = [0, 1].map(|i| own(&scene, i, "leads"));
    assert_eq!(first.geometry, second.geometry, "the same model");
    let checked = map.check(&scene);
    assert_eq!(checked.problems(), []);
    assert_eq!(material(&map, &checked, first.id), Some("copper"));
    assert_eq!(material(&map, &checked, second.id), Some("alloy"));

    let mut shown = Shown::new(scene, map);
    assert_eq!(shown.region(5.0, 0.0, 0.3), Some(first.id));
    assert_eq!(shown.region(5.0 + COPY as f32, 0.0, 0.3), Some(second.id));
}

/// PV-MAT-1.2, PV-MAT-1.3: a mesh in one piece has two solids, and a face has the material of what is
/// on it.
#[test]
fn solids_and_faces_divide_a_mesh() {
    let scene = scene(1.0);
    let mut map = map(&scene);
    let tray = mesh_id(&scene, 0, "tray");
    // The two triangles of the top of the left block.
    let height = |t: &[u32; 3]| {
        let tray = scene.mesh(tray).unwrap();
        let points: Vec<[f32; 3]> = tray.positions().collect();
        t.iter().all(|i| points[*i as usize][2] > 1.9)
    };
    let corners = scene.mesh(tray).unwrap().indices.as_chunks::<3>().0;
    let top = (0..BLOCK).filter(|t| height(&corners[*t as usize]));
    let part = Part {
        mesh: tray,
        triangles: Some(top.collect()),
    };
    let id = named(tray, Feature::Face(1));
    let face = Region::new(&scene, id, "plated top", vec![part]).unwrap();
    map.regions.push(face.clone());

    let [left, right] = halves(&scene).map(|r| r.id);
    let mut shown = Shown::new(scene.clone(), map.clone());
    assert_eq!(shown.region(-8.0, 15.0, 2.0), Some(left), "nothing on it");
    assert_eq!(shown.region(8.0, 15.0, 2.0), Some(right));

    map.assignments.push(give(&face, "copper"));
    shown.view.set_materials(Some(Arc::new(map.clone())));
    assert_eq!(shown.region(-8.0, 15.0, 2.0), Some(id));

    // Without the right block's own region the scene's region of the mesh has what is left.
    map.regions.remove(1);
    shown.view.set_materials(Some(Arc::new(map)));
    let rest = own(&scene, 0, "tray").id;
    assert_eq!(shown.region(8.0, 15.0, 2.0), Some(rest));
    let checked = shown.view.checked_materials().unwrap();
    assert_eq!(state(&checked, rest), RegionState::Missing);
    assert!(
        checked
            .problems()
            .iter()
            .any(|p| matches!(p, Problem::AssignmentNotFound(_)))
    );
}

/// PV-MAT-1.3: a layer has several meshes, and a solid of the map may have one of them whole.
#[test]
fn a_solid_that_takes_a_whole_mesh_leaves_the_layer_its_material() {
    let scene = scene(1.0);
    let board = |r: &Region| r.id.feature == Feature::Layer(SceneLayer::Board);
    let laminate = scene.regions().into_iter().find(board).unwrap();
    assert!(laminate.parts.len() > 1);
    let faces = mesh_id(&scene, 0, "board_faces");
    let core = named(faces, Feature::Solid(5));
    let core = Region::new(&scene, core, "core", vec![faces.into()]).unwrap();
    let map = MaterialMap {
        materials: materials(),
        regions: vec![core.clone()],
        assignments: vec![give(&laminate, "epoxy"), give(&core, "copper")],
        ..MaterialMap::default()
    };
    let checked = map.check(&scene);
    assert_eq!(checked.problems(), []);
    assert_eq!(material(&map, &checked, laminate.id), Some("epoxy"));
    assert_eq!(material(&map, &checked, core.id), Some("copper"));
    assert_eq!(checked.region(laminate.id).unwrap().region, laminate);
}

/// PV-MAT-1.3, PV-MAT-5.2: an interface can name a face that has no material of its own.
#[test]
fn a_face_without_a_material_can_be_the_side_of_an_interface() {
    let scene = scene(1.0);
    let mut map = map(&scene);
    let tray = mesh_id(&scene, 0, "tray");
    let [left, right] = halves(&scene).map(|r| r.id);
    let id = named(tray, Feature::Face(1));
    let face = Region::new(&scene, id, "seat", vec![some(tray, 0..4)]).unwrap();
    map.regions.push(face.clone());
    let interface = &mut map.interfaces[0];
    interface.sides[1] = InterfaceSide::whole(&face);
    let polygons = interface.patch.take().unwrap().polygons;
    interface.patch = Some(ContactPatch::new(&scene, &interface.sides, polygons));
    let checked = map.check(&scene);
    assert_eq!(checked.problems(), []);
    assert!(checked.interfaces()[0].is_current() && checked.interfaces()[0].patch);

    let mut shown = Shown::new(scene.clone(), map.clone());
    shown.view.material_view.interfaces = true;
    let on_patch = shown.at(-2.5, 15.0, 2.0);
    assert_eq!(shown.view.interface_at(on_patch), Some(7));
    // Looked at, the solid that it is on stays and the one beside it does not.
    shown.view.material_view.interface = Some(7);
    assert_eq!(shown.region(-8.0, 15.0, 2.0), Some(left));
    assert_eq!(shown.region(8.0, 15.0, 2.0), None);
    assert_ne!(left, right);

    // One that is out of date is listed and leaves the solid it was on alone.
    map.assignments.clear();
    map.regions = vec![Region {
        geometry: GeometryRevision(1),
        ..face
    }];
    let checked = map.check(&scene);
    assert!(checked.problems().contains(&Problem::RegionStale(id)));
    let tray = own(&scene, 0, "tray").id;
    assert_eq!(state(&checked, tray), RegionState::Missing);
}

/// PV-MAT-2.2 to 2.4: the states are told apart, and none of them is guessed from a colour.
#[test]
fn missing_estimated_conflicting_and_outdated_materials_are_told_apart() {
    let scene = scene(1.0);
    let mut map = map(&scene);
    let laminate = scene.regions().into_iter();
    let board = Feature::Layer(SceneLayer::Board);
    let laminate = laminate.map(|r| r.id).find(|id| id.feature == board);
    let checked = map.check(&scene);
    assert_eq!(state(&checked, laminate.unwrap()), RegionState::Missing);
    let mould = own(&scene, 0, "mould").id;
    assert_eq!(state(&checked, mould), RegionState::Estimated);
    assert_eq!(material(&map, &checked, mould), Some("epoxy"));

    // Two assignments that disagree, one that the host doubts, an unknown material, a new revision.
    let [die, other_die, plate, leads] = [(0, "die"), (1, "die"), (0, "plate"), (0, "leads")]
        .map(|(instance, name)| own(&scene, instance, name));
    map.assignments.push(give(&die, "copper"));
    let doubted = |a: &&mut Assignment| a.region == other_die.id;
    map.assignments.iter_mut().find(doubted).unwrap().basis = Basis::Conflicting;
    map.assignments.retain(|a| a.region != plate.id);
    map.assignments.push(give(&plate, "unobtainium"));
    let unknown = map.assignments.len() - 1;
    let copper = map.materials.iter_mut().find(|m| &*m.id == "copper");
    copper.unwrap().revision = 2;
    let checked = map.check(&scene);
    // Of the two on the die only one still holds, so the other is what does not fit.
    assert_eq!(state(&checked, die.id), RegionState::Assigned);
    assert_eq!(state(&checked, other_die.id), RegionState::Conflicting);
    assert_eq!(state(&checked, plate.id), RegionState::Missing);
    assert_eq!(state(&checked, leads.id), RegionState::Stale);
    assert!(
        checked
            .problems()
            .contains(&Problem::MaterialUnknown(unknown))
    );

    map.materials
        .iter_mut()
        .for_each(|m| m.revision = Material::new("", "").revision);
    let checked = map.check(&scene);
    assert_eq!(state(&checked, die.id), RegionState::Conflicting);
    assert_eq!(material(&map, &checked, die.id), None);
    let groups = checked.groups();
    let count = |group: Group| groups.iter().find(|(g, _)| *g == group).unwrap().1.len();
    assert_eq!(count(Group::Conflicting), 2);
    assert_eq!(count(Group::Material("epoxy".into())), 2, "estimated ones");
    let all: usize = groups.iter().map(|(_, r)| r.len()).sum();
    assert_eq!(all, checked.regions().len());
}

/// PV-MAT-2.5, PV-MAT-5.2: another solid in the same place does not take over what was known.
#[test]
fn a_replaced_solid_is_outdated_until_it_is_assigned_again() {
    let before = scene(1.0);
    let old = map(&before);
    let after = scene(1.5);
    let plate = own(&after, 0, "plate").id;
    assert_eq!(plate, own(&before, 0, "plate").id, "it has the same name");

    let mut shown = Shown::new(before, old.clone());
    shown.view.material_view.interfaces = true;
    let on_patch = shown.at(-2.5, 15.0, 2.0);
    assert_eq!(shown.view.interface_at(on_patch), Some(7));

    shown.view.set_data(Arc::new(after.clone()));
    let checked = shown.view.checked_materials().unwrap();
    let stale: Vec<RegionId> = (checked.regions().iter())
        .filter(|r| r.state == RegionState::Stale)
        .map(|r| r.region.id)
        .collect();
    assert_eq!(stale, [plate]);
    assert_eq!(material(&old, &checked, plate), None);
    let of_plate = old.assignments.iter().position(|a| a.region == plate);
    assert_eq!(
        checked.problems(),
        [
            Problem::AssignmentStale(of_plate.unwrap()),
            Problem::SideStale(7, 0)
        ]
    );
    assert_eq!(shown.view.interface_at(on_patch), None);

    shown.view.set_materials(Some(Arc::new(map(&after))));
    let checked = shown.view.checked_materials().unwrap();
    assert_eq!(checked.problems(), []);
    assert_eq!(state(&checked, plate), RegionState::Assigned);
    assert_eq!(shown.view.interface_at(on_patch), Some(7));
}

/// PV-MAT-1.4, PV-MAT-5.3: a move changes no material, and a contact found before it is not drawn.
#[test]
fn a_moved_solid_keeps_its_material_and_loses_its_contact() {
    let before = scene(1.0);
    let map = map(&before);
    let mut after = before.clone();
    let plate = mesh_id(&before, 0, "plate");
    let moved = after.meshes.iter_mut().find(|m| m.id == plate).unwrap();
    moved.transform[12] += 3.0;
    let checked = map.check(&after);
    let id = own(&before, 0, "plate").id;
    assert_eq!(state(&checked, id), RegionState::Assigned);
    assert_eq!(checked.problems(), [Problem::PatchStale(7)]);
    let interface = checked.interfaces()[0];
    assert!(interface.is_current() && !interface.patch);
}

/// PV-MAT-1.4: a board that is moved in the view takes its materials along.
#[test]
fn an_instance_moved_in_the_view_keeps_its_materials() {
    let scene = scene(1.0);
    let map = map(&scene);
    let leads = own(&scene, 1, "leads").id;
    let mut shown = Shown::new(scene, map);
    let at = shown.at(5.0 + COPY as f32, 0.0, 0.3);
    assert_eq!(shown.view.region_at(at), Some(leads));
    let mut aside = *Transform::IDENTITY.matrix();
    aside[13] = 30.0;
    aside[12] = COPY;
    let pose = Pose::from_transform(&Transform::new(aside).unwrap());
    shown.view.set_instance_pose(1, pose.unwrap()).unwrap();
    assert_eq!(shown.view.region_at(at), None);
    assert_eq!(shown.region(5.0 + COPY as f32, 30.0, 0.3), Some(leads));
    let checked = shown.view.checked_materials().unwrap();
    assert_eq!(state(&checked, leads), RegionState::Assigned);
    assert_eq!(checked.problems(), []);
}

/// PV-MAT-1.5: what a map gets wrong about regions is listed and not applied.
#[test]
fn regions_that_do_not_fit_are_listed() {
    let scene = scene(1.0);
    let mut map = map(&scene);
    let [left, right] = halves(&scene);
    let tray = own(&scene, 0, "tray");
    let mesh = mesh_id(&scene, 0, "tray");
    let id = named(mesh, Feature::Solid(3));
    let part = some(mesh, 0..2);
    map.regions.extend([
        tray.clone(),
        left.clone(),
        Region::new(&scene, id, "overlap", vec![part]).unwrap(),
        Region {
            id: named(mesh, Feature::Solid(4)),
            geometry: GeometryRevision(1),
            ..right
        },
    ]);
    let checked = map.check(&scene);
    assert_eq!(
        checked.problems(),
        [
            Problem::RegionNameTaken(tray.id),
            Problem::RegionNameTaken(left.id),
            Problem::RegionsOverlap(left.id, id),
            Problem::RegionStale(named(mesh, Feature::Solid(4))),
        ]
    );
    assert_eq!(state(&checked, left.id), RegionState::Conflicting);
    assert_eq!(state(&checked, id), RegionState::Conflicting);
    let gone = some(MeshId { index: 99, ..mesh }, 0..1);
    assert_eq!(Region::new(&scene, id, "gone", vec![gone]), None);
}

/// PV-MAT-3.4, PV-MAT-3.5: what is isolated is found through what is not.
#[test]
fn clicks_go_through_what_is_not_isolated() {
    let scene = scene(1.0);
    let [mould, die] = ["mould", "die"].map(|name| own(&scene, 0, name).id);
    let map = map(&scene);
    let mut shown = Shown::new(scene, map);
    assert_eq!(shown.region(0.0, 0.0, 2.0), Some(mould));
    shown.view.material_view.isolated = [Group::Material("silicon".into())].into();
    for others in [Others::Ghost(0.2), Others::Hidden, Others::Ghost(f32::NAN)] {
        shown.view.material_view.others = others;
        assert_eq!(shown.region(0.0, 0.0, 1.0), Some(die), "{others:?}");
        assert_eq!(shown.region(5.0, 0.0, 0.3), None, "{others:?}");
    }
    let leads = Group::Material("copper".into());
    shown.view.material_view.isolated.insert(leads);
    assert!(shown.region(5.0, 0.0, 0.3).is_some());
    // At full opacity nothing is gone through.
    shown.view.material_view.others = Others::Ghost(1.0);
    assert_eq!(shown.region(0.0, 0.0, 2.0), Some(mould));
}

/// PV-MAT-4.1, PV-MAT-4.2: clicks select, add and end the selection, and change no assignment.
#[test]
fn clicks_select_regions_and_never_assign() {
    let scene = scene(1.0);
    let [first, second] = [0, 1].map(|i| own(&scene, i, "leads").id);
    let map = map(&scene);
    let mut shown = Shown::new(scene, map.clone());
    let [a, b] = [5.0, 5.0 + COPY as f32].map(|x| shown.at(x, 0.0, 0.3));

    shown.host.h.hover(a.x, a.y);
    let events = shown.frame();
    assert_eq!(events.region_hovered, Some(first));
    assert_eq!(events.region_clicked, None);

    let (events, change) = shown.click(a, Modifiers::NONE);
    assert_eq!(events.region_clicked, Some(Some(first)));
    let hit = events.clicked.flatten().unwrap();
    assert_eq!(hit.component, Some(0), "the component of it");
    assert_eq!(change, Some(MaterialEvent::Selected));
    let (_, change) = shown.click(b, Modifiers::COMMAND);
    assert_eq!(change, Some(MaterialEvent::Selected));
    assert_eq!(shown.view.material_view.selected, [first, second].into());
    let (_, change) = shown.click(b, Modifiers::NONE);
    assert_eq!(change, Some(MaterialEvent::Selected));
    assert_eq!(shown.view.material_view.selected, [second].into());
    let (_, change) = shown.click(b, Modifiers::NONE);
    assert_eq!(change, None, "it is selected already");
    let (events, change) = shown.click(pos2(3.0, 3.0), Modifiers::NONE);
    assert_eq!(events.region_clicked, Some(None));
    assert_eq!(change, Some(MaterialEvent::Selected));
    assert!(shown.view.material_view.selected.is_empty());
    assert_eq!(**shown.view.materials().unwrap(), map);
}

/// PV-MAT-5.4, PV-MAT-5.5: a contact is clicked before what is under it, and shows its two regions.
#[test]
fn clicks_on_a_contact_look_at_the_interface() {
    let scene = scene(1.0);
    let [left, right] = halves(&scene).map(|r| r.id);
    let plate = own(&scene, 0, "plate").id;
    let mut shown = Shown::new(scene.clone(), map(&scene));
    let on_patch = shown.at(-2.5, 15.0, 2.0);
    let (events, _) = shown.click(on_patch, Modifiers::NONE);
    assert_eq!(events.interface_clicked, None, "interfaces are not shown");
    assert_eq!(events.region_clicked, Some(Some(plate)));

    shown.view.material_view.interfaces = true;
    shown.host.h.hover(on_patch.x, on_patch.y);
    let events = shown.frame();
    assert_eq!(events.interface_hovered, Some(7));
    assert_eq!(events.region_hovered, None);
    let (events, change) = shown.click(on_patch, Modifiers::NONE);
    assert_eq!(events.interface_clicked, Some(7));
    assert_eq!(events.region_clicked, None);
    assert_eq!(change, Some(MaterialEvent::Interface(Some(7))));
    // Both sides are found, and the block beside them is not.
    assert_eq!(shown.region(-8.0, 15.0, 2.0), Some(left));
    assert_eq!(shown.region(8.0, 15.0, 2.0), None);
    assert_ne!(left, right);
    let (_, change) = shown.click(on_patch, Modifiers::NONE);
    assert_eq!(change, Some(MaterialEvent::Interface(None)));
    assert_eq!(shown.region(8.0, 15.0, 2.0), Some(right));
    // Away from every piece of the contact there is none of it, also in its box.
    let beside = shown.at(-0.2, 12.5, 2.0);
    assert_eq!(shown.view.interface_at(beside), None);
}

/// PV-MAT-5.4: a contact in several pieces is found on them and not between them.
#[test]
fn a_contact_in_pieces_is_not_found_between_them() {
    let scene = scene(1.0);
    let mut map = map(&scene);
    let square = |x: f64| {
        let ring = [[x, 13.0], [x + 1.0, 13.0], [x + 1.0, 14.0], [x, 14.0]];
        ring.map(|[x, y]| [x, y, 2.0]).to_vec()
    };
    let interface = &mut map.interfaces[0];
    let pieces = vec![square(-10.0), square(8.0)];
    interface.patch = Some(ContactPatch::new(&scene, &interface.sides, pieces));
    let mut shown = Shown::new(scene, map);
    shown.view.material_view.interfaces = true;
    let [a, between, b] = [-9.5, -0.5, 8.5].map(|x| shown.at(x, 13.5, 2.0));
    assert_eq!(shown.view.interface_at(a), Some(7));
    assert_eq!(shown.view.interface_at(between), None);
    assert_eq!(shown.view.interface_at(b), Some(7));
}

/// PV-MAT-5.4: a contact stays when the eye is so near that some of its corners are behind it.
#[test]
fn a_contact_wider_than_the_picture_is_found() {
    let scene = scene(1.0);
    let mut map = map(&scene);
    let interface = &mut map.interfaces[0];
    let square = [
        [-100.0, -85.0],
        [100.0, -85.0],
        [100.0, 115.0],
        [-100.0, 115.0],
    ];
    let square = square.map(|[x, y]| [x, y, 2.0]).to_vec();
    interface.patch = Some(ContactPatch::new(&scene, &interface.sides, vec![square]));
    let mut shown = Shown::new(scene, map);
    shown.view.material_view.interfaces = true;
    let mut camera = shown.view.camera;
    camera.target = [0.0, 15.0, 2.0];
    camera.distance = 10.0;
    camera.pitch = 30.0;
    shown.view.restore_camera(camera);
    shown.frame();
    let at = shown.at(0.0, 15.0, 2.0);
    assert_eq!(shown.view.interface_at(at), Some(7));
}

/// PV-MAT-3.6, PV-MAT-3.7: fields wait while materials show and read as before when they are gone.
#[test]
fn fields_wait_while_materials_are_shown() {
    let scene = scene(1.0);
    let info = FieldInfo {
        name: "height".into(),
        ..FieldInfo::default()
    };
    let scale = ColorScale::linear(0.0, 4.0).unwrap();
    let mut field = FieldLayer::new(&scene, info, scale);
    let plate = scene.mesh(mesh_id(&scene, 0, "plate")).unwrap();
    let heights = plate.positions().map(|p| p[2]).collect::<Vec<f32>>();
    field
        .on_vertices(&scene, plate.id, Samples::new(heights))
        .unwrap();

    let map = map(&scene);
    let mut shown = Shown::new(scene.clone(), map.clone());
    shown.view.set_fields(vec![Arc::new(field)]);
    let at = shown.at(-2.5, 15.0, 3.0);
    shown.view.material_view.active = false;
    shown.frame();
    let before: Probe = shown.view.probe_at(at).expect("a value");
    assert_eq!(shown.view.region_at(at), None);

    shown.view.material_view.active = true;
    let (events, _) = shown.click(at, Modifiers::NONE);
    assert_eq!(events.probe_clicked, None);
    assert_eq!(shown.view.probe_at(at), None);
    let plate = own(&scene, 0, "plate").id;
    assert_eq!(shown.view.region_at(at), Some(plate));

    shown.view.material_view.active = false;
    let (events, change) = shown.click(at, Modifiers::NONE);
    assert_eq!(events.region_clicked, None);
    assert_eq!(change, None);
    assert_eq!(shown.view.probe_at(at), Some(before));
    // The choice is there again with the materials.
    assert_eq!(shown.view.material_view.selected, [plate].into());
    assert_eq!(**shown.view.materials().unwrap(), map);

    // Without a map the switch does nothing.
    shown.view.material_view.active = true;
    shown.view.set_materials(None);
    assert!(shown.view.probe_at(at).is_some());
    assert_eq!(shown.view.region_at(at), None);
}

/// PV-MAT-3.8: a cut face is the region's whose solid it cuts, and nobody's where two share a mesh.
#[test]
fn a_cut_face_belongs_to_the_solid_it_cuts() {
    let scene = scene(1.0);
    let mould = own(&scene, 0, "mould").id;
    let map = map(&scene);
    let mut shown = Shown::new(scene, map);
    // Everything above 1.5 mm is taken away, and the plate with it.
    let plane = Plane::across([0.0, 0.0, 1.5], [0.0, 0.0, 1.0]).unwrap();
    shown.view.clip = Some(Clip::new(plane));
    shown.frame();
    assert_eq!(shown.region(2.0, 2.0, 1.5), Some(mould));
    let at = shown.at(-8.0, 15.0, 1.5);
    let (events, change) = shown.click(at, Modifiers::NONE);
    assert_eq!(events.region_clicked, Some(None));
    assert_eq!(change, None);
}

/// PV-MAT-3.1 to 3.3: colours are given by the id, or by the host where it has one.
#[test]
fn materials_have_colours_that_differ_or_their_own() {
    let scene = scene(1.0);
    let mut map = map(&scene);
    map.materials[0].color = Some(Color32::from_rgb(1, 2, 3));
    let count = map.materials.len();
    let mut shown = Shown::new(scene, map);
    let distinct: Vec<Color32> = (0..count)
        .map(|m| shown.view.material_color(m).unwrap())
        .collect();
    let set: BTreeSet<[u8; 4]> = distinct.iter().map(Color32::to_array).collect();
    assert_eq!(set.len(), count);
    shown.view.material_view.coloring = Coloring::Given;
    let own = shown.view.material_color(0);
    assert_eq!(own, Some(Color32::from_rgb(1, 2, 3)));
    assert_eq!(shown.view.material_color(1), Some(distinct[1]));
    assert_eq!(shown.view.material_color(count), None);
}

/// Shows the legend until a click has had its effect, and gives what it reported.
fn settle(host: &mut Host, view: &mut Scene3dView) -> Option<MaterialEvent> {
    let mut event = None;
    for _ in 0..12 {
        host.frame(|ui| event = material_legend(ui, view).or(event.take()));
    }
    event
}

fn press(host: &mut Host, view: &mut Scene3dView, role: Role, name: &str) -> Option<MaterialEvent> {
    let at = host.centre(role, name);
    host.press(at, PointerButton::Primary, Modifiers::NONE);
    settle(host, view)
}

fn expect_text(host: &Host, text: &str) {
    let mut nodes = host.nodes.iter();
    let found = nodes.any(|(_, n)| n.role() == Role::Label && n.value() == Some(text));
    assert!(found, "no text {text:?}");
}

/// PV-MAT-6.1 to 6.4: every row is a control with a name that says what the colour does.
#[test]
fn the_legend_isolates_selects_and_looks_at_by_name() {
    let before = scene(1.0);
    let old = map(&before);
    let mut view = Scene3dView::new(Arc::new(before.clone()));
    let mut host = Host::new();
    assert_eq!(settle(&mut host, &mut view), None, "nothing without a map");
    view.set_materials(Some(Arc::new(old.clone())));
    settle(&mut host, &mut view);

    let shown = press(&mut host, &mut view, Role::CheckBox, "Color by material");
    assert_eq!(shown, Some(MaterialEvent::Look));
    assert!(view.material_view.active);
    let event = press(&mut host, &mut view, Role::CheckBox, "Isolate epoxy");
    assert_eq!(event, Some(MaterialEvent::Isolated));
    let epoxy = Group::Material("epoxy".into());
    assert_eq!(view.material_view.isolated, [epoxy].into());
    press(&mut host, &mut view, Role::RadioButton, "hidden");
    assert_eq!(view.material_view.others, Others::Hidden);
    press(&mut host, &mut view, Role::Button, "Show all");
    assert!(view.material_view.isolated.is_empty());

    press(
        &mut host,
        &mut view,
        Role::DisclosureTriangle,
        "epoxy (2, 2 estimated)",
    );
    let event = press(&mut host, &mut view, Role::Button, "mould #1, estimated");
    assert_eq!(event, Some(MaterialEvent::Selected));
    assert_eq!(
        view.material_view.selected,
        [own(&before, 1, "mould").id].into()
    );

    press(&mut host, &mut view, Role::CheckBox, "Show interfaces");
    expect_text(&host, "Electrical: isolated");
    expect_text(&host, "Thermal: 0.4 K/W");
    press(&mut host, &mut view, Role::RadioButton, "thermal");
    assert_eq!(view.material_view.channel, Channel::Thermal);
    let event = press(&mut host, &mut view, Role::Button, "plate on tray");
    assert_eq!(event, Some(MaterialEvent::Interface(Some(7))));
    assert_eq!(**view.materials().unwrap(), old);

    view.set_data(Arc::new(scene(1.5)));
    settle(&mut host, &mut view);
    host.named(Role::DisclosureTriangle, "Out of date (1)");
    host.named(Role::Button, "plate on tray, out of date");
    expect_text(&host, "Does not fit the scene (2)");
    expect_text(&host, "plate: assignment 4 is for another geometry");
}

/// PV-MAT-6.5: a scene with thousands of solids of one group.
#[test]
fn a_long_group_lays_out_the_rows_in_view() {
    let part = scene(1.0);
    let mut large = Scene3dData::default();
    for i in 1..=150 {
        let mut aside = *Transform::IDENTITY.matrix();
        aside[12] = 100.0 * f64::from(i);
        let place = Transform::new(aside).unwrap();
        large.append(&part, &place, i, i as usize * 10).unwrap();
    }
    let gone = Assignment {
        region: named(
            MeshId {
                index: 0,
                instance: 0,
                component: None,
            },
            Feature::Solid(1),
        ),
        ..give(&large.regions()[0], "copper")
    };
    let map = MaterialMap {
        materials: materials(),
        assignments: vec![gone; 300],
        ..MaterialMap::default()
    };
    let mut view = Scene3dView::new(Arc::new(large));
    view.set_materials(Some(Arc::new(map)));
    let count = view.checked_materials().unwrap().regions().len();
    assert!(count > 1000, "{count}");
    let mut host = Host::new();
    settle(&mut host, &mut view);
    let heading = format!("No material ({count})");
    press(&mut host, &mut view, Role::DisclosureTriangle, &heading);
    let nodes = host.nodes.iter();
    let rows = nodes.filter(|(_, n)| n.label().is_some_and(|l| l.contains(", no material")));
    let rows = rows.count();
    assert!((10..20).contains(&rows), "{rows} rows");
    expect_text(&host, "Does not fit the scene (300)");
}

/// PV-V3D-3.10
#[test]
fn a_contact_seen_from_its_edge_stays_in_its_place() {
    let scene = scene(1.0);
    let map = map(&scene);
    let mut shown = Shown::new(scene, map);
    (shown.view.camera.pitch, shown.view.camera.yaw) = (0.05, -70.0);
    let mut picture = |interfaces| {
        shown.view.material_view.interfaces = interfaces;
        let view = &mut shown.view;
        let draw = |ui: &mut egui::Ui| {
            view.show(ui, &BTreeSet::new());
        };
        shown.host.h.output(draw).shapes
    };
    let (without, mut patch) = (picture(false), picture(true));
    let ink = shown.view.look.ink;
    let is_new = |s: &egui::epaint::ClippedShape| {
        let is_other = matches!(s.shape, egui::Shape::Callback(_) | egui::Shape::Text(_));
        !is_other && !without.contains(s)
    };
    patch.retain(is_new);
    // The text of the link has a plate of its own and a line down to the patch.
    patch.retain(|s| match &s.shape {
        egui::Shape::Rect(_) => false,
        egui::Shape::LineSegment { stroke, .. } => stroke.color != ink,
        _ => true,
    });
    assert!(patch.len() > 2, "{}", patch.len());
    let corners = [[-4.0, 13.0], [-1.0, 13.0], [-1.0, 17.0], [-4.0, 17.0]];
    let corners = corners.map(|[x, y]| shown.at(x, y, 2.0));
    let place = egui::Rect::from_points(&corners).expand(6.0);
    for drawn in shown.host.h.ctx.tessellate(patch, 1.0) {
        if let egui::epaint::Primitive::Mesh(mesh) = drawn.primitive {
            let area = mesh.calc_bounds();
            assert!(place.contains_rect(area), "{area} {place}");
        }
    }
}
