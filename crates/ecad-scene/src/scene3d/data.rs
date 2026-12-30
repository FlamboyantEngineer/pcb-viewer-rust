//! The scene of a view: its meshes, their names and what follows from them. Nothing here needs a window.

use std::collections::{BTreeMap, HashMap};
use std::hash::{BuildHasher as _, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};

use ecad_field::V3;
use ecad_model::Board;
use ecad_model::layer::Side;
use pcb_scene3d::loaders::{ModelError, ModelLoader};
use pcb_scene3d::math::{Mat4, apply, mul};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{SceneOptions, build_scene};

use super::instance::join;
use super::{Buffers, SceneLayer, Surface, instance, picking};
use crate::ParseNameError;
use crate::assembly::AssemblyError;

/// Names a mesh of a scene. Filtering, progressive loading and building the same board again with
/// the same options and models keep it; its place in [`Scene3dData::meshes`] they do not.
///
/// As text it is the instance, the component or `b` for none, and the index: `3/b/0`. The feature `serde`
/// saves it so. A name in a file holds as long as the same boards and models are added under the same
/// numbers; nothing in it tells when they changed. Keep [`Scene3dData::instance_revision`] with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct MeshId {
    /// Which placement of a scene: 0, or the number given to [`Scene3dData::append`].
    pub instance: u32,
    /// The component in its own board, `None` for a mesh of the board or an added body.
    pub component: Option<usize>,
    /// Counts the meshes of the component, or of the board, from 0 in the order they were built.
    pub index: u32,
}

impl MeshId {
    // Sparse names in a saved scene can reach the last number with gaps below it.
    fn unused<T>(mut self, taken: &HashMap<Self, T>) -> Self {
        while taken.contains_key(&self) {
            self.index = self.index.wrapping_add(1);
        }
        self
    }
}

impl std::fmt::Display for MeshId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/", self.instance)?;
        match self.component {
            Some(component) => write!(f, "{component}")?,
            None => f.write_str("b")?,
        }
        write!(f, "/{}", self.index)
    }
}

impl std::str::FromStr for MeshId {
    type Err = ParseNameError;

    fn from_str(text: &str) -> Result<Self, ParseNameError> {
        let read = || {
            let (instance, rest) = text.split_once('/')?;
            let (component, index) = rest.split_once('/')?;
            Some(Self {
                instance: instance.parse().ok()?,
                component: match component {
                    "b" => None,
                    number => Some(number.parse().ok()?),
                },
                index: index.parse().ok()?,
            })
        };
        read().ok_or(ParseNameError)
    }
}

#[cfg(feature = "serde")]
crate::name::as_text!(MeshId);

/// One mesh ready for upload: interleaved position and normal, in its own frame.
#[derive(Debug, Clone)]
pub struct CpuMesh {
    /// Names the mesh within its scene.
    pub id: MeshId,
    /// The name it was built with, such as `copper_top`. Models have the names of their files.
    pub name: Arc<str>,
    /// The number of the pin that it is the lead or the contact of, when the loader of its model knew that
    /// ([`Mesh::pin`]). A click on it is then one on that pin: [`Hit::mesh`](super::Hit::mesh) names the mesh.
    pub pin: Option<Arc<str>>,
    /// `x y z nx ny nz` per vertex.
    pub vertices: Arc<[f32]>,
    /// Triangles.
    pub indices: Arc<[u32]>,
    /// sRGB colour, 0–1. With an alpha below 1 what is behind the mesh is seen through it.
    pub color: [f32; 4],
    /// Surface treatment of this board mesh. Components keep their original appearance.
    pub surface: Surface,
    /// Fraction of the reflection attributed to the conductor.
    pub metallic: f32,
    /// Base roughness used to spread reflected light.
    pub roughness: f32,
    /// Model to scene transform, column-major.
    pub transform: [f32; 16],
    /// Board component it belongs to.
    pub component: Option<usize>,
    /// The layer it is shown and hidden with. It tells what a mesh is ([`Self::is_model`]); its
    /// place in [`Scene3dData::meshes`] changes while models load.
    pub layer: SceneLayer,
    /// Another layer that must be shown too: the relief of the solder mask lies on copper.
    pub requires: Option<SceneLayer>,
    /// Scene-space bounds.
    pub bounds: ([f32; 3], [f32; 3]),
}

impl CpuMesh {
    /// Whether it is a body, of a component or of its own as those of [`Scene3dData::from_meshes`], and
    /// not a layer of a board. This goes by [`Self::layer`]: names, materials and [`Self::component`]
    /// say nothing about it.
    pub fn is_model(&self) -> bool {
        matches!(self.layer, SceneLayer::Models | SceneLayer::NotFitted)
    }

    /// Whether it has a pixel to be seen or to hide anything with.
    pub fn has_pixels(&self) -> bool {
        self.color[3] > 0.0
    }

