//! A 3D board viewer drawn with OpenGL (native) or WebGL 2 (web) inside egui.
//!
//! The app must run eframe with the glow renderer and a depth buffer
//! (`NativeOptions::depth_buffer = 24`, `WebOptions::depth_buffer = 24`).

mod cache;
mod clip;
mod cube;
pub(crate) mod cut;
mod edit;
mod fields;
mod flat;
mod gizmo;
pub(crate) mod grid;
mod handle;
mod highlight;
mod instance;
mod layers;
#[cfg(feature = "legend")]
mod legend;
mod marks;
mod materials;
mod measure;
mod motion;
mod net;
pub(crate) mod picking;
mod profile;
mod progressive;
mod replace;
mod samples;
mod screen;
mod stream;
mod surface;
mod turn;
mod vectors;
pub(crate) mod wire;

pub use cache::{ModelCache, PreparedModel};
pub use clip::Clip;
pub use cube::{CubeArrow, CubePlace};
pub use edit::{AlignState, AlignStep, AssemblyEvent, AssemblySettings, DragState, FeatureFilter};
pub use gizmo::{Axis, Handle};
pub use handle::PlaneDrag;
pub use highlight::{HighlightedMesh, MeshHighlight};
pub use layers::{LayerRow, LayerVisibility, SceneState};
#[cfg(feature = "legend")]
pub use legend::{scene_controls, scene_legend, scene_legend_within};
pub use marks::{Overlay3d, SceneContext};
pub use measure::{Annotation, MeasureEvent, MeasureSettings, MeasureState, PickFilter};
pub use net::{NetHighlighter, NetOverlay};
pub use progressive::ComponentBatches;
pub use stream::ModelStream;
pub use surface::Surface;

pub use pcb_scene3d::SceneLayer;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

use layers::Filter;

use ecad_field::V3;
use ecad_model::Board;
use ecad_model::board::ModelSource;
use ecad_model::layer::Side;
use egui::{Color32, Pos2, Rect, Sense, Ui, pos2};
use pcb_scene3d::loaders::{LoadedModel, ModelError, ModelLoader};
use pcb_scene3d::math::{Mat4, apply, cross, dot, mul, normalize};
use pcb_scene3d::mesh::Mesh;
use pcb_scene3d::{SceneOptions, build_scene};

use crate::field::vectors::VectorProbe;
use crate::field::{MarkProbe, Pin, Probe, ProfileMark, Surroundings};

/// Names a mesh of a scene. Filtering, progressive loading and building the same board again with
/// the same options and models keep it; its place in [`Scene3dData::meshes`] they do not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct MeshId {
    /// Which placement of a scene: 0, or the number given to [`Scene3dData::append`].
    pub instance: u32,
    /// The component in its own board, `None` for a mesh of the board or an added body.
    pub component: Option<usize>,
    /// Counts the meshes of the component, or of the board, from 0 in the order they were built.
    pub index: u32,
}

/// One mesh ready for upload: interleaved position and normal, in its own frame.
#[derive(Debug, Clone)]
pub struct CpuMesh {
    /// Names the mesh within its scene.
    pub id: MeshId,
    /// The name it was built with, such as `copper_top`. Models have the names of their files.
    pub name: Arc<str>,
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
    /// The layer it is shown and hidden with. With [`Self::component`] this tells what a mesh
    /// is; its place in [`Scene3dData::meshes`] changes while models load.
    pub layer: SceneLayer,
    /// Another layer that must be shown too: the relief of the solder mask lies on copper.
    pub requires: Option<SceneLayer>,
    /// Scene-space bounds.
    pub bounds: ([f32; 3], [f32; 3]),
}

impl CpuMesh {
    /// How much is seen of a mesh whose surface does not take the alpha of its colour by itself.
    fn board_alpha(&self) -> f32 {
        match self.surface {
            Surface::Model | Surface::FlexLaminate => 1.0,
            Surface::Laminate
            | Surface::Copper
            | Surface::Mask
            | Surface::CoveredCopper
            | Surface::Gold
            | Surface::Tin
            | Surface::Silkscreen
            | Surface::SolderPaste
            | Surface::ViaFill => self.color[3],
        }
    }

    /// The layer of a board mesh, as [`Mesh::layer_id`] gives it; `None` for a component.
    pub fn layer_id(&self) -> Option<&str> {
        (self.id.component.is_none()).then(|| pcb_scene3d::mesh::layer_id(&self.name))
    }

    /// The foil that must be shown too for this mesh to be shown ([`Mesh::requires_layer`]).
    pub fn requires_layer(&self) -> Option<&'static str> {
        let own = self.id.component.is_none();
        own.then(|| pcb_scene3d::mesh::requires_layer(&self.name))?
    }

    /// Where the vertices are, in the mesh's own frame and in the order samples are given.
    pub fn positions(&self) -> impl ExactSizeIterator<Item = [f32; 3]> {
        let vertices = self.vertices.as_chunks::<6>().0.iter();
        vertices.map(|&[x, y, z, ..]| [x, y, z])
    }

    /// The same places in the scene.
    pub fn scene_points(&self) -> impl ExactSizeIterator<Item = V3> {
        let m = self.transform.map(f64::from);
        self.positions().map(move |p| {
            let [x, y, z] = p.map(f64::from);
            [0, 1, 2].map(|k| m[k] * x + m[4 + k] * y + m[8 + k] * z + m[12 + k])
        })
    }

    /// The corners of a triangle given by its indices, in the mesh's own frame.
    pub(crate) fn corners(&self, indices: [u32; 3]) -> Option<[V3; 3]> {
        Some(picking::face(self, indices)?.map(|p| p.map(f64::from)))
    }

    /// The corners of triangle `i`, in the mesh's own frame.
    pub(crate) fn triangle(&self, i: usize) -> Option<[V3; 3]> {
        self.corners(*self.indices.as_chunks::<3>().0.get(i)?)
    }

    /// For each vertex the first one at the same place. The triangles of most models have vertices of
    /// their own, also where they touch.
    pub(crate) fn first_at_place(&self) -> Vec<u32> {
        let mut first = HashMap::new();
        let places = (0..).zip(self.positions());
        places
            .map(|(i, p)| *first.entry(place_key(p)).or_insert(i))
            .collect()
    }

    /// A mesh that only carries samples: it has a place and no appearance.
    pub(crate) fn plain(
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

    fn prepare(m: &Mesh, materials: &[pcb_scene3d::Material], model: bool) -> Self {
        let mut vertices = Vec::with_capacity(m.positions.len() * 6);
        for (p, n) in m.positions.iter().zip(&m.normals) {
            vertices.extend_from_slice(p);
            vertices.extend_from_slice(n);
        }
        let material = materials.get(m.material);
        let surface = if model {
            Surface::Model
        } else {
            material.map_or(Surface::Model, |m| Surface::from_name(&m.name))
        };
        Self {
            id: MeshId::default(),
            name: Arc::from(m.name.as_str()),
            surface,
            metallic: material.map_or(0.0, |m| m.metallic),
            roughness: material.map_or(0.5, |m| m.roughness),
            vertices: vertices.into(),
            indices: Arc::from(m.indices.as_slice()),
            color: material.map_or([0.7, 0.7, 0.7, 1.0], |m| to_srgb(m.color)),
            transform: m32(&pcb_scene3d::math::IDENTITY),
            component: None,
            layer: if model { SceneLayer::Models } else { m.layer() },
            requires: if model { None } else { m.requires() },
            bounds: EMPTY_BOX,
        }
    }
}

/// The same for two places that are one, as -0 and 0 are.
pub(crate) fn place_key(p: [f32; 3]) -> [u32; 3] {
    p.map(|v| (v + 0.0).to_bits())
}

/// A 3D scene snapshot. Clones share immutable vertex and index buffers.
#[derive(Debug, Clone, Default)]
pub struct Scene3dData {
    /// Meshes. To leave some out use [`Self::filtered`], which brings [`Self::components`] along.
    pub meshes: Vec<CpuMesh>,
    /// Scene bounds.
    pub bounds: ([f32; 3], [f32; 3]),
    /// Board point at the scene origin, millimetres.
    pub origin: [f32; 2],
    /// Board thickness, millimetres.
    pub thickness: f32,
    /// Scene bounds of each component.
    pub components: HashMap<usize, ([f32; 3], [f32; 3])>,
    /// Models that could not be loaded, by path or name.
    pub missing_models: Vec<String>,
    /// Why each of them could not.
    reasons: HashMap<String, ModelError>,
    /// The side each component is mounted on.
    sides: HashMap<usize, Side>,
    generation: u64,
    revision: u64,
    /// The revision that the scene's own board had before others were added.
    own_revision: Option<u64>,
    /// The scenes that were added, by their number.
    instances: BTreeMap<u32, instance::Instance>,
    /// Names where the instances are.
    arrangement: u64,
    /// Where each mesh was in the list when it was first asked for.
    index: OnceLock<HashMap<MeshId, usize>>,
    /// What it was before meshes were left out.
    whole: Option<instance::Whole>,
}

fn to_srgb(c: [f32; 4]) -> [f32; 4] {
    let [r, g, b] = [c[0], c[1], c[2]].map(pcb_scene3d::linear_to_srgb);
    [r, g, b, c[3]]
}

fn normal_matrix(m: &[f32; 16]) -> [f32; 9] {
    let (matrix, _) = pcb_scene3d::math::normal_transform(&m.map(f64::from));
    matrix.map(|v| v as f32)
}

fn m32(m: &Mat4) -> [f32; 16] {
    m.map(|v| v as f32)
}

pub(crate) fn grow(b: &mut ([f32; 3], [f32; 3]), p: [f32; 3]) {
    for i in 0..3 {
        b.0[i] = b.0[i].min(p[i]);
        b.1[i] = b.1[i].max(p[i]);
    }
}

pub(crate) const EMPTY_BOX: ([f32; 3], [f32; 3]) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);

fn next_generation() -> u64 {
    static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Scene3dData {
    /// Another number after each change of its meshes or their places.
    pub(crate) fn generation(&self) -> u64 {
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
                grow(bounds, mesh.bounds.0);
                grow(bounds, mesh.bounds.1);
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

    fn push(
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
        self.place(mesh, transform, component);
    }

    fn place(&mut self, mut mesh: CpuMesh, transform: [f32; 16], component: Option<usize>) {
        let b = instance::exact(&mesh, &transform);
        grow(&mut self.bounds, b.0);
        grow(&mut self.bounds, b.1);
        if let Some(c) = component {
            let e = self.components.entry(c).or_insert(EMPTY_BOX);
            grow(e, b.0);
            grow(e, b.1);
        }
        mesh.transform = transform;
        mesh.component = component;
        mesh.bounds = b;
        // The meshes of one component, and those of the board, are pushed together.
        let same = self.meshes.iter().rev();
        self.index = OnceLock::new();
        mesh.id = MeshId {
            instance: 0,
            component,
            index: same.take_while(|m| m.component == component).count() as u32,
        };
        self.meshes.push(mesh);
    }

    /// Which geometry this is. Data computed for it names it, and is refused by another
    /// ([`crate::field::FieldLayer`]). Filtering and loading more components keep it.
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

    /// The place of a mesh in [`Self::meshes`].
    pub(crate) fn mesh_index(&self, id: MeshId) -> Option<usize> {
        let index = self.index.get_or_init(|| {
            let ids = self.meshes.iter().enumerate();
            // Of two with one name the first.
            ids.rev().map(|(i, m)| (m.id, i)).collect()
        });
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
    /// [`FieldError`](ecad_field::FieldError) when the number is 0 or taken, or the transform is
    /// not usable.
    pub fn append(
        &mut self,
        other: &Self,
        placement: &ecad_field::Transform,
        instance: u32,
        first_component: usize,
    ) -> Result<(), ecad_field::FieldError> {
        let taken = self.meshes.iter().any(|m| m.id.instance == instance)
            || self.instances.contains_key(&instance);
        if instance == 0 || taken {
            return Err(ecad_field::FieldError::Index {
                index: instance as usize,
                len: self.meshes.len(),
            });
        }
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
            }
            *next = (*next).max(id.index + 1);
            let part = instance::Part {
                transform: mesh.transform,
                bounds: mesh.bounds,
            };
            parts.insert(id, part);
            let world = mul(placement.matrix(), &mesh.transform.map(f64::from));
            let component = mesh.component.map(|c| c + first_component);
            self.place(mesh.clone(), m32(&world), component);
            if let Some(placed) = self.meshes.last_mut() {
                placed.id = id;
            }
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
            // One made by hand has none yet.
            revision: if other.revision == 0 {
                next_generation()
            } else {
                other.revision
            },
            parts: Arc::new(parts),
            sides: Arc::new(sides),
            bounds: other.bounds,
        };
        self.instances.insert(instance, added);
        self.arrangement = instance::arrangement(&self.instances);
        self.bounds_changed();
        self.generation = next_generation();
        self.revision = next_generation();
        Ok(())
    }

    /// An assembly of scenes at their places, each with its instance number as in [`Self::append`]. The
    /// components are numbered on from scene to scene, so no two of the assembly have one number;
    /// [`CpuMesh::id`] has the number in its own board.
    ///
    /// # Errors
    /// As [`Self::append`].
    pub fn assembled<'a>(
        parts: impl IntoIterator<Item = (u32, &'a Self, ecad_field::Transform)>,
    ) -> Result<Self, ecad_field::FieldError> {
        let mut scene = Self::default();
        let mut first = 0;
        for (instance, part, placement) in parts {
            scene.append(part, &placement, instance, first)?;
            let numbers = part.sides.keys().chain(part.components.keys());
            first += numbers.max().map_or(0, |last| last + 1);
        }
        Ok(scene)
    }

    /// Converts a scene point to board millimetres (X, Y) and height above the board
    /// midplane (Z).
    pub fn to_board(&self, p: [f32; 3]) -> [f32; 3] {
        [p[0] + self.origin[0], p[1] + self.origin[1], p[2]]
    }

    /// Converts board millimetres and height above the midplane to a scene point.
    pub fn from_board(&self, p: [f32; 3]) -> [f32; 3] {
        [p[0] - self.origin[0], p[1] - self.origin[1], p[2]]
    }

    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.meshes.iter().map(|m| m.indices.len() / 3).sum()
    }

    /// Number of triangles of the component models, without the board.
    /// [`triangles_text`] writes it for a person.
    pub fn model_triangle_count(&self) -> usize {
        let models = self.meshes.iter().filter(|m| m.component.is_some());
        models.map(|m| m.indices.len() / 3).sum()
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

/// How a camera projects the scene.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub enum Projection {
    /// Farther things look smaller.
    #[default]
    Perspective,
    /// Parallel edges stay parallel and sizes do not depend on the distance, as in an
    /// isometric drawing. What lies at the target has the same size as in perspective.
    Parallel,
}

/// How far behind the target a parallel view's rays start and its light is seen from: outside
/// any board, millimetres.
const PARALLEL_BACK: f32 = 2_000.0;

/// An orbiting camera looking at a target, Z up.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default, rename_all = "camelCase")
)]
pub struct OrbitCamera {
    /// Point looked at.
    pub target: [f32; 3],
    /// Angle around Z, degrees.
    pub yaw: f32,
    /// Elevation above the board plane, degrees (negative looks from below).
    pub pitch: f32,
    /// Turn of the camera about its line of sight, degrees: the picture turns clockwise.
    pub roll: f32,
    /// Distance from the target.
    pub distance: f32,
    /// Vertical field of view, degrees.
    pub fov: f32,
    /// Perspective or parallel.
    pub projection: Projection,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: [0.0; 3],
            yaw: -60.0,
            pitch: 45.0,
            roll: 0.0,
            distance: 100.0,
            fov: 35.0,
            projection: Projection::Perspective,
        }
    }
}

