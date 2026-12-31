//! Some meshes in colours of their own, with the rest of the scene faded, as every other part of the
//! view sees them: painting, cut faces and picking.

use std::collections::HashMap;
use std::sync::Arc;

use egui::Color32;

use super::fields::FieldFrame;
use super::materials::{Look, Piece};
use super::{CpuMesh, MeshId, Scene3dView, is_drawn_as_lines};

/// How a mesh of a [`MeshHighlight`] is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighlightedMesh {
    /// Its colour, taken as opaque.
    pub color: Color32,
    /// How much of it is seen, from 0 to 1.
    pub presence: f32,
}

/// A colour that a [`MeshHighlight`] lays over a mesh or over some of its triangles, such as those of a face.
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightedSurface {
    /// The mesh that it lies on, which keeps the look it has.
    pub mesh: MeshId,
    /// Three corners for each triangle, as in [`CpuMesh::indices`]. `None` is all of the mesh.
    pub triangles: Option<Arc<[u32]>>,
    /// The colour. With a `presence` below 1 it is a tint, and the look of the mesh is seen in it.
    pub look: HighlightedMesh,
}

/// Which meshes stand out in a [`Scene3dView`], and how much is seen of the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshHighlight {
    /// The meshes that stand out. One that the scene shows without a pixel stays unseen.
    pub meshes: HashMap<MeshId, HighlightedMesh>,
    /// Colours that lie on meshes, also on one in `meshes`.
    pub surfaces: Vec<HighlightedSurface>,
    /// How much of `meshes` and `surfaces` is seen through what is before them, from 0, nothing, to 1. Unlike with `rest`, clicks still find what is before them.
    pub through: f32,
    /// How much is seen of every other mesh, from 0 to 1. Below 1, clicks go through them.
    pub rest: f32,
}

impl Default for MeshHighlight {
    /// Nothing stands out and nothing fades.
    fn default() -> Self {
        Self {
            meshes: HashMap::new(),
            surfaces: Vec::new(),
            through: 0.0,
            rest: 1.0,
        }
    }
}

/// From 0 to 1; not a number shows nothing.
pub(super) fn share(opacity: f32) -> f32 {
    if opacity > 0.0 { opacity.min(1.0) } else { 0.0 }
}

impl MeshHighlight {
    /// Shows what `other` shows too. Of a mesh that both name the look of `other` wins, and the rest
    /// fades as far as the one says that fades it more. What is seen through others is so by the larger share.
    pub fn join(&mut self, other: Self) {
        self.meshes.extend(other.meshes);
        self.surfaces.extend(other.surfaces);
        self.through = share(self.through).max(share(other.through));
        self.rest = share(self.rest).min(share(other.rest));
    }

    /// How much is left of a mesh that is seen by `own` without the highlight.
    fn presence(&self, mesh: MeshId, own: f32) -> f32 {
        let named = self.meshes.get(&mesh);
        named.map_or_else(|| own * share(self.rest), |h| share(h.presence))
    }
}

impl FieldFrame {
    /// How much of a mesh of the scene, or of the cut face in it, is seen.
    pub fn presence(&self, mesh: usize, id: MeshId) -> f32 {
        let own = self.surrounded(mesh) * self.looks.seen(id);
        let highlight = self.highlight.as_ref();
        highlight.map_or(own, |h| h.presence(id, own))
    }

    /// Whether the pointer finds a mesh that it finds `without` a highlight. It goes through what is
    /// faded, and finds what stands out also when that is see-through.
    pub fn finds(&self, id: MeshId, without: bool) -> bool {
        self.highlight
            .as_ref()
            .map_or(without, |h| match h.meshes.get(&id) {
                Some(named) => share(named.presence) > 0.0,
                None => without && share(h.rest) >= 1.0,
            })
    }

    /// Whether a mesh, or the cut face `drawn` in it, hides the fields behind it.
    pub fn blocks(&self, mesh: usize, drawn: &CpuMesh) -> bool {
        // A fully transparent model has no pixels to hide anything with.
        if !drawn.has_pixels() {
            return false;
        }
        if let Some(materials) = &self.materials {
            // What the materials show see-through hides nothing either.
            return self.finds(drawn.id, materials.is_solid(mesh));
        }
        !self.shows_through()
            && !is_drawn_as_lines(self.wireframe, drawn)
            && self.finds(drawn.id, self.surrounded(mesh) >= 1.0)
    }

    /// What of a mesh is seen through what is before it: the colour, how much of it, and the triangles, where
    /// it is not all of the mesh.
    pub fn through(
        &self,
        drawn: &CpuMesh,
    ) -> impl Iterator<Item = (Color32, f32, Option<Arc<[u32]>>)> {
        let highlight = self.highlight.as_deref().filter(|_| drawn.has_pixels());
        let surfaces = highlight.into_iter().flat_map(|h| &h.surfaces);
        let surfaces = surfaces.filter(|s| s.mesh == drawn.id);
        let tint = surfaces.clone().rfind(|s| s.triangles.is_none());
        let named = highlight.and_then(|h| h.meshes.get(&drawn.id));
        let whole = named.or(tint.map(|s| &s.look)).map(|look| (look, None));
        let faces =
            surfaces.filter_map(|s| Some((&s.look, Some(Arc::clone(s.triangles.as_ref()?)))));
        let all = whole.into_iter().chain(faces);
        let shown = share(highlight.map_or(0.0, |h| h.through));
        let all = all.map(move |(look, on)| (look.color, shown * share(look.presence), on));
        all.filter(|(_, opacity, _)| *opacity > 0.0)
    }

