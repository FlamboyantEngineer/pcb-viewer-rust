//! What of a [`MaterialMap`] holds for a scene.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Weak};

use super::region::{Fingerprints, own_name, own_region};
use super::{Assignment, Basis, Feature, Interface, MaterialMap, Part, Region, RegionId};
use crate::scene3d::{BufferKey, CpuMesh, MeshId, Scene3dData};

/// What is known of the material of a region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RegionState {
    /// It has one.
    Assigned,
    /// It has one that the host has estimated.
    Estimated,
    /// It has none.
    Missing,
    /// Several assignments disagree, the host says so, or two solids claim the same triangles.
    Conflicting,
    /// Its assignment is for another geometry or for an earlier revision of the material.
    Stale,
}

/// The regions with one material, or with the same reason for having none: a row of the legend.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    /// Those of a material, by [`Material::id`](super::Material::id), estimated ones too.
    Material(Arc<str>),
    /// [`RegionState::Missing`].
    Missing,
    /// [`RegionState::Conflicting`].
    Conflicting,
    /// [`RegionState::Stale`].
    Stale,
}

/// A region of the scene with what is known of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedRegion {
    /// The region. Its parts are as given; a face over it takes its triangles from the picture.
    pub region: Region,
    /// What is known of its material.
    pub state: RegionState,
    /// The place of its material in [`MaterialMap::materials`], when it has one that holds.
    pub material: Option<usize>,
    /// The places of its assignments in [`MaterialMap::assignments`], also of those that do not
    /// hold.
    pub assignments: Vec<usize>,
}

/// An interface with what of it holds in the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedInterface {
    /// Whether each side is in the scene with the geometry it was made for.
    pub sides: [bool; 2],
    /// Whether there is a contact patch and neither side has moved since it was found.
    pub patch: bool,
}

impl CheckedInterface {
    /// Whether both sides hold.
    pub fn is_current(&self) -> bool {
        self.sides == [true; 2]
    }
}

/// Something in a [`MaterialMap`] that does not fit the scene. Its text is for a person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// A region of the map has a part that is not in the scene.
    RegionNotFound(RegionId),
    /// A region of the map was found in another geometry.
    RegionStale(RegionId),
    /// A region of the map has the name of another one, or one that the scene gives itself.
    RegionNameTaken(RegionId),
    /// Two solids, or two faces, of the map claim the same triangles.
    RegionsOverlap(RegionId, RegionId),
    /// An assignment is of a region that is not in the scene.
    AssignmentNotFound(usize),
    /// An assignment is for another geometry of its region.
    AssignmentStale(usize),
    /// An assignment is for another revision of its material.
    MaterialChanged(usize),
    /// An assignment names a material that is not in the map.
    MaterialUnknown(usize),
    /// A side of an interface, 0 or 1, is not in the scene.
    SideNotFound(u64, usize),
    /// A side of an interface has another geometry now.
    SideStale(u64, usize),
    /// A side of an interface has moved since its contact patch was found.
    PatchStale(u64),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RegionNotFound(id) => write!(f, "{id} is not in the scene"),
            Self::RegionStale(id) => write!(f, "{id} was found in another geometry"),
            Self::RegionNameTaken(id) => write!(f, "{id} is named twice"),
            Self::RegionsOverlap(a, b) => write!(f, "{a} and {b} claim the same surface"),
            Self::AssignmentNotFound(i) => {
                write!(f, "assignment {i} is of something not in the scene")
            }
            Self::AssignmentStale(i) => write!(f, "assignment {i} is for another geometry"),
            Self::MaterialChanged(i) => {
                write!(f, "assignment {i} is for another revision of its material")
            }
            Self::MaterialUnknown(i) => write!(f, "assignment {i} names an unknown material"),
            Self::SideNotFound(id, side) => {
                write!(f, "side {} of interface {id} is not in the scene", side + 1)
            }
            Self::SideStale(id, side) => {
                write!(
                    f,
                    "side {} of interface {id} has another geometry",
                    side + 1
                )
            }
            Self::PatchStale(id) => {
                write!(f, "the contact of interface {id} was found before a move")
            }
        }
    }
}

