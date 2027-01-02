//! Incremental model loading shares immutable geometry across placements and updates.

use super::{CpuMesh, PreparedModel, Scene3dData, Surface, m32, next_generation};
use ecad_model::Board;
use ecad_model::board::Model3d;
use pcb_scene3d::SceneLayer;
use pcb_scene3d::loaders::{ModelError, ModelKey, ModelLoader};
use pcb_scene3d::math::{IDENTITY, mul};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{ComponentNode, Material, Scene};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// The scene so far, how many components are complete, and of how many.
pub type Snapshot = (Arc<Scene3dData>, usize, usize);

/// A model's meshes, or why there are none.
type Decoded = Result<PreparedModel, ModelError>;

/// What a placement costs beside its vertices, counted in vertices.
const PLACEMENT: usize = 200;

#[doc(hidden)]
pub struct Progress {
    data: Arc<Scene3dData>,
    next: Option<usize>,
    // Resolve borrowed model identities to slots once. An owned cursor can
    // outlive the call without retaining a second copy of embedded file data.
    slots: Vec<Vec<Option<usize>>>,
    cache: Vec<Option<Decoded>>,
    shapes: Shapes,
}

/// The bodies made for components, by their vertices and triangles. Parts of one size have the same box, and share its
/// buffers as placements of a model do: thousands of them are then drawn at once.
#[derive(Default)]
struct Shapes(HashSet<Shape>);

/// Keep the buffers themselves as the key. Bitwise comparison preserves signed zero and NaN payloads.
struct Shape {
    vertices: Arc<[f32]>,
    indices: Arc<[u32]>,
}

impl Shape {
    fn bits(&self) -> impl Iterator<Item = u32> {
        self.vertices.iter().map(|v| v.to_bits())
    }
}

impl PartialEq for Shape {
    fn eq(&self, other: &Self) -> bool {
        self.indices == other.indices && self.bits().eq(other.bits())
    }
}

impl Eq for Shape {}

impl Hash for Shape {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.indices.hash(state);
        self.vertices.len().hash(state);
        for bits in self.bits() {
            bits.hash(state);
        }
    }
}

impl Shapes {
    fn share(&mut self, mesh: &mut CpuMesh) {
        let (vertices, indices) = mesh.buffers();
        let shape = Shape { vertices, indices };
        if let Some(known) = self.0.get(&shape) {
            mesh.vertices = Arc::clone(&known.vertices);
            mesh.indices = Arc::clone(&known.indices);
        } else {
            self.0.insert(shape);
        }
    }
}

#[doc(hidden)]
impl Progress {
    pub fn new(data: Arc<Scene3dData>, scene: &Scene, board: &Board) -> Self {
        let mut ids = HashMap::new();
        let slots = scene
            .components
            .iter()
            .map(|c| {
                let comp = &board.components[c.component];
                c.models
                    .iter()
                    .map(|node| {
                        let key = ModelKey::new(&comp.models_of(scene.model_set)[node.model])?;
                        let next = ids.len();
                        Some(*ids.entry(key).or_insert(next))
                    })
                    .collect()
            })
            .collect();
        Self {
            data,
            next: Some(0),
            slots,
            cache: vec![None; ids.len()],
            shapes: Shapes::default(),
        }
    }

    /// Adds components that cost as much as `limit` vertices do. That is the same on every machine, and needs no
    /// clock, which the web does not give a library. The step also ends before a model that has to be
    /// decoded, unless that is its first.
    pub fn advance(
        &mut self,
        scene: &Scene,
        board: &Board,
        decode: &mut dyn FnMut(&Model3d) -> Decoded,
        limit: usize,
    ) -> Option<Snapshot> {
        let start = self.next?;
        let mut done = start;
        let total = scene.components.len();
        let data = Arc::make_mut(&mut self.data);
        let before = data.meshes.len();
        let mut work = 0;
        while done < total && work < limit {
            let slots = &self.slots[done];
            if done > start && slots.iter().flatten().any(|&i| self.cache[i].is_none()) {
                break;
            }
            let first = data.meshes.len();
            data.add_component(
                scene,
                board,
                &scene.components[done],
                decode,
                slots,
                (&mut self.cache, &mut self.shapes),
            );
            let added = data.meshes.iter().skip(first);
            work += PLACEMENT + added.map(|m| m.positions().len()).sum::<usize>();
            done += 1;
        }
        if data.meshes.len() != before {
            data.generation = next_generation();
        }
        self.next = (done < total).then_some(done);
        Some((Arc::clone(&self.data), done, total))
    }
}

impl Scene3dData {
    /// Convert only the nonempty board meshes, retaining scene order. This
    /// performs no file resolution or model loading. A view can display this
    /// snapshot immediately while a [`ModelStream`](super::ModelStream) loads the models.
    pub fn board_only(scene: &Scene) -> Self {
        let mut data = Self {
            origin: [
                (scene.origin.x as f64 / 1e6) as f32,
                (scene.origin.y as f64 / 1e6) as f32,
            ],
            thickness: scene.thickness as f32,
            bounds: super::EMPTY_BOX,
            generation: next_generation(),
            revision: next_generation(),
            ..Self::default()
        };
        for m in &scene.meshes {
            data.push(m, &scene.materials, m32(&IDENTITY), None);
        }
        data
    }

