//! Electric fields between conductors, from the charge on them. The charge is found so that each
//! conductor has its voltage all over (the method of moments). Volts, millimetres and picocoulombs.

use std::f64::consts::{PI, TAU};

use ecad_field::V3;

/// The electric constant in pC / (V mm), which is pF / mm.
pub const EPSILON_0: f64 = 8.854_187_8e-3;

/// Solves a full set of linear equations, given as rows with the right side last, by elimination.
/// `None` when they do not have one answer.
fn solve(mut rows: Vec<Vec<f64>>) -> Option<Vec<f64>> {
    let n = rows.len();
    for k in 0..n {
        let size = |row: &Vec<f64>| row.get(k).map_or(0.0, |v| v.abs());
        let best = (k..n).max_by(|a, b| size(&rows[*a]).total_cmp(&size(&rows[*b])))?;
        rows.swap(k, best);
        let (done, below) = rows.split_at_mut(k + 1);
        let top = done.last()?;
        if size(top) < 1e-300 {
            return None;
        }
        for row in below {
            let f = row[k] / top[k];
            for (v, t) in row.iter_mut().zip(top).skip(k) {
                *v -= f * t;
            }
        }
    }
    let mut found = vec![0.0; n];
    for k in (0..n).rev() {
        let row = &rows[k];
        let known: f64 = (k + 1..n).map(|j| row[j] * found[j]).sum();
        found[k] = (row[n] - known) / row[k];
    }
    Some(found)
}

/// `count` + 1 places from `from` to `to`, closer to each other at both ends, where charge gathers.
fn crowded(from: f64, to: f64, count: usize) -> Vec<f64> {
    let at = |i: usize| (1.0 - (PI * i as f64 / count as f64).cos()) / 2.0;
    (0..=count).map(|i| from + (to - from) * at(i)).collect()
}

/// Two square plates of no thickness, one over the other, around the origin. The upper one has half
/// the voltage and the lower one the other half, negative.
#[derive(Debug, Clone)]
pub struct Plates {
    /// From plate to plate, millimetres.
    gap: f64,
    volts: f64,
    /// The lines between the pieces of a plate.
    cuts: Vec<f64>,
    /// How the charge density changes at each crossing of these lines, row by row: with it, the field
    /// is one term for each crossing.
    steps: Vec<f64>,
    /// On the upper plate, pC.
    charge: f64,
}

/// `ln(v + r)`, also where `v` is about `-r`. `rest` is `r² - v²`.
fn ln_sum(v: f64, r: f64, rest: f64) -> f64 {
    if v > 0.0 {
        (v + r).ln()
    } else {
        (rest.max(1e-18) / (r - v)).ln()
    }
}

/// The potential at `[x, y, z]` from a corner of an evenly charged rectangle, times `4 π ε₀ / σ`.
fn corner([x, y, z]: V3) -> f64 {
    let r = (x * x + y * y + z * z).sqrt();
    let angle = if z == 0.0 {
        0.0
    } else {
        z.abs() * f64::atan2(x * y, z.abs() * r)
    };
    let part = |a: f64, b: f64| {
        if a == 0.0 {
            0.0
        } else {
            a * ln_sum(b, r, a * a + z * z)
        }
    };
    part(x, y) + part(y, x) - angle
}

impl Plates {
    /// Pieces along a side. Even, for the symmetry.
    const PIECES: usize = 10;

    /// `None` for sizes that make no capacitor.
    pub fn new(side: f64, gap: f64, volts: f64) -> Option<Self> {
        let n = Self::PIECES;
        let half = n / 2;
        let cuts = crowded(-side / 2.0, side / 2.0, n);
        let middle = |i: usize| f64::midpoint(cuts[i], cuts[i + 1]);
        let from = |i: usize, j: usize, p: V3| {
            let at = |a: usize, b: usize| corner([p[0] - cuts[a], p[1] - cuts[b], p[2]]);
            at(i, j) - at(i + 1, j) - at(i, j + 1) + at(i + 1, j + 1)
        };
        // One quarter of the upper plate tells of the rest.
        let rows = (0..half * half).map(|row| {
            let p = [middle(row / half), middle(row % half)];
            let mut line: Vec<f64> = (0..half * half)
                .map(|k| {
                    let (i, j) = (k / half, k % half);
                    let mirrored = [
                        (i, j),
                        (n - 1 - i, j),
                        (i, n - 1 - j),
                        (n - 1 - i, n - 1 - j),
                    ];
                    let both =
                        |(i, j)| from(i, j, [p[0], p[1], 0.0]) - from(i, j, [p[0], p[1], gap]);
                    mirrored.into_iter().map(both).sum()
                })
                .collect();
            line.push(4.0 * PI * EPSILON_0 * volts / 2.0);
            line
        });
        let quarter = solve(rows.collect())?;
        let density = |i: usize, j: usize| {
            let folded = |k: usize| k.min(n - 1 - k);
            quarter[folded(i) * half + folded(j)]
        };
        let mut steps = vec![0.0; (n + 1) * (n + 1)];
        let mut charge = 0.0;
        for i in 0..n {
            for j in 0..n {
                let s = density(i, j);
                charge += s * (cuts[i + 1] - cuts[i]) * (cuts[j + 1] - cuts[j]);
                for (a, b, sign) in [
                    (i, j, 1.0),
                    (i + 1, j, -1.0),
                    (i, j + 1, -1.0),
                    (i + 1, j + 1, 1.0),
                ] {
                    steps[a * (n + 1) + b] += sign * s;
                }
            }
        }
        Some(Self {
            gap,
            volts,
            cuts,
            steps,
            charge,
        })
    }

