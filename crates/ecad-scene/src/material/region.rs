//! Names for the solids and faces of a scene, and which geometry they had.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use ecad_field::V3;
use ecad_field::geometry::{cross, length, sub};
use pcb_scene3d::SceneLayer;
use pcb_scene3d::math::apply;

use crate::scene3d::{BufferKey, CpuMesh, MeshId, Scene3dData, Surface};

/// Which part of a component or board a region is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum Feature {
    /// A layer of the board: its laminate, a foil with its finish, a mask.
    Layer(SceneLayer),
    /// A mesh, by [`MeshId::index`].
    Mesh(u32),
    /// A solid with a number of the host, such as its id in a STEP file.
    Solid(u64),
    /// A face or a group of faces with a number of the host. Its material lies over that of the
    /// solid, as a plating does.
    Face(u64),
}

/// Names a solid or face in a scene. Copies of one model differ in the instance or the component.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct RegionId {
    /// [`MeshId::instance`].
    pub instance: u32,
    /// [`MeshId::component`]: the component in its own board.
    pub component: Option<usize>,
    /// Which part of that.
    pub feature: Feature,
}

impl std::fmt::Display for RegionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.feature {
            Feature::Layer(layer) => write!(f, "layer {}", layer.id())?,
            Feature::Mesh(n) => write!(f, "mesh {n}")?,
            Feature::Solid(n) => write!(f, "solid {n}")?,
            Feature::Face(n) => write!(f, "face {n}")?,
        }
        if let Some(part) = self.component {
            write!(f, " of component {part}")?;
        }
        if self.instance != 0 {
            write!(f, " in instance {}", self.instance)?;
        }
        Ok(())
    }
}

/// All or some of the triangles of a mesh.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Part {
    /// The mesh.
    pub mesh: MeshId,
    /// Its triangles, counted from 0. `None` for all.
    pub triangles: Option<Arc<[u32]>>,
}

impl From<MeshId> for Part {
    fn from(mesh: MeshId) -> Self {
        Self {
            mesh,
            triangles: None,
        }
    }
}

/// Tells one geometry of a region from another: a number made of its triangles, each mesh in its own
/// frame. It is the same for every copy, after a move and in the next run. It is another one when a
/// model is replaced, and also when the same model is divided into triangles in another way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct GeometryRevision(pub u64);

/// A solid or face and where it is in the scene.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Region {
    /// Its name for assignments.
    pub id: RegionId,
    /// Its name for a person.
    pub name: Arc<str>,
    /// Its triangles.
    pub parts: Vec<Part>,
    /// The geometry that the parts were found in. When the scene has another one, the numbers of
    /// the triangles mean nothing and the region is stale.
    pub geometry: GeometryRevision,
}

impl Region {
    /// A region with the geometry that its parts have in `scene`. `None` without parts, or when a
    /// part is not in the scene.
    pub fn new(scene: &Scene3dData, id: RegionId, name: &str, parts: Vec<Part>) -> Option<Self> {
        Some(Self {
            id,
            name: name.into(),
            geometry: scene.geometry_of(&parts)?,
            parts,
        })
    }
}

/// Mixes one more number into a hash (FNV-1a by words, with the high bits folded back).
fn mix(hash: u64, value: u64) -> u64 {
    let mixed = (hash ^ value).wrapping_mul(0x0000_0100_0000_01b3);
    mixed ^ (mixed >> 29)
}

const SEED: u64 = 0xcbf2_9ce4_8422_2325;

/// The buffers of a mesh, the number made of them and the area.
type Print = (Weak<[f32]>, Weak<[u32]>, u64, f64);

/// The area of some triangles of a mesh, in its own unit.
fn area(mesh: &CpuMesh, indices: &[u32]) -> f64 {
    area_at(mesh, indices, |p| p)
}

/// The area of some triangles of a mesh in the scene, in square millimetres.
pub fn area_in_scene(mesh: &CpuMesh, indices: &[u32]) -> f64 {
    let place = mesh.transform.map(f64::from);
    area_at(mesh, indices, |p| apply(&place, p))
}

fn area_at(mesh: &CpuMesh, indices: &[u32], place: impl Fn(V3) -> V3) -> f64 {
    let triangles = indices.as_chunks::<3>().0.iter();
    let doubled = triangles
        .filter_map(|t| mesh.corners(*t))
        .map(|t| t.map(&place))
        .map(|[a, b, c]| length(cross(sub(b, a), sub(c, a))));
    doubled.sum::<f64>() / 2.0
}

/// Numbers of meshes already read. Placements of one model share theirs.
#[derive(Debug, Default)]
pub struct Fingerprints {
    known: HashMap<BufferKey, Print>,
}

impl Fingerprints {
    /// Forgets the buffers that are gone. The weak references keep an address from being taken for
    /// that of a later buffer until then.
    pub fn sweep(&mut self) {
        self.known
            .retain(|_, (v, i, ..)| v.strong_count() > 0 && i.strong_count() > 0);
    }