    /// Its vertices and its triangles, to keep them and with them the addresses in its [`BufferKey`].
    pub(crate) fn buffers(&self) -> Buffers {
        (Arc::clone(&self.vertices), Arc::clone(&self.indices))
    }

    /// The [`SceneLayer::id`] of a board mesh; `None` for a component or another body.
    pub fn layer_id(&self) -> Option<&'static str> {
        (self.id.component.is_none() && !self.is_model()).then(|| self.layer.id())
    }

    /// The [`SceneLayer::id`] of the foil that must be shown too for this mesh to be shown.
    pub fn requires_layer(&self) -> Option<&'static str> {
        self.layer_id()?;
        self.requires.map(SceneLayer::id)
    }

    /// Where the vertices are, in the mesh's own frame and in the order samples are given.
    pub fn positions(&self) -> impl ExactSizeIterator<Item = [f32; 3]> {
        let vertices = self.vertices.as_chunks::<6>().0.iter();
        vertices.map(|&[x, y, z, ..]| [x, y, z])
    }

    /// The same places in the scene.
    pub fn scene_points(&self) -> impl ExactSizeIterator<Item = V3> {
        let m = self.transform.map(f64::from);
        self.positions().map(move |p| apply(&m, p.map(f64::from)))
    }

    /// The corners of a triangle given by its indices, in the mesh's own frame.
    #[doc(hidden)]
    pub fn corners(&self, indices: [u32; 3]) -> Option<[V3; 3]> {
        Some(picking::face(self, indices)?.map(|p| p.map(f64::from)))
    }

    /// The corners of triangle `i`, in the mesh's own frame.
    pub fn triangle(&self, i: usize) -> Option<[V3; 3]> {
        self.corners(*self.indices.as_chunks::<3>().0.get(i)?)
    }

    /// For each vertex the first one at the same place. The triangles of most models have vertices of
    /// their own, also where they touch.
    #[doc(hidden)]
    pub fn first_at_place(&self) -> Vec<u32> {
        let mut first = HashMap::new();
        let places = (0..).zip(self.positions());
        places
            .map(|(i, p)| *first.entry(place_key(p)).or_insert(i))
            .collect()
    }

    /// A mesh that only carries samples: it has a place and no appearance.
    #[doc(hidden)]
    pub fn plain(
        id: MeshId,
        name: &str,
        positions: &[[f32; 3]],
        indices: &[u32],
        transform: [f32; 16],
    ) -> Self {
        let mut bounds = EMPTY_BOX;
        let mut vertices = Vec::with_capacity(positions.len() * 6);
        for &p in positions {
            grow(&mut bounds, apply(&transform, p));
            vertices.extend_from_slice(&p);
            vertices.extend_from_slice(&[0.0, 0.0, 1.0]);
        }
        Self {
            id,
            name: name.into(),
            pin: None,
            vertices: vertices.into(),
            indices: indices.into(),
            color: [0.7, 0.7, 0.7, 1.0],
            surface: Surface::Model,
            metallic: 0.0,
            roughness: 0.5,
            transform,
            component: None,
            layer: SceneLayer::Board,
            requires: None,
            bounds,
        }
    }

    pub(super) fn prepare(m: &Mesh, materials: &[pcb_scene3d::Material], model: bool) -> Self {
        let mut vertices = Vec::with_capacity(m.positions.len() * 6);
        for (p, n) in m.positions.iter().zip(&m.normals) {
            vertices.extend_from_slice(p);
            vertices.extend_from_slice(n);
        }
        let material = materials.get(m.material);
        let is_body = model || matches!(m.layer, SceneLayer::Models | SceneLayer::NotFitted);
        let surface = if is_body {
            Surface::Model
        } else {
            material.map_or(Surface::Model, |m| Surface::from_name(&m.name))
        };
        Self {
            id: MeshId::default(),
            name: Arc::from(m.name.as_str()),
            pin: m.pin.as_deref().map(Arc::from),
            surface,
            metallic: material.map_or(0.0, |m| m.metallic),
            roughness: material.map_or(0.5, |m| m.roughness),
            vertices: vertices.into(),
            indices: Arc::from(m.indices.as_slice()),
            color: material.map_or([0.7, 0.7, 0.7, 1.0], pcb_scene3d::Material::to_srgb),
            transform: m32(&pcb_scene3d::math::IDENTITY),
            component: None,
            layer: if model { SceneLayer::Models } else { m.layer },
            requires: if model { None } else { m.requires },
            bounds: EMPTY_BOX,
        }
    }
}

/// The same for two places that are one, as -0 and 0 are.
pub fn place_key(p: [f32; 3]) -> [u32; 3] {
    p.map(|v| (v + 0.0).to_bits())
}

