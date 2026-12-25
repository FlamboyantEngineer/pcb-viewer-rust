//! Magnetic fields of currents that flow in free space, in mT for amperes and millimetres.

use std::f64::consts::{PI, TAU};

use ecad_field::V3;
use ecad_field::geometry::{add, cross, dot, length, scaled, sub};

/// The magnetic constant in mT mm / A.
pub const MU_0: f64 = 0.4 * PI;

/// The field of a current along a chain of straight pieces, by the law of Biot and Savart. Each piece
/// has a closed form, so only the bends of a wire are rounded.
pub fn of_wire(path: &[V3], amperes: f64, p: V3) -> V3 {
    path.windows(2).fold([0.0; 3], |sum, ends| match ends {
        &[a, b] => {
            let (a, b) = (sub(p, a), sub(p, b));
            let (la, lb) = (length(a), length(b));
            let below = la * lb * (la * lb + dot(a, b));
            if below <= 1e-12 {
                // On the wire itself.
                return sum;
            }
            let k = MU_0 * amperes / (2.0 * TAU) * (la + lb) / below;
            add(sum, scaled(cross(a, b), k))
        }
        _ => sum,
    })
}

/// The field at `[y, z]` of a current along x in a thin strip around the origin, `width` wide in y and
/// without an end. The result has no part along x.
pub fn of_strip(width: f64, amperes: f64, [y, z]: [f64; 2]) -> [f64; 2] {
    let a = width / 2.0;
    let k = MU_0 * amperes / width / TAU;
    // The angle at which the strip is seen, negative from below.
    let seen = f64::atan2(width * z, y * y + z * z - a * a);
    let [near, far] = [(y - a).powi(2) + z * z, (y + a).powi(2) + z * z].map(|v| v.max(1e-12));
    [-k * seen, k / 2.0 * (far / near).ln()]
}

/// A bar magnet along z around the origin, magnetised evenly. Its field is that of a current around its
/// side.
#[derive(Debug, Clone, Copy)]
pub struct Bar {
    /// Millimetres.
    pub radius: f64,
    /// Half its length in millimetres.
    pub half: f64,
    /// What the field would be in a bar without ends, mT.
    pub remanence: f64,
}

/// The complete elliptic integral `cel(k, p, c, s)` of Bulirsch for `k` and `p` above 0.
fn cel(k: f64, p: f64, c: f64, s: f64) -> f64 {
    let (mut k, mut p, mut c) = (k.abs(), p.sqrt(), c);
    let mut s = s / p;
    let mut f = c;
    c += s / p;
    let mut g = k / p;
    s = 2.0 * (s + f * g);
    p += g;
    g = 1.0;
    let mut em = 1.0 + k;
    let mut kk = k;
    for _ in 0..40 {
        if (g - k).abs() <= g * 1e-10 {
            break;
        }
        k = 2.0 * kk.sqrt();
        kk = k * em;
        f = c;
        c += s / p;
        g = kk / p;
        s = 2.0 * (s + f * g);
        p += g;
        g = em;
        em += k;
    }
    PI / 2.0 * (s + c * em) / (em * (em + p))
}

impl Bar {
    /// The field at a point, by the closed form of Derby and Olbert (American Journal of Physics 78,
    /// 229, 2010).
    pub fn at(&self, [x, y, z]: V3) -> V3 {
        let a = self.radius;
        let mut rho = x.hypot(y);
        if (rho - a).abs() < 1e-9 {
            // The wall itself, where the field jumps.
            rho = a + 1e-9;
        }
        let gamma = (a - rho) / (a + rho);
        let end = |z: f64| {
            let far = (z * z + (rho + a).powi(2)).sqrt();
            let k = ((z * z + (a - rho).powi(2)).sqrt() / far).max(1e-12);
            let radial = a / far * cel(k, 1.0, 1.0, -1.0);
            (radial, z / far * cel(k, gamma * gamma, 1.0, gamma))
        };
        let (upper, lower) = (end(z + self.half), end(z - self.half));
        let k = self.remanence / PI;
        let out = k * (upper.0 - lower.0);
        let up = k * a / (a + rho) * (upper.1 - lower.1);
        let [cos, sin] = if x.hypot(y) > 0.0 {
            [x, y].map(|v| v / x.hypot(y))
        } else {
            [0.0; 2]
        };
        [out * cos, out * sin, up]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(radius: f64, z: f64) -> Vec<V3> {
        (0..=720)
            .map(|i| {
                let (sin, cos) = (f64::from(i) * TAU / 720.0).sin_cos();
                [radius * cos, radius * sin, z]
            })
            .collect()
    }

    #[test]
    fn a_ring_and_a_straight_wire_have_the_fields_of_the_textbook() {
        let ring = ring(5.0, 0.0);
        for z in [0.0_f64, 2.0, -9.0] {
            let want = MU_0 * 25.0 / (2.0 * (25.0 + z * z).powf(1.5));
            let got = of_wire(&ring, 1.0, [0.0, 0.0, z]);
            assert!((got[2] - want).abs() < 1e-4 * want, "{got:?} {want}");
            assert!(got[0].hypot(got[1]) < 1e-9);
        }
        let long = [[-1e5, 0.0, 0.0], [1e5, 0.0, 0.0]];
        // 1 A has 0.2 mT at 1 mm, and turns around +x by the right hand.
        let got = of_wire(&long, 1.0, [3.0, 1.0, 0.0]);
        assert!((got[2] - 0.2).abs() < 1e-6 && got[1].abs() < 1e-9);
    }

    #[test]
    fn a_strip_is_a_wire_from_far_and_a_sheet_from_near() {
        let far = of_strip(1.0, 1.0, [0.0, 100.0]);
        assert!((far[0] + 0.002).abs() < 1e-6);
        let near = of_strip(1.0, 1.0, [0.0, 1e-6]);
        assert!((near[0] + MU_0 / 2.0).abs() < 1e-4, "{near:?}");
        // As many thin wires side by side.
        let p = [0.9, 0.4];
        let sum = (0..4000).fold([0.0; 2], |sum, i| {
            let y = p[0] + 0.5 - (f64::from(i) + 0.5) / 4000.0;
            let k = 0.2 / 4000.0 / (y * y + p[1] * p[1]);
            [sum[0] - k * p[1], sum[1] + k * y]
        });
        let got = of_strip(1.0, 1.0, p);
        assert!((0..2).all(|k| (got[k] - sum[k]).abs() < 1e-6));
    }

    #[test]
    fn a_bar_is_a_stack_of_rings() {
        let bar = Bar {
            radius: 2.0,
            half: 4.0,
            remanence: MU_0 * 200.0 / 8.0,
        };
        for p in [
            [0.0; 3],
            [1.1, 0.4, 3.0],
            [3.0, -2.0, 4.5],
            [0.5, 0.0, -7.0],
        ] {
            let stack = (0..200).map(|i| ring(2.0, -4.0 + (f64::from(i) + 0.5) * 0.04));
            let want = stack.fold([0.0; 3], |sum, r| add(sum, of_wire(&r, 1.0, p)));
            let got = bar.at(p);
            assert!(
                length(sub(got, want)) < 1e-3 * length(want),
                "{got:?} {want:?}"
            );
        }
    }
}