/// Named camera directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewPreset {
    /// Looking down at the top.
    Top,
    /// Looking up at the bottom.
    Bottom,
    /// From the front edge.
    Front,
    /// Three-quarter view.
    Iso,
}

impl OrbitCamera {
    fn basis(&self) -> ([f32; 3], [f32; 3], [f32; 3], [f32; 3]) {
        let (y, p) = (self.yaw.to_radians(), self.pitch.to_radians());
        let dir = [p.cos() * y.cos(), p.cos() * y.sin(), p.sin()];
        let eye = [
            self.target[0] + dir[0] * self.distance,
            self.target[1] + dir[1] * self.distance,
            self.target[2] + dir[2] * self.distance,
        ];
        let fwd = normalize([-dir[0], -dir[1], -dir[2]]);
        let world_up = if p.cos().abs() < 1e-3 {
            // Where the up direction tends to as the pitch nears the pole: opposite ways above
            // and below the board.
            let s = p.sin().signum();
            [-s * y.cos(), -s * y.sin(), 0.0]
        } else {
            [0.0, 0.0, 1.0]
        };
        let right = normalize(cross(fwd, world_up));
        let up = cross(right, fwd);
        if self.roll == 0.0 {
            return (eye, fwd, right, up);
        }
        let (sin, cos) = self.roll.to_radians().sin_cos();
        let turned = [0, 1, 2].map(|i| right[i] * cos + up[i] * sin);
        (eye, fwd, turned, cross(turned, fwd))
    }

    /// Near and far depths that hold a scene of `size` around the target. A parallel view has
    /// no eye to stay in front of, so nothing is cut off however far it zooms in.
    fn depths(&self, size: f32) -> (f32, f32) {
        let far = self.distance + size * 4.0;
        match self.projection {
            Projection::Perspective => ((self.distance * 0.01).max(0.05), far),
            Projection::Parallel => (self.distance - size * 4.0, far),
        }
    }

    /// The point the scene is lit and seen from: far away for a parallel view.
    fn viewpoint(&self) -> [f32; 3] {
        let (eye, f, _, _) = self.basis();
        match self.projection {
            Projection::Perspective => eye,
            Projection::Parallel => [0, 1, 2].map(|i| self.target[i] - f[i] * PARALLEL_BACK * 50.0),
        }
    }

    /// View-projection matrix for an aspect ratio.
    pub fn view_proj(&self, aspect: f32, near: f32, far: f32) -> [f32; 16] {
        let (eye, f, r, u) = self.basis();
        let view = [
            r[0],
            u[0],
            -f[0],
            0.0, //
            r[1],
            u[1],
            -f[1],
            0.0, //
            r[2],
            u[2],
            -f[2],
            0.0, //
            -dot(r, eye),
            -dot(u, eye),
            dot(f, eye),
            1.0,
        ];
        let t = 1.0 / (self.fov.to_radians() / 2.0).tan();
        if self.projection == Projection::Parallel {
            let s = t / self.distance;
            let depth = near - far;
            #[rustfmt::skip]
            let proj = [
                s / aspect, 0.0, 0.0, 0.0,
                0.0, s, 0.0, 0.0,
                0.0, 0.0, 2.0 / depth, 0.0,
                0.0, 0.0, (far + near) / depth, 1.0,
            ];
            return mul(&proj, &view);
        }
        let proj = [
            t / aspect,
            0.0,
            0.0,
            0.0, //
            0.0,
            t,
            0.0,
            0.0, //
            0.0,
            0.0,
            (far + near) / (near - far),
            -1.0, //
            0.0,
            0.0,
            2.0 * far * near / (near - far),
            0.0,
        ];
        mul(&proj, &view)
    }

    /// Ray through a point in normalised device coordinates: from the eye, or from well
    /// behind the scene in a parallel view.
    pub fn ray(&self, ndc: [f32; 2], aspect: f32) -> ([f32; 3], [f32; 3]) {
        let (eye, f, r, u) = self.basis();
        let t = (self.fov.to_radians() / 2.0).tan();
        if self.projection == Projection::Parallel {
            let (x, y) = (
                ndc[0] * t * aspect * self.distance,
                ndc[1] * t * self.distance,
            );
            let from =
                [0, 1, 2].map(|i| self.target[i] + r[i] * x + u[i] * y - f[i] * PARALLEL_BACK);
            return (from, f);
        }
        let d = [
            f[0] + r[0] * ndc[0] * t * aspect + u[0] * ndc[1] * t,
            f[1] + r[1] * ndc[0] * t * aspect + u[1] * ndc[1] * t,
            f[2] + r[2] * ndc[0] * t * aspect + u[2] * ndc[1] * t,
        ];
        (eye, normalize(d))
    }

    /// Frames a box in a square or landscape viewport.
    pub fn fit(&mut self, b: ([f32; 3], [f32; 3])) {
        self.fit_aspect(b, 1.0);
    }

    fn fit_aspect(&mut self, b: ([f32; 3], [f32; 3]), aspect: f32) {
        if b.0[0] > b.1[0] {
            return;
        }
        self.target = [
            f32::midpoint(b.0[0], b.1[0]),
            f32::midpoint(b.0[1], b.1[1]),
            f32::midpoint(b.0[2], b.1[2]),
        ];
        let r = ((b.1[0] - b.0[0]).powi(2) + (b.1[1] - b.0[1]).powi(2) + (b.1[2] - b.0[2]).powi(2))
            .sqrt()
            / 2.0;
        // In a portrait viewport the horizontal field of view is the limiting one.
        let vertical = self.fov.to_radians() / 2.0;
        let half_angle = if aspect < 1.0 {
            (vertical.tan() * aspect).atan()
        } else {
            vertical
        };
        self.distance = (r / half_angle.sin()).max(1.0) * 1.05;
    }

    /// Applies a preset direction, upright.
    pub fn preset(&mut self, p: ViewPreset) {
        self.roll = 0.0;
        (self.yaw, self.pitch) = match p {
            ViewPreset::Top => (-90.0, 89.9),
            ViewPreset::Bottom => (-90.0, -89.9),
            ViewPreset::Front => (-90.0, 8.0),
            ViewPreset::Iso => (-60.0, 45.0),
        };
    }
}

/// The distances at which a ray enters and leaves a box, if it meets it.
pub(crate) fn ray_box(o: [f32; 3], d: [f32; 3], b: &([f32; 3], [f32; 3])) -> Option<(f32, f32)> {
    let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
    for i in 0..3 {
        let inv = 1.0 / d[i];
        let (mut a, mut c) = ((b.0[i] - o[i]) * inv, (b.1[i] - o[i]) * inv);
        if a > c {
            std::mem::swap(&mut a, &mut c);
        }
        t0 = t0.max(a);
        t1 = t1.min(c);
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// What happened in the 3D view this frame.
#[derive(Debug, Clone, Default)]
pub struct Scene3dEvents {
    /// Component clicked (`Some(None)` for a click on empty space).
    pub clicked: Option<Option<usize>>,
    /// Component double-clicked.
    pub double_clicked: Option<usize>,
    /// Component under the pointer; none while the pointer drags the view.
    pub hovered: Option<usize>,
    /// Shift, Ctrl or Cmd held on the click.
    pub additive: bool,
    /// The visible surface under the pointer and what the fields say there
    /// ([`Scene3dView::set_fields`]). Only while there are fields.
    pub probe: Option<Probe>,
    /// The same where the view was clicked.
    pub probe_clicked: Option<Probe>,
    /// The pin that was clicked, by its place in [`Scene3dView::pins`].
    pub pin_clicked: Option<usize>,
    /// The arrow or line under the pointer ([`Scene3dView::set_vectors`]).
    pub vector: Option<VectorProbe>,
    /// The same where the view was clicked.
    pub vector_clicked: Option<VectorProbe>,
    /// The mark of a sample under the pointer ([`Scene3dView::set_sample_marks`]).
    pub mark: Option<MarkProbe>,
    /// Where the handle of [`Scene3dView::plane_handle`] is dragged to.
    pub plane_dragged: Option<PlaneDrag>,
    /// What was selected and moved in assembly editing, in order
    /// ([`Scene3dView::set_assembly_editing`]).
    pub assembly: Vec<AssemblyEvent>,
    /// What was picked and measured in Measure mode, in order ([`Scene3dView::set_measuring`]).
    pub measure: Vec<MeasureEvent>,
    /// The marker under the pointer, by its index in the list given to
    /// [`Scene3dView::show_with`]: the last one there, which is on top. A click on a marker is
    /// reported as [`Self::clicked`] too, with the component behind it.
    pub overlay: Option<usize>,
    /// The region under the pointer, while materials are shown ([`Scene3dView::material_view`]).
    pub region_hovered: Option<crate::material::RegionId>,
    /// The region clicked, `Some(None)` for a click beside them all. [`Self::clicked`] has its
    /// component.
    pub region_clicked: Option<Option<crate::material::RegionId>>,
    /// The number of the interface whose contact patch is under the pointer. There is no
    /// [`Self::region_hovered`] then.
    pub interface_hovered: Option<u64>,
    /// The same where the view was clicked.
    pub interface_clicked: Option<u64>,
    /// The board point under the pointer, see [`Scene3dView::board_point_at`].
    pub pointer: Option<(ecad_draw::Pt, Side)>,
    /// A secondary click, for a context menu.
    pub context: Option<SceneContext>,
    /// The view's own response, for a context menu, a tooltip or
    /// [`takes_keys`](crate::takes_keys). `None` only in a value that no view made.
    pub response: Option<egui::Response>,
}

/// Bytes of buffers and textures, as they were given to the driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuMemory {
    /// The meshes of the scene, of a highlighted net and of cut faces.
    pub scene: usize,
    /// The samples of fields and planes, and triangles kept apart for them.
    pub fields: usize,
    /// Arrows, lines and marks.
    pub vectors: usize,
}

/// The parts of the scene a view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    components: bool,
    board: bool,
    copper: bool,
}

impl Shown {
    fn has(self, m: &CpuMesh) -> bool {
        if m.component.is_some() {
            self.components
        } else if m.surface.is_copper() {
            self.copper
        } else {
            self.board
        }
    }
}

/// Bytes that a [`Scene3dView`] has uploaded since it was opened, to see that a change costs what it
/// should. Arrows and lines are not counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Uploads {
    /// Positions and triangles: of the scene, of cut faces and of the surfaces of fields.
    pub geometry: u64,
    /// Samples of fields.
    pub values: u64,
}

/// Whether a mesh is drawn as the edges of its triangles. A fully transparent one has no faces to see, and
/// gets no lines either. Of a board only the laminate is drawn, as a box: see [`is_left_out`].
fn is_drawn_as_lines(wireframe: bool, m: &CpuMesh) -> bool {
    wireframe && m.color[3] > 0.0 && !is_left_out(wireframe, m)
}

/// Whether a wireframe leaves a mesh out: what lies on or in a board. The triangles of its copper, mask,
/// print and holes would hide the shapes that a wireframe is for.
fn is_left_out(wireframe: bool, m: &CpuMesh) -> bool {
    wireframe && m.component.is_none() && m.surface != Surface::Model && !is_laminate(m)
}

/// Whether a mesh is the body of a board, or of a rigid or flexible region of one.
fn is_laminate(m: &CpuMesh) -> bool {
    m.component.is_none() && matches!(m.surface, Surface::Laminate | Surface::FlexLaminate)
}

/// A point of the view with all that decides what is seen there ([`Scene3dView::pick_key`]).
#[derive(Debug, Clone, PartialEq)]
struct PickKey {
    at: Pos2,
    rect: Rect,
    camera: OrbitCamera,
    filter: Filter,
    generation: u64,
    /// [`cut::Cuts::serial`].
    cut: u64,
    /// Which materials are shown, if any are.
    materials: Option<u64>,
    /// How often the highlight was changed.
    highlight: u64,
    /// `None` for what is found in the scene as if all of it were solid.
    setting: Option<fields::Setting>,
}

/// The last answer to a question that is asked again in every frame, and what it depends on.
#[derive(Debug)]
pub(crate) struct Remembered<K, T>(Option<(K, T)>);

impl<K, T> Default for Remembered<K, T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K: PartialEq, T: Clone> Remembered<K, T> {
    pub(crate) fn get(&self, key: &K) -> Option<T> {
        let last = self.0.as_ref().filter(|(last, _)| last == key);
        last.map(|(_, answer)| answer.clone())
    }

    /// Keeps an answer in place of the last one, and gives it back.
    pub(crate) fn put(&mut self, key: K, answer: T) -> T {
        self.0 = Some((key, answer.clone()));
        answer
    }

    pub(crate) fn forget(&mut self) {
        self.0 = None;
    }
}

/// An interactive 3D view of a board. Keep it between frames.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent switches a host binds to checkboxes"
)]
pub struct Scene3dView {
    data: Arc<Scene3dData>,
    gpu: Arc<Mutex<gl::Gpu>>,
    /// Camera.
    pub camera: OrbitCamera,
    /// What the mouse buttons and the wheel do.
    pub navigation: crate::NavigationScheme,
    /// Show component models.
    pub show_components: bool,
    /// Show the board without its copper: laminate, mask, paste and silkscreen.
    pub show_board: bool,
    /// Show the copper: lands, tracks, planes, plated holes and highlighted nets.
    pub show_copper: bool,
    /// The layers shown and hidden, of the board and of a highlighted net alike. Changing them
    /// uploads nothing. [`Self::layer_rows`] lists the ones the scene has.
    pub layers: LayerVisibility,
    /// Draw the models and other bodies as the edges of their triangles, seen through, and a board as
    /// the edges of its outline. A highlighted net keeps its faces.
    pub wireframe: bool,
    /// Background colour.
    pub background: Color32,
    /// Colour of a highlighted net's copper ([`Self::set_net_overlay`]).
    pub net_color: Color32,
    /// While a net is highlighted, how far everything else fades toward the background:
    /// 0 leaves it as it is, 1 hides it. [`NET_FADE`] by default; hosts may change it.
    pub dim: f32,
    net: Option<Arc<Scene3dData>>,
    /// What cuts the scene open. The rest of it, its fields, highlights, wireframe and pins follow,
    /// and picks and probes go through the opening. The camera and the buffers of the scene stay.
    pub clip: Option<Clip>,
    cuts: cut::Cuts,
    /// A plane shown as a frame with a handle. Dragging it gives [`Scene3dEvents::plane_dragged`];
    /// it is the host that moves the plane, and what else goes with it.
    pub plane_handle: Option<ecad_field::Plane>,
    /// Whether [`Self::plane_handle`] has two more handles, which turn the plane in steps of 5 degrees. All
    /// three are then together in the middle of the frame. Off at first.
    pub plane_turns: bool,
    grab: Option<handle::Grab>,
    handle_hot: Option<handle::Grip>,
    /// Shows a cube in the upper right corner that turns with the view. A click on a side, an edge or a
    /// corner turns the camera there within half a second. The axes X, Y and Z are beside it, or arrows when the view is straight at a
    /// side. A view that is too small for it has none. Off at first.
    pub view_cube: bool,
    cube_hot: Option<CubePlace>,
    cube_arrow_hot: Option<CubeArrow>,
    turn: Option<turn::Turn>,
    /// Units, steps and locks of assembly editing.
    pub assembly: AssemblySettings,
    editing: Option<Box<edit::Editing>>,
    /// What Measure mode measures, and the unit of all measurements on the screen.
    pub measure: MeasureSettings,
    measuring: Box<measure::Measuring>,
    finder: edit::Finder,
    /// What [`Scene3dEvents::assembly`] of the next frame tells.
    assembly_events: Vec<AssemblyEvent>,
    /// How meshes without a field are shown while a field is.
    pub surroundings: Surroundings,
    /// Probes that stay on the picture.
    pub pins: Vec<Pin>,
    /// The samples that stand out ([`FieldLayer::hotspots`](crate::FieldLayer::hotspots)), marked
    /// with a diamond. As with pins, one that something hides is an empty outline, and one on a
    /// hidden layer or in front of the clip is not shown.
    pub hotspots: Vec<Pin>,
    /// A line along which values were read, with the place looked at.
    pub profile: Option<ProfileMark>,
    /// Shows a bar of a round length in the lower right corner. Only a parallel view has one length
    /// for all depths, so in perspective there is none.
    pub scale_bar: bool,
    /// Whether and how the materials given to [`Self::set_materials`] are shown.
    pub material_view: crate::material::MaterialView,
    materials: materials::Materials,
    highlight: Option<Arc<MeshHighlight>>,
    /// Rises with each change of `highlight`.
    highlight_serial: u64,
    fields: fields::Fields,
    vectors: vectors::Vectors,
    not_fitted: Option<Arc<BTreeSet<usize>>>,
    fitted: bool,
    last: (Rect, [f32; 16]),
    /// The components that the last frame was asked to highlight.
    selected: Arc<BTreeSet<usize>>,
    /// The component under a point, so that a resting pointer is picked once.
    last_pick: Remembered<PickKey, Option<usize>>,
    #[cfg(test)]
    picks: u64,
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "the scene and the GPU state would drown the rest"
)]
impl std::fmt::Debug for Scene3dView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scene3dView")
            .field("camera", &self.camera)
            .field("meshes", &self.data.meshes.len())
            .finish()
    }
}