/// A 3D scene snapshot. Clones share immutable vertex and index buffers.
#[derive(Debug, Clone, Default)]
pub struct Scene3dData {
    /// Meshes. To leave some out use [`Self::filtered`], which brings [`Self::components`] along.
    pub meshes: Vec<CpuMesh>,
    /// Scene bounds.
    pub bounds: ([f32; 3], [f32; 3]),
    /// Board point at the scene origin, millimetres. That of an added board is in [`Self::instance_board`].
    pub origin: [f32; 2],
    /// Board thickness, millimetres.
    pub thickness: f32,
    /// Scene bounds of each component.
    pub components: HashMap<usize, ([f32; 3], [f32; 3])>,
    /// Models that could not be loaded, by path or name.
    pub missing_models: Vec<String>,
    /// Why each of them could not.
    pub(super) reasons: HashMap<String, ModelError>,
    /// The side each component is mounted on.
    pub(super) sides: HashMap<usize, Side>,
    pub(super) generation: u64,
    pub(super) revision: u64,
    /// The revision that the scene's own board had before others were added.
    pub(super) own_revision: Option<u64>,
    /// The scenes that were added, by their number.
    pub(super) instances: BTreeMap<u32, instance::Instance>,
    /// Names where the instances are.
    pub(super) arrangement: u64,
    /// Where each mesh was in the list when it was first asked for.
    pub(super) index: OnceLock<HashMap<MeshId, usize>>,
    /// What it was before meshes were left out.
    pub(super) whole: Option<instance::Whole>,
}

#[doc(hidden)]
pub fn normal_matrix(m: &[f32; 16]) -> [f32; 9] {
    let (matrix, _) = pcb_scene3d::math::normal_transform(&m.map(f64::from));
    matrix.map(|v| v as f32)
}

#[doc(hidden)]
pub fn m32(m: &Mat4) -> [f32; 16] {
    m.map(|v| v as f32)
}

#[doc(hidden)]
pub fn grow(b: &mut ([f32; 3], [f32; 3]), p: [f32; 3]) {
    for i in 0..3 {
        b.0[i] = b.0[i].min(p[i]);
        b.1[i] = b.1[i].max(p[i]);
    }
}

#[doc(hidden)]
pub const EMPTY_BOX: ([f32; 3], [f32; 3]) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);

/// The next number of a scene. Revisions are saved with what was made for them, so each process begins
/// somewhere else: two of them do not give one number to two scenes. All stay below 2^53, up to which
/// every number is exact in JavaScript. The web always begins at the same place.
static GENERATION: LazyLock<AtomicU64> = LazyLock::new(|| {
    let random = RandomState::new().hash_one(0_u8);
    AtomicU64::new((random >> 12) + 1)
});

pub fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// Keeps [`next_generation`] from giving a number that a restored scene has.
pub(super) fn seen_revision(revision: u64) {
    // Those of a host can be anything. Past the largest ones there would be none left.
    if revision < 1 << 53 {
        GENERATION.fetch_max(revision + 1, Ordering::Relaxed);
    }
}

impl Scene3dData {
    /// Another number after each change of its meshes or their places.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns a scene with only the requested meshes and a fresh GPU generation.
    /// The scene frame stays stable when layers change. Only retained meshes
    /// contribute to component picking, including partially hidden components.
    #[must_use]
    pub fn filtered(&self, mut keep: impl FnMut(&CpuMesh) -> bool) -> Self {
        let mut result = Self {
            bounds: self.bounds,
            origin: self.origin,
            thickness: self.thickness,
            generation: next_generation(),
            revision: self.revision,
            own_revision: self.own_revision,
            instances: self.instances.clone(),
            arrangement: self.arrangement,
            missing_models: self.missing_models.clone(),
            reasons: self.reasons.clone(),
            sides: self.sides.clone(),
            ..Self::default()
        };
        for mesh in &self.meshes {
            if !keep(mesh) {
                continue;
            }
            if let Some(id) = mesh.component {
                let bounds = result.components.entry(id).or_insert(EMPTY_BOX);
                join(bounds, &mesh.bounds);
            }
            result.meshes.push(mesh.clone());
        }
        let is_less = self.whole.is_some() || result.meshes.len() < self.meshes.len();
        result.whole = is_less.then(|| self.whole());
        result
    }

    /// Builds the scene for `board` and loads component models through `loader`, once per
    /// distinct model.
    pub fn build(board: &Board, options: &SceneOptions, loader: &mut dyn ModelLoader) -> Self {
        let scene = build_scene(board, options);
        Self::from_scene(&scene, board, loader)
    }

    #[doc(hidden)]
    pub fn push(
        &mut self,
        m: &Mesh,
        materials: &[pcb_scene3d::Material],
        transform: [f32; 16],
        component: Option<usize>,
    ) {
        if m.is_empty() {
            return;
        }
        let mesh = CpuMesh::prepare(m, materials, component.is_some());
        let id = self.next_id(component);
        self.place(mesh, transform, component, id);
    }

