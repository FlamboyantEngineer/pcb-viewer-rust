//! Exact Euclidean distance transforms and connected regions on masks.

use std::collections::BTreeSet;

use crate::{Mask, NetMap};

/// For every pixel, the distance in pixels from its centre to the centre of the nearest
/// pixel of `mask` equal to `target` (0 there, infinite when none matches).
/// Felzenszwalb and Huttenlocher's linear-time algorithm.
pub(crate) fn distance_to(mask: &Mask, target: bool) -> Vec<f32> {
    const INF: f32 = 1e20;
    let (w, h) = (mask.width as usize, mask.height as usize);
    let mut d: Vec<f32> = mask
        .bits
        .iter()
        .map(|b| if *b == target { 0.0 } else { INF })
        .collect();
    let n = w.max(h);
    let mut f = vec![0.0f32; n];
    let mut out = vec![0.0f32; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0f32; n + 1];
    // Columns, then rows.
    for x in 0..w {
        for y in 0..h {
            f[y] = d[y * w + x];
        }
        dt1(&f[..h], &mut out[..h], &mut v, &mut z);
        for y in 0..h {
            d[y * w + x] = out[y];
        }
    }
    for y in 0..h {
        let row = &mut d[y * w..(y + 1) * w];
        f[..w].copy_from_slice(row);
        dt1(&f[..w], row, &mut v, &mut z);
        for s in row {
            *s = if *s >= INF / 2.0 {
                f32::INFINITY
            } else {
                s.sqrt()
            };
        }
    }
    d
}

/// One-dimensional squared distance transform of sampled function `f`.
fn dt1(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0usize;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..n {
        loop {
            let p = v[k];
            let s = ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * (q - p) as f32);
            if s <= z[k] && k > 0 {
                k -= 1;
                continue;
            }
            if s <= z[k] {
                // k == 0: replace the only parabola.
                v[0] = q;
                z[0] = f32::NEG_INFINITY;
                z[1] = f32::INFINITY;
                break;
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f32::INFINITY;
            break;
        }
    }
    k = 0;
    for (q, dq) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let p = v[k];
        let dx = q as f32 - p as f32;
        *dq = dx * dx + f[p];
    }
}

/// The regions of one net each on a [`NetMap`].
pub(crate) struct Regions {
    /// Per pixel: 0 without copper, else the region, from 1.
    pub labels: Vec<u32>,
    /// The id in the map of each region, region 1 first.
    pub ids: Vec<u32>,
    /// Pairs of regions of different nets that touch, each once.
    pub touching: BTreeSet<(u32, u32)>,
}

/// Labels the 8-connected regions of equal ids on `m`.
pub(crate) fn regions(m: &NetMap) -> Regions {
    let (w, h) = (m.width as usize, m.height as usize);
    let mut label = vec![0u32; w * h];
    let mut ids = Vec::new();
    let mut touching = BTreeSet::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        let id = m.ids[start];
        if id == 0 || label[start] != 0 {
            continue;
        }
        ids.push(id);
        let next = ids.len() as u32;
        label[start] = next;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            for dy in -1..=1i64 {
                for dx in -1..=1i64 {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if m.ids[j] == id {
                        if label[j] == 0 {
                            label[j] = next;
                            stack.push(j);
                        }
                    } else if label[j] != 0 {
                        // The other region was labelled first: each contact is seen here.
                        touching.insert((label[j], next));
                    }
                }
            }
        }
    }
    Regions {
        labels: label,
        ids,
        touching,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(w: u32, h: u32, set: &[(u32, u32)]) -> Mask {
        let mut bits = vec![false; (w * h) as usize];
        for (x, y) in set {
            bits[(y * w + x) as usize] = true;
        }
        Mask {
            width: w,
            height: h,
            bits,
        }
    }

    #[test]
    fn exact_distances() {
        let m = mask(7, 5, &[(1, 1), (6, 4)]);
        let d = distance_to(&m, true);
        assert!(d[7 + 1].abs() < 1e-6);
        assert!((d[4 * 7 + 4] - 2.0).abs() < 1e-6); // (4,4) to (6,4)
        assert!((d[4 * 7 + 1] - 3.0).abs() < 1e-6);
        assert!((d[0] - 2f32.sqrt()).abs() < 1e-6);
        assert!(
            distance_to(&mask(3, 3, &[]), true)
                .iter()
                .all(|v| v.is_infinite())
        );
        let complement = Mask {
            bits: m.bits.iter().map(|b| !b).collect(),
            ..m
        };
        assert_eq!(distance_to(&complement, false), d);
    }

    #[test]
    fn regions_split() {
        let m = NetMap {
            width: 7,
            height: 1,
            ids: vec![4, 4, 0, 4, 9, 4, 0],
        };
        let r = regions(&m);
        assert_eq!(r.labels, [1, 1, 0, 2, 3, 4, 0]);
        assert_eq!(r.ids, [4, 4, 9, 4]);
        assert_eq!(r.touching, BTreeSet::from([(2, 3), (3, 4)]));
    }
}
