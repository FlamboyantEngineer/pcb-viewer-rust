//! Planes that open the scene.

use std::collections::BTreeSet;
use std::sync::Arc;

use ecad_field::geometry::dot;
use ecad_field::{FieldError, Plane, V3};

use super::MeshId;

/// What cuts a scene open: one plane, or two. What lies in front of a plane, on the side its
/// normal points to, is neither drawn nor picked. The cut bodies get faces in a muted colour of
/// their own.
///
/// ```
/// use ecad_scene::Clip;
/// use ecad_field::Plane;
///
/// // Seen from the front, everything nearer than y = 2 is gone.
/// let clip = Clip::new(Plane::across([0.0, 2.0, 0.0], [0.0, -1.0, 0.0])?);
/// assert!(clip.removes([5.0, 1.0, 0.0]) && !clip.removes([5.0, 3.0, 0.0]));
/// # Ok::<(), ecad_field::FieldError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(into = "saved::SavedClip", try_from = "saved::SavedClip")
)]
pub struct Clip {
    first: Plane,
    second: Option<Plane>,
    /// The meshes that are cut. `None` cuts them all.
    only: Option<Arc<BTreeSet<MeshId>>>,
}

/// The planes of a clip as `clip.glsl` takes them in `u_clip`: for each its normal, then a point of it.
pub type Equations = [[f32; 4]; 4];

impl Clip {
    /// How far in front of a plane a point is still kept, in millimetres, so that a surface in the
    /// plane stays. Rounding moves a point by less and no coating is as thin.
    const SLACK: f64 = 1e-4;
    /// The same for each millimetre that the largest coordinate of the point has: far from the origin
    /// single precision has coarser steps.
    const SLACK_PER_MM: f64 = 4e-7;

    /// How far in front of a plane a point is still kept.
    fn slack(p: V3) -> f64 {
        let far = p.iter().fold(0.0_f64, |far, v| far.max(v.abs()));
        Self::SLACK.max(far * Self::SLACK_PER_MM)
    }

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

    /// The clip without one of its planes. `None` when no other is left.
    pub(crate) fn without(&self, plane: usize) -> Option<Self> {
        let left = if plane == 0 { self.second? } else { self.first };
        (plane == 0 || self.second.is_some()).then(|| Self {
            first: left,
            second: None,
            only: self.only.clone(),
        })
    }

    /// The planes.
    pub fn planes(&self) -> impl Iterator<Item = &Plane> {
        std::iter::once(&self.first).chain(&self.second)
    }

    /// Whether a point of a mesh that is cut is taken away.
    pub fn removes(&self, p: V3) -> bool {
        self.planes()
            .any(|plane| plane.distance(p) > Self::slack(p))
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

    /// Whether the point at `distance` along a ray is taken away. Far along it rounding counts for
    /// more.
    pub(crate) fn removes_along(&self, origin: V3, dir: V3, distance: f64) -> bool {
        let there = [0, 1, 2].map(|k| origin[k] + dir[k] * distance);
        let slack = Self::slack(there) + distance.abs() * 1e-6;
        self.planes().any(|plane| {
            let height = plane.distance(origin) + dot(dir, plane.normal()) * distance;
            height > slack
        })
    }

    /// The planes as `clip.glsl` takes them. Without a clip nothing is taken away.
    #[doc(hidden)]
    pub fn equations(clip: Option<&Self>) -> Equations {
        let mut out = [[0.0; 4]; 4];
        let planes = clip.into_iter().flat_map(Self::planes);
        for (rows, plane) in out.as_chunks_mut::<2>().0.iter_mut().zip(planes) {
            *rows = [plane.normal(), plane.origin()]
                .map(|[x, y, z]| [x as f32, y as f32, z as f32, 0.0]);
        }
        out
    }

    /// The same planes as half-spaces that hold what is left, as `vector.glsl` takes them.
    #[doc(hidden)]
    pub fn kept(clip: Option<&Self>) -> [[f32; 4]; 2] {
        let mut out = [[0.0, 0.0, 0.0, Self::SLACK as f32]; 2];
        let planes = clip.into_iter().flat_map(Self::planes);
        for (row, plane) in out.iter_mut().zip(planes) {
            let (n, o) = (plane.normal(), plane.origin());
            *row = [-n[0], -n[1], -n[2], Self::slack(o) + dot(n, o)].map(|v| v as f32);
        }
        out
    }
}

/// A clip as it is saved.
#[cfg(feature = "serde")]
mod saved {
    use super::{Clip, FieldError, MeshId, Plane, V3};