impl fmt::Display for RegionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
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

/// Which regions a mesh shows.
#[derive(Debug, Clone)]
pub(crate) enum Cover {
    /// It has no visible pixel.
    Nothing,
    /// One region.
    Whole(usize),
    /// Several. Each has a mesh of its triangles that shares the vertices.
    Split(Vec<(usize, CpuMesh)>),
}

/// The slices of a mesh, kept with what they were made from.
struct Slices {
    /// The region of each triangle, by its name: places in a list change with the map.
    owners: Vec<RegionId>,
    vertices: Weak<[f32]>,
    lists: Vec<(RegionId, Arc<[u32]>)>,
}

/// What a check leaves for the next one, so that a view that checks again after a move or another
/// assignment reads no mesh and uploads no triangle twice.
#[derive(Default)]
pub(crate) struct Memory {
    prints: Fingerprints,
    slices: HashMap<BufferKey, Vec<Slices>>,
}

/// A [`MaterialMap`] held against a scene. What does not fit is listed in [`Self::problems`] and
/// never applied to something else.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    regions: Vec<CheckedRegion>,
    interfaces: Vec<CheckedInterface>,
    problems: Vec<Problem>,
    places: BTreeMap<RegionId, usize>,
    /// By the place of the mesh in the scene.
    pub(crate) cover: Vec<Cover>,
    /// The area of each region, by its place.
    pub(crate) areas: Vec<f64>,
}

/// Who has the triangles of a mesh so far, solids and faces apart.
#[derive(Default)]
struct Claims {
    solids: Vec<Option<usize>>,
    faces: Vec<Option<usize>>,
    /// A region of the map that was here is stale.
    is_stale: bool,
}

impl MaterialMap {
    /// Holds the map against a scene, without a view.
    pub fn check(&self, scene: &Scene3dData) -> Checked {
        self.check_with(scene, &mut Memory::default())
    }

    pub(crate) fn check_with(&self, scene: &Scene3dData, memory: &mut Memory) -> Checked {
        memory.prints.sweep();
        let index = scene.index();
        let mut work = Work {
            map: self,
            scene,
            index,
            memory,
            claims: scene.meshes.iter().map(|_| Claims::default()).collect(),
            overlaps: BTreeSet::new(),
            assigned: HashMap::new(),
            out: Checked::default(),
        };
        for (i, assignment) in self.assignments.iter().enumerate() {
            let all = work.assigned.entry(assignment.region).or_default();
            all.push(i);
        }
        work.take_regions();
        work.add_own_regions();
        work.judge();
        work.cover();
        work.check_interfaces();
        work.out
    }
}

struct Work<'a> {
    map: &'a MaterialMap,
    scene: &'a Scene3dData,
    index: HashMap<MeshId, usize>,
    memory: &'a mut Memory,
    claims: Vec<Claims>,
    overlaps: BTreeSet<usize>,
    assigned: HashMap<RegionId, Vec<usize>>,
    out: Checked,
}

/// What of an assignment holds.
enum Holds {
    /// The place of its material.
    Yes(usize),
    No(Problem),
}

