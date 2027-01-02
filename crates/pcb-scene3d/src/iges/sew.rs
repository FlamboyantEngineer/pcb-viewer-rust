//! Joins faces that touch along their edges into shells.
//!
//! In most IGES files every face has curves of its own, and nothing says which faces are neighbours.
//! Ends of curves in one place become one vertex, a curve is cut where a vertex lies on it, and
//! two curves between the same vertices that run the same way become one edge. A shell in which every edge
//! has two faces is closed.

use std::collections::{BTreeMap, HashMap};

use ecad_model::sets::Sets;

use super::curve::Curve;
use super::entities::Face;
use super::{Vec3, distance};
use crate::jobs;

/// How far apart two points may be that become one vertex, millimetres. The narrowest that leaves the
/// fewest open edges is taken.
const REACH: [f64; 4] = [1e-4, 1e-3, 5e-3, WIDEST];
pub(super) const WIDEST: f64 = 0.02;
/// Curves between two vertices that one curve is compared with.
const MAX_BETWEEN: usize = 1000;
/// Sides of a face that is looked at for being narrower than the reach.
const MAX_SLIVER: usize = 32;

#[derive(Debug, Clone)]
pub(crate) struct Edge {
    pub curve: Curve,
    pub ends: [usize; 2],
}

#[derive(Debug, Default)]
pub(crate) struct Shell {
    pub vertices: Vec<Vec3>,
    pub edges: Vec<Edge>,
    pub faces: Vec<SewnFace>,
    pub is_closed: bool,
}

#[derive(Debug)]
pub(crate) struct SewnFace {
    /// Its place among the faces that were sewn.
    pub face: usize,
    /// Edges, and whether they are followed from their start.
    pub loops: Vec<Vec<(usize, bool)>>,
    /// Whether it looks the other way than its neighbours want.
    pub is_turned: bool,
}

/// A curve in a loop of a face.
struct Use {
    face: usize,
    looped: usize,
    curve: Curve,
    ends: [usize; 2],
    samples: Vec<(f64, Vec3)>,
}

/// Sews each group of faces, given by their places among `all`. The shells of a group are in the order of their first
/// faces.
pub(super) fn sew(all: &[Face], groups: &[Vec<usize>]) -> Vec<Vec<Shell>> {
    if let [faces] = groups
        && jobs::threads() > 1
    {
        // The narrowest reach does for most files, and the others have the same work to do.
        let first = attempt(all, faces, REACH[0]);
        if first.0 == 0 {
            return vec![first.1];
        }
        let wider = jobs::run(REACH.len() - 1, |i| attempt(all, faces, REACH[i + 1]));
        return vec![best(std::iter::once(first).chain(wider))];
    }
    jobs::run(groups.len(), |i| {
        best(REACH.iter().map(|reach| attempt(all, &groups[i], *reach)))
    })
}

/// The first of the attempts with the fewest open edges. On one thread we can stop at the first closed shell.
fn best(attempts: impl Iterator<Item = (usize, Vec<Shell>)>) -> Vec<Shell> {
    let mut best: Option<(usize, Vec<Shell>)> = None;
    for (open, shells) in attempts {
        if best.as_ref().is_none_or(|(least, _)| open < *least) {
            best = Some((open, shells));
        }
        if open == 0 {
            break;
        }
    }
    best.map(|(_, shells)| shells).unwrap_or_default()
}

/// Vertices by the cube of space they are in.
struct Vertices {
    reach: f64,
    all: Vec<Vec3>,
    cells: HashMap<[i64; 3], Vec<usize>>,
}

impl Vertices {
    fn cell(&self, p: Vec3) -> [i64; 3] {
        p.map(|v| (v / self.reach).floor() as i64)
    }

    fn place(&mut self, p: Vec3) -> usize {
        let [x, y, z] = self.cell(p);
        let mut found: Option<usize> = None;
        for i in 0..27 {
            let cell = [x + i % 3 - 1, y + i / 3 % 3 - 1, z + i / 9 - 1];
            for v in self.cells.get(&cell).into_iter().flatten() {
                let off = distance(self.all[*v], p);
                if off <= self.reach && found.is_none_or(|f| off < distance(self.all[f], p)) {
                    found = Some(*v);
                }
            }
        }
        found.unwrap_or_else(|| {
            self.all.push(p);
            let own = self.all.len() - 1;
            self.cells.entry([x, y, z]).or_default().push(own);
            own
        })
    }
}

