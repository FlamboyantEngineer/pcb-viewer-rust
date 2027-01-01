//! Where on a surface each sample lies.

use std::sync::OnceLock;

use ecad_field::gaps::grid_links;
use ecad_field::geometry::{add, cross, dot, length, scaled, sub, unit};
use ecad_field::{Grid2, Interpolation, Transform, V3};

use super::layer::SurfaceSamples;
use crate::scene3d::{BufferKey, CpuMesh};

/// The triangle of a sample that lies on none.
const NONE: u32 = u32::MAX;
/// What rounding may move a corner by, in steps of a grid.
const EDGE: f64 = 1e-6;

/// The place of every sample that has a say on a surface.
#[derive(Debug, Clone)]
pub(crate) struct Places {
    mesh: CpuMesh,
    /// Of these only how they belong to the surface counts here, not their values.
    samples: SurfaceSamples,
    to_scene: Transform,
    /// The triangle each sample lies on.
    on: Vec<u32>,
    /// For a grid the samples that count on the surface: those on it and those beside its edge that
    /// are mixed there. Empty for the others.
    used: Vec<bool>,
    /// The place of each cell in its triangle.
    cells: Vec<[f64; 3]>,
    /// See [`Self::links`]. Found when they are first asked for, and not for a grid.
    pairs: OnceLock<Vec<[usize; 2]>>,
}

pub(super) fn mixed(corners: [V3; 3], weights: [f64; 3]) -> V3 {
    (0..3).fold([0.0; 3], |sum, k| add(sum, scaled(corners[k], weights[k])))
}

const MIDDLE: [f64; 3] = [1.0 / 3.0; 3];

/// How much each corner counts at a point of the triangle, or `None` for a point off it.
fn weights([a, b, c]: [V3; 3], p: V3) -> Option<[f64; 3]> {
    let normal = cross(sub(b, a), sub(c, a));
    let twice = dot(normal, normal);
    let of = |from: V3, to: V3| dot(cross(sub(to, from), sub(p, from)), normal) / twice;
    let w = [of(b, c), of(c, a), of(a, b)];
    let near = dot(sub(p, a), normal).abs() <= 1e-3 * twice.powf(0.75);
    (near && w.iter().all(|w| *w >= -1e-6)).then_some(w)
}

/// The lowest and highest x of the polygon with these corners between two heights.
fn span(corners: &[[f64; 2]; 3], low: f64, high: f64) -> Option<(f64, f64)> {
    let mut out: Option<(f64, f64)> = None;
    let mut take = |x: f64| {
        let (a, b) = out.unwrap_or((x, x));
        out = Some((a.min(x), b.max(x)));
    };
    for k in 0..3 {
        let (p, q) = (corners[k], corners[(k + 1) % 3]);
        if (low..=high).contains(&p[1]) {
            take(p[0]);
        }
        for y in [low, high] {
            if (p[1] < y) != (q[1] < y) {
                take(p[0] + (q[0] - p[0]) * (y - p[1]) / (q[1] - p[1]));
            }
        }
    }
    out
}

/// The whole numbers from `low` to `high`, of those below `count`.
fn whole(low: f64, high: f64, count: usize) -> std::ops::Range<usize> {
    let from = low.max(0.0) as usize;
    let to = if high < 0.0 { 0 } else { high as usize + 1 };
    from.min(count)..to.min(count)
}

/// Where a grid begins and where its steps end.
pub(super) fn frame(grid: &Grid2) -> [V3; 3] {
    [(0, 0), (1, 0), (0, 1)].map(|(i, j)| grid.position(i, j))
}

/// Whether two grids are at one place. Those that went along with a board have other last bits than those
/// that were made where it is now.
fn is_same_frame(a: &[V3; 3], b: &[V3; 3]) -> bool {
    a.iter().zip(b).all(|(p, q)| length(sub(*p, *q)) <= 1e-9)
}

/// Whether two meshes are the same triangles at the same place.
pub(super) fn is_same_surface(a: &CpuMesh, b: &CpuMesh) -> bool {
    let place = |m: &CpuMesh| m.transform.map(f32::to_bits);
    BufferKey::of(a) == BufferKey::of(b) && place(a) == place(b)
}

