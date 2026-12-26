//! The triangles of a mesh in short runs with a box around each, so that a cut reads only those that
//! its plane can cross.

use crate::scene3d::picking::face;
use crate::scene3d::{CpuMesh, EMPTY_BOX, grow};

use super::fill::Level;

/// It depends on the buffers of the mesh alone, so all its placements share it. Making it reads each
/// triangle once, in as many steps as the time between frames needs.
#[derive(Debug, Default)]
pub(super) struct Runs {
    boxes: Vec<([f32; 3], [f32; 3])>,
}

fn count(mesh: &CpuMesh) -> usize {
    mesh.indices.len() / 3
}

impl Runs {
    /// Triangles in a run. Neighbours in the list are mostly neighbours on the surface, as a mesh is made
    /// face by face.
    pub const LENGTH: usize = 64;

    pub fn is_done(&self, mesh: &CpuMesh) -> bool {
        self.boxes.len() == count(mesh).div_ceil(Runs::LENGTH)
    }

    /// Reads the next `most` triangles, or a few more. Gives how many it read.
    pub fn read(&mut self, mesh: &CpuMesh, most: usize) -> usize {
        let triangles = mesh.indices.as_chunks::<3>().0;
        let start = (self.boxes.len() * Runs::LENGTH).min(triangles.len());
        let rest = &triangles[start..];
        let some = &rest[..most.max(1).next_multiple_of(Runs::LENGTH).min(rest.len())];
        self.boxes.extend(some.chunks(Runs::LENGTH).map(|run| {
            let mut around = EMPTY_BOX;
            for triangle in run {
                match face(mesh, *triangle) {
                    Some(corners) => corners.into_iter().for_each(|p| grow(&mut around, p)),
                    // Without its corners the mesh is refused by the cut, which has to see it.
                    None => around = ([f32::NEG_INFINITY; 3], [f32::INFINITY; 3]),
                }
            }
            around
        }));
        some.len()
    }

    /// The corners of all triangles that come within `reach` of a plane, and of some others.
    pub fn near(&self, mesh: &CpuMesh, plane: &Level, reach: f64) -> Vec<u32> {
        let mut out = Vec::new();
        for (around, run) in self.boxes.iter().zip(mesh.indices.chunks(3 * Runs::LENGTH)) {
            if plane.comes_near(around, reach) {
                out.extend_from_slice(run);
            }
        }
        out
    }

    /// The memory it takes, in bytes.
    #[cfg(test)]
    pub fn size(&self) -> usize {
        size_of_val(&*self.boxes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::{Scene3dData, m32};
    use ecad_field::{Plane, Transform, cut_lines};
    use pcb_scene3d::math::IDENTITY;
    use pcb_scene3d::mesh::Mesh;

    /// A tube of 1000 rings of 100 triangles.
    fn tube() -> CpuMesh {
        let round: Vec<[f64; 2]> = (0..50_u8)
            .map(|k| {
                let (sin, cos) = (f64::from(k) * std::f64::consts::TAU / 50.0).sin_cos();
                [2.0 * cos, 2.0 * sin]
            })
            .collect();
        let mut mesh = Mesh::new("tube", 0);
        for k in 0..1000_u16 {
            let z = f64::from(k) * 0.01;
            mesh.wall(&round, z, z + 0.01, true);
        }
        let mut data = Scene3dData::default();
        data.push(&mesh, &[], m32(&IDENTITY), None);
        data.meshes.remove(0)
    }

    /// PV-FIELD-24.8
    #[test]
    fn a_cut_reads_the_triangles_beside_its_plane_and_finds_the_same_lines() {
        let mesh = tube();
        let mut runs = Runs::default();
        let mut steps = 0;
        while !runs.is_done(&mesh) {
            assert!(runs.read(&mesh, 30_000) <= 30_000 + Runs::LENGTH);
            steps += 1;
        }
        assert_eq!(steps, 4);
        assert!(runs.size() * 20 < size_of_val(&*mesh.indices));
        // Moved, turned by a quarter and larger.
        let place = Transform::new([
            0.0, 2.0, 0.0, 0.0, -2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 2.0, 0.0, 5.0, -7.0, 3.0, 1.0,
        ])
        .unwrap();
        for normal in [
            [0.0, 0.0, 1.0],
            [0.2, 0.1, 1.0],
            [1.0, 0.0, 0.0],
            [0.6, -0.5, 0.3],
        ] {
            let plane = Plane::across([5.0, -7.0, 9.013], normal).unwrap();
            let near = runs.near(&mesh, &Level::new(&place, &plane), 1e-4);
            let cut = |indices: &[u32]| {
                let vertices = mesh.vertices.as_chunks::<6>().0;
                let lines = cut_lines(vertices, indices, &place, &plane, &|| true);
                lines.unwrap().unwrap()
            };
            let all = cut(&mesh.indices);
            assert_ne!(all, []);
            assert_eq!(cut(&near), all, "{normal:?}");
            if normal[2] > 0.9 {
                assert!(near.len() * 5 < mesh.indices.len(), "{normal:?}");
            }
        }
    }
}