    /// The field in V/mm.
    pub fn at(&self, [x, y, z]: V3) -> V3 {
        let k = 1.0 / (4.0 * PI * EPSILON_0);
        let mut sum = [0.0; 3];
        for (sign, z) in [(k, z - self.gap / 2.0), (-k, z + self.gap / 2.0)] {
            for (a, row) in self.cuts.iter().zip(self.steps.chunks(self.cuts.len())) {
                let u = x - a;
                for (b, step) in self.cuts.iter().zip(row) {
                    let v = y - b;
                    let r = (u * u + v * v + z * z).sqrt();
                    let q = sign * step;
                    sum[0] -= q * ln_sum(v, r, u * u + z * z);
                    sum[1] -= q * ln_sum(u, r, v * v + z * z);
                    sum[2] += q * z.signum() * f64::atan2(u * v, z.abs() * r);
                }
            }
        }
        sum
    }

    /// The capacitance in pF.
    pub fn capacitance(&self) -> f64 {
        self.charge / self.volts
    }
}

/// A straight piece of a cross-section with an even charge.
#[derive(Debug, Clone, Copy)]
struct Piece {
    from: [f64; 2],
    along: [f64; 2],
    length: f64,
}

impl Piece {
    fn new(from: [f64; 2], to: [f64; 2]) -> Self {
        let d = [to[0] - from[0], to[1] - from[1]];
        let length = d[0].hypot(d[1]);
        Self {
            from,
            along: d.map(|v| v / length),
            length,
        }
    }

    fn middle(&self) -> [f64; 2] {
        [0, 1].map(|k| self.from[k] + self.along[k] * self.length / 2.0)
    }

    /// To the right of the way it runs.
    fn normal(&self) -> [f64; 2] {
        [self.along[1], -self.along[0]]
    }

    /// The place of a point along the piece and to the right of it.
    fn local(&self, p: [f64; 2]) -> [f64; 2] {
        let d = [p[0] - self.from[0], p[1] - self.from[1]];
        let n = self.normal();
        [
            d[0] * self.along[0] + d[1] * self.along[1],
            d[0] * n[0] + d[1] * n[1],
        ]
    }

    /// The potential for a density of 1, times `2 π ε₀`.
    fn potential(&self, p: [f64; 2]) -> f64 {
        let [t, n] = self.local(p);
        let end = |s: f64| {
            let r = s.hypot(n);
            let ln = if r > 0.0 { s * r.ln() } else { 0.0 };
            ln - s + n.abs() * f64::atan2(s, n.abs())
        };
        end(t - self.length) - end(t)
    }

    /// The field for a density of 1, times `2 π ε₀`.
    fn field(&self, p: [f64; 2]) -> [f64; 2] {
        let [t, n] = self.local(p);
        let (a, b) = (t, t - self.length);
        let far = ((a * a + n * n).max(1e-18) / (b * b + n * n).max(1e-18)).ln() / 2.0;
        // The angle at which the piece is seen, 0 in line with it.
        let seen = f64::atan2(self.length * n, a * b + n * n);
        let seen = if n == 0.0 { 0.0 } else { seen };
        let across = self.normal();
        [0, 1].map(|k| self.along[k] * far + across[k] * seen)
    }
}

/// The size of [`Traces`] in cross-section, millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Section {
    /// Of a trace.
    pub width: f64,
    /// Of a trace.
    pub thickness: f64,
    /// From trace to trace.
    pub gap: f64,
    /// Width and thickness of the board.
    pub board: [f64; 2],
    /// The permittivity of the board against that of air.
    pub permittivity: f64,
}

