//! Ray selection against placement triangles and the visible board solid.

use pcb_scene3d::math::{apply, cross, dot, sub};

use super::layers::Filter;
use super::{CpuMesh, Scene3dData, Surface, ray_box};

type V = [f32; 3];

// Two-sided M?ller-Trumbore intersection. Both faces are pickable, including
// triangles whose winding is reversed by a mirrored component transform.
fn triangle(origin: V, dir: V, a: V, b: V, c: V) -> Option<f32> {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let p = cross(dir, ac);
    let det = dot(ab, p);
    if det.abs() < 1e-10 {
        return None;
    }
    let t = sub(origin, a);
    let u = dot(t, p) / det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(t, ab);
    let v = dot(dir, q) / det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = dot(ac, q) / det;
    (distance >= 0.0).then_some(distance)
}

/// The corners of one of a mesh's triangles, in the mesh's own frame.
pub(super) fn face(mesh: &CpuMesh, indices: [u32; 3]) -> Option<[V; 3]> {
    let vertex = |index: u32| {
        let i = index as usize * 6;
        mesh.vertices.get(i..i + 3)?.first_chunk().copied()
    };
    let [a, b, c] = indices;
    Some([vertex(a)?, vertex(b)?, vertex(c)?])
}

/// Where the ray meets a triangle of `mesh`.
pub(super) fn hit(mesh: &CpuMesh, indices: [u32; 3], origin: V, dir: V) -> Option<f32> {
    let mut corners = face(mesh, indices)?;
    // Board meshes already use scene coordinates.
    if mesh.component.is_some() {
        corners = corners.map(|p| apply(&mesh.transform, p));
    }
    let [a, b, c] = corners;
    triangle(origin, dir, a, b, c)
}

/// How far a box may seem to lie behind a hit on its own surface: the two are computed
/// differently and round differently.
fn slack(distance: f32) -> f32 {
    distance * 1e-5 + 1e-5
}

