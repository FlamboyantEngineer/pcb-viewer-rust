//! The triangles of a body, and what can be said about the solid they bound.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::ControlFlow;

use crate::math::{Mat4, apply, cross, dot, sub};
use crate::nearest::Soup;

use super::V3;

/// Corners closer than this are one corner, in millimetres, beside a share of the size of the body:
/// positions in `f32` are no more exact than that.
const WELD: f64 = 2e-5;
const WELD_SHARE: f64 = 2e-7;
/// Above this angle two triangles belong to two surfaces, as cosine (30 degrees).
const SMOOTH: f64 = 0.866;
/// Below this angle two triangles lie in one plane, as cosine (0.5 degrees).
const FLAT: f64 = 0.999_962;

/// Directions along nothing a drawing has, tried until one misses all edges.
const DIRECTIONS: [V3; 6] = [
    [0.529, 0.267, 0.806],
    [-0.371, 0.813, 0.449],
    [0.217, -0.683, -0.697],
    [0.913, 0.139, -0.384],
    [-0.619, -0.473, 0.627],
    [0.083, 0.971, -0.224],
];

/// Why triangles cannot be used as the geometry of a body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeometryError {
    /// There is no triangle with an area.
    Empty,
    /// A triangle names a corner that does not exist.
    Index,
    /// A coordinate or the deviation is not a finite number.
    NotFinite,
    /// The number of faces is not the number of triangles.
    Faces,
}

impl fmt::Display for GeometryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "the body has no triangle with an area",
            Self::Index => "a triangle names a corner that does not exist",
            Self::NotFinite => "a coordinate is not a finite number",
            Self::Faces => "the faces are not given for every triangle",
        })
    }
}

impl std::error::Error for GeometryError {}

/// Whether the triangles bound a volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Validity {
    /// Every edge joins triangles that agree on what is inside.
    Closed,
    /// Every edge joins an even number of triangles, but some were wound the other way. The inside
    /// is taken from how often a line crosses the surface, so a body lying in another is a void.
    Rewound,
    /// Edges with a triangle on one side only: there is no inside, so nothing can overlap it for
    /// certain.
    Open {
        /// How many such edges there are.
        edges: usize,
    },
}

impl Validity {
    /// Whether there is an inside.
    pub fn is_solid(self) -> bool {
        !matches!(self, Self::Open { .. })
    }
}

/// A surface of a body: a face its host named, or triangles that join without a sharp edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Surface {
    /// The number given to [`Geometry::with_faces`], such as that of a face in a STEP file.
    Supplied(u64),
    /// Found in the triangles. The number holds for this geometry only.
    Inferred(u32),
}

/// The triangles of a body in its own frame, millimetres. Copies of one part share it.
#[derive(Debug)]
pub struct Geometry {
    pub(super) soup: Soup,
    triangles: Vec<[V3; 3]>,
    /// Outward, of length 1; zero for a triangle without an area.
    normals: Vec<V3>,
    /// Corners as numbers that are the same where triangles meet.
    welded: Vec<[u32; 3]>,
    surfaces: Vec<Surface>,
    /// How far the true surface may lie from each triangle.
    deviations: Vec<f32>,
    /// Greatest angle between each triangle and its neighbours on the same surface, radians.
    bends: Vec<f32>,
    /// One triangle of each separate shell, with the bounds of the shell.
    shells: Vec<Shell>,
    validity: Validity,
    bounds: (V3, V3),
}

/// A connected part of the surface.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shell {
    pub triangle: usize,
    pub bounds: (V3, V3),
}

/// The box around points.
pub(super) fn bounds_of(points: impl IntoIterator<Item = V3>) -> (V3, V3) {
    let empty = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    points.into_iter().fold(empty, |(low, high), p| {
        (
            std::array::from_fn(|i| p[i].min(low[i])),
            std::array::from_fn(|i| p[i].max(high[i])),
        )
    })
}

fn length(v: V3) -> f64 {
    dot(v, v).sqrt()
}

