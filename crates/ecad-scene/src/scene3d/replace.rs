//! Another model for one placed component, while the scene is shown.

use std::sync::Arc;

use super::cache::PreparedModel;
use super::instance::{exact, joined};
use super::{CpuMesh, MeshId, Scene3dData, next_generation};

fn is_same(a: &CpuMesh, b: &CpuMesh) -> bool {
    let same_vertices = Arc::ptr_eq(&a.vertices, &b.vertices) || a.vertices == b.vertices;
    same_vertices && (Arc::ptr_eq(&a.indices, &b.indices) || a.indices == b.indices)
}

/// `new` where `old` is, shown and hidden with it, and as clear as it was made.
fn placed_like(new: &CpuMesh, old: &CpuMesh, prepared: &CpuMesh) -> CpuMesh {
    let mut mesh = new.clone();
    mesh.transform = old.transform;
    mesh.component = old.component;
    mesh.layer = old.layer;
    if prepared.color[3] > 0.0 {
        mesh.color[3] *= old.color[3] / prepared.color[3];
    }
    mesh.bounds = exact(&mesh, &old.transform);
    mesh
}

impl PreparedModel {
    /// Whether a mesh of a scene is one of this model, by its vertices and triangles and wherever it is
    /// placed. It tells which file a mesh comes from when its component has several models, also after the
    /// scene was saved and restored.
    pub fn has(&self, mesh: &CpuMesh) -> bool {
        self.0.iter().any(|own| is_same(own, mesh))
    }
}

impl Scene3dData {
    /// Gives the meshes that are as they were in `before`, by name, corners and triangles, the buffers
    /// they had there. A host that builds its scene again after an edit calls this before
    /// `Scene3dView::set_data`: the view uploads and indexes only what is
    /// new then.
    pub fn reuse_buffers(&mut self, before: &Self) {
        let index = before.index();
        for mesh in &mut self.meshes {
            let old = index.get(&mesh.id).and_then(|i| before.meshes.get(*i));
            if let Some(old) = old.filter(|old| is_same(mesh, old)) {
                mesh.vertices = Arc::clone(&old.vertices);
                mesh.indices = Arc::clone(&old.indices);
            }
        }
    }

    /// The scene with the model `new` in place of `old` in one component: `component` of the board
    /// that was added as `instance` ([`MeshId`]). Where the component places `old` several times,
    /// each of them changes. All other components keep their meshes, also those with the same model,
    /// and every placement stays. Give the outcome to
    /// `Scene3dView::set_data`, which keeps the camera; the
    /// selection stays too, because components keep their numbers.
    ///
    /// The scene gets a new revision, so that values sampled on the old model are refused. For a
    /// preview keep this scene and show the other one.
    ///
    /// `None` when the component does not show `old`, or `new` has nothing to show.
    #[must_use]
    pub fn with_model(
        &self,
        instance: u32,
        component: usize,
        old: &PreparedModel,
        new: &PreparedModel,
    ) -> Option<Self> {
        let (old, new) = (&*old.0, &*new.0);
        if old.is_empty() || new.is_empty() {
            return None;
        }
        let is_target =
            |m: &CpuMesh| (m.id.instance, m.id.component) == (instance, Some(component));
        let bits = |m: &CpuMesh| m.transform.map(f32::to_bits);
        let mut meshes: Vec<CpuMesh> = Vec::with_capacity(self.meshes.len());
        let mut index = 0;
        let mut found = false;
        let mut at = 0;
        while let Some(mesh) = self.meshes.get(at) {
            let run = self.meshes.get(at..at + old.len()).unwrap_or_default();
            let shows_old = !run.is_empty()
                && run
                    .iter()
                    .zip(old)
                    .all(|(a, b)| is_target(a) && bits(a) == bits(mesh) && is_same(a, b));
            let first = meshes.len();
            if shows_old {
                found = true;
                meshes.extend(new.iter().map(|m| placed_like(m, mesh, &old[0])));
                at += old.len();
            } else {
                meshes.push(mesh.clone());
                at += 1;
            }
            if is_target(mesh) {
                for mesh in &mut meshes[first..] {
                    mesh.id = MeshId {
                        instance,
                        component: Some(component),
                        index,
                    };
                    index += 1;
                }
            }
        }
        if !found {
            return None;
        }
        let mut out = self.clone();
        // A scene without some of its layers keeps the bounds of the whole.
        let all = joined(meshes.iter().map(|m| &m.bounds));
        out.bounds = if joined(self.meshes.iter().map(|m| &m.bounds)) == self.bounds {
            all
        } else {
            joined([&self.bounds, &all])
        };
        let shown = meshes
            .iter()
            .find(|m| is_target(m))
            .and_then(|m| m.component);
        if let Some(shown) = shown {
            let own = meshes.iter().filter(|m| m.component == Some(shown));
            out.components.insert(shown, joined(own.map(|m| &m.bounds)));
        }
        out.meshes = meshes;
        out.index = std::sync::OnceLock::new();
        out.bounds_changed();
        out.instance_replaced(instance, &self.meshes);
        out.generation = next_generation();
        out.revision = next_generation();
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use pcb_scene3d::math::IDENTITY;
    use pcb_scene3d::mesh::Mesh;

    use super::super::m32;
    use super::*;

    /// PV-V3D-2.12
    #[test]
    fn a_scene_built_again_has_the_buffers_of_what_stayed() {
        let build = |height: f64| {
            let mut data = Scene3dData::default();
            for (name, height) in [("body", 1.0), ("lid", height)] {
                let mut mesh = Mesh::new(name, 0);
                let ring = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]];
                mesh.prism(&[ring], 0.0, height);
                data.push(&mesh, &[], m32(&IDENTITY), None);
            }
            data
        };
        let before = build(1.0);
        let shares = |after: &Scene3dData| {
            [0, 1].map(|i| {
                let (new, old) = (&after.meshes[i], &before.meshes[i]);
                Arc::ptr_eq(&new.vertices, &old.vertices) && Arc::ptr_eq(&new.indices, &old.indices)
            })
        };
        let mut same = build(1.0);
        assert_eq!(shares(&same), [false; 2]);
        same.reuse_buffers(&before);
        assert_eq!(shares(&same), [true; 2]);
        let mut other = build(2.0);
        other.reuse_buffers(&before);
        assert_eq!(shares(&other), [true, false]);
    }
}
