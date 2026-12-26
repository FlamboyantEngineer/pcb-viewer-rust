//! What a ray meets first: a component, a body or the board.

use ecad_field::V3;
use ecad_field::geometry::{add, scaled};

use super::fields::FieldFrame;
use super::layers::Filter;
use super::{CpuMesh, MeshId, Scene3dData, Surface};
use crate::field::Surroundings;
use crate::field::pick::{Candidate, Picker, slack};

/// The corners of one of a mesh's triangles, in the mesh's own frame.
pub(crate) fn face(mesh: &CpuMesh, indices: [u32; 3]) -> Option<[[f32; 3]; 3]> {
    let vertex = |index: u32| {
        let i = index as usize * 6;
        mesh.vertices.get(i..i + 3)?.first_chunk().copied()
    };
    let [a, b, c] = indices;
    Some([vertex(a)?, vertex(b)?, vertex(c)?])
}

/// The visible surface at a point of a view.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Hit {
    /// The mesh, also for the cut face in it. Its `instance` tells which part of an assembly it is of.
    pub mesh: MeshId,
    /// The component, by its number in the whole scene ([`CpuMesh::component`]). `None` for the board and
    /// for a body that is no component.
    pub component: Option<usize>,
    /// Where it was hit in the scene, millimetres.
    pub world: V3,
    /// Whether this is the face that a [`Clip`](super::Clip) leaves in a body.
    pub cut_face: bool,
}

/// Whether a mesh of the board, or another body, hides the components behind it. Print and paste lie
/// on what does.
fn hides_components(m: &CpuMesh) -> bool {
    let body = m.surface == Surface::Model && matches!(m.layer_id(), None | Some("board"));
    m.component.is_none()
        && (matches!(&*m.name, "board_faces" | "board_edges")
            || matches!(m.surface, Surface::Mask | Surface::CoveredCopper)
            || m.surface.is_copper()
            || body)
}

