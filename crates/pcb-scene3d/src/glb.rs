//! Writes a [`Scene`], a model or meshes of a host's own as glTF 2.0 binary (GLB).
//!
//! The root node turns the Z-up scene into glTF's Y-up frame. Board meshes hang off the root;
//! each component is a node named by its designator, with `extras` holding the designator,
//! value, footprint and side so a viewer can pick and highlight it, and one child per model
//! (no children when it shows none).
//!
//! [`write_glb`] does this for a board and [`write_model`] for one model file. [`GlbWriter`] takes meshes
//! from anywhere.

use std::collections::HashMap;

use ecad_model::board::Board;
use serde_json::{Value, json};

use crate::loaders::{FailedModel, LoadedModel, ModelError, ModelKey, ModelLoader};
use crate::math::Mat4;
use crate::mesh::Mesh;
use crate::{Material, Scene};

#[derive(Default)]
struct Gltf {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    meshes: Vec<Value>,
    materials: Vec<Value>,
    nodes: Vec<Value>,
}

impl Gltf {
    fn view(&mut self, bytes: impl Iterator<Item = u8>, target: u32) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        self.bin.extend(bytes);
        self.views.push(json!({
            "buffer": 0, "byteOffset": offset, "byteLength": self.bin.len() - offset, "target": target
        }));
        self.views.len() - 1
    }

    fn material(&mut self, m: &Material) -> usize {
        let mut v = json!({
            "name": m.name,
            "doubleSided": true,
            "pbrMetallicRoughness": {
                "baseColorFactor": m.color,
                "metallicFactor": m.metallic,
                "roughnessFactor": m.roughness,
            }
        });
        if m.color[3] < 1.0 {
            v["alphaMode"] = json!("BLEND");
        }
        self.materials.push(v);
        self.materials.len() - 1
    }

    /// Upload vertex and index data once, independently of the material.
    fn geometry(
        &mut self,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        indices: &[u32],
    ) -> Option<Value> {
        let n = positions.len();
        if indices.is_empty()
            || !indices.len().is_multiple_of(3)
            || indices.iter().any(|&i| i as usize >= n)
            || positions.iter().flatten().any(|v| !v.is_finite())
        {
            return None;
        }
        let first = *positions.first()?;
        let (lo, hi) = positions.iter().fold((first, first), |(lo, hi), p| {
            let lo: [f32; 3] = std::array::from_fn(|k| lo[k].min(p[k]));
            let hi: [f32; 3] = std::array::from_fn(|k| hi[k].max(p[k]));
            (lo, hi)
        });
        let words = |list: &[[f32; 3]]| -> Vec<u8> {
            list.iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes())
                .collect()
        };
        let pv = self.view(words(positions).into_iter(), 34962);
        let position = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": pv, "componentType": 5126, "count": n, "type": "VEC3",
            "min": lo, "max": hi
        }));
        let mut attributes = json!({ "POSITION": position });
        // Without a complete set of usable normals glTF can compute flat
        // normals. Never advertise more normals than the view contains.
        let is_unit = |&v: &[f32; 3]| (crate::math::dot(v, v) - 1.0).abs() < 1e-4;
        if normals.len() == n && normals.iter().all(is_unit) {
            let nv = self.view(words(normals).into_iter(), 34962);
            attributes["NORMAL"] = json!(self.accessors.len());
            self.accessors.push(json!({
                "bufferView": nv, "componentType": 5126, "count": n, "type": "VEC3"
            }));
        }
        let iv = self.view(indices.iter().flat_map(|v| v.to_le_bytes()), 34963);
        let count = indices.len();
        let indices = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": iv, "componentType": 5125, "count": count, "type": "SCALAR"
        }));
        Some(json!({ "attributes": attributes, "indices": indices }))
    }

    fn primitive(&mut self, mesh: &Mesh, materials: &[usize]) -> Option<Value> {
        let mut primitive = self.geometry(&mesh.positions, &mesh.normals, &mesh.indices)?;
        if let Some(&index) = materials.get(mesh.material) {
            primitive["material"] = json!(index);
        }
        Some(primitive)
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "the values move into the JSON document"
    )]
    fn mesh(&mut self, name: &str, primitives: Vec<Value>) -> Option<usize> {
        if primitives.is_empty() {
            return None;
        }
        self.meshes
            .push(json!({ "name": name, "primitives": primitives }));
        Some(self.meshes.len() - 1)
    }

    fn node(&mut self, v: Value) -> usize {
        self.nodes.push(v);
        self.nodes.len() - 1
    }

    fn upload(&mut self, model: LoadedModel) -> Uploaded {
        let primitives = model
            .meshes
            .iter()
            .filter_map(|mesh| {
                let geometry = self.geometry(&mesh.positions, &mesh.normals, &mesh.indices)?;
                Some((mesh.material, geometry))
            })
            .collect();
        Uploaded {
            primitives,
            materials: model.materials,
        }
    }

    /// Opacity affects the material, never the vertex or index streams.
    fn loaded(&mut self, name: &str, model: &Uploaded, opacity: f32) -> Option<usize> {
        let mut materials = HashMap::new();
        let prims = model
            .primitives
            .iter()
            .map(|(slot, geometry)| {
                let mut prim = geometry.clone();
                if let Some(original) = model.materials.get(*slot) {
                    let index = materials.entry(*slot).or_insert_with(|| {
                        let mut m = original.clone();
                        m.color[3] *= opacity;
                        self.material(&m)
                    });
                    prim["material"] = json!(*index);
                }
                prim
            })
            .collect();
        self.mesh(name, prims)
    }

    /// The file: its nodes `children` below a root that turns millimetres with Z up into metres with Y up.
    fn finish(mut self, name: &str, children: Vec<usize>, extras: Value) -> Vec<u8> {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let mut root = json!({
            "name": name,
            "rotation": [-h, 0.0, 0.0, h],
            "scale": [0.001, 0.001, 0.001],
        });
        root["extras"] = extras;
        // glTF requires every array it carries to be non-empty: leave out what an empty scene
        // does not have.
        if !children.is_empty() {
            root["children"] = Value::from(children);
        }
        let root = self.node(root);
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let mut doc = json!({
            "asset": { "version": "2.0", "generator": "pcb-scene3d" },
            "scene": 0,
            "scenes": [{ "nodes": [root] }],
            "nodes": self.nodes,
        });
        for (key, items) in [
            ("meshes", self.meshes),
            ("materials", self.materials),
            ("accessors", self.accessors),
            ("bufferViews", self.views),
        ] {
            if !items.is_empty() {
                doc[key] = Value::Array(items);
            }
        }
        if !self.bin.is_empty() {
            doc["buffers"] = json!([{ "byteLength": self.bin.len() }]);
        }
        let mut text = serde_json::to_vec(&doc).unwrap_or_default();
        while !text.len().is_multiple_of(4) {
            text.push(b' ');
        }
        let bin_chunk = if self.bin.is_empty() {
            0
        } else {
            8 + self.bin.len()
        };
        let total = 12 + 8 + text.len() + bin_chunk;
        let mut head = Vec::with_capacity(total - self.bin.len());
        head.extend_from_slice(b"glTF");
        head.extend_from_slice(&2u32.to_le_bytes());
        head.extend_from_slice(&(total as u32).to_le_bytes());
        head.extend_from_slice(&(text.len() as u32).to_le_bytes());
        head.extend_from_slice(b"JSON");
        head.extend_from_slice(&text);
        if !self.bin.is_empty() {
            head.extend_from_slice(&(self.bin.len() as u32).to_le_bytes());
            head.extend_from_slice(b"BIN\0");
        }
        // In place, for the binary part can take most of the memory.
        self.bin.reserve_exact(head.len());
        self.bin.splice(0..0, head);
        self.bin
    }
}

