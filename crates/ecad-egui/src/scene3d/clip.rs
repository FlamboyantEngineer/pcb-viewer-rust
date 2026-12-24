//! Planes that open the scene.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_field::geometry::dot;
use ecad_field::{FieldError, Plane, V3};

use super::{CpuMesh, MeshId, Scene3dData};

/// What cuts a scene open: one plane, or two. What lies in front of a plane, on the side its
/// normal points to, is neither drawn nor picked. The cut bodies get faces in a muted colour of
/// their own.
///
/// ```
/// use ecad_egui::Clip;
/// use ecad_field::Plane;
///
/// // Seen from the front, everything nearer than y = 2 is gone.
/// let clip = Clip::new(Plane::across([0.0, 2.0, 0.0], [0.0, -1.0, 0.0])?);
/// assert!(clip.removes([5.0, 1.0, 0.0]) && !clip.removes([5.0, 3.0, 0.0]));
/// # Ok::<(), ecad_field::FieldError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    first: Plane,
    second: Option<Plane>,
    /// The meshes that are cut. `None` cuts them all.
    only: Option<Arc<BTreeSet<MeshId>>>,
}

impl Clip {
    /// How far in front of a plane a point is still kept, in millimetres, so that a surface in the
    /// plane stays. Rounding moves a point by less and no coating is as thin.
    pub(crate) const SLACK: f64 = 1e-4;

    /// Takes away what is in front of `plane`.
    pub fn new(plane: Plane) -> Self {
        Self {
            first: plane,
            second: None,
            only: None,
        }
    }

    /// Keeps the slab from `plane` to `thickness` millimetres behind it.
    ///
    /// # Errors
    /// [`FieldError::Range`] when the thickness is not above 0.
    pub fn slab(plane: Plane, thickness: f64) -> Result<Self, FieldError> {
        if !(thickness.is_finite() && thickness > 0.0) {
            return Err(FieldError::Range);
        }
        Ok(Self::new(plane).and(plane.moved(-thickness).reversed()))
    }

    /// Takes away what is in front of `second` too, in place of an earlier second plane.
    #[must_use]
    pub fn and(mut self, second: Plane) -> Self {
        self.second = Some(second);
        self
    }

    /// Cuts these meshes only and leaves the others whole, such as a lid but not the board under
    /// it. The names stay valid while components load and layers are filtered.
    #[must_use]
    pub fn only(mut self, meshes: impl IntoIterator<Item = MeshId>) -> Self {
        self.only = Some(Arc::new(meshes.into_iter().collect()));
        self
    }

    /// The planes.
    pub fn planes(&self) -> impl Iterator<Item = &Plane> {
        std::iter::once(&self.first).chain(&self.second)
    }

    /// Whether a point of a mesh that is cut is taken away.
    pub fn removes(&self, p: V3) -> bool {
        self.planes().any(|plane| plane.distance(p) > Self::SLACK)
    }

    /// Whether a mesh is cut.
    pub fn cuts(&self, mesh: MeshId) -> bool {
        self.only.as_ref().is_none_or(|set| set.contains(&mesh))
    }

    /// The meshes that are cut. `None` when all are.
    pub fn only_meshes(&self) -> Option<impl Iterator<Item = &MeshId>> {
        self.only.as_ref().map(|set| set.iter())
    }

    /// Whether what belongs to no mesh, such as a line in the air, is cut: when everything is.
    pub fn cuts_everything(&self) -> bool {
        self.only.is_none()
    }

    /// Whether the copper of a highlighted net is cut. It has meshes of its own, which go with
    /// those of the board on the same layer.
    pub(super) fn cuts_overlay(&self, overlay: &CpuMesh, scene: &Scene3dData) -> bool {
        self.cuts_everything()
            || scene.meshes.iter().any(|m| {
                m.id.component.is_none() && m.layer_id() == overlay.layer_id() && self.cuts(m.id)
            })
    }

    /// Whether the point at `distance` along a ray is taken away. Far along it rounding counts for
    /// more.
    pub(crate) fn removes_along(&self, origin: V3, dir: V3, distance: f64) -> bool {
        self.planes().any(|plane| {
            let height = plane.distance(origin) + dot(dir, plane.normal()) * distance;
            height > Self::SLACK + distance.abs() * 1e-6
        })
    }

    /// The planes as `clip.glsl` takes them in `u_clip`. Without a clip nothing is taken away.
    pub(crate) fn equations(clip: Option<&Self>) -> [[f32; 4]; 2] {
        let mut out = [[0.0; 4]; 2];
        let planes = clip.into_iter().flat_map(Self::planes);
        for (row, plane) in out.iter_mut().zip(planes) {
            let n = plane.normal();
            *row = [n[0], n[1], n[2], -dot(n, plane.origin())].map(|v| v as f32);
        }
        out
    }

    /// The same planes as half-spaces that hold what is left, as `vector.glsl` takes them.
    pub(crate) fn kept(clip: Option<&Self>) -> [[f32; 4]; 2] {
        Self::equations(clip).map(|[x, y, z, w]| [-x, -y, -z, Self::SLACK as f32 - w])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(height: f64) -> Plane {
        Plane::across([3.0, 4.0, height], [0.0, 0.0, 1.0]).unwrap()
    }

    #[test]
    fn the_equations_of_the_shader_take_away_what_picking_does() {
        let tilted = Plane::across([1.0, 2.0, 3.0], [0.3, -0.5, 0.8]).unwrap();
        for clip in [
            Clip::new(z(1.0)),
            Clip::slab(z(1.0), 0.5).unwrap(),
            Clip::new(z(1.0)).and(tilted),
        ] {
            let rows = Clip::equations(Some(&clip));
            let mut kept = 0;
            for i in 0..1000_i32 {
                let p = [i % 10, i / 10 % 10, i / 100].map(|v| f64::from(v) * 0.7 - 2.03);
                let shader = rows
                    .iter()
                    .map(|r| {
                        let p = p.map(|v| v as f32);
                        r[0] * p[0] + r[1] * p[1] + r[2] * p[2] + r[3]
                    })
                    .fold(f32::NEG_INFINITY, f32::max)
                    > 1e-4;
                assert_eq!(shader, clip.removes(p), "{p:?}");
                assert_eq!(
                    clip.removes_along([p[0], p[1], 9.0], [0.0, 0.0, -1.0], 9.0 - p[2]),
                    shader
                );
                kept += usize::from(!shader);
            }
            assert!((50..950).contains(&kept), "{kept}");
        }
        assert_eq!(Clip::equations(None), [[0.0; 4]; 2]);
    }

    #[test]
    fn a_slab_keeps_what_is_behind_its_first_plane_and_its_faces() {
        let clip = Clip::slab(z(1.0), 0.5).unwrap();
        for (height, gone) in [
            (1.1, true),
            (1.0, false),
            (0.7, false),
            (0.5, false),
            (0.4, true),
        ] {
            assert_eq!(clip.removes([0.0, 0.0, height]), gone, "{height}");
        }
        for thickness in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(Clip::slab(z(1.0), thickness), Err(FieldError::Range));
        }
    }
}
