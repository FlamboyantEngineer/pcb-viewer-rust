//! Another model for one placed component, while the scene is shown.

use super::cache::PreparedModel;
use super::{CpuMesh, EMPTY_BOX, MeshId, Scene3dData, grow, next_generation};
use pcb_scene3d::math::apply;

type Bounds = ([f32; 3], [f32; 3]);

fn joined(boxes: impl Iterator<Item = Bounds>) -> Bounds {
    boxes.fold(EMPTY_BOX, |mut all, b| {
        grow(&mut all, b.0);
        grow(&mut all, b.1);
        all
    })
}

fn is_same(a: &CpuMesh, b: &CpuMesh) -> bool {
    a.vertices == b.vertices && a.indices == b.indices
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
    mesh.bounds = joined(
        (mesh.vertices.as_chunks::<6>().0.iter()).map(|&[x, y, z, ..]| {
            let p = apply(&old.transform, [x, y, z]);
            (p, p)
        }),
    );
    mesh
}

impl Scene3dData {
    /// The scene with the model `new` in place of `old` in one component: `component` of the board
    /// that was added as `instance` ([`MeshId`]). Where the component places `old` several times,
    /// each of them changes. All other components keep their meshes, also those with the same model,
    /// and every placement stays. Give the outcome to
    /// [`Scene3dView::set_data`](super::Scene3dView::set_data), which keeps the camera; the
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
        // Where each mesh of this scene is in the new one.
        let mut moved = Vec::with_capacity(self.meshes.len());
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
                moved.resize(at + old.len(), first);
                at += old.len();
            } else {
                meshes.push(mesh.clone());
                moved.push(first);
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
        for occluder in &mut out.occluders {
            *occluder = occluder.moved(moved[occluder.mesh]);
        }
        // A scene without some of its layers keeps the bounds of the whole.
        let all = joined(meshes.iter().map(|m| m.bounds));
        out.bounds = if joined(self.meshes.iter().map(|m| m.bounds)) == self.bounds {
            all
        } else {
            joined([self.bounds, all].into_iter())
        };
        let shown = meshes
            .iter()
            .find(|m| is_target(m))
            .and_then(|m| m.component);
        if let Some(shown) = shown {
            let own = meshes.iter().filter(|m| m.component == Some(shown));
            out.components.insert(shown, joined(own.map(|m| m.bounds)));
        }
        out.meshes = meshes;
        out.instance_replaced(instance, &self.meshes);
        out.generation = next_generation();
        out.revision = next_generation();
        Some(out)
    }
}