/// Small glTF descriptors replace the source model after its first use.
struct Uploaded {
    primitives: Vec<(usize, Value)>,
    materials: Vec<Material>,
}

/// A board as GLB.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Glb {
    /// The file.
    pub bytes: Vec<u8>,
    /// The models that are not in it, each place of one. The part has its placeholder there, when the
    /// scene was built with these, or nothing.
    pub failed: Vec<FailedModel>,
}

/// One model as GLB, such as a file that [`read_bytes`](crate::loaders::read_bytes) has read. `name` is that
/// of its node. Without a triangle that can be drawn the file has an empty scene.
pub fn write_model(model: &LoadedModel, name: &str) -> Vec<u8> {
    let mut out = GlbWriter::new();
    // As gray as a mesh without a material is in a view.
    let gray = Material::from_srgb_f32("", [0.7, 0.7, 0.7, 1.0], 0.0, 0.5);
    let pieces = model.meshes.iter().filter_map(|mesh| {
        let geometry = out.geometry(&mesh.positions, &mesh.normals, &mesh.indices)?;
        Some((
            geometry,
            model.materials.get(mesh.material).unwrap_or(&gray),
        ))
    });
    let pieces: Vec<_> = pieces.collect();
    out.node(name, &pieces, &crate::math::IDENTITY);
    out.finish()
}