    /// The name of the next mesh of a component of the scene's own board, or of that board. The meshes of
    /// each are pushed together.
    pub(super) fn next_id(&self, component: Option<usize>) -> MeshId {
        // Filtering can leave gaps in the indices. Continue from the last
        // retained mesh without recounting the component for every placement.
        let last = self
            .meshes
            .last()
            .filter(|m| m.component == component && m.id.instance == 0);
        let id = MeshId {
            instance: 0,
            component,
            index: last.map_or(0, |m| m.id.index.wrapping_add(1)),
        };
        // A restored scene need not list its meshes in index order.
        id.unused(self.mesh_indices())
    }

    pub(super) fn place(
        &mut self,
        mut mesh: CpuMesh,
        transform: [f32; 16],
        component: Option<usize>,
        id: MeshId,
    ) {
        let b = instance::exact(&mesh, &transform);
        join(&mut self.bounds, &b);
        if let Some(c) = component {
            join(self.components.entry(c).or_insert(EMPTY_BOX), &b);
        }
        mesh.transform = transform;
        mesh.component = component;
        mesh.bounds = b;
        mesh.id = id;
        if let Some(index) = self.index.get_mut() {
            index.entry(id).or_insert(self.meshes.len());
        }
        self.meshes.push(mesh);
    }

    /// Which geometry this is. Data computed for it names it, and is refused by another
    /// (a `FieldLayer`). Filtering and loading more components keep it.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Gives the geometry a revision of the host's own, such as one of the document and its
    /// variant, so that data stays valid when the same scene is built again.
    #[must_use]
    pub fn with_revision(mut self, revision: u64) -> Self {
        self.revision = revision;
        self
    }

    /// The mesh with a name.
    pub fn mesh(&self, id: MeshId) -> Option<&CpuMesh> {
        self.meshes.get(self.mesh_index(id)?)
    }

    fn mesh_indices(&self) -> &HashMap<MeshId, usize> {
        self.index.get_or_init(|| {
            let ids = self.meshes.iter().enumerate();
            // Of two with one name the first.
            ids.rev().map(|(i, m)| (m.id, i)).collect()
        })
    }

    /// The place of a mesh in [`Self::meshes`].
    pub fn mesh_index(&self, id: MeshId) -> Option<usize> {
        let index = self.mesh_indices();
        let is_it = |i: &usize| self.meshes.get(*i).is_some_and(|m| m.id == id);
        // The list is public and may have changed since.
        let known = index.get(&id).copied().filter(is_it);
        known.or_else(|| self.meshes.iter().position(|m| m.id == id))
    }

    /// Adds `other` again at another place, for an assembly of boards. Its meshes get `instance`
    /// in their [`MeshId`], and its components are numbered from `first_component` on, for
    /// selecting and picking. The scene gets a new revision. Load all components before. The instance
    /// can be moved with [`Self::set_instance_pose`]; the meshes that the scene had before are instance
    /// 0 and stay in place, so start from an empty scene to move every board.
    ///
    /// # Errors
    /// [`AssemblyError::InstanceTaken`] when the number is 0 or has an instance already.
    /// [`AssemblyError::Range`] when the component numbers do not fit.
    pub fn append(
        &mut self,
        other: &Self,
        placement: &ecad_field::Transform,
        instance: u32,
        first_component: usize,
    ) -> Result<(), AssemblyError> {
        // Of meshes that a host put into the list itself nothing else tells the number.
        let is_taken = self.meshes.iter().any(|m| m.id.instance == instance);
        self.add(other, placement, instance, first_component, is_taken)
            .map(|_| self.added())
    }

    /// The new names of a scene to which others were added.
    fn added(&mut self) {
        self.bounds_changed();
        self.generation = next_generation();
        self.revision = next_generation();
    }

