//! Some meshes in colours of their own, with the rest of the scene faded, as every other part of the
//! view sees them: painting, cut faces and picking.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui::Color32;

use super::fields::FieldFrame;
use super::materials::{Look, Piece};
use super::{CpuMesh, MeshId, Scene3dData, Scene3dView, is_drawn_as_lines};

/// How a mesh of a [`MeshHighlight`] is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighlightedMesh {
    /// Its colour, taken as opaque.
    pub color: Color32,
    /// How much of it is seen, from 0 to 1.
    pub presence: f32,
}

impl HighlightedMesh {
    /// What is the same for all that is seen through others as one surface.
    fn seen_as(self) -> (Color32, u32) {
        (self.color.to_opaque(), share(self.presence).to_bits())
    }
}

/// A colour that a [`MeshHighlight`] lays over a mesh or over some of its triangles, such as those of a face.
#[derive(Debug, Clone, PartialEq)]
pub struct HighlightedSurface {
    /// The mesh that it lies on, which keeps the look it has.
    pub mesh: MeshId,
    /// Three corners for each triangle, as in [`CpuMesh::indices`]. `None` is all of the mesh. They hold for the
    /// geometry that the mesh has when they are given ([`Scene3dView::set_highlight`]).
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
    /// How much of `meshes` and `surfaces` is seen through what is before them, from 0, nothing, to 1. What has one colour is seen there as one surface, the nearest. Unlike with `rest`, clicks still find what is before them.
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

/// The corners and the triangles of a mesh.
type Buffers = (Arc<[f32]>, Arc<[u32]>);

/// How many numbers of [`CpuMesh::vertices`] are one corner.
const STRIDE: usize = 6;

/// Whether a mesh has the geometry that triangles were chosen on.
fn is_geometry((vertices, indices): &Buffers, mesh: &CpuMesh) -> bool {
    (Arc::ptr_eq(vertices, &mesh.vertices) || *vertices == mesh.vertices)
        && (Arc::ptr_eq(indices, &mesh.indices) || *indices == mesh.indices)
}

/// Triangles by their look.
type Faces = Vec<(HighlightedMesh, Arc<[u32]>)>;

/// The triangles of faces that look alike, each once, as one list.
fn together<'a>(faces: impl Iterator<Item = &'a HighlightedSurface>) -> Faces {
    let mut kinds: Vec<(HighlightedMesh, Vec<&Arc<[u32]>>)> = Vec::new();
    let mut places = HashMap::new();
    for face in faces {
        let Some(list) = &face.triangles else {
            continue;
        };
        let place = *(places.entry(face.look.seen_as())).or_insert(kinds.len());
        match kinds.get_mut(place) {
            Some((_, lists)) => lists.push(list),
            None => kinds.push((face.look, vec![list])),
        }
    }
    let join = |(look, lists): (HighlightedMesh, Vec<&Arc<[u32]>>)| {
        if let [one] = lists.as_slice() {
            return (look, Arc::clone(one));
        }
        let mut known = HashSet::new();
        let triangles = lists.iter().flat_map(|list| list.as_chunks::<3>().0);
        let new = triangles.filter(|t| known.insert(**t)).flatten();
        (look, new.copied().collect())
    };
    kinds.into_iter().map(join).collect()
}

/// A highlight as a scene shows it.
#[derive(Debug)]
pub(super) struct Lit {
    pub of: Arc<MeshHighlight>,
    /// The places of its surfaces by the mesh that they lie on, without those that are of another geometry
    /// than the scene has.
    surfaces: HashMap<MeshId, Vec<usize>>,
    /// The faces among them that are seen through others, by the mesh and the look.
    ghosts: HashMap<MeshId, Faces>,
    /// What the triangles count in, by the mesh. One that the scene did not have yet is not there.
    made_for: HashMap<MeshId, Buffers>,
    /// Whether the scene has a mesh that triangles do not fit.
    has_misfits: bool,
}

impl Lit {
    /// `made_for` is the geometry of the triangles, as far as it is known. Of the other meshes it is that
    /// of `data`.
    fn new(
        of: Arc<MeshHighlight>,
        mut made_for: HashMap<MeshId, Buffers>,
        data: &Scene3dData,
    ) -> Self {
        let mut surfaces: HashMap<MeshId, Vec<usize>> = HashMap::new();
        let mut fits: HashMap<MeshId, bool> = HashMap::new();
        let mut has_misfits = false;
        for (i, surface) in of.surfaces.iter().enumerate() {
            let id = surface.mesh;
            if let Some(list) = &surface.triangles {
                let Some(mesh) = data.mesh(id) else {
                    continue;
                };
                let is_same = *fits.entry(id).or_insert_with(|| {
                    let buffers = || (Arc::clone(&mesh.vertices), Arc::clone(&mesh.indices));
                    is_geometry(made_for.entry(id).or_insert_with(buffers), mesh)
                });
                let corners = mesh.vertices.len() / STRIDE;
                // OpenGL reads past the buffer without a word.
                if !is_same || list.iter().any(|i| *i as usize >= corners) {
                    has_misfits = true;
                    continue;
                }
            }
            surfaces.entry(id).or_default().push(i);
        }
        let on = |own: &[usize]| together(own.iter().filter_map(|i| of.surfaces.get(*i)));
        let ghosts = (surfaces.iter().filter(|_| of.through > 0.0))
            .map(|(id, own)| (*id, on(own)))
            .collect();
        Self {
            of,
            surfaces,
            ghosts,
            made_for,
            has_misfits,
        }
    }

