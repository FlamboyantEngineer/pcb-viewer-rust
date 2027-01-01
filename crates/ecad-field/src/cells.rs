//! Discontinuous fields on nonuniform, independently oriented rectangular cells.
//! Cell IDs are positions in the host's list, also for a masked cell. A hole needs no entry.

pub(crate) mod clip;
pub use clip::{CellTriangle, MAX_TRIANGLES};

#[cfg(test)]
mod tests;

use std::sync::Arc;

use crate::arrows::at_points;
use crate::geometry::{add, around, cross, dot, length, sub};
use crate::{
    ArrowStyle, Arrows, Basis, FieldError, FieldInfo, Interpolation, Reading, Samples, V3,
    Validity, Value, Volume, VolumeHit,
};

/// Most cells in an index, shared across all fields and frames.
pub const MAX_CELLS: usize = 250_000;

/// One rectangular cell. The host converts lengths to scene millimetres before indexing.
#[derive(Debug, Clone, Copy)]
pub struct Cuboid {
    /// Centre in the scene.
    pub center_mm: V3,
    /// Local X, Y and Z unit vectors in the scene, in that order.
    pub axes: [V3; 3],
    /// Full lengths along the three local axes.
    pub size_mm: V3,
}

impl Cuboid {
    // Carry only the uncertainty of world-coordinate arithmetic to a closed face.
    fn roundoff(&self) -> f64 {
        self.center_mm
            .into_iter()
            .chain(self.size_mm)
            .map(f64::abs)
            .fold(0.0, f64::max)
            * (64.0 * f64::EPSILON)
    }

    fn check(&self) -> Result<(), FieldError> {
        let [x, y, z] = self.axes;
        let rigid = self.axes.iter().all(|&a| (dot(a, a) - 1.0).abs() < 1e-12)
            && dot(x, y).abs() < 1e-12
            && length(sub(cross(x, y), z)) < 1e-12;
        if !rigid || !self.center_mm.iter().all(|v| v.is_finite()) {
            return Err(FieldError::Transform);
        }
        if !self
            .size_mm
            .iter()
            .all(|&s| s.is_finite() && s > 4.0 * self.roundoff())
        {
            return Err(FieldError::Size);
        }
        let [low, high] = self.bounds();
        if !(0..3).all(|i| low[i].is_finite() && high[i].is_finite() && low[i] < high[i]) {
            return Err(FieldError::Transform);
        }
        Ok(())
    }

    fn radius(&self, axis: V3) -> f64 {
        0.5 * (0..3)
            .map(|i| self.size_mm[i] * dot(axis, self.axes[i]).abs())
            .sum::<f64>()
    }

    fn bounds(&self) -> [V3; 2] {
        let extent: V3 = std::array::from_fn(|k| {
            0.5 * (0..3)
                .map(|i| self.size_mm[i] * self.axes[i][k].abs())
                .sum::<f64>()
                + 2.0 * self.roundoff()
        });
        [sub(self.center_mm, extent), add(self.center_mm, extent)]
    }

    fn contains(&self, p: V3) -> bool {
        let d = sub(p, self.center_mm);
        let tolerance = self.roundoff();
        (0..3).all(|i| dot(d, self.axes[i]).abs() <= self.size_mm[i] * 0.5 + tolerance)
    }

    // Separating axes of two boxes are face normals or cross products of edges.
    fn overlaps(&self, other: &Self) -> bool {
        let d = sub(self.center_mm, other.center_mm);
        let tolerance = self.roundoff() + other.roundoff();
        let separates =
            |n: V3| dot(d, n).abs() + tolerance * length(n) >= self.radius(n) + other.radius(n);
        if self.axes.into_iter().chain(other.axes).any(separates) {
            return false;
        }
        !self.axes.iter().any(|&u| {
            other.axes.iter().any(|&v| {
                let n = cross(u, v);
                length(n) > 1e-12 && separates(n)
            })
        })
    }

    fn world(&self, v: [f32; 3]) -> [f32; 3] {
        let [x, y, z] = self.axes;
        let [a, b, c] = v.map(f64::from);
        std::array::from_fn(|k| (x[k] * a + y[k] * b + z[k] * c) as f32)
    }
}

/// Whether two boxes have a point in common.
fn meets(a: &[V3; 2], b: &[V3; 2]) -> bool {
    (0..3).all(|k| a[0][k] <= b[1][k] && a[1][k] >= b[0][k])
}