impl Places {
    pub fn of(mesh: &CpuMesh, samples: &SurfaceSamples) -> Option<Self> {
        let count = samples.samples().len();
        let mut places = Self {
            mesh: mesh.clone(),
            samples: samples.clone(),
            to_scene: Transform::new(mesh.transform.map(f64::from)).ok()?,
            on: vec![NONE; count],
            used: Vec::new(),
            cells: Vec::new(),
            pairs: OnceLock::new(),
        };
        let triangles = mesh.indices.as_chunks::<3>().0;
        match samples {
            SurfaceSamples::Vertices(_) => {
                for (t, triangle) in triangles.iter().enumerate() {
                    for i in triangle {
                        if let Some(on) = places.on.get_mut(*i as usize)
                            && *on == NONE
                        {
                            *on = t as u32;
                        }
                    }
                }
            }
            SurfaceSamples::Triangles(_) => {
                for (t, on) in places.on.iter_mut().enumerate() {
                    *on = t as u32;
                }
            }
            SurfaceSamples::Cells { of_triangle, .. } => places.find_cells(of_triangle),
            SurfaceSamples::Grid { grid, reach } => {
                places.used = vec![false; count];
                for t in 0..triangles.len() {
                    places.lay(grid, *reach, t);
                }
            }
        }
        Some(places)
    }

    /// Whether samples given in this way on this mesh have the same places, whatever their values.
    pub fn fits(&self, mesh: &CpuMesh, samples: &SurfaceSamples) -> bool {
        let alike = match (&self.samples, samples) {
            (SurfaceSamples::Vertices(_), SurfaceSamples::Vertices(_))
            | (SurfaceSamples::Triangles(_), SurfaceSamples::Triangles(_)) => true,
            (
                SurfaceSamples::Cells { of_triangle: a, .. },
                SurfaceSamples::Cells { of_triangle: b, .. },
            ) => a == b,
            (
                SurfaceSamples::Grid { grid: a, reach: x },
                SurfaceSamples::Grid { grid: b, reach: y },
            ) => {
                (a.size(), a.interpolation, x) == (b.size(), b.interpolation, y)
                    && is_same_frame(&frame(a), &frame(b))
            }
            _ => false,
        };
        alike
            && self.samples.samples().len() == samples.samples().len()
            && is_same_surface(&self.mesh, mesh)
    }

    /// The middle of each cell, or of its triangle nearest to that when it lies on none.
    fn find_cells(&mut self, of_triangle: &[u32]) {
        let mut sums = vec![([0.0; 3], 0.0); self.on.len()];
        let mut near = vec![f64::INFINITY; self.on.len()];
        self.cells = vec![MIDDLE; self.on.len()];
        let all = || {
            let triangles = of_triangle.iter().enumerate();
            triangles.filter_map(|(t, c)| Some((t, *c as usize, self.mesh.triangle(t)?)))
        };
        for (_, cell, [a, b, c]) in all() {
            let area = length(cross(sub(b, a), sub(c, a)));
            if let Some((sum, whole)) = sums.get_mut(cell) {
                *sum = add(*sum, scaled(mixed([a, b, c], MIDDLE), area));
                *whole += area;
            }
        }
        for (t, cell, triangle) in all() {
            let Some((sum, area)) = sums.get(cell) else {
                continue;
            };
            let middle = scaled(*sum, 1.0 / area);
            let (away, weights) = match weights(triangle, middle) {
                Some(w) => (-1.0, w),
                None => (length(sub(mixed(triangle, MIDDLE), middle)), MIDDLE),
            };
            if away < near[cell] {
                near[cell] = away;
                self.on[cell] = t as u32;
                self.cells[cell] = weights;
            }
        }
    }