    #[derive(serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub(super) struct SavedClip {
        first: SavedPlane,
        #[serde(default)]
        second: Option<SavedPlane>,
        #[serde(default)]
        only: Option<Vec<MeshId>>,
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct SavedPlane {
        origin: V3,
        normal: V3,
        /// The first axis in the plane. Without it the plane has the one of [`Plane::across`].
        #[serde(default)]
        u: Option<V3>,
    }

    impl SavedPlane {
        fn of(plane: &Plane) -> Self {
            Self {
                origin: plane.origin(),
                normal: plane.normal(),
                u: Some(plane.u()),
            }
        }

        fn plane(&self) -> Result<Plane, FieldError> {
            match self.u {
                Some(u) => Plane::with_u(self.origin, self.normal, u),
                None => Plane::across(self.origin, self.normal),
            }
        }
    }

    impl From<Clip> for SavedClip {
        fn from(clip: Clip) -> Self {
            Self {
                first: SavedPlane::of(&clip.first),
                second: clip.second.as_ref().map(SavedPlane::of),
                only: clip.only.map(|set| set.iter().copied().collect()),
            }
        }
    }

    impl TryFrom<SavedClip> for Clip {
        type Error = FieldError;

        fn try_from(saved: SavedClip) -> Result<Self, FieldError> {
            let mut clip = Self::new(saved.first.plane()?);
            if let Some(second) = &saved.second {
                clip = clip.and(second.plane()?);
            }
            Ok(match saved.only {
                Some(meshes) => clip.only(meshes),
                None => clip,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `clip.glsl` in the same precision.
    fn clipped(rows: &Equations, p: [f32; 3]) -> bool {
        let front =
            |n: [f32; 4], o: [f32; 4]| (0..3).fold(0.0, |sum, k| sum + n[k] * (p[k] - o[k]));
        let far = p.iter().fold(0.0_f32, |far, v| far.max(v.abs()));
        front(rows[0], rows[1]).max(front(rows[2], rows[3])) > (4e-7 * far).max(1e-4)
    }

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
                let shader = clipped(&rows, p.map(|v| v as f32));
                assert_eq!(shader, clip.removes(p), "{p:?}");
                assert_eq!(
                    clip.removes_along([p[0], p[1], 9.0], [0.0, 0.0, -1.0], 9.0 - p[2]),
                    shader
                );
                kept += usize::from(!shader);
            }
            assert!((50..950).contains(&kept), "{kept}");
        }
        assert_eq!(Clip::equations(None), [[0.0; 4]; 4]);
        assert!(!clipped(&Clip::equations(None), [1e5, -1e5, 1e5]));
    }

    /// PV-FIELD-24.11
    #[test]
    fn a_surface_in_the_plane_stays_far_from_the_origin_too() {
        let normal = [0.742, 0.52, 0.423];
        for far in [0.0, 300.0, 800.0, 1500.0, 20_000.0] {
            let middle = [far, far * 0.7, -far * 0.3];
            let plane = Plane::across(middle, normal).unwrap();
            let clip = Clip::new(plane);
            let rows = Clip::equations(Some(&clip));
            // What is clearly in front goes: far away it has to be farther.
            let above = plane.moved(1e-3_f64.max(far * 2e-6));
            for i in 0..2500_i32 {
                let at = [i % 50, i / 50].map(|v| f64::from(v) * 1.21 - 30.0);
                let on = plane.point(at);
                assert!(!clipped(&rows, on.map(|v| v as f32)), "{far}: {on:?}");
                assert!(!clip.removes(on.map(|v| f64::from(v as f32))));
                let gone = above.point(at);
                assert!(clipped(&rows, gone.map(|v| v as f32)), "{far}: {gone:?}");
                assert!(clip.removes(gone));
            }
        }
    }

    /// PV-FIELD-24.11
    #[test]
    fn a_cut_face_is_cut_by_the_other_plane_only() {
        let (top, side) = (
            z(1.0),
            Plane::across([5.0, 0.0, 0.0], [1.0, 0.0, 0.0]).unwrap(),
        );
        let both = Clip::new(top).and(side);
        assert_eq!(both.without(0), Some(Clip::new(side)));
        assert_eq!(both.without(1), Some(Clip::new(top)));
        assert_eq!(Clip::new(top).without(0), None);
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
