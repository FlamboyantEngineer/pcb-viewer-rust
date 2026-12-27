//! How much of two bodies is in the same place.

use crate::math::{Mat4, add, cross, dot, length, lerp, scaled, sub};
use crate::nearest::{Box3, around, moved, normal_of};

use super::V3;
use super::patch::Placed;

/// Columns across the longer side of the box looked at.
const COLUMNS: usize = 96;
/// A part of a column no longer than this is the rounding of two faces in one plane, millimetres.
const NOISE: f64 = 1e-9;
/// Places from which the thickest part of an overlap is looked for.
const STARTS: usize = 8;

/// Material that two bodies both claim.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct Overlap {
    /// Diameter of the largest ball found in both bodies, millimetres: how thick the overlap is.
    /// There may be a thicker place, not a thinner result.
    pub thickness: f64,
    /// The middle of that ball.
    pub at: V3,
    /// The volume in both bodies. `None` when it is too thin for the grid.
    pub volume: Option<OverlapVolume>,
    /// Where the two surfaces cross, in pieces. Empty when one body lies wholly within the
    /// material of the other or the surfaces only lie on each other.
    pub crossing: Vec<[V3; 2]>,
}

/// A volume measured along three directions.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "camelCase")
)]
pub struct OverlapVolume {
    /// The mean of the three, each by how many of its columns met the overlap, mm³.
    pub value: f64,
    /// Half the difference between the largest and the smallest, mm³. It tells how well the grid
    /// resolves the shape, and is no bound.
    pub spread: f64,
}

/// How deep two triangles go through each other, and the line in which they cross.
///
/// The depth is the smallest of how far each reaches to either side of the other's plane and of the
/// length of the line. Faces that touch reach through by the rounding of their corners only.
pub(super) fn crossing(s: [V3; 3], t: [V3; 3]) -> Option<(f64, [V3; 2])> {
    let plane = |t: [V3; 3]| normal_of(&t).map(|n| (scaled(n, 1.0 / length(n)), t[0]));
    let (of_s, of_t) = (plane(s)?, plane(t)?);
    let cut = |corners: [V3; 3], (n, at): (V3, V3)| {
        let heights = corners.map(|p| dot(n, sub(p, at)));
        let high = heights.iter().copied().fold(0.0, f64::max);
        let low = -heights.iter().copied().fold(0.0, f64::min);
        if high <= 0.0 || low <= 0.0 {
            return None;
        }
        let mut ends = Vec::with_capacity(4);
        for i in 0..3 {
            let k = (i + 1) % 3;
            let (h, g) = (heights[i], heights[k]);
            if (h <= 0.0) != (g <= 0.0) {
                ends.push(lerp(corners[i], corners[k], h / (h - g)));
            }
        }
        let &[p, q] = ends.as_slice() else {
            return None;
        };
        Some((high.min(low), [p, q]))
    };
    let (depth_s, [p, q]) = cut(s, of_t)?;
    let (depth_t, [u, v]) = cut(t, of_s)?;
    let dir = cross(of_s.0, of_t.0);
    let l = length(dir);
    if l < 1e-9 {
        return None;
    }
    let dir = scaled(dir, 1.0 / l);
    let along = |x: V3| dot(dir, sub(x, p));
    let order = |x: V3, y: V3| if along(x) <= along(y) { [x, y] } else { [y, x] };
    let ([p, q], [u, v]) = (order(p, q), order(u, v));
    let from = if along(p) >= along(u) { p } else { u };
    let to = if along(q) <= along(v) { q } else { v };
    let shared = along(to) - along(from);
    (shared > 0.0).then(|| (depth_s.min(depth_t).min(shared), [from, to]))
}

/// Heights at which a column passes a body, each with 1 going in and -1 going out.
type Heights = Vec<(f64, i32)>;

/// Reads the bodies on a grid of columns along `axis`.
struct Grid {
    axis: usize,
    low: [f64; 2],
    step: [f64; 2],
    count: [usize; 2],
}