#[derive(Debug)]
struct Node {
    bounds: [V3; 2],
    // Preorder traversal. Skip this subtree at once when the boxes miss.
    end: usize,
    cell: Option<usize>,
}

#[derive(Debug)]
struct Index {
    cells: Vec<Cuboid>,
    tree: Tree,
    spacing: f64,
    revision: u64,
}

/// Shared spatial index for oriented cuboids and connected elements.
#[derive(Debug)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
}

impl Tree {
    pub(crate) fn new(
        boxes: &[[V3; 2]],
        mut overlap: impl FnMut(usize, usize) -> bool,
    ) -> Result<Self, FieldError> {
        let n = boxes.len();
        let mut tree = Self {
            nodes: Vec::with_capacity(2 * n - 1),
        };
        tree.build(&mut (0..n).collect::<Vec<_>>(), boxes);
        // Bound separating-axis tests even for long thin diagonal regions.
        let mut remaining = n * 256;
        for (i, &bounds) in boxes.iter().enumerate() {
            for j in tree.candidates(bounds).filter(|&j| j < i) {
                remaining = remaining.checked_sub(1).ok_or(FieldError::Size)?;
                if overlap(i, j) {
                    return Err(FieldError::Range);
                }
            }
        }
        Ok(tree)
    }

    pub(crate) fn bounds(&self) -> [V3; 2] {
        self.nodes[0].bounds
    }

    fn build(&mut self, ids: &mut [usize], boxes: &[[V3; 2]]) {
        let bounds = around(ids.iter().flat_map(|&i| boxes[i]));
        let start = self.nodes.len();
        self.nodes.push(Node {
            bounds,
            end: start + 1,
            cell: (ids.len() == 1).then_some(ids[0]),
        });
        if ids.len() > 1 {
            let span = sub(bounds[1], bounds[0]);
            let axis = (0..3)
                .max_by(|&i, &j| span[i].total_cmp(&span[j]))
                .unwrap_or(0);
            let coord = |i: usize| f64::midpoint(boxes[i][0][axis], boxes[i][1][axis]);
            let mid = ids.len() / 2;
            ids.select_nth_unstable_by(mid, |&i, &j| coord(i).total_cmp(&coord(j)).then(i.cmp(&j)));
            let (left, right) = ids.split_at_mut(mid);
            self.build(left, boxes);
            self.build(right, boxes);
            self.nodes[start].end = self.nodes.len();
        }
    }

    pub(crate) fn candidates(&self, within: [V3; 2]) -> impl Iterator<Item = usize> {
        self.boxes(within).map(|(i, _)| i)
    }

    /// The cells whose boxes meet `within`, each with its box.
    fn boxes(&self, within: [V3; 2]) -> impl Iterator<Item = (usize, [V3; 2])> {
        let mut cursor = 0;
        std::iter::from_fn(move || {
            loop {
                let node = self.nodes.get(cursor)?;
                if !meets(&within, &node.bounds) {
                    cursor = node.end;
                    continue;
                }
                cursor += 1;
                if let Some(i) = node.cell {
                    return Some((i, node.bounds));
                }
            }
        })
    }
}

/// Geometry and point index shared by quantities and frames. Cloning shares both.
#[derive(Debug, Clone)]
pub struct CellMesh(Arc<Index>);

impl CellMesh {
    /// Check and index the cells of a geometry revision. Faces can touch, interiors cannot intersect.
    ///
    /// # Errors
    /// [`FieldError::Size`] outside 1 through [`MAX_CELLS`], for unusable lengths or excessive
    /// overlap of bounding boxes. [`FieldError::Transform`] for a non-finite or non-rigid placement,
    /// [`FieldError::Range`] for overlapping interiors.
    pub fn new(revision: u64, cells: Vec<Cuboid>) -> Result<Self, FieldError> {
        let n = cells.len();
        if !(1..=MAX_CELLS).contains(&n) {
            return Err(FieldError::Size);
        }
        cells.iter().try_for_each(Cuboid::check)?;
        let boxes: Vec<_> = cells.iter().map(Cuboid::bounds).collect();
        let spacing = cells
            .iter()
            .flat_map(|c| c.size_mm)
            .fold(f64::INFINITY, f64::min);
        let tree = Tree::new(&boxes, |i, j| cells[i].overlaps(&cells[j]))?;
        let index = Index {
            cells,
            tree,
            spacing,
            revision,
        };
        Ok(Self(Arc::new(index)))
    }

    /// Geometry revision these cells describe.
    pub fn revision(&self) -> u64 {
        self.0.revision
    }

