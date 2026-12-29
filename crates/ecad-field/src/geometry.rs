//! Points, planes and placements in the scene: millimetres, right-handed, Z up.

use crate::FieldError;

/// A point or a direction.
pub type V3 = [f64; 3];

/// `a + b`.
#[must_use]
pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// `a - b`.
#[must_use]
pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `a` times `k`.
#[must_use]
pub fn scaled(a: V3, k: f64) -> V3 {
    a.map(|v| v * k)
}

/// The dot product.
#[must_use]
pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The cross product.
#[must_use]
pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The length of `a`.
#[must_use]
pub fn length(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// `a` at length 1, or `None` when it has no direction.
#[must_use]
pub fn unit(a: V3) -> Option<V3> {
    let n = length(a);
    (n.is_finite() && n > 1e-300).then(|| scaled(a, 1.0 / n))
}

/// The lowest and the highest corner of the box around points, coordinate by coordinate. What is
/// not a number is passed over. Without points it is the wrong way round, from infinity to minus infinity.
pub fn around<const N: usize>(points: impl IntoIterator<Item = [f64; N]>) -> [[f64; N]; 2] {
    let none = [[f64::INFINITY; N], [f64::NEG_INFINITY; N]];
    points.into_iter().fold(none, |[low, high], p| {
        [
            std::array::from_fn(|k| low[k].min(p[k])),
            std::array::from_fn(|k| high[k].max(p[k])),
        ]
    })
}

/// The eight corners of a box. The bits of the place of a corner tell the axes on which it is high.
pub fn corners<T: Copy>(low: [T; 3], high: [T; 3]) -> [[T; 3]; 8] {
    std::array::from_fn(|i| std::array::from_fn(|k| if i >> k & 1 == 0 { low[k] } else { high[k] }))
}

/// An affine transform, column-major as OpenGL and `pcb_scene3d::math` have it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform([f64; 16]);

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    /// Leaves points where they are.
    pub const IDENTITY: Self = Self([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);

    /// The transform of a column-major matrix.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when a number is not finite, the last row is not `0 0 0 1`, or
    /// the transform flattens space.
    pub fn new(m: [f64; 16]) -> Result<Self, FieldError> {
        let affine = [m[3], m[7], m[11], m[15] - 1.0].iter().all(|v| *v == 0.0);
        let t = Self(m);
        let volume = t.determinant();
        if affine && m.iter().all(|v| v.is_finite()) && volume.is_finite() && volume.abs() > 1e-30 {
            Ok(t)
        } else {
            Err(FieldError::Transform)
        }
    }

    /// The transform that puts X, Y and Z along `axes`, as long as they are, and 0 at `origin`.
    ///
    /// # Errors
    /// As [`Self::new`].
    pub fn of_axes(axes: [V3; 3], origin: V3) -> Result<Self, FieldError> {
        Self::new(*Self::columns(axes, origin).matrix())
    }

    fn columns([a, b, c]: [V3; 3], t: V3) -> Self {
        Self([
            a[0], a[1], a[2], 0.0, b[0], b[1], b[2], 0.0, c[0], c[1], c[2], 0.0, t[0], t[1], t[2],
            1.0,
        ])
    }

    fn column(&self, i: usize) -> V3 {
        [self.0[4 * i], self.0[4 * i + 1], self.0[4 * i + 2]]
    }

    pub(crate) fn determinant(&self) -> f64 {
        dot(self.column(0), cross(self.column(1), self.column(2)))
    }

    /// The column-major matrix.
    #[must_use]
    pub fn matrix(&self) -> &[f64; 16] {
        &self.0
    }

    /// Where a direction goes, without the translation.
    #[must_use]
    pub fn direction(&self, v: V3) -> V3 {
        add(
            add(scaled(self.column(0), v[0]), scaled(self.column(1), v[1])),
            scaled(self.column(2), v[2]),
        )
    }

    /// Where the directions X, Y and Z go.
    #[must_use]
    pub fn axes(&self) -> [V3; 3] {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|e| self.direction(e))
    }

    /// Where a point goes.
    #[must_use]
    pub fn point(&self, p: V3) -> V3 {
        add(self.direction(p), self.column(3))
    }

    /// The transform back. [`Self::new`] refuses what has none.
    #[must_use]
    pub fn inverse(&self) -> Self {
        let [a, b, c] = [0, 1, 2].map(|i| self.column(i));
        let k = 1.0 / self.determinant();
        let rows = [cross(b, c), cross(c, a), cross(a, b)].map(|r| scaled(r, k));
        let back = rows.map(|r| -dot(r, self.column(3)));
        Self([
            rows[0][0], rows[1][0], rows[2][0], 0.0, rows[0][1], rows[1][1], rows[2][1], 0.0,
            rows[0][2], rows[1][2], rows[2][2], 0.0, back[0], back[1], back[2], 1.0,
        ])
    }

    /// This transform after `first`.
    #[must_use]
    pub fn after(&self, first: &Self) -> Self {
        let axes = [0, 1, 2].map(|i| self.direction(first.column(i)));
        Self::columns(axes, self.point(first.column(3)))
    }
}