    /// A scene of bodies that are no board, such as an enclosure, each with its material. All of them are
    /// models ([`super::CpuMesh::is_model`]) with a plain surface, whatever the names of the meshes and
    /// materials are. The number a mesh has for its material does not matter.
    pub fn from_meshes(bodies: impl IntoIterator<Item = (Mesh, Material)>) -> Self {
        let mut scene = Scene::default();
        for (mut mesh, material) in bodies {
            mesh.material = scene.materials.len();
            scene.materials.push(material);
            scene.meshes.push(mesh);
        }
        let mut data = Self::board_only(&scene);
        for mesh in &mut data.meshes {
            mesh.surface = Surface::Model;
            mesh.layer = SceneLayer::Models;
            mesh.requires = None;
        }
        data
    }

    /// A scene of one model that is on no board, such as a part to be shown by itself or an enclosure. A mesh
    /// whose material the model does not have is as gray as it is on a board. Otherwise as
    /// [`Self::from_meshes`].
    pub fn from_model(model: impl Into<PreparedModel>) -> Self {
        let mut data = Self::board_only(&Scene::default());
        for mesh in &*model.into().0 {
            let id = data.next_id(None);
            data.place(mesh.clone(), m32(&IDENTITY), None, id);
        }
        data
    }

    /// Converts a built scene and loads each distinct model once.
    pub fn from_scene(scene: &Scene, board: &Board, loader: &mut dyn ModelLoader) -> Self {
        let mut progress = Progress::new(Arc::new(Self::board_only(scene)), scene, board);
        let decode = &mut |model: &Model3d| loader.try_load(model).map(PreparedModel::from);
        while progress.advance(scene, board, decode, usize::MAX).is_some() {}
        Arc::unwrap_or_clone(progress.data)
    }

    /// The same board with other components: its own meshes stay, and share their buffers, and those of `scene` take
    /// the place of its components. `scene` is of the same board, as
    /// [`build_components`](pcb_scene3d::build_components) makes it. `decode` is asked once for each distinct model;
    /// one from a [`ModelCache`](super::ModelCache) is not read again. Add no other boards before. The scene gets a
    /// new revision.
    #[must_use]
    pub fn with_components(
        &self,
        scene: &Scene,
        board: &Board,
        decode: &mut dyn FnMut(&Model3d) -> Result<PreparedModel, ModelError>,
    ) -> Self {
        let own = self.meshes.iter().filter(|m| m.component.is_none());
        let mut data = Self {
            meshes: own.cloned().collect(),
            bounds: super::EMPTY_BOX,
            origin: self.origin,
            thickness: self.thickness,
            generation: next_generation(),
            revision: next_generation(),
            ..Self::default()
        };
        for mesh in &data.meshes {
            super::instance::join(&mut data.bounds, &mesh.bounds);
        }
        let mut progress = Progress::new(Arc::new(data), scene, board);
        while progress.advance(scene, board, decode, usize::MAX).is_some() {}
        Arc::unwrap_or_clone(progress.data)
    }