    /// The surfaces that lie on a mesh, in their order.
    fn on(&self, mesh: MeshId) -> impl DoubleEndedIterator<Item = &HighlightedSurface> + Clone {
        let own = self.surfaces.get(&mesh).into_iter().flatten();
        own.filter_map(|i| self.of.surfaces.get(*i))
    }
}

impl FieldFrame {
    /// How much of a mesh of the scene, or of the cut face in it, is seen.
    pub fn presence(&self, mesh: usize, id: MeshId) -> f32 {
        let own = self.surrounded(mesh) * self.looks.seen(id);
        let highlight = self.highlight.as_ref();
        highlight.map_or(own, |h| h.of.presence(id, own))
    }

    /// Whether the pointer finds a mesh that it finds `without` a highlight. It goes through what is
    /// faded, and finds what stands out also when that is see-through.
    pub fn finds(&self, id: MeshId, without: bool) -> bool {
        self.highlight
            .as_ref()
            .map_or(without, |h| match h.of.meshes.get(&id) {
                Some(named) => share(named.presence) > 0.0,
                None => without && share(h.of.rest) >= 1.0,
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
        let highlight = self.highlight.as_deref();
        let highlight = highlight.filter(|h| h.of.through > 0.0 && drawn.has_pixels());
        let mut surfaces = highlight.into_iter().flat_map(|h| h.on(drawn.id));
        let tint = surfaces.rfind(|s| s.triangles.is_none());
        let named = highlight.and_then(|h| h.of.meshes.get(&drawn.id));
        let whole = named.or(tint.map(|s| &s.look));
        // A face that looks like the whole of its mesh is seen with it.
        let is_apart =
            move |look: &HighlightedMesh| whole.is_none_or(|w| w.seen_as() != look.seen_as());
        let faces = highlight.and_then(|h| h.ghosts.get(&drawn.id));
        let faces = (faces.into_iter().flatten())
            .filter(move |(look, _)| is_apart(look))
            .map(|(look, on)| (look, Some(Arc::clone(on))));
        let whole = whole.map(|look| (look, None));
        let all = whole.into_iter().chain(faces);
        let shown = share(highlight.map_or(0.0, |h| h.of.through));
        let all = all.map(move |(look, on)| (look.color, shown * share(look.presence), on));
        all.filter(|(_, opacity, _)| *opacity > 0.0)
    }

    /// The surfaces that stand out from a mesh of the scene, to draw over it.
    fn surfaces(&self, drawn: &CpuMesh, dim: f32) -> impl Iterator<Item = Piece> {
        let highlight = self.highlight.iter().filter(|_| drawn.has_pixels());
        let own = highlight.flat_map(|h| h.on(drawn.id));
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
        let named = highlight.and_then(|h| h.of.meshes.get(&drawn.id));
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
            *left = highlight.map_or(*left, |h| h.of.presence(drawn.id, *left));
        }
        Some(pieces)
    }
}

impl Scene3dView {
    /// Shows some meshes in colours of their own and fades the rest, whatever their surface is, cut
    /// faces included. The scene stays as it is and nothing is uploaded; layers, fields and materials
    /// that are shown go on. It stays for another scene, by the names of the meshes. `None` ends it.
    ///
    /// [`HighlightedSurface::triangles`] are those of the scene shown now, or of the first one that has the mesh.
    /// They are not seen while the mesh has another geometry: give them anew after [`Self::set_data`].
    pub fn set_highlight(&mut self, highlight: Option<Arc<MeshHighlight>>) {
        let Some(next) = highlight else {
            if self.given.highlight.take().is_some() {
                self.given.highlight_serial += 1;
            }
            return;
        };
        if let Some(shown) = &self.given.highlight
            && (Arc::ptr_eq(&shown.of, &next) || shown.of == next)
        {
            // Given again, its triangles are those of the scene shown now.
            if !shown.has_misfits {
                return;
            }
        } else {
            self.given.highlight_serial += 1;
        }
        let lit = Lit::new(next, HashMap::new(), &self.data);
        self.given.highlight = Some(Arc::new(lit));
    }