    /// Original cells in sample order.
    pub fn cells(&self) -> &[Cuboid] {
        &self.0.cells
    }

    /// ID of the cell at a scene point in millimetres, including when the value is masked.
    /// The lowest ID wins on a shared face, edge or corner. Nothing is extrapolated.
    pub fn cell_at(&self, p: V3) -> Option<usize> {
        self.0
            .tree
            .candidates([p, p])
            .filter(|&i| self.0.cells[i].contains(p))
            .min()
    }

    /// Bind cell-centred values to this geometry. Vectors are already in scene axes.
    /// `revision` is the geometry about to be shown or queried.
    ///
    /// # Errors
    /// [`FieldError::Revision`] for changed geometry, [`FieldError::Length`] for a sample
    /// count mismatch, [`FieldError::Range`] for invalid quantity, unit, frame or values.
    pub fn field<T: Value>(
        &self,
        revision: u64,
        info: FieldInfo,
        samples: Samples<T>,
    ) -> Result<CellField<T>, FieldError> {
        if revision != self.0.revision {
            return Err(FieldError::Revision);
        }
        FieldError::check_length(self.cells().len(), samples.len())?;
        validate_samples(&info, &samples)?;
        Ok(CellField {
            mesh: self.clone(),
            info,
            samples,
        })
    }

    /// Bind vectors in cell axes. Each cell's placement turns its vector into the scene once.
    ///
    /// # Errors
    /// As [`Self::field`], including overflow when turning a vector.
    pub fn local_vectors(
        &self,
        revision: u64,
        info: FieldInfo,
        samples: Samples<[f32; 3]>,
    ) -> Result<CellField<[f32; 3]>, FieldError> {
        let field = self.field(revision, info, samples)?;
        let placed = field.samples.iter().zip(self.cells());
        let world = placed.map(|(r, c)| r.and_then(|v| Reading::Value(c.world(v))));
        self.field(revision, field.info, Samples::from_readings(world))
    }
}

/// One frame of a piecewise constant quantity on a [`CellMesh`].
#[derive(Debug, Clone)]
pub struct CellField<T = f32> {
    mesh: CellMesh,
    info: FieldInfo,
    samples: Samples<T>,
}

impl<T> CellField<T> {
    /// The shared geometry.
    pub fn mesh(&self) -> &CellMesh {
        &self.mesh
    }
    /// Quantity, unit and frame.
    pub fn info(&self) -> &FieldInfo {
        &self.info
    }
    /// Original association, one value per cell. Vectors are in scene axes.
    pub fn samples(&self) -> &Samples<T> {
        &self.samples
    }
}

impl CellField<[f32; 3]> {
    /// Arrows at cell centres in the same axes as the volume and its probes.
    ///
    /// # Errors
    /// As [`at_points`] for an invalid arrow style.
    pub fn arrows(&self, style: &ArrowStyle) -> Result<Arrows, FieldError> {
        let points: Vec<_> = self.mesh.cells().iter().map(|c| c.center_mm).collect();
        at_points(&points, &self.samples, &Basis::World, style, None)
    }
}

impl<T: Value> Volume<T> for CellField<T> {
    fn bounds(&self) -> [V3; 2] {
        self.mesh.0.tree.bounds()
    }

    fn sample(&self, p: V3) -> VolumeHit<T> {
        let Some(i) = self.mesh.cell_at(p) else {
            return VolumeHit::OUTSIDE;
        };
        VolumeHit {
            reading: self.samples.get(i),
            sample: Some(i),
            interpolated: false,
        }
    }

    fn spacing(&self, _p: V3) -> f64 {
        self.mesh.0.spacing
    }

    fn interpolation(&self) -> Interpolation {
        Interpolation::Nearest
    }
}

pub(crate) fn validate_samples<T: Value>(
    info: &FieldInfo,
    samples: &Samples<T>,
) -> Result<(), FieldError> {
    let valid = |s: &str| !s.trim().is_empty() && !s.contains(char::is_control);
    let frame = info.frame;
    if !valid(&info.id)
        || !valid(&info.name)
        || !(info.unit.is_empty() || valid(&info.unit))
        || ![frame.time, frame.frequency, frame.phase]
            .into_iter()
            .flatten()
            .all(f64::is_finite)
        || !samples.values().iter().all(Value::is_finite)
        || samples.iter().any(|r| r.validity() == Validity::NotFinite)
    {
        return Err(FieldError::Range);
    }
    Ok(())
}
