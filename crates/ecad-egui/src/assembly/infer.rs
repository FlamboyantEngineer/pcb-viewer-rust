//! Finds planes and cylinders in a triangle mesh, and the edges between them.
//!
//! A mesh does not say what it was made from. Triangles in one plane are taken for a face, and a ring
//! of narrow faces around one axis for a cylinder. What fits both ways is called ambiguous instead of
//! being guessed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::ops::ControlFlow;
use std::sync::OnceLock;

use ecad_field::Transform;
use ecad_field::geometry::{V3, add, cross, dot, length, scaled, sub, unit};
use pcb_scene3d::math::normal_transform;
use pcb_scene3d::nearest::Soup;

use super::outline::{
    CHORDS, CLEAR, Edge, FLAT, PIECES, ROUND, STRAIGHT, across, angle, canonical, edges,
    fit_circle, off_round, tidy,
};
use super::{Pose, Shape};
use crate::scene3d::CpuMesh;
use crate::scene3d::grid::Grid;
use crate::scene3d::picking::face;
use crate::scene3d::wire::shared_edges;

/// Corners nearer to each other than about this, in millimetres, are one.
const WELD: f64 = 1.0 / 8192.0;
/// A face this many times as large as those around it is one of its own and no part of a curve.
const LARGE: f64 = 20.0;
/// How far beside the axis the lines between the strips of a round wall may run, in millimetres.
const SKEW: f64 = 1e-3;
/// Farther than the thickness of any board, in millimetres.
const THROUGH: f32 = 100.0;
/// From this cosine on a coating faces the way of the face under it.
pub(super) const ALIKE: f64 = 0.99;
/// Names no face.
pub(crate) const NONE: u32 = u32::MAX;

/// A face of a body.
#[derive(Debug, Clone)]
pub(crate) struct Face {
    pub shape: Shape,
    /// Triangles, by the corners of the [`Topology`].
    pub triangles: Vec<[u32; 3]>,
}

/// Boxes around lines, to find those near a place among many.
#[derive(Debug, Default)]
pub(super) struct Boxes(Soup);

impl Boxes {
    /// Each box is around one group of points.
    pub fn new<'a>(groups: impl IntoIterator<Item = &'a [V3]>) -> Self {
        // As a triangle from corner to corner of it.
        let boxes = groups.into_iter().map(|points| {
            let (low, high) = around(points);
            [low, high, high]
        });
        Self(Soup::new(boxes))
    }

    /// The numbers of the groups whose boxes, and all boxes around them, `is_near` accepts, in order.
    pub fn near(&self, mut is_near: impl FnMut(V3, V3) -> bool) -> Vec<usize> {
        let mut found = Vec::new();
        let _: ControlFlow<()> = self.0.search(
            |(low, high)| is_near(*low, *high),
            |_, i| {
                found.push(i);
                ControlFlow::Continue(())
            },
        );
        found.sort_unstable();
        found
    }
}

/// All that the faces and edges of a mesh depend on. It needs neither a scene nor a view, so they can be
/// worked out on any thread.
#[derive(Debug, Clone)]
pub(crate) struct Model {
    /// With the buffers of the original.
    pub mesh: CpuMesh,
    /// Leaves the mesh in its own frame, but for one that is placed with a scale or mirrored: that has
    /// other radii and angles than its copies.
    pub frame: Transform,
    /// How thick the coats under and over it are.
    pub coats: [f64; 2],
}

impl Model {
    /// The model of a mesh that `place` puts into the frame of its instance, and where the frame of the
    /// model is there.
    pub fn new(mesh: &CpuMesh, place: &Transform, coats: [f64; 2]) -> (Self, Transform) {
        let is_rigid = Pose::from_transform(place).is_some();
        let (frame, rest) = if is_rigid {
            (Transform::IDENTITY, *place)
        } else {
            let (mut turn, mut shift) = (*place.matrix(), *Transform::IDENTITY.matrix());
            turn[12..15].copy_from_slice(&[0.0; 3]);
            shift[12..15].copy_from_slice(&place.matrix()[12..15]);
            // Of two parts of a usable matrix neither flattens anything.
            let of = |m| Transform::new(m).unwrap_or_default();
            (of(turn), of(shift))
        };
        let model = Self {
            mesh: mesh.clone(),
            frame,
            coats,
        };
        (model, rest)
    }

    /// The faces and edges. The same model always gives the same ones in the same order.
    pub fn topology(&self) -> Topology {
        Topology::of(&self.mesh, &self.frame, self.coats)
    }
}

/// The faces and edges of a mesh, in the frame of its [`Model`].
#[derive(Debug, Default)]
pub(crate) struct Topology {
    pub corners: Vec<V3>,
    pub faces: Vec<Face>,
    pub edges: Vec<Edge>,
    /// The face of each triangle of the mesh, [`NONE`] for one without an area.
    pub face_of: Vec<u32>,
    /// Around each edge.
    boxes: Boxes,
    /// Where the triangles of the mesh are, once a coating on them was asked for.
    grid: OnceLock<Grid>,
}

/// The least and the greatest coordinates of some points.
fn around(points: &[V3]) -> (V3, V3) {
    let none = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    points.iter().fold(none, |(low, high), p| {
        let each = |of: fn(f64, f64) -> f64, b: V3| [0, 1, 2].map(|k| of(b[k], p[k]));
        (each(f64::min, low), each(f64::max, high))
    })
}

