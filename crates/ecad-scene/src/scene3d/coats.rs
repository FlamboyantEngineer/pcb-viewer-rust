//! How thick copper and solder mask lie on a laminate.

use std::collections::HashMap;

use super::{CpuMesh, MeshId, Scene3dData, Surface};

/// Copper and mask on one side of a laminate are together thinner than this, in millimetres.
const COAT: f64 = 0.4;

/// The thickness on the bottom and on the top, in millimetres.
pub(super) type Coats = [f64; 2];

fn is_laminate(mesh: &CpuMesh) -> bool {
    let is_board = matches!(mesh.surface, Surface::Laminate | Surface::FlexLaminate);
    mesh.id.component.is_none() && is_board
}

impl Scene3dData {
    /// How thick copper and solder mask lie on the bottom and the top of a laminate, along Z of its own
    /// frame. A board touches others with them and not with the laminate, which alone is thinner than
    /// the board. They count also where they were left out of the scene. 0 for any other mesh.
    pub(crate) fn coats(&self, mesh: &CpuMesh) -> Coats {
        if !is_laminate(mesh) {
            return [0.0; 2];
        }
        if let Some(instance) = self.instances.get(&mesh.id.instance) {
            let part = instance.parts.get(&mesh.id);
            return part.map_or([0.0; 2], |p| p.coats);
        }
        let whole = self.whole.as_ref();
        let kept = whole.and_then(|w| w.coats.get(&mesh.id)).copied();
        kept.unwrap_or_else(|| self.found_coats(mesh))
    }

    /// Those of the laminates of the scene's own board.
    pub(super) fn own_coats(&self) -> HashMap<MeshId, Coats> {
        let own = self.meshes.iter().filter(|m| m.id.instance == 0);
        own.filter(|m| is_laminate(m))
            .map(|m| (m.id, self.coats(m)))
            .collect()
    }

    /// From the meshes of the scene's own board, which is in the scene as it is.
    fn found_coats(&self, laminate: &CpuMesh) -> Coats {
        let mut out = [0.0_f64; 2];
        let (low, high) = laminate.bounds;
        let coats = self.meshes.iter().filter(|m| {
            let is_coat = matches!(m.surface, Surface::Mask | Surface::CoveredCopper);
            m.id.instance == laminate.id.instance
                && m.id.component.is_none()
                && (is_coat || m.surface.is_copper())
        });
        for coat in coats {
            let (bottom, top) = coat.bounds;
            let over = [low[2] - bottom[2], top[2] - high[2]].map(f64::from);
            for (thickness, over) in out.iter_mut().zip(over) {
                // Farther away it is on another region of a board that is part rigid and part flexible.
                if over < COAT {
                    *thickness = thickness.max(over);
                }
            }
        }
        out
    }
}