impl Scene3dView {
    /// A view of `data`.
    pub fn new(data: Arc<Scene3dData>) -> Self {
        Self {
            data,
            gpu: Arc::new(Mutex::new(gl::Gpu::default())),
            camera: OrbitCamera::default(),
            navigation: crate::NavigationScheme::default(),
            show_components: true,
            show_board: true,
            show_copper: true,
            layers: LayerVisibility::default(),
            wireframe: false,
            background: Color32::from_rgb(0x1b, 0x1e, 0x24),
            net_color: NET_COLOR,
            dim: NET_FADE,
            net: None,
            clip: None,
            cuts: cut::Cuts::default(),
            plane_handle: None,
            plane_turns: false,
            grab: None,
            handle_hot: None,
            view_cube: false,
            cube_hot: None,
            cube_arrow_hot: None,
            turn: None,
            assembly: AssemblySettings::default(),
            editing: None,
            measure: MeasureSettings::default(),
            measuring: Box::default(),
            finder: edit::Finder::default(),
            assembly_events: Vec::new(),
            surroundings: Surroundings::default(),
            pins: Vec::new(),
            hotspots: Vec::new(),
            profile: None,
            scale_bar: false,
            material_view: crate::material::MaterialView::default(),
            materials: materials::Materials::default(),
            highlight: None,
            highlight_serial: 0,
            fields: fields::Fields::default(),
            vectors: vectors::Vectors::default(),
            not_fitted: None,
            fitted: false,
            last: (Rect::NOTHING, [0.0; 16]),
            selected: Arc::default(),
            last_pick: Remembered::default(),
            #[cfg(test)]
            picks: 0,
        }
    }

    /// Replaces the scene while retaining the current fit, camera and GL resources.
    /// Use [`Self::layers`] for a layer change and [`Self::fit`] to reframe.
    /// Instances are where `data` has them: a host that moved some starts from [`Self::data`]. A drag
    /// ends as cancelled ([`AssemblyEvent::Cancelled`]).
    pub fn set_data(&mut self, data: Arc<Scene3dData>) {
        let is_other = !Arc::ptr_eq(&self.data, &data);
        self.data = data;
        self.scene_changed();
        if is_other {
            self.scene_replaced();
        }
    }

    /// Forgets what was worked out for the scene as it was.
    fn scene_changed(&mut self) {
        self.materials.scene_changed(&self.data);
        self.instances_moved();
    }

    /// Forgets what depends on where the instances of the scene are.
    fn instances_moved(&mut self) {
        self.last_pick.forget();
        self.cuts.scene_changed();
        self.fields.scene_changed();
        self.materials.scene_moved(&self.data);
        self.vectors.changed();
    }

    /// Highlights a net: `overlay` is its copper from [`NetHighlighter`], drawn over the
    /// board in [`Self::net_color`] while the rest fades by [`Self::dim`]. It follows
    /// [`Self::layers`] like the board. `None` ends the highlight.
    pub fn set_net_overlay(&mut self, overlay: Option<Arc<Scene3dData>>) {
        self.net = overlay;
        self.cuts.scene_changed();
    }

    /// The highlighted net's copper.
    pub fn net_overlay(&self) -> Option<&Arc<Scene3dData>> {
        self.net.as_ref()
    }

    /// The scene shown.
    pub fn data(&self) -> &Arc<Scene3dData> {
        &self.data
    }

    /// Bytes that the view holds on the GPU. All of it is let go when the view is dropped, by the next
    /// view painted in the same context.
    pub fn gpu_memory(&self) -> GpuMemory {
        self.gpu.lock().map_or_else(
            |_| GpuMemory::default(),
            |g| GpuMemory {
                scene: g.scene_size(),
                fields: g.fields.size(),
                vectors: g.vectors.size(),
            },
        )
    }

    /// The components that are seen as selected in the last frame: of those given to
    /// [`Self::show`], the ones that have a model on a layer that is shown.
    pub fn shown_selection(&self) -> BTreeSet<usize> {
        self.shown_meshes()
            .filter_map(|m| m.component)
            .filter(|part| self.selected.contains(part))
            .collect()
    }

    /// The meshes of [`Self::data`] that the switches and [`Self::layers`] leave shown, wherever
    /// the camera looks.
    pub fn shown_meshes(&self) -> impl Iterator<Item = &CpuMesh> {
        let filter = self.filter();
        self.data.meshes.iter().filter(move |m| filter.has(m))
    }

    /// Whether 3D cannot be drawn on this machine: the shaders need GLSL 1.30 or ES 3.00
    /// (desktop GL 3, WebGL 2). Known after the first frame was painted; the view then stays
    /// empty, so show a message instead.
    pub fn unavailable(&self) -> bool {
        self.gpu.lock().is_ok_and(|g| g.failed)
    }

    /// Frames the board on the next frame.
    pub fn fit(&mut self) {
        self.fitted = false;
    }

    /// Restore an existing camera without refitting on the next frame.
    pub fn restore_camera(&mut self, camera: OrbitCamera) {
        self.camera = camera;
        self.fitted = true;
    }

    /// Whether the camera is where it is to stay, not about to be fitted.
    pub(crate) fn is_fitted(&self) -> bool {
        self.fitted
    }

    /// What the paints of this view have given to the graphics memory so far.
    pub fn uploads(&self) -> Uploads {
        self.gpu.lock().map_or_else(
            |_| Uploads::default(),
            |g| Uploads {
                geometry: g.uploaded + g.fields.uploaded.geometry,
                values: g.fields.uploaded.values,
            },
        )
    }

    /// Centres on a component.
    /// Centres on a component, from the side it is mounted on.
    /// [`Self::focus_components`] with one component.
    pub fn focus_component(&mut self, c: usize) {
        self.focus_components([c]);
    }

    /// Frames the scene for a viewport's aspect ratio. Without meshes there is nothing to
    /// frame yet, so the scene that follows is.
    fn frame(&mut self, aspect: f32) {
        self.fitted = !self.data.meshes.is_empty();
        if self.fitted {
            self.camera.fit_aspect(self.data.bounds, aspect);
        }
    }

    /// Colours of this frame. A highlighted net without copper to draw fades the rest too.
    fn look(&self) -> Look {
        let dim = self.net.is_some().then_some(self.dim);
        Look {
            wireframe: self.wireframe,
            instance: self.tinted_instance(),
            ..Look::new(self.net_color, self.background, dim)
        }
    }

    /// Screen position of a scene point in the last frame, when in front of the camera.
    pub fn project(&self, p: [f32; 3]) -> Option<Pos2> {
        let (rect, m) = self.last;
        let x = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12];
        let y = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13];
        let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
        if w <= 1e-6 {
            return None;
        }
        Some(pos2(
            rect.center().x + x / w * rect.width() / 2.0,
            rect.center().y - y / w * rect.height() / 2.0,
        ))
    }

    /// The matrix of the camera with depths that hold the scene.
    fn view_proj(&self, aspect: f32) -> [f32; 16] {
        let (low, high) = self.data.bounds;
        let size = (0..3).fold(1.0, |size: f32, i| size.max(high[i] - low[i]));
        let (near, far) = self.camera.depths(size);
        self.camera.view_proj(aspect, near, far)
    }

    /// The visible component at a point of the view.
    fn pick(&mut self, rect: Rect, filter: &Filter, at: Pos2) -> Option<usize> {
        if !filter.shown.components {
            return None;
        }
        if self.shows_materials() {
            return self.part_of_region(rect, filter, at);
        }
        let key = if self.surroundings == Surroundings::Solid {
            // The next frame of a field changes nothing then.
            self.solid_key(rect, filter, at)
        } else {
            self.pick_key(rect, filter, at)
        };
        if let Some(part) = self.last_pick.get(&key) {
            return part;
        }
        #[cfg(test)]
        {
            self.picks += 1;
        }
        let (o, d) = self.ray_at(rect, at);
        let (o, d) = (o.map(f64::from), d.map(f64::from));
        let (frame, data) = (self.field_frame(1.0), Arc::clone(&self.data));
        let part = frame.pick_component(&data, filter, self.picker(), o, d);
        self.last_pick.put(key, part)
    }

    /// What an answer about a point of the view depends on.
    fn pick_key(&mut self, rect: Rect, filter: &Filter, at: Pos2) -> PickKey {
        PickKey {
            setting: Some(self.setting()),
            ..self.solid_key(rect, filter, at)
        }
    }

    /// The same for what is found as if all of the scene were solid ([`Self::solid`]).
    fn solid_key(&mut self, rect: Rect, filter: &Filter, at: Pos2) -> PickKey {
        PickKey {
            at,
            rect,
            camera: self.camera,
            filter: filter.clone(),
            generation: self.data.generation,
            cut: self.cuts.serial,
            materials: self.material_serial(),
            highlight: self.highlight_serial,
            setting: None,
        }
    }

    /// The ray of a point of the view, which lies in `rect`.
    fn ray_at(&self, rect: Rect, at: Pos2) -> ([f32; 3], [f32; 3]) {
        let ndc = [
            (at.x - rect.center().x) / (rect.width() / 2.0),
            (rect.center().y - at.y) / (rect.height() / 2.0),
        ];
        self.camera.ray(ndc, rect.width() / rect.height())
    }

    /// Draws the view filling the available space, highlighting `selected` components.
    pub fn show(&mut self, ui: &mut Ui, selected: &BTreeSet<usize>) -> Scene3dEvents {
        self.show_with(ui, selected, &[])
    }

    /// [`Self::show`] with markers over the scene. Later ones lie over earlier ones.
    pub fn show_with(
        &mut self,
        ui: &mut Ui,
        selected: &BTreeSet<usize>,
        overlays: &[Overlay3d],
    ) -> Scene3dEvents {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let mut ev = Scene3dEvents {
            response: Some(response.clone()),
            ..Scene3dEvents::default()
        };
        if rect.width() < 2.0 || rect.height() < 2.0 {
            return ev;
        }
        ev.plane_dragged = self.drag_handle(ui, rect);
        self.follow_turn(ui);
        self.click_cube(ui, rect);
        let aspect = rect.width() / rect.height();
        if !self.fitted {
            self.frame(aspect);
        }
        if response.clicked() {
            response.request_focus();
        }
        let is_captured = self.edit_input(ui, rect, &response);
        if !is_captured {
            self.navigate(rect, &response);
        }
        // Faces and edges are chosen then, and no components.
        let is_choosing = self.is_aligning() || self.is_measuring();
        if (self.cuts).update(self.clip.as_ref(), &self.data, self.net.as_deref()) {
            // The rest of a large scene is cut in the next frames.
            ui.ctx().request_repaint();
        }
        let filter = self.filter();
        // Not while the view turns or moves under the pointer, as in the 2D view.
        if let Some(p) = response.hover_pos()
            && !response.dragged()
            && !is_captured
            && !is_choosing
        {
            ev.hovered = self.pick(rect, &filter, p);
            ev.probe = self.probe(rect, &filter, p);
            ev.vector = self.vector(rect, &filter, p);
            ev.mark = self.mark(rect, &filter, p);
        }
        if let Some(p) = response.interact_pointer_pos()
            && !is_captured
            && !is_choosing
        {
            if response.clicked() {
                ev.clicked = Some(self.pick(rect, &filter, p));
                ev.probe_clicked = self.probe(rect, &filter, p);
                ev.vector_clicked = self.vector(rect, &filter, p);
                ev.additive =
                    ui.input(|i| i.modifiers.command || i.modifiers.ctrl || i.modifiers.shift);
            }
            if response.double_clicked() {
                ev.double_clicked = self.pick(rect, &filter, p);
            }
        }

        let vp = self.view_proj(aspect);
        self.last = (rect, vp);
        if !is_captured && !is_choosing {
            let pointer = response.hover_pos().filter(|_| !response.dragged());
            let click = (response.interact_pointer_pos()).filter(|_| response.clicked());
            self.material_events(rect, &filter, pointer, click, &mut ev);
        }
        if !is_captured && (self.is_aligning() || !self.is_measuring()) {
            self.edit_pointer(rect, &filter, &response);
        }
        // Also while a part is dragged, so that its dimensions follow it.
        self.sort_out();
        if !is_captured {
            self.measure_pointer(ui, rect, &filter, &response);
        }
        ui.painter().rect_filled(rect, 0.0, self.background);
        if response.clicked()
            && !is_captured
            && !is_choosing
            && let Some(p) = response.interact_pointer_pos()
        {
            ev.pin_clicked = self.pin_at(p, rect, &filter);
        }
        self.selected = Arc::new(selected.clone());
        let fields = self.field_frame(ui.ctx().pixels_per_point());
        let vectors = self.vector_frame(rect, &filter);
        let data = self.data.clone();
        let net = self.net.clone().filter(|n| !n.meshes.is_empty());
        let look = self.look();
        let gpu = self.gpu.clone();
        let selected = Arc::clone(&self.selected);
        let (_, fwd, _, _) = self.camera.basis();
        let eye = self.camera.viewpoint();
        let ctx = ui.ctx().clone();
        let drawn = filter.clone();
        let cb = egui_glow::CallbackFn::new(move |_info, painter| {
            if let Ok(mut g) = gpu.lock() {
                let failed = g.failed;
                let before = (g.fields.is_unavailable(), g.vectors.is_unavailable());
                g.paint(
                    painter.gl(),
                    &data,
                    net.as_deref(),
                    look,
                    &vp,
                    &selected,
                    &drawn,
                    &fields,
                    &vectors,
                    eye,
                    fwd,
                );
                let after = (g.fields.is_unavailable(), g.vectors.is_unavailable());
                if g.failed != failed || after != before {
                    // Let the host see [`Self::unavailable`] on an idle screen too.
                    ctx.request_repaint();
                }
            }
        });
        ui.painter().add(egui::PaintCallback {
            rect,
            callback: Arc::new(cb),
        });
        self.paint_handle(&ui.painter_at(rect), rect);
        self.paint_profile(&ui.painter_at(rect), &filter);
        self.paint_pins(&ui.painter_at(rect), rect, &filter);
        self.paint_interfaces(&ui.painter_at(rect), &filter);
        self.paint_scale_bar(&ui.painter_at(rect), rect);
        self.paint_editing(&ui.painter_at(rect), rect);
        ev.assembly = std::mem::take(&mut self.assembly_events);
        self.paint_measurements(&ui.painter_at(rect), rect);
        ev.measure = std::mem::take(&mut self.measuring.events);
        self.paint_cube(ui, rect);
        let placed: Vec<_> = overlays.iter().map(|o| self.place_overlay(o)).collect();
        let top_at = |p: Pos2| {
            let hit = |o: &Option<marks::Placed>| o.as_ref().is_some_and(|o| o.is_hit(p));
            placed.iter().rposition(hit)
        };
        // A finger is gone from the view in the frame in which its tap ends.
        let tapped = || {
            response
                .interact_pointer_pos()
                .filter(|_| response.clicked())
        };
        if let Some(p) = response.hover_pos().or_else(tapped) {
            ev.overlay = top_at(p);
            ev.pointer = self.board_point_at(p);
        }
        if response.secondary_clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            ev.context = Some(SceneContext {
                point: self.board_point_at(p),
                component: self.pick(rect, &filter, p),
                overlay: top_at(p),
            });
        }
        let painter = ui.painter_at(rect);
        for (i, (overlay, placed)) in overlays.iter().zip(&placed).enumerate() {
            if let Some(placed) = placed {
                placed.paint(&painter, overlay, ev.overlay == Some(i));
            }
        }
        ev
    }
}