    /// The surfaces that stand out from a mesh of the scene, to draw over it.
    fn surfaces(&self, drawn: &CpuMesh, dim: f32) -> impl Iterator<Item = Piece> {
        let all = self.highlight.iter().flat_map(|h| &h.surfaces);
        let own = all.filter(|s| s.mesh == drawn.id && drawn.has_pixels());
        own.map(move |s| Piece {
            look: Look::plain(s.look.color, share(s.look.presence), dim),
            indices: s.triangles.clone(),
        })
    }

    /// What to draw over a mesh of the scene, or over the cut face `drawn` in it: the surfaces that stand
    /// out, and on top what is under the pointer.
    pub fn over(&self, drawn: &CpuMesh, is_cut: bool, dim: f32) -> Vec<Piece> {
        let mut out = Vec::new();
        if !is_cut {
            out.extend(self.surfaces(drawn, dim));
        }
        if let Some(pointed) = &self.pointed {
            out.extend(pointed.over(drawn.id, is_cut, dim));
        }
        out
    }

    /// The pieces to draw of a mesh of the scene, or of the cut face `drawn` in it. `None` is all of it
    /// with its own surface, and an empty list is nothing. `dim` is how far the scene fades toward the background.
    pub fn pieces(
        &self,
        mesh: usize,
        drawn: &CpuMesh,
        is_cut: bool,
        dim: f32,
    ) -> Option<Vec<Piece>> {
        let highlight = self.highlight.as_ref();
        let named = highlight.and_then(|h| h.meshes.get(&drawn.id));
        if let Some(named) = named.filter(|_| drawn.has_pixels()) {
            let look = Look::plain(named.color, share(named.presence), dim);
            return Some(vec![Piece::from(look)]);
        }
        let all = self.materials.as_ref()?;
        let mut pieces = if is_cut {
            all.cut_face(mesh).into_iter().map(Piece::from).collect()
        } else {
            all.pieces(mesh)
        };
        for piece in &mut pieces {
            let left = &mut piece.look.presence;
            *left *= self.looks.seen(drawn.id);
            *left = highlight.map_or(*left, |h| h.presence(drawn.id, *left));
        }
        Some(pieces)
    }
}

impl Scene3dView {
    /// Shows some meshes in colours of their own and fades the rest, whatever their surface is, cut
    /// faces included. The scene stays as it is and nothing is uploaded; layers, fields and materials
    /// that are shown go on. It stays for another scene, by the names of the meshes. `None` ends it.
    pub fn set_highlight(&mut self, highlight: Option<Arc<MeshHighlight>>) {
        if self.given.highlight != highlight {
            self.given.highlight = highlight;
            self.given.highlight_serial += 1;
        }
    }

    /// What stands out.
    pub fn highlight(&self) -> Option<&Arc<MeshHighlight>> {
        self.given.highlight.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use pcb_scene3d::math::IDENTITY;
    use pcb_scene3d::mesh::Mesh;

    use super::super::cut::CutFrame;
    use super::super::{Scene3dData, Surface, m32};
    use super::*;

    /// PV-CONTACT-6.4
    #[test]
    fn every_surface_fades_with_its_cut_faces_and_keeps_its_own_look() {
        let mut data = Scene3dData::default();
        for name in ["board_faces", "copper_top", "mask_top", "part"] {
            let mut mesh = Mesh::new(name, 0);
            mesh.triangle([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
            data.push(&mesh, &[], m32(&IDENTITY), None);
        }
        let surfaces = [Surface::Laminate, Surface::Copper, Surface::Mask];
        for (mesh, surface) in data.meshes.iter_mut().zip(surfaces) {
            mesh.surface = surface;
        }
        let part = data.meshes[3].id;
        let own = HighlightedMesh {
            color: Color32::from_rgb(255, 0, 0),
            presence: 0.6,
        };
        let mut frame = FieldFrame::plain(CutFrame::default());
        frame.highlight = Some(Arc::new(MeshHighlight {
            meshes: [(part, own)].into(),
            rest: 0.25,
            ..MeshHighlight::default()
        }));
        for (i, mesh) in data.meshes[..3].iter().enumerate() {
            assert!((frame.presence(i, mesh.id) - 0.25).abs() < 1e-6);
            for is_cut in [false, true] {
                assert!(frame.pieces(i, mesh, is_cut, 0.0).is_none());
            }
            assert!(!frame.blocks(i, mesh));
        }
        assert!(frame.blocks(3, &data.meshes[3]));
        for is_cut in [false, true] {
            let pieces = frame.pieces(3, &data.meshes[3], is_cut, 0.5);
            let Some([piece]) = pieces.as_deref() else {
                panic!("{pieces:?}");
            };
            assert_eq!(piece.look, Look::plain(own.color, 0.6, 0.5));
        }
        data.meshes[3].color[3] = 0.0;
        let pieces = frame.pieces(3, &data.meshes[3], false, 0.0);
        assert!(pieces.is_none(), "it stays unseen");
    }
}
