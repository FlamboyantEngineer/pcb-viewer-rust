//! What the materials that a host gives say of a scene, without a view (`specs/MATERIALS.md`).

mod tray;

use ecad_scene::material::{
    Assignment, Basis, ContactPatch, Feature, GeometryRevision, Group, Material, MaterialMap,
    Problem, Region, RegionState,
};
use ecad_scene::{MeshId, SceneLayer};
use tray::{give, halves, map, material, materials, mesh_id, named, own, scene, some, state};

/// PV-MAT-2.6: a program without a window finds the solids that nobody gave a material.
#[test]
fn solids_without_a_material_are_found_without_a_view() {
    let scene = scene(1.0);
    let given = give(&own(&scene, 0, "plate"), "steel");
    let map = MaterialMap {
        materials: materials(),
        assignments: vec![given],
        ..MaterialMap::default()
    };
    let checked = map.check(&scene);
    let [(steel, one), (missing, others)] = checked.groups() else {
        panic!("{:?}", checked.groups());
    };
    assert_eq!((steel, one.len()), (&Group::Material("steel".into()), 1));
    assert_eq!(missing, &Group::Missing);
    assert_eq!(others.len(), scene.regions().len() - 1);
    let tray = own(&scene, 0, "tray").id;
    assert!(
        others
            .iter()
            .any(|at| checked.regions()[*at].region.id == tray)
    );
}

/// PV-MAT-5.9
#[test]
fn a_contact_found_before_a_move_is_out_of_date_after_it_was_saved_too() {
    let before = scene(1.0);
    let mut map = map(&before);
    let mut after = before.clone();
    let plate = mesh_id(&before, 0, "plate");
    let moved = after.meshes.iter_mut().find(|m| m.id == plate).unwrap();
    moved.transform[12] += 3.0;
    assert_eq!(map.check(&after).problems(), [Problem::PatchStale(7)]);

    #[cfg(feature = "serde")]
    {
        let text = serde_json::to_string(&map).unwrap();
        let read: MaterialMap = serde_json::from_str(&text).unwrap();
        assert_eq!(read, map);
        assert_eq!(read.check(&after).problems(), [Problem::PatchStale(7)]);
        assert_eq!(read.check(&before).problems(), []);
    }

    // A host with a format of its own keeps the same numbers.
    let patch = map.interfaces[0].patch.take().unwrap();
    let again = ContactPatch::with_places(patch.polygons.clone(), patch.places());
    assert_eq!(again, patch);
    map.interfaces[0].patch = Some(again);
    assert_eq!(map.check(&after).problems(), [Problem::PatchStale(7)]);
}

/// PV-MAT-5.9: the names in a saved map.
#[cfg(feature = "serde")]
#[test]
fn a_saved_map_has_plain_names() {
    let scene = scene(1.0);
    let saved = serde_json::to_value(map(&scene)).unwrap();
    let first = &saved["assignments"][2];
    assert_eq!(
        first["region"]["feature"],
        serde_json::json!({ "solid": 1 })
    );
    assert_eq!(first["materialRevision"], 0);
    assert_eq!(first["basis"], "confirmed");
    let interface = &saved["interfaces"][0];
    assert_eq!(interface["electrical"], "isolated");
    let resistance = serde_json::json!({ "resistance": { "value": 0.4, "unit": "K/W" } });
    assert_eq!(interface["thermal"], resistance);
    let empty: MaterialMap = serde_json::from_str("{}").unwrap();
    assert_eq!(empty, MaterialMap::default());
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
