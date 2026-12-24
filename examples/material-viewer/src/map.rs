//! What a host knows about the assembly: which material each solid has, and what was decided where
//! two of them meet. This is the part to copy into an application.

use std::sync::Arc;

use ecad_egui::material::{
    Assignment, Basis, ContactPatch, Feature, Interface, InterfaceSide, Link, Material,
    MaterialMap, Part, Region, RegionId,
};
use ecad_egui::scene3d::{CpuMesh, SceneLayer};
use ecad_egui::{MeshId, Scene3dData};
use ecad_field::{Transform, V3};
use pcb_scene3d::mesh::circle;

use crate::assembly::{Assembly, BOSS, BOSSES, COPY, LID};

/// Numbers of this host for what the scene does not name by itself.
const HOUSING: u64 = 1;
const GASKET: u64 = 2;
const LEAD_TIPS: u64 = 3;

/// The interfaces, by number.
pub const PAD_ON_CHIP: u64 = 1;
/// The board on the bosses of its housing.
pub const BOARD_ON_BOSSES: u64 = 2;
/// The lid on the gasket.
pub const LID_ON_GASKET: u64 = 3;

fn materials() -> Vec<Material> {
    [
        ("fr4", "FR-4 laminate"),
        ("copper", "Copper"),
        ("mask", "Solder mask"),
        ("al-6061", "Aluminium 6061"),
        ("silicone", "Silicone rubber"),
        ("gap-pad", "Gap pad, 3 W/(m K)"),
        ("mould", "Epoxy mould compound"),
        ("silicon", "Silicon"),
        ("c194", "Copper alloy C194"),
        ("alloy-42", "Alloy 42"),
        ("tin", "Tin plating"),
        ("x7r", "X7R ceramic"),
        ("c0g", "C0G ceramic"),
    ]
    .map(|(id, name)| Material::new(id, name))
    .into()
}

/// The triangles of a mesh whose corners and whose side in the scene `which` accepts.
fn faces(mesh: &CpuMesh, which: impl Fn([V3; 3], V3) -> bool) -> Part {
    let place = Transform::new(mesh.transform.map(f64::from)).unwrap_or(Transform::IDENTITY);
    let points: Vec<V3> = (mesh.positions())
        .map(|p| place.point(p.map(f64::from)))
        .collect();
    let normals = mesh.vertices.as_chunks::<6>().0.iter();
    let normals: Vec<V3> = normals
        .map(|v| place.direction([v[3], v[4], v[5]].map(f64::from)))
        .collect();
    let triangles = mesh.indices.as_chunks::<3>().0.iter().enumerate();
    let found = triangles.filter(|(_, t)| {
        let corners = t.map(|i| points.get(i as usize).copied().unwrap_or_default());
        let normal = normals.get(t[0] as usize).copied().unwrap_or_default();
        which(corners, normal)
    });
    Part {
        mesh: mesh.id,
        triangles: Some(found.map(|(i, _)| i as u32).collect()),
    }
}

/// The level triangles of a mesh at a height that face up or down.
fn level(mesh: &CpuMesh, height: f64, up: f64) -> Part {
    faces(mesh, |corners, normal| {
        normal[2] * up > 0.9 && corners.iter().all(|p| (p[2] - height).abs() < 1e-3)
    })
}

fn named<'a>(data: &'a Scene3dData, instance: u32, name: &str) -> Option<&'a CpuMesh> {
    let mut meshes = data.meshes.iter();
    meshes.find(|m| m.id.instance == instance && &*m.name == name)
}

/// The solids and faces that the meshes do not show by themselves.
fn regions(assembly: &Assembly) -> Vec<Region> {
    let data = &assembly.data;
    let mut out = Vec::new();
    if let Some(mesh) = named(data, 0, "housing") {
        let count = mesh.indices.len() as u32 / 3;
        for (number, name, triangles) in [
            (HOUSING, "housing", 0..assembly.metal),
            (GASKET, "gasket", assembly.metal..count),
        ] {
            let id = body(mesh.id, Feature::Solid(number));
            let part = Part {
                mesh: mesh.id,
                triangles: Some(triangles.collect()),
            };
            out.extend(Region::new(data, id, name, vec![part]));
        }
    }
    for instance in [0, COPY] {
        // The ends of the leads, beyond 7 mm from the middle of the package.
        let Some(mesh) = named(data, instance, "leads") else {
            continue;
        };
        let corners: Vec<[f32; 3]> = mesh.positions().collect();
        let is_end = |t: &[u32; 3]| {
            let far = |i: &u32| {
                corners
                    .get(*i as usize)
                    .is_some_and(|p| p[0].abs().max(p[1].abs()) > 7.99)
            };
            t.iter().all(far)
        };
        let all = mesh.indices.as_chunks::<3>().0.iter().enumerate();
        let ends = all.filter(|(_, t)| is_end(t)).map(|(i, _)| i as u32);
        let part = Part {
            mesh: mesh.id,
            triangles: Some(ends.collect()),
        };
        let id = body(mesh.id, Feature::Face(LEAD_TIPS));
        out.extend(Region::new(data, id, "lead ends", vec![part]));
    }
    out
}

fn body(mesh: MeshId, feature: Feature) -> RegionId {
    RegionId {
        instance: mesh.instance,
        component: mesh.component,
        feature,
    }
}