/// How far [`Scene3dView::dim`] fades the rest of the scene by default while nets are
/// highlighted (half way to the background).
pub const NET_FADE: f32 = 0.5;

/// The 2D view's net highlight colour.
const NET_COLOR: Color32 = Color32::from_rgb(0xff, 0x8b, 0x24);

/// How the scene is drawn, with colours in sRGB.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    /// The net's colour and how much of it replaces the copper's own.
    tint: [f32; 4],
    /// The background and how far the rest of the scene fades toward it.
    fade: [f32; 4],
    /// The scene is drawn as lines.
    wireframe: bool,
    /// The instance that is selected in assembly editing.
    instance: Option<u32>,
}

/// Colour of a selected instance and how much of it replaces its own colours: enough to tell it from
/// a copy beside it, and its parts can still be told apart.
const INSTANCE_TINT: [f32; 4] = [0.30, 0.76, 1.0, 0.30];

impl Look {
    fn new(net: Color32, background: Color32, dim: Option<f32>) -> Self {
        let rgb = |c: Color32| [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
        let [r, g, b] = rgb(net);
        let [br, bg, bb] = rgb(background);
        Self {
            tint: [r, g, b, 0.8],
            fade: [br, bg, bb, dim.map_or(0.0, |d| d.clamp(0.0, 1.0))],
            wireframe: false,
            instance: None,
        }
    }

    /// `(tint, fade)` for a mesh of the board (`net` false) or of the net.
    fn of(&self, net: bool) -> ([f32; 4], [f32; 4]) {
        if net {
            (self.tint, [0.0; 4])
        } else {
            ([0.0; 4], self.fade)
        }
    }

    /// The tint of a mesh of the scene. One that is `painted` in the colour of its material keeps that,
    /// to be found in the legend; the box and the handles tell what is selected then.
    fn instance_tint(&self, m: &CpuMesh, painted: bool) -> [f32; 4] {
        if self.instance == Some(m.id.instance) && !painted {
            INSTANCE_TINT
        } else {
            [0.0; 4]
        }
    }

    /// The colour of the lines of a mesh, faded like the rest of the scene. `None` for a mesh
    /// drawn as faces.
    fn lines(&self, m: &CpuMesh, color: [f32; 4]) -> Option<[f32; 3]> {
        if !is_drawn_as_lines(self.wireframe, m) {
            return None;
        }
        let [r, g, b, amount] = self.fade;
        let mut ink = wire::ink(color, [r, g, b]);
        for (c, back) in ink.iter_mut().zip([r, g, b]) {
            *c += (back - *c) * amount;
        }
        Some(ink)
    }

    /// Whether a mesh of the scene is not drawn at all.
    fn leaves_out(&self, m: &CpuMesh) -> bool {
        is_left_out(self.wireframe, m)
    }

    /// How a mesh is shaded: its own surface, except that a highlighted net's copper under
    /// solder mask and its plated finish are drawn as bare copper, so the whole net shows
    /// in one clear colour.
    fn surface(m: &CpuMesh, net: bool) -> (Surface, [f32; 2], [f32; 4]) {
        if net
            && matches!(
                m.surface,
                Surface::CoveredCopper | Surface::Gold | Surface::Tin
            )
        {
            (Surface::Copper, COPPER_FINISH, COPPER_COLOR)
        } else {
            (m.surface, [m.metallic, m.roughness], m.color)
        }
    }
}

/// Bare copper as pcb-scene3d's `copper` material: sRGB colour, metallic and roughness.
const COPPER_COLOR: [f32; 4] = [
    0xc5 as f32 / 255.0,
    0x76 as f32 / 255.0,
    0x40 as f32 / 255.0,
    1.0,
];
const COPPER_FINISH: [f32; 2] = [0.84, 0.36];

// Each selected placement gets its own diffuse and emissive colours in sRGB.
// The source material can be shared by many placements. The alpha stays the material's own,
// which also decides the pass it is drawn in: a lens stays a lens, an invisible model invisible.
fn material(mesh: &CpuMesh, selected: &BTreeSet<usize>) -> ([f32; 4], [f32; 3]) {
    if mesh.component.is_some_and(|i| selected.contains(&i)) {
        (
            [166.0 / 255.0, 77.0 / 255.0, 1.0, mesh.color[3]],
            [48.0 / 255.0, 9.0 / 255.0, 76.0 / 255.0],
        )
    } else {
        (mesh.color, [0.0; 3])
    }
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn a_net_highlight_tints_its_copper_and_fades_the_rest() {
        let look = Look::new(NET_COLOR, Color32::from_rgb(0, 0, 255), Some(0.5));
        let (tint, fade) = look.of(false);
        let bits = |v: f32| v.to_bits();
        assert_eq!(bits(tint[3]), bits(0.0));
        assert_eq!(fade.map(bits), [0.0, 0.0, 1.0, 0.5].map(bits));
        let (tint, fade) = look.of(true);
        assert_eq!(bits(fade[3]), bits(0.0));
        assert!((tint[0] - 1.0).abs() < 1e-6 && tint[3] > 0.0);
        // No net, no fade; the amount is clamped.
        assert_eq!(
            bits(Look::new(NET_COLOR, Color32::BLACK, None).fade[3]),
            bits(0.0)
        );
        assert_eq!(
            bits(Look::new(NET_COLOR, Color32::BLACK, Some(3.0)).fade[3]),
            bits(1.0)
        );
    }

    #[test]
    fn a_highlighted_net_without_copper_fades_the_rest() {
        let mut view = Scene3dView::new(Arc::default());
        let fade = |v: &Scene3dView| v.look().fade[3].to_bits();
        assert_eq!(fade(&view), 0.0_f32.to_bits());
        view.set_net_overlay(Some(Arc::default()));
        assert_eq!(fade(&view), NET_FADE.to_bits());
        view.set_net_overlay(None);
        assert_eq!(fade(&view), 0.0_f32.to_bits());
    }

    #[test]
    fn a_nets_copper_under_mask_and_finish_is_shaded_like_bare_copper() {
        let mut covered = mesh(None, 0.0);
        covered.surface = Surface::CoveredCopper;
        covered.color = [0.1, 0.5, 0.2, 1.0];
        let mut exposed = mesh(None, 0.0);
        exposed.surface = Surface::Copper;
        exposed.color = COPPER_COLOR;
        exposed.metallic = COPPER_FINISH[0];
        exposed.roughness = COPPER_FINISH[1];
        assert_eq!(Look::surface(&covered, true), Look::surface(&exposed, true));
        let mut gold = mesh(None, 0.0);
        gold.surface = Surface::Gold;
        assert_eq!(Look::surface(&gold, true), Look::surface(&exposed, true));
        // The board's own coating keeps its look.
        assert_eq!(Look::surface(&covered, false).0, Surface::CoveredCopper);
    }

    /// PV-MAT-4.1, PV-ASM-3.1
    #[test]
    fn a_selected_instance_keeps_the_colours_of_its_materials() {
        let mut look = Look::new(NET_COLOR, Color32::BLACK, None);
        look.instance = Some(0);
        let part = mesh(Some(1), 0.0);
        assert_eq!(look.instance_tint(&part, false), INSTANCE_TINT);
        assert_eq!(look.instance_tint(&part, true), [0.0; 4]);
        look.instance = Some(1);
        assert_eq!(look.instance_tint(&part, false), [0.0; 4]);
    }

    /// PV-V3D-4.5: the board's body and the visible models are drawn as lines, faded with the scene. What is on
    /// and in the board is left out.
    #[test]
    fn a_wireframe_is_of_the_board_and_the_models() {
        let part = mesh(Some(1), 0.0);
        let mut view = Scene3dView::new(Arc::default());
        assert_eq!(view.look().lines(&part, part.color), None);
        view.wireframe = true;
        let lines = view.look().lines(&part, part.color);
        assert!(lines.is_some());
        for (surface, is_drawn) in [
            (Surface::Model, true),
            (Surface::Laminate, true),
            (Surface::FlexLaminate, true),
            (Surface::Mask, false),
            (Surface::Copper, false),
            (Surface::Silkscreen, false),
        ] {
            let mut board = mesh(None, 0.0);
            board.surface = surface;
            assert_eq!(view.look().lines(&board, board.color).is_some(), is_drawn);
            assert_eq!(view.look().leaves_out(&board), !is_drawn);
        }
        let mut invisible = mesh(Some(1), 0.0);
        invisible.color[3] = 0.0;
        assert_eq!(view.look().lines(&invisible, invisible.color), None);
        view.set_net_overlay(Some(Arc::default()));
        assert!(view.look().lines(&part, part.color) < lines, "faded");
    }

    fn mesh(component: Option<usize>, x: f32) -> CpuMesh {
        CpuMesh {
            id: MeshId::default(),
            name: "".into(),
            component,
            layer: component.map_or(SceneLayer::Board, |_| SceneLayer::Models),
            requires: None,
            bounds: ([x, 0.0, 0.0], [x + 1.0, 1.0, 1.0]),
            color: [0.2, 0.8, 0.1, 1.0],
            surface: Surface::Model,
            metallic: 0.0,
            roughness: 0.5,
            vertices: Arc::default(),
            indices: Arc::default(),
            transform: m32(&pcb_scene3d::math::IDENTITY),
        }
    }

    #[test]
    fn replacing_layers_preserves_fit_camera_and_gpu_handle() {
        let original = Arc::new(Scene3dData::default());
        let mut view = Scene3dView::new(original.clone());
        let gpu = view.gpu.clone();
        view.fitted = true;
        view.camera.yaw = 72.0;
        view.camera.distance = 5.0;
        let next = Arc::new(original.filtered(|_| false));
        view.set_data(next.clone());
        assert!(Arc::ptr_eq(&next, view.data()));
        assert!(Arc::ptr_eq(&gpu, &view.gpu));
        assert!(view.fitted);
        assert!((view.camera.yaw - 72.0).abs() < f32::EPSILON);
        assert!((view.camera.distance - 5.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_view_whose_shaders_do_not_build_is_unavailable() {
        let view = Scene3dView::new(Arc::default());
        assert!(!view.unavailable());
        // What the paint callback leaves behind.
        view.gpu.lock().unwrap().failed = true;
        assert!(view.unavailable());
    }

    #[test]
    fn selection_replaces_only_the_chosen_placement_and_restores_on_clear() {
        let one = mesh(Some(1), 1.0);
        let two = mesh(Some(2), 2.0);
        let selected = BTreeSet::from([1]);
        let (purple, emission) = material(&one, &selected);
        assert_eq!(
            purple.map(|c| (c * 255.0).round() as u8),
            [0xa6, 0x4d, 0xff, 0xff]
        );
        assert_eq!(
            emission.map(|c| (c * 255.0).round() as u8),
            [0x30, 0x09, 0x4c]
        );
        assert_eq!(material(&two, &selected), (two.color, [0.0; 3]));
        assert_eq!(material(&one, &BTreeSet::new()), (one.color, [0.0; 3]));
        let board = mesh(None, 0.0);
        assert_eq!(material(&board, &selected), (board.color, [0.0; 3]));
    }

    #[test]
    fn the_copper_shows_without_the_board() {
        let board = |surface| CpuMesh {
            surface,
            ..mesh(None, 0.0)
        };
        let copper = [Surface::Copper, Surface::Gold, Surface::Tin].map(board);
        let rest = [
            Surface::Laminate,
            Surface::FlexLaminate,
            Surface::Mask,
            Surface::CoveredCopper,
            Surface::Silkscreen,
            Surface::SolderPaste,
        ]
        .map(board);
        // A model with a copper colour is still a component.
        let part = CpuMesh {
            surface: Surface::Copper,
            ..mesh(Some(1), 0.0)
        };
        for (components, board, copper_shown) in [
            (true, false, true),
            (false, true, false),
            (false, false, true),
        ] {
            let shown = Shown {
                components,
                board,
                copper: copper_shown,
            };
            assert!(copper.iter().all(|m| shown.has(m) == copper_shown));
            assert!(rest.iter().all(|m| shown.has(m) == board));
            assert_eq!(shown.has(&part), components);
        }
    }

    #[test]
    fn placements_of_one_model_share_one_gpu_buffer() {
        // S3-8: two placements with pointer-equal buffers upload once; a mesh with its own
        // buffers gets its own entry, and resident buffers are not uploaded again.
        let shared = CpuMesh {
            vertices: Arc::from(vec![0.0; 6]),
            indices: Arc::from(vec![0, 0, 0]),
            ..mesh(Some(1), 0.0)
        };
        let other = CpuMesh {
            vertices: Arc::from(vec![1.0; 6]),
            indices: Arc::from(vec![0, 0, 0]),
            ..mesh(Some(3), 0.0)
        };
        let placed = CpuMesh {
            component: Some(2),
            ..shared.clone()
        };
        let meshes = [shared, placed, other];
        let plan = upload_plan(&meshes, |_| false);
        assert_eq!(plan.create, [0, 2]);
        assert_eq!(plan.keep.len(), 2);
        assert_eq!(plan.order[0], plan.order[1]);
        let again = upload_plan(&meshes, |k| *k == plan.order[0]);
        assert_eq!(again.create, [2]);
    }

    #[test]
    fn meshes_edited_by_hand_are_uploaded_again() {
        let own = |x: f32| CpuMesh {
            vertices: Arc::from(vec![x; 6]),
            indices: Arc::from(vec![0, 0, 0]),
            ..mesh(None, x)
        };
        let scene = Scene3dData {
            meshes: vec![own(0.0), own(1.0)],
            ..Default::default()
        };
        let net = Scene3dData {
            meshes: vec![own(2.0)],
            ..Default::default()
        };
        assert!(
            !same_buffers(&[], &scene, None, &[]),
            "a scene made by hand"
        );
        let order = upload_plan(scene.meshes.iter().chain(&net.meshes), |_| false).order;
        assert!(same_buffers(&order, &scene, Some(&net), &[]));
        assert!(!same_buffers(&order, &scene, None, &[]));
        let mut edited = scene;
        edited.meshes.remove(0);
        assert!(!same_buffers(&order, &edited, Some(&net), &[]));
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
}

/// Identity of a mesh's shared vertex and index buffers: placements of one model have
/// the same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct BufferKey(usize, usize);

impl BufferKey {
    pub(crate) fn of(m: &CpuMesh) -> Self {
        Self(
            Arc::as_ptr(&m.vertices).cast::<f32>().addr(),
            Arc::as_ptr(&m.indices).cast::<u32>().addr(),
        )
    }
}

/// What a GPU upload of a scene does, decided without a GL context.
#[derive(Debug, Default, PartialEq)]
struct UploadPlan {
    /// Buffer key of every mesh, in scene order.
    order: Vec<BufferKey>,
    /// Keys the scene uses; resident buffers with other keys are freed.
    keep: std::collections::HashSet<BufferKey>,
    /// One mesh index per distinct buffer pair that is not resident yet.
    create: Vec<usize>,
}

fn upload_plan<'a>(
    meshes: impl IntoIterator<Item = &'a CpuMesh>,
    resident: impl Fn(&BufferKey) -> bool,
) -> UploadPlan {
    let mut plan = UploadPlan::default();
    for (i, m) in meshes.into_iter().enumerate() {
        let key = BufferKey::of(m);
        plan.order.push(key);
        if plan.keep.insert(key) && !resident(&key) {
            plan.create.push(i);
        }
    }
    plan
}

/// Every mesh of a frame: those of the scene, then the overlay's, then the cut faces.
fn all<'a>(
    data: &'a Scene3dData,
    net: Option<&'a Scene3dData>,
    caps: &'a [cut::Cap],
) -> impl Iterator<Item = &'a CpuMesh> {
    let overlay = net.into_iter().flat_map(|n| &n.meshes);
    let faces = caps.iter().filter_map(cut::Cap::mesh);
    data.meshes.iter().chain(overlay).chain(faces)
}

/// Whether `order` still is the buffers of [`all`] meshes. Meshes
/// can be edited in place, so the scene's generation alone does not tell.
fn same_buffers(
    order: &[BufferKey],
    data: &Scene3dData,
    net: Option<&Scene3dData>,
    caps: &[cut::Cap],
) -> bool {
    let meshes = all(data, net, caps);
    meshes.map(BufferKey::of).eq(order.iter().copied())
}

pub(crate) use gl::{Orphan, abandon, free_orphans};

/// Whether a box lies wholly beyond one side of what a view-projection matrix shows. A box that
/// is not finite is taken to be in view.
pub(crate) fn out_of_view(vp: &[f32; 16], (low, high): &([f32; 3], [f32; 3])) -> bool {
    // For each side, how far the corner nearest to it is inside, in clip coordinates.
    let row = |r: usize| [vp[r], vp[4 + r], vp[8 + r], vp[12 + r]];
    let w = row(3);
    [0, 1, 2].into_iter().map(row).any(|axis| {
        [1.0, -1.0].into_iter().any(|sign| {
            let side = [0, 1, 2, 3].map(|i| w[i] + sign * axis[i]);
            let best = [0, 1, 2].map(|i| (side[i] * low[i]).max(side[i] * high[i]));
            best[0] + best[1] + best[2] + side[3] < 0.0
        })
    })
}

/// The meshes to draw: those that are shown and can be seen, each with its place in [`all`].
fn drawn<'a>(
    data: &'a Scene3dData,
    net: Option<&'a Scene3dData>,
    caps: &'a [cut::Cap],
    filter: &Filter,
    vp: &[f32; 16],
) -> Vec<(usize, &'a CpuMesh)> {
    all(data, net, caps)
        .enumerate()
        .filter(|(_, m)| filter.has(m) && !out_of_view(vp, &m.bounds))
        .collect()
}

#[expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]
mod gl {
    //! OpenGL resources. glow's calls are `unsafe` because they talk to the driver directly.