    /// Notes the samples of a grid that triangle `t` lies on or beside, row by row.
    fn lay(&mut self, grid: &Grid2, reach: f64, t: usize) {
        let Some(corners) = self.mesh.triangle(t) else {
            return;
        };
        let found = corners.map(|p| grid.locate(self.to_scene.point(p)));
        let (flat, heights) = (found.map(|f| f.0), found.map(|f| f.1));
        if heights.iter().all(|h| *h > reach) || heights.iter().all(|h| *h < -reach) {
            return;
        }
        let [width, height] = grid.size();
        let bound = |f: fn(f64, f64) -> f64| f(f(flat[0][1], flat[1][1]), flat[2][1]);
        let (low, high) = (bound(f64::min), bound(f64::max));
        // The cells it is in. With the nearest sample shown, a cell lies around its sample.
        let (more, last) = match grid.interpolation {
            Interpolation::Linear => (0.0, 1),
            Interpolation::Nearest => (0.5, 0),
        };
        let cells = flat.map(|[x, y]| [x + more, y + more]);
        let inner = |a: f64, b: f64, count: usize| {
            let from = (a + EDGE).floor();
            whole(from, (b - EDGE).floor().max(from), count)
        };
        for row in inner(low + more, high + more, (height - last).max(1)) {
            let Some((a, b)) = span(&cells, row as f64, row as f64 + 1.0) else {
                continue;
            };
            for column in inner(a, b, (width - last).max(1)) {
                for (i, j) in [(0, 0), (last, 0), (0, last), (last, last)] {
                    let at = (column + i, row + j);
                    if at.0 < width && at.1 < height {
                        self.used[at.1 * width + at.0] = true;
                    }
                }
            }
        }
        let [a, b, c] = flat.map(|[x, y]| [x, y, 0.0]);
        for row in whole((low - EDGE).ceil(), (high + EDGE).floor(), height) {
            let y = row as f64;
            let Some((from, to)) = span(&flat, y - EDGE, y + EDGE) else {
                continue;
            };
            for column in whole((from - EDGE).ceil(), (to + EDGE).floor(), width) {
                let Some(w) = weights([a, b, c], [column as f64, y, 0.0]) else {
                    continue;
                };
                let above: f64 = (0..3).map(|k| w[k] * heights[k]).sum();
                let i = row * width + column;
                if above.abs() <= reach && self.on[i] == NONE {
                    self.on[i] = t as u32;
                }
            }
        }
    }

    /// Whether a sample lies on the surface: whether [`Self::on_surface`] has an answer.
    pub fn is_on(&self, sample: usize) -> bool {
        self.on.get(sample).is_some_and(|t| *t != NONE)
    }

    /// The triangle a sample lies on, and how much each of its corners counts there. `None` for one
    /// that lies beside the surface.
    pub fn on_surface(&self, sample: usize) -> Option<(u32, [f64; 3])> {
        let triangle = *self.on.get(sample).filter(|t| **t != NONE)?;
        let weights = match &self.samples {
            SurfaceSamples::Vertices(_) => {
                let indices = self
                    .mesh
                    .indices
                    .as_chunks::<3>()
                    .0
                    .get(triangle as usize)?;
                let corner = indices.iter().position(|i| *i as usize == sample)?;
                std::array::from_fn(|k| if k == corner { 1.0 } else { 0.0 })
            }
            SurfaceSamples::Triangles(_) => MIDDLE,
            SurfaceSamples::Cells { .. } => *self.cells.get(sample)?,
            SurfaceSamples::Grid { grid, .. } => {
                let at = |p: V3| {
                    let ([x, y], _) = grid.locate(self.to_scene.point(p));
                    [x, y, 0.0]
                };
                let width = grid.size()[0];
                let p = [(sample % width) as f64, (sample / width) as f64, 0.0];
                weights(self.mesh.triangle(triangle as usize)?.map(at), p)?
            }
        };
        Some((triangle, weights))
    }

    /// Where a sample lies in the scene. `None` when it has no say on the surface.
    pub fn place(&self, sample: usize) -> Option<V3> {
        if let SurfaceSamples::Grid { grid, .. } = &self.samples {
            let width = grid.size()[0];
            let used = self.used.get(sample).is_some_and(|u| *u);
            return used.then(|| grid.position(sample % width, sample / width));
        }
        let (triangle, weights) = self.on_surface(sample)?;
        let corners = self.mesh.triangle(triangle as usize)?;
        Some(self.to_scene.point(mixed(corners, weights)))
    }