/// The material of a region by its name in this assembly, how sure it is and where from.
fn choose(region: &Region) -> Vec<(&'static str, Basis, &'static str)> {
    let sure = Basis::Confirmed;
    let is_copy = region.id.instance == COPY;
    match (region.id.feature, &*region.name) {
        (Feature::Layer(SceneLayer::Board), _) => vec![("fr4", sure, "stackup drawing")],
        (Feature::Layer(layer), _) if layer.id().contains("copper") => {
            vec![("copper", sure, "stackup drawing")]
        }
        (Feature::Layer(SceneLayer::TopMask | SceneLayer::BottomMask), _) => {
            vec![("mask", sure, "stackup drawing")]
        }
        (_, "housing" | "lid") => vec![("al-6061", sure, "mechanical drawing")],
        (_, "gasket") => vec![("silicone", Basis::Estimated, "taken from its shape")],
        (_, "gap pad") => vec![("gap-pad", sure, "bill of materials")],
        (_, "mould") => vec![("mould", Basis::Estimated, "usual for this package")],
        (_, "die") => vec![("silicon", sure, "data sheet")],
        // The same model with another material in each copy.
        (_, "leads") if is_copy => vec![("alloy-42", sure, "second source, data sheet")],
        (_, "leads") => vec![("c194", sure, "data sheet")],
        // Nobody has said yet what is on the terminals of the second source.
        (_, "terminals") if is_copy => Vec::new(),
        (_, "lead ends" | "terminals") => vec![("tin", sure, "data sheet")],
        (_, "dielectric") if is_copy => vec![
            ("x7r", sure, "bill of materials"),
            ("c0g", sure, "schematic"),
        ],
        (_, "dielectric") => vec![("x7r", sure, "bill of materials")],
        _ => Vec::new(),
    }
}

fn interfaces(assembly: &Assembly) -> Option<Vec<Interface>> {
    let data = &assembly.data;
    let find = |name| named(data, 0, name);
    let (pad, mould, lid) = (find("gap pad")?, find("mould")?, find("lid")?);
    let (housing, bottom) = (find("housing")?, find("finish_bottom")?);
    let side = |mesh: &CpuMesh, feature: Feature, part: Part| {
        InterfaceSide::faces(data, body(mesh.id, feature), vec![part])
    };
    let own = |mesh: &CpuMesh| Feature::Mesh(mesh.id.index);
    let on_chip = [
        side(pad, own(pad), level(pad, assembly.chip_top, -1.0))?,
        side(mould, own(mould), level(mould, assembly.chip_top, 1.0))?,
    ];
    let bosses = level(housing, assembly.board_bottom, 1.0);
    let on_bosses = [
        side(bottom, Feature::Layer(bottom.layer), bottom.id.into())?,
        side(housing, Feature::Solid(HOUSING), bosses)?,
    ];
    let gasket = level(housing, LID, 1.0);
    let on_gasket = [
        side(lid, own(lid), level(lid, LID, -1.0))?,
        side(housing, Feature::Solid(GASKET), gasket)?,
    ];
    let at = |z: f64, ring: Vec<[f64; 2]>| ring.into_iter().map(|[x, y]| [x, y, z]).collect();
    let under_pad = vec![[-9.0, -5.0], [1.0, -5.0], [1.0, 5.0], [-9.0, 5.0]];
    let chip_patch = vec![at(assembly.chip_top, under_pad)];
    let boss_patch = BOSSES.map(|b| at(assembly.board_bottom, circle(b, BOSS, 32)));
    let resistance = |value, unit: &str| Link::Resistance {
        value,
        unit: unit.into(),
    };
    Some(vec![
        Interface {
            id: PAD_ON_CHIP,
            name: "Gap pad on U1".into(),
            patch: Some(ContactPatch::new(data, &on_chip, chip_patch)),
            sides: on_chip,
            electrical: Link::Isolated,
            thermal: resistance(4.2, "K/W"),
            provenance: Some("pad data sheet, at 20 % compression".into()),
        },
        Interface {
            id: BOARD_ON_BOSSES,
            name: "Board on bosses".into(),
            patch: Some(ContactPatch::new(data, &on_bosses, boss_patch.into())),
            sides: on_bosses,
            electrical: resistance(2.5, "mOhm"),
            thermal: Link::Bonded,
            provenance: Some("measured on four screws".into()),
        },
        Interface {
            id: LID_ON_GASKET,
            name: "Lid on gasket".into(),
            patch: None,
            sides: on_gasket,
            electrical: Link::Isolated,
            thermal: Link::Unresolved,
            provenance: None,
        },
    ])
}

/// The whole map, made for the geometry that the assembly has now.
pub fn material_map(assembly: &Assembly) -> MaterialMap {
    let materials = materials();
    let regions = regions(assembly);
    let mut assignments = Vec::new();
    for region in assembly.data.regions().iter().chain(&regions) {
        for (id, basis, from) in choose(region) {
            let material = materials.iter().find(|m| &*m.id == id);
            assignments.extend(material.map(|m| Assignment {
                basis,
                provenance: Some(Arc::from(from)),
                ..Assignment::new(region, m)
            }));
        }
    }
    // The mesh of the housing has no assignment of its own: its two solids cover it.
    assignments.retain(|a| {
        let is_housing = |r: &Region| r.id == a.region && &*r.name == "housing";
        !matches!(a.region.feature, Feature::Mesh(_))
            || !assembly.data.regions().iter().any(is_housing)
    });
    MaterialMap {
        interfaces: interfaces(assembly).unwrap_or_default(),
        materials,
        regions,
        assignments,
    }
}