    use std::collections::{BTreeSet, HashMap};
    use std::sync::{Arc, Weak};

    use egui_glow::glow::{self, HasContext as _};

    use super::{BufferKey, Scene3dData, upload_plan};
    use crate::field::Surroundings;
    use crate::field::gpu::FieldGpu;
    use crate::field::vectors::gpu::VectorGpu;
    use crate::glsl::ContextId;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Pass {
        Opaque,
        Film,
        Translucent,
    }

    impl Pass {
        /// `presence` is how much of the mesh is seen. Without its own surface, in one colour, it is
        /// as opaque as that.
        fn of(m: &super::CpuMesh, presence: f32, is_painted: bool) -> Self {
            if presence < 1.0 {
                Self::Translucent
            } else if is_painted {
                Self::Opaque
            } else if m.surface == super::Surface::FlexLaminate {
                Self::Film
            } else if m.surface == super::Surface::Model && m.color[3] < 0.999 {
                Self::Translucent
            } else {
                Self::Opaque
            }
        }

        /// What a mesh is compared with by depth. A field has the depth of the mesh it is on, and was
        /// drawn before a see-through one: that is left out where its field is.
        fn depth(self, is_under: bool) -> u32 {
            match self {
                Self::Film | Self::Translucent if is_under => glow::LESS,
                Self::Opaque | Self::Film | Self::Translucent => glow::LEQUAL,
            }
        }

        /// The side that each drawing of a mesh leaves out, where the pass changes it. The far wall
        /// of a translucent body comes before the near one: what is blended last is on top, and
        /// its triangles have no order of their own.
        fn hidden(self) -> &'static [Option<u32>] {
            match self {
                Self::Opaque | Self::Film => &[None],
                Self::Translucent => &[Some(glow::FRONT), Some(glow::BACK)],
            }
        }
    }

    struct Uploaded {
        // Held so the allocation, and with it the key's addresses, stays unique while the
        // GL objects exist.
        _vertices: Weak<[f32]>,
        _indices: Weak<[u32]>,
        vao: glow::VertexArray,
        vbo: glow::Buffer,
        ebo: glow::Buffer,
        count: i32,
        /// Bytes of both buffers.
        size: usize,
        /// The index buffer of the triangles' edges and its length, made when first drawn.
        lines: Option<(glow::Buffer, i32)>,
    }

    /// Some of the triangles of an uploaded mesh.
    struct Slice {
        // Keeps the address from being that of another list.
        list: Weak<[u32]>,
        ebo: glow::Buffer,
        count: i32,
    }

    /// Which triangles are drawn: all, or those of a slice.
    #[derive(Clone, Copy)]
    struct Range {
        ebo: Option<glow::Buffer>,
        count: i32,
    }