impl FieldFrame {
    /// The nearest component on the ray that is seen and not behind a part of the board or another body,
    /// or else the nearest of these. Of parts at the same place it is the last one, whose pixels are the
    /// ones seen. What the clip takes away is not there, and its cut faces are.
    ///
    /// What has no pixel is passed. Everything else takes the pointer, however clear its own colour or
    /// its look makes it, unless its look says otherwise ([`Filter::takes_pointer`]) or it is faded for
    /// what is around it ([`Self::finds`]).
    pub fn pick(
        &self,
        data: &Scene3dData,
        shown: &Filter,
        picker: &mut Picker,
        origin: V3,
        dir: V3,
    ) -> Option<Hit> {
        let is_there = |m: &CpuMesh| shown.takes_pointer(m) && m.has_pixels();
        let caps = || {
            let caps = self.cut.caps.iter().filter(|c| !c.on_net);
            let caps = caps.filter_map(|c| Some((c.of, c.mesh()?, true)));
            caps.filter(|(_, m, _)| is_there(m))
        };
        let scene = || {
            let meshes = data.meshes.iter().enumerate();
            meshes.filter_map(|(i, m)| is_there(m).then_some((i, m, false)))
        };
        let surface = |(_, mesh, cut_face)| Candidate {
            mesh,
            clip: self.cut.of(mesh),
            cut_face,
            parts: Vec::new(),
        };
        let hit = |(_, mesh, cut_face): (usize, &CpuMesh, bool), distance: f64| Hit {
            mesh: mesh.id,
            component: mesh.component,
            world: add(origin, scaled(dir, distance)),
            cut_face,
        };
        let seen = |is_component: bool| {
            let all = caps().chain(scene());
            all.filter(move |(i, m, _)| {
                m.component.is_some() == is_component && self.finds(m.id, self.surrounded(*i) > 0.0)
            })
        };
        let bare = |picker: &mut Picker| {
            let (place, distance) = picker.nearest(seen(false).map(surface), origin, dir)?;
            Some(hit(seen(false).nth(place)?, distance))
        };
        let Some((place, distance)) = picker.nearest(seen(true).map(surface), origin, dir) else {
            return bare(picker);
        };
        let part = seen(true).nth(place)?;
        if self.surroundings == Surroundings::Through && self.is_covered(part.0) {
            // Its field is seen through everything.
            return Some(hit(part, distance));
        }
        // Only now, as most rays meet no component at all.
        let opaque = |i: &usize, m: &CpuMesh| self.finds(m.id, self.surrounded(*i) >= 1.0);
        let board = || scene().filter(|(i, m, _)| hides_components(m) && opaque(i, m));
        // The copper lies on the laminate, which hides the same parts with fewer triangles.
        let is_laminate =
            |m: &CpuMesh| matches!(m.surface, Surface::Laminate | Surface::FlexLaminate);
        let laminate = board().any(|(_, m, _)| is_laminate(m));
        let board = board().filter(|(_, m, _)| !(laminate && m.surface.is_copper()));
        let faces = caps().filter(|(i, m, _)| m.component.is_none() && opaque(i, m));
        let before = distance - slack(distance);
        let hidden = picker.hides(faces.chain(board).map(surface), origin, dir, before);
        if hidden {
            bare(picker)
        } else {
            Some(hit(part, distance))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::cut::CutFrame;
    use crate::scene3d::layers::LayerVisibility;
    use crate::scene3d::{Shown, m32};
    use pcb_scene3d::{math::IDENTITY, mesh::Mesh};

    const ALL: Shown = Shown {
        components: true,
        board: true,
        copper: true,
    };

    impl Scene3dData {
        fn pick_component(
            &self,
            origin: [f32; 3],
            dir: [f32; 3],
            shown: &Filter,
            cut: &CutFrame,
        ) -> Option<usize> {
            let (origin, dir) = (origin.map(f64::from), dir.map(f64::from));
            let frame = FieldFrame::plain(cut.clone());
            let hit = frame.pick(self, shown, &mut Picker::default(), origin, dir);
            hit?.component
        }
    }

    /// All layers of the parts of the picture in `shown`.
    fn with(shown: Shown) -> Filter {
        Filter {
            shown,
            layers: LayerVisibility::default(),
            not_fitted: None,
            looks: super::super::layers::Looks::default(),
        }
    }

    fn rectangle(name: &str, x0: f32, x1: f32, z: f32) -> Mesh {
        let mut m = Mesh::new(name, 0);
        m.positions = vec![[x0, -1.0, z], [x0, 1.0, z], [x1, 1.0, z], [x1, -1.0, z]];
        m.normals = vec![[0.0, 0.0, 1.0]; 4];
        m.indices = vec![0, 1, 2, 0, 2, 3];
        m
    }

    #[test]
    fn visible_substrate_blocks_far_models_except_through_openings_and_overhangs() {
        let mut d = Scene3dData::default();
        let whole = CutFrame::default();
        let identity = m32(&IDENTITY);
        d.push(
            &rectangle("silkscreen_top", -6.0, 6.0, 0.1),
            &[],
            identity,
            None,
        );
        for (x0, x1) in [(-5.0, -0.5), (0.5, 5.0)] {
            d.push(&rectangle("board_faces", x0, x1, 0.0), &[], identity, None);
        }
        let mut transform = identity;
        transform[14] = -1.0;
        d.push(&rectangle("far", -0.5, 6.0, 0.0), &[], transform, Some(1));
        d.push(&rectangle("near", -3.0, -2.0, 1.0), &[], identity, Some(2));
        let down = [0.0, 0.0, -1.0];
        let up = [0.0, 0.0, 1.0];
        assert_eq!(
            d.pick_component([1.0, 0.0, 5.0], down, &with(ALL), &whole),
            None
        );
        assert_eq!(
            d.pick_component([1.0, 0.0, -5.0], up, &with(ALL), &whole),
            Some(1)
        );
        assert_eq!(
            d.pick_component([-2.5, 0.0, -5.0], up, &with(ALL), &whole),
            None
        );
        assert_eq!(
            d.pick_component([-2.5, 0.0, 5.0], down, &with(ALL), &whole),
            Some(2)
        );
        assert_eq!(
            d.pick_component([0.0, 0.0, 5.0], down, &with(ALL), &whole),
            Some(1)
        );
        assert_eq!(
            d.pick_component([5.5, 0.0, 5.0], down, &with(ALL), &whole),
            Some(1)
        );
        assert_eq!(
            d.pick_component([5.5, 0.0, 5.0], [-0.5, 0.0, -1.0], &with(ALL), &whole),
            None
        );
        let no_board = Shown {
            board: false,
            ..ALL
        };
        assert_eq!(
            d.pick_component([1.0, 0.0, 5.0], down, &with(no_board), &whole),
            Some(1)
        );
        let bare = d.filtered(|m| m.bounds.0[2] < 0.05);
        assert_eq!(
            bare.pick_component([1.0, 0.0, 5.0], down, &with(ALL), &whole),
            None
        );
        let hidden = d.filtered(|m| m.component.is_some() || m.bounds.0[2] > 0.05);
        assert_eq!(
            hidden.pick_component([1.0, 0.0, 5.0], down, &with(ALL), &whole),
            Some(1)
        );
        let models_off = d.filtered(|m| m.component.is_none());
        assert_eq!(
            models_off.pick_component([0.0, 0.0, 5.0], down, &with(ALL), &whole),
            None
        );
    }

    #[test]
    fn visible_mask_occludes_only_its_printed_areas() {
        use ecad_model::geometry::Color;
        use pcb_scene3d::Material;
        for name in ["mask", "mask_bottom", "covered_copper_top"] {
            let mut d = Scene3dData::default();
            let whole = CutFrame::default();
            let identity = m32(&IDENTITY);
            let mask = Material::srgb(name, Color::rgb(40, 110, 40), 0.0, 0.40);
            d.push(
                &rectangle("coating", 0.0, 1.0, 0.0),
                &[mask],
                identity,
                None,
            );
            d.push(&rectangle("model", -1.0, 1.0, -1.0), &[], identity, Some(1));
            let down = [0.0, 0.0, -1.0];
            assert_eq!(
                d.pick_component([0.5, 0.0, 2.0], down, &with(ALL), &whole),
                None
            );
            assert_eq!(
                d.pick_component([-0.5, 0.0, 2.0], down, &with(ALL), &whole),
                Some(1)
            );
            let bare = d.filtered(|m| m.component.is_some());
            assert_eq!(
                bare.pick_component([0.5, 0.0, 2.0], down, &with(ALL), &whole),
                Some(1)
            );
        }
    }

    #[test]
    fn transparent_model_surfaces_do_not_block_the_visible_part() {
        let mut d = Scene3dData::default();
        let whole = CutFrame::default();
        let identity = m32(&IDENTITY);
        d.push(&rectangle("back", -1.0, 1.0, 0.0), &[], identity, Some(1));
        d.push(&rectangle("front", -1.0, 1.0, 1.0), &[], identity, Some(2));
        let origin = [0.2, 0.0, 4.0];
        let down = [0.0, 0.0, -1.0];
        d.meshes[1].color[3] = 0.5;
        assert_eq!(d.pick_component(origin, down, &with(ALL), &whole), Some(2));
        d.meshes[1].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, &with(ALL), &whole), Some(1));
        d.meshes[0].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, &with(ALL), &whole), None);
    }

    #[test]
    fn empty_space_inside_a_model_box_is_not_a_hit() {
        let mut d = Scene3dData::default();
        let whole = CutFrame::default();
        let mut mesh = rectangle("package", -1.0, 1.0, 0.0);
        mesh.indices.truncate(3);
        let mut transform = m32(&IDENTITY);
        transform[12] = 10.0;
        d.push(&mesh, &[], transform, Some(3));
        let down = [0.0, 0.0, -1.0];
        assert_eq!(
            d.pick_component([10.5, -0.5, 2.0], down, &with(ALL), &whole),
            None
        );
        assert_eq!(
            d.pick_component([9.5, 0.5, 2.0], down, &with(ALL), &whole),
            Some(3)
        );
    }
}