/// Whether a normal is that of a triangle without an area.
fn is_zero(n: V3) -> bool {
    dot(n, n) <= 0.0
}

/// Gives corners that lie together the same number.
fn weld(points: &[V3], reach: f64) -> Vec<u32> {
    let mut cells: HashMap<[i64; 3], Vec<u32>> = HashMap::new();
    let mut kept: Vec<V3> = Vec::new();
    let near = |p: V3, q: V3| length(sub(p, q)) <= reach;
    let mut numbers = Vec::with_capacity(points.len());
    for &p in points {
        // Only cells whose side is within reach can hold a corner that is near.
        let from = p.map(|v| ((v - reach) / (4.0 * reach)).floor() as i64);
        let to = p.map(|v| ((v + reach) / (4.0 * reach)).floor() as i64);
        let around = (from[0]..=to[0]).flat_map(|x| {
            (from[1]..=to[1]).flat_map(move |y| (from[2]..=to[2]).map(move |z| [x, y, z]))
        });
        let known = around
            .filter_map(|cell| cells.get(&cell))
            .flatten()
            .find(|&&i| near(kept[i as usize], p))
            .copied();
        numbers.push(known.unwrap_or_else(|| {
            let number = kept.len() as u32;
            kept.push(p);
            let own = p.map(|v| (v / (4.0 * reach)).floor() as i64);
            cells.entry(own).or_default().push(number);
            number
        }));
    }
    numbers
}

/// The root of a set, shortening the way to it.
fn root(parents: &mut [u32], mut i: u32) -> u32 {
    while parents[i as usize] != i {
        let up = parents[parents[i as usize] as usize];
        parents[i as usize] = up;
        i = up;
    }
    i
}

fn join(parents: &mut [u32], a: u32, b: u32) {
    let (a, b) = (root(parents, a), root(parents, b));
    parents[a.max(b) as usize] = a.min(b);
}

/// The triangles at one edge, each with whether it runs along the edge from the lower corner.
type Edges = HashMap<(u32, u32), Vec<(u32, bool)>>;

/// The edges of welded triangles. Where the triangles on one side of an edge have a corner in the
/// middle of it that those on the other side have not, as where a large face was divided into parts,
/// the edge is divided there too.
fn edges_of(triangles: &[[V3; 3]], welded: &[[u32; 3]], reach: f64) -> Edges {
    let mut edges = Edges::new();
    for (t, &[a, b, c]) in welded.iter().enumerate() {
        // A triangle that shrank to a line has no side.
        if a == b || b == c || c == a {
            continue;
        }
        for (from, to) in [(a, b), (b, c), (c, a)] {
            let key = (from.min(to), from.max(to));
            edges.entry(key).or_default().push((t as u32, from < to));
        }
    }
    let loose: Vec<(u32, u32)> = (edges.iter())
        .filter(|(_, at_edge)| at_edge.iter().filter(|(_, up)| *up).count() * 2 != at_edge.len())
        .map(|(key, _)| *key)
        .collect();
    let ends: HashSet<u32> = loose.iter().flat_map(|(a, b)| [*a, *b]).collect();
    let mut places: HashMap<u32, V3> = HashMap::new();
    for (corners, numbers) in triangles.iter().zip(welded) {
        for (p, number) in corners.iter().zip(numbers) {
            if ends.contains(number) {
                places.entry(*number).or_insert(*p);
            }
        }
    }
    let mut along_x: Vec<(u32, V3)> = places.iter().map(|(n, p)| (*n, *p)).collect();
    along_x.sort_by(|a, b| a.1[0].total_cmp(&b.1[0]).then(a.0.cmp(&b.0)));
    for (a, b) in loose {
        let (p, q) = (places[&a], places[&b]);
        let way = sub(q, p);
        let long = dot(way, way);
        let (low, high) = (p[0].min(q[0]) - reach, p[0].max(q[0]) + reach);
        let first = along_x.partition_point(|(_, v)| v[0] < low);
        let mut between: Vec<(f64, u32)> = along_x[first..]
            .iter()
            .take_while(|(_, v)| v[0] <= high)
            .filter(|(number, _)| *number != a && *number != b)
            .filter_map(|(number, v)| {
                let t = dot(sub(*v, p), way) / long;
                let off: V3 = std::array::from_fn(|i| v[i] - p[i] - way[i] * t);
                (t > 0.0 && t < 1.0 && length(off) <= reach).then_some((t, *number))
            })
            .collect();
        if between.is_empty() {
            continue;
        }
        between.sort_by(|a, b| a.0.total_cmp(&b.0));
        let at_edge = edges.remove(&(a, b)).unwrap_or_default();
        let stops: Vec<u32> = std::iter::once(a)
            .chain(between.into_iter().map(|(_, number)| number))
            .chain([b])
            .collect();
        for pair in stops.windows(2) {
            let (from, to) = (pair[0], pair[1]);
            let own = edges.entry((from.min(to), from.max(to))).or_default();
            own.extend(at_edge.iter().map(|(t, up)| (*t, *up == (from < to))));
        }
    }
    edges
}