/// Points sorted into boxes, to find those along a curve.
struct Boxes {
    size: f64,
    cells: HashMap<[i64; 3], Vec<usize>>,
}

impl Boxes {
    fn new(points: &[Vec3]) -> Self {
        let extent = |k: usize| {
            let of = points.iter().map(|p| p[k]);
            of.clone().fold(f64::NEG_INFINITY, f64::max) - of.fold(f64::INFINITY, f64::min)
        };
        let widest = (0..3).map(extent).fold(0.0, f64::max);
        let count = (points.len() as f64).cbrt().ceil().clamp(1.0, 128.0);
        let size = (widest / count).max(1e-3);
        let mut cells: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
        for (i, p) in points.iter().enumerate() {
            let cell = p.map(|v| (v / size).floor() as i64);
            cells.entry(cell).or_default().push(i);
        }
        Self { size, cells }
    }

    /// The points in the boxes that the way between the samples goes through or next to.
    fn along(&self, samples: &[(f64, Vec3)], margin: f64) -> Vec<usize> {
        let mut out = Vec::new();
        for w in samples.windows(2) {
            let (a, b) = (w[0].1, w[1].1);
            // Short enough steps that the box around each has few cells.
            let parts = (distance(a, b) / self.size).ceil().clamp(1.0, 512.0);
            // An arc bulges past its chord.
            let slack = margin + 0.25 * distance(a, b) / parts;
            for i in 0..parts as usize {
                let at = |t: f64| crate::math::lerp(a, b, t / parts);
                let (p, q) = (at(i as f64), at(i as f64 + 1.0));
                let low = |k: usize| ((p[k].min(q[k]) - slack) / self.size).floor() as i64;
                let high = |k: usize| ((p[k].max(q[k]) + slack) / self.size).floor() as i64;
                let (low, high) = ([0, 1, 2].map(low), [0, 1, 2].map(high));
                let boxes = (0..3).fold(1.0, |n, k| n * (high[k].abs_diff(low[k]) as f64 + 1.0));
                if boxes > self.cells.len() as f64 {
                    // Of few points in a small place all are looked at instead.
                    let near =
                        |cell: &[i64; 3]| (0..3).all(|k| (low[k]..=high[k]).contains(&cell[k]));
                    let near = self.cells.iter().filter(|(cell, _)| near(cell));
                    out.extend(near.flat_map(|(_, points)| points));
                    continue;
                }
                for x in low[0]..=high[0] {
                    for y in low[1]..=high[1] {
                        for z in low[2]..=high[2] {
                            out.extend(self.cells.get(&[x, y, z]).into_iter().flatten());
                        }
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

fn samples(curve: &Curve) -> Vec<(f64, Vec3)> {
    let steps = curve.steps().into_iter();
    steps.map(|t| (t, curve.at(t))).collect()
}

/// Sews with one reach. Gives how many edges stay open too.
fn attempt(all: &[Face], faces: &[usize], reach: f64) -> (usize, Vec<Shell>) {
    let mut vertices = Vertices {
        reach,
        all: Vec::new(),
        cells: HashMap::new(),
    };
    let mut uses = Vec::new();
    let mut lost = 0;
    for (place, face) in faces.iter().enumerate() {
        for (looped, curves) in all[*face].loops.iter().enumerate() {
            let first = uses.len();
            for curve in curves {
                let ends = curve.ends().map(|p| vertices.place(p));
                let samples = samples(curve);
                // What is shorter than the reach is a vertex.
                let is_short = ends[0] == ends[1]
                    && samples
                        .iter()
                        .all(|s| distance(s.1, samples[0].1) <= 2.0 * reach);
                if !is_short {
                    uses.push(Use {
                        face: place,
                        looped,
                        curve: curve.clone(),
                        ends,
                        samples,
                    });
                }
            }
            close(&mut uses[first..], &vertices.all);
            lost += usize::from(uses.len() == first);
        }
    }
    let uses = cut(uses, &vertices, reach);
    let uses = without_slivers(uses, all, faces, reach);
    let (edges, along) = matched(&uses, reach);
    let mut count = vec![0_usize; edges.len()];
    for (edge, _) in &along {
        count[*edge] += 1;
    }
    let open = count.iter().filter(|n| **n < 2).count();
    let shells = shells(faces, &uses, &edges, &along, &vertices.all);
    // A loop that vanished costs more than what it could have closed.
    (open + 8 * lost, shells)
}

/// Gives curves that follow each other the vertex they meet in, where rounding gave them two.
fn close(uses: &mut [Use], vertices: &[Vec3]) {
    for i in 0..uses.len() {
        let next = (i + 1) % uses.len();
        let (end, start) = (uses[i].ends[1], uses[next].ends[0]);
        if end != start && distance(vertices[end], vertices[start]) <= 2.0 * WIDEST {
            let own = uses[next].ends[0];
            uses[next].ends[0] = end;
            // A closed curve keeps one vertex.
            if uses[next].ends[1] == own && uses.len() > 1 && uses[next].curve.is_closed() {
                uses[next].ends[1] = end;
            }
        }
    }
}

/// Cuts every curve at the vertices that lie on it between its ends.
fn cut(uses: Vec<Use>, vertices: &Vertices, reach: f64) -> Vec<Use> {
    let boxes = Boxes::new(&vertices.all);
    let mut out = Vec::with_capacity(uses.len());
    for own in uses {
        let ends = own.curve.ends();
        let mut places: Vec<(f64, usize)> = boxes
            .along(&own.samples, reach)
            .into_iter()
            .filter(|v| !own.ends.contains(v))
            .filter_map(|v| {
                let p = vertices.all[v];
                let is_inside = ends.iter().all(|e| distance(*e, p) > reach);
                // Most of the vertices in the box of an arc are far from it, and the search takes long.
                if !is_inside || own.curve.is_clear_of(p, reach) {
                    return None;
                }
                let (t, off) = own.curve.nearest(p, &own.samples);
                (off <= reach).then_some((t, v))
            })
            .collect();
        if places.is_empty() {
            out.push(own);
            continue;
        }
        places.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut rest = own.curve;
        let mut from = own.ends[0];
        let mut push = |curve: Curve, ends: [usize; 2]| {
            out.push(Use {
                samples: samples(&curve),
                face: own.face,
                looped: own.looped,
                curve,
                ends,
            });
        };
        for (t, v) in places {
            // A line counts from 0 to 1 again behind each cut.
            let t = match &rest {
                Curve::Line(_) => rest.nearest(vertices.all[v], &[]).0,
                Curve::Arc(_) | Curve::Spline(_) => t,
            };
            // Where another vertex cut it already there is nothing left between the two.
            let (start, end) = rest.range();
            let near = 1e-9 * (end - start);
            if t - start <= near || end - t <= near {
                continue;
            }
            let [before, behind] = rest.split(t);
            push(before, [from, v]);
            (rest, from) = (behind, v);
        }
        push(rest, [from, own.ends[1]]);
    }
    out
}

/// Takes out faces that are narrower than the reach: each side of such a face is also the other one, and the
/// faces next to it meet without it.
fn without_slivers(uses: Vec<Use>, all: &[Face], faces: &[usize], reach: f64) -> Vec<Use> {
    let is_sliver = |own: &[Use]| {
        let place = own.first().map_or(0, |first| first.face);
        // The seam of a torus runs along both sides of its face too.
        if own.len() % 2 == 1 || all[faces[place]].surface.surface.periods() != [None, None] {
            return false;
        }
        let mut rest: Vec<&Use> = own.iter().collect();
        while let Some(side) = rest.pop() {
            let [a, b] = side.ends;
            let other = rest.iter().position(|u| {
                (u.ends == [a, b] || u.ends == [b, a]) && apart(side, u, reach).is_some()
            });
            let Some(other) = other else {
                return false;
            };
            rest.swap_remove(other);
        }
        true
    };
    let slivers = uses.chunk_by(|a, b| a.face == b.face);
    let slivers: Vec<usize> = (slivers.filter(|own| own.len() < MAX_SLIVER && is_sliver(own)))
        .filter_map(|own| Some(own.first()?.face))
        .collect();
    let mut uses = uses;
    uses.retain(|u| slivers.binary_search(&u.face).is_err());
    uses
}

/// One edge for the curves that run between the same vertices the same way, two at most. Gives the
/// edges, and which one each use follows and whether from its start.
fn matched(uses: &[Use], reach: f64) -> (Vec<Edge>, Vec<(usize, bool)>) {
    let mut between: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (i, own) in uses.iter().enumerate() {
        let [a, b] = own.ends;
        between.entry([a.min(b), a.max(b)]).or_default().push(i);
    }
    let mut edges: Vec<Edge> = Vec::new();
    let mut along = vec![(usize::MAX, true); uses.len()];
    for (i, own) in uses.iter().enumerate() {
        if along[i].0 != usize::MAX {
            continue;
        }
        along[i] = (edges.len(), true);
        let [a, b] = own.ends;
        let others = between.get(&[a.min(b), a.max(b)]).map(Vec::as_slice);
        let others = others.unwrap_or_default();
        let others = &others[others.partition_point(|j| *j <= i)..];
        // The nearest: the two long sides of a narrow face are near each other too. Of several solids that
        // touch in an edge, the faces of each follow each other in the file.
        let other = (others.iter())
            .filter(|j| along[**j].0 == usize::MAX)
            .take(MAX_BETWEEN)
            .filter_map(|j| Some((j, apart(own, &uses[*j], reach)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(j, _)| j);
        if let Some(j) = other {
            along[*j] = (edges.len(), is_forward(own, &uses[*j]));
        }
        edges.push(Edge {
            curve: own.curve.clone(),
            ends: own.ends,
        });
    }
    (edges, along)
}

/// How far two curves with the same ends are apart between them, when they can be one edge. What is less than
/// the narrowest reach counts as nothing.
fn apart(a: &Use, b: &Use, reach: f64) -> Option<f64> {
    // Two programs' or two surfaces' ideas of one curve differ more between its ends than there.
    let near = 3.0 * reach;
    let every = (a.samples.len() / 6).max(1);
    let inner = a.samples.iter().step_by(every);
    let mut most = 0.0_f64;
    for (_, p) in inner.chain([&(0.0, a.curve.middle())]) {
        most = most.max(b.curve.nearest(*p, &b.samples).1);
        if most > near {
            return None;
        }
    }
    Some(if most <= REACH[0] { 0.0 } else { most })
}

/// Whether `b` runs in the direction of `a`.
fn is_forward(a: &Use, b: &Use) -> bool {
    if a.ends[0] != a.ends[1] {
        return a.ends == b.ends;
    }
    // Around a closed curve, a point near the start tells.
    let (from, to) = a.curve.range();
    let quarter = a.curve.at(from + 0.25 * (to - from));
    let (start, end) = b.curve.range();
    b.curve.nearest(quarter, &b.samples).0 < f64::midpoint(start, end)
}

fn shells(
    faces: &[usize],
    uses: &[Use],
    edges: &[Edge],
    along: &[(usize, bool)],
    vertices: &[Vec3],
) -> Vec<Shell> {
    let mut sides: Vec<Vec<usize>> = vec![Vec::new(); edges.len()];
    for (i, (edge, _)) in along.iter().enumerate() {
        sides[*edge].push(i);
    }
    let mut group = Sets::new(faces.len());
    // The faces next to each face, and whether they agree which side is out: then they follow the
    // edge between them in opposite directions.
    let mut next: Vec<Vec<(usize, bool)>> = vec![Vec::new(); faces.len()];
    for side in &sides {
        if let [a, b] = side[..] {
            let (f, g) = (uses[a].face, uses[b].face);
            group.join(f, g);
            let agrees = along[a].1 != along[b].1;
            next[f].push((g, agrees));
            next[g].push((f, agrees));
        }
    }
    let mut turned: Vec<Option<bool>> = vec![None; faces.len()];
    for first in 0..faces.len() {
        if turned[first].is_some() {
            continue;
        }
        turned[first] = Some(false);
        let mut open = vec![(first, false)];
        while let Some((f, own)) = open.pop() {
            for (g, agrees) in &next[f] {
                if turned[*g].is_none() {
                    let other = own == *agrees;
                    turned[*g] = Some(other);
                    open.push((*g, other));
                }
            }
        }
    }
    let mut looped: Vec<BTreeMap<usize, Vec<(usize, bool)>>> = vec![BTreeMap::new(); faces.len()];
    for (own, follows) in uses.iter().zip(along) {
        looped[own.face]
            .entry(own.looped)
            .or_default()
            .push(*follows);
    }
    let mut out: BTreeMap<usize, Shell> = BTreeMap::new();
    let mut places: HashMap<usize, HashMap<usize, usize>> = HashMap::new();
    let mut corners: HashMap<usize, HashMap<usize, usize>> = HashMap::new();
    for (place, loops) in looped.into_iter().enumerate() {
        if loops.is_empty() {
            continue;
        }
        let key = group.find(place);
        let shell = out.entry(key).or_insert_with(|| Shell {
            is_closed: true,
            ..Shell::default()
        });
        let (places, corners) = (
            places.entry(key).or_default(),
            corners.entry(key).or_default(),
        );
        let mut edge = |id: usize| {
            *places.entry(id).or_insert_with(|| {
                let ends = edges[id].ends.map(|v| {
                    *corners.entry(v).or_insert_with(|| {
                        shell.vertices.push(vertices[v]);
                        shell.vertices.len() - 1
                    })
                });
                shell.is_closed &= sides[id].len() == 2;
                shell.edges.push(Edge {
                    ends,
                    curve: edges[id].curve.clone(),
                });
                shell.edges.len() - 1
            })
        };
        let loops = loops.into_values();
        let loops = loops.map(|l| l.into_iter().map(|(id, f)| (edge(id), f)).collect());
        let own = SewnFace {
            loops: loops.collect(),
            face: faces[place],
            is_turned: turned[place] == Some(true),
        };
        shell.faces.push(own);
    }
    out.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::super::spline::{Knots, Spline, weighted};
    use super::*;

    /// Two vertices beside a curve, one on each side, in the same place along it: too far from each other to be
    /// one, and both near enough to lie on it.
    #[test]
    fn a_curve_is_cut_once_in_one_place() {
        let points = [[0.0; 3], [1.0, 2.0, 0.0], [2.0, 0.0, 0.0]].map(|p| weighted(p, 1.0));
        let knots = Knots::new(2, vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0], 3).unwrap();
        let curve = Curve::Spline(Spline::new(knots, points.to_vec(), (0.0, 1.0)).unwrap());
        let reach = 1e-3;
        for curve in [curve, Curve::Line([[0.0, 1.0, 0.0], [2.0, 1.0, 0.0]])] {
            let mut vertices = Vertices {
                reach,
                all: Vec::new(),
                cells: HashMap::new(),
            };
            let [start, end] = curve.ends();
            // The curve is level in its middle, [1, 1, 0].
            let beside = [[1.0, 1.0 - 0.8 * reach, 0.0], [1.0, 1.0 + 0.8 * reach, 0.0]];
            let places = [start, end, beside[0], beside[1]].map(|p| vertices.place(p));
            assert_eq!(places, [0, 1, 2, 3]);
            let own = Use {
                face: 0,
                looped: 0,
                samples: samples(&curve),
                curve,
                ends: [0, 1],
            };
            let pieces = cut(vec![own], &vertices, reach);
            assert_eq!(pieces.len(), 2);
            assert_eq!((pieces[0].ends[0], pieces[1].ends[1]), (0, 1));
            assert_eq!(pieces[0].ends[1], pieces[1].ends[0]);
        }
    }
}