    /// The direction across the surface at a sample, or 0 where it has none.
    pub fn normal(&self, sample: usize) -> V3 {
        let corners = match &self.samples {
            SurfaceSamples::Grid { grid, .. } => Some(frame(grid)),
            _ => (self.on.get(sample))
                .and_then(|t| self.mesh.triangle(*t as usize))
                .map(|corners| corners.map(|p| self.to_scene.point(p))),
        };
        let across = corners.and_then(|[a, b, c]| unit(cross(sub(b, a), sub(c, a))));
        across.unwrap_or_default()
    }

    /// The pairs of samples that lie side by side, also when the triangles there do not share their
    /// vertices.
    pub fn links(&self) -> Box<dyn Iterator<Item = [usize; 2]> + '_> {
        if let SurfaceSamples::Grid { grid, .. } = &self.samples {
            return Box::new(grid_links(grid.size()));
        }
        let pairs = self.pairs.get_or_init(|| self.pairs_of_mesh());
        Box::new(pairs.iter().copied())
    }

    fn pairs_of_mesh(&self) -> Vec<[usize; 2]> {
        let first = self.mesh.first_at_place();
        if let SurfaceSamples::Vertices(_) = &self.samples {
            let triangles = self.mesh.indices.as_chunks::<3>().0.iter();
            let sides = triangles.flat_map(|[a, b, c]| [[a, b], [b, c], [c, a]]);
            let sides = sides.map(|side| side.map(|i| *i as usize));
            let twins = first.into_iter().enumerate();
            let twins = twins.map(|(i, first)| [i, first as usize]);
            return sides.chain(twins.filter(|[i, first]| i != first)).collect();
        }
        let sample_of = |t: u32| match &self.samples {
            SurfaceSamples::Cells { of_triangle, .. } => of_triangle
                .get(t as usize)
                .map_or(usize::MAX, |c| *c as usize),
            _ => t as usize,
        };
        let at = |i: &u32| first.get(*i as usize).copied().unwrap_or(*i);
        let indices: Vec<u32> = self.mesh.indices.iter().map(at).collect();
        let edges = crate::scene3d::wire::shared_edges(&indices);
        let pairs = edges.windows(2).filter(|w| w[0].0 == w[1].0);
        pairs
            .map(|w| [sample_of(w[0].1), sample_of(w[1].1)])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::MeshId;
    use ecad_field::{Plane, Reading, Samples, Validity, gap_regions};
    use std::sync::Arc;

    /// A triangle and a thin strip beside it, 1 mm above the origin, moved by 10 along x.
    fn mesh() -> CpuMesh {
        let mut to = *Transform::IDENTITY.matrix();
        to[12] = 10.0;
        let points = [
            [0.0, 0.0, 1.0],
            [4.0, 0.0, 1.0],
            [0.0, 4.0, 1.0],
            [5.2, 0.3, 1.0],
            [5.4, 0.3, 1.0],
            [5.4, 2.6, 1.0],
        ];
        let to = to.map(|v| v as f32);
        CpuMesh::plain(MeshId::default(), "m", &points, &[0, 1, 2, 3, 4, 5], to)
    }

    fn on_grid(interpolation: Interpolation, height: f64) -> SurfaceSamples {
        let plane = Plane::across([10.0, 0.0, height], [0.0, 0.0, 1.0]).unwrap();
        let grid = Grid2::over(&plane, [0.0, 0.0], [7.0, 5.0], [8, 6], |p| {
            Reading::Value(p[0] as f32)
        });
        SurfaceSamples::Grid {
            grid: Arc::new(grid.unwrap().with_interpolation(interpolation)),
            reach: 0.1,
        }
    }

    /// The samples that count, as rows of signs: `#` on the surface, `o` beside it.
    fn picture(samples: &SurfaceSamples) -> Vec<String> {
        let mesh = mesh();
        let places = Places::of(&mesh, samples).unwrap();
        assert!((0..48).all(|i| places.is_on(i) == places.on_surface(i).is_some()));
        let sign = |i: usize| match (places.on_surface(i), places.place(i)) {
            (Some(_), Some(_)) => '#',
            (None, Some(_)) => 'o',
            (_, None) => '.',
        };
        (0..6)
            .map(|j| (0..8).map(|i| sign(j * 8 + i)).collect())
            .collect()
    }

    #[test]
    fn samples_of_a_grid_count_where_the_surface_mixes_them() {
        // The strip lies between samples, and has a value all the same.
        let linear = picture(&on_grid(Interpolation::Linear, 1.0));
        assert_eq!(
            linear,
            [
                "#####oo.", "####ooo.", "###o.oo.", "##o..oo.", "#o......", "........"
            ]
        );
        let nearest = picture(&on_grid(Interpolation::Nearest, 1.0));
        assert_eq!(nearest[0], "#####o..");
        // The cell of the third sample ends where the triangle does.
        assert_eq!(nearest[3], "##...o..");
        let far = picture(&on_grid(Interpolation::Linear, 1.2));
        assert!(far.iter().all(|r| r == "........"));
    }

    #[test]
    fn a_sample_on_the_surface_is_where_its_weights_say() {
        let mesh = mesh();
        let samples = on_grid(Interpolation::Linear, 1.0);
        let places = Places::of(&mesh, &samples).unwrap();
        for sample in [0, 3, 9, 32] {
            let (t, w) = places.on_surface(sample).unwrap();
            let there = places
                .to_scene
                .point(mixed(mesh.triangle(t as usize).unwrap(), w));
            assert!(length(sub(there, places.place(sample).unwrap())) < 1e-6);
        }
    }

    #[test]
    fn a_cell_has_its_middle_and_a_bent_one_a_triangle_near_it() {
        let points = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [9.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [9.0, 1.0, 0.0],
        ];
        let identity = Transform::IDENTITY.matrix().map(|v| v as f32);
        let indices = [0, 1, 2, 0, 2, 3, 4, 5, 6];
        let mesh = CpuMesh::plain(MeshId::default(), "m", &points, &indices, identity);
        let cells = |of: [u32; 3]| SurfaceSamples::Cells {
            values: Samples::new(vec![1.0, 2.0]),
            of_triangle: Arc::new(of),
        };
        let square = cells([0, 0, 1]);
        let places = Places::of(&mesh, &square).unwrap();
        let middle = places.place(0).unwrap();
        assert!(length(sub(middle, [0.5, 0.5, 0.0])) < 1e-9);
        assert_eq!(places.links().collect::<Vec<_>>(), [[0, 0]]);
        let apart = cells([0, 1, 0]);
        let places = Places::of(&mesh, &apart).unwrap();
        let (t, w) = places.on_surface(0).unwrap();
        assert_eq!((t, w), (0, MIDDLE));
    }

    /// PV-FIELD-47.2: the triangles of a loaded model have vertices of their own.
    #[test]
    fn triangles_side_by_side_are_one_gap_without_shared_vertices() {
        let points = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 0.0, -0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        let identity = Transform::IDENTITY.matrix().map(|v| v as f32);
        let indices = [0, 1, 2, 3, 4, 5];
        let mesh = CpuMesh::plain(MeshId::default(), "m", &points, &indices, identity);
        let masked = |n| Samples::from_readings(vec![Reading::None(Validity::Masked); n]);
        let regions = |samples: SurfaceSamples| {
            let places = Places::of(&mesh, &samples).unwrap();
            let place = |i| places.place(i);
            let found = gap_regions(samples.samples(), place, places.links(), 9);
            found.regions.iter().map(|r| r.samples).collect::<Vec<_>>()
        };
        assert_eq!(regions(SurfaceSamples::Vertices(masked(6))), [6]);
        assert_eq!(regions(SurfaceSamples::Triangles(masked(2))), [2]);
        let of_triangle = Arc::new([1, 0]);
        let values = masked(2);
        assert_eq!(
            regions(SurfaceSamples::Cells {
                values,
                of_triangle
            }),
            [2]
        );
    }
}
