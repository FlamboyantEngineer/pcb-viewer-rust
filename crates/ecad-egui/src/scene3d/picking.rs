//! Ray selection against placement triangles and the visible board solid.

use pcb_scene3d::math::{apply, cross, dot, sub};

use super::{CpuMesh, Scene3dData, Shown, ray_box};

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

fn distances(mesh: &CpuMesh, origin: V, dir: V) -> impl Iterator<Item = f32> + '_ {
    let vertex = move |index: u32| {
        let i = index as usize * 6;
        let xyz = mesh.vertices.get(i..i + 3)?;
        let point = [xyz[0], xyz[1], xyz[2]];
        // Board meshes already use scene coordinates.
        Some(if mesh.component.is_some() {
            apply(&mesh.transform, point)
        } else {
            point
        })
    };
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(move |face| {
            triangle(
                origin,
                dir,
                vertex(face[0])?,
                vertex(face[1])?,
                vertex(face[2])?,
            )
        })
}

impl Scene3dData {
    /// The nearest component on the ray that is not behind a part of the board that is `shown`.
    pub(super) fn pick_component(&self, origin: V, dir: V, shown: Shown) -> Option<usize> {
        let mut closest = f32::INFINITY;
        let mut selected = None;
        for mesh in &self.meshes {
            let Some(id) = mesh.component else {
                continue;
            };
            // A fully transparent model contributes no pixels or depth. It must
            // not intercept clicks meant for the visible component behind it.
            if mesh.color[3] <= 0.0 {
                continue;
            }
            if ray_box(origin, dir, &mesh.bounds).is_some_and(|near| near < closest) {
                for hit in distances(mesh, origin, dir) {
                    if hit < closest {
                        selected = Some(id);
                        closest = hit;
                    }
                }
            }
        }
        // Avoid testing the substrate at all when the ray misses every model.
        let id = selected?;
        let limit = closest - 1e-5;
        for board in self.substrates.iter().filter_map(|&i| self.meshes.get(i)) {
            if shown.has(board)
                && ray_box(origin, dir, &board.bounds).is_some_and(|near| near < limit)
                && distances(board, origin, dir).any(|hit| hit < limit)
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
    use crate::scene3d::m32;
    use pcb_scene3d::{math::IDENTITY, mesh::Mesh};

    const ALL: Shown = Shown {
        components: true,
        board: true,
        copper: true,
    };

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
        assert_eq!(d.pick_component([1.0, 0.0, 5.0], down, ALL), None);
        assert_eq!(d.pick_component([1.0, 0.0, -5.0], up, ALL), Some(1));
        assert_eq!(d.pick_component([-2.5, 0.0, -5.0], up, ALL), None);
        assert_eq!(d.pick_component([-2.5, 0.0, 5.0], down, ALL), Some(2));
        assert_eq!(d.pick_component([0.0, 0.0, 5.0], down, ALL), Some(1));
        assert_eq!(d.pick_component([5.5, 0.0, 5.0], down, ALL), Some(1));
        assert_eq!(
            d.pick_component([5.5, 0.0, 5.0], [-0.5, 0.0, -1.0], ALL),
            None
        );
        let no_board = Shown {
            board: false,
            ..ALL
        };
        assert_eq!(d.pick_component([1.0, 0.0, 5.0], down, no_board), Some(1));
        let bare = d.filtered(|m| m.bounds.0[2] < 0.05);
        assert_eq!(bare.pick_component([1.0, 0.0, 5.0], down, ALL), None);
        let hidden = d.filtered(|m| m.component.is_some() || m.bounds.0[2] > 0.05);
        assert_eq!(hidden.pick_component([1.0, 0.0, 5.0], down, ALL), Some(1));
        let models_off = d.filtered(|m| m.component.is_none());
        assert_eq!(models_off.pick_component([0.0, 0.0, 5.0], down, ALL), None);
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
            assert_eq!(d.pick_component([0.5, 0.0, 2.0], down, ALL), None);
            assert_eq!(d.pick_component([-0.5, 0.0, 2.0], down, ALL), Some(1));
            let bare = d.filtered(|m| m.component.is_some());
            assert_eq!(bare.pick_component([0.5, 0.0, 2.0], down, ALL), Some(1));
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
        assert_eq!(d.pick_component(origin, down, ALL), Some(2));
        d.meshes[1].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, ALL), Some(1));
        d.meshes[0].color[3] = 0.0;
        assert_eq!(d.pick_component(origin, down, ALL), None);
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
        assert_eq!(d.pick_component([10.5, -0.5, 2.0], down, ALL), None);
        assert_eq!(d.pick_component([9.5, 0.5, 2.0], down, ALL), Some(3));
    }
}