impl Work<'_> {
    fn geometry(&mut self, parts: &[Part]) -> Option<super::GeometryRevision> {
        let (scene, index) = (self.scene, &self.index);
        let find = |id: MeshId| scene.meshes.get(*index.get(&id)?);
        self.memory.prints.parts(parts, find)
    }

    fn add(&mut self, region: Region) -> usize {
        let (scene, index) = (self.scene, &self.index);
        let find = |id: MeshId| scene.meshes.get(*index.get(&id)?);
        let area = self.memory.prints.area(&region.parts, find);
        self.out.areas.push(area);
        let at = self.out.regions.len();
        self.out.places.insert(region.id, at);
        self.out.regions.push(CheckedRegion {
            region,
            state: RegionState::Missing,
            material: None,
            assignments: Vec::new(),
        });
        at
    }

    /// The regions that the map brings.
    fn take_regions(&mut self) {
        for region in &self.map.regions {
            let own = matches!(region.id.feature, Feature::Layer(_) | Feature::Mesh(_));
            if own || self.out.places.contains_key(&region.id) {
                self.out.problems.push(Problem::RegionNameTaken(region.id));
                continue;
            }
            let now = self.geometry(&region.parts);
            if now != Some(region.geometry) {
                let there = region.parts.iter().filter_map(|p| self.index.get(&p.mesh));
                let there: Vec<usize> = there.copied().collect();
                self.out.problems.push(if there.is_empty() {
                    Problem::RegionNotFound(region.id)
                } else {
                    Problem::RegionStale(region.id)
                });
                for i in there {
                    self.claims[i].is_stale = true;
                }
                continue;
            }
            // A face without an assignment looks as the solid does that it is on.
            let is_face = matches!(region.id.feature, Feature::Face(_));
            if is_face && !self.assigned.contains_key(&region.id) {
                continue;
            }
            let at = self.add(region.clone());
            self.claim(at, region, is_face);
        }
    }

    fn claim(&mut self, at: usize, region: &Region, is_face: bool) {
        let mut others = BTreeSet::new();
        for part in &region.parts {
            let Some(&i) = self.index.get(&part.mesh) else {
                continue;
            };
            let count = self.scene.meshes[i].indices.len() / 3;
            let claims = &mut self.claims[i];
            let owners = if is_face {
                &mut claims.faces
            } else {
                &mut claims.solids
            };
            owners.resize(count, None);
            let mut take = |t: usize| {
                if let Some(owner) = owners.get_mut(t) {
                    others.extend(owner.filter(|o| *o != at));
                    *owner = Some(at);
                }
            };
            match &part.triangles {
                Some(some) => some.iter().for_each(|t| take(*t as usize)),
                None => (0..count).for_each(take),
            }
        }
        for other in others {
            let id = self.out.regions[other].region.id;
            self.out
                .problems
                .push(Problem::RegionsOverlap(id, region.id));
            self.overlaps.extend([other, at]);
        }
    }

    /// The regions of the scene itself, for what no solid of the map has.
    fn add_own_regions(&mut self) {
        let mut parts: BTreeMap<RegionId, Vec<usize>> = BTreeMap::new();
        let mut order = Vec::new();
        for (i, mesh) in self.scene.meshes.iter().enumerate() {
            let solids = &self.claims[i].solids;
            let taken = !solids.is_empty() && solids.iter().all(Option::is_some);
            if mesh.color[3] <= 0.0 || taken {
                continue;
            }
            let id = own_region(mesh);
            let list = parts.entry(id).or_default();
            if list.is_empty() {
                order.push(id);
            }
            list.push(i);
        }
        for id in order {
            let Some(meshes) = parts.remove(&id) else {
                continue;
            };
            let ids = meshes.iter().map(|i| self.scene.meshes[*i].id.into());
            let list: Vec<Part> = ids.collect();
            let Some(geometry) = self.geometry(&list) else {
                continue;
            };
            let name = own_name(&self.scene.meshes[meshes[0]]);
            let at = self.add(Region {
                id,
                name,
                parts: list,
                geometry,
            });
            for i in meshes {
                let count = self.scene.meshes[i].indices.len() / 3;
                let solids = &mut self.claims[i].solids;
                solids.resize(count, None);
                for owner in solids.iter_mut().filter(|o| o.is_none()) {
                    *owner = Some(at);
                }
                if self.claims[i].is_stale {
                    self.out.regions[at].state = RegionState::Stale;
                }
            }
        }
    }

    fn holds(&self, i: usize, assignment: &Assignment, region: &Region) -> Holds {
        if assignment.geometry != region.geometry {
            return Holds::No(Problem::AssignmentStale(i));
        }
        let mut materials = self.map.materials.iter();
        match materials.position(|m| m.id == assignment.material) {
            None => Holds::No(Problem::MaterialUnknown(i)),
            Some(m) if self.map.materials[m].revision != assignment.material_revision => {
                Holds::No(Problem::MaterialChanged(i))
            }
            Some(m) => Holds::Yes(m),
        }
    }

    /// Gives each region its material and state.
    fn judge(&mut self) {
        for at in 0..self.out.regions.len() {
            let region = &self.out.regions[at];
            let list = self.assigned.remove(&region.region.id).unwrap_or_default();
            let mut state = region.state;
            let mut materials = BTreeSet::new();
            let mut basis = Basis::Confirmed;
            let mut problems = Vec::new();
            for &i in &list {
                let assignment = &self.map.assignments[i];
                match self.holds(i, assignment, &region.region) {
                    Holds::Yes(material) => {
                        materials.insert(material);
                        basis = match (basis, assignment.basis) {
                            (Basis::Conflicting, _) | (_, Basis::Conflicting) => Basis::Conflicting,
                            (Basis::Estimated, _) | (_, Basis::Estimated) => Basis::Estimated,
                            (Basis::Confirmed, Basis::Confirmed) => Basis::Confirmed,
                        };
                    }
                    Holds::No(problem) => {
                        if !matches!(problem, Problem::MaterialUnknown(_)) {
                            state = RegionState::Stale;
                        }
                        problems.push(problem);
                    }
                }
            }
            let mut material = materials.first().copied();
            if material.is_some() {
                state = match basis {
                    Basis::Confirmed => RegionState::Assigned,
                    Basis::Estimated => RegionState::Estimated,
                    Basis::Conflicting => RegionState::Conflicting,
                };
            }
            if materials.len() > 1 || self.overlaps.contains(&at) {
                state = RegionState::Conflicting;
            }
            if state == RegionState::Conflicting {
                material = None;
            }
            let region = &mut self.out.regions[at];
            region.state = state;
            region.material = material;
            region.assignments = list;
            self.out.problems.extend(problems);
        }
        let mut lost: Vec<usize> = self.assigned.drain().flat_map(|(_, list)| list).collect();
        lost.sort_unstable();
        let lost = lost.into_iter().map(Problem::AssignmentNotFound);
        self.out.problems.extend(lost);
    }

    /// Divides the meshes that have several regions.
    fn cover(&mut self) {
        let mut kept: HashMap<BufferKey, Vec<Slices>> = HashMap::new();
        for (mesh, claims) in self.scene.meshes.iter().zip(&self.claims) {
            if mesh.color[3] <= 0.0 {
                self.out.cover.push(Cover::Nothing);
                continue;
            }
            let faces = claims.faces.iter().copied().chain(std::iter::repeat(None));
            let owners = claims.solids.iter().zip(faces);
            let owners: Vec<usize> = owners.filter_map(|(solid, face)| face.or(*solid)).collect();
            let Some(&first) = owners.first() else {
                self.out.cover.push(Cover::Nothing);
                continue;
            };
            if owners.iter().all(|o| *o == first) {
                self.out.cover.push(Cover::Whole(first));
                continue;
            }
            let names = owners.iter().map(|o| self.out.regions[*o].region.id);
            let names: Vec<RegionId> = names.collect();
            let key = BufferKey::of(mesh);
            let list = kept.entry(key).or_default();
            let known = |s: &Slices| s.owners == names && s.vertices.strong_count() > 0;
            let at = if let Some(at) = list.iter().position(known) {
                at
            } else {
                let old = self.memory.slices.get_mut(&key);
                let old = old.and_then(|l| Some(l.swap_remove(l.iter().position(known)?)));
                list.push(old.unwrap_or_else(|| slice(mesh, names)));
                list.len() - 1
            };
            let slices = list[at].lists.iter().filter_map(|(id, indices)| {
                let mesh = CpuMesh {
                    indices: Arc::clone(indices),
                    ..mesh.clone()
                };
                Some((*self.out.places.get(id)?, mesh))
            });
            self.out.cover.push(Cover::Split(slices.collect()));
        }
        self.memory.slices = kept;
    }

    fn check_interfaces(&mut self) {
        for interface in &self.map.interfaces {
            let mut sides = [false; 2];
            for (k, side) in interface.sides.iter().enumerate() {
                let region = self.out.places.get(&side.region);
                let whole = region.map(|at| self.out.regions[*at].region.geometry);
                let now = if side.faces.is_empty() {
                    whole
                } else {
                    whole.and_then(|_| self.geometry(&side.faces))
                };
                sides[k] = now == Some(side.geometry);
                if !sides[k] {
                    self.out.problems.push(if whole.is_none() {
                        Problem::SideNotFound(interface.id, k)
                    } else {
                        Problem::SideStale(interface.id, k)
                    });
                }
            }
            let mut patch = false;
            if let Some(there) = &interface.patch
                && sides == [true; 2]
            {
                patch = there.holds(self.scene, &interface.sides);
                if !patch {
                    self.out.problems.push(Problem::PatchStale(interface.id));
                }
            }
            self.out.interfaces.push(CheckedInterface { sides, patch });
        }
    }
}

