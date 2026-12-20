//! Writes a [`Scene`] as glTF 2.0 binary (GLB).
//!
//! The root node turns the Z-up scene into glTF's Y-up frame. Board meshes hang off the root;
//! each component is a node named by its designator, with `extras` holding the designator,
//! value, footprint and side so a viewer can pick and highlight it, and one child per model.

use std::collections::HashMap;

use ecad_model::board::Board;
use serde_json::{Value, json};

use crate::loaders::{LoadedModel, ModelKey, ModelLoader};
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
    fn geometry(&mut self, mesh: &Mesh) -> Option<Value> {
        let n = mesh.positions.len();
        if mesh.is_empty()
            || !mesh.indices.len().is_multiple_of(3)
            || mesh.indices.iter().any(|&i| i as usize >= n)
            || mesh.positions.iter().flatten().any(|v| !v.is_finite())
        {
            return None;
        }
        let (lo, hi) = mesh.bounds()?;
        let pv = self.view(
            mesh.positions
                .iter()
                .flatten()
                .flat_map(|v| v.to_le_bytes()),
            34962,
        );
        let position = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": pv, "componentType": 5126, "count": n, "type": "VEC3",
            "min": lo, "max": hi
        }));
        let mut attributes = json!({ "POSITION": position });
        // Without a complete set of usable normals glTF can compute flat
        // normals. Never advertise more normals than the view contains.
        if mesh.normals.len() == n
            && mesh
                .normals
                .iter()
                .all(|&v| (crate::math::dot(v, v) - 1.0).abs() < 1e-4)
        {
            let nv = self.view(
                mesh.normals.iter().flatten().flat_map(|v| v.to_le_bytes()),
                34962,
            );
            attributes["NORMAL"] = json!(self.accessors.len());
            self.accessors.push(json!({
                "bufferView": nv, "componentType": 5126, "count": n, "type": "VEC3"
            }));
        }
        let iv = self.view(mesh.indices.iter().flat_map(|v| v.to_le_bytes()), 34963);
        let indices = self.accessors.len();
        self.accessors.push(json!({
            "bufferView": iv, "componentType": 5125, "count": mesh.indices.len(), "type": "SCALAR"
        }));
        Some(json!({ "attributes": attributes, "indices": indices }))
    }

    fn primitive(&mut self, mesh: &Mesh, materials: &[usize]) -> Option<Value> {
        let mut primitive = self.geometry(mesh)?;
        if let Some(&index) = materials.get(mesh.material) {
            primitive["material"] = json!(index);
        }
        Some(primitive)
    }

    #[allow(clippy::needless_pass_by_value)]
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
            .filter_map(|mesh| Some((mesh.material, self.geometry(mesh)?)))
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
}

/// Small glTF descriptors replace the source model after its first use.
struct Uploaded {
    primitives: Vec<(usize, Value)>,
    materials: Vec<Material>,
}

/// Writes the scene as GLB, loading component models through `loader`. Models are loaded
/// once per distinct path or embedded file. The root converts the scene's
/// millimetres to metres, including all component translations.
pub fn write_glb(scene: &Scene, board: &Board, loader: &mut dyn ModelLoader) -> Vec<u8> {
    encode(scene, board, loader, true)
}

/// Exports the original, unscaled millimetre coordinates for consumers that
/// already convert the model to metres. For standard glTF, use [`write_glb`].
pub fn write_glb_legacy_mm(scene: &Scene, board: &Board, loader: &mut dyn ModelLoader) -> Vec<u8> {
    encode(scene, board, loader, false)
}

fn encode(scene: &Scene, board: &Board, loader: &mut dyn ModelLoader, metres: bool) -> Vec<u8> {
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
    let mut loaded: HashMap<ModelKey, Option<Uploaded>> = HashMap::new();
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
                let Some(model) = comp.models.get(m.model) else {
                    continue;
                };
                let Some(key) = ModelKey::new(model) else {
                    continue;
                };
                *meshes.entry((key, m.opacity.to_bits())).or_insert_with(|| {
                    loaded
                        .entry(key)
                        .or_insert_with(|| loader.load(model).map(|asset| g.upload(asset)))
                        .as_ref()
                        .and_then(|l| g.loaded(key.name(), l, m.opacity))
                })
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
        if kids.is_empty() {
            continue;
        }
        let side = match c.side {
            ecad_model::layer::Side::Top => "top",
            ecad_model::layer::Side::Bottom => "bottom",
        };
        children.push(g.node(json!({
            "name": c.designator,
            "matrix": c.transform,
            "children": kids,
            "extras": {
                "designator": c.designator,
                "value": comp.value,
                "footprint": comp.footprint,
                "side": side,
            }
        })));
    }
    let h = std::f64::consts::FRAC_1_SQRT_2;
    let mut root = json!({
        "name": "pcb",
        "rotation": [-h, 0.0, 0.0, h],
        "extras": {
            "units": if metres { "m" } else { "mm" },
            "origin_nm": [scene.origin.x, scene.origin.y],
            "thickness_mm": scene.thickness,
        }
    });
    if metres {
        root["scale"] = json!([0.001, 0.001, 0.001]);
    }
    // glTF requires every array it carries to be non-empty: leave out what an empty scene
    // does not have.
    if !children.is_empty() {
        root["children"] = json!(children);
    }
    let root = g.node(root);
    while !g.bin.len().is_multiple_of(4) {
        g.bin.push(0);
    }
    let mut doc = json!({
        "asset": { "version": "2.0", "generator": "pcb-scene3d" },
        "scene": 0,
        "scenes": [{ "nodes": [root] }],
        "nodes": g.nodes,
    });
    for (key, items) in [
        ("meshes", g.meshes),
        ("materials", g.materials),
        ("accessors", g.accessors),
        ("bufferViews", g.views),
    ] {
        if !items.is_empty() {
            doc[key] = Value::Array(items);
        }
    }
    if !g.bin.is_empty() {
        doc["buffers"] = json!([{ "byteLength": g.bin.len() }]);
    }
    let mut text = serde_json::to_vec(&doc).unwrap_or_default();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let bin_chunk = if g.bin.is_empty() { 0 } else { 8 + g.bin.len() };
    let total = 12 + 8 + text.len() + bin_chunk;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    if !g.bin.is_empty() {
        out.extend_from_slice(&(g.bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&g.bin);
    }
    out
}