/// Two long traces beside each other on a board: y goes across them, z up, and the face of the board
/// is at 0. The one at y > 0 has half the voltage, the other one the other half, negative. The board
/// is polarised, which counts as charge on its faces.
#[derive(Debug, Clone)]
pub struct Traces {
    /// Its size.
    pub section: Section,
    volts: f64,
    /// The half at y > 0 with the charge density of each piece. The other half is its mirror image
    /// with the charge reversed.
    pieces: Vec<(Piece, f64)>,
    /// Free charge on a trace for each millimetre, pC.
    charge: f64,
}

/// What a piece of [`Traces`] lies between.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Lies {
    /// On a trace, in a material of this permittivity.
    Conductor(f64),
    /// Between the board and the air, the air to the right.
    Face,
}

fn mirrored([y, z]: [f64; 2]) -> [f64; 2] {
    [-y, z]
}

impl Traces {
    /// `None` for sizes that make no capacitor.
    pub fn new(section: Section, volts: f64) -> Option<Self> {
        let Section {
            width,
            thickness,
            gap,
            board,
            permittivity,
        } = section;
        let (near, far, edge) = (gap / 2.0, gap / 2.0 + width, board[0] / 2.0);
        let mut pieces = Vec::new();
        let mut run = |a: [f64; 2], b: [f64; 2], count: usize, lies: Lies| {
            let cuts = crowded(0.0, 1.0, count);
            let at = |t: f64| [0, 1].map(|k| a[k] + (b[k] - a[k]) * t);
            let ends = cuts.iter().zip(cuts.iter().skip(1));
            pieces.extend(ends.map(|(s, t)| (Piece::new(at(*s), at(*t)), lies)));
        };
        let air = Lies::Conductor(1.0);
        run([near, thickness], [far, thickness], 14, air);
        run([far, thickness], [far, 0.0], 5, air);
        run([near, 0.0], [near, thickness], 5, air);
        run([far, 0.0], [near, 0.0], 14, Lies::Conductor(permittivity));
        // Seen along these, the board is on the left.
        run([edge, 0.0], [far, 0.0], 30, Lies::Face);
        run([near, 0.0], [-near, 0.0], 16, Lies::Face);
        run([edge, -board[1]], [edge, 0.0], 8, Lies::Face);
        run([-edge, -board[1]], [edge, -board[1]], 36, Lies::Face);
        // The faces that reach over the middle were cut on both sides of it.
        pieces.retain(|(p, _)| p.middle()[0] > 0.0);

        let contrast = (permittivity + 1.0) / (permittivity - 1.0).max(1e-9);
        let rows = pieces.iter().enumerate().map(|(i, (at, lies))| {
            let p = at.middle();
            let n = at.normal();
            let mut row: Vec<f64> = (pieces.iter().enumerate())
                .map(|(j, (from, _))| match lies {
                    Lies::Conductor(_) => from.potential(p) - from.potential(mirrored(p)),
                    Lies::Face => {
                        let here = if i == j { [0.0; 2] } else { from.field(p) };
                        let there = mirrored(from.field(mirrored(p)));
                        let through = |e: [f64; 2]| e[0] * n[0] + e[1] * n[1];
                        let own = if i == j { PI * contrast } else { 0.0 };
                        own - through(here) + through(there)
                    }
                })
                .collect();
            row.push(match lies {
                Lies::Conductor(_) => TAU * EPSILON_0 * volts / 2.0,
                Lies::Face => 0.0,
            });
            row
        });
        let found = solve(rows.collect())?;
        let charge = (pieces.iter().zip(&found))
            .map(|((piece, lies), density)| match lies {
                Lies::Conductor(permittivity) => permittivity * density * piece.length,
                Lies::Face => 0.0,
            })
            .sum();
        let pieces = pieces.iter().zip(found).map(|((p, _), s)| (*p, s));
        Some(Self {
            section,
            volts,
            pieces: pieces.collect(),
            charge,
        })
    }

    /// The field at `[y, z]` in V/mm.
    pub fn at(&self, p: [f64; 2]) -> [f64; 2] {
        let mut sum = [0.0; 2];
        for (piece, density) in &self.pieces {
            let (here, there) = (piece.field(p), mirrored(piece.field(mirrored(p))));
            for k in 0..2 {
                sum[k] += density * (here[k] - there[k]);
            }
        }
        sum.map(|v| v / (TAU * EPSILON_0))
    }

    /// Whether a point is in a trace, where there is no field.
    pub fn is_metal(&self, [y, z]: [f64; 2]) -> bool {
        let s = &self.section;
        let across = y.abs() - s.gap / 2.0;
        (0.0..s.width).contains(&across) && (0.0..s.thickness).contains(&z)
    }

