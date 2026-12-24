//! The board meshes that hide components from a pick, indexed so that a pick tests the few
//! triangles along its ray instead of every one of the board's.

use std::sync::{Arc, OnceLock};

use super::picking::face;
use super::{CpuMesh, EMPTY_BOX, grow};

type V = [f32; 3];

/// Triangles per cell a grid aims for: few to test, without more cells than triangles.
const FACES_PER_CELL: usize = 8;
/// Most cells along one side, which bounds the index of a huge board.
const MAX_CELLS: usize = 1024;
/// A grid is made coarser until it holds at most this many entries per triangle: long slivers
/// lie in many cells.
const ENTRIES_PER_FACE: u64 = 4;

/// A mesh of the scene that hides what is behind it.
#[derive(Debug, Clone)]
pub(crate) struct Occluder {
    /// Index of the mesh in the scene.
    pub mesh: usize,
    /// Built by the first pick that needs it, in the frame of the mesh. It depends on nothing else, so
    /// filtered scenes, progressive snapshots and all placements of a board share it, and moving an
    /// instance keeps it.
    grid: Arc<OnceLock<Grid>>,
}

impl Occluder {
    pub fn new(mesh: usize) -> Self {
        Self {
            mesh,
            grid: Arc::default(),
        }
    }

    /// The same mesh at another index of a filtered scene.
    pub fn moved(&self, mesh: usize) -> Self {
        Self {
            mesh,
            grid: Arc::clone(&self.grid),
        }
    }

    /// The triangles that can meet the ray between distances `near` and `far`, some of them
    /// more than once. `mesh` is the one this occluder was made for.
    pub fn faces_along(
        &self,
        mesh: &CpuMesh,
        origin: V,
        dir: V,
        near: f32,
        far: f32,
    ) -> impl Iterator<Item = [u32; 3]> {
        let faces = mesh.indices.as_chunks::<3>().0;
        self.triangles_along(mesh, origin, dir, near, far)
            .filter_map(move |i| faces.get(i as usize).copied())
    }

    /// [`Self::faces_along`] by the index of each triangle.
    pub fn triangles_along(
        &self,
        mesh: &CpuMesh,
        origin: V,
        dir: V,
        near: f32,
        far: f32,
    ) -> impl Iterator<Item = u32> {
        let grid = self.grid.get_or_init(|| Grid::new(mesh));
        // Distances along the ray are the same in the frame of the mesh, where its direction is not
        // brought back to length 1.
        let (origin, dir) = mesh.own_ray(origin, dir);
        grid.cells_along(origin, dir, near, far)
            .flat_map(move |cell| grid.cell(cell))
            .copied()
    }
}

/// Triangles by the cells of the mesh's own XY plane that their boxes touch.
#[derive(Debug)]
struct Grid {
    min: [f32; 2],
    /// Cells per millimetre along X and Y.
    scale: [f32; 2],
    size: [usize; 2],
    /// Where each cell's entries start in `faces`, and the end.
    starts: Vec<u32>,
    faces: Vec<u32>,
}

