//! Reference coordinates and separating planes of straight, convex elements.
use crate::{
    FieldError, V3,
    cells::clip::ClipCell,
    geometry::{add, around, cross, dot, length, scaled, sub},
};

/// Global node indices. Rings are wound positively looking down the
/// extrusion axis. The top ring follows the bottom in corresponding order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connectivity {
    /// Origin, then the three positive reference axes.
    Tet([u32; 4]),
    /// Triangular prism. The lower reference triangle is (0,0),(1,0),(0,1).
    Wedge([u32; 6]),
    /// Lower reference square (0,0),(1,0),(1,1),(0,1).
    Hex([u32; 8]),
}

impl Connectivity {
    /// The original numerical nodes, including independent coincident traces.
    pub fn nodes(&self) -> &[u32] {
        match self {
            Self::Tet(n) => n,
            Self::Wedge(n) => n,
            Self::Hex(n) => n,
        }
    }

    /// Outward face rings in local node numbers. Their positions are face IDs.
    pub fn faces(&self) -> &'static [&'static [usize]] {
        match self {
            Self::Tet(_) => &[&[0, 2, 1], &[0, 1, 3], &[1, 2, 3], &[2, 0, 3]],
            Self::Wedge(_) => &[
                &[0, 2, 1],
                &[3, 4, 5],
                &[0, 1, 4, 3],
                &[1, 2, 5, 4],
                &[2, 0, 3, 5],
            ],
            Self::Hex(_) => &[
                &[0, 3, 2, 1],
                &[4, 5, 6, 7],
                &[0, 1, 5, 4],
                &[1, 2, 6, 5],
                &[2, 3, 7, 6],
                &[3, 0, 4, 7],
            ],
        }
    }

    fn edges(&self) -> &'static [(usize, usize)] {
        match self {
            Self::Tet(_) => &[(0, 1), (1, 2), (2, 0), (0, 3), (1, 3), (2, 3)],
            Self::Wedge(_) => &[
                (0, 1),
                (1, 2),
                (2, 0),
                (3, 4),
                (4, 5),
                (5, 3),
                (0, 3),
                (1, 4),
                (2, 5),
            ],
            Self::Hex(_) => &[
                (0, 1),
                (1, 2),
                (2, 3),
                (3, 0),
                (4, 5),
                (5, 6),
                (6, 7),
                (7, 4),
                (0, 4),
                (1, 5),
                (2, 6),
                (3, 7),
            ],
        }
    }

    pub(super) fn weights(&self, [x, y, z]: V3) -> [f64; 8] {
        let (r, s, t) = (1. - x, 1. - y, 1. - z);
        match self {
            Self::Tet(_) => [r - y - z, x, y, z, 0., 0., 0., 0.],
            Self::Wedge(_) => [(r - y) * t, x * t, y * t, (r - y) * z, x * z, y * z, 0., 0.],
            Self::Hex(_) => [
                r * s * t,
                x * s * t,
                x * y * t,
                r * y * t,
                r * s * z,
                x * s * z,
                x * y * z,
                r * y * z,
            ],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Shape<'a> {
    pub kind: &'a Connectivity,
    pub nodes: &'a [V3],
}

impl ClipCell for Shape<'_> {
    const PARTITION_TRACES: bool = true;

    fn tolerance(&self) -> f64 {
        self.points().flatten().map(f64::abs).fold(0., f64::max) * 256. * f64::EPSILON
    }

    fn planes(&self) -> impl Iterator<Item = (V3, V3, f64)> {
        self.kind.faces().iter().map(|face| {
            let [a, b, c] = [0, 1, 2].map(|k| self.vertex(face[k]));
            let normal = cross(sub(b, a), sub(c, a));
            (a, scaled(normal, length(normal).recip()), 0.)
        })
    }
}