    /// The capacitance of each millimetre in pF.
    pub fn capacitance(&self) -> f64 {
        self.charge / self.volts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_field_of_the_plates_is_that_of_their_potential() {
        let plates = Plates::new(12.0, 4.0, 100.0).unwrap();
        // Far closer to each other than wide, they are V/d apart.
        let near = Plates::new(12.0, 0.6, 100.0).unwrap();
        let e = near.at([0.0; 3]);
        assert!((e[2] + 100.0 / 0.6).abs() < 1.0, "{e:?}");
        // From plate to plate the field adds up to the voltage, also on a way outside.
        let sum = |way: &dyn Fn(f64) -> V3| -> f64 {
            let n = 4000;
            let at = |i: i32| way(f64::from(i) / f64::from(n));
            let pieces = (0..n).map(|i| {
                let (a, b) = (at(i), at(i + 1));
                let e = plates.at([0, 1, 2].map(|k| f64::midpoint(a[k], b[k])));
                (0..3).map(|k| e[k] * (b[k] - a[k])).sum::<f64>()
            });
            pieces.sum()
        };
        let straight = sum(&|t| [1.0, 0.5, 2.0 - 4.0 * t]);
        assert!((straight - 100.0).abs() < 1.0, "{straight}");
        let around = sum(&|t| {
            let (sin, cos) = (PI * t).sin_cos();
            [3.0 + 8.0 * sin, 0.4, 2.0 * cos + 1e-3 * cos.signum()]
        });
        assert!((around - 100.0).abs() < 3.0, "{around}");
    }

    #[test]
    fn two_plates_far_apart_have_half_the_capacitance_of_a_square_alone() {
        // 0.3667 times 4 π ε₀ for a side of 1, as published for the unit square.
        let far = Plates::new(1.0, 1e4, 1.0).unwrap();
        let alone = 0.3667 * 4.0 * PI * EPSILON_0;
        let got = far.capacitance() * 2.0;
        assert!((got / alone - 1.0).abs() < 0.01, "{got} {alone}");
        // Close together the edges add little to the area over the distance.
        let near = Plates::new(12.0, 0.3, 1.0).unwrap();
        let ideal = EPSILON_0 * 144.0 / 0.3;
        let more = near.capacitance() / ideal;
        assert!((1.0..1.12).contains(&more), "{more}");
    }

    /// The complete elliptic integral of the first kind.
    fn elliptic(k: f64) -> f64 {
        let (mut a, mut b) = (1.0, (1.0 - k * k).sqrt());
        for _ in 0..40 {
            (a, b) = (f64::midpoint(a, b), (a * b).sqrt());
        }
        PI / (2.0 * a)
    }

    fn strips(permittivity: f64) -> Section {
        Section {
            width: 1.0,
            thickness: 1e-5,
            gap: 1.0,
            board: [40.0, 20.0],
            permittivity,
        }
    }

    #[test]
    fn flat_strips_have_the_capacitance_of_the_conformal_map() {
        let k: f64 = 0.5 / 1.5;
        let want = EPSILON_0 * elliptic((1.0 - k * k).sqrt()) / elliptic(k);
        let air = Traces::new(strips(1.0), 1.0).unwrap().capacitance();
        assert!((air / want - 1.0).abs() < 0.01, "{air} {want}");
        // On a thick board half the field is in it.
        let on_board = Traces::new(strips(4.4), 1.0).unwrap().capacitance();
        assert!((on_board / air - 2.7).abs() < 0.05, "{}", on_board / air);
    }

    #[test]
    fn the_field_of_the_traces_adds_up_and_breaks_at_the_board() {
        let section = Section {
            thickness: 0.1,
            board: [24.0, 1.6],
            ..strips(4.4)
        };
        let traces = Traces::new(section, 5.0).unwrap();
        for z in [0.05, 1.0, -0.7] {
            // From inside one trace, up or down, over and back into the other.
            let n = 6000;
            let corners = [[1.0, 0.05], [1.0, z], [-1.0, z], [-1.0, 0.05]];
            let mut sum = 0.0;
            for w in corners.windows(2) {
                for i in 0..n {
                    let t = (f64::from(i) + 0.5) / f64::from(n);
                    let p = [0, 1].map(|k| w[0][k] + (w[1][k] - w[0][k]) * t);
                    let e = if traces.is_metal(p) {
                        [0.0; 2]
                    } else {
                        traces.at(p)
                    };
                    sum += (0..2).map(|k| e[k] * (w[1][k] - w[0][k])).sum::<f64>() / f64::from(n);
                }
            }
            assert!((sum - 5.0).abs() < 0.1, "at {z}: {sum}");
        }
        let (above, below) = (traces.at([3.0, 1e-4]), traces.at([3.0, -1e-4]));
        assert!(
            (above[1] / below[1] - 4.4).abs() < 0.1,
            "{above:?} {below:?}"
        );
        assert!((above[0] - below[0]).abs() < 0.02 * above[0].abs());
    }
}