/// Writes meshes from anywhere as GLB. They are in millimetres with Z up, as all scenes here, and the root
/// turns them into glTF's metres with Y up.
///
/// ```
/// use pcb_scene3d::Material;
/// use pcb_scene3d::glb::GlbWriter;
/// use pcb_scene3d::math::translate;
///
/// let mut glb = GlbWriter::new();
/// let corners = [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
/// let face = glb.geometry(&corners, &[[0.0, 0.0, 1.0]; 3], &[0, 1, 2]);
/// let red = Material::from_srgb_f32("red", [0.8, 0.1, 0.1, 1.0], 0.0, 0.5);
/// for (name, x) in [("left", -20.0), ("right", 20.0)] {
///     // Both nodes share one mesh.
///     let pieces: Vec<_> = face.iter().map(|face| (*face, &red)).collect();
///     glb.node(name, &pieces, &translate(x, 0.0, 0.0));
/// }
/// assert!(glb.finish().starts_with(b"glTF"));
/// ```
#[derive(Default)]
pub struct GlbWriter {
    gltf: Gltf,
    geometries: Vec<Value>,
    /// The place of each material by its values.
    materials: HashMap<(String, [u32; 6]), usize>,
    /// The mesh of the same pieces.
    meshes: HashMap<Vec<(usize, usize)>, usize>,
    nodes: Vec<usize>,
}

/// The vertices and triangles of a [`GlbWriter`], stored once however often they are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry(usize);

impl std::fmt::Debug for GlbWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlbWriter")
            .field("geometries", &self.geometries.len())
            .field("nodes", &self.nodes.len())
            .finish_non_exhaustive()
    }
}

impl GlbWriter {
    /// A file without anything in it.
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores triangles, three indices each. Normals that are not one unit vector for each position are left
    /// out. `None` without a triangle, or with a position that is not finite or not there.
    pub fn geometry(
        &mut self,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        indices: &[u32],
    ) -> Option<Geometry> {
        let geometry = self.gltf.geometry(positions, normals, indices)?;
        self.geometries.push(geometry);
        Some(Geometry(self.geometries.len() - 1))
    }

    /// Adds a body: geometry of this writer, each with its material, moved by a matrix. Without pieces
    /// nothing is added, nor at a place that is not finite.
    pub fn node(&mut self, name: &str, pieces: &[(Geometry, &Material)], matrix: &Mat4) {
        if !matrix.iter().all(|v| v.is_finite()) {
            return;
        }
        let mut key = Vec::with_capacity(pieces.len());
        for (geometry, material) in pieces {
            let [r, g, b, a] = material.color;
            let values = [r, g, b, a, material.metallic, material.roughness].map(f32::to_bits);
            let known = self.materials.entry((material.name.clone(), values));
            let index = *known.or_insert_with(|| self.gltf.material(material));
            key.push((geometry.0, index));
        }
        let mesh = if let Some(mesh) = self.meshes.get(&key) {
            *mesh
        } else {
            let primitives = key.iter().filter_map(|(geometry, material)| {
                let mut primitive = self.geometries.get(*geometry)?.clone();
                primitive["material"] = json!(material);
                Some(primitive)
            });
            let primitives = primitives.collect();
            let Some(mesh) = self.gltf.mesh(name, primitives) else {
                return;
            };
            self.meshes.insert(key, mesh);
            mesh
        };
        let node = json!({ "name": name, "mesh": mesh, "matrix": matrix });
        self.nodes.push(self.gltf.node(node));
    }