impl Geometry {
    /// The geometry of triangles, `indices` naming three `positions` each. Counted anticlockwise
    /// from outside; where some are not, see [`Validity::Rewound`].
    ///
    /// Surfaces are found by the angle between triangles. How far a round surface lies from its
    /// triangles is estimated from that angle; [`Self::with_deviation`] states it.
    ///
    /// # Errors
    /// When there is no triangle, or a number cannot be used.
    pub fn new(positions: &[V3], indices: &[u32]) -> Result<Self, GeometryError> {
        if positions.iter().flatten().any(|v| !v.is_finite()) {
            return Err(GeometryError::NotFinite);
        }
        let mut triangles = Vec::with_capacity(indices.len() / 3);
        for corners in indices.as_chunks::<3>().0 {
            let [a, b, c] = corners.map(|i| positions.get(i as usize).copied());
            let (Some(a), Some(b), Some(c)) = (a, b, c) else {
                return Err(GeometryError::Index);
            };
            triangles.push([a, b, c]);
        }
        let bounds = bounds_of(triangles.iter().flatten().copied());
        let size = length(sub(bounds.1, bounds.0));
        let reach = WELD + size * WELD_SHARE;
        let numbers = weld(positions, reach);
        let welded: Vec<[u32; 3]> = (indices.as_chunks::<3>().0.iter())
            .map(|t| t.map(|i| numbers[i as usize]))
            .collect();
        let normals: Vec<V3> = triangles
            .iter()
            .map(|&[a, b, c]| {
                let n = cross(sub(b, a), sub(c, a));
                let l = length(n);
                if l > 0.0 { n.map(|v| v / l) } else { [0.0; 3] }
            })
            .collect();
        if normals.iter().all(|n| is_zero(*n)) {
            return Err(GeometryError::Empty);
        }

        let edges = edges_of(&triangles, &welded, reach);
        let odd = edges.values().filter(|e| e.len() % 2 == 1).count();
        let turned = edges
            .values()
            .any(|e| e.iter().filter(|(_, up)| *up).count() * 2 != e.len());
        let validity = match (odd, turned) {
            (0, false) => Validity::Closed,
            (0, true) => Validity::Rewound,
            (edges, _) => Validity::Open { edges },
        };

        let mut parents: Vec<u32> = (0..triangles.len() as u32).collect();
        for at_edge in edges.values() {
            for pair in at_edge.windows(2) {
                join(&mut parents, pair[0].0, pair[1].0);
            }
        }
        let mut shells: HashMap<u32, Shell> = HashMap::new();
        for (t, corners) in triangles.iter().enumerate() {
            if is_zero(normals[t]) {
                continue;
            }
            let (low, high) = bounds_of(*corners);
            let shell = shells
                .entry(root(&mut parents, t as u32))
                .or_insert_with(|| Shell {
                    triangle: t,
                    bounds: (low, high),
                });
            shell.bounds = bounds_of([shell.bounds.0, shell.bounds.1, low, high]);
        }
        let mut shells: Vec<Shell> = shells.into_values().collect();
        shells.sort_unstable_by_key(|s| s.triangle);

        let mut geometry = Self {
            soup: Soup::new(triangles.iter().copied()),
            normals,
            surfaces: Vec::new(),
            deviations: Vec::new(),
            bends: Vec::new(),
            shells,
            validity,
            bounds,
            triangles,
            welded,
        };
        geometry.face_outward();
        geometry.find_surfaces(&edges, None);
        Ok(geometry)
    }

