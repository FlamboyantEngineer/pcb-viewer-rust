//! Large meshes in parts, so that a view close to a board draws what is near and not all of it.

use ecad_scene::internal::EMPTY_BOX;

use super::draw::out_of_view;
use super::{CpuMesh, grow};

/// How many triangles a part has on average.
const PART: usize = 2048;

/// Meshes with fewer triangles than this are drawn whole.
const LARGE: usize = 8 * PART;

/// Some of the triangles of a mesh, which follow each other in its buffer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Chunk {
    /// The first index and how many follow.
    pub first: u32,
    pub count: u32,
    /// Where they are in the frame of the mesh.
    bounds: ([f32; 3], [f32; 3]),
}

/// The triangles of a large mesh in another order, by where they are, and the parts that this gives. `None` for a mesh that
/// is not large, and for one that is see-through: what is blended keeps its order.
pub(super) fn divided(mesh: &CpuMesh) -> Option<(Vec<u32>, Vec<Chunk>)> {
    let triangles = mesh.indices.as_chunks::<3>().0;
    if triangles.len() < LARGE || mesh.color[3] < 1.0 {
        return None;
    }
    let mut around = EMPTY_BOX;
    mesh.positions().for_each(|p| grow(&mut around, p));
    let size: [f32; 3] = std::array::from_fn(|k| around.1[k] - around.0[k]);
    if !size.iter().all(|v| v.is_finite()) {
        return None;
    }
    // A grid across the two longest sides.
    let mut axes = [0, 1, 2];
    axes.sort_by(|a, b| size[*b].total_cmp(&size[*a]));
    let [long, short, _] = axes;
    let cells = (triangles.len() / PART) as f32;
    let ratio = size[long] / size[short].max(size[long] * 1e-3).max(f32::MIN_POSITIVE);
    let along = (cells * ratio).sqrt().round().clamp(1.0, cells);
    let across = (cells / along).round().max(1.0);
    let place = |p: [f32; 3], axis: usize, count: f32| {
        let part = (p[axis] - around.0[axis]) / size[axis].max(f32::MIN_POSITIVE);
        ((part * count) as usize).min(count as usize - 1)
    };
    let places = mesh.vertices.as_chunks::<6>().0;
    let at = |i: u32| {
        let vertex = places.get(i as usize);
        vertex.map_or([0.0; 3], |&[x, y, z, ..]| [x, y, z])
    };
    let cell_of = |triangle: &[u32; 3]| {
        let [a, b, c] = triangle.map(at);
        let middle = std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0);
        place(middle, short, across) * along as usize + place(middle, long, along)
    };
    let cells: Vec<u32> = triangles.iter().map(|t| cell_of(t) as u32).collect();
    let empty = Chunk {
        first: 0,
        count: 0,
        bounds: EMPTY_BOX,
    };
    let mut chunks = vec![empty; along as usize * across as usize];
    for cell in &cells {
        chunks[*cell as usize].count += 3;
    }
    let mut first = 0;
    for chunk in &mut chunks {
        chunk.first = first;
        first += chunk.count;
    }
    // Within a cell they keep their order, in which neighbours share their corners.
    let mut next: Vec<usize> = chunks.iter().map(|c| c.first as usize).collect();
    let mut indices = vec![0; triangles.len() * 3];
    for (triangle, cell) in triangles.iter().zip(&cells) {
        let cell = *cell as usize;
        let to = next[cell];
        indices[to..to + 3].copy_from_slice(triangle);
        next[cell] += 3;
        for corner in triangle {
            grow(&mut chunks[cell].bounds, at(*corner));
        }
    }
    chunks.retain(|c| c.count > 0);
    Some((indices, chunks))
}

/// The product of two matrices, column-major.
fn product(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|i| {
        let (column, row) = (i / 4, i % 4);
        (0..4).map(|k| a[4 * k + row] * b[4 * column + k]).sum()
    })
}