/// Twice the area to the left of an edge, the same number whichever way the edge is given but for
/// its sign, so that neighbours never both take a column nor both leave it.
fn side(p: [f64; 2], q: [f64; 2], at: [f64; 2]) -> f64 {
    let (from, to, sign) = if (p[0], p[1]) < (q[0], q[1]) {
        (p, q, 1.0)
    } else {
        (q, p, -1.0)
    };
    sign * ((to[0] - from[0]) * (at[1] - from[1]) - (to[1] - from[1]) * (at[0] - from[0]))
}

/// Whether a column exactly on this edge belongs to the triangle on its left.
#[expect(
    clippy::float_cmp,
    reason = "an edge along the first axis has the same number at both ends"
)]
fn takes(p: [f64; 2], q: [f64; 2]) -> bool {
    q[1] < p[1] || (q[1] == p[1] && q[0] > p[0])
}

impl Grid {
    fn new((low, high): (V3, V3), axis: usize) -> Self {
        let across = [(axis + 1) % 3, (axis + 2) % 3];
        let size = across.map(|i| (high[i] - low[i]).max(1e-12));
        let step = size[0].max(size[1]) / COLUMNS as f64;
        let count = size.map(|s| ((s / step).ceil() as usize).clamp(8, COLUMNS));
        Self {
            axis,
            low: across.map(|i| low[i]),
            step: [0, 1].map(|i| size[i] / count[i] as f64),
            count,
        }
    }

    fn center(&self, column: [usize; 2]) -> [f64; 2] {
        [0, 1].map(|i| self.low[i] + (column[i] as f64 + 0.5) * self.step[i])
    }

    /// The columns of row `x` that a triangle can cover, from the first to the one after the last.
    /// `None` when no edge of it crosses the row.
    fn cut(&self, corners: [[f64; 2]; 3], x: usize) -> Option<(usize, usize)> {
        let row = self.center([x, 0])[0];
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for i in 0..3 {
            let (p, q) = (corners[i], corners[(i + 1) % 3]);
            if p[0].min(q[0]) > row || p[0].max(q[0]) < row {
                continue;
            }
            let way = q[0] - p[0];
            // An edge along the row is in it with both ends, which the other two edges have too.
            if way != 0.0 {
                let at = p[1] + (q[1] - p[1]) * ((row - p[0]) / way);
                low = low.min(at);
                high = high.max(at);
            }
        }
        // One column wider than it has to be, for the rounding of the crossing.
        let column = |v: f64| (v - self.low[1]) / self.step[1] - 0.5;
        (low <= high).then(|| {
            let from = (column(low).ceil() - 1.0).max(0.0) as usize;
            (from, (column(high).floor() + 2.0).max(0.0) as usize)
        })
    }

    fn read(&self, body: Placed<'_>) -> Vec<Heights> {
        let across = [(self.axis + 1) % 3, (self.axis + 2) % 3];
        let mut columns = vec![Heights::new(); self.count[0] * self.count[1]];
        // Only what lies over or under the grid; the heights of all of it are needed to tell inside
        // from outside.
        let high = [0, 1].map(|i| self.low[i] + self.step[i] * self.count[i] as f64);
        let mut over = Vec::new();
        body.geometry.search(
            |around| {
                let (from, to) = moved(around, body.pose);
                (0..2).all(|i| from[across[i]] <= high[i] && to[across[i]] >= self.low[i])
            },
            |t| over.push(t),
        );
        for t in over {
            let corners = body.triangle(t);
            let normal = body.normal(t);
            if normal[self.axis] == 0.0 {
                continue;
            }
            let mut flat = corners.map(|p| across.map(|i| p[i]));
            let whole = side(flat[0], flat[1], flat[2]);
            if whole == 0.0 {
                continue;
            }
            if whole < 0.0 {
                flat.swap(1, 2);
            }
            let range = |i: usize| {
                let values = flat.map(|p| (p[i] - self.low[i]) / self.step[i] - 0.5);
                let from = values.iter().copied().fold(f64::INFINITY, f64::min);
                let to = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let from = from.ceil().max(0.0) as usize;
                let to = (to.floor() + 1.0).clamp(0.0, self.count[i] as f64) as usize;
                from..to
            };
            let sign = if normal[self.axis] > 0.0 { -1 } else { 1 };
            let all = range(1);
            for x in range(0) {
                // Of a long and thin triangle this takes a few columns out of a large box.
                let (from, to) = self.cut(flat, x).unwrap_or((all.start, all.end));
                for y in all.start.max(from)..all.end.min(to) {
                    let at = self.center([x, y]);
                    let is_in = (0..3).all(|i| {
                        let (p, q) = (flat[i], flat[(i + 1) % 3]);
                        let s = side(p, q, at);
                        s > 0.0 || (s == 0.0 && takes(p, q))
                    });
                    if is_in {
                        // The plane of the triangle at this column.
                        let off: f64 = (0..2)
                            .map(|i| normal[across[i]] * (at[i] - corners[0][across[i]]))
                            .sum();
                        let height = corners[0][self.axis] - off / normal[self.axis];
                        columns[x * self.count[1] + y].push((height, sign));
                    }
                }
            }
        }
        for heights in &mut columns {
            heights.sort_by(|p, q| p.0.total_cmp(&q.0).then(q.1.cmp(&p.1)));
        }
        columns
    }
}