impl Grid {
    fn new(mesh: &CpuMesh) -> Self {
        let count = mesh.indices.len() / 3;
        let mut bounds = EMPTY_BOX;
        for p in mesh.positions() {
            grow(&mut bounds, p);
        }
        let (lo, hi) = bounds;
        let extent = [0, 1].map(|i| (hi[i] - lo[i]).max(1e-3));
        let cells = (count / FACES_PER_CELL).max(1) as f32;
        let side = (extent[0] * extent[1] / cells).sqrt();
        let mut size = extent.map(|e| ((e / side).ceil() as usize).clamp(1, MAX_CELLS));
        let spans: Vec<[usize; 4]> = loop {
            let grid = Self::empty(&bounds, extent, size);
            let mut entries = 0u64;
            let spans = mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|&f| {
                    // A triangle without its vertices is in no cell.
                    let span = face(mesh, f).map_or([1, 0, 1, 0], |t| grid.span(t));
                    let [x0, x1, y0, y1] = span.map(|v| v as u64);
                    entries += (x1 + 1 - x0) * (y1 + 1 - y0);
                    span
                })
                .collect();
            if entries <= count as u64 * ENTRIES_PER_FACE || size == [1, 1] {
                break spans;
            }
            size = size.map(|n| n.div_ceil(2));
        };
        let mut grid = Self::empty(&bounds, extent, size);
        // Count the entries of each cell, turn the counts into ends, then fill backwards.
        for &span in &spans {
            for cell in cells_of(span, size[0]) {
                grid.starts[cell] += 1;
            }
        }
        let mut end = 0;
        for n in &mut grid.starts {
            end += *n;
            *n = end;
        }
        grid.faces = vec![0; end as usize];
        for (i, &span) in spans.iter().enumerate() {
            for cell in cells_of(span, size[0]) {
                grid.starts[cell] -= 1;
                grid.faces[grid.starts[cell] as usize] = i as u32;
            }
        }
        grid
    }

    fn empty(bounds: &(V, V), extent: [f32; 2], size: [usize; 2]) -> Self {
        Self {
            min: [bounds.0[0], bounds.0[1]],
            scale: [0, 1].map(|i| size[i] as f32 / extent[i]),
            size,
            starts: vec![0; size[0] * size[1] + 1],
            faces: Vec::new(),
        }
    }

    /// The cell coordinate of `v` along an axis; outside the grid, the nearest cell.
    fn at(&self, axis: usize, v: f32) -> usize {
        (((v - self.min[axis]) * self.scale[axis]) as usize).min(self.size[axis] - 1)
    }

    /// First and last column, first and last row of a triangle's box.
    fn span(&self, t: [V; 3]) -> [usize; 4] {
        let low = |k: usize| t[0][k].min(t[1][k]).min(t[2][k]);
        let high = |k: usize| t[0][k].max(t[1][k]).max(t[2][k]);
        [
            self.at(0, low(0)),
            self.at(0, high(0)),
            self.at(1, low(1)),
            self.at(1, high(1)),
        ]
    }

    fn cell(&self, cell: usize) -> &[u32] {
        &self.faces[self.starts[cell] as usize..self.starts[cell + 1] as usize]
    }

    /// The cells under the ray between two distances, row by row.
    fn cells_along(&self, origin: V, dir: V, near: f32, far: f32) -> impl Iterator<Item = usize> {
        // What rounding can move a point of the ray by.
        let reach = [0, 1]
            .map(|i| origin[i].abs() + self.min[i].abs() + self.size[i] as f32 / self.scale[i])
            .into_iter()
            .fold(far.abs(), |sum, v| sum + v);
        let slack = 8.0 * f32::EPSILON * reach + 1e-5;
        let point = move |axis: usize, t: f32| origin[axis] + dir[axis] * t;
        let (y0, y1) = ordered(point(1, near), point(1, far));
        let rows = self.at(1, y0 - slack)..=self.at(1, y1 + slack);
        let (min, height, columns) = (self.min[1], self.scale[1].recip(), self.size[0]);
        rows.flat_map(move |row| {
            // The part of the ray over this row; all of it when it runs along the row.
            let (mut from, mut to) = (near, far);
            let bottom = min + row as f32 * height - slack;
            let (a, b) = (
                (bottom - origin[1]) / dir[1],
                (bottom + height + 2.0 * slack - origin[1]) / dir[1],
            );
            if a.is_finite() && b.is_finite() {
                let (a, b) = ordered(a, b);
                (from, to) = (from.max(a).min(far), to.min(b).max(near));
            }
            let (x0, x1) = ordered(point(0, from), point(0, to));
            (self.at(0, x0 - slack)..=self.at(0, x1 + slack))
                .map(move |column| row * columns + column)
        })
    }
}

/// The cells of a span in a grid of `columns` columns.
fn cells_of([x0, x1, y0, y1]: [usize; 4], columns: usize) -> impl Iterator<Item = usize> {
    (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| y * columns + x))
}

fn ordered(a: f32, b: f32) -> (f32, f32) {
    (a.min(b), a.max(b))
}

#[cfg(test)]
mod tests {
    use super::super::{picking, ray_box};
    use super::*;
    use crate::scene3d::m32;
    use pcb_scene3d::math::{IDENTITY, normalize};
    use pcb_scene3d::mesh::Mesh;

    /// Numbers in `[-1, 1)` that repeat from run to run.
    struct Random(u32);