/// An oriented plane with its own axes. `u`, `v` and the normal are perpendicular, of length 1
/// and right-handed: `u` × `v` is the normal.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "crate::json::RawPlane"))]
pub struct Plane {
    origin: V3,
    u: V3,
    v: V3,
}

impl Plane {
    /// The plane through `origin` across `normal`. Its `u` is horizontal, or X when the plane is.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when `normal` has no direction or a number is not finite.
    pub fn across(origin: V3, normal: V3) -> Result<Self, FieldError> {
        let n = unit(normal).ok_or(FieldError::Transform)?;
        let level = [-n[1], n[0], 0.0];
        // Within a thousandth of a radian of the board plane, X is the steadier choice.
        let u = if length(level) < 1e-3 {
            let along = sub([1.0, 0.0, 0.0], scaled(n, n[0]));
            unit(along).ok_or(FieldError::Transform)?
        } else {
            unit(level).ok_or(FieldError::Transform)?
        };
        Self::with_u(origin, n, u)
    }

    /// The plane through `origin` across `normal` whose `u` is as near to `toward` as it can be.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when `toward` runs along `normal`, one of them has no direction,
    /// or a number is not finite.
    pub fn with_u(origin: V3, normal: V3, toward: V3) -> Result<Self, FieldError> {
        let n = unit(normal).ok_or(FieldError::Transform)?;
        let side = unit(toward).ok_or(FieldError::Transform)?;
        let flat = sub(side, scaled(n, dot(side, n)));
        if length(flat) < 1e-9 || !origin.iter().all(|v| v.is_finite()) {
            return Err(FieldError::Transform);
        }
        let u = unit(flat).ok_or(FieldError::Transform)?;
        Ok(Self {
            origin,
            u,
            v: cross(n, u),
        })
    }

    /// The plane with these axes, bit for bit.
    ///
    /// # Errors
    /// [`FieldError::Transform`] when the axes are not perpendicular and of length 1, or a number
    /// is not finite.
    #[cfg(feature = "serde")]
    pub(crate) fn with_axes(origin: V3, u: V3, v: V3) -> Result<Self, FieldError> {
        let off = [dot(u, u) - 1.0, dot(v, v) - 1.0, dot(u, v)];
        // Written so that a NaN is refused too.
        let square = off.iter().all(|d| d.abs() < 1e-9);
        if square && origin.iter().all(|v| v.is_finite()) {
            Ok(Self { origin, u, v })
        } else {
            Err(FieldError::Transform)
        }
    }

    /// The point where both coordinates are 0.
    #[must_use]
    pub fn origin(&self) -> V3 {
        self.origin
    }

    /// The first axis.
    #[must_use]
    pub fn u(&self) -> V3 {
        self.u
    }

    /// The second axis.
    #[must_use]
    pub fn v(&self) -> V3 {
        self.v
    }

    /// The direction the plane faces.
    #[must_use]
    pub fn normal(&self) -> V3 {
        cross(self.u, self.v)
    }

    /// How far `p` lies in front of the plane, negative behind it.
    #[must_use]
    pub fn distance(&self, p: V3) -> f64 {
        dot(sub(p, self.origin), self.normal())
    }

