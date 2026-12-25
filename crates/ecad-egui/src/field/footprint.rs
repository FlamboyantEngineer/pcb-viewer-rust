//! Where some meshes are, seen from above.

use ecad_field::{FieldError, Grid2, Plane, Reading, Transform, V3, Validity};

use crate::scene3d::{MeshId, Scene3dData};

/// The area that some meshes cover seen from above, such as the copper of a layer with its holes and
/// clearances open. It keeps seeds, arrows and samples of a surface current on the copper.
///
/// It is a raster: at an edge it is off by up to half a cell.
#[derive(Debug, Clone)]
pub struct Footprint {
    low: [f64; 2],
    cell: f64,
    size: [usize; 2],
    cells: Vec<bool>,
    face: Plane,
    meshes: Vec<MeshId>,
}

/// Most cells of a footprint: a board of 400 mm in cells of 0.05 mm.
const MOST_CELLS: usize = 1 << 26;

impl Footprint {
    /// That of `meshes` where they are in the scene, in cells `cell` millimetres wide.
    ///
    /// # Errors
    /// [`FieldError::Index`] when the scene has not got one of them, [`FieldError::Range`] when `cell`
    /// is not a length, [`FieldError::Size`] for no meshes and for more than about 67 million cells.
    pub fn of(scene: &Scene3dData, meshes: &[MeshId], cell: f64) -> Result<Self, FieldError> {
        if !(cell.is_finite() && cell > 0.0) {
            return Err(FieldError::Range);
        }
        let mut found = Vec::with_capacity(meshes.len());
        for id in meshes {
            found.push(scene.mesh(*id).ok_or(FieldError::Index {
                index: id.index as usize,
                len: scene.meshes.len(),
            })?);
        }
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for m in &found {
            for k in 0..3 {
                low[k] = low[k].min(m.bounds.0[k].into());
                high[k] = high[k].max(m.bounds.1[k].into());
            }
        }
        let count = |k: usize| (high[k] - low[k]) / cell + 1.0;
        let (columns, rows) = (count(0), count(1));
        // No meshes give a negative number.
        if !(columns >= 1.0 && rows >= 1.0 && columns.ceil() * rows.ceil() <= MOST_CELLS as f64) {
            return Err(FieldError::Size);
        }
        let size = [columns.ceil() as usize, rows.ceil() as usize];
        let z = if high[2] >= -low[2] { high[2] } else { low[2] };
        let mut made = Self {
            low: [low[0], low[1]],
            cell,
            size,
            cells: vec![false; size[0] * size[1]],
            face: Plane::across([0.0, 0.0, z], [0.0, 0.0, z.signum()])?,
            meshes: meshes.to_vec(),
        };
        for m in found {
            let place = Transform::new(m.transform.map(f64::from))?;
            for t in 0..m.indices.len() / 3 {
                if let Some(corners) = m.triangle(t) {
                    made.fill(corners.map(|p| place.point(p)));
                }
            }
        }
        Ok(made)
    }

    /// Marks the cells whose middle is in a triangle seen from above.
    fn fill(&mut self, [a, b, c]: [V3; 3]) {
        let side =
            |a: V3, b: V3, p: V3| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        if side(a, b, c).abs() < 1e-12 {
            return;
        }
        let range = |k: usize| {
            let ends = [a[k], b[k], c[k]];
            let least = ends.into_iter().fold(f64::INFINITY, f64::min);
            let most = ends.into_iter().fold(f64::NEG_INFINITY, f64::max);
            let cell = |v: f64| ((v - self.low[k]) / self.cell).max(0.0) as usize;
            cell(least)..(cell(most) + 1).min(self.size[k])
        };
        let (columns, rows) = (range(0), range(1));
        for j in rows {
            for i in columns.clone() {
                let middle = |k: usize, i: usize| self.low[k] + (i as f64 + 0.5) * self.cell;
                let p = [middle(0, i), middle(1, j), 0.0];
                let signs = [side(a, b, p), side(b, c, p), side(c, a, p)];
                if signs.iter().all(|s| *s >= 0.0) || signs.iter().all(|s| *s <= 0.0) {
                    self.cells[j * self.size[0] + i] = true;
                }
            }
        }
    }

    /// Whether the meshes are above, at or below a point of the scene.
    pub fn contains(&self, p: V3) -> bool {
        let [x, y] = [0, 1].map(|k| (p[k] - self.low[k]) / self.cell);
        let inside = |v: f64, count: usize| v >= 0.0 && v < count as f64;
        inside(x, self.size[0])
            && inside(y, self.size[1])
            && self.cells[y as usize * self.size[0] + x as usize]
    }