impl Shape<'_> {
    pub(super) fn vertex(self, i: usize) -> V3 {
        self.nodes[self.kind.nodes()[i] as usize]
    }

    fn points(self) -> impl Iterator<Item = V3> {
        self.kind
            .nodes()
            .iter()
            .map(move |&i| self.nodes[i as usize])
    }

    pub(super) fn bounds(self) -> [V3; 2] {
        let [lo, hi] = around(self.points());
        let pad = [self.tolerance(); 3];
        [sub(lo, pad), add(hi, pad)]
    }

    /// Vertex-plane distances certify both strict convexity and positive
    /// orientation. Nonplanar bilinear faces have no planar clipping contract.
    pub(super) fn check(self) -> Result<f64, FieldError> {
        let tol = self.tolerance();
        let mut spacing = f64::INFINITY;
        for (face, (a, n, _)) in self.kind.faces().iter().zip(self.planes()) {
            for (i, p) in self.points().enumerate() {
                let distance = dot(n, sub(a, p));
                if !distance.is_finite() {
                    return Err(FieldError::Transform);
                }
                if face.contains(&i) {
                    if distance.abs() > tol {
                        return Err(FieldError::Transform);
                    }
                } else {
                    if distance <= 4. * tol {
                        return Err(FieldError::Transform);
                    }
                    spacing = spacing.min(distance);
                }
            }
        }
        // A multilinear map's determinant is at most quadratic in each
        // coordinate. Positive Bernstein coefficients certify the entire box.
        // For wedges it is affine over each triangle, quadratic through depth.
        let det = |q| {
            let [x, y, z] = self.jacobian(q);
            dot(x, cross(y, z))
        };
        let positive = |v: f64| v.is_finite() && v > 0.;
        let valid = match self.kind {
            Connectivity::Tet(_) => positive(det([0.; 3])),
            Connectivity::Wedge(_) => [[0., 0.], [1., 0.], [0., 1.]].into_iter().all(|[x, y]| {
                bernstein([0., 0.5, 1.].map(|z| det([x, y, z])))
                    .into_iter()
                    .all(positive)
            }),
            Connectivity::Hex(_) => {
                let mut values = [0., 0.5, 1.].map(|x| {
                    [0., 0.5, 1.].map(|y| bernstein([0., 0.5, 1.].map(|z| det([x, y, z]))))
                });
                for plane in &mut values {
                    for z in 0..3 {
                        let column = bernstein([0, 1, 2].map(|y| plane[y][z]));
                        for y in 0..3 {
                            plane[y][z] = column[y];
                        }
                    }
                }
                (0..3).all(|y| {
                    (0..3).all(|z| {
                        bernstein([0, 1, 2].map(|x| values[x][y][z]))
                            .into_iter()
                            .all(positive)
                    })
                })
            }
        };
        if !valid {
            return Err(FieldError::Transform);
        }
        Ok(spacing)
    }

    pub(super) fn edges(self) -> impl Iterator<Item = V3> {
        self.kind
            .edges()
            .iter()
            .map(move |&(a, b)| sub(self.vertex(b), self.vertex(a)))
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        let tol = self.tolerance() + other.tolerance();
        let separated = |a: Self, b: Self| {
            a.planes()
                .any(|(p, n, _)| b.points().all(|v| dot(sub(v, p), n) >= -tol))
        };
        if separated(self, other) || separated(other, self) {
            return false;
        }
        // Face separation alone misses skew, disjoint edges.
        let origin = self.vertex(0);
        !self.edges().any(|u| {
            other.edges().any(|v| {
                let n = cross(u, v);
                let len = length(n);
                if len <= f64::EPSILON * length(u) * length(v) {
                    return false;
                }
                let span = |s: Self| {
                    s.points()
                        .map(|p| dot(sub(p, origin), n))
                        .fold([f64::INFINITY, f64::NEG_INFINITY], |[lo, hi], t| {
                            [lo.min(t), hi.max(t)]
                        })
                };
                let ([a, b], [c, d]) = (span(self), span(other));
                b <= c + tol * len || d <= a + tol * len
            })
        })
    }

    fn relative(self, q: V3) -> V3 {
        let origin = self.vertex(0);
        self.points()
            .zip(self.kind.weights(q))
            .fold([0.; 3], |sum, (v, w)| add(sum, scaled(sub(v, origin), w)))
    }

    fn jacobian(self, q: V3) -> [V3; 3] {
        // Each shape function is affine in any one axis held apart.
        [0, 1, 2].map(|axis| {
            let mut edge = q;
            edge[axis] = 0.;
            let lo = self.relative(edge);
            edge[axis] = 1.;
            sub(self.relative(edge), lo)
        })
    }

    pub(super) fn reference(self, p: V3) -> Option<V3> {
        let tol = self.tolerance();
        if self
            .planes()
            .any(|(origin, n, _)| dot(sub(p, origin), n) > tol)
        {
            return None;
        }
        let target = sub(p, self.vertex(0));
        let mut q = match self.kind {
            Connectivity::Tet(_) => [0.25; 3],
            Connectivity::Wedge(_) => [1. / 3., 1. / 3., 0.5],
            Connectivity::Hex(_) => [0.5; 3],
        };
        for _ in 0..20 {
            let residual = sub(target, self.relative(q));
            if length(residual) <= tol {
                let weights = self.kind.weights(q);
                if weights
                    .into_iter()
                    .all(|w| (-1e-9..=1. + 1e-9).contains(&w))
                {
                    return Some(q);
                }
                return None;
            }
            let [x, y, z] = self.jacobian(q);
            let det = dot(x, cross(y, z));
            if !(det > 0. && det.is_finite()) {
                return None;
            }
            let delta = [cross(y, z), cross(z, x), cross(x, y)].map(|v| dot(residual, v) / det);
            q = add(q, delta);
        }
        None
    }
}

fn bernstein([lo, mid, hi]: V3) -> V3 {
    [lo, 2. * mid - lo.midpoint(hi), hi]
}
