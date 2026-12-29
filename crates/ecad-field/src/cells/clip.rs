//! Clip surface triangles to occupied boxes. Carry the original cell ID into every fragment.

use super::{CellMesh, Cuboid};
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

impl Budget {
    fn take(&mut self) -> Result<(), FieldError> {
        self.0 = self.0.checked_sub(1).ok_or(FieldError::Size)?;
        Ok(())
    }
}

impl Cuboid {
    // Split a convex polygon on each side in turn. The pieces cut off are disjoint.
    fn clip(&self, mut polygon: Vec<V3>, mut outside: Option<&mut Vec<Vec<V3>>>) -> Vec<V3> {
        let tolerance = self.roundoff();
        let mut inside = Vec::new();
        for axis in 0..3 {
            for side in [-1.0, 1.0] {
                let half = self.size_mm[axis] * 0.5;
                let distance = |p| {
                    let d = side * dot(sub(p, self.center_mm), self.axes[axis]) - half;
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
        }
        polygon
    }

    fn on_face(&self, polygon: &[V3]) -> bool {
        let tolerance = self.roundoff();
        (0..3).any(|k| {
            [-0.5, 0.5].into_iter().any(|sign| {
                polygon.iter().all(|&p| {
                    (dot(sub(p, self.center_mm), self.axes[k]) - self.size_mm[k] * sign).abs()
                        <= tolerance
                })
            })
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
        let mut out = Vec::new();
        self.polygons(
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
        let Some(([x, y], [u, v])) = plane_box(self.0.nodes[0].bounds, plane) else {
            return Ok(());
        };
        let rectangle = [[x, y], [u, y], [u, v], [x, v]].map(|p| plane.point(p));
        self.polygons([rectangle], visible, visit)
    }

    fn polygons<const N: usize>(
        &self,
        polygons: impl IntoIterator<Item = [V3; N]>,
        visible: impl Fn(usize) -> bool,
        mut visit: impl FnMut(usize, &[V3]),
    ) -> Result<(), FieldError> {
        let mut remaining = MAX_TRIANGLES;
        let mut budget = Budget(16 * MAX_TRIANGLES);
        for polygon in polygons {
            budget.take()?;
            if !polygon.as_flattened().iter().all(|f| f.is_finite()) {
                return Err(FieldError::Transform);
            }
            for i in self.0.candidates(around(polygon)).filter(|&i| visible(i)) {
                budget.take()?;
                let cell = &self.cells()[i];
                let polygon = cell.clip(polygon.to_vec(), None);
                if polygon.is_empty() {
                    continue;
                }
                let bounds = around(polygon.iter().copied());
                let on_face = cell.on_face(&polygon);
                let mut parts = vec![polygon];
                // A contact may cover only part of a face. Remove earlier cells from this
                // polygon before triangulating, so opaque and translucent paint agree.
                if on_face {
                    for j in self.0.candidates(bounds).filter(|&j| j < i && visible(j)) {
                        if parts.is_empty() {
                            break;
                        }
                        let other = &self.cells()[j];
                        let mut remaining = Vec::new();
                        for part in parts {
                            budget.take()?;
                            if other.on_face(&part) {
                                other.clip(part, Some(&mut remaining));
                            } else {
                                remaining.push(part);
                            }
                        }
                        parts = remaining;
                    }
                }
                for part in parts {
                    remaining = remaining
                        .checked_sub(part.len() - 2)
                        .ok_or(FieldError::Size)?;
                    visit(i, &part);
                }
            }
        }
        Ok(())
    }
}