    /// [`Self::append`] without [`Self::added`]. Returns the last component number added.
    fn add(
        &mut self,
        other: &Self,
        placement: &ecad_field::Transform,
        instance: u32,
        first_component: usize,
        is_taken: bool,
    ) -> Result<Option<usize>, AssemblyError> {
        if instance == 0 || is_taken || self.instances.contains_key(&instance) {
            return Err(AssemblyError::InstanceTaken);
        }
        // Check the whole range before changing the scene. A hand-built mesh
        // need not appear in the component boxes.
        let numbers = other.meshes.iter().filter_map(|m| m.component);
        let last = numbers
            .chain(other.sides.keys().copied())
            .chain(other.components.keys().copied())
            .max()
            .map(|n| first_component.checked_add(n).ok_or(AssemblyError::Range))
            .transpose()?;
        if self.meshes.is_empty() && !other.meshes.is_empty() {
            self.bounds = EMPTY_BOX;
        } else if self.own_revision.is_none() {
            self.own_revision = Some(self.revision);
        }
        let mut parts = HashMap::new();
        // The meshes of a scene that was put together itself can have the same names in several of its
        // instances. They are counted on, so that each name stays the name of one mesh.
        let mut counts: HashMap<Option<usize>, u32> = HashMap::new();
        for mesh in &other.meshes {
            let mut id = MeshId {
                instance,
                ..mesh.id
            };
            let next = counts.entry(id.component).or_default();
            if parts.contains_key(&id) {
                id.index = *next;
                id = id.unused(&parts);
            }
            *next = (*next).max(id.index.wrapping_add(1));
            let coats = other.coats(mesh);
            parts.insert(id, instance::Part::new(mesh.transform, mesh.bounds, coats));
            let world = mul(placement.matrix(), &mesh.transform.map(f64::from));
            let component = mesh.component.map(|c| c + first_component);
            self.place(mesh.clone(), m32(&world), component, id);
        }
        let sides = (other.sides.iter()).map(|(c, side)| (c + first_component, *side));
        let sides: HashMap<usize, Side> = sides.collect();
        for (component, side) in &sides {
            let seen = instance::seen_side(*side, placement);
            self.sides.insert(*component, seen);
        }
        let added = instance::Instance {
            placement: *placement,
            pose: crate::assembly::Pose::from_transform(placement),
            pivot: [0.0; 3],
            settled: None,
            // One made by hand has none yet.
            revision: if other.revision == 0 {
                next_generation()
            } else {
                other.revision
            },
            parts: Arc::new(parts),
            sides: Arc::new(sides),
            bounds: other.bounds,
            origin: other.origin,
            thickness: other.thickness,
        };
        for name in &other.missing_models {
            if self.missing_models.contains(name) {
                continue;
            }
            self.missing_models.push(name.clone());
            let reason = other.missing_reason(name);
            self.reasons.extend(reason.map(|r| (name.clone(), r)));
        }
        self.arrangement = (self.arrangement).wrapping_add(added.place_number(instance));
        self.instances.insert(instance, added);
        Ok(last)
    }

    /// An assembly of scenes at their places, each with its instance number as in [`Self::append`]. The
    /// components are numbered on from scene to scene, so no two of the assembly have one number;
    /// [`CpuMesh::id`] has the number in its own board.
    ///
    /// # Errors
    /// As [`Self::append`].
    pub fn assembled<'a>(
        parts: impl IntoIterator<Item = (u32, &'a Self, ecad_field::Transform)>,
    ) -> Result<Self, AssemblyError> {
        let mut scene = Self::default();
        let mut first = Some(0);
        for (instance, part, placement) in parts {
            let offset = first.ok_or(AssemblyError::Range)?;
            if let Some(last) = scene.add(part, &placement, instance, offset, false)? {
                first = last.checked_add(1);
            }
        }
        scene.added();
        Ok(scene)
    }

    /// Converts a scene point to board millimetres (X, Y) and height above the board
    /// midplane (Z), for the scene's own board, instance 0. [`Self::to_board_of`] does so for any board.
    pub fn to_board(&self, p: [f32; 3]) -> [f32; 3] {
        [p[0] + self.origin[0], p[1] + self.origin[1], p[2]]
    }

    /// Converts board millimetres and height above the midplane to a scene point, for the scene's own
    /// board, instance 0. [`Self::from_board_of`] does so for any board.
    pub fn from_board(&self, p: [f32; 3]) -> [f32; 3] {
        [p[0] - self.origin[0], p[1] - self.origin[1], p[2]]
    }

    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.meshes.iter().map(|m| m.indices.len() / 3).sum()
    }

    /// Number of triangles of the component models and other bodies, without the board.
    /// [`triangles_text`] writes it for a person.
    pub fn model_triangle_count(&self) -> usize {
        let models = self.meshes.iter().filter(|m| m.is_model());
        models.map(|m| m.indices.len() / 3).sum()
    }

    /// The side of the scene that a component is mounted on, as its instance is placed. `None` for one that
    /// is not there.
    pub fn mounted_side(&self, component: usize) -> Option<Side> {
        self.sides.get(&component).copied()
    }

    /// Why a model in [`Self::missing_models`] could not be loaded.
    pub fn missing_reason(&self, name: &str) -> Option<ModelError> {
        self.reasons.get(name).copied()
    }
}