/// A shape after a move. The sign of an axis that is `free` is that of its largest coordinate.
fn placed(shape: &Shape, by: &Transform, free: bool) -> Shape {
    let signed = |v: V3| {
        let v = tidy(v).unwrap_or(v);
        if free { canonical(v) } else { v }
    };
    match shape.placed(by) {
        Shape::Plane { point, normal } => Shape::Plane {
            point,
            normal: tidy(normal).unwrap_or(normal),
        },
        Shape::Cylinder {
            point,
            axis,
            radius,
        } => Shape::Cylinder {
            point,
            axis: signed(axis),
            radius,
        },
        Shape::Circle {
            center,
            axis,
            radius,
        } => Shape::Circle {
            center,
            axis: signed(axis),
            radius,
        },
        Shape::Line { from, to } => {
            let along = sub(to, from);
            if dot(canonical(along), along) < 0.0 {
                Shape::Line { from: to, to: from }
            } else {
                Shape::Line { from, to }
            }
        }
        other @ (Shape::Freeform | Shape::Ambiguous) => other,
    }
}

/// Whether a point lies in a triangle, seen along `normal`.
fn covers([a, b, c]: [V3; 3], normal: V3, p: V3) -> bool {
    let side = |from: V3, to: V3| dot(cross(sub(to, from), sub(p, from)), normal);
    let sides = [side(a, b), side(b, c), side(c, a)];
    sides.iter().all(|s| *s >= -1e-9) || sides.iter().all(|s| *s <= 1e-9)
}

/// Triangles in one plane that hang together.
struct Flat {
    normal: V3,
    area: f64,
    triangles: Vec<u32>,
    corners: Vec<u32>,
    /// Whether the light is meant to run smoothly over its borders.
    is_smooth: bool,
}

struct Work {
    corners: Vec<V3>,
    triangles: Vec<[u32; 3]>,
    /// Twice the area of each triangle along its normal.
    normals: Vec<V3>,
    /// The normals of the corners as the mesh has them, added up.
    shown: Vec<V3>,
    smooth: Vec<bool>,
    /// The triangles beside each triangle.
    beside: Vec<Vec<u32>>,
    /// Each line between corners with its triangles.
    lines: Vec<([u32; 2], Vec<u32>)>,
}

impl Work {
    fn new(mesh: &CpuMesh, place: &Transform, coats: [f64; 2]) -> Self {
        let heights = || mesh.positions().map(|p| f64::from(p[2]));
        let (low, high) = if coats.iter().all(|c| *c == 0.0) {
            (0.0, 0.0)
        } else {
            let none = (f64::INFINITY, f64::NEG_INFINITY);
            heights().fold(none, |(l, h), z| (l.min(z), h.max(z)))
        };
        let (turn, _) = normal_transform(place.matrix());
        let mut known: HashMap<[i64; 3], u32> = HashMap::new();
        let mut corners = Vec::new();
        let mut index = Vec::with_capacity(mesh.vertices.len() / 6);
        let mut normal_of = Vec::with_capacity(mesh.vertices.len() / 6);
        for v in mesh.vertices.as_chunks::<6>().0 {
            let [x, y, z, a, b, c] = v.map(f64::from);
            let coat = if (z - high).abs() < WELD {
                coats[1]
            } else if (z - low).abs() < WELD {
                -coats[0]
            } else {
                0.0
            };
            let p = place.point([x, y, z + coat]);
            let key = p.map(|v| (v / WELD).round() as i64);
            index.push(*known.entry(key).or_insert_with(|| {
                corners.push(p);
                corners.len() as u32 - 1
            }));
            let n = [0, 1, 2].map(|r| turn[r] * a + turn[3 + r] * b + turn[6 + r] * c);
            normal_of.push(unit(n).unwrap_or_default());
        }
        let mut work = Self {
            corners,
            triangles: Vec::new(),
            normals: Vec::new(),
            shown: Vec::new(),
            smooth: Vec::new(),
            beside: Vec::new(),
            lines: Vec::new(),
        };
        for t in mesh.indices.as_chunks::<3>().0 {
            let at = t.map(|i| index.get(i as usize).copied());
            let [Some(a), Some(b), Some(c)] = at else {
                // A triangle without its corners keeps its place in the list, without an area.
                work.push([0; 3], [[0.0; 3]; 3]);
                continue;
            };
            work.push([a, b, c], t.map(|i| normal_of[i as usize]));
        }
        work.connect();
        work
    }

    fn push(&mut self, triangle: [u32; 3], light: [V3; 3]) {
        let [a, b, c] = triangle.map(|i| self.corners.get(i as usize).copied().unwrap_or_default());
        let normal = cross(sub(b, a), sub(c, a));
        let shown = light.into_iter().fold([0.0; 3], add);
        let smooth = light.iter().any(|n| {
            let off = angle(*n, normal);
            off.min(180.0 - off) > 0.5
        });
        self.triangles.push(triangle);
        self.normals.push(normal);
        self.shown.push(shown);
        self.smooth.push(smooth);
    }

    fn is_solid(&self, triangle: u32) -> bool {
        let [a, b, c] = self.triangles[triangle as usize];
        a != b && b != c && c != a && length(self.normals[triangle as usize]) > 1e-12
    }

