//! Two boards, a tray and what they are made of, for the tests of materials here and of the views.

use ecad_field::Transform;
use ecad_model::Board;
use ecad_model::board::{Component, Model3d};
use ecad_model::geometry::{Color, Contour, Point, mm};
use ecad_scene::material::{
    Assignment, Basis, Checked, ContactPatch, Feature, Interface, InterfaceSide, Link, Material,
    MaterialMap, Part, Region, RegionId, RegionState,
};
use ecad_scene::{MeshId, Scene3dData};
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelLoader};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{SceneOptions, build_scene};

/// The triangles of a block.
pub const BLOCK: u32 = 12;

pub fn block(mesh: &mut Mesh, [x, y, z]: [f64; 3], [a, b, c]: [f64; 3]) {
    mesh.prism(&[vec![[x, y], [a, y], [a, b], [x, b]]], z, c);
}

/// A package with a die in its mould, and one lead on each side.
pub struct Chip;

impl ModelLoader for Chip {
    fn try_load(&mut self, _: &Model3d) -> Result<LoadedModel, ModelError> {
        let mut mould = Mesh::new("mould", 0);
        block(&mut mould, [-3.0, -3.0, 0.2], [3.0, 3.0, 2.0]);
        let mut die = Mesh::new("die", 0);
        block(&mut die, [-1.0, -1.0, 0.6], [1.0, 1.0, 1.0]);
        let mut leads = Mesh::new("leads", 0);
        block(&mut leads, [-6.0, -1.0, 0.0], [-3.0, 1.0, 0.3]);
        block(&mut leads, [3.0, -1.0, 0.0], [6.0, 1.0, 0.3]);
        Ok(LoadedModel {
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
pub const COPY: f64 = 40.0;

/// Two copies of a board of 24 x 20 mm with a chip in its middle. Beside the first lies a tray of two
/// blocks in one mesh, and on it a plate this thick.
pub fn scene(plate: f64) -> Scene3dData {
    let board = Board {
        thickness: mm(1.6),
        copper_layer_count: 2,
        outlines: vec![Contour::rect(
            Point::new(mm(-12.0), mm(-10.0)),
            Point::new(mm(12.0), mm(10.0)),
        )],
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

pub fn mesh_id(scene: &Scene3dData, instance: u32, name: &str) -> MeshId {
    let mut meshes = scene.meshes.iter();
    let found = meshes.find(|m| m.id.instance == instance && &*m.name == name);
    found.unwrap_or_else(|| panic!("no mesh {name}")).id
}

/// The region that the scene gives a mesh of a chip, or a body.
pub fn own(scene: &Scene3dData, instance: u32, name: &str) -> Region {
    let id = mesh_id(scene, instance, name);
    let regions = scene.regions();
    let mut found = regions.into_iter();
    let part = Part::from(id);
    found
        .find(|r| r.parts == [part.clone()])
        .unwrap_or_else(|| panic!("no region {name}"))
}

pub fn some(mesh: MeshId, triangles: std::ops::Range<u32>) -> Part {
    Part {
        mesh,
        triangles: Some(triangles.collect()),
    }
}

pub fn named(mesh: MeshId, feature: Feature) -> RegionId {
    RegionId {
        instance: mesh.instance,
        component: mesh.component,
        feature,
    }
}

/// The two blocks of the tray.
pub fn halves(scene: &Scene3dData) -> [Region; 2] {
    let mesh = mesh_id(scene, 0, "tray");
    [(1, "left", 0..BLOCK), (2, "right", BLOCK..2 * BLOCK)].map(|(n, name, triangles)| {
        let id = named(mesh, Feature::Solid(n));
        Region::new(scene, id, name, vec![some(mesh, triangles)]).unwrap()
    })
}

pub fn materials() -> Vec<Material> {
    ["copper", "alloy", "steel", "rubber", "epoxy", "silicon"]
        .map(|id| Material::new(id, id))
        .into()
}

pub fn give(region: &Region, material: &str) -> Assignment {
    Assignment::new(region, &Material::new(material, material))
}

/// Copper leads on one copy, alloy leads on the other, and a tray of steel and rubber.
pub fn map(scene: &Scene3dData) -> MaterialMap {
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

pub fn state(checked: &Checked, id: RegionId) -> RegionState {
    checked.region(id).expect("region").state
}

/// The name of the material of a region.
pub fn material<'a>(map: &'a MaterialMap, checked: &Checked, id: RegionId) -> Option<&'a str> {
    let place = checked.region(id).expect("region").material?;
    Some(&map.materials[place].id)
}