impl Scene3dData {
    /// The nearest component on the ray that is not behind a part of the board that is `shown`.
    /// Of parts at the same place it is the last one, whose pixels are the ones seen.
    pub(super) fn pick_component(&self, origin: V, dir: V, shown: &Filter) -> Option<usize> {
        let mut closest = f32::INFINITY;
        let mut selected = None;
        for mesh in &self.meshes {
            let Some(id) = mesh.component else {
                continue;
            };
            // A hidden or fully transparent model contributes no pixels or depth. It must
            // not intercept clicks meant for the visible component behind it.
            if mesh.color[3] <= 0.0 || !shown.has(mesh) {
                continue;
            }
            if ray_box(origin, dir, &mesh.bounds)
                .is_some_and(|(near, _)| near <= closest + slack(closest))
            {
                for &face in mesh.indices.as_chunks::<3>().0 {
                    if let Some(hit) = hit(mesh, face, origin, dir)
                        && hit <= closest
                    {
                        selected = Some(id);
                        closest = hit;
                    }
                }
            }
        }
        // Avoid testing the substrate at all when the ray misses every model.
        let id = selected?;
        let limit = closest - 1e-5;
        let boards = || {
            self.occluders.iter().filter_map(|o| {
                let board = self.meshes.get(o.mesh).filter(|m| shown.has(m))?;
                Some((o, board))
            })
        };
        // The copper lies on the laminate, which hides the same parts with fewer triangles.
        let laminate =
            boards().any(|(_, m)| matches!(m.surface, Surface::Laminate | Surface::FlexLaminate));
        for (occluder, board) in boards() {
            if laminate && board.surface.is_copper() {
                continue;
            }
            if let Some((near, far)) = ray_box(origin, dir, &board.bounds)
                && near < limit
                && occluder
                    .faces_along(board, origin, dir, near, far.min(limit))
                    .any(|face| hit(board, face, origin, dir).is_some_and(|hit| hit < limit))
            {
                return None;
            }
        }
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::layers::LayerVisibility;
    use crate::scene3d::{Shown, m32};
    use pcb_scene3d::{math::IDENTITY, mesh::Mesh};

    const ALL: Shown = Shown {
        components: true,
        board: true,
        copper: true,
    };

    /// All layers of the parts of the picture in `shown`.
    fn with(shown: Shown) -> Filter {
        Filter {
            shown,
            layers: LayerVisibility::default(),
            not_fitted: None,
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
        assert_eq!(d.pick_component([1.0, 0.0, 5.0], down, &with(ALL)), None);
        assert_eq!(d.pick_component([1.0, 0.0, -5.0], up, &with(ALL)), Some(1));
        assert_eq!(d.pick_component([-2.5, 0.0, -5.0], up, &with(ALL)), None);
        assert_eq!(
            d.pick_component([-2.5, 0.0, 5.0], down, &with(ALL)),
            Some(2)
        );
        assert_eq!(d.pick_component([0.0, 0.0, 5.0], down, &with(ALL)), Some(1));
        assert_eq!(d.pick_component([5.5, 0.0, 5.0], down, &with(ALL)), Some(1));
        assert_eq!(
            d.pick_component([5.5, 0.0, 5.0], [-0.5, 0.0, -1.0], &with(ALL)),
            None
        );
        let no_board = Shown {
            board: false,
            ..ALL
        };
        assert_eq!(
            d.pick_component([1.0, 0.0, 5.0], down, &with(no_board)),
            Some(1)
        );
        let bare = d.filtered(|m| m.bounds.0[2] < 0.05);
        assert_eq!(bare.pick_component([1.0, 0.0, 5.0], down, &with(ALL)), None);
        let hidden = d.filtered(|m| m.component.is_some() || m.bounds.0[2] > 0.05);
        assert_eq!(
            hidden.pick_component([1.0, 0.0, 5.0], down, &with(ALL)),
            Some(1)
        );
        let models_off = d.filtered(|m| m.component.is_none());
        assert_eq!(
            models_off.pick_component([0.0, 0.0, 5.0], down, &with(ALL)),
            None
        );
    }

    #[test]
    fn visible_mask_occludes_only_its_printed_areas() {
        use ecad_model::geometry::Color;
        use pcb_scene3d::Material;
        for name in ["mask", "mask_bottom", "covered_copper_top"] {
            let mut d = Scene3dData::default();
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
            assert_eq!(d.pick_component([0.5, 0.0, 2.0], down, &with(ALL)), None);
            assert_eq!(
                d.pick_component([-0.5, 0.0, 2.0], down, &with(ALL)),
                Some(1)
            );
            let bare = d.filtered(|m| m.component.is_some());
            assert_eq!(
                bare.pick_component([0.5, 0.0, 2.0], down, &with(ALL)),
                Some(1)
            );
        }
    }

    #[test]
    fn transparent_model_surfaces_do_not_block_the_visible_part() {
        let mut d = Scene3dData::default();
        let identity = m32(&IDENTITY);
        d.push(&rectangle("back", -1.0, 1.0, 0.0), &[], identity, Some(1));
        d.push(&rectangle("front", -1.0, 1.0, 1.0), &[], identity, Some(2));
        let origin = [0.2, 0.0, 4.0];
        let down = [0.0, 0.0, -1.0];
        d.meshes[1].color[3] = 0.5;
        assert_eq!(d.pick_component(origin, down, &with(ALL)), Some(2));
        d.meshes[1].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, &with(ALL)), Some(1));
        d.meshes[0].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, &with(ALL)), None);
    }

    #[test]
    fn empty_space_inside_a_model_box_is_not_a_hit() {
        let mut d = Scene3dData::default();
        let mut mesh = rectangle("package", -1.0, 1.0, 0.0);
        mesh.indices.truncate(3);
        let mut transform = m32(&IDENTITY);
        transform[12] = 10.0;
        d.push(&mesh, &[], transform, Some(3));
        let down = [0.0, 0.0, -1.0];
        assert_eq!(d.pick_component([10.5, -0.5, 2.0], down, &with(ALL)), None);
        assert_eq!(d.pick_component([9.5, 0.5, 2.0], down, &with(ALL)), Some(3));
    }
}
