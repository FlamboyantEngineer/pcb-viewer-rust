//! Small 4x4 matrix and 3D vector helpers. Matrices are column-major, as in glTF.
//!
//! The scene is built in `f64`; the vector helpers, [`mul`] and [`apply`] also work in `f32`
//! (see [`Real`]), so a viewer drawing in `f32` shares them.

use std::ops::{Add, Div, Mul, Neg, Sub};

/// The floating-point types the generic helpers work in: `f64` and `f32`.
pub trait Real:
    Copy
    + PartialOrd
    + Add<Output = Self>
    + Sub<Output = Self>
    + Mul<Output = Self>
    + Div<Output = Self>
    + Neg<Output = Self>
    + std::iter::Sum
{
    /// Zero.
    const ZERO: Self;
    /// One.
    const ONE: Self;
    /// Lengths below this are treated as zero by [`normalize`].
    const TINY: Self;
    /// The square root.
    #[must_use]
    fn sqrt(self) -> Self;
}

impl Real for f64 {
    const ZERO: Self = 0.0;
    const ONE: Self = 1.0;
    const TINY: Self = 1e-12;
    fn sqrt(self) -> Self {
        f64::sqrt(self)
    }
}

impl Real for f32 {
    const ZERO: Self = 0.0;
    const ONE: Self = 1.0;
    const TINY: Self = 1e-12;
    fn sqrt(self) -> Self {
        f32::sqrt(self)
    }
}

/// A column-major 4x4 matrix.
pub type Mat4 = [f64; 16];

/// The identity matrix.
pub const IDENTITY: Mat4 = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