    fn connect(&mut self) {
        self.beside = vec![Vec::new(); self.triangles.len()];
        let all = shared_edges(self.triangles.as_flattened());
        for run in all.chunk_by(|(a, _), (b, _)| a == b) {
            let sides: Vec<u32> = (run.iter().map(|(_, t)| *t))
                .filter(|t| self.is_solid(*t))
                .collect();
            for (k, t) in sides.iter().enumerate() {
                // More than two meet where bodies touch. A few of them connect as well as all.
                for other in sides.iter().skip(k + 1).take(4) {
                    self.beside[*t as usize].push(*other);
                    self.beside[*other as usize].push(*t);
                }
            }
            if let ([(line, _), ..], false) = (run, sides.is_empty()) {
                self.lines.push((*line, sides));
            }
        }
    }

    /// The triangles in planes, those around the largest triangles first.
    fn flats(&self) -> (Vec<Flat>, Vec<u32>) {
        let mut order: Vec<u32> = (0..self.triangles.len() as u32)
            .filter(|t| self.is_solid(*t))
            .collect();
        let size = |t: u32| dot(self.normals[t as usize], self.normals[t as usize]);
        order.sort_by(|a, b| size(*b).total_cmp(&size(*a)).then(a.cmp(b)));
        let mut of = vec![NONE; self.triangles.len()];
        let mut out = Vec::new();
        for seed in order {
            if of[seed as usize] != NONE {
                continue;
            }
            let id = out.len() as u32;
            let Some(normal) = unit(self.normals[seed as usize]) else {
                continue;
            };
            let origin = self.corners[self.triangles[seed as usize][0] as usize];
            let in_plane = |t: u32| {
                let corners = self.triangles[t as usize].map(|i| self.corners[i as usize]);
                let near = |p: &V3| dot(sub(*p, origin), normal).abs() < FLAT;
                if !corners.iter().all(near) {
                    return false;
                }
                let n = self.normals[t as usize];
                let long = [(0, 1), (1, 2), (2, 0)]
                    .map(|(a, b)| length(sub(corners[a], corners[b])))
                    .into_iter()
                    .fold(0.0, f64::max);
                // The normal of a sliver says little: its corners are rounded.
                let is_sliver = length(n) / long < 0.01;
                angle(n, normal) < STRAIGHT || is_sliver && dot(n, normal) > 0.0
            };
            of[seed as usize] = id;
            let mut found = vec![seed];
            let mut next = 0;
            while let Some(t) = found.get(next).copied() {
                next += 1;
                for other in &self.beside[t as usize] {
                    if of[*other as usize] == NONE && in_plane(*other) {
                        of[*other as usize] = id;
                        found.push(*other);
                    }
                }
            }
            out.push(self.flat(found));
        }
        (out, of)
    }

    fn flat(&self, mut triangles: Vec<u32>) -> Flat {
        triangles.sort_unstable();
        let sum = |of: &[V3]| {
            let all = triangles.iter().map(|t| of[*t as usize]);
            all.fold([0.0; 3], add)
        };
        let whole = sum(&self.normals);
        let normal = tidy(whole).unwrap_or([0.0, 0.0, 1.0]);
        // The side that is lit is outside, whichever way the triangles run.
        let outside = if dot(sum(&self.shown), normal) < 0.0 {
            scaled(normal, -1.0)
        } else {
            normal
        };
        let mut corners: Vec<u32> = (triangles.iter())
            .flat_map(|t| self.triangles[*t as usize])
            .collect();
        corners.sort_unstable();
        corners.dedup();
        Flat {
            normal: outside,
            area: length(whole) / 2.0,
            is_smooth: triangles.iter().any(|t| self.smooth[*t as usize]),
            triangles,
            corners,
        }
    }

    /// The middle of a flat face.
    fn middle(&self, flat: &Flat) -> V3 {
        let mut sum = [0.0; 3];
        let mut weight = 0.0;
        for t in &flat.triangles {
            let area = length(self.normals[*t as usize]);
            let corners = self.triangles[*t as usize].map(|i| self.corners[i as usize]);
            let middle = scaled(corners.into_iter().fold([0.0; 3], add), 1.0 / 3.0);
            sum = add(sum, scaled(middle, area));
            weight += area;
        }
        scaled(sum, 1.0 / weight)
    }
}

/// A round wall, as it is put together from flat strips.
struct Ring {
    strips: Vec<usize>,
    shape: Shape,
}

/// Two strips beside each other, in the order in which a wall was followed.
type Step = (usize, usize);

#[cfg(test)]
thread_local! {
    /// How many strips [`Rounds::grow`] has followed.
    static FOLLOWED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

struct Rounds<'a> {
    work: &'a Work,
    flats: &'a [Flat],
    /// The faces beside each face that it turns into by the angle of a round wall.
    beside: &'a [Vec<usize>],
}