    /// Decode distinct models on a bounded pool. A component is published once
    /// all of its models have finished, independently of earlier components.
    /// Each snapshot lists its components, and the missing models, in the
    /// order of [`Self::from_scene`], whichever finished first, so a later
    /// snapshot can have new meshes before those of an earlier one. Tell
    /// meshes by [`super::CpuMesh::layer`] and [`super::CpuMesh::component`],
    /// not by their place in the list.
    /// The callback runs serially on the calling thread. Returning false stops
    /// scheduling work and waits for in-flight decodes to finish.
    ///
    /// `decode` gives a [`LoadedModel`](pcb_scene3d::loaders::LoadedModel), or a [`PreparedModel`] from
    /// a [`ModelCache`](super::ModelCache). Its error becomes the [`Self::missing_reason`] of the model.
    /// [`ModelStream`](super::ModelStream) does the same beside the calling thread.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_components_parallel<M: Into<PreparedModel>>(
        self: Arc<Self>,
        scene: &Scene,
        board: &Board,
        parallelism: usize,
        decode: impl Fn(&Model3d) -> Result<M, ModelError> + Sync,
        mut publish: impl FnMut(Arc<Self>, usize, usize) -> bool,
    ) {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc::sync_channel,
        };
        let mut progress = Progress::new(self, scene, board);
        let total = scene.components.len();
        let mut jobs = Vec::new();
        let mut placements = vec![Vec::new(); progress.cache.len()];
        let mut pending = vec![0usize; total];
        let mut ready = Vec::new();
        for (i, c) in scene.components.iter().enumerate() {
            for (node, slot) in c.models.iter().zip(&progress.slots[i]) {
                if let Some(id) = *slot {
                    // Progress allocates dense slots in order of first occurrence.
                    if id == jobs.len() {
                        jobs.push(
                            &board.components[c.component].models_of(scene.model_set)[node.model],
                        );
                    }
                    placements[id].push(i);
                    pending[i] += 1;
                }
            }
            if pending[i] == 0 {
                ready.push(i);
            }
        }
        let mut rank = HashMap::new();
        for (i, key) in jobs.iter().filter_map(|m| ModelKey::new(m)).enumerate() {
            rank.entry(key.name().to_owned()).or_insert(i);
        }
        let mut done = 0;
        let mut emit = |p: &mut Progress, ready: &mut Vec<usize>| {
            if ready.is_empty() && total != 0 {
                return true;
            }
            let data = Arc::make_mut(&mut p.data);
            let before = data.meshes.len();
            done += ready.len();
            for i in ready.drain(..) {
                data.add_component(
                    scene,
                    board,
                    &scene.components[i],
                    // Every model of a component that is ready has been decoded.
                    &mut |_| Err(ModelError::Unknown),
                    &p.slots[i],
                    (&mut p.cache, &mut p.shapes),
                );
            }
            data.missing_models
                .sort_by_key(|name| rank.get(name).copied());
            if data.meshes.len() != before {
                // The board's meshes have no component and stay first.
                data.meshes.sort_by_key(|m| m.component);
                // The mesh IDs survive the sort, their positions do not.
                data.index.take();
                data.generation = next_generation();
            }
            publish(Arc::clone(&p.data), done, total)
        };
        if !emit(&mut progress, &mut ready) || jobs.is_empty() {
            return;
        }

        let workers = parallelism.clamp(1, jobs.len());
        let next = AtomicUsize::new(0);
        let decode_next = || {
            let id = next.fetch_add(1, Ordering::Relaxed);
            let model = jobs.get(id)?;
            let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                decode(model).map(Into::into)
            }));
            // A file that brings a decoder down is damaged in a way the decoder did not expect.
            Some((id, decoded.unwrap_or(Err(ModelError::Damaged))))
        };
        std::thread::scope(|scope| {
            let (tx, rx) = sync_channel(workers);
            for _ in 0..workers {
                let tx = tx.clone();
                let work = move || {
                    while let Some(result) = decode_next() {
                        if tx.send(result).is_err() {
                            break;
                        }
                    }
                };
                // Fewer workers will do when the system refuses a thread.
                let _ = std::thread::Builder::new().spawn_scoped(scope, work);
            }
            drop(tx);
            // The workers leave nothing to decode here, unless none could be started.
            let results = rx.into_iter().chain(std::iter::from_fn(decode_next));
            for (id, decoded) in results {
                progress.cache[id] = Some(decoded);
                for &i in &placements[id] {
                    pending[i] -= 1;
                    if pending[i] == 0 {
                        ready.push(i);
                    }
                }
                if !emit(&mut progress, &mut ready) {
                    next.store(jobs.len(), Ordering::Relaxed);
                    break;
                }
            }
        });
    }

    /// [`Self::push`] for a body of a component that others can have too.
    fn push_shared(
        &mut self,
        body: &Mesh,
        materials: &[Material],
        transform: [f32; 16],
        component: usize,
        shapes: &mut Shapes,
    ) {
        if !body.is_empty() {
            let mut mesh = CpuMesh::prepare(body, materials, true);
            shapes.share(&mut mesh);
            let id = self.next_id(Some(component));
            self.place(mesh, transform, Some(component), id);
        }
    }

    fn add_component(
        &mut self,
        scene: &Scene,
        board: &Board,
        c: &ComponentNode,
        decode: &mut dyn FnMut(&Model3d) -> Decoded,
        slots: &[Option<usize>],
        (cache, shapes): (&mut [Option<Decoded>], &mut Shapes),
    ) {
        let comp = &board.components[c.component];
        self.sides.insert(c.component, c.side);
        let before = self.meshes.len();
        for (mn, &slot) in c.models.iter().zip(slots) {
            let model = &comp.models_of(scene.model_set)[mn.model];
            let world = m32(&mul(&c.transform, &mn.transform));
            if let Some(g) = &mn.generated {
                self.push_shared(g, &scene.materials, world, c.component, shapes);
                continue;
            }
            let Some(slot) = slot else {
                continue;
            };
            let decoded = cache[slot].get_or_insert_with(|| decode(model));
            let (meshes, reason) = match decoded {
                Ok(model) => (&*model.0, ModelError::Empty),
                Err(reason) => (&[][..], *reason),
            };
            if meshes.is_empty()
                && let Some(key) = ModelKey::new(model)
                && !self.missing_models.iter().any(|name| name == key.name())
            {
                self.missing_models.push(key.name().to_owned());
                self.reasons.insert(key.name().to_owned(), reason);
            }
            for mesh in meshes {
                let mut mesh = mesh.clone();
                mesh.color[3] *= mn.opacity;
                let id = self.next_id(Some(c.component));
                self.place(mesh, world, Some(c.component), id);
            }
        }
        if self.meshes.len() == before
            && let Some(ph) = &c.placeholder
        {
            self.push_shared(ph, &scene.materials, m32(&c.transform), c.component, shapes);
        }
        if comp.do_not_populate {
            for mesh in self.meshes.iter_mut().skip(before) {
                mesh.layer = SceneLayer::NotFitted;
            }
        }
    }
}