    /// The file.
    pub fn finish(self) -> Vec<u8> {
        self.gltf
            .finish("scene", self.nodes, json!({ "units": "m" }))
    }
}

/// Writes the scene as GLB, loading component models through `loader`. Models are loaded
/// once per distinct path or embedded file. The root converts the scene's
/// millimetres to metres, including all component translations. [`Glb::failed`] names the models that are
/// missing in the file.
pub fn write_glb(scene: &Scene, board: &Board, loader: &mut dyn ModelLoader) -> Glb {
    let mut g = Gltf::default();
    let materials: Vec<usize> = scene.materials.iter().map(|m| g.material(m)).collect();
    let mut children = Vec::new();
    for mesh in &scene.meshes {
        let Some(p) = g.primitive(mesh, &materials) else {
            continue;
        };
        if let Some(mi) = g.mesh(&mesh.name, vec![p]) {
            children.push(g.node(json!({ "name": mesh.name, "mesh": mi })));
        }
    }
    // Each distinct model is loaded once; each opacity it is shown at is one glTF mesh.
    let mut loaded: HashMap<ModelKey, Result<Uploaded, ModelError>> = HashMap::new();
    let mut failed = Vec::new();
    let mut meshes: HashMap<(ModelKey, u32), Option<usize>> = HashMap::new();
    for c in &scene.components {
        let Some(comp) = board.components.get(c.component) else {
            continue;
        };
        let mut kids = Vec::new();
        for m in &c.models {
            let gltf_mesh = if let Some(mesh) = &m.generated {
                g.primitive(mesh, &materials)
                    .and_then(|p| g.mesh(&mesh.name, vec![p]))
            } else {
                let Some(model) = comp.models_of(scene.model_set).get(m.model) else {
                    continue;
                };
                let Some(key) = ModelKey::new(model) else {
                    continue;
                };
                let read = loaded.entry(key).or_insert_with(|| {
                    let uploaded = g.upload(loader.try_load(model)?);
                    let is_seen = !uploaded.primitives.is_empty();
                    is_seen.then_some(uploaded).ok_or(ModelError::Empty)
                });
                match read {
                    Ok(model) => *meshes
                        .entry((key, m.opacity.to_bits()))
                        .or_insert_with(|| g.loaded(key.name(), model, m.opacity)),
                    Err(error) => {
                        failed.push(FailedModel {
                            component: c.component,
                            path: key.name().to_owned(),
                            error: *error,
                        });
                        None
                    }
                }
            };
            if let Some(mi) = gltf_mesh {
                kids.push(g.node(json!({ "mesh": mi, "matrix": m.transform })));
            }
        }
        if kids.is_empty()
            && let Some(ph) = &c.placeholder
            && let Some(mi) = g
                .primitive(ph, &materials)
                .and_then(|p| g.mesh(&format!("{}_placeholder", c.designator), vec![p]))
        {
            kids.push(g.node(json!({ "mesh": mi })));
        }
        let side = match c.side {
            ecad_model::layer::Side::Top => "top",
            ecad_model::layer::Side::Bottom => "bottom",
        };
        let mut node = json!({
            "name": c.designator,
            "matrix": c.transform,
            "extras": {
                "designator": c.designator,
                "value": comp.value,
                "footprint": comp.footprint,
                "side": side,
            }
        });
        // A part that shows nothing is still in the scene; glTF forbids an empty array.
        if !kids.is_empty() {
            node["children"] = json!(kids);
        }
        children.push(g.node(node));
    }
    let extras = json!({
        "units": "m",
        "origin_nm": [scene.origin.x, scene.origin.y],
        "thickness_mm": scene.thickness,
    });
    Glb {
        bytes: g.finish("pcb", children, extras),
        failed,
    }
}