impl Rounds<'_> {
    /// The two ends of a strip, seen along the axis.
    fn ends(&self, strip: usize, axis: V3, (u, v): (V3, V3)) -> Option<[[f64; 2]; 2]> {
        let flat = &self.flats[strip];
        let along = unit(cross(axis, flat.normal))?;
        let places = flat.corners.iter().map(|i| self.work.corners[*i as usize]);
        let none = (f64::INFINITY, f64::NEG_INFINITY, [0.0; 3], [0.0; 3]);
        let (_, _, low, high) = places.fold(none, |(l, h, low, high), p| {
            let at = dot(p, along);
            let (l, low) = if at < l { (at, p) } else { (l, low) };
            let (h, high) = if at > h { (at, p) } else { (h, high) };
            (l, h, low, high)
        });
        Some([low, high].map(|p| [dot(p, u), dot(p, v)]))
    }

    /// Whether the surface also bends along the axis, as that of a ball does. The narrow faces of a
    /// rounded edge at the end of a cylinder do not count.
    fn bends_along(&self, strip: usize, axis: V3) -> bool {
        let others = self.beside[strip].iter().map(|b| &self.flats[*b]);
        let bent = others.filter(|f| dot(f.normal, axis).abs() > 5e-3);
        bent.map(|f| f.area).sum::<f64>() > 0.5 * self.flats[strip].area
    }

    /// The line that two strips beside each other share, from one end to the other.
    fn seam(&self, a: usize, b: usize) -> V3 {
        let [a, b] = [a, b].map(|i| &self.flats[i].corners);
        let mut shared = (a.iter())
            .filter(|i| b.binary_search(i).is_ok())
            .map(|i| self.work.corners[*i as usize]);
        let first = shared.next().unwrap_or_default();
        shared.map(|p| sub(p, first)).fold([0.0; 3], |far, way| {
            if length(way) > length(far) { way } else { far }
        })
    }

    /// Whether the strips narrow to one side, as those of a cone do: the lines between them do not run
    /// all one way.
    fn narrows(&self, steps: &[Step], axis: V3) -> bool {
        // Strips one over the other share a line across the axis, which says nothing of it.
        let seams = || {
            let all = steps.iter().map(|(a, b)| self.seam(*a, *b));
            all.filter(|s| dot(*s, axis).abs() > 0.5 * length(*s))
        };
        let whole = seams().fold([0.0; 3], |sum, seam| {
            let sign = if dot(seam, axis) < 0.0 { -1.0 } else { 1.0 };
            add(sum, scaled(seam, sign))
        });
        // From the lines themselves: the normals of narrow strips tell the axis less well.
        unit(whole).is_some_and(|along| seams().any(|s| length(cross(s, along)) > SKEW))
    }

    /// The round wall that two strips beside each other belong to. When they belong to another curved
    /// surface, all that was followed of it is added to `refused`.
    fn grow(
        &self,
        a: usize,
        b: usize,
        taken: &[bool],
        refused: &mut HashSet<Step>,
    ) -> Option<Ring> {
        let axis = tidy(cross(self.flats[a].normal, self.flats[b].normal))?;
        let base = across(axis)?;
        let [first, second] = [self.ends(a, axis, base)?, self.ends(b, axis, base)?];
        // Of the four ends two are the line that the strips share.
        let mut three = first.to_vec();
        let apart = |p: &[f64; 2]| {
            let near = |q: &[f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
            first.iter().map(near).fold(f64::INFINITY, f64::min)
        };
        three.extend(second.iter().max_by(|p, q| apart(p).total_cmp(&apart(q))));
        let (middle, radius) = fit_circle(&three)?;
        let slack = off_round(radius);
        let is_on = |ends: &[[f64; 2]; 2]| {
            ends.iter()
                .all(|p| ((p[0] - middle[0]).hypot(p[1] - middle[1]) - radius).abs() < slack)
        };
        // Half the angle that a strip takes of the circle.
        let half = |[p, q]: [[f64; 2]; 2]| {
            let chord = (p[0] - q[0]).hypot(p[1] - q[1]);
            (chord / (2.0 * radius)).min(1.0).asin().to_degrees()
        };
        let mut strips = vec![a];
        let mut points = Vec::new();
        let mut seen = HashSet::from([a]);
        let mut queue = VecDeque::from([a]);
        let mut steps: Vec<Step> = Vec::new();
        let mut sharpest: f64 = 0.0;
        let mut turned = [0.0; 3];
        while let Some(strip) = queue.pop_front() {
            #[cfg(test)]
            FOLLOWED.set(FOLLOWED.get() + 1);
            let own = self.ends(strip, axis, base)?;
            points.extend(own);
            for other in &self.beside[strip] {
                let flat = &self.flats[*other];
                let one = self.flats[strip].normal;
                let turn = angle(one, flat.normal);
                // A flat side that runs into a rounded corner also has its ends on some large circle, but
                // the strips of the corner turn by more than theirs would.
                let fits = |ends: [[f64; 2]; 2]| {
                    let expected = half(own) + half(ends);
                    is_on(&ends) && (turn - expected).abs() < 1.0 + 0.25 * expected
                };
                if taken[*other]
                    || dot(flat.normal, axis).abs() > 5e-3
                    || !self.ends(*other, axis, base).is_some_and(fits)
                {
                    continue;
                }
                steps.push((strip, *other));
                sharpest = sharpest.max(turn);
                let step = cross(one, flat.normal);
                let sign = if dot(step, axis) < 0.0 { -1.0 } else { 1.0 };
                turned = add(turned, scaled(step, sign));
                if seen.insert(*other) {
                    strips.push(*other);
                    queue.push_back(*other);
                }
            }
        }
        let bent = strips.iter().filter(|s| self.bends_along(**s, axis));
        if strips.len() < CHORDS {
            return None;
        }
        if 2 * bent.count() >= strips.len() || self.narrows(&steps, axis) {
            refused.extend(steps);
            return None;
        }
        strips.sort_unstable();
        let is_smooth = strips.iter().any(|s| self.flats[*s].is_smooth);
        let shape = if sharpest > CLEAR && !is_smooth {
            Shape::Ambiguous
        } else {
            let axis = canonical(tidy(turned)?);
            let ((u, v), (u0, v0)) = (across(axis)?, base);
            // Back into the scene, and square to the better axis.
            let flat: Vec<[f64; 2]> = (points.iter())
                .map(|[x, y]| add(scaled(u0, *x), scaled(v0, *y)))
                .map(|p| [dot(p, u), dot(p, v)])
                .collect();
            let ([x, y], radius) = fit_circle(&flat)?;
            let heights = (strips.iter())
                .flat_map(|s| &self.flats[*s].corners)
                .map(|i| dot(self.work.corners[*i as usize], axis));
            let (low, high) = heights.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), z| {
                (l.min(z), h.max(z))
            });
            let foot = add(scaled(u, x), scaled(v, y));
            Shape::Cylinder {
                point: add(foot, scaled(axis, f64::midpoint(low, high))),
                axis,
                radius,
            }
        };
        Some(Ring { strips, shape })
    }

    fn all(&self) -> Vec<Ring> {
        let mut taken = vec![false; self.flats.len()];
        // Following a ball or a coil again from each pair of its strips would take cubic time.
        let mut refused = HashSet::new();
        let mut out = Vec::new();
        for a in 0..self.flats.len() {
            for b in &self.beside[a] {
                if taken[a] {
                    break;
                }
                if taken[*b] || refused.contains(&(a, *b)) {
                    continue;
                }
                if let Some(ring) = self.grow(a, *b, &taken, &mut refused) {
                    for strip in &ring.strips {
                        taken[*strip] = true;
                    }
                    out.push(ring);
                }
            }
        }
        out
    }

    /// Groups of small faces that bend into each other without being a cylinder.
    fn curved(&self, taken: &[bool]) -> Vec<Vec<usize>> {
        let bends = |a: usize, b: usize| {
            let (one, two) = (&self.flats[a], &self.flats[b]);
            angle(one.normal, two.normal) < CLEAR || one.is_smooth && two.is_smooth
        };
        let around: Vec<Vec<usize>> = (0..self.flats.len())
            .map(|a| {
                let free = |b: &&usize| !taken[a] && !taken[**b] && bends(a, **b);
                self.beside[a].iter().filter(free).copied().collect()
            })
            .collect();
        let is_large = |a: usize| {
            let areas = around[a].iter().map(|b| self.flats[*b].area);
            self.flats[a].area > LARGE * areas.sum::<f64>() / around[a].len().max(1) as f64
        };
        let mut seen: Vec<bool> = (0..self.flats.len()).map(is_large).collect();
        let mut out = Vec::new();
        for start in 0..self.flats.len() {
            if seen[start] {
                continue;
            }
            seen[start] = true;
            let mut group = vec![start];
            let mut next = 0;
            while let Some(a) = group.get(next).copied() {
                next += 1;
                for b in &around[a] {
                    if !seen[*b] {
                        seen[*b] = true;
                        group.push(*b);
                    }
                }
            }
            if group.len() >= PIECES {
                out.push(group);
            }
        }
        out
    }
}

