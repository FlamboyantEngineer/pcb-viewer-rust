//! What of a [`MaterialMap`] holds for a scene.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Weak};

use super::interface::places;
use super::region::{Fingerprints, own_name, own_regions};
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
    /// Several, each with its triangles.
    Split(Vec<(usize, Arc<[u32]>)>),
}

/// The triangles of a mesh by region. Placements of one model that are divided in the same way share
/// them, whatever their regions are.
struct Slices {
    /// The region of each triangle, numbered as they come first in the mesh.
    pattern: Vec<u32>,
    vertices: Weak<[f32]>,
    /// By the numbers in `pattern`.
    lists: Vec<Arc<[u32]>>,
}

/// A face of the map that has no material of its own. It looks as what it is on, and interfaces can
/// name it.
#[derive(Debug, Clone)]
struct BareFace {
    region: Region,
    /// The regions whose surface it is part of.
    on: BTreeSet<usize>,
}

/// What a check leaves for the next one, so that a view that checks again after a move or another
/// assignment reads no mesh and uploads no triangle twice.
#[derive(Default)]
pub(crate) struct Memory {
    prints: Fingerprints,
    slices: HashMap<BufferKey, Vec<Slices>>,
}

impl Memory {
    /// Lets go of what belongs to meshes that are gone.
    pub fn sweep(&mut self) {
        self.prints.sweep();
        self.slices.retain(|_, list| {
            list.retain(|s| s.vertices.strong_count() > 0);
            !list.is_empty()
        });
    }
}

/// A [`MaterialMap`] held against a scene. What does not fit is listed in [`Self::problems`] and
/// never applied to something else.
#[derive(Debug, Clone, Default)]
pub struct Checked {
    regions: Vec<CheckedRegion>,
    interfaces: Vec<CheckedInterface>,
    problems: Vec<Problem>,
    places: BTreeMap<RegionId, usize>,
    bare: BTreeMap<RegionId, BareFace>,
    groups: Vec<(Group, Vec<usize>)>,
    /// The meshes whose places tell whether the patch of an interface holds, for those with a patch
    /// and both sides.
    patches: Vec<Option<[usize; 2]>>,
    /// By the place of the mesh in the scene.
    pub(crate) cover: Vec<Cover>,
    /// The area of each region without the triangles that others have, by its place.
    pub(crate) areas: Vec<f64>,
}

/// Who has the triangles of a mesh so far, solids and faces apart. Both are empty for a mesh that the
/// map does not name, which is most of them.
#[derive(Default)]
struct Claims {
    solids: Vec<Option<usize>>,
    faces: Vec<Option<usize>>,
    /// The scene's own region, which has the triangles that no solid has.
    own: Option<usize>,
    /// A region of the map that was here is stale.
    is_stale: bool,
}

impl Claims {
    fn has_free(&self) -> bool {
        self.solids.is_empty() || self.solids.iter().any(Option::is_none)
    }

    /// The region that a triangle is seen in.
    fn owner(&self, triangle: usize) -> Option<usize> {
        let of = |list: &[Option<usize>]| list.get(triangle).copied().flatten();
        of(&self.faces).or_else(|| of(&self.solids)).or(self.own)
    }
}

impl MaterialMap {
    /// Holds the map against a scene, without a view.
    pub fn check(&self, scene: &Scene3dData) -> Checked {
        self.check_with(scene, &mut Memory::default())
    }