    impl Uploaded {
        /// Draws triangles, once for each side that is left out.
        fn draw(&self, gl: &glow::Context, range: Range, hidden: &[Option<u32>]) {
            unsafe {
                gl.bind_vertex_array(Some(self.vao));
                if range.ebo.is_some() {
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, range.ebo);
                }
                for side in hidden {
                    if let Some(side) = side {
                        gl.cull_face(*side);
                    }
                    gl.draw_elements(glow::TRIANGLES, range.count, glow::UNSIGNED_INT, 0);
                }
                if range.ebo.is_some() {
                    // The vertex array remembers its index buffer: give it all triangles back.
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ebo));
                }
            }
        }

        /// Draws the edges of `m`'s triangles.
        fn draw_lines(&mut self, gl: &glow::Context, m: &super::CpuMesh) {
            unsafe {
                gl.bind_vertex_array(Some(self.vao));
                if self.lines.is_none()
                    && let Ok(buffer) = gl.create_buffer()
                {
                    let edges = if super::is_laminate(m) {
                        super::wire::outline(&m.vertices, &m.indices)
                    } else {
                        super::wire::edges(&m.indices)
                    };
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffer));
                    gl.buffer_data_u8_slice(
                        glow::ELEMENT_ARRAY_BUFFER,
                        bytemuck::cast_slice(&edges),
                        glow::STATIC_DRAW,
                    );
                    self.lines = Some((buffer, edges.len() as i32));
                }
                if let Some((buffer, count)) = self.lines {
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffer));
                    gl.draw_elements(glow::LINES, count, glow::UNSIGNED_INT, 0);
                }
                // The vertex array remembers its index buffer: give it the triangles back.
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ebo));
            }
        }
    }

    /// Where the program keeps its uniforms, looked up once: each lookup is a string
    /// comparison in the driver, or a call out of WebAssembly.
    #[derive(Clone, Default)]
    struct Uniforms {
        vp: Option<glow::UniformLocation>,
        view: Option<glow::UniformLocation>,
        eye: Option<glow::UniformLocation>,
        surface: Option<glow::UniformLocation>,
        finish: Option<glow::UniformLocation>,
        model: Option<glow::UniformLocation>,
        normal: Option<glow::UniformLocation>,
        color: Option<glow::UniformLocation>,
        emissive: Option<glow::UniformLocation>,
        tint: Option<glow::UniformLocation>,
        fade: Option<glow::UniformLocation>,
        ghost: Option<glow::UniformLocation>,
        gaps: Option<glow::UniformLocation>,
        clip: Option<glow::UniformLocation>,
        pattern: Option<glow::UniformLocation>,
        period: Option<glow::UniformLocation>,
    }

    impl Uniforms {
        fn of(gl: &glow::Context, program: glow::Program) -> Self {
            let at = |name: &str| unsafe { gl.get_uniform_location(program, name) };
            Self {
                vp: at("u_vp"),
                view: at("u_view"),
                eye: at("u_eye"),
                surface: at("u_surface"),
                finish: at("u_finish"),
                model: at("u_model"),
                normal: at("u_normal"),
                color: at("u_color"),
                emissive: at("u_emissive"),
                tint: at("u_tint"),
                fade: at("u_fade"),
                ghost: at("u_ghost"),
                gaps: at("u_gaps"),
                clip: at("u_clip"),
                pattern: at("u_pattern"),
                period: at("u_period"),
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Gpu {
        /// The context the objects below were made in, none before the first paint.
        context: Option<ContextId>,
        program: Option<glow::Program>,
        uniforms: Uniforms,
        /// The shaders do not build here, so the view stays empty.
        pub(super) failed: bool,
        /// Generations of the scene and of the net overlay last uploaded.
        generation: (u64, u64),
        /// One set of GL objects per distinct CPU buffer pair: placements of one model
        /// share them and differ only in `u_model`.
        buffers: HashMap<BufferKey, Uploaded>,
        /// The buffers of each mesh of the scene last uploaded, in scene order, then those
        /// of the net overlay.
        order: Vec<BufferKey>,
        /// Bytes of positions and triangles given to the driver.
        pub(super) uploaded: u64,
        /// The triangles of the parts of divided meshes, by the address of the list.
        slices: HashMap<usize, Slice>,
        pub(super) fields: FieldGpu,
        pub(super) vectors: VectorGpu,
    }

    // SAFETY: raw GL handles are plain integers or JS objects owned by the one GL context; they are
    // only touched from the paint callback, on the thread that owns the context.
    unsafe impl Send for Gpu {}

    /// A GL object of a dropped view, freed by the next paint on its context.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Orphan {
        /// A mesh's vertex array and its vertex and index buffers.
        Mesh(glow::VertexArray, glow::Buffer, glow::Buffer),
        /// A buffer of its own, such as the edges of a mesh or the values of a field.
        Buffer(glow::Buffer),
        /// A vertex array whose buffers are listed apart.
        Array(glow::VertexArray),
        /// A texture.
        Texture(glow::Texture),
        /// A view's shader program.
        Program(glow::Program),
    }

    /// GL objects of dropped 3D views with the context they belong to. glow handles are
    /// plain ids, so a view cannot free them when it drops (it has no context then); the
    /// next 3D paint, or 2D GPU paint, on that context does.
    static ORPHANS: std::sync::Mutex<Vec<(ContextId, Orphan)>> = std::sync::Mutex::new(Vec::new());

    /// Removes and returns the orphans of `context`, and forgets those whose context is gone:
    /// they went with it.
    pub(super) fn take_orphans(context: &ContextId) -> Vec<Orphan> {
        let Ok(mut all) = ORPHANS.lock() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        all.retain(|(c, o)| {
            let here = c == context;
            if here {
                out.push(*o);
            }
            !here && c.is_alive()
        });
        out
    }

    /// Leaves objects of `context` to its next paint.
    pub(crate) fn abandon(context: &ContextId, objects: impl IntoIterator<Item = Orphan>) {
        if let Ok(mut all) = ORPHANS.lock() {
            all.extend(objects.into_iter().map(|o| (context.clone(), o)));
        }
    }

    /// Frees the objects that dropped 3D views left in `gl`.
    pub(crate) fn free_orphans(gl: &Arc<glow::Context>) {
        for o in take_orphans(&ContextId::of(gl)) {
            unsafe {
                match o {
                    Orphan::Mesh(vao, vbo, ebo) => {
                        gl.delete_vertex_array(vao);
                        gl.delete_buffer(vbo);
                        gl.delete_buffer(ebo);
                    }
                    Orphan::Buffer(buffer) => gl.delete_buffer(buffer),
                    Orphan::Array(array) => gl.delete_vertex_array(array),
                    Orphan::Texture(texture) => gl.delete_texture(texture),
                    Orphan::Program(p) => gl.delete_program(p),
                }
            }
        }
    }

    impl Drop for Gpu {
        /// Hands every GL object to the next paint on the same context. Runs once the view
        /// and the paint callbacks that shared this `Gpu` are gone.
        fn drop(&mut self) {
            let objects: Vec<Orphan> = self
                .buffers
                .drain()
                .flat_map(|(_, up)| {
                    let lines = up.lines.map(|(buffer, _)| Orphan::Buffer(buffer));
                    std::iter::once(Orphan::Mesh(up.vao, up.vbo, up.ebo)).chain(lines)
                })
                .chain(self.slices.drain().map(|(_, s)| Orphan::Buffer(s.ebo)))
                .chain(self.program.take().map(Orphan::Program))
                .collect();
            let Some(context) = self.context.take() else {
                return;
            };
            abandon(&context, objects);
        }
    }

    const VS: &str = include_str!("scene3d/scene.vert");
    const FS: &str = concat!(
        include_str!("scene3d/clip.glsl"),
        include_str!("scene3d/scene.frag")
    );

    impl Gpu {
        /// Bytes of the vertices and indices.
        pub(super) fn scene_size(&self) -> usize {
            let size = |up: &Uploaded| up.size + up.lines.map_or(0, |(_, n)| n as usize * 4);
            let slices = self.slices.values().map(|s| s.count as usize * 4);
            self.buffers.values().map(size).chain(slices).sum()
        }

        /// The triangles to draw of a mesh with `count` indices. `None` when the driver has no room
        /// for a slice.
        fn range(
            &mut self,
            gl: &glow::Context,
            list: Option<&Arc<[u32]>>,
            count: i32,
        ) -> Option<Range> {
            let Some(list) = list else {
                return Some(Range { ebo: None, count });
            };
            let key = Arc::as_ptr(list).cast::<u32>().addr();
            if !self.slices.contains_key(&key) {
                let ebo = unsafe {
                    // Not into the vertex array that is bound.
                    gl.bind_vertex_array(None);
                    let ebo = gl.create_buffer().ok()?;
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
                    let bytes = bytemuck::cast_slice(list);
                    gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
                    ebo
                };
                self.uploaded += 4 * list.len() as u64;
                let slice = Slice {
                    list: Arc::downgrade(list),
                    ebo,
                    count: list.len() as i32,
                };
                self.slices.insert(key, slice);
            }
            let slice = self.slices.get(&key)?;
            Some(Range {
                ebo: Some(slice.ebo),
                count: slice.count,
            })
        }

        /// Frees the slices of maps that are gone. Those of a map that is only switched off stay.
        fn sweep_slices(&mut self, gl: &glow::Context) {
            self.slices.retain(|_, slice| {
                let used = slice.list.strong_count() > 0;
                if !used {
                    unsafe { gl.delete_buffer(slice.ebo) };
                }
                used
            });
        }

        /// Draws the surfaces of the interface looked at over everything, in stripes that leave each
        /// other to be seen.
        fn paint_marked(
            &mut self,
            gl: &glow::Context,
            data: &Scene3dData,
            filter: &super::Filter,
            fields: &super::fields::FieldFrame,
        ) {
            let marked = fields.materials.iter().flat_map(|m| &m.marked);
            let marked: Vec<_> = marked.collect();
            if marked.is_empty() {
                return;
            }
            unsafe {
                gl.clear(glow::DEPTH_BUFFER_BIT);
                gl.uniform_1_f32(self.uniforms.ghost.as_ref(), 1.0);
                gl.uniform_1_f32(self.uniforms.gaps.as_ref(), 0.0);
                gl.uniform_1_i32(self.uniforms.surface.as_ref(), super::Surface::Model as i32);
                gl.uniform_4_f32_slice(self.uniforms.tint.as_ref(), &[0.0; 4]);
                gl.uniform_4_f32_slice(self.uniforms.fade.as_ref(), &[0.0; 4]);
                gl.uniform_3_f32(self.uniforms.emissive.as_ref(), 0.0, 0.0, 0.0);
            }
            for mark in marked {
                let (Some(m), Some(key)) = (
                    data.meshes.get(mark.mesh),
                    self.order.get(mark.mesh).copied(),
                ) else {
                    continue;
                };
                let count = m.indices.len() as i32;
                let Some(range) = self.range(gl, mark.indices.as_ref(), count) else {
                    continue;
                };
                let Some(up) = self.buffers.get(&key).filter(|_| filter.has(m)) else {
                    continue;
                };
                let u = &self.uniforms;
                let [r, g, b, a] = mark.sign.base(None).to_normalized_gamma_f32();
                let planes = super::Clip::equations(fields.cut.of(m));
                unsafe {
                    gl.uniform_1_i32(u.pattern.as_ref(), mark.sign as i32);
                    gl.uniform_1_f32(u.period.as_ref(), mark.period);
                    gl.uniform_4_f32(u.color.as_ref(), r, g, b, a);
                    gl.uniform_4_f32_slice(u.clip.as_ref(), planes.as_flattened());
                    gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &m.transform);
                    let normal = super::normal_matrix(&m.transform);
                    gl.uniform_matrix_3_f32_slice(u.normal.as_ref(), false, &normal);
                }
                up.draw(gl, range, &[None]);
            }
        }

        /// Starts afresh on another context: the objects made so far mean nothing there. They
        /// are left to their own context.
        fn adopt(&mut self, context: ContextId) {
            if self.context.as_ref() != Some(&context) {
                *self = Self::default();
                self.context = Some(context);
            }
        }

        fn program(&mut self, gl: &glow::Context) -> Option<glow::Program> {
            if self.failed {
                return None;
            }
            if let Some(p) = self.program {
                return Some(p);
            }
            self.program = crate::glsl::compile(gl, "3D", VS, FS, &["a_pos", "a_normal"]);
            self.failed = self.program.is_none();
            if let Some(p) = self.program {
                self.uniforms = Uniforms::of(gl, p);
            }
            self.program
        }

        fn upload(
            &mut self,
            gl: &glow::Context,
            data: &Scene3dData,
            net: Option<&Scene3dData>,
            caps: &[super::cut::Cap],
        ) {
            // The overlay and the cut faces have their own buffers, so changing the highlighted net
            // or moving a plane uploads only theirs and keeps the board's resident.
            let meshes: Vec<&super::CpuMesh> = super::all(data, net, caps).collect();
            let plan = upload_plan(meshes.iter().copied(), |k| self.buffers.contains_key(k));
            unsafe {
                // Free what the new scene no longer uses: a layer filter or a replaced
                // scene drops meshes, progressive snapshots keep the earlier ones.
                self.buffers.retain(|key, up| {
                    let keep = plan.keep.contains(key);
                    if !keep {
                        gl.delete_vertex_array(up.vao);
                        gl.delete_buffer(up.vbo);
                        gl.delete_buffer(up.ebo);
                        if let Some((buffer, _)) = up.lines {
                            gl.delete_buffer(buffer);
                        }
                    }
                    keep
                });
                for &i in &plan.create {
                    let m = meshes[i];
                    // A failed upload leaves its meshes undrawn; the rest still draw.
                    let Ok(vao) = gl.create_vertex_array() else {
                        continue;
                    };
                    let Ok(vbo) = gl.create_buffer() else {
                        gl.delete_vertex_array(vao);
                        continue;
                    };
                    let Ok(ebo) = gl.create_buffer() else {
                        gl.delete_vertex_array(vao);
                        gl.delete_buffer(vbo);
                        continue;
                    };
                    gl.bind_vertex_array(Some(vao));
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                    gl.buffer_data_u8_slice(
                        glow::ARRAY_BUFFER,
                        bytemuck::cast_slice(&m.vertices),
                        glow::STATIC_DRAW,
                    );
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
                    gl.buffer_data_u8_slice(
                        glow::ELEMENT_ARRAY_BUFFER,
                        bytemuck::cast_slice(&m.indices),
                        glow::STATIC_DRAW,
                    );
                    let numbers = m.vertices.len() + m.indices.len();
                    self.uploaded += 4 * numbers as u64;
                    gl.enable_vertex_attrib_array(0);
                    gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
                    gl.enable_vertex_attrib_array(1);
                    gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 24, 12);
                    gl.bind_vertex_array(None);
                    self.buffers.insert(
                        BufferKey::of(m),
                        Uploaded {
                            _vertices: Arc::downgrade(&m.vertices),
                            _indices: Arc::downgrade(&m.indices),
                            vao,
                            vbo,
                            ebo,
                            count: m.indices.len() as i32,
                            size: size_of_val(&*m.vertices) + size_of_val(&*m.indices),
                            lines: None,
                        },
                    );
                }
            }
            self.order = plan.order;
            self.generation = (data.generation, net.map_or(0, |n| n.generation));
        }

        #[expect(
            clippy::too_many_arguments,
            reason = "the scene, the camera and what is shown"
        )]
        pub(super) fn paint(
            &mut self,
            gl: &Arc<glow::Context>,
            data: &Scene3dData,
            net: Option<&Scene3dData>,
            look: super::Look,
            vp: &[f32; 16],
            selected: &BTreeSet<usize>,
            filter: &super::Filter,
            fields: &super::fields::FieldFrame,
            vectors: &super::vectors::VectorFrame,
            eye: [f32; 3],
            view_dir: [f32; 3],
        ) {
            free_orphans(gl);
            crate::canvas::gpu::sweep(gl);
            self.adopt(ContextId::of(gl));
            let Some(program) = self.program(gl) else {
                return;
            };
            let caps = fields.cut.caps.as_slice();
            if self.generation != (data.generation, net.map_or(0, |n| n.generation))
                || !super::same_buffers(&self.order, data, net, caps)
            {
                self.upload(gl, data, net, caps);
            }
            self.sweep_slices(gl);
            // While the scene is coloured by material the buffers of the fields wait as they are.
            let materials = fields.materials.as_deref();
            if materials.is_none() {
                self.vectors.begin(gl, &vectors.all());
            }
            unsafe {
                gl.enable(glow::DEPTH_TEST);
                gl.depth_func(glow::LEQUAL);
                gl.depth_mask(true);
                gl.clear_depth_f32(1.0);
                gl.clear(glow::DEPTH_BUFFER_BIT);
                gl.disable(glow::BLEND);
                gl.disable(glow::CULL_FACE);
                gl.use_program(Some(program));
                let u = self.uniforms.clone();
                gl.uniform_matrix_4_f32_slice(u.vp.as_ref(), false, vp);
                gl.uniform_3_f32(u.view.as_ref(), view_dir[0], view_dir[1], view_dir[2]);
                gl.uniform_3_f32(u.eye.as_ref(), eye[0], eye[1], eye[2]);
                let board = data.meshes.len();
                let bodies = board + net.map_or(0, |n| n.meshes.len());
                let mut offset = (0.0, 0.0);
                // Each mesh with its own look or another one. With several materials it comes once for
                // each.
                let pieces = super::drawn(data, net, caps, filter, vp).into_iter();
                let meshes: Vec<_> = pieces
                    .flat_map(|(i, m)| {
                        let cap = i.checked_sub(bodies).and_then(|k| caps.get(k));
                        let on_net = cap.map_or(i >= board, |c| c.on_net);
                        let pieces = if on_net {
                            vec![None]
                        } else {
                            let of = cap.map_or(i, |c| c.of);
                            fields.pieces(of, m, cap.is_some(), look.fade[3])
                        };
                        pieces.into_iter().map(move |piece| (i, m, piece))
                    })
                    .collect();
                // Resolve all opaque copper first. A thin laminate is one optical
                // film, so blend only its near face over the far-side conductors.
                // Translucent models come last, blended without writing depth.
                for pass in [Pass::Opaque, Pass::Film, Pass::Translucent] {
                    match pass {
                        Pass::Opaque => {}
                        Pass::Film => {
                            gl.enable(glow::BLEND);
                            gl.enable(glow::CULL_FACE);
                            gl.cull_face(glow::BACK);
                        }
                        Pass::Translucent => {
                            gl.enable(glow::CULL_FACE);
                            gl.depth_mask(false);
                        }
                    }
                    for (i, m, piece) in &meshes {
                        let (i, m) = (*i, *m);
                        let Some(key) = self.order.get(i).copied() else {
                            continue;
                        };
                        let cap = i.checked_sub(bodies).and_then(|k| caps.get(k));
                        let painted = piece.as_ref().map(|p| p.look);
                        let (color, emission) = match painted {
                            Some(look) => (look.color, [0.0; 3]),
                            None => super::material(m, selected),
                        };
                        let lines = match painted {
                            // Materials are shown on faces.
                            Some(_) if materials.is_some() => None,
                            Some(_) | None => look.lines(m, color),
                        };
                        let on_net = cap.map_or(i >= board, |c| c.on_net);
                        if !on_net && materials.is_none() && look.leaves_out(m) {
                            continue;
                        }
                        if cap.is_some() && lines.is_some() {
                            // A body drawn as lines has no inside to see.
                            continue;
                        }
                        let ghost = match painted {
                            Some(look) => look.presence,
                            None if on_net => 1.0,
                            None => {
                                // A cut face is solid, as that of a clear model is.
                                let own = if cap.is_none() { m.board_alpha() } else { 1.0 };
                                own * fields.presence(cap.map_or(i, |c| c.of), m.id)
                            }
                        };
                        // Lines are opaque, whatever the faces are.
                        let is_flat = lines.is_some() || cap.is_some() || painted.is_some();
                        let own = Pass::of(m, ghost, is_flat);
                        if own != pass || ghost <= 0.0 {
                            continue;
                        }
                        let gaps = if on_net && cap.is_none() {
                            fields.gaps()
                        } else {
                            0.0
                        };
                        gl.uniform_1_f32(u.ghost.as_ref(), ghost);
                        gl.uniform_1_f32(u.gaps.as_ref(), gaps);
                        // The net's copper lies on the board's own surfaces: pull it slightly
                        // toward the eye so it wins the depth test.
                        let wanted = match cap {
                            Some(cap) => cap.offset(),
                            None if on_net => (-1.0, -4.0),
                            None => (0.0, 0.0),
                        };
                        if wanted != offset {
                            if wanted == (0.0, 0.0) {
                                gl.disable(glow::POLYGON_OFFSET_FILL);
                            } else {
                                gl.enable(glow::POLYGON_OFFSET_FILL);
                                gl.polygon_offset(wanted.0, wanted.1);
                            }
                            offset = wanted;
                        }
                        let clip = if on_net {
                            fields
                                .cut
                                .of_overlay(cap.map_or(i.wrapping_sub(board), |c| c.of))
                        } else {
                            fields.cut.of(m)
                        };
                        let planes = super::Clip::equations(clip);
                        gl.uniform_4_f32_slice(u.clip.as_ref(), planes.as_flattened());
                        let (mut tint, mut fade) = look.of(on_net);
                        if !on_net && cap.is_none() {
                            tint = look.instance_tint(m, painted.is_some());
                        }
                        if let Some([r, g, b]) = lines {
                            // Faded all the way to the line's colour: no light and shade.
                            fade = [r, g, b, 1.0];
                        } else if let Some(look) = painted {
                            fade[3] = look.fade;
                        }
                        gl.uniform_4_f32_slice(u.tint.as_ref(), &tint);
                        gl.uniform_4_f32_slice(u.fade.as_ref(), &fade);
                        let part = piece.as_ref().and_then(|p| p.indices.as_ref());
                        let count = m.indices.len() as i32;
                        let Some(range) = self.range(gl, part, count) else {
                            continue;
                        };
                        let Some(up) = self.buffers.get_mut(&key) else {
                            continue;
                        };
                        let pattern = match cap {
                            Some(_) => super::cut::lean(m.id),
                            None => painted.map_or(0, |look| look.pattern),
                        };
                        gl.uniform_1_i32(u.pattern.as_ref(), pattern);
                        let period = match cap {
                            Some(_) => super::cut::hatch(data.bounds),
                            None => painted.map_or(0.0, |look| look.period),
                        };
                        gl.uniform_1_f32(u.period.as_ref(), period);
                        let (surface, finish, color) = if on_net {
                            super::Look::surface(m, true)
                        } else if painted.is_some() {
                            // No weave, grain or gloss that could be taken for a material.
                            (super::Surface::Model, [0.0, 1.0], color)
                        } else {
                            (m.surface, [m.metallic, m.roughness], color)
                        };
                        gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &m.transform);
                        gl.uniform_matrix_3_f32_slice(
                            u.normal.as_ref(),
                            false,
                            &super::normal_matrix(&m.transform),
                        );
                        let shading = cap.map_or(surface as i32, |_| super::cut::SHADING);
                        gl.uniform_1_i32(u.surface.as_ref(), shading);
                        if surface != super::Surface::Model {
                            gl.uniform_2_f32(u.finish.as_ref(), finish[0], finish[1]);
                        }
                        let color = match cap {
                            Some(_) => super::cut::muted(color),
                            None => color,
                        };
                        let alpha = if lines.is_some() { 1.0 } else { color[3] };
                        gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], alpha);
                        gl.uniform_3_f32(
                            u.emissive.as_ref(),
                            emission[0],
                            emission[1],
                            emission[2],
                        );
                        let is_under = !on_net && cap.is_none() && fields.is_under(i);
                        gl.depth_func(own.depth(is_under));
                        if lines.is_some() {
                            up.draw_lines(gl, m);
                        } else {
                            up.draw(gl, range, own.hidden());
                        }
                        gl.depth_func(glow::LEQUAL);
                    }
                    // A field covers opaque surfaces and lies under see-through ones. When it is
                    // seen through the board, it is drawn last and hidden by nothing else.
                    let through = fields.surroundings == Surroundings::Through;
                    let last = if through {
                        Pass::Translucent
                    } else {
                        Pass::Opaque
                    };
                    if pass == last && materials.is_none() {
                        if through {
                            gl.depth_mask(true);
                            gl.clear(glow::DEPTH_BUFFER_BIT);
                        }
                        let buffers = &self.buffers;
                        let resident = |m: &super::CpuMesh| {
                            let up = buffers.get(&BufferKey::of(m))?;
                            Some((up.vao, up.count))
                        };
                        let draws = fields.draws(data, filter, eye);
                        self.fields
                            .paint(gl, &draws, vp, fields.density, false, resident);
                        // As a field does, arrows and lines lie under what is see-through.
                        let below = vectors.layers(false);
                        self.vectors
                            .paint(gl, &below, &vectors.sight, fields.density);
                        for (marks, sight) in vectors.marks.parts() {
                            self.vectors.paint(gl, &marks, sight, fields.density);
                        }
                        gl.use_program(Some(program));
                        offset = (0.0, 0.0);
                    }
                }
                gl.disable(glow::POLYGON_OFFSET_FILL);
                gl.disable(glow::CULL_FACE);
                gl.depth_mask(true);
                self.paint_marked(gl, data, filter, fields);
                let above = vectors.layers(true);
                if !above.is_empty() {
                    gl.clear(glow::DEPTH_BUFFER_BIT);
                    self.vectors
                        .paint(gl, &above, &vectors.sight, fields.density);
                }
                gl.bind_vertex_array(None);
                gl.disable(glow::DEPTH_TEST);
            }
        }
    }

    /// No GL here, so the handles are made up: what is checked is that a dropped view
    /// hands every object it made to the sweep of its context, and only of its context.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    mod tests {
        use super::super::{CpuMesh, Surface, material};
        use super::{ContextId, Gpu, Orphan, Pass, Uploaded, glow, take_orphans};
        use std::collections::BTreeSet;
        use std::num::NonZeroU32;
        use std::sync::Arc;

        fn id(n: u32) -> NonZeroU32 {
            NonZeroU32::new(n).unwrap()
        }

        #[test]
        fn a_selected_mesh_is_drawn_in_the_pass_of_its_alpha() {
            let selected = BTreeSet::from([1]);
            for (alpha, pass) in [
                (1.0, Pass::Opaque),
                (0.5, Pass::Translucent),
                (0.0, Pass::Translucent),
            ] {
                let mesh = CpuMesh {
                    id: super::super::MeshId::default(),
                    name: "".into(),
                    vertices: Arc::default(),
                    indices: Arc::default(),
                    color: [0.2, 0.8, 0.1, alpha],
                    surface: Surface::Model,
                    metallic: 0.0,
                    roughness: 0.5,
                    transform: [0.0; 16],
                    component: Some(1),
                    layer: super::super::SceneLayer::Models,
                    requires: None,
                    bounds: ([0.0; 3], [1.0; 3]),
                };
                let (color, _) = material(&mesh, &selected);
                assert_eq!(color[3].to_bits(), alpha.to_bits());
                assert_eq!(Pass::of(&mesh, 1.0, false), pass, "alpha {alpha}");
            }
        }

        /// PV-V3D-4.11
        #[test]
        fn a_bare_board_is_as_clear_as_the_alpha_of_its_colour() {
            for (surface, seen) in [
                (Surface::Laminate, 0.4),
                (Surface::Mask, 0.4),
                (Surface::Copper, 0.4),
                // The shader takes the alpha of these.
                (Surface::Model, 1.0),
                (Surface::FlexLaminate, 1.0),
            ] {
                let mesh = CpuMesh {
                    id: super::super::MeshId::default(),
                    name: "".into(),
                    vertices: Arc::default(),
                    indices: Arc::default(),
                    color: [0.2, 0.8, 0.1, 0.4],
                    surface,
                    metallic: 0.0,
                    roughness: 0.5,
                    transform: [0.0; 16],
                    component: None,
                    layer: super::super::SceneLayer::Models,
                    requires: None,
                    bounds: ([0.0; 3], [1.0; 3]),
                };
                assert!((mesh.board_alpha() - seen).abs() < 1e-6, "{surface:?}");
                let pass = Pass::of(&mesh, mesh.board_alpha(), false);
                if surface != Surface::FlexLaminate {
                    assert_eq!(pass, Pass::Translucent, "{surface:?}");
                }
            }
        }

        /// PV-FIELD-4.1
        #[test]
        fn a_see_through_mesh_leaves_the_field_on_it_as_it_is() {
            for (pass, under) in [
                (Pass::Opaque, glow::LEQUAL),
                (Pass::Film, glow::LESS),
                (Pass::Translucent, glow::LESS),
            ] {
                assert_eq!(pass.depth(true), under);
                assert_eq!(pass.depth(false), glow::LEQUAL);
            }
        }

        #[test]
        fn the_far_side_of_a_translucent_mesh_is_drawn_first() {
            let sides = [Some(glow::FRONT), Some(glow::BACK)];
            assert_eq!(Pass::Translucent.hidden(), sides);
            assert_eq!(Pass::Opaque.hidden(), [None]);
            assert_eq!(Pass::Film.hidden(), [None]);
        }

        #[test]
        fn a_view_on_a_new_context_starts_afresh_and_frees_nothing_there() {
            // Stand-ins for two GL contexts.
            let (first, second) = (Arc::new(1_u8), Arc::new(2_u8));
            let painted = |context: &Arc<u8>| {
                let mut gpu = Gpu::default();
                gpu.adopt(ContextId::of(context));
                gpu.program = Some(glow::NativeProgram(id(7)));
                gpu.generation = (3, 0);
                gpu
            };
            let mut gpu = painted(&first);
            gpu.adopt(ContextId::of(&first));
            assert!(gpu.program.is_some(), "the same context keeps its objects");
            gpu.failed = true;
            gpu.adopt(ContextId::of(&second));
            assert!(gpu.program.is_none() && !gpu.failed);
            assert_eq!(gpu.generation, (0, 0));
            drop(gpu);
            let program = Orphan::Program(glow::NativeProgram(id(7)));
            assert!(
                take_orphans(&ContextId::of(&second)).is_empty(),
                "another context"
            );
            assert_eq!(take_orphans(&ContextId::of(&first)), [program]);

            // A context that ended, whose address the next one would be given.
            drop(painted(&first));
            let gone = ContextId::of(&first);
            drop(first);
            let next: Vec<Arc<u8>> = (0..64).map(Arc::new).collect();
            for context in &next {
                assert!(ContextId::of(context) != gone);
                assert!(
                    take_orphans(&ContextId::of(context)).is_empty(),
                    "not theirs"
                );
            }
            assert!(
                take_orphans(&gone).is_empty(),
                "forgotten with their context"
            );
        }

        #[test]
        fn views_opened_and_closed_over_and_over_leave_all_to_the_next_paint() {
            let here = Arc::new(3_u8);
            let context = ContextId::of(&here);
            for round in 0..100_u32 {
                let mut gpu = Gpu::default();
                gpu.adopt(context.clone());
                gpu.program = Some(glow::NativeProgram(id(1)));
                gpu.fields = super::FieldGpu::pretend(&context, id(round + 2));
                drop(gpu);
                // What `free_orphans` takes at the start of the paint of another view.
                let left = take_orphans(&context);
                assert_eq!(left.len(), 1 + super::FieldGpu::PRETENDED, "{round}");
                assert_eq!(take_orphans(&context), []);
            }
        }

        #[test]
        fn dropped_view_hands_its_buffers_to_the_sweep() {
            // Stand-ins for two GL contexts.
            let (here, other) = (Arc::new(1_u8), Arc::new(2_u8));
            let context = ContextId::of(&here);
            let vertices: Arc<[f32]> = Arc::from(vec![0.0_f32; 6]);
            let indices: Arc<[u32]> = Arc::from(vec![0_u32; 3]);
            let mut gpu = Gpu::default();
            gpu.context = Some(context.clone());
            gpu.program = Some(glow::NativeProgram(id(9)));
            for k in 1..=2_u32 {
                gpu.buffers.insert(
                    super::BufferKey(k as usize, 0),
                    Uploaded {
                        _vertices: Arc::downgrade(&vertices),
                        _indices: Arc::downgrade(&indices),
                        vao: glow::NativeVertexArray(id(k)),
                        vbo: glow::NativeBuffer(id(10 + k)),
                        ebo: glow::NativeBuffer(id(20 + k)),
                        count: 3,
                        size: 0,
                        // Only the second was drawn as a wireframe.
                        lines: (k == 2).then(|| (glow::NativeBuffer(id(30 + k)), 6)),
                    },
                );
            }
            // A view that was never painted made nothing and hands nothing over.
            drop(Gpu::default());
            drop(gpu);
            assert!(
                take_orphans(&ContextId::of(&other)).is_empty(),
                "another context"
            );
            let mut freed = take_orphans(&context);
            freed.sort_by_key(|o| format!("{o:?}"));
            let mesh = |k: u32| {
                Orphan::Mesh(
                    glow::NativeVertexArray(id(k)),
                    glow::NativeBuffer(id(10 + k)),
                    glow::NativeBuffer(id(20 + k)),
                )
            };
            let mut want = vec![
                mesh(1),
                mesh(2),
                Orphan::Buffer(glow::NativeBuffer(id(32))),
                Orphan::Program(glow::NativeProgram(id(9))),
            ];
            want.sort_by_key(|o| format!("{o:?}"));
            assert_eq!(freed, want);
            assert!(
                take_orphans(&context).is_empty(),
                "the sweep empties the list"
            );
        }
    }
}