/// `a * b`: applies `b` first, then `a`.
pub fn mul<T: Real>(a: &[T; 16], b: &[T; 16]) -> [T; 16] {
    let mut out = [T::ZERO; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    out
}

/// A translation.
pub fn translate(x: f64, y: f64, z: f64) -> Mat4 {
    let mut m = IDENTITY;
    m[12] = x;
    m[13] = y;
    m[14] = z;
    m
}

/// A non-uniform scale.
pub fn scale(x: f64, y: f64, z: f64) -> Mat4 {
    let mut m = IDENTITY;
    m[0] = x;
    m[5] = y;
    m[10] = z;
    m
}

/// Counter-clockwise rotation about X, degrees.
pub fn rotate_x(deg: f64) -> Mat4 {
    let (s, c) = deg.to_radians().sin_cos();
    let mut m = IDENTITY;
    m[5] = c;
    m[6] = s;
    m[9] = -s;
    m[10] = c;
    m
}

/// Counter-clockwise rotation about Y, degrees.
pub fn rotate_y(deg: f64) -> Mat4 {
    let (s, c) = deg.to_radians().sin_cos();
    let mut m = IDENTITY;
    m[0] = c;
    m[2] = -s;
    m[8] = s;
    m[10] = c;
    m
}

/// Counter-clockwise rotation about Z, degrees.
pub fn rotate_z(deg: f64) -> Mat4 {
    let (s, c) = deg.to_radians().sin_cos();
    let mut m = IDENTITY;
    m[0] = c;
    m[1] = s;
    m[4] = -s;
    m[5] = c;
    m
}

/// Transforms a point.
pub fn apply<T: Real>(m: &[T; 16], p: [T; 3]) -> [T; 3] {
    [
        m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
        m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
        m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
    ]
}

/// The least and the greatest coordinates of some points, infinite the wrong way round when there are none.
pub fn bounds<const N: usize>(points: impl IntoIterator<Item = [f64; N]>) -> ([f64; N], [f64; N]) {
    let none = ([f64::INFINITY; N], [f64::NEG_INFINITY; N]);
    points.into_iter().fold(none, |(low, high), p| {
        (
            std::array::from_fn(|k| low[k].min(p[k])),
            std::array::from_fn(|k| high[k].max(p[k])),
        )
    })
}

/// Column-major normal matrix and whether the placement reverses winding.
/// The result is proportional to the inverse transpose. Normalize the
/// transformed normals afterwards. Works for non-uniform model scales.
pub fn normal_transform(m: &Mat4) -> ([f64; 9], bool) {
    let [a, b, c] = [0, 4, 8].map(|i| [m[i], m[i + 1], m[i + 2]]);
    let columns = [cross(b, c), cross(c, a), cross(a, b)];
    let reversed = dot(a, columns[0]) < 0.0;
    // Only the sign of the determinant is needed. Scale by the largest
    // cofactor so even a tiny model keeps its normal directions in f32.
    let largest = columns
        .iter()
        .flatten()
        .map(|v| v.abs())
        .fold(0.0, f64::max);
    let divisor = if reversed { -largest } else { largest };
    if largest == 0.0 || !largest.is_finite() {
        return ([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0], false);
    }
    (
        std::array::from_fn(|i| columns[i / 3][i % 3] / divisor),
        reversed,
    )
}

/// Whether a matrix turns a body into its mirror image, so that left becomes right.
pub fn is_mirrored(m: &Mat4) -> bool {
    let [x, y, z] = [0, 4, 8].map(|i| [m[i], m[i + 1], m[i + 2]]);
    dot(cross(x, y), z) < 0.0
}

/// Inverse of a rotation-plus-translation matrix.
pub fn rigid_inverse(m: &Mat4) -> Mat4 {
    let mut out = IDENTITY;
    for r in 0..3 {
        for c in 0..3 {
            out[c * 4 + r] = m[r * 4 + c];
        }
    }
    let t = [m[12], m[13], m[14]];
    for r in 0..3 {
        out[12 + r] = -(out[r] * t[0] + out[4 + r] * t[1] + out[8 + r] * t[2]);
    }
    out
}

/// Difference `a − b` of two 3D vectors.
pub fn sub<T: Real>(a: [T; 3], b: [T; 3]) -> [T; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Sum `a + b` of two 3D vectors.
pub fn add<T: Real>(a: [T; 3], b: [T; 3]) -> [T; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// `v` made `k` times as long.
pub fn scaled<T: Real>(v: [T; 3], k: T) -> [T; 3] {
    v.map(|c| c * k)
}

/// The length of a vector.
pub fn length<T: Real>(v: [T; 3]) -> T {
    dot(v, v).sqrt()
}

/// How far two points are apart.
pub(crate) fn distance<T: Real>(a: [T; 3], b: [T; 3]) -> T {
    length(sub(a, b))
}

/// The point at `t` on the way from `a` (0) to `b` (1).
pub fn lerp<T: Real>(a: [T; 3], b: [T; 3], t: T) -> [T; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Turns a direction by a matrix: [`apply`] without the translation.
pub fn direction<T: Real>(m: &[T; 16], v: [T; 3]) -> [T; 3] {
    std::array::from_fn(|i| m[i] * v[0] + m[4 + i] * v[1] + m[8 + i] * v[2])
}

/// Dot product.
pub fn dot<T: Real>(a: [T; 3], b: [T; 3]) -> T {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Cross product `a × b`.
pub fn cross<T: Real>(a: [T; 3], b: [T; 3]) -> [T; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The unit vector along `v`, or +Z for a (near) zero vector.
pub fn normalize<T: Real>(v: [T; 3]) -> [T; 3] {
    let l = length(v);
    if l < T::TINY {
        [T::ZERO, T::ZERO, T::ONE]
    } else {
        v.map(|c| c / l)
    }
}

/// The part of a flat convex polygon where `side` is not negative. `side` has to be linear, such as the
/// height over a plane. A corner on the line stays, and comes once.
pub fn clip_convex(polygon: &[[f64; 3]], side: impl Fn([f64; 3]) -> f64) -> Vec<[f64; 3]> {
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    for (&p, &q) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        let (at_p, at_q) = (side(p), side(q));
        if at_p >= 0.0 {
            kept.push(p);
        }
        if (at_p > 0.0 && at_q < 0.0) || (at_p < 0.0 && at_q > 0.0) {
            kept.push(lerp(p, q, at_p / (at_p - at_q)));
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
    }

    #[test]
    fn a_box_holds_all_points_and_is_empty_without_one() {
        let points = [[1.0, 5.0], [3.0, -2.0], [2.0, 9.0]];
        assert_eq!(bounds(points), ([1.0, -2.0], [3.0, 9.0]));
        let (low, high) = bounds::<3>([]);
        assert!(low.iter().zip(high).all(|(low, high)| *low > high));
    }

    #[test]
    fn a_shape_is_cut_through_its_corners_and_its_edges() {
        let square = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
        ];
        // The line goes through two corners: each is there once and no other point beside it.
        let half = clip_convex(&square, |[x, y, _]| x - y);
        assert_eq!(half.len(), 3);
        for corner in [square[0], square[1], square[2]] {
            assert!(half.iter().any(|p| close(*p, corner)));
        }
        let strip = clip_convex(&square, |[x, _, _]| 0.5 - x);
        assert_eq!(strip.len(), 4);
        assert!(strip.iter().any(|p| close(*p, [0.5, 2.0, 0.0])));
        // An edge on the line stays, a shape beyond it does not.
        assert_eq!(clip_convex(&square, |[x, _, _]| x).len(), 4);
        assert_eq!(clip_convex(&square, |[x, _, _]| -1.0 - x).len(), 0);
        assert_eq!(clip_convex(&[], |_| 1.0).len(), 0);
    }

    /// S3-16: the viewer draws in `f32` with the same helpers the scene uses in `f64`.
    #[test]
    fn helpers_agree_in_f32_and_f64() {
        let m = mul(&translate(1.0, 2.0, 3.0), &rotate_z(30.0));
        let m32 = m.map(|v| v as f32);
        let p = apply(&m, [1.0, 0.5, -2.0]);
        let q = apply(
            &mul(
                &m32,
                &[
                    1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0,
                    1.0,
                ],
            ),
            [1.0f32, 0.5, -2.0],
        );
        for k in 0..3 {
            assert!((p[k] - f64::from(q[k])).abs() < 1e-5);
        }
        let n32 = normalize(cross([1.0f32, 0.0, 0.0], [1.0, 1.0, 0.0]));
        let close = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
        assert!(close(n32, [0.0, 0.0, 1.0]), "{n32:?}");
        assert!(close(normalize([0.0f32; 3]), [0.0, 0.0, 1.0]));
        assert!((dot(sub([3.0f32, 4.0, 0.0], [0.0; 3]), [3.0, 4.0, 0.0]) - 25.0).abs() < 1e-6);
    }

    #[test]
    fn vectors_add_scale_and_turn() {
        let (a, b) = ([1.0, 2.0, 2.0], [3.0, -2.0, 0.0]);
        assert!(close(add(a, b), [4.0, 0.0, 2.0]) && close(scaled(a, 3.0), [3.0, 6.0, 6.0]));
        assert!((length(a) - 3.0).abs() < 1e-12);
        assert!(close(lerp(a, b, 0.25), [1.5, 1.0, 1.5]));
        let m = mul(&translate(5.0, 5.0, 5.0), &rotate_z(90.0));
        assert!(close(direction(&m, a), [-2.0, 1.0, 2.0]));
    }

    #[test]
    fn rotations_are_counter_clockwise() {
        assert!(close(
            apply(&rotate_z(90.0), [1.0, 0.0, 0.0]),
            [0.0, 1.0, 0.0]
        ));
        assert!(close(
            apply(&rotate_x(90.0), [0.0, 1.0, 0.0]),
            [0.0, 0.0, 1.0]
        ));
        assert!(close(
            apply(&rotate_y(90.0), [0.0, 0.0, 1.0]),
            [1.0, 0.0, 0.0]
        ));
    }

    #[test]
    fn an_odd_number_of_negative_scales_mirrors() {
        let turned = |x, y, z| mul(&rotate_x(200.0), &mul(&rotate_z(70.0), &scale(x, y, z)));
        assert!(is_mirrored(&turned(-1.0, 2.0, 3.0)) && is_mirrored(&turned(-1.0, -1.0, -0.1)));
        assert!(!is_mirrored(&turned(1.0, 2.0, 3.0)) && !is_mirrored(&turned(-1.0, 1.0, -1.0)));
        // Nothing is left of a flat body to be mirrored.
        assert!(!is_mirrored(&turned(-1.0, 0.0, 1.0)));
    }

    #[test]
    fn inverse_round_trips() {
        let m = mul(
            &translate(3.0, -2.0, 1.0),
            &mul(&rotate_z(30.0), &rotate_y(180.0)),
        );
        let p = [0.5, 0.25, -1.0];
        assert!(close(apply(&rigid_inverse(&m), apply(&m, p)), p));
    }
}
