//! A metal lid over a part of the board, made here: something to cut open that is not the board.

use pcb_scene3d::mesh::{Mesh, Xy};

/// The size and place of a [`lid`] in the scene, millimetres. The default covers U1, with the
/// slot off the middle, above the pads on its right side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lid {
    /// Lower left corner, outside.
    pub min: Xy,
    /// Upper right corner, outside.
    pub max: Xy,
    /// Height of the open bottom.
    pub base: f64,
    /// Height of the top, outside.
    pub top: f64,
    /// Thickness of the walls and the top.
    pub wall: f64,
    /// Lower left and upper right corner of the slot. It has to lie within the walls.
    pub slot: [Xy; 2],
}

impl Default for Lid {
    fn default() -> Self {
        Self {
            min: [2.2, -4.0],
            max: [10.2, 3.6],
            // On the solder mask of a board 1.6 mm thick.
            base: 0.81,
            top: 3.31,
            wall: 0.5,
            slot: [[7.3, -1.6], [8.3, 2.2]],
        }
    }
}

fn rectangle([x0, y0]: Xy, [x1, y1]: Xy) -> Vec<Xy> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// A box without a bottom, with walls of real thickness and a slot through its top. The mesh is
/// closed, so a cut through it has an inside. Its material index is 0.
pub fn lid(shape: &Lid) -> Mesh {
    let w = shape.wall;
    let outer = rectangle(shape.min, shape.max);
    let inner = rectangle(
        [shape.min[0] + w, shape.min[1] + w],
        [shape.max[0] - w, shape.max[1] - w],
    );
    let slot = rectangle(shape.slot[0], shape.slot[1]);
    let ceiling = shape.top - w;
    let mut mesh = Mesh::new("lid", 0);
    mesh.wall(&outer, shape.base, shape.top, true);
    mesh.wall(&inner, shape.base, ceiling, false);
    mesh.wall(&slot, ceiling, shape.top, false);
    mesh.flat(&[outer.clone(), slot.clone()], shape.top, true);
    mesh.flat(&[inner.clone(), slot], ceiling, false);
    mesh.flat(&[outer, inner], shape.base, false);
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn the_lid_is_closed_and_has_the_volume_of_its_walls() {
        let shape = Lid::default();
        let mesh = lid(&shape);
        let mut edges: HashMap<_, i32> = HashMap::new();
        let mut volume = 0.0;
        for t in mesh.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize]);
            for (from, to) in [(a, b), (b, c), (c, a)] {
                let (from, to) = (from.map(f32::to_bits), to.map(f32::to_bits));
                *edges.entry((from, to)).or_default() += 1;
                *edges.entry((to, from)).or_default() -= 1;
            }
            let [a, b, c] = [a, b, c].map(|p| p.map(f64::from));
            let n = pcb_scene3d::math::cross(b, c);
            volume += (a[0] * n[0] + a[1] * n[1] + a[2] * n[2]) / 6.0;
            let facing = pcb_scene3d::math::cross(
                pcb_scene3d::math::sub(b, a),
                pcb_scene3d::math::sub(c, a),
            );
            let normal = mesh.normals[t[0] as usize].map(f64::from);
            assert!(pcb_scene3d::math::dot(facing, normal) > 0.0);
        }
        assert!(edges.values().all(|n| *n == 0), "an edge has one side only");
        let size = |a: Xy, b: Xy| (b[0] - a[0]) * (b[1] - a[1]);
        let area = size(shape.min, shape.max);
        let inside = (shape.max[0] - shape.min[0] - 1.0) * (shape.max[1] - shape.min[1] - 1.0);
        let height = shape.top - shape.base;
        let expected = area * height
            - inside * (height - shape.wall)
            - size(shape.slot[0], shape.slot[1]) * shape.wall;
        assert!((volume - expected).abs() < 1e-3, "{volume} {expected}");
    }

    #[test]
    fn the_slot_is_open_and_off_the_middle() {
        let shape = Lid::default();
        let mesh = lid(&shape);
        let covers = |x: f32, y: f32| {
            mesh.indices.as_chunks::<3>().0.iter().any(|t| {
                let p = t.map(|i| mesh.positions[i as usize]);
                if p.iter().any(|p| f64::from(p[2]) < shape.top - 0.001) {
                    return false;
                }
                let side = |a: [f32; 3], b: [f32; 3]| {
                    (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
                };
                side(p[0], p[1]) >= 0.0 && side(p[1], p[2]) >= 0.0 && side(p[2], p[0]) >= 0.0
            })
        };
        let pad = crate::fields::PAD;
        assert!(!covers(pad[0] as f32, pad[1] as f32));
        assert!(covers(pad[0] as f32 - 3.0, pad[1] as f32));
        let middle = f64::midpoint(shape.min[0], shape.max[0]);
        assert!(shape.slot[0][0] > middle);
    }
}