    /// The geometry of meshes that together are one body, each moved by its own matrix, which may
    /// scale and mirror.
    ///
    /// # Errors
    /// As for [`Self::new`].
    pub fn from_meshes<'a>(
        meshes: impl IntoIterator<Item = (&'a crate::mesh::Mesh, &'a Mat4)>,
    ) -> Result<Self, GeometryError> {
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        for (mesh, placed) in meshes {
            let first = positions.len() as u32;
            let points = mesh.positions.iter();
            positions.extend(points.map(|p| apply(placed, p.map(f64::from))));
            let (_, mirrored) = crate::math::normal_transform(placed);
            for &[a, b, c] in mesh.indices.as_chunks::<3>().0 {
                let (b, c) = if mirrored { (c, b) } else { (b, c) };
                indices.extend([a, b, c].map(|i| first.saturating_add(i)));
            }
        }
        Self::new(&positions, &indices)
    }

    /// Names the face each triangle belongs to, as the source of the model knows them. They replace
    /// the surfaces found by angle.
    ///
    /// # Errors
    /// [`GeometryError::Faces`] when there is not one for each triangle.
    pub fn with_faces(mut self, faces: &[u64]) -> Result<Self, GeometryError> {
        if faces.len() != self.triangles.len() {
            return Err(GeometryError::Faces);
        }
        let size = length(sub(self.bounds.1, self.bounds.0));
        let edges = edges_of(&self.triangles, &self.welded, WELD + size * WELD_SHARE);
        self.find_surfaces(&edges, Some(faces));
        Ok(self)
    }

    /// States how far the triangles of round surfaces lie from the true ones, in millimetres: the
    /// tolerance the model was divided with. Flat surfaces are taken as exact.
    ///
    /// # Errors
    /// [`GeometryError::NotFinite`] when it is not a length.
    pub fn with_deviation(mut self, deviation: f64) -> Result<Self, GeometryError> {
        if !deviation.is_finite() || deviation < 0.0 {
            return Err(GeometryError::NotFinite);
        }
        for (own, bend) in self.deviations.iter_mut().zip(&self.bends) {
            *own = if *bend > 0.0 { deviation as f32 } else { 0.0 };
        }
        Ok(self)
    }

    /// Whether there is an inside.
    pub fn validity(&self) -> Validity {
        self.validity
    }

    /// The box around it, in its own frame.
    pub fn bounds(&self) -> (V3, V3) {
        self.bounds
    }

    /// How many triangles it has.
    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// The corners of a triangle in the frame of the body.
    pub fn triangle(&self, triangle: usize) -> Option<[V3; 3]> {
        self.triangles.get(triangle).copied()
    }

    /// The surface a triangle belongs to.
    pub fn surface_of(&self, triangle: usize) -> Option<Surface> {
        self.surfaces.get(triangle).copied()
    }

    /// The triangles of a surface, in rising order.
    pub fn triangles_of(&self, surface: Surface) -> impl Iterator<Item = usize> {
        let all = self.surfaces.iter().enumerate();
        all.filter(move |(_, s)| **s == surface).map(|(t, _)| t)
    }

    /// The greatest distance a true surface may have from its triangles, millimetres.
    pub fn deviation(&self) -> f64 {
        self.deviations.iter().copied().fold(0.0, f32::max).into()
    }

    pub(super) fn normal(&self, triangle: usize) -> V3 {
        self.normals[triangle]
    }

    pub(super) fn deviation_of(&self, triangle: usize) -> f64 {
        self.deviations[triangle].into()
    }

    pub(super) fn bend_of(&self, triangle: usize) -> f64 {
        self.bends[triangle].into()
    }

    pub(super) fn shells(&self) -> &[Shell] {
        &self.shells
    }

    pub(super) fn all_triangles(&self) -> impl Iterator<Item = ([V3; 3], V3)> {
        self.triangles
            .iter()
            .copied()
            .zip(self.normals.iter().copied())
    }

    /// Puts the normals on the outside where the winding does not.
    fn face_outward(&mut self) {
        match self.validity {
            Validity::Closed => {
                let volume: f64 = (self.triangles.iter())
                    .map(|&[a, b, c]| {
                        let o = self.bounds.0;
                        dot(sub(a, o), cross(sub(b, o), sub(c, o)))
                    })
                    .sum();
                // The whole body was wound inside out.
                if volume < 0.0 {
                    for n in &mut self.normals {
                        *n = n.map(|v| -v);
                    }
                }
            }
            Validity::Rewound => {
                let inward: Vec<bool> = (0..self.triangles.len())
                    .map(|t| {
                        let n = self.normals[t];
                        let [a, b, c] = self.triangles[t];
                        let middle: V3 = std::array::from_fn(|i| (a[i] + b[i] + c[i]) / 3.0);
                        // Tilted a little more each time the line passes along an edge.
                        let tilted =
                            |k: f64| [n[0] + 0.013 * k, n[1] - 0.007 * k, n[2] + 0.003 * k];
                        let crossings = [0.0, 1.0, 2.0, 3.0, 5.0, 8.0]
                            .into_iter()
                            .find_map(|k| self.crossings(middle, tilted(k), Some(t)));
                        crossings.is_some_and(|(count, _)| count % 2 == 1)
                    })
                    .collect();
                for (n, inward) in self.normals.iter_mut().zip(inward) {
                    if inward {
                        *n = n.map(|v| -v);
                    }
                }
            }
            Validity::Open { .. } => {}
        }
    }

    /// Sorts the triangles into surfaces, and finds how much each bends away from its neighbours.
    fn find_surfaces(&mut self, edges: &Edges, faces: Option<&[u64]>) {
        let count = self.triangles.len();
        let mut parents: Vec<u32> = (0..count as u32).collect();
        self.deviations = vec![0.0; count];
        self.bends = vec![0.0; count];
        for at_edge in edges.values() {
            let &[(a, _), (b, _)] = at_edge.as_slice() else {
                continue;
            };
            let (s, t) = (a as usize, b as usize);
            let turn = dot(self.normals[s], self.normals[t]);
            let one = faces.map_or(turn >= SMOOTH, |f| f[s] == f[t]);
            if !one {
                continue;
            }
            join(&mut parents, a, b);
            // A face can have a sharp fold in it only when it is flat on both sides of a seam.
            if !(0.0..FLAT).contains(&turn) {
                continue;
            }
            let bend = turn.clamp(-1.0, 1.0).acos();
            // How far a triangle reaches from the edge: it lies along both planes.
            let along = cross(self.normals[s], self.normals[t]);
            let height = |t: usize| {
                let away = cross(self.normals[t], along).map(|v| v / length(along));
                let reaches = self.triangles[t].map(|p| dot(p, away));
                reaches.into_iter().fold(f64::NEG_INFINITY, f64::max)
                    - reaches.into_iter().fold(f64::INFINITY, f64::min)
            };
            // The sagitta of an arc that turns by `bend` over the width of one facet.
            let sagitta = height(s).min(height(t)) / 2.0 * (bend / 4.0).tan();
            for t in [s, t] {
                self.bends[t] = self.bends[t].max(bend as f32);
                self.deviations[t] = self.deviations[t].max(sagitta as f32);
            }
        }
        self.surfaces = if let Some(faces) = faces {
            faces.iter().map(|f| Surface::Supplied(*f)).collect()
        } else {
            let mut numbers: HashMap<u32, u32> = HashMap::new();
            (0..count as u32)
                .map(|t| {
                    let next = numbers.len() as u32;
                    Surface::Inferred(*numbers.entry(root(&mut parents, t)).or_insert(next))
                })
                .collect()
        };
    }

    /// How often a ray from `p` crosses the surface, and the sum of the crossings outward less those
    /// inward. `None` when it passes too close to an edge to tell.
    fn crossings(&self, p: V3, dir: V3, but: Option<usize>) -> Option<(usize, i32)> {
        let (mut count, mut sum) = (0, 0);
        // A box edge that the ray only grazes may bound a triangle it meets.
        let slack = 1e-9 * (1.0 + length(sub(self.bounds.1, self.bounds.0)));
        let meets = |(low, high): &(V3, V3)| {
            let (mut near, mut far) = (0.0_f64, f64::INFINITY);
            for i in 0..3 {
                let (from, to) = (low[i] - slack - p[i], high[i] + slack - p[i]);
                if dir[i] == 0.0 {
                    if from > 0.0 || to < 0.0 {
                        return false;
                    }
                } else {
                    let (s, t) = (from / dir[i], to / dir[i]);
                    near = near.max(s.min(t));
                    far = far.min(s.max(t));
                }
            }
            near <= far
        };
        let all_clear = self.soup.search(meets, |corners, t| {
            if Some(t) == but || is_zero(self.normals[t]) {
                return ControlFlow::Continue(());
            }
            match ray(p, dir, *corners) {
                Crossing::None => {}
                Crossing::Edge => return ControlFlow::Break(()),
                Crossing::Through => {
                    count += 1;
                    sum += if dot(self.normals[t], dir) > 0.0 {
                        1
                    } else {
                        -1
                    };
                }
            }
            ControlFlow::Continue(())
        });
        all_clear.is_continue().then_some((count, sum))
    }

    /// Whether a point in the frame of the body is in its material. A void within it is not.
    /// Meaningless for an open surface, for which it is `false`.
    pub fn contains(&self, p: V3) -> bool {
        if !self.validity.is_solid()
            || (0..3).any(|i| p[i] < self.bounds.0[i] || p[i] > self.bounds.1[i])
        {
            return false;
        }
        for dir in DIRECTIONS {
            if let Some((_, sum)) = self.crossings(p, dir, None) {
                return sum > 0;
            }
        }
        // The solid angle of all triangles, which has no edge to hit.
        let turns: f64 = self
            .all_triangles()
            .map(|([a, b, c], n)| {
                let [a, b, c] = [a, b, c].map(|q| sub(q, p));
                let (la, lb, lc) = (length(a), length(b), length(c));
                let volume = dot(a, cross(b, c));
                let below = la * lb * lc + dot(a, b) * lc + dot(b, c) * la + dot(c, a) * lb;
                let wound = dot(cross(sub(b, a), sub(c, a)), n);
                2.0 * volume.atan2(below) * wound.signum()
            })
            .sum();
        turns > std::f64::consts::TAU
    }

    /// Distance of a point in the frame of the body to its surface.
    pub(super) fn clearance(&self, p: V3) -> f64 {
        distance_to(&self.soup, p)
    }

    /// Gives the triangles in the boxes that `meets` accepts, in no particular order.
    pub(super) fn search(
        &self,
        meets: impl FnMut(&(V3, V3)) -> bool,
        mut found: impl FnMut(usize),
    ) {
        let walk = self.soup.search(meets, |_, t| {
            found(t);
            ControlFlow::<()>::Continue(())
        });
        debug_assert!(walk.is_continue(), "nothing ends the search");
    }

    /// The box around the placed body. It holds the turned box, so it can be larger than needed.
    pub(super) fn placed_bounds(&self, pose: &Mat4) -> (V3, V3) {
        placed_box(self.bounds, pose)
    }
}