    impl Random {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 8) as f32 / (1 << 23) as f32 - 1.0
        }
    }

    fn occluder(mesh: &Mesh) -> (CpuMesh, Occluder) {
        let mut data = crate::scene3d::Scene3dData::default();
        data.push(mesh, &[], m32(&IDENTITY), None);
        (data.meshes.remove(0), Occluder::new(0))
    }

    /// Small triangles, slivers across the board and upright walls, off the origin.
    fn scattered() -> Mesh {
        let mut r = Random(7);
        let mut m = Mesh::new("board_faces", 0);
        for i in 0..4000 {
            let at = [
                60.0 + 40.0 * r.next(),
                -30.0 + 20.0 * r.next(),
                0.8 * r.next(),
            ];
            let size = if i % 40 == 0 { 30.0 } else { 0.6 };
            let mut corner = |flat: bool| {
                let d = [r.next() * size, r.next() * size, r.next() * 0.1];
                let d = if flat { [d[0], 0.0, 1.0] } else { d };
                [0, 1, 2].map(|k| f64::from(at[k] + d[k]))
            };
            let wall = i % 7 == 0;
            m.triangle(corner(wall), corner(false), corner(wall));
        }
        m
    }

    #[test]
    fn the_index_finds_every_triangle_a_ray_hits() {
        let (mesh, occluder) = occluder(&scattered());
        let mut r = Random(3);
        let mut hits = 0;
        for i in 0..4000 {
            // From near and far, straight down, along an axis and at any slant.
            let away = [3.0, 80.0, 2000.0][i % 3];
            let dir = normalize(match i % 5 {
                0 => [0.0, 0.0, -1.0],
                1 => [r.next(), 0.0, 0.02 * r.next()],
                2 => [1e-6, r.next(), 0.02 * r.next()],
                _ => [r.next(), r.next(), r.next()],
            });
            let to = [60.0 + 50.0 * r.next(), -30.0 + 30.0 * r.next(), r.next()];
            let origin = [0, 1, 2].map(|k| to[k] - dir[k] * away);
            let Some((near, far)) = ray_box(origin, dir, &mesh.bounds) else {
                continue;
            };
            let found: Vec<_> = occluder
                .faces_along(&mesh, origin, dir, near, far)
                .collect();
            for f in mesh.indices.as_chunks::<3>().0 {
                if picking::hit(&mesh, *f, origin, dir).is_some() {
                    hits += 1;
                    assert!(found.contains(f), "ray {i} misses a triangle it hits");
                }
            }
        }
        assert!(hits > 5000, "{hits}");
    }

    #[test]
    fn a_pick_looks_at_few_triangles_and_the_index_stays_small() {
        let mut m = Mesh::new("board_faces", 0);
        let cells = 224;
        for x in 0..cells {
            for y in 0..cells {
                let at = |dx: i32, dy: i32| [f64::from(x + dx) * 0.4, f64::from(y + dy) * 0.4, 0.0];
                m.triangle(at(0, 0), at(1, 0), at(1, 1));
                m.triangle(at(0, 0), at(1, 1), at(0, 1));
            }
        }
        let (mesh, few) = occluder(&m);
        let count = mesh.indices.len() / 3;
        assert!(count > 100_000);
        let down = few.faces_along(&mesh, [40.1, 40.2, 5.0], [0.0, 0.0, -1.0], 4.9, 5.1);
        let tested = down.count();
        assert!((1..count / 100).contains(&tested), "{tested} of {count}");
        // Slivers that all cross the whole board cannot make the index large.
        let mut m = Mesh::new("board_faces", 0);
        for i in 0..2000 {
            let y = f64::from(i) * 0.05;
            m.triangle(
                [0.0, y, 0.0],
                [100.0, 100.0 - y, 0.0],
                [100.0, 100.1 - y, 0.0],
            );
        }
        let (mesh, slivers) = occluder(&m);
        assert!(
            slivers
                .faces_along(&mesh, [50.0, 50.0, 5.0], [0.0, 0.0, -1.0], 4.9, 5.1)
                .count()
                > 0
        );
        let grid = slivers.grid.get().unwrap();
        assert!(grid.faces.len() as u64 <= 2000 * ENTRIES_PER_FACE);
    }
}
