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
    fn view(&mut self, bytes: &[u8], target: u32) -> usize {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
        let offset = self.bin.len();
        self.bin.extend_from_slice(bytes);
        self.views.push(json!({
            "buffer": 0, "byteOffset": offset, "byteLength": bytes.len(), "target": target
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
        if m.color[3] < 0.999 {
            v["alphaMode"] = json!("BLEND");
        }
        self.materials.push(v);
        self.materials.len() - 1
    }

    /// Adds a primitive for a mesh, with `material` already a glTF material index.
    fn primitive(&mut self, mesh: &Mesh, material: usize) -> Option<Value> {
        if mesh.is_empty() {
            return None;
        }
        let (lo, hi) = mesh.bounds()?;
        let pos: Vec<u8> = mesh
            .positions
            .iter()
            .flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes()))
            .collect();
        let nor: Vec<u8> = mesh
            .normals
            .iter()
            .flat_map(|p| p.iter().flat_map(|v| v.to_le_bytes()))
            .collect();
        let idx: Vec<u8> = mesh.indices.iter().flat_map(|v| v.to_le_bytes()).collect();
        let pv = self.view(&pos, 34962);
        let nv = self.view(&nor, 34962);
        let iv = self.view(&idx, 34963);
        let n = mesh.positions.len();
        self.accessors.push(json!({
            "bufferView": pv, "componentType": 5126, "count": n, "type": "VEC3",
            "min": lo, "max": hi
        }));
        self.accessors.push(json!({
            "bufferView": nv, "componentType": 5126, "count": n, "type": "VEC3"
        }));
        self.accessors.push(json!({
            "bufferView": iv, "componentType": 5125, "count": mesh.indices.len(), "type": "SCALAR"
        }));
        let a = self.accessors.len();
        Some(json!({
            "attributes": { "POSITION": a - 3, "NORMAL": a - 2 },
            "indices": a - 1,
            "material": material,
        }))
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

    /// A glTF mesh for a loaded model, its material alphas multiplied by `opacity`.
    fn loaded(&mut self, name: &str, model: &LoadedModel, opacity: f32) -> Option<usize> {
        let mats: Vec<usize> = model
            .materials
            .iter()
            .map(|m| {
                let mut m = m.clone();
                m.color[3] *= opacity;
                self.material(&m)
            })
            .collect();
        let prims: Vec<Value> = model
            .meshes
            .iter()
            .filter_map(|m| {
                let mat = mats.get(m.material).copied().unwrap_or(0);
                self.primitive(m, mat)
            })
            .collect();
        self.mesh(name, prims)
    }
}

/// Writes the scene as GLB, loading component models through `loader`. Models are loaded
/// once per distinct path or embedded file.
pub fn write_glb(scene: &Scene, board: &Board, loader: &mut dyn ModelLoader) -> Vec<u8> {
    let mut g = Gltf::default();
    let materials: Vec<usize> = scene.materials.iter().map(|m| g.material(m)).collect();
    let mut children = Vec::new();
    for mesh in &scene.meshes {
        let mat = materials.get(mesh.material).copied().unwrap_or(0);
        let Some(p) = g.primitive(mesh, mat) else {
            continue;
        };
        if let Some(mi) = g.mesh(&mesh.name, vec![p]) {
            children.push(g.node(json!({ "name": mesh.name, "mesh": mi })));
        }
    }
    // Each distinct model is loaded once; each opacity it is shown at is one glTF mesh.
    let mut loaded: HashMap<ModelKey, Option<LoadedModel>> = HashMap::new();
    let mut meshes: HashMap<(ModelKey, u32), Option<usize>> = HashMap::new();
    for c in &scene.components {
        let comp = &board.components[c.component];
        let mut kids = Vec::new();
        for m in &c.models {
            let model = &comp.models[m.model];
            let gltf_mesh = if let Some(mesh) = &m.generated {
                let mat = materials.get(mesh.material).copied().unwrap_or(0);
                g.primitive(mesh, mat)
                    .and_then(|p| g.mesh(&mesh.name, vec![p]))
            } else {
                let Some(key) = ModelKey::new(model) else {
                    continue;
                };
                *meshes.entry((key, m.opacity.to_bits())).or_insert_with(|| {
                    loaded
                        .entry(key)
                        .or_insert_with(|| loader.load(model))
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
        {
            let mat = materials.get(ph.material).copied().unwrap_or(0);
            if let Some(mi) = g
                .primitive(ph, mat)
                .and_then(|p| g.mesh(&format!("{}_placeholder", c.designator), vec![p]))
            {
                kids.push(g.node(json!({ "mesh": mi })));
            }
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
            "units": "mm",
            "origin_nm": [scene.origin.x, scene.origin.y],
            "thickness_mm": scene.thickness,
        }
    });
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