/// The parts of a column in the material. `None` when what goes in does not come out.
fn inside(heights: &Heights) -> Option<Vec<[f64; 2]>> {
    let (mut depth, mut from, mut parts) = (0, 0.0, Vec::new());
    for &(at, step) in heights {
        let before = depth;
        depth += step;
        if before <= 0 && depth > 0 {
            from = at;
        } else if before > 0 && depth <= 0 {
            parts.push([from, at]);
        }
    }
    (depth == 0).then_some(parts)
}

/// What one grid tells: the volume in both bodies, the box around it and places within.
struct Measured {
    volume: f64,
    bounds: (V3, V3),
    middles: Vec<(f64, V3)>,
}

fn measure(a: Placed<'_>, b: Placed<'_>, area: (V3, V3), axis: usize) -> Option<Measured> {
    let grid = Grid::new(area, axis);
    let (of_a, of_b) = (grid.read(a), grid.read(b));
    let across = [(axis + 1) % 3, (axis + 2) % 3];
    let (mut long, mut read, mut places) = (0.0, 0, Vec::new());
    let mut middles = Vec::new();
    for x in 0..grid.count[0] {
        for y in 0..grid.count[1] {
            let column = x * grid.count[1] + y;
            let (Some(in_a), Some(in_b)) = (inside(&of_a[column]), inside(&of_b[column])) else {
                continue;
            };
            read += 1;
            let at = grid.center([x, y]);
            let place = |height: f64| {
                let mut p = [0.0; 3];
                p[axis] = height;
                p[across[0]] = at[0];
                p[across[1]] = at[1];
                p
            };
            for s in &in_a {
                for t in &in_b {
                    let (from, to) = (s[0].max(t[0]), s[1].min(t[1]));
                    if to - from > NOISE {
                        long += to - from;
                        places.extend([place(from), place(to)]);
                        middles.push((to - from, place(f64::midpoint(from, to))));
                    }
                }
            }
        }
    }
    if read == 0 {
        return None;
    }
    // Columns that could not be read are taken to be like the others.
    let missing = (grid.count[0] * grid.count[1]) as f64 / f64::from(read);
    let (mut low, mut high) = around(places);
    for (k, i) in across.into_iter().enumerate() {
        low[i] = (low[i] - grid.step[k]).max(area.0[i]);
        high[i] = (high[i] + grid.step[k]).min(area.1[i]);
    }
    Some(Measured {
        volume: long * grid.step[0] * grid.step[1] * missing,
        bounds: (low, high),
        middles,
    })
}