/// The ranges of the index buffer, as first index and count, that a copy of a mesh with this transform needs in a view. Ranges
/// that follow each other are one. When little would be left out it is all of it in one.
pub(super) fn in_view(chunks: &[Chunk], vp: &[f32; 16], transform: &[f32; 16]) -> Vec<(u32, u32)> {
    let vp = product(vp, transform);
    let mut out: Vec<(u32, u32)> = Vec::new();
    let (mut seen, mut all) = (0, 0);
    for chunk in chunks {
        all += chunk.count;
        if out_of_view(&vp, &chunk.bounds) {
            continue;
        }
        seen += chunk.count;
        match out.last_mut() {
            Some((first, count)) if *first + *count == chunk.first => *count += chunk.count,
            _ => out.push((chunk.first, chunk.count)),
        }
    }
    if u64::from(seen) * 5 > u64::from(all) * 4 {
        return vec![(0, all)];
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::{MeshId, m32};
    use super::*;

    /// A plate of `n` by `n` squares of 1 mm, whose rows come in an order without sense.
    fn plate(n: usize) -> CpuMesh {
        let mut places = Vec::new();
        let mut indices = Vec::new();
        for i in 0..n * n {
            let i = (i * 7919) % (n * n);
            let (x, y) = ((i % n) as f32, (i / n) as f32);
            let first = places.len() as u32;
            places.extend([
                [x, y, 0.0],
                [x + 1.0, y, 0.0],
                [x + 1.0, y + 1.0, 0.0],
                [x, y + 1.0, 0.0],
            ]);
            indices.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
        }
        let identity = m32(&pcb_scene3d::math::IDENTITY);
        CpuMesh::plain(MeshId::default(), "plate", &places, &indices, identity)
    }

    fn triangles(indices: &[u32]) -> BTreeMap<[u32; 3], usize> {
        let mut out = BTreeMap::new();
        for triangle in indices.as_chunks::<3>().0 {
            *out.entry(*triangle).or_insert(0) += 1;
        }
        out
    }

    /// PV-V3D-1.9
    #[test]
    fn a_large_mesh_is_drawn_where_it_is_in_view() {
        let mesh = plate(200);
        let (indices, chunks) = divided(&mesh).unwrap();
        assert_eq!(
            triangles(&indices),
            triangles(&mesh.indices),
            "the same ones"
        );
        assert!(chunks.len() > 20);
        // A view straight down on a square, whose sides are at -1 and 1.
        let view = |x: f32, y: f32, half: f32| {
            let s = 1.0 / half;
            [
                s,
                0.0,
                0.0,
                0.0,
                0.0,
                s,
                0.0,
                0.0,
                0.0,
                0.0,
                1.0,
                0.0,
                -x * s,
                -y * s,
                0.0,
                1.0,
            ]
        };
        let identity = mesh.transform;
        let ranges = in_view(&chunks, &view(50.0, 120.0, 10.0), &identity);
        let drawn: Vec<u32> = ranges
            .iter()
            .flat_map(|(first, count)| &indices[*first as usize..(first + count) as usize])
            .copied()
            .collect();
        assert!(drawn.len() * 8 < indices.len(), "{} indices", drawn.len());
        let drawn = triangles(&drawn);
        let places: Vec<[f32; 3]> = mesh.positions().collect();
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let is_seen = triangle.iter().any(|i| {
                let [x, y, _] = places[*i as usize];
                (x - 50.0).abs() < 10.0 && (y - 120.0).abs() < 10.0
            });
            assert!(!is_seen || drawn.contains_key(triangle), "{triangle:?}");
        }
        // A copy that is moved into the view, and one that is all in it.
        let mut moved = identity;
        moved[12] = 1000.0;
        assert_eq!(in_view(&chunks, &view(50.0, 120.0, 10.0), &moved), []);
        assert_eq!(in_view(&chunks, &view(1050.0, 120.0, 10.0), &moved), ranges);
        let all = indices.len() as u32;
        assert_eq!(
            in_view(&chunks, &view(100.0, 100.0, 120.0), &identity),
            [(0, all)]
        );
    }

    #[test]
    fn small_and_see_through_meshes_stay_whole() {
        assert!(divided(&plate(50)).is_none());
        let mut film = plate(200);
        film.color[3] = 0.5;
        assert!(divided(&film).is_none());
    }
}