    fn mesh(&mut self, mesh: &CpuMesh) -> &Print {
        let read = || {
            let places = mesh.positions().flatten();
            // Zero has two signs that are the same place.
            let hash = places.fold(SEED, |h, v| mix(h, u64::from((v + 0.0).to_bits())));
            let hash = (mesh.indices.iter()).fold(hash, |h, i| mix(h, u64::from(*i)));
            let (vertices, indices) = (
                Arc::downgrade(&mesh.vertices),
                Arc::downgrade(&mesh.indices),
            );
            (vertices, indices, hash, area(mesh, &mesh.indices))
        };
        self.known.entry(BufferKey::of(mesh)).or_insert_with(read)
    }

    /// The geometry of parts of the meshes that `find` knows.
    pub fn parts<'a>(
        &mut self,
        parts: &[Part],
        find: impl Fn(MeshId) -> Option<&'a CpuMesh>,
    ) -> Option<GeometryRevision> {
        let mut hash = SEED;
        for part in parts {
            let mesh = find(part.mesh)?;
            hash = mix(hash, self.mesh(mesh).2);
            let count = mesh.indices.len() / 3;
            if let Some(triangles) = &part.triangles {
                hash = mix(hash, triangles.len() as u64 + 1);
                for &t in triangles.iter() {
                    if t as usize >= count {
                        return None;
                    }
                    hash = mix(hash, u64::from(t));
                }
            } else {
                hash = mix(hash, 0);
            }
        }
        (!parts.is_empty()).then_some(GeometryRevision(hash))
    }

    /// The area of parts, those that `find` does not know left out.
    pub fn area<'a>(
        &mut self,
        parts: &[Part],
        find: impl Fn(MeshId) -> Option<&'a CpuMesh>,
    ) -> f64 {
        let mut sum = 0.0;
        for part in parts {
            let Some(mesh) = find(part.mesh) else {
                continue;
            };
            sum += match &part.triangles {
                None => self.mesh(mesh).3,
                Some(some) => {
                    let all = mesh.indices.as_chunks::<3>().0;
                    let own = some.iter().filter_map(|t| all.get(*t as usize));
                    area(mesh, &own.flatten().copied().collect::<Vec<u32>>())
                }
            };
        }
        sum
    }
}

/// The region that a mesh is of without a word of the host.
pub fn own_region(mesh: &CpuMesh) -> RegionId {
    // An added body has no board material, and is no laminate although it has its layer.
    let feature = if mesh.id.component.is_none() && mesh.surface != Surface::Model {
        Feature::Layer(mesh.layer)
    } else {
        Feature::Mesh(mesh.id.index)
    };
    RegionId {
        instance: mesh.id.instance,
        component: mesh.id.component,
        feature,
    }
}

/// A name for `own_region`.
pub fn own_name(mesh: &CpuMesh) -> Arc<str> {
    match own_region(mesh).feature {
        Feature::Layer(SceneLayer::Board) => "laminate".into(),
        Feature::Layer(layer) => layer.id().replace('_', " ").into(),
        Feature::Mesh(index) if mesh.name.is_empty() => format!("solid {}", index + 1).into(),
        Feature::Mesh(_) | Feature::Solid(_) | Feature::Face(_) => Arc::clone(&mesh.name),
    }
}

/// The regions that the scene shows by itself, in its order, each with the places of its meshes. A mesh
/// without a visible pixel has none.
pub fn own_regions(scene: &Scene3dData) -> Vec<(RegionId, Vec<usize>)> {
    let mut places: HashMap<RegionId, usize> = HashMap::new();
    let mut found: Vec<(RegionId, Vec<usize>)> = Vec::new();
    for (i, mesh) in scene.meshes.iter().enumerate() {
        if mesh.color[3] <= 0.0 {
            continue;
        }
        let id = own_region(mesh);
        let at = *places.entry(id).or_insert_with(|| {
            found.push((id, Vec::new()));
            found.len() - 1
        });
        if let Some((_, meshes)) = found.get_mut(at) {
            meshes.push(i);
        }
    }
    found
}

impl Scene3dData {
    /// The solids that the scene shows by itself, in its order: each layer of a board, each mesh of a
    /// component and each added body. A mesh without a visible pixel is left out.
    pub fn regions(&self) -> Vec<Region> {
        let index = self.index();
        let find = |id: MeshId| self.meshes.get(*index.get(&id)?);
        let mut prints = Fingerprints::default();
        let regions = own_regions(self).into_iter().filter_map(|(id, meshes)| {
            let own = || meshes.iter().filter_map(|i| self.meshes.get(*i));
            let parts: Vec<Part> = own().map(|m| m.id.into()).collect();
            Some(Region {
                id,
                name: own_name(own().next()?),
                geometry: prints.parts(&parts, find)?,
                parts,
            })
        });
        regions.collect()
    }

    /// The geometry that parts of the scene have now. `None` without parts, or when a mesh or a
    /// triangle is not in the scene.
    pub fn geometry_of(&self, parts: &[Part]) -> Option<GeometryRevision> {
        Fingerprints::default().parts(parts, |id| self.mesh(id))
    }

    /// The place of each mesh in the list.
    #[doc(hidden)]
    pub fn index(&self) -> HashMap<MeshId, usize> {
        let meshes = self.meshes.iter().enumerate();
        meshes.map(|(i, m)| (m.id, i)).collect()
    }
}