/// Distance of a point to the nearest triangle, or infinity when there is none.
fn distance_to(soup: &Soup, p: V3) -> f64 {
    let least = Cell::new(f64::INFINITY);
    let meets = |(low, high): &(V3, V3)| {
        let out: V3 = std::array::from_fn(|i| (low[i] - p[i]).max(p[i] - high[i]).max(0.0));
        dot(out, out) <= least.get()
    };
    let end = soup.search(meets, |corners, _| {
        let way = sub(on_triangle(p, *corners), p);
        let square = dot(way, way);
        if square <= least.get() {
            least.set(square);
        }
        if square > 0.0 {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    });
    if end.is_break() {
        0.0
    } else {
        least.get().sqrt()
    }
}

/// Whether a triangle comes within `limit` of a point.
pub(super) fn is_within(soup: &Soup, p: V3, limit: f64) -> bool {
    let meets =
        |(low, high): &(V3, V3)| (0..3).all(|i| low[i] - limit <= p[i] && p[i] <= high[i] + limit);
    let end = soup.search(meets, |corners, _| {
        let way = sub(on_triangle(p, *corners), p);
        if dot(way, way) <= limit * limit {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    end.is_break()
}

/// The point of a triangle nearest to `p`.
fn on_triangle(p: V3, corners: [V3; 3]) -> V3 {
    let n = cross(sub(corners[1], corners[0]), sub(corners[2], corners[0]));
    let square = dot(n, n);
    let mut best = (f64::INFINITY, corners[0]);
    let mut is_above = square > 0.0;
    for i in 0..3 {
        let (from, to) = (corners[i], corners[(i + 1) % 3]);
        let (edge, way) = (sub(to, from), sub(p, from));
        is_above &= dot(cross(edge, way), n) >= 0.0;
        let long = dot(edge, edge);
        let t = if long > 0.0 {
            (dot(way, edge) / long).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q: V3 = std::array::from_fn(|k| from[k] + edge[k] * t);
        let away = sub(p, q);
        if dot(away, away) < best.0 {
            best = (dot(away, away), q);
        }
    }
    if is_above {
        let height = dot(sub(p, corners[0]), n) / square;
        std::array::from_fn(|k| p[k] - n[k] * height)
    } else {
        best.1
    }
}

/// The box around a placed box.
pub(super) fn placed_box((low, high): (V3, V3), pose: &Mat4) -> (V3, V3) {
    bounds_of((0..8).map(|k| {
        let pick = |i: usize| if k >> i & 1 == 0 { low[i] } else { high[i] };
        apply(pose, [pick(0), pick(1), pick(2)])
    }))
}

enum Crossing {
    None,
    Edge,
    Through,
}

/// How a ray meets a triangle.
fn ray(p: V3, dir: V3, [a, b, c]: [V3; 3]) -> Crossing {
    /// Share of the triangle beside its edges where a hit is not trusted.
    const RIM: f64 = 1e-7;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let q = cross(dir, ac);
    let det = dot(ab, q);
    let size = length(ab) * length(ac);
    if det.abs() < 1e-9 * size {
        // Along the plane: it matters only when the ray runs in the triangle.
        let n = cross(ab, ac);
        let is_away = dot(ap, n).abs() > 1e-9 * size * (length(ap) + 1.0);
        return if is_away {
            Crossing::None
        } else {
            Crossing::Edge
        };
    }
    let u = dot(ap, q) / det;
    let r = cross(ap, ab);
    let v = dot(dir, r) / det;
    if dot(ac, r) / det < 0.0 || u < -RIM || v < -RIM || u + v > 1.0 + RIM {
        Crossing::None
    } else if u < RIM || v < RIM || u + v > 1.0 - RIM {
        Crossing::Edge
    } else {
        Crossing::Through
    }
}