    pub(crate) fn check_with(&self, scene: &Scene3dData, memory: &mut Memory) -> Checked {
        memory.sweep();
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
        work.look_under_faces();
        work.check_interfaces();
        work.out.groups = grouped(self, &work.out);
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

    fn area(&mut self, parts: &[Part]) -> f64 {
        let (scene, index) = (self.scene, &self.index);
        let find = |id: MeshId| scene.meshes.get(*index.get(&id)?);
        self.memory.prints.area(parts, find)
    }

    fn add(&mut self, region: Region, area: f64) -> usize {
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
            let known =
                self.out.places.contains_key(&region.id) || self.out.bare.contains_key(&region.id);
            if own || known {
                self.out.problems.push(Problem::RegionNameTaken(region.id));
                continue;
            }
            let is_face = matches!(region.id.feature, Feature::Face(_));
            let is_bare = is_face && !self.assigned.contains_key(&region.id);
            let now = self.geometry(&region.parts);
            if now != Some(region.geometry) {
                let there = region.parts.iter().filter_map(|p| self.index.get(&p.mesh));
                let there: Vec<usize> = there.copied().collect();
                self.out.problems.push(if there.is_empty() {
                    Problem::RegionNotFound(region.id)
                } else {
                    Problem::RegionStale(region.id)
                });
                // A face without an assignment has no effect on the solid it is on.
                for i in there.into_iter().filter(|_| !is_bare) {
                    self.claims[i].is_stale = true;
                }
                continue;
            }
            if is_bare {
                let face = BareFace {
                    region: region.clone(),
                    on: BTreeSet::new(),
                };
                self.out.bare.insert(region.id, face);
                continue;
            }
            let area = self.area(&region.parts);
            let at = self.add(region.clone(), area);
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

    /// The regions of the scene itself, for what no solid of the map has. They keep all their parts, so
    /// that they are the regions of [`Scene3dData::regions`] with the same geometry.
    fn add_own_regions(&mut self) {
        for (id, meshes) in own_regions(self.scene) {
            let free = meshes.iter().filter(|i| self.claims[**i].has_free());
            let free: Vec<usize> = free.copied().collect();
            let Some(&first) = free.first() else {
                continue;
            };
            let part = |i: &usize| Part::from(self.scene.meshes[*i].id);
            let parts: Vec<Part> = meshes.iter().map(part).collect();
            let left: Vec<Part> = free
                .iter()
                .map(|i| {
                    let solids = self.claims[*i].solids.iter().zip(0..);
                    let left =
                        solids.filter_map(|(owner, t): (_, u32)| owner.is_none().then_some(t));
                    let left: Arc<[u32]> = left.collect();
                    Part {
                        triangles: (!left.is_empty()).then_some(left),
                        ..part(i)
                    }
                })
                .collect();
            let Some(geometry) = self.geometry(&parts) else {
                continue;
            };
            let area = self.area(&left);
            let region = Region {
                id,
                name: own_name(&self.scene.meshes[first]),
                parts,
                geometry,
            };
            let at = self.add(region, area);
            for i in free {
                self.claims[i].own = Some(at);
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
            let count = mesh.indices.len() / 3;
            if mesh.color[3] <= 0.0 || count == 0 {
                self.out.cover.push(Cover::Nothing);
                continue;
            }
            if let Some(own) = claims
                .own
                .filter(|_| claims.solids.is_empty() && claims.faces.is_empty())
            {
                self.out.cover.push(Cover::Whole(own));
                continue;
            }
            let owners: Vec<usize> = (0..count).filter_map(|t| claims.owner(t)).collect();
            let (pattern, regions) = numbered(&owners);
            if regions.len() < 2 {
                let one = regions.first().copied();
                (self.out.cover).push(one.map_or(Cover::Nothing, Cover::Whole));
                continue;
            }
            let key = BufferKey::of(mesh);
            let list = kept.entry(key).or_default();
            let known = |s: &Slices| s.pattern == pattern && s.vertices.strong_count() > 0;
            let at = if let Some(at) = list.iter().position(known) {
                at
            } else {
                let old = self.memory.slices.get_mut(&key);
                let old = old.and_then(|l| Some(l.swap_remove(l.iter().position(known)?)));
                list.push(old.unwrap_or_else(|| slice(mesh, pattern, regions.len())));
                list.len() - 1
            };
            let lists = list[at].lists.iter().cloned();
            self.out
                .cover
                .push(Cover::Split(regions.into_iter().zip(lists).collect()));
        }
        self.memory.slices = kept;
    }

    /// Finds what the faces without a material are on.
    fn look_under_faces(&mut self) {
        for face in self.out.bare.values_mut() {
            for part in &face.region.parts {
                let Some(&i) = self.index.get(&part.mesh) else {
                    continue;
                };
                let claims = &self.claims[i];
                match &part.triangles {
                    Some(some) => {
                        let owners = some.iter().filter_map(|t| claims.owner(*t as usize));
                        face.on.extend(owners);
                    }
                    None => {
                        let count = self.scene.meshes[i].indices.len() / 3;
                        face.on.extend((0..count).filter_map(|t| claims.owner(t)));
                    }
                }
            }
        }
    }

    fn check_interfaces(&mut self) {
        for interface in &self.map.interfaces {
            let mut sides = [false; 2];
            for (k, side) in interface.sides.iter().enumerate() {
                let whole = self.out.shape(side.region).map(|r| r.geometry);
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
            let there = interface.patch.as_ref().filter(|_| sides == [true; 2]);
            let places = there.and_then(|_| places(self.scene, &interface.sides));
            self.out.patches.push(places);
            self.out.interfaces.push(CheckedInterface {
                sides,
                patch: false,
            });
        }
        self.out.check_patches(self.map, self.scene);
    }
}

/// Numbers in place of regions, as they come first, and the region of each number.
fn numbered(owners: &[usize]) -> (Vec<u32>, Vec<usize>) {
    let mut regions = Vec::new();
    let mut numbers: HashMap<usize, u32> = HashMap::new();
    let mut last = None;
    let pattern = owners.iter().map(|owner| match last {
        Some((region, number)) if region == *owner => number,
        _ => {
            let number = *numbers.entry(*owner).or_insert_with(|| {
                regions.push(*owner);
                regions.len() as u32 - 1
            });
            last = Some((*owner, number));
            number
        }
    });
    (pattern.collect(), regions)
}

fn slice(mesh: &CpuMesh, pattern: Vec<u32>, count: usize) -> Slices {
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); count];
    for (triangle, number) in mesh.indices.as_chunks::<3>().0.iter().zip(&pattern) {
        if let Some(list) = lists.get_mut(*number as usize) {
            list.extend(triangle);
        }
    }
    Slices {
        pattern,
        vertices: Arc::downgrade(&mesh.vertices),
        lists: lists.into_iter().map(Into::into).collect(),
    }
}

/// The regions of each group that has any, by their places.
fn grouped(map: &MaterialMap, checked: &Checked) -> Vec<(Group, Vec<usize>)> {
    let materials = map
        .materials
        .iter()
        .map(|m| Group::Material(Arc::clone(&m.id)));
    let rest = [Group::Missing, Group::Conflicting, Group::Stale];
    let mut by: HashMap<Group, Vec<usize>> = HashMap::new();
    for (at, region) in checked.regions.iter().enumerate() {
        by.entry(checked.group(map, region)).or_default().push(at);
    }
    let groups = materials.chain(rest);
    groups
        .filter_map(|group| Some((group.clone(), by.remove(&group)?)))
        .collect()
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

    /// The places of the regions that a name is seen in: its own, or those of what a face without a
    /// material is on.
    pub(crate) fn seen_in(&self, id: RegionId) -> impl Iterator<Item = usize> {
        let on = self.bare.get(&id).into_iter().flat_map(|f| &f.on).copied();
        self.place(id).into_iter().chain(on)
    }

    /// A region by its name, also a face without a material.
    pub(crate) fn shape(&self, id: RegionId) -> Option<&Region> {
        let own = self.region(id).map(|r| &r.region);
        own.or_else(|| self.bare.get(&id).map(|f| &f.region))
    }

    /// The parts of a face without a material.
    pub(crate) fn bare_parts(&self, id: RegionId) -> Option<&[Part]> {
        self.bare.get(&id).map(|f| f.region.parts.as_slice())
    }

    /// Which patches are where their sides are, by the places of the interfaces.
    fn patches_there(&self, map: &MaterialMap, scene: &Scene3dData) -> Vec<bool> {
        let place = |i: usize| scene.meshes.get(i).map(|m| m.transform);
        let all = map.interfaces.iter().zip(&self.patches);
        all.map(|(interface, sides)| {
            let now = sides.and_then(|[a, b]| Some([place(a)?, place(b)?]));
            let patch = interface.patch.as_ref();
            patch.zip(now).is_some_and(|(p, now)| p.holds(&now))
        })
        .collect()
    }

    /// Looks again at what can change when meshes move, and tells whether anything did.
    pub(crate) fn is_moved(&self, map: &MaterialMap, scene: &Scene3dData) -> bool {
        let there = self.patches_there(map, scene);
        !self.interfaces.iter().map(|i| i.patch).eq(there)
    }

    /// Brings the patches up to date with where the meshes are.
    pub(crate) fn check_patches(&mut self, map: &MaterialMap, scene: &Scene3dData) {
        let there = self.patches_there(map, scene);
        self.problems
            .retain(|p| !matches!(p, Problem::PatchStale(_)));
        let all = self.interfaces.iter_mut().zip(&map.interfaces);
        for ((state, interface), there) in all.zip(there) {
            state.patch = there;
            if !there && interface.patch.is_some() && state.is_current() {
                self.problems.push(Problem::PatchStale(interface.id));
            }
        }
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

    /// The regions of each group that has any, by their places in [`Self::regions`]: the materials in the
    /// order of the map, then what has none.
    pub fn groups(&self) -> &[(Group, Vec<usize>)] {
        &self.groups
    }
}

/// The interface with a number, with its place.
pub(crate) fn interface_of(map: &MaterialMap, id: u64) -> Option<(usize, &Interface)> {
    map.interfaces.iter().enumerate().find(|(_, i)| i.id == id)
}