#[cfg(test)]
mod hover_tests {
    use super::*;
    use crate::canvas::fixture::Harness;

    /// A square board with part 1 above its left half and part 2 below its right half.
    fn scene() -> Arc<Scene3dData> {
        let identity = m32(&pcb_scene3d::math::IDENTITY);
        let mut data = Scene3dData::default();
        for (name, x, half, z, part) in [
            ("board_faces", 0.0, 10.0, 0.0f64, None),
            ("above", -5.0, 2.0, 1.0, Some(1)),
            ("below", 5.0, 2.0, -1.0, Some(2)),
        ] {
            let mut m = Mesh::new(name, 0);
            let at = |dx: f64, dy: f64| [x + dx * half, dy * half, z];
            m.triangle(at(-1.0, -1.0), at(1.0, -1.0), at(1.0, 1.0));
            m.triangle(at(-1.0, -1.0), at(1.0, 1.0), at(-1.0, 1.0));
            data.push(&m, &[], identity, part);
        }
        Arc::new(data)
    }

    fn frame(h: &mut Harness, view: &mut Scene3dView) -> Scene3dEvents {
        let mut events = Scene3dEvents::default();
        h.frame_only(|ui| events = view.show(ui, &BTreeSet::new()));
        events
    }

    /// A view from the top, and where the middles of parts 1 and 2 are on the screen.
    fn view(h: &mut Harness) -> (Scene3dView, [Pos2; 2]) {
        let mut view = Scene3dView::new(scene());
        view.camera.preset(ViewPreset::Top);
        frame(h, &mut view);
        let at = [[-5.0, 0.3, 1.0], [5.0, 0.3, -1.0]].map(|p| view.project(p).unwrap());
        (view, at)
    }

    #[test]
    fn a_resting_pointer_is_picked_once_and_a_drag_not_at_all() {
        let mut h = Harness::new();
        let (mut view, [above, below]) = view(&mut h);
        h.hover(above.x, above.y);
        for _ in 0..10 {
            assert_eq!(frame(&mut h, &mut view).hovered, Some(1));
        }
        assert_eq!(view.picks, 1);
        // A click where the pointer rests takes the answer there is.
        h.click(above.x, above.y);
        assert_eq!(frame(&mut h, &mut view).clicked, Some(Some(1)));
        assert_eq!(view.picks, 1);
        h.hover(below.x, below.y);
        frame(&mut h, &mut view);
        assert_eq!(view.picks, 2, "a moved pointer picks again");
        view.set_data(scene());
        frame(&mut h, &mut view);
        assert_eq!(view.picks, 3, "another scene picks again");

        h.hover(above.x, above.y);
        frame(&mut h, &mut view);
        h.primary(above.x, above.y, true);
        frame(&mut h, &mut view);
        let (before, yaw) = (view.picks, view.camera.yaw);
        for i in 1..5_u8 {
            h.hover(above.x + 10.0 * f32::from(i), above.y);
            assert_eq!(frame(&mut h, &mut view).hovered, None);
        }
        assert!(
            (view.camera.yaw - yaw).abs() > 1.0,
            "the drag turns the view"
        );
        assert_eq!(view.picks, before);
    }

    #[test]
    fn a_part_seen_through_a_hidden_board_is_hovered_and_clicked() {
        let mut h = Harness::new();
        let (mut view, [_, below]) = view(&mut h);
        h.hover(below.x, below.y);
        assert_eq!(frame(&mut h, &mut view).hovered, None, "behind the board");
        view.show_board = false;
        assert_eq!(frame(&mut h, &mut view).hovered, Some(2));
        h.click(below.x, below.y);
        assert_eq!(frame(&mut h, &mut view).clicked, Some(Some(2)));
        view.show_board = true;
        assert_eq!(frame(&mut h, &mut view).hovered, None);
    }
}