    /// The area covered, square millimetres.
    pub fn area(&self) -> f64 {
        self.cells.iter().filter(|c| **c).count() as f64 * self.cell * self.cell
    }

    /// The face of the meshes that is farther from the middle of the board, as a plane that looks
    /// away from the board.
    pub fn face(&self) -> &Plane {
        &self.face
    }

    /// The meshes, for [`VectorLayer::on_meshes`](super::vectors::VectorLayer::on_meshes).
    pub fn meshes(&self) -> &[MeshId] {
        &self.meshes
    }

    /// `f` on [`Self::face`], every `step` millimetres. Beside the meshes it is masked.
    ///
    /// # Errors
    /// [`FieldError::Range`] when `step` is not a length, and as [`Grid2::over`].
    pub fn sheet(
        &self,
        step: f64,
        f: impl Fn(V3) -> Reading<[f32; 3]>,
    ) -> Result<Grid2<[f32; 3]>, FieldError> {
        if !(step.is_finite() && step > 0.0) {
            return Err(FieldError::Range);
        }
        let z = self.face.point([0.0; 2])[2];
        let far = [0, 1].map(|k| self.low[k] + self.size[k] as f64 * self.cell);
        let ends = [self.low, far].map(|[x, y]| self.face.project([x, y, z]));
        let from = [0, 1].map(|k| ends[0][k].min(ends[1][k]));
        let to = [0, 1].map(|k| ends[0][k].max(ends[1][k]));
        let count = [0, 1].map(|k| ((to[k] - from[k]) / step).ceil() as usize + 1);
        let to = [0, 1].map(|k| from[k] + (count[k] - 1) as f64 * step);
        Grid2::over(&self.face, from, to, count, |p| {
            if self.contains(p) {
                f(p)
            } else {
                Reading::None(Validity::Masked)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::CpuMesh;

    /// PV-FIELD-31.8: an L of two bars, 4 x 1 and 1 x 3 mm, turned by a quarter and moved to (10, 5, -1).
    #[test]
    fn a_turned_mesh_covers_what_it_covers_in_the_scene() {
        let bars = [[0.0, 0.0, 4.0, 1.0], [0.0, 1.0, 1.0, 4.0]];
        let points: Vec<[f32; 3]> = (bars.iter())
            .flat_map(|[a, b, c, d]| [[*a, *b, 0.0], [*c, *b, 0.0], [*c, *d, 0.0], [*a, *d, 0.0]])
            .collect();
        let indices = [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
        let mut turned = Transform::IDENTITY.matrix().map(|v| v as f32);
        (turned[0], turned[1], turned[4], turned[5]) = (0.0, 1.0, -1.0, 0.0);
        (turned[12], turned[13], turned[14]) = (10.0, 5.0, -1.0);
        let id = MeshId::default();
        let mut scene = Scene3dData::default();
        scene
            .meshes
            .push(CpuMesh::plain(id, "l", &points, &indices, turned));
        let made = Footprint::of(&scene, &[id], 0.05).unwrap();
        assert!((made.area() - 7.0).abs() < 0.1, "{}", made.area());
        // (3, 0.5) and (0.5, 3) of the mesh, then (3, 3), which is beside it.
        assert!(made.contains([9.5, 8.0, 7.0]) && made.contains([7.0, 5.5, 0.0]));
        assert!(!made.contains([7.0, 8.0, 0.0]) && !made.contains([3.0, 0.5, 0.0]));
        assert_eq!(made.face().normal(), [0.0, 0.0, -1.0]);
        let sheet = made
            .sheet(0.5, |_| Reading::Value([1.0, 0.0, 0.0]))
            .unwrap();
        let samples = sheet.samples();
        let covered = samples.iter().filter(|r| r.value().is_some()).count() as f64;
        assert!((covered * 0.25 - 7.0).abs() < 2.0, "{covered}");

        let size = Footprint::of(&scene, &[id], 1e-6).map(|_| ());
        assert_eq!(size, Err(FieldError::Size));
        assert_eq!(
            Footprint::of(&scene, &[], 0.1).map(|_| ()),
            Err(FieldError::Size)
        );
        assert_eq!(
            Footprint::of(&scene, &[id], 0.0).map(|_| ()),
            Err(FieldError::Range)
        );
    }
}