    /// Finds the surfaces of the highlight in another scene.
    pub(super) fn highlight_again(&mut self) {
        if let Some(shown) = &self.given.highlight {
            let (of, made_for) = (Arc::clone(&shown.of), shown.made_for.clone());
            self.given.highlight = Some(Arc::new(Lit::new(of, made_for, &self.data)));
        }
    }

    /// What stands out.
    pub fn highlight(&self) -> Option<&Arc<MeshHighlight>> {
        self.given.highlight.as_ref().map(|lit| &lit.of)
    }
}

#[cfg(test)]
mod tests {
    use pcb_scene3d::math::IDENTITY;
    use pcb_scene3d::mesh::Mesh;

    use super::super::cut::CutFrame;
    use super::super::{Surface, m32};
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
        let highlight = MeshHighlight {
            meshes: [(part, own)].into(),
            rest: 0.25,
            ..MeshHighlight::default()
        };
        let lit = Lit::new(Arc::new(highlight), HashMap::new(), &data);
        frame.highlight = Some(Arc::new(lit));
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

    fn body(corners: usize) -> Arc<Scene3dData> {
        let mut mesh = Mesh::new("body", 0);
        mesh.prism(
            &[pcb_scene3d::mesh::circle([0.0; 2], 5.0, corners)],
            0.0,
            5.0,
        );
        let look = pcb_scene3d::Material::from_srgb_f32("gray", [0.5; 4], 0.0, 0.5);
        Arc::new(Scene3dData::from_meshes([(mesh, look)]))
    }

    fn lit_face(mesh: MeshId, triangles: &[u32]) -> Arc<MeshHighlight> {
        Arc::new(MeshHighlight {
            surfaces: vec![HighlightedSurface {
                mesh,
                triangles: Some(triangles.into()),
                look: HighlightedMesh {
                    color: Color32::RED,
                    presence: 1.0,
                },
            }],
            through: 0.5,
            ..MeshHighlight::default()
        })
    }

    /// How many faces are drawn on the first mesh, in place and through others.
    fn faces(view: &mut Scene3dView) -> [usize; 2] {
        let data = Arc::clone(&view.data);
        let (frame, mesh) = (view.field_frame(1.0), &data.meshes[0]);
        [
            frame.over(mesh, false, 0.0).len(),
            frame.through(mesh).count(),
        ]
    }

    /// PV-V3D-2.13
    #[test]
    fn triangles_are_drawn_on_the_geometry_that_they_are_of_only() {
        let (coarse, fine) = (body(24), body(64));
        let id = coarse.meshes[0].id;
        assert_eq!(id, fine.meshes[0].id);
        let mut view = Scene3dView::new(Arc::clone(&coarse));
        let triangles = &coarse.meshes[0].indices[..12];
        view.set_highlight(Some(lit_face(id, triangles)));
        assert_eq!(faces(&mut view), [1, 1]);
        view.set_data(Arc::clone(&fine));
        assert_eq!(faces(&mut view), [0, 0]);
        // A scene without the mesh between them, and the same geometry made again.
        view.set_data(Arc::default());
        view.set_data(body(24));
        assert_eq!(faces(&mut view), [1, 1]);
        // Given again it is of the scene that is shown.
        view.set_data(fine);
        let given = view.highlight().cloned();
        view.set_highlight(given);
        assert_eq!(faces(&mut view), [1, 1]);
        // No corner has this number.
        view.set_highlight(Some(lit_face(id, &[0, 1, 1 << 20])));
        assert_eq!(faces(&mut view), [0, 0]);
        // Of a mesh that comes later it is that of the first scene with it.
        let mut view = Scene3dView::new(Arc::default());
        view.set_highlight(Some(lit_face(id, triangles)));
        view.set_data(coarse);
        assert_eq!(faces(&mut view), [1, 1]);
        view.set_data(body(64));
        assert_eq!(faces(&mut view), [0, 0]);
    }

    /// PV-V3D-2.13
    #[test]
    fn each_mesh_finds_its_own_surfaces_in_the_order_given() {
        let mut data = Scene3dData::default();
        for i in 0..50 {
            let mut mesh = Mesh::new(format!("part{i}"), 0);
            mesh.triangle([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
            data.push(&mesh, &[], m32(&IDENTITY), None);
        }
        let surface = |i: usize| HighlightedSurface {
            mesh: data.meshes[i * 7 % 50].id,
            triangles: i.is_multiple_of(3).then(|| [0, 1, 2].into()),
            look: HighlightedMesh {
                color: Color32::from_gray(i as u8),
                presence: 1.0,
            },
        };
        let highlight = MeshHighlight {
            surfaces: (0..120).map(surface).collect(),
            ..MeshHighlight::default()
        };
        let lit = Lit::new(Arc::new(highlight), HashMap::new(), &data);
        for mesh in &data.meshes {
            let all = lit.of.surfaces.iter().filter(|s| s.mesh == mesh.id);
            assert!(lit.on(mesh.id).eq(all));
        }
    }
}
