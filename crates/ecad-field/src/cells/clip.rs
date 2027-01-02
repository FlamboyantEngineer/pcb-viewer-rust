//! Clip surface triangles to occupied boxes. Carry the original cell ID into every fragment.

use super::{CellMesh, Cuboid, Tree, meets};
use crate::geometry::{add, around, cross, dot, length, scaled, sub};
use crate::{FieldError, Plane, V3, plane_box};

/// Most triangles of a clipped surface.
pub const MAX_TRIANGLES: usize = 1 << 20;

/// A piece of a surface with exactly one cell value.
#[derive(Debug, Clone, Copy)]
pub struct CellTriangle {
    /// ID in the original mesh.
    pub cell: usize,
    /// Corners in scene millimetres, wound like the input triangle.
    pub corners: [V3; 3],
}

/// How much clipping work remains. An untrusted mesh can have many thin diagonal triangles
/// whose bounding boxes intersect every cell.
struct Budget(usize);

/// How many boxes are compared in the time of one clip.
const BOXES: usize = 64;

impl Budget {
    fn take(&mut self) -> Result<(), FieldError> {
        #[cfg(test)]
        STEPS.with(|n| n.set(n.get() + 1));
        self.spend(1)
    }

    /// For comparing this many boxes.
    fn compare(&mut self, boxes: usize) -> Result<(), FieldError> {
        self.spend(boxes.div_ceil(BOXES))
    }

    fn spend(&mut self, work: usize) -> Result<(), FieldError> {
        self.0 = self.0.checked_sub(work).ok_or(FieldError::Size)?;
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    /// How many polygons were compared with a cell.
    pub(crate) static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A cell, and how far outside of it a triangle may lie and still be on its side.
struct Rounded<'a> {
    cell: &'a Cuboid,
    tolerance: f64,
}

impl<'a> Rounded<'a> {
    /// For corners that are rounded by no more than `rounding`. A thin cell allows less, so that its two
    /// sides stay apart.
    fn new(cell: &'a Cuboid, rounding: f64) -> Self {
        let thinnest = cell.size_mm.into_iter().fold(f64::INFINITY, f64::min);
        Self {
            cell,
            tolerance: rounding.min(thinnest / 8.0).max(cell.roundoff()),
        }
    }
}

impl ClipCell for Rounded<'_> {
    fn tolerance(&self) -> f64 {
        self.tolerance
    }

    fn planes(&self) -> impl Iterator<Item = (V3, V3, f64)> {
        let cell = self.cell;
        (0..3).flat_map(move |k| {
            [-1., 1.].map(|sign| {
                (
                    cell.center_mm,
                    scaled(cell.axes[k], sign),
                    cell.size_mm[k] * 0.5,
                )
            })
        })
    }
}

/// Clip on outward planes in coordinates relative to a nearby point. Subtracting
/// two large world-space offsets can lose a thin layer completely.
pub(crate) trait ClipCell {
    // Independent traces can meet on a subpatch. Keep its boundary when
    // emitting the lower ID, so only that patch can be marked ambiguous.
    const PARTITION_TRACES: bool = false;
    fn tolerance(&self) -> f64;
    fn planes(&self) -> impl Iterator<Item = (V3, V3, f64)>;

    fn clip(&self, mut polygon: Vec<V3>, mut outside: Option<&mut Vec<Vec<V3>>>) -> Vec<V3> {
        let tolerance = self.tolerance();
        let mut inside = Vec::new();
        for (origin, normal, offset) in self.planes() {
            let distance = |p| {
                let d = dot(normal, sub(p, origin)) - offset;
                if d.abs() <= tolerance { 0.0 } else { d }
            };
            let mut cut = Vec::new();
            let mut a = polygon[polygon.len() - 1];
            let mut da = distance(a);
            inside.clear();
            for &b in &polygon {
                let db = distance(b);
                if da * db < 0.0 {
                    let at = add(a, scaled(sub(b, a), da / (da - db)));
                    inside.push(at);
                    if outside.is_some() {
                        cut.push(at);
                    }
                }
                if db <= 0.0 {
                    inside.push(b);
                }
                if db >= 0.0 && outside.is_some() {
                    cut.push(b);
                }
                a = b;
                da = db;
            }
            if let Some(parts) = &mut outside
                && cut.len() >= 3
                && cut.iter().any(|&v| distance(v) > tolerance)
            {
                parts.push(cut);
            }
            if inside.len() < 3 {
                return Vec::new();
            }
            std::mem::swap(&mut polygon, &mut inside);
        }
        polygon
    }