fn slice(mesh: &CpuMesh, owners: Vec<RegionId>) -> Slices {
    let mut lists: BTreeMap<RegionId, Vec<u32>> = BTreeMap::new();
    for (triangle, owner) in mesh.indices.as_chunks::<3>().0.iter().zip(&owners) {
        lists.entry(*owner).or_default().extend(triangle);
    }
    Slices {
        owners,
        vertices: Arc::downgrade(&mesh.vertices),
        lists: lists.into_iter().map(|(id, l)| (id, l.into())).collect(),
    }
}

impl Checked {
    /// The regions of the scene: those of the map, then what the scene shows beside them.
    pub fn regions(&self) -> &[CheckedRegion] {
        &self.regions
    }

    /// A region by its name.
    pub fn region(&self, id: RegionId) -> Option<&CheckedRegion> {
        self.regions.get(*self.places.get(&id)?)
    }

    /// The interfaces, in the order of [`MaterialMap::interfaces`].
    pub fn interfaces(&self) -> &[CheckedInterface] {
        &self.interfaces
    }

    /// What does not fit.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    pub(crate) fn place(&self, id: RegionId) -> Option<usize> {
        self.places.get(&id).copied()
    }

    /// The group of a region of this check, by the map it was made from.
    pub fn group(&self, map: &MaterialMap, region: &CheckedRegion) -> Group {
        let material = region.material.and_then(|m| map.materials.get(m));
        match (region.state, material) {
            (RegionState::Assigned | RegionState::Estimated, Some(m)) => {
                Group::Material(Arc::clone(&m.id))
            }
            (RegionState::Conflicting, _) => Group::Conflicting,
            (RegionState::Stale, _) => Group::Stale,
            (RegionState::Missing | RegionState::Assigned | RegionState::Estimated, _) => {
                Group::Missing
            }
        }
    }

    /// The regions of each group that has any: the materials in the order of the map, then what
    /// has none.
    pub fn groups(&self, map: &MaterialMap) -> Vec<(Group, Vec<&CheckedRegion>)> {
        let materials = map
            .materials
            .iter()
            .map(|m| Group::Material(Arc::clone(&m.id)));
        let rest = [Group::Missing, Group::Conflicting, Group::Stale];
        let mut by: HashMap<Group, Vec<&CheckedRegion>> = HashMap::new();
        for region in &self.regions {
            by.entry(self.group(map, region)).or_default().push(region);
        }
        let groups = materials.chain(rest);
        groups
            .filter_map(|group| Some((group.clone(), by.remove(&group)?)))
            .collect()
    }
}

/// The interface with a number, with its place.
pub(crate) fn interface_of(map: &MaterialMap, id: u64) -> Option<(usize, &Interface)> {
    map.interfaces.iter().enumerate().find(|(_, i)| i.id == id)
}