/// Measures the overlap of two closed bodies that are known to overlap. `area` is the box both are
/// in, `part` one around something of the overlap where that is known, and `known` a place near it.
pub(super) fn overlap(
    a: Placed<'_>,
    b: Placed<'_>,
    area: (V3, V3),
    part: Option<Box3>,
    known: V3,
    crossing: Vec<[V3; 2]>,
) -> Overlap {
    let size_of = |(low, high): Box3| length(sub(high, low));
    // Looks again at the part of the box where there was something, for as long as it gets smaller.
    let shrunk = |whole: Box3| {
        let mut small: Option<Box3> = None;
        for _ in 0..3 {
            let area = small.unwrap_or(whole);
            // Columns far apart may meet one end of the overlap only, so what all of them met counts.
            let met: Vec<Box3> = (0..3)
                .filter_map(|axis| measure(a, b, area, axis))
                .filter(|found| found.volume > 0.0)
                .map(|found| found.bounds)
                .collect();
            if met.is_empty() {
                break;
            }
            let next = around(
                met.into_iter()
                    .chain(part)
                    .flat_map(|(low, high)| [low, high]),
            );
            small = Some(next);
            if size_of(next) > size_of(area) / 2.0 {
                break;
            }
        }
        small
    };
    let area = shrunk(area)
        .or_else(|| {
            // It lies between the columns, but near what is known of it.
            let (low, high) = part?;
            let wide = size_of((low, high)) / 2.0;
            let around: Box3 = (
                std::array::from_fn(|i| (low[i] - wide).max(area.0[i])),
                std::array::from_fn(|i| (high[i] + wide).min(area.1[i])),
            );
            Some(shrunk(around).unwrap_or(around))
        })
        .unwrap_or(area);
    let grids: Vec<Measured> = (0..3)
        .filter_map(|axis| measure(a, b, area, axis))
        .collect();
    let volumes = || grids.iter().map(|g| g.volume);
    // A thin sheet seen from its side lies between most columns, so each grid counts by how many met.
    let met: f64 = grids.iter().map(|g| g.middles.len() as f64).sum();
    let volume = (met > 0.0).then(|| OverlapVolume {
        value: (grids.iter().map(|g| g.volume * g.middles.len() as f64)).sum::<f64>() / met,
        spread: (volumes().fold(0.0, f64::max) - volumes().fold(f64::INFINITY, f64::min)) / 2.0,
    });

    // How far a place is from leaving either body; negative outside.
    let room = |p: V3| {
        if a.contains(p) && b.contains(p) {
            a.clearance(p).min(b.clearance(p))
        } else {
            f64::NEG_INFINITY
        }
    };
    let mut starts: Vec<(f64, V3)> = Vec::new();
    for mut grid in grids {
        grid.middles.sort_by(|p, q| q.0.total_cmp(&p.0));
        let step = (grid.middles.len() / STARTS).max(1);
        starts.extend(
            grid.middles
                .iter()
                .step_by(step)
                .map(|(_, p)| (room(*p), *p)),
        );
    }
    starts.push((room(known), known));
    starts.sort_by(|p, q| q.0.total_cmp(&p.0));
    starts.truncate(3);
    let size = size_of(area);
    let mut best = (0.0, starts.first().map_or(area.0, |s| s.1));
    for (mut radius, mut at) in starts {
        let mut step = size / 8.0;
        while step > size * 1e-4 {
            let around = (0..6).map(|k| {
                let mut p = at;
                p[k / 2] += if k % 2 == 0 { step } else { -step };
                (room(p), p)
            });
            match around.max_by(|p, q| p.0.total_cmp(&q.0)) {
                Some((better, p)) if better > radius => (radius, at) = (better, p),
                _ => step /= 2.0,
            }
        }
        if radius > best.0 {
            best = (radius, at);
        }
    }
    Overlap {
        thickness: best.0 * 2.0,
        at: best.1,
        volume,
        crossing,
    }
}

/// A place just inside the corner that two crossing faces make.
pub(super) fn within_corner([p, q]: [V3; 2], n: V3, m: V3, depth: f64) -> V3 {
    let inward = add(n, m);
    let l = length(inward).max(1e-9);
    add(lerp(p, q, 0.5), scaled(inward, -depth / l))
}

/// Whether a matrix only turns and moves.
pub(super) fn is_rigid(m: &Mat4) -> bool {
    let axis = |c: usize| [m[c * 4], m[c * 4 + 1], m[c * 4 + 2]];
    let (x, y, z) = (axis(0), axis(1), axis(2));
    let ones = [dot(x, x), dot(y, y), dot(z, z), dot(cross(x, y), z), m[15]];
    let zeros = [dot(x, y), dot(y, z), dot(z, x), m[3], m[7], m[11]];
    m.iter().all(|v| v.is_finite())
        && ones.iter().all(|v| (v - 1.0).abs() < 1e-6)
        && zeros.iter().all(|v| v.abs() < 1e-6)
}