    fn on_face(&self, polygon: &[V3]) -> bool {
        self.planes().any(|(origin, normal, offset)| {
            polygon
                .iter()
                .all(|&p| (dot(normal, sub(p, origin)) - offset).abs() <= self.tolerance())
        })
    }
}

impl CellMesh {
    /// Split triangles of a surface or section at cell boundaries. Voids have no triangles.
    /// On a common face the lowest ID owns just the overlapping part.
    ///
    /// # Errors
    /// [`FieldError::Transform`] for non-finite corners. [`FieldError::Size`] for more than
    /// [`MAX_TRIANGLES`] output triangles or excessive clipping work.
    pub fn clip(
        &self,
        triangles: impl IntoIterator<Item = [V3; 3]>,
    ) -> Result<Vec<CellTriangle>, FieldError> {
        self.clip_rounded(triangles, 0.0)
    }

    /// As [`Self::clip`] for corners that are off by up to `rounding` millimetres, as those of a mesh in
    /// single precision are. A triangle so near to the side of a cell lies in it, and where the cell
    /// beside it has the same side the lowest ID owns it. In a cell less than eight times as thick, an
    /// eighth of its thickness counts.
    ///
    /// # Errors
    /// As [`Self::clip`], and [`FieldError::Range`] when `rounding` is not a number of at least 0.
    pub fn clip_rounded(
        &self,
        triangles: impl IntoIterator<Item = [V3; 3]>,
        rounding: f64,
    ) -> Result<Vec<CellTriangle>, FieldError> {
        if !(rounding.is_finite() && rounding >= 0.0) {
            return Err(FieldError::Range);
        }
        let mut out = Vec::new();
        self.0.tree.polygons(
            |i| Rounded::new(&self.cells()[i], rounding),
            rounding,
            triangles,
            |_| true,
            |i, part| {
                let a = part[0];
                for pair in part[1..].windows(2) {
                    let (b, c) = (pair[0], pair[1]);
                    if length(cross(sub(b, a), sub(c, a))) > 0.0 {
                        out.push(CellTriangle {
                            cell: i,
                            corners: [a, b, c],
                        });
                    }
                }
            },
        )?;
        Ok(out)
    }

    /// Visit convex cell sections in scene millimetres. Keeping each polygon whole avoids
    /// inventing an edge across the rectangle that bounds the plane. Hidden cells do not
    /// claim a shared face, even when their ID is lower.
    ///
    /// # Errors
    /// As [`Self::clip`] for excessive work or more than [`MAX_TRIANGLES`] fan triangles.
    pub fn sections(
        &self,
        plane: &Plane,
        visible: impl Fn(usize) -> bool,
        visit: impl FnMut(usize, &[V3]),
    ) -> Result<(), FieldError> {
        let cell = |i: usize| Rounded::new(&self.cells()[i], 0.0);
        self.0.tree.sections(cell, plane, visible, visit)
    }
}

/// A cell beside a polygon, with its box.
type Near = (usize, [V3; 2]);

/// The pieces of a polygon, and the cells that they are still to be compared with.
type Divided<'a> = (Vec<Vec<V3>>, &'a [Near]);