    /// The coordinates of the point of the plane nearest to `p`.
    #[must_use]
    pub fn project(&self, p: V3) -> [f64; 2] {
        let d = sub(p, self.origin);
        [dot(d, self.u), dot(d, self.v)]
    }

    /// The point at coordinates of the plane.
    #[must_use]
    pub fn point(&self, [a, b]: [f64; 2]) -> V3 {
        add(self.origin, add(scaled(self.u, a), scaled(self.v, b)))
    }

    /// The plane moved along its normal.
    #[must_use]
    pub fn moved(&self, distance: f64) -> Self {
        Self {
            origin: add(self.origin, scaled(self.normal(), distance)),
            ..*self
        }
    }

    /// The same plane facing the other way. `v` stays, `u` turns round.
    #[must_use]
    pub fn reversed(&self) -> Self {
        Self {
            u: scaled(self.u, -1.0),
            ..*self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: V3, b: V3) -> bool {
        length(sub(a, b)) < 1e-9
    }

    #[test]
    fn a_transform_and_its_inverse_undo_each_other() {
        // A quarter turn about Z, twice the size along X, then a move.
        let t = Transform::new([
            0.0, 2.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 5.0, -3.0, 1.0, 1.0,
        ])
        .unwrap();
        let p = [1.5, -2.0, 0.25];
        assert!(near(t.point([1.0, 0.0, 0.0]), [5.0, -1.0, 1.0]));
        assert!(near(t.inverse().point(t.point(p)), p));
        assert!(near(t.inverse().after(&t).point(p), p));
    }

    #[test]
    fn transforms_that_lose_points_are_refused() {
        let mut flat = *Transform::IDENTITY.matrix();
        flat[10] = 0.0;
        let mut broken = *Transform::IDENTITY.matrix();
        broken[12] = f64::NAN;
        let mut projective = *Transform::IDENTITY.matrix();
        projective[3] = 0.1;
        for m in [flat, broken, projective] {
            assert_eq!(Transform::new(m), Err(FieldError::Transform));
        }
    }

    #[test]
    fn a_transform_goes_by_its_axes_and_its_origin() {
        let axes = [[0.0, 2.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
        let t = Transform::of_axes(axes, [5.0, -3.0, 1.0]).unwrap();
        assert_eq!(t.axes(), axes);
        assert_eq!(t.point([1.0, 1.0, 1.0]), [4.0, -1.0, 2.0]);
        let flat = [axes[0], axes[1], axes[0]];
        let refused = Transform::of_axes(flat, [0.0; 3]);
        assert_eq!(refused, Err(FieldError::Transform));
    }

    #[test]
    fn a_box_holds_its_points_and_has_eight_corners() {
        let [low, high] = around([[1.0, f64::NAN, 3.0], [-1.0, 5.0, 4.0]]);
        assert_eq!((low, high), ([-1.0, 5.0, 3.0], [1.0, 5.0, 4.0]));
        let none = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
        assert_eq!(around::<2>([]), none);
        let corners = corners(low, high);
        assert_eq!((corners[0], corners[7]), (low, high));
        assert_eq!(corners[1], [1.0, 5.0, 3.0]);
        assert_eq!(around(corners), [low, high]);
    }

    #[test]
    fn plane_axes_are_right_handed_for_any_normal() {
        for n in [
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -3.0],
            [1.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.3, -0.5, 0.8],
        ] {
            let plane = Plane::across([1.0, 2.0, 3.0], n).unwrap();
            assert!(near(plane.normal(), unit(n).unwrap()), "{n:?}");
            assert!(dot(plane.u(), plane.v()).abs() < 1e-12);
            let p = add(plane.point([4.0, -2.0]), scaled(plane.normal(), 0.5));
            assert!((plane.distance(p) - 0.5).abs() < 1e-12);
            let [a, b] = plane.project(p);
            assert!((a - 4.0).abs() < 1e-12 && (b + 2.0).abs() < 1e-12);
            assert!(near(
                plane.reversed().normal(),
                scaled(plane.normal(), -1.0)
            ));
            assert!((plane.moved(2.0).distance(p) + 1.5).abs() < 1e-12);
        }
        assert!(Plane::across([0.0; 3], [0.0; 3]).is_err());
    }
}