/// Which flat faces are beside each other at the angle of a round wall.
fn neighbours(work: &Work, flats: &[Flat], of: &[u32]) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new(); flats.len()];
    for (_, sides) in &work.lines {
        let mut faces: Vec<usize> = sides.iter().map(|t| of[*t as usize] as usize).collect();
        faces.sort_unstable();
        faces.dedup();
        if let [a, b] = faces[..] {
            let turn = angle(flats[a].normal, flats[b].normal);
            if turn < ROUND {
                out[a].push(b);
                out[b].push(a);
            }
        }
    }
    for list in &mut out {
        list.sort_unstable();
        list.dedup();
    }
    out
}

impl Topology {
    /// The faces and edges of a mesh after `place`. Its lowest and highest corners are moved out by the
    /// thickness of the `coats` that lie on it.
    fn of(mesh: &CpuMesh, place: &Transform, coats: [f64; 2]) -> Self {
        let work = Work::new(mesh, place, coats);
        let (flats, of) = work.flats();
        let beside = neighbours(&work, &flats, &of);
        let rounds = Rounds {
            work: &work,
            flats: &flats,
            beside: &beside,
        };
        let mut groups: Vec<(Shape, Vec<usize>)> = (rounds.all().into_iter())
            .map(|ring| (ring.shape, ring.strips))
            .collect();
        let mut taken = vec![false; flats.len()];
        for strip in groups.iter().flat_map(|(_, strips)| strips) {
            taken[*strip] = true;
        }
        let curved = rounds.curved(&taken);
        groups.extend(curved.into_iter().map(|group| (Shape::Freeform, group)));
        for flat in groups.iter().flat_map(|(_, flats)| flats) {
            taken[*flat] = true;
        }
        let alone = (0..flats.len()).filter(|i| !taken[*i]);
        groups.extend(alone.map(|i| {
            let plane = Shape::Plane {
                point: work.middle(&flats[i]),
                normal: flats[i].normal,
            };
            (plane, vec![i])
        }));
        // In the order of the mesh, which does not depend on sizes that rounding can swap.
        let first = |group: &[usize]| group.iter().map(|i| flats[*i].triangles[0]).min();
        groups.sort_by_key(|(_, group)| first(group));

        let mut face_of = vec![NONE; work.triangles.len()];
        let mut faces = Vec::with_capacity(groups.len());
        for (shape, group) in groups {
            let mut triangles: Vec<u32> = (group.iter())
                .flat_map(|i| &flats[*i].triangles)
                .copied()
                .collect();
            triangles.sort_unstable();
            for t in &triangles {
                face_of[*t as usize] = faces.len() as u32;
            }
            faces.push(Face {
                shape,
                triangles: triangles
                    .iter()
                    .map(|t| work.triangles[*t as usize])
                    .collect(),
            });
        }
        let mut lines: BTreeMap<[u32; 2], Vec<[u32; 2]>> = BTreeMap::new();
        for (line, sides) in &work.lines {
            let on = || sides.iter().map(|t| face_of[*t as usize]);
            if let (Some(low), Some(high)) = (on().min(), on().max())
                && (low != high || sides.len() == 1)
            {
                lines.entry([low, high]).or_default().push(*line);
            }
        }
        let is_round = |f: u32| {
            let shape = faces.get(f as usize).map(|f| &f.shape);
            matches!(shape, Some(Shape::Cylinder { .. }))
        };
        let mut edges = edges(&work.corners, &lines, is_round);
        for edge in &mut edges {
            // A rim faces the way its flat side does.
            let flat = edge
                .faces
                .iter()
                .find_map(|f| match faces.get(*f as usize)?.shape {
                    Shape::Plane { normal, .. } => Some(normal),
                    _ => None,
                });
            if let (Shape::Circle { axis, .. }, Some(normal)) = (&mut edge.shape, flat)
                && dot(*axis, normal) < 0.0
            {
                *axis = scaled(*axis, -1.0);
            }
        }
        Self {
            boxes: Boxes::new(edges.iter().map(|e| e.points.as_slice())),
            corners: work.corners,
            faces,
            edges,
            face_of,
            grid: OnceLock::new(),
        }
    }