/// What the first cell of `near` that shares the plane of a polygon and covers some of it leaves of it, and
/// the cells after that one. `None` when no cell does: the polygon stays whole.
fn divide<'a, C: ClipCell>(
    shape: &impl Fn(usize) -> C,
    own: usize,
    part: &[V3],
    near: &'a [Near],
    budget: &mut Budget,
) -> Result<Option<Divided<'a>>, FieldError> {
    let mut later = near;
    while let Some((&(j, _), rest)) = later.split_first() {
        later = rest;
        budget.take()?;
        let other = shape(j);
        if !other.on_face(part) {
            continue;
        }
        let mut pieces = Vec::new();
        let common = other.clip(part.to_vec(), Some(&mut pieces));
        // A neighbour that shares only an edge must not draw lines across this face.
        if common.is_empty() {
            continue;
        }
        // The lower ID owns what both cover.
        if j > own {
            pieces.push(common);
        }
        return Ok(Some((pieces, later)));
    }
    Ok(None)
}

impl Tree {
    pub(crate) fn sections<C: ClipCell>(
        &self,
        shape: impl Fn(usize) -> C,
        plane: &Plane,
        visible: impl Fn(usize) -> bool,
        visit: impl FnMut(usize, &[V3]),
    ) -> Result<(), FieldError> {
        let Some(([x, y], [u, v])) = plane_box(self.bounds(), plane) else {
            return Ok(());
        };
        let rectangle = [[x, y], [u, y], [u, v], [x, v]].map(|p| plane.point(p));
        self.polygons(shape, 0.0, [rectangle], visible, visit)
    }

    fn polygons<C: ClipCell, const N: usize>(
        &self,
        shape: impl Fn(usize) -> C,
        rounding: f64,
        polygons: impl IntoIterator<Item = [V3; N]>,
        visible: impl Fn(usize) -> bool,
        mut visit: impl FnMut(usize, &[V3]),
    ) -> Result<(), FieldError> {
        let mut remaining = MAX_TRIANGLES;
        let mut budget = Budget(16 * MAX_TRIANGLES);
        // A cell that a polygon is only just beside counts too.
        let reach = |points: &[V3]| {
            let [low, high] = around(points.iter().copied());
            [low.map(|v| v - rounding), high.map(|v| v + rounding)]
        };
        // The subdivision stack empties before the next cell. Reuse its allocation
        // even when most triangles never need to be split.
        let mut parts = Vec::new();
        for polygon in polygons {
            budget.take()?;
            if !polygon.as_flattened().iter().all(|f| f.is_finite()) {
                return Err(FieldError::Transform);
            }
            for i in self.candidates(reach(&polygon)).filter(|&i| visible(i)) {
                budget.take()?;
                let cell = shape(i);
                let polygon = cell.clip(polygon.to_vec(), None);
                if polygon.is_empty() {
                    continue;
                }
                // A contact may cover only part of a face. Remove earlier cells from this
                // polygon before triangulating, so opaque and translucent paint agree.
                let near: Vec<Near> = if cell.on_face(&polygon) {
                    self.boxes(reach(&polygon))
                        .filter(|&(j, _)| j != i && (j < i || C::PARTITION_TRACES) && visible(j))
                        .collect()
                } else {
                    Vec::new()
                };
                budget.compare(near.len())?;
                // Each part with the neighbours that it is still to be compared with. They are only
                // those near it: a large face can have as many parts as neighbours.
                parts.push((polygon, near));
                while let Some((part, near)) = parts.pop() {
                    let divided = divide(&shape, i, &part, &near, &mut budget)?;
                    let Some((pieces, later)) = divided else {
                        remaining = remaining
                            .checked_sub(part.len() - 2)
                            .ok_or(FieldError::Size)?;
                        visit(i, &part);
                        continue;
                    };
                    for piece in pieces.into_iter().rev() {
                        budget.compare(later.len())?;
                        let bounds = reach(&piece);
                        let near = later.iter().filter(|(_, other)| meets(&bounds, other));
                        parts.push((piece, near.copied().collect()));
                    }
                }
            }
        }
        Ok(())
    }
}