/// A number of triangles for a person, with its thousands grouped: `1,234 triangles`.
pub fn triangles_text(count: usize) -> String {
    let digits = count.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text + if count == 1 {
        " triangle"
    } else {
        " triangles"
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::scene3d::MemoryModels;
    use ecad_model::board::ModelSet;
    use ecad_model::board::ModelSource;
    use pcb_scene3d::math::normalize;

    pub(in crate::scene3d) fn mesh(component: Option<usize>, x: f32) -> CpuMesh {
        let transform = m32(&pcb_scene3d::math::IDENTITY);
        CpuMesh {
            component,
            layer: component.map_or(SceneLayer::Board, |_| SceneLayer::Models),
            bounds: ([x, 0.0, 0.0], [x + 1.0, 1.0, 1.0]),
            color: [0.2, 0.8, 0.1, 1.0],
            // Empty lists are one allocation, so all of these have the same buffers.
            vertices: Arc::default(),
            indices: Arc::default(),
            ..CpuMesh::plain(MeshId::default(), "", &[], &[], transform)
        }
    }

    #[test]
    fn each_filter_refreshes_gpu_identity_and_component_hit_boxes() {
        let scene = Scene3dData {
            generation: next_generation(),
            meshes: vec![
                mesh(Some(1), 1.0),
                mesh(Some(1), 3.0),
                mesh(Some(2), 8.0),
                mesh(None, 0.0),
            ],
            bounds: ([0.0; 3], [12.0; 3]),
            ..Default::default()
        };
        let all = scene.filtered(|_| true);
        let partial = scene.filtered(|m| m.bounds.0[0] < 2.0);
        assert_ne!(scene.generation, all.generation);
        assert_ne!(partial.generation, all.generation);
        assert_eq!(partial.bounds, scene.bounds);
        assert_eq!(partial.meshes.len(), 2);
        assert_eq!(partial.components.len(), 1);
        assert_eq!(partial.components[&1], scene.meshes[0].bounds);
        assert!((all.components[&1].1[0] - 4.0).abs() < f32::EPSILON);
        assert!(scene.filtered(|_| false).components.is_empty());
    }

    /// PV-V3D-2.3
    #[test]
    fn a_mesh_without_points_changes_no_box() {
        let transform = m32(&pcb_scene3d::math::IDENTITY);
        let triangle = [[0.0; 3], [2.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let solid = CpuMesh::plain(MeshId::default(), "a", &triangle, &[0, 1, 2], transform);
        let bare = CpuMesh::plain(MeshId::default(), "b", &[], &[], transform);
        let mut data = Scene3dData {
            bounds: EMPTY_BOX,
            ..Scene3dData::default()
        };
        for mesh in [solid, bare] {
            let id = data.next_id(Some(3));
            data.place(mesh, transform, Some(3), id);
        }
        let around = ([0.0; 3], [2.0, 1.0, 0.0]);
        assert_eq!((data.bounds, data.components[&3]), (around, around));
        assert_eq!(data.filtered(|_| true).components[&3], around);
    }

    pub(in crate::scene3d) fn cube(layer: SceneLayer, surface: Surface, x: f32) -> CpuMesh {
        CpuMesh {
            surface,
            layer,
            bounds: ([x, -1.0, -1.0], [x + 2.0, 1.0, 1.0]),
            color: [1.0; 4],
            transform: [0.0; 16],
            ..mesh(None, x)
        }
    }

    /// PV-V3D-2.15
    #[test]
    fn a_filtered_component_keeps_its_mesh_numbers_when_more_are_added() {
        let mut data = Scene3dData::default();
        for component in [None, Some(3), Some(3), Some(3)] {
            let mut m = mesh(component, 0.0);
            m.id = data.next_id(component);
            data.meshes.push(m);
        }
        assert_eq!(
            data.meshes.iter().map(|m| m.id.index).collect::<Vec<_>>(),
            [0, 0, 1, 2]
        );
        let kept = data.filtered(|m| m.id.index != 0);
        assert_eq!(kept.next_id(Some(3)).index, 3);
        assert_eq!(kept.next_id(Some(4)).index, 0);
    }

    /// PV-V3D-2.15, PV-V3D-2.17
    #[test]
    fn restored_mesh_numbers_can_reach_the_limit_with_gaps() {
        let mut data = Scene3dData::default();
        for index in [0, 2, u32::MAX] {
            let mut m = mesh(None, 0.0);
            m.id.index = index;
            data.meshes.push(m);
        }
        let mut snapshot = data.snapshot().unwrap();
        let mut data = snapshot.clone().restore().unwrap();
        for expected in [1, 3] {
            let id = data.next_id(None);
            assert_eq!(id.index, expected);
            data.place(mesh(None, 0.0), m32(&pcb_scene3d::math::IDENTITY), None, id);
        }
        snapshot.meshes.swap(0, 2);
        snapshot.meshes[1].id.index = 1;
        assert_eq!(snapshot.restore().unwrap().next_id(None).index, 2);
        let parts = [1, 2].map(|n| (n, &data, ecad_field::Transform::IDENTITY));
        let both = Scene3dData::assembled(parts).unwrap();
        let mut scene = Scene3dData::default();
        scene
            .append(&both, &ecad_field::Transform::IDENTITY, 3, 0)
            .unwrap();
        assert_eq!(scene.meshes.len(), 10);
        for (at, m) in scene.meshes.iter().enumerate() {
            assert_eq!(scene.mesh_index(m.id), Some(at));
        }
    }

    /// PV-V3D-2.17
    #[test]
    fn overflowing_a_component_number_leaves_the_assembly_unchanged() {
        let place = ecad_field::Transform::IDENTITY;
        let mut part = Scene3dData::default();
        part.meshes.push(mesh(Some(usize::MAX), 0.0));
        let mut scene = Scene3dData::default();
        assert_eq!(scene.append(&part, &place, 1, 1), Err(AssemblyError::Range));
        assert!(scene.meshes.is_empty());
        assert_eq!(scene.append(&part, &place, 1, 0), Ok(()));
        let parts = [1, 2].map(|n| (n, &part, place));
        assert_eq!(
            Scene3dData::assembled(parts).err(),
            Some(AssemblyError::Range)
        );
    }

    #[test]
    fn a_mesh_is_found_by_its_name_also_after_the_list_was_edited() {
        let mut data = Scene3dData::default();
        for i in 0..4 {
            let mut mesh = cube(SceneLayer::Board, Surface::Model, 0.0);
            mesh.id.index = i;
            data.meshes.push(mesh);
        }
        let place = |data: &Scene3dData, index| {
            let id = MeshId {
                index,
                ..MeshId::default()
            };
            assert!(data.mesh(id).is_none_or(|m| m.id == id));
            data.mesh_index(id)
        };
        assert_eq!([0, 3, 9].map(|i| place(&data, i)), [Some(0), Some(3), None]);
        data.meshes.swap(0, 3);
        data.meshes.remove(1);
        let mut late = cube(SceneLayer::Board, Surface::Model, 0.0);
        late.id.index = 9;
        data.meshes.push(late);
        let now = [0, 1, 2, 3, 9].map(|i| place(&data, i));
        assert_eq!(now, [Some(2), None, Some(1), Some(0), Some(3)]);
    }

    #[test]
    fn embedded_models_keep_their_mesh_and_component_frame() {
        use ecad_model::board::{Component, Model3d};
        use ecad_model::geometry::{Contour, Point, Point3, mm};
        use ecad_model::layer::Side;
        let mut board = Board {
            outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
            ..Default::default()
        };
        for (x, width, side) in [
            (5.0, 1, Side::Top),
            (15.0, 3, Side::Bottom),
            (10.0, 1, Side::Top),
        ] {
            // Equal names and byte lengths do not imply the same embedded model.
            let data = format!(
                "solid test\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {width} 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid test\n"
            );
            // The bottom part's frame is Rz(rotation)·Rx(180); a half turn of the model about
            // its Z axis and a mirrored offset keep the placement the world checks below pin.
            let bottom = side == Side::Bottom;
            let model = Model3d {
                source: ModelSource::Embedded {
                    name: "part.stl".into(),
                    data: data.into_bytes().into(),
                },
                offset: Point3 {
                    x: if bottom { mm(-0.5) } else { mm(0.5) },
                    y: 0,
                    z: 0,
                },
                rotation: [0.0, 0.0, if bottom { 180.0 } else { 0.0 }],
                scale: [2.0, 1.0, 1.0],
                ..Model3d::from_path("part.stl")
            };
            board.components.push(Component {
                position: Point::from_mm(x, 5.0),
                rotation: 90.0,
                side,
                models: vec![model],
                ..Default::default()
            });
        }
        let data = Scene3dData::build(
            &board,
            &SceneOptions::default(),
            &mut MemoryModels::default(),
        );
        assert_eq!(data.missing_models, Vec::<String>::new());
        for (id, x, y_min, y_max) in [
            (0, -5.0, 0.5, 2.5),
            (1, 5.0, -6.5, -0.5),
            (2, 0.0, 0.5, 2.5),
        ] {
            let (min, max) = data.components[&id];
            assert!((max[0] - x).abs() < 1e-5);
            assert!((min[1] - y_min).abs() < 1e-5);
            assert!((max[1] - y_max).abs() < 1e-5);
        }
    }

    fn shown_color(model: ecad_model::board::Model3d, loader: &mut MemoryModels) -> [f32; 4] {
        let mut board = Board::default();
        board.components.push(ecad_model::board::Component {
            models: vec![model],
            ..Default::default()
        });
        let data = Scene3dData::build(&board, &SceneOptions::default(), loader);
        data.meshes
            .iter()
            .find(|m| m.component == Some(0))
            .unwrap()
            .color
    }

    #[test]
    fn a_model_shows_the_colour_its_file_writes() {
        // VRML colours are display (sRGB) values; the loader linearises them and the viewer
        // converts back, so the shaded colour is the file's own (S3-4).
        let vrml = b"#VRML V2.0 utf8
            Shape { appearance Appearance { material Material { diffuseColor 0.2 0.4 0.6 } }
              geometry IndexedFaceSet { coord Coordinate { point [0 0 0, 1 0 0, 0 1 0] }
                coordIndex [0,1,2,-1] } }";
        let mut loader = MemoryModels {
            files: HashMap::from([("m.wrl".into(), Arc::new(vrml.to_vec()))]),
        };
        let color = shown_color(ecad_model::board::Model3d::from_path("m.wrl"), &mut loader);
        for (got, want) in color.iter().zip([0.2, 0.4, 0.6, 1.0]) {
            assert!((got - want).abs() < 1e-5, "{color:?}");
        }
    }

    /// PV-SCN-4.5: the view shows the models for rendering or, on request, those for analysis.
    #[test]
    fn a_board_shows_its_models_for_rendering_or_for_analysis() {
        let vrml = |x: u8| {
            let text = format!(
                "#VRML V2.0 utf8
                Shape {{ geometry IndexedFaceSet {{ coord Coordinate {{ point [0 0 0, {x} 0 0, 0 1 0] }}
                    coordIndex [0,1,2,-1] }} }}"
            );
            Arc::new(text.into_bytes())
        };
        let mut loader = MemoryModels {
            files: HashMap::from([("a.wrl".into(), vrml(1)), ("b.wrl".into(), vrml(3))]),
        };
        let model = |path| vec![ecad_model::board::Model3d::from_path(path)];
        let mut board = Board::default();
        board.components.push(ecad_model::board::Component {
            models: model("a.wrl"),
            analysis_models: model("b.wrl"),
            ..Default::default()
        });
        let mut width = |models| {
            let options = SceneOptions {
                models,
                ..SceneOptions::default()
            };
            let (min, max) = Scene3dData::build(&board, &options, &mut loader).components[&0];
            max[0] - min[0]
        };
        // VRML units are 0.1 inch.
        assert!((width(ModelSet::Rendering) - 2.54).abs() < 1e-4);
        assert!((width(ModelSet::Analysis) - 7.62).abs() < 1e-4);
    }

    #[test]
    fn normals_follow_the_inverse_transpose_under_non_uniform_scale() {
        // S3-14: scale (2, 1, 1) turns the normal (1, 1, 0)/√2 into (1, 2, 0)/√5.
        let model = m32(&mul(
            &pcb_scene3d::math::rotate_z(30.0),
            &pcb_scene3d::math::scale(2.0, 1.0, 1.0),
        ));
        let n = normal_matrix(&model);
        let v = [1.0f32, 1.0, 0.0];
        let t = [0, 1, 2].map(|r| n[r] * v[0] + n[3 + r] * v[1] + n[6 + r] * v[2]);
        let t = normalize(t);
        let (s, c) = 30f32.to_radians().sin_cos();
        let want = normalize([c - 2.0 * s, s + 2.0 * c, 0.0]);
        for k in 0..3 {
            assert!((t[k] - want[k]).abs() < 1e-5, "{t:?} {want:?}");
        }
        // A rigid placement keeps its own rotation.
        let rigid = m32(&pcb_scene3d::math::rotate_x(180.0));
        let n = normal_matrix(&rigid);
        assert!((n[4] + 1.0).abs() < 1e-6 && (n[8] + 1.0).abs() < 1e-6);
    }

    #[test]
    fn model_opacity_multiplies_into_the_shown_alpha() {
        // S3-12: a loaded model with `opacity 0.5` is drawn at half alpha.
        let stl = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
        let mut loader = MemoryModels {
            files: HashMap::from([("m.stl".into(), Arc::new(stl.to_vec()))]),
        };
        let model = ecad_model::board::Model3d {
            opacity: 0.5,
            ..ecad_model::board::Model3d::from_path("m.stl")
        };
        let color = shown_color(model, &mut loader);
        assert!((color[3] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn generated_body_opacity_is_applied_once() {
        use ecad_model::board::{Model3d, ModelFormat};
        use ecad_model::geometry::{Color, Contour, Point, mm};
        let model = Model3d {
            source: ModelSource::Extruded {
                outline: Contour::rect(Point::ZERO, Point::from_mm(2.0, 1.0)),
                height: mm(1.0),
                standoff: 0,
                color: Some(Color::rgba(10, 20, 30, 102)),
            },
            format: ModelFormat::Extruded,
            opacity: 0.5,
            ..Model3d::from_path("")
        };
        let color = shown_color(model, &mut MemoryModels::default());
        assert!((color[3] - 0.2).abs() < 1e-6);
    }
}