    /// The numbers of the edges whose boxes, and all boxes around them, `is_near` accepts, in order.
    pub fn edges_near(&self, is_near: impl FnMut(V3, V3) -> bool) -> Vec<usize> {
        self.boxes.near(is_near)
    }

    /// The shape of a face where `place` puts it. Rounding leaves no trace beside the axes there, and
    /// the axis of a round wall has the same sign whichever way the mesh is turned.
    pub fn face(&self, i: u32, place: &Transform) -> Option<Shape> {
        Some(placed(&self.faces.get(i as usize)?.shape, place, true))
    }

    /// The same for an edge.
    pub fn edge(&self, i: u32, place: &Transform) -> Option<Shape> {
        let edge = self.edges.get(i as usize)?;
        // The rim of a flat face looks the way that face does.
        let is_flat = |f: &u32| {
            let shape = self.faces.get(*f as usize).map(|f| f.shape);
            matches!(shape, Some(Shape::Plane { .. }))
        };
        let is_free = !edge.faces.iter().any(is_flat);
        Some(placed(&edge.shape, place, is_free))
    }

    /// The flat faces of `mesh`, which this was made of and `place` puts into the frame of this, that lie
    /// over or under a point of that frame, seen along the direction they face.
    pub fn under(&self, mesh: &CpuMesh, place: &Transform, at: V3, facing: V3) -> BTreeSet<u32> {
        let back = place.inverse();
        let single = |v: V3| v.map(|c| c as f32);
        let grid = self.grid.get_or_init(|| Grid::new(mesh));
        let (from, way) = (single(back.point(at)), single(back.direction(facing)));
        let triangles = mesh.indices.as_chunks::<3>().0;
        grid.along(from, way, -THROUGH, THROUGH)
            .filter_map(|t| {
                let of = *self.face_of.get(t as usize)?;
                let Shape::Plane { normal, .. } = self.faces.get(of as usize)?.shape else {
                    return None;
                };
                let corners = face(mesh, *triangles.get(t as usize)?)?;
                let corners = corners.map(|p| place.point(p.map(f64::from)));
                (dot(normal, facing) >= ALIKE && covers(corners, normal, at)).then_some(of)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::rotation;
    use crate::scene3d::MeshId;
    use pcb_scene3d::mesh::{Mesh, Xy, circle};

    fn cpu(mesh: &Mesh) -> CpuMesh {
        let vertices = mesh.positions.iter().zip(&mesh.normals);
        CpuMesh {
            vertices: vertices
                .flat_map(|(p, n)| [p[0], p[1], p[2], n[0], n[1], n[2]])
                .collect(),
            ..CpuMesh::plain(
                MeshId::default(),
                &mesh.name,
                &mesh.positions,
                &mesh.indices,
                Transform::IDENTITY.matrix().map(|v| v as f32),
            )
        }
    }

    fn found(mesh: &Mesh) -> Topology {
        Topology::of(&cpu(mesh), &Transform::IDENTITY, [0.0; 2])
    }

    fn rectangle(x: f64, y: f64) -> Vec<Xy> {
        vec![[-x, -y], [x, -y], [x, y], [-x, y]]
    }

    fn near(a: V3, b: V3) -> bool {
        length(sub(a, b)) < 1e-4
    }

    /// PV-ASM-4.1 and 4.3
    #[test]
    fn a_plate_with_a_hole_has_its_faces_its_edges_and_no_diagonals() {
        let mut mesh = Mesh::new("plate", 0);
        mesh.prism(
            &[rectangle(20.0, 10.0), circle([12.0, -4.0], 1.6, 28)],
            -0.8,
            0.8,
        );
        let t = found(&mesh);
        let planes: Vec<V3> = (t.faces.iter())
            .filter_map(|f| match f.shape {
                Shape::Plane { normal, .. } => Some(normal),
                _ => None,
            })
            .collect();
        assert_eq!(planes.len(), 6, "{planes:?}");
        for side in [[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]] {
            assert_eq!(planes.iter().filter(|n| near(**n, side)).count(), 1);
        }
        let walls: Vec<_> = (t.faces.iter())
            .filter_map(|f| match f.shape {
                Shape::Cylinder {
                    point,
                    axis,
                    radius,
                } => Some((point, axis, radius)),
                _ => None,
            })
            .collect();
        let [(point, axis, radius)] = walls[..] else {
            panic!("one round wall: {walls:?}");
        };
        assert!(near(point, [12.0, -4.0, 0.0]) && near(axis, [0.0, 0.0, 1.0]));
        assert!((radius - 1.6).abs() < 1e-4);
        let lines = t
            .edges
            .iter()
            .filter(|e| matches!(e.shape, Shape::Line { .. }));
        assert_eq!(lines.count(), 12, "no diagonal is an edge");
        let rims: Vec<_> = (t.edges.iter())
            .filter_map(|e| match e.shape {
                Shape::Circle { center, axis, .. } => Some((center, axis)),
                _ => None,
            })
            .collect();
        assert_eq!(rims.len(), 2);
        for (center, axis) in rims {
            assert!(
                near(center, [12.0, -4.0, 0.8 * axis[2]]),
                "{center:?} {axis:?}"
            );
        }
        assert_eq!(t.edges.len(), 14);
        assert!(t.face_of.iter().all(|f| *f != NONE));
    }

    /// PV-ASM-4.4
    #[test]
    fn a_ring_of_few_flat_sides_is_ambiguous_and_one_of_six_is_flat() {
        let prism = |sides: usize| {
            let mut mesh = Mesh::new("post", 0);
            let ring = circle([0.0, 0.0], 3.0, sides);
            for i in 0..sides {
                let (a, b) = (ring[i], ring[(i + 1) % sides]);
                let at = |p: Xy, z: f64| [p[0], p[1], z];
                mesh.triangle(at(a, 0.0), at(b, 0.0), at(b, 9.0));
                mesh.triangle(at(a, 0.0), at(b, 9.0), at(a, 9.0));
            }
            found(&mesh)
        };
        let post = prism(8);
        assert_eq!(post.faces.len(), 1);
        assert_eq!(post.faces[0].shape, Shape::Ambiguous);
        let hexagon = prism(6);
        assert_eq!(hexagon.faces.len(), 6);
        let is_plane = |f: &Face| matches!(f.shape, Shape::Plane { .. });
        assert!(hexagon.faces.iter().all(is_plane));
        let round = prism(24);
        assert!(
            matches!(round.faces[..], [Face { shape: Shape::Cylinder { radius, .. }, .. }]
            if (radius - 3.0).abs() < 1e-4)
        );
    }

    /// PV-ASM-4.1 and 4.4
    #[test]
    fn rounded_corners_are_arcs_and_a_dome_is_neither_plane_nor_cylinder() {
        let mut mesh = Mesh::new("plate", 0);
        let mut ring = Vec::new();
        for (k, corner) in [[8.0, 3.0], [-8.0, 3.0], [-8.0, -3.0], [8.0, -3.0]]
            .into_iter()
            .enumerate()
        {
            for i in 0..=8 {
                let a = (f64::from(i) / 8.0 + k as f64) * std::f64::consts::FRAC_PI_2;
                ring.push([corner[0] + 2.0 * a.cos(), corner[1] + 2.0 * a.sin()]);
            }
        }
        mesh.prism(&[ring], 0.0, 2.0);
        let t = found(&mesh);
        let count = |of: fn(&Shape) -> bool| t.faces.iter().filter(|f| of(&f.shape)).count();
        assert_eq!(count(|s| matches!(s, Shape::Plane { .. })), 6);
        assert_eq!(count(|s| matches!(s, Shape::Cylinder { .. })), 4);
        let arcs = (t.edges.iter()).filter(|e| match e.shape {
            Shape::Circle { radius, .. } => (radius - 2.0).abs() < 1e-3,
            _ => false,
        });
        assert_eq!(arcs.count(), 8);

        let mut dome = Mesh::new("dome", 0);
        let at = |i: usize, k: usize| {
            let (a, b) = (i as f64 * 0.26, k as f64 * 0.26);
            [
                5.0 * a.sin() * b.cos(),
                5.0 * a.sin() * b.sin(),
                5.0 * a.cos(),
            ]
        };
        for i in 1..5 {
            for k in 0..12 {
                dome.triangle(at(i, k), at(i + 1, k), at(i + 1, k + 1));
                dome.triangle(at(i, k), at(i + 1, k + 1), at(i, k + 1));
            }
        }
        let t = found(&dome);
        let on = |shape: fn(&Shape) -> bool| {
            let faces = t.faces.iter().filter(|f| shape(&f.shape));
            faces.map(|f| f.triangles.len()).sum::<usize>()
        };
        assert_eq!(on(|s| *s == Shape::Freeform), 96, "all of it");
    }

    /// A round wall between two radii, the second one `height` above the first.
    fn cone(low: f64, high: f64, height: f64, sides: u32) -> Mesh {
        let mut mesh = Mesh::new("cone", 0);
        let at = |i: u32, r: f64, z: f64| {
            let a = f64::from(i % sides) / f64::from(sides) * std::f64::consts::TAU;
            [r * a.cos(), r * a.sin(), z]
        };
        for i in 0..sides {
            let [a, b] = [at(i, low, 0.0), at(i + 1, low, 0.0)];
            let [c, d] = [at(i + 1, high, height), at(i, high, height)];
            mesh.triangle(a, b, c);
            mesh.triangle(a, c, d);
        }
        mesh
    }

    /// PV-ASM-4.4
    #[test]
    fn a_countersink_and_a_drafted_post_are_one_curved_face_each() {
        for (low, high, height) in [(5.0, 4.5, 10.0), (3.0, 1.5, 1.5), (4.0, 3.9, 6.0)] {
            for sides in [24, 48, 72, 128, 360] {
                let t = found(&cone(low, high, height, sides));
                let shapes: Vec<_> = t.faces.iter().map(|f| f.shape).collect();
                assert_eq!(shapes, [Shape::Freeform], "{low} to {high}, {sides} sides");
            }
        }
    }

    /// PV-ASM-4.1
    #[test]
    fn fine_and_tilted_cylinders_far_from_the_origin_stay_cylinders() {
        for (n, radius, height) in [
            (0, 0.15, 6.0),
            (1, 1.6, 1.6),
            (2, 12.0, 40.0),
            (3, 40.0, 1.0),
        ] {
            for sides in [16, 48, 120] {
                let mesh = cone(radius, radius, height, sides);
                let tilt = rotation([0.6, 0.0, 0.8], 23.0 * f64::from(n) + f64::from(sides));
                let mut place = *tilt.matrix();
                place[12..15].copy_from_slice(&[91.3, -47.7, 12.1]);
                let place = Transform::new(place).unwrap();
                let mut turned = cpu(&mesh);
                // Rounded once more where it is, as an exporter leaves it.
                let points = mesh.positions.iter().zip(&mesh.normals).flat_map(|(p, n)| {
                    let p = place.point(p.map(f64::from)).map(|v| v as f32);
                    let n = place.direction(n.map(f64::from)).map(|v| v as f32);
                    [p[0], p[1], p[2], n[0], n[1], n[2]]
                });
                turned.vertices = points.collect();
                let t = Topology::of(&turned, &Transform::IDENTITY, [0.0; 2]);
                let [
                    Face {
                        shape:
                            Shape::Cylinder {
                                radius: r, axis, ..
                            },
                        ..
                    },
                ] = t.faces[..]
                else {
                    let shapes: Vec<_> = t.faces.iter().map(|f| f.shape).collect();
                    panic!("r {radius}, {sides} sides: {shapes:?}");
                };
                assert!((r - radius).abs() < 1e-4, "{r} is not {radius}");
                let along = place.direction([0.0, 0.0, 1.0]);
                assert!(length(cross(axis, along)) < 1e-3, "{axis:?}");
            }
        }
    }

    /// PV-ASM-4.1, 4.4
    #[test]
    fn a_smooth_ring_is_followed_a_few_times_only() {
        let (around, across) = (96, 96);
        let mut mesh = Mesh::new("torus", 0);
        let at = |i: u32, k: u32| {
            let turn = |i: u32, n: u32| f64::from(i % n) / f64::from(n) * std::f64::consts::TAU;
            let (a, b) = (turn(i, around), turn(k, across));
            let r = 10.0 + 3.0 * b.cos();
            [r * a.cos(), r * a.sin(), 3.0 * b.sin()]
        };
        for i in 0..around {
            for k in 0..across {
                mesh.triangle(at(i, k), at(i + 1, k), at(i + 1, k + 1));
                mesh.triangle(at(i, k), at(i + 1, k + 1), at(i, k + 1));
            }
        }
        FOLLOWED.set(0);
        let t = found(&mesh);
        let shapes: Vec<_> = t.faces.iter().map(|f| f.shape).collect();
        assert_eq!(shapes, [Shape::Freeform]);
        let strips = (around * across) as usize;
        assert!(
            FOLLOWED.get() < 10 * strips,
            "{} of {strips}",
            FOLLOWED.get()
        );
    }

    #[test]
    fn nothing_and_broken_triangles_give_no_faces() {
        let empty = found(&Mesh::new("none", 0));
        assert!(empty.faces.is_empty() && empty.edges.is_empty());
        let mut mesh = cpu(&Mesh::new("broken", 0));
        mesh.vertices = [0.0_f32; 6].into();
        mesh.indices = [0_u32, 0, 0, 0, 7, 9].into();
        let broken = Topology::of(&mesh, &Transform::IDENTITY, [0.0; 2]);
        assert_eq!(broken.face_of, [NONE, NONE]);
        assert!(broken.faces.is_empty());
    }
}