/// A path with its `.` and `..` segments resolved, as a file system does. A `..` with nothing
/// before it is dropped.
fn without_dots(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "." => {}
            ".." => {
                if out.last().is_some_and(|s| !s.is_empty()) {
                    out.pop();
                }
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

/// Loads models from files held in memory, such as files dropped into a web page.
#[derive(Debug, Default, Clone)]
pub struct MemoryModels {
    /// Contents keyed by the original model path with forward slashes. Legacy
    /// lower-case file names from flat file drops are also supported.
    pub files: HashMap<String, Arc<Vec<u8>>>,
}

impl ModelLoader for MemoryModels {
    fn load(&mut self, model: &ecad_model::board::Model3d) -> Option<LoadedModel> {
        self.load_with(model, pcb_scene3d::loaders::load_bytes)
    }

    /// Of several files that could hold the model, the reason is the first one's.
    fn try_load(&mut self, model: &ecad_model::board::Model3d) -> Result<LoadedModel, ModelError> {
        self.try_load_with(model, pcb_scene3d::loaders::read_bytes)
    }
}

impl MemoryModels {
    /// Resolve an embedded model or a qualified path (including alternatives)
    /// using the host's decoder, for example a sandboxed STEP process.
    pub fn load_with(
        &self,
        model: &ecad_model::board::Model3d,
        decode: impl Fn(&[u8], ecad_model::board::ModelFormat) -> Option<LoadedModel>,
    ) -> Option<LoadedModel> {
        self.find(model, decode)
    }

    /// [`Self::load_with`] for a decoder that says why there is no model and that can give another
    /// form of it, such as a [`PreparedModel`] from [`ModelCache::get_or_decode`].
    ///
    /// # Errors
    ///
    /// [`ModelError::NotFound`] without a file for the model. Of several files that could hold it,
    /// the first one's error.
    pub fn try_load_with<T>(
        &self,
        model: &ecad_model::board::Model3d,
        mut decode: impl FnMut(&[u8], ecad_model::board::ModelFormat) -> Result<T, ModelError>,
    ) -> Result<T, ModelError> {
        let mut reason = None;
        let found = self.find(model, |bytes, format| match decode(bytes, format) {
            Ok(model) => Some(model),
            Err(e) => {
                reason = reason.or(Some(e));
                None
            }
        });
        found.ok_or(reason.unwrap_or(ModelError::NotFound))
    }

    fn find<T>(
        &self,
        model: &ecad_model::board::Model3d,
        mut decode: impl FnMut(&[u8], ecad_model::board::ModelFormat) -> Option<T>,
    ) -> Option<T> {
        use ecad_model::board::ModelFormat;
        match &model.source {
            ModelSource::Path { path } => {
                let path = path.replace('\\', "/");
                let mut candidates: Vec<String> = Vec::new();
                let mut add = |c: String| {
                    if !candidates.contains(&c) {
                        candidates.push(c);
                    }
                };
                // A path that starts with a variable (`${KICAD9_3DMODEL_DIR}/R.3dshapes/…`,
                // `${KIPRJMOD}/…`, any KiCad version) is also looked up by the part after
                // it, as files dropped from a library or project folder are keyed.
                let tail = ["${", "$("]
                    .iter()
                    .any(|p| path.starts_with(p))
                    .then(|| path.split_once('/').map(|(_, t)| t.to_owned()))
                    .flatten();
                for given in std::iter::once(path.clone()).chain(tail) {
                    let plain = without_dots(&given);
                    for base in [given, plain] {
                        // The other formats, and the asked one in the other case.
                        if base.rsplit('/').next()?.contains('.') {
                            pcb_scene3d::loaders::spellings(&base)
                                .into_iter()
                                .for_each(&mut add);
                        } else {
                            add(base);
                        }
                    }
                }
                let mut read = |candidate: &str| {
                    let bytes = self
                        .files
                        .get(candidate)
                        .or_else(|| self.files.get(&candidate.to_ascii_lowercase()))?;
                    decode(bytes, pcb_scene3d::loaders::model_format(candidate))
                };
                candidates.iter().find_map(|c| read(c)).or_else(|| {
                    // Try flat drops only after all directory-qualified alternatives.
                    if !path.contains('/') || path.starts_with("kicad-embed://") {
                        return None;
                    }
                    candidates.iter().find_map(|c| read(c.rsplit('/').next()?))
                })
            }
            ModelSource::Embedded { name, data } => {
                let format = match model.format {
                    ModelFormat::Unknown => pcb_scene3d::loaders::model_format(name),
                    f => f,
                };
                decode(data, format)
            }
            ModelSource::Extruded { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_model::board::ModelSet;

    fn cube(layer: SceneLayer, surface: Surface, x: f32) -> CpuMesh {
        CpuMesh {
            id: MeshId::default(),
            name: "".into(),
            vertices: Arc::default(),
            indices: Arc::default(),
            color: [1.0; 4],
            surface,
            metallic: 0.0,
            roughness: 0.5,
            transform: [0.0; 16],
            component: None,
            layer,
            requires: None,
            bounds: ([x, -1.0, -1.0], [x + 2.0, 1.0, 1.0]),
        }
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

    fn all_layers() -> Filter {
        Filter {
            shown: Shown {
                components: true,
                board: true,
                copper: true,
            },
            layers: LayerVisibility::default(),
            not_fitted: None,
        }
    }

    /// PV-V3D-4.10
    #[test]
    fn a_hidden_layer_and_a_mesh_out_of_view_are_not_drawn() {
        let top = |x| cube(SceneLayer::TopCopper, Surface::Copper, x);
        let bottom = |x| cube(SceneLayer::BottomCopper, Surface::Copper, x);
        let data = |meshes| Scene3dData {
            meshes,
            ..Scene3dData::default()
        };
        let board = data(vec![top(-1.0), top(1000.0), bottom(-1.0)]);
        let net = data(vec![top(-1.0), bottom(1000.0), bottom(-1.0)]);
        let mut camera = OrbitCamera::default();
        camera.fit(([-10.0; 3], [10.0; 3]));
        let mut filter = all_layers();
        for projection in [Projection::Perspective, Projection::Parallel] {
            camera.projection = projection;
            let vp = camera.view_proj(1.0, 0.1, 1000.0);
            let places = |filter: &Filter| {
                drawn(&board, Some(&net), &[], filter, &vp)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>()
            };
            filter.layers.set_all(true);
            assert_eq!(places(&filter), [0, 2, 3, 5]);
            filter.layers.set(SceneLayer::TopCopper, false);
            assert_eq!(places(&filter), [2, 5]);
            assert_eq!(drawn(&board, None, &[], &filter, &vp).len(), 1);
        }
    }

    /// PV-V3D-4.10
    #[test]
    fn a_mesh_is_out_of_view_only_when_no_part_of_it_can_be_seen() {
        let mut camera = OrbitCamera::default();
        camera.fit(([-10.0; 3], [10.0; 3]));
        for projection in [Projection::Perspective, Projection::Parallel] {
            camera.projection = projection;
            let vp = camera.view_proj(1.5, 0.1, 1000.0);
            // Around the eye and everything else.
            assert!(!out_of_view(&vp, &([-900.0; 3], [900.0; 3])));
            for i in 0..4000 {
                let at = [7, 31, 113].map(|k| ((i * k) % 401) as f32 / 4.0 - 50.0);
                let seen = {
                    let c = [0, 1, 2, 3]
                        .map(|r| (0..3).map(|k| vp[k * 4 + r] * at[k]).sum::<f32>() + vp[12 + r]);
                    c[3] > 0.0 && c[..3].iter().all(|v| v.abs() <= c[3])
                };
                let around = (at.map(|v| v - 0.5), at.map(|v| v + 0.5));
                assert!(!(seen && out_of_view(&vp, &around)), "{at:?}");
                assert_eq!(out_of_view(&vp, &(at, at)), !seen, "{at:?}");
            }
        }
    }

    /// PV-V3D-1.4
    #[test]
    fn what_closed_views_left_is_freed_without_a_view() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::free_dropped_on_paint(ui.ctx());
        });
        out.textures_delta.clear();
        let primitives = ctx.tessellate(out.shapes, 1.0);
        let calls = primitives.iter().filter(|p| {
            matches!(&p.primitive, egui::epaint::Primitive::Callback(c)
                if c.callback.is::<egui_glow::CallbackFn>())
        });
        assert_eq!(calls.count(), 1, "the renderer is asked to free it");
    }

    #[test]
    fn memory_models_prefer_qualified_paths_even_for_sibling_formats() {
        use ecad_model::board::Model3d;
        let stl = |width: u8| {
            Arc::new(format!(
            "solid test\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex {width} 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid test\n"
        ).into_bytes())
        };
        let mut loader = MemoryModels {
            files: HashMap::from([
                ("a/Part.stl".into(), stl(1)),
                ("b/Part.stl".into(), stl(2)),
                ("part.stl".into(), stl(3)),
            ]),
        };
        for (name, width) in [
            (r"a\Part.stl", 1.0),
            ("b/Part.step", 2.0),
            ("drop/Part.wrl", 3.0),
        ] {
            let loaded = loader.load(&Model3d::from_path(name)).unwrap();
            assert!(loaded.meshes[0].positions.contains(&[width, 0.0, 0.0]));
        }
        assert!(
            loader
                .load(&Model3d::from_path("kicad-embed://part.stl"))
                .is_none()
        );
        // S3-9: a library or project variable of any KiCad version resolves by the tail.
        for name in [
            "${KICAD6_3DMODEL_DIR}/a/Part.stl",
            "${KISYS3DMOD}/a/Part.step",
            "$(KIPRJMOD)/a/Part.wrl",
        ] {
            let loaded = loader.load(&Model3d::from_path(name)).unwrap();
            assert!(
                loaded.meshes[0].positions.contains(&[1.0, 0.0, 0.0]),
                "{name}"
            );
        }
    }

    /// PV-V3D-2.4
    #[test]
    fn a_host_decodes_the_models_it_finds_in_memory_through_a_cache() {
        use ecad_model::board::Model3d;
        let loader = MemoryModels {
            files: HashMap::from([
                ("a/part.step".into(), Arc::new(b"bad".to_vec())),
                ("a/part.stl".into(), Arc::new(b"good".to_vec())),
                ("a/other.step".into(), Arc::new(b"worse".to_vec())),
            ]),
        };
        let cache = ModelCache::new(1 << 20);
        let calls = std::cell::RefCell::new(Vec::new());
        let load = |path: &str| {
            loader.try_load_with(&Model3d::from_path(path), |bytes, format| {
                cache.get_or_decode(bytes, format, |bytes, _| {
                    calls.borrow_mut().push(bytes.to_vec());
                    match bytes {
                        b"good" => Ok(LoadedModel::default()),
                        b"bad" => Err(ModelError::Damaged),
                        _ => Err(ModelError::Unsupported),
                    }
                })
            })
        };
        for _ in 0..2 {
            assert!(load("a/part.step").is_ok(), "its other format");
            assert_eq!(load("a/other.step").err(), Some(ModelError::Unsupported));
            assert_eq!(load("a/none.step").err(), Some(ModelError::NotFound));
        }
        let decoded: [&[u8]; 3] = [b"bad", b"good", b"worse"];
        assert_eq!(*calls.borrow(), decoded, "each file once");
    }

    /// S3-15: a dropped `.wrz` (gzip VRML) answers for a model named `.wrl` and for itself.
    #[test]
    fn memory_models_read_compressed_vrml() {
        use ecad_model::board::Model3d;
        // `gzip` of a one-triangle VRML with a point at x = 7 (VRML units of 2.54 mm).
        let wrz: Vec<u8> = vec![
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xff, 0x53, 0x0e, 0x0b, 0xf2,
            0xf5, 0x51, 0x08, 0x33, 0xd2, 0x33, 0x50, 0x28, 0x2d, 0x49, 0xb3, 0xe0, 0x0a, 0xce,
            0x48, 0x2c, 0x48, 0x55, 0xa8, 0x56, 0x48, 0x4f, 0xcd, 0xcf, 0x4d, 0x2d, 0x29, 0xaa,
            0x54, 0xf0, 0xcc, 0x4b, 0x49, 0xad, 0x48, 0x4d, 0x71, 0x4b, 0x4c, 0x4e, 0x0d, 0x4e,
            0x2d, 0x01, 0xca, 0x24, 0xe7, 0xe7, 0x17, 0xa5, 0x28, 0x38, 0x83, 0xc8, 0xcc, 0xbc,
            0xc4, 0x12, 0x90, 0xe2, 0x82, 0xfc, 0xcc, 0xbc, 0x12, 0x85, 0x68, 0x03, 0x05, 0x20,
            0xd4, 0x51, 0x30, 0x87, 0x50, 0x06, 0x0a, 0x86, 0x0a, 0x06, 0xb1, 0x0a, 0xb5, 0x10,
            0x0d, 0x60, 0x63, 0x40, 0x4a, 0x0c, 0x15, 0x8c, 0x14, 0x74, 0x0d, 0x41, 0xe2, 0xb5,
            0x5c, 0x00, 0xb1, 0x77, 0xd2, 0x97, 0x7d, 0x00, 0x00, 0x00,
        ];
        let mut loader = MemoryModels {
            files: HashMap::from([("lib/Box.wrz".into(), Arc::new(wrz))]),
        };
        for name in ["lib/Box.wrl", "lib/Box.wrz", "lib/Box.step"] {
            let loaded = loader.load(&Model3d::from_path(name)).expect(name);
            let mesh = &loaded.meshes[0];
            assert_eq!(mesh.triangle_count(), 1, "{name}");
            let x = mesh.positions.iter().map(|p| p[0]).fold(0.0, f32::max);
            assert!((x - 7.0 * 2.54).abs() < 1e-4, "{name}: {x}");
        }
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
        let mut board = Board::default();
        board.components.push(ecad_model::board::Component {
            models: vec![ecad_model::board::Model3d::from_path("m.wrl")],
            ..Default::default()
        });
        let data = Scene3dData::build(&board, &SceneOptions::default(), &mut loader);
        let model = data.meshes.iter().find(|m| m.component == Some(0)).unwrap();
        for (got, want) in model.color.iter().zip([0.2, 0.4, 0.6, 1.0]) {
            assert!((got - want).abs() < 1e-5, "{:?}", model.color);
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
        let mut board = Board::default();
        board.components.push(ecad_model::board::Component {
            models: vec![ecad_model::board::Model3d {
                opacity: 0.5,
                ..ecad_model::board::Model3d::from_path("m.stl")
            }],
            ..Default::default()
        });
        let data = Scene3dData::build(&board, &SceneOptions::default(), &mut loader);
        let model = data.meshes.iter().find(|m| m.component == Some(0)).unwrap();
        assert!((model.color[3] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn generated_body_opacity_is_applied_once() {
        use ecad_model::board::{Component, Model3d, ModelFormat};
        use ecad_model::geometry::{Color, Contour, Point, mm};
        let mut board = Board::default();
        board.components.push(Component {
            models: vec![Model3d {
                source: ModelSource::Extruded {
                    outline: Contour::rect(Point::ZERO, Point::from_mm(2.0, 1.0)),
                    height: mm(1.0),
                    standoff: 0,
                    color: Some(Color::rgba(10, 20, 30, 102)),
                },
                format: ModelFormat::Extruded,
                opacity: 0.5,
                ..Model3d::from_path("")
            }],
            ..Default::default()
        });
        let data = Scene3dData::build(
            &board,
            &SceneOptions::default(),
            &mut MemoryModels::default(),
        );
        let model = data.meshes.iter().find(|m| m.component == Some(0)).unwrap();
        assert!((model.color[3] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn fit_keeps_the_full_width_inside_a_portrait_viewport() {
        let mut cam = OrbitCamera::default();
        cam.preset(ViewPreset::Top);
        let aspect = 0.25;
        cam.fit_aspect(([-50.0, -10.0, -1.0], [50.0, 10.0, 1.0]), aspect);
        let m = cam.view_proj(aspect, 0.1, 2000.0);
        let x = 50.0 * m[0] + m[12];
        let w = 50.0 * m[3] + m[15];
        assert!(x > 0.7 * w && x < w);
    }

    #[test]
    fn top_view_projects_x_right_y_up() {
        let mut cam = OrbitCamera::default();
        cam.preset(ViewPreset::Top);
        cam.target = [0.0; 3];
        cam.distance = 50.0;
        let m = cam.view_proj(1.0, 0.1, 500.0);
        let proj = |p: [f32; 3]| {
            let x = m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12];
            let y = m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13];
            let w = m[3] * p[0] + m[7] * p[1] + m[11] * p[2] + m[15];
            [x / w, y / w]
        };
        let o = proj([0.0, 0.0, 0.0]);
        assert!(proj([10.0, 0.0, 0.0])[0] > o[0] + 0.01);
        assert!(proj([0.0, 10.0, 0.0])[1] > o[1] + 0.01);
    }

    /// Where a scene point lands in normalised device coordinates.
    fn seen(m: &[f32; 16], p: [f32; 3]) -> [f32; 3] {
        let at = |r: usize| m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
        [0, 1, 2].map(|r| at(r) / at(3))
    }

    #[test]
    fn a_parallel_view_keeps_sizes_at_any_depth() {
        let perspective = OrbitCamera {
            target: [3.0, -2.0, 1.0],
            distance: 40.0,
            ..Default::default()
        };
        let parallel = OrbitCamera {
            projection: Projection::Parallel,
            ..perspective
        };
        let (aspect, size) = (1.6, 30.0);
        let matrix = |c: &OrbitCamera| {
            let (near, far) = c.depths(size);
            c.view_proj(aspect, near, far)
        };
        let (_, f, r, _) = parallel.basis();
        let point = |across: f32, along: f32| {
            [0, 1, 2].map(|i| parallel.target[i] + r[i] * across + f[i] * along)
        };
        let width = |c: &OrbitCamera, along: f32| {
            seen(&matrix(c), point(5.0, along))[0] - seen(&matrix(c), point(-5.0, along))[0]
        };
        assert!(width(&perspective, -10.0) > 1.2 * width(&perspective, 10.0));
        for along in [-20.0, 0.0, 20.0] {
            // The size at the target is the perspective one, so switching does not zoom.
            assert!((width(&parallel, along) - width(&perspective, 0.0)).abs() < 1e-5);
        }
        // Nearer points win the depth test, and nothing is cut off when zoomed in.
        let close = OrbitCamera {
            distance: 0.5,
            ..parallel
        };
        for c in [parallel, close] {
            let z = [-25.0, 0.0, 25.0].map(|a| seen(&matrix(&c), point(0.0, a))[2]);
            assert!(
                -1.0 < z[0] && z[0] < z[1] && z[1] < z[2] && z[2] < 1.0,
                "{z:?}"
            );
        }
    }

    #[test]
    fn a_parallel_ray_goes_through_what_is_seen_there() {
        for distance in [0.5, 60.0] {
            let c = OrbitCamera {
                target: [3.0, -2.0, 1.0],
                distance,
                projection: Projection::Parallel,
                ..Default::default()
            };
            let (near, far) = c.depths(30.0);
            let m = c.view_proj(1.6, near, far);
            for ndc in [[0.0, 0.0], [0.7, -0.4], [-0.9, 0.8]] {
                let (o, d) = c.ray(ndc, 1.6);
                let p = [0, 1, 2].map(|i| o[i] + d[i] * PARALLEL_BACK);
                let q = seen(&m, p);
                assert!(
                    (q[0] - ndc[0]).abs() < 2e-3 && (q[1] - ndc[1]).abs() < 2e-3,
                    "{q:?}"
                );
            }
            // Even zoomed in past a box, a click still finds it.
            let (o, d) = c.ray([0.0, 0.0], 1.6);
            assert!(ray_box(o, d, &([0.0, -5.0, -2.0], [6.0, 1.0, 4.0])).is_some());
        }
    }

    #[test]
    fn ray_hits_box_in_front() {
        let mut cam = OrbitCamera::default();
        cam.preset(ViewPreset::Top);
        cam.distance = 50.0;
        let (o, d) = cam.ray([0.0, 0.0], 1.0);
        assert!(ray_box(o, d, &([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0])).is_some());
        assert!(ray_box(o, d, &([5.0, 5.0, -1.0], [6.0, 6.0, 1.0])).is_none());
    }
}
