//! The triangles of a body, and what can be said about the solid they bound.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::ops::ControlFlow;

use crate::math::{Mat4, add, apply, cross, dot, length, normal_transform, scaled, sub};
use crate::mesh::Mesh;
use crate::nearest::{Box3, Soup, around, moved, normal_of, solid_angle};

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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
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
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", content = "number", rename_all = "snake_case")
)]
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
    /// Where the soup keeps each triangle.
    places: Vec<u32>,
    /// Outward, of length 1; zero for a triangle without an area.
    normals: Vec<V3>,
    surfaces: Vec<Surface>,
    /// How far the true surface may lie from each triangle, and the greatest of these.
    deviations: Vec<f32>,
    deviation: f32,
    /// What the host said of round surfaces.
    stated: Option<f32>,
    /// Greatest angle between each triangle and its neighbours on the same surface, radians.
    bends: Vec<f32>,
    shells: Vec<Shell>,
    /// Which of the shells each triangle is in; one without an area may name none.
    shell_of: Vec<u32>,
    validity: Validity,
    bounds: Box3,
}

/// A connected part of the surface.
#[derive(Debug, Clone, Copy)]
pub(super) struct Shell {
    /// The first triangle of it.
    pub triangle: usize,
    pub bounds: Box3,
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
pub(super) fn root(parents: &mut [u32], mut i: u32) -> u32 {
    while parents[i as usize] != i {
        let up = parents[parents[i as usize] as usize];
        parents[i as usize] = up;
        i = up;
    }
    i
}

pub(super) fn join(parents: &mut [u32], a: u32, b: u32) {
    let (a, b) = (root(parents, a), root(parents, b));
    parents[a.max(b) as usize] = a.min(b);
}

/// The axis along which a box is longest.
fn widest((low, high): &Box3) -> usize {
    let size = |k: &usize| high[*k] - low[*k];
    (0..3)
        .max_by(|a, b| size(a).total_cmp(&size(b)))
        .unwrap_or(0)
}

#[cfg(test)]
thread_local! {
    /// How many corners were compared with loose edges.
    static LOOKED_AT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
    let mut sorted: Vec<(u32, V3)> = places.iter().map(|(n, p)| (*n, *p)).collect();
    // Along the axis on which they lie farthest apart: a flat body has none of them apart across it.
    let axis = widest(&around(sorted.iter().map(|(_, p)| *p)));
    sorted.sort_by(|a, b| a.1[axis].total_cmp(&b.1[axis]).then(a.0.cmp(&b.0)));
    for (a, b) in loose {
        let (p, q) = (places[&a], places[&b]);
        let way = sub(q, p);
        let long = dot(way, way);
        let (low, high) = (p[axis].min(q[axis]) - reach, p[axis].max(q[axis]) + reach);
        let first = sorted.partition_point(|(_, v)| v[axis] < low);
        let mut between: Vec<(f64, u32)> = sorted[first..]
            .iter()
            .take_while(|(_, v)| v[axis] <= high)
            .inspect(|_| {
                #[cfg(test)]
                LOOKED_AT.set(LOOKED_AT.get() + 1);
            })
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
        let bounds = around(triangles.iter().flatten().copied());
        let size = length(sub(bounds.1, bounds.0));
        let reach = WELD + size * WELD_SHARE;
        let numbers = weld(positions, reach);
        let welded: Vec<[u32; 3]> = (indices.as_chunks::<3>().0.iter())
            .map(|t| t.map(|i| numbers[i as usize]))
            .collect();
        let normals: Vec<V3> = triangles
            .iter()
            .map(|t| {
                normal_of(t).map_or([0.0; 3], |n| {
                    let l = length(n);
                    n.map(|v| v / l)
                })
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
        let mut shells: Vec<Shell> = Vec::new();
        let mut shell_of = vec![u32::MAX; triangles.len()];
        let mut numbers: HashMap<u32, u32> = HashMap::new();
        for (t, corners) in triangles.iter().enumerate() {
            if is_zero(normals[t]) {
                continue;
            }
            let (low, high) = around(*corners);
            let number = *(numbers.entry(root(&mut parents, t as u32))).or_insert_with(|| {
                shells.push(Shell {
                    triangle: t,
                    bounds: (low, high),
                });
                shells.len() as u32 - 1
            });
            shell_of[t] = number;
            let shell = &mut shells[number as usize];
            shell.bounds = around([shell.bounds.0, shell.bounds.1, low, high]);
        }

        let soup = Soup::new(triangles);
        let mut geometry = Self {
            places: soup.places(),
            soup,
            normals,
            surfaces: Vec::new(),
            deviations: Vec::new(),
            deviation: 0.0,
            stated: None,
            bends: Vec::new(),
            shells,
            shell_of,
            validity,
            bounds,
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
        meshes: impl IntoIterator<Item = (&'a Mesh, &'a Mat4)>,
    ) -> Result<Self, GeometryError> {
        Self::from_parts(meshes.into_iter().map(|(mesh, placed)| {
            let points = mesh.positions.iter().copied();
            (points, mesh.indices.as_slice(), *placed)
        }))
    }

    /// [`Self::from_meshes`] for meshes kept in another way: the positions, the numbers of the corners
    /// and the matrix of each.
    ///
    /// # Errors
    /// As for [`Self::new`].
    pub fn from_parts<'a, P: IntoIterator<Item = [f32; 3]>>(
        parts: impl IntoIterator<Item = (P, &'a [u32], Mat4)>,
    ) -> Result<Self, GeometryError> {
        let (mut positions, mut indices) = (Vec::new(), Vec::new());
        for (points, corners, placed) in parts {
            let first = positions.len();
            positions.extend(points.into_iter().map(|p| apply(&placed, p.map(f64::from))));
            let count = positions.len() - first;
            if corners.iter().any(|&i| i as usize >= count) || positions.len() > u32::MAX as usize {
                return Err(GeometryError::Index);
            }
            let (_, is_mirrored) = normal_transform(&placed);
            for &[a, b, c] in corners.as_chunks::<3>().0 {
                let (b, c) = if is_mirrored { (c, b) } else { (b, c) };
                indices.extend([a, b, c].map(|i| first as u32 + i));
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
        if faces.len() != self.triangle_count() {
            return Err(GeometryError::Faces);
        }
        let size = length(sub(self.bounds.1, self.bounds.0));
        let reach = WELD + size * WELD_SHARE;
        let triangles: Vec<[V3; 3]> = self.all_triangles().map(|(t, _)| t).collect();
        let numbers = weld(triangles.as_flattened(), reach);
        let edges = edges_of(&triangles, numbers.as_chunks().0, reach);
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
        self.stated = Some(deviation as f32);
        self.settle_deviations();
        Ok(self)
    }

    /// Puts what the host said in the place of the estimates.
    fn settle_deviations(&mut self) {
        if let Some(stated) = self.stated {
            for (own, bend) in self.deviations.iter_mut().zip(&self.bends) {
                *own = if *bend > 0.0 { stated } else { 0.0 };
            }
        }
        self.deviation = self.deviations.iter().copied().fold(0.0, f32::max);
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
        self.places.len()
    }

    /// The corners of a triangle in the frame of the body.
    pub fn triangle(&self, triangle: usize) -> Option<[V3; 3]> {
        self.places.get(triangle).map(|&at| self.soup.at(at))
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
        self.deviation.into()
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

    /// The shell a triangle is in.
    pub(super) fn shell_of(&self, triangle: usize) -> usize {
        self.shell_of[triangle] as usize
    }

    /// Whether the true surface may come within `limit` of a point in the frame of the body: each
    /// triangle by as much as it may be off.
    pub(super) fn may_reach(&self, p: V3, limit: f64) -> bool {
        let widest = limit + self.deviation();
        (self.soup).is_near(p, widest, |t| limit + self.deviation_of(t))
    }

    pub(super) fn all_triangles(&self) -> impl Iterator<Item = ([V3; 3], V3)> {
        let corners = self.places.iter().map(|&at| self.soup.at(at));
        corners.zip(self.normals.iter().copied())
    }

    /// Puts the normals on the outside where the winding does not.
    fn face_outward(&mut self) {
        match self.validity {
            Validity::Closed => {
                let is_inverted = self.inverted_shells();
                for (n, shell) in self.normals.iter_mut().zip(&self.shell_of) {
                    if is_inverted.get(*shell as usize) == Some(&true) {
                        *n = n.map(|v| -v);
                    }
                }
            }
            Validity::Rewound => {
                let inward: Vec<bool> = (self.all_triangles().enumerate())
                    .map(|(t, ([a, b, c], n))| {
                        let middle: V3 = std::array::from_fn(|i| (a[i] + b[i] + c[i]) / 3.0);
                        // Tilted a little more each time the line passes along an edge.
                        let tilted =
                            |k: f64| [n[0] + 0.013 * k, n[1] - 0.007 * k, n[2] + 0.003 * k];
                        let crossings = [0.0, 1.0, 2.0, 3.0, 5.0, 8.0].into_iter().find_map(|k| {
                            let mut count = 0;
                            let is_clear =
                                self.crossings(middle, tilted(k), Some(t), |_| count += 1);
                            is_clear.then_some(count)
                        });
                        crossings.is_some_and(|count| count % 2 == 1)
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
        let count = self.triangle_count();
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
                let away = scaled(cross(self.normals[t], along), 1.0 / length(along));
                let reaches = self.soup.at(self.places[t]).map(|p| dot(p, away));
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
        self.settle_deviations();
    }

    /// The shells of a closed body whose triangles were wound inside out.
    ///
    /// A shell and all that lies in it were made together, so the outermost one tells for them: a void
    /// in a solid stays one, and of two solids beside each other either may be the wrong one.
    fn inverted_shells(&self) -> Vec<bool> {
        let mut volumes = vec![0.0; self.shells.len()];
        let o = self.bounds.0;
        for ((corners, _), shell) in self.all_triangles().zip(&self.shell_of) {
            if let Some(volume) = volumes.get_mut(*shell as usize) {
                let [a, b, c] = corners.map(|p| sub(p, o));
                *volume += dot(a, cross(b, c));
            }
        }
        let is_negative: Vec<bool> = volumes.iter().map(|v| *v < 0.0).collect();
        if self.shells.len() == 1 || !is_negative.contains(&true) {
            return is_negative;
        }
        let reach = WELD + length(sub(self.bounds.1, o)) * WELD_SHARE;
        let outermost = |i: usize| {
            // A little within the shell, as another may lie on it from outside.
            let first = self.shells[i].triangle;
            let (corners, normal) = (self.triangle(first), self.normals[first]);
            let step = 4.0 * reach * if is_negative[i] { 1.0 } else { -1.0 };
            let [a, b, c] = corners.unwrap_or_default();
            let middle = scaled(add(add(a, b), c), 1.0 / 3.0);
            let p = add(middle, scaled(normal, step));
            let around = DIRECTIONS.into_iter().find_map(|dir| {
                let mut odd = HashSet::new();
                let is_clear = self.crossings(p, dir, None, |t| {
                    let shell = self.shell_of(t);
                    if !odd.remove(&shell) {
                        odd.insert(shell);
                    }
                });
                is_clear.then_some(odd)
            });
            let all = around.unwrap_or_default().into_iter().chain([i]);
            let volume = |i: &usize| volumes[*i].abs();
            all.max_by(|a, b| volume(a).total_cmp(&volume(b)).then(b.cmp(a)))
        };
        (0..self.shells.len())
            .map(|i| outermost(i).is_some_and(|o| is_negative[o]))
            .collect()
    }

    /// Gives the triangles that a ray from `p` goes through. `false` when it passes too close to an
    /// edge to tell, and then not all of them were given.
    fn crossings(
        &self,
        p: V3,
        dir: V3,
        but: Option<usize>,
        mut through: impl FnMut(usize),
    ) -> bool {
        // A box edge that the ray only grazes may bound a triangle it meets.
        let slack = 1e-9 * (1.0 + length(sub(self.bounds.1, self.bounds.0)));
        let meets = |(low, high): &Box3| {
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
                Crossing::Through => through(t),
            }
            ControlFlow::Continue(())
        });
        all_clear.is_continue()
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
            // The crossings outward less those inward.
            let mut sum = 0;
            let is_clear = self.crossings(p, dir, None, |t| {
                sum += if dot(self.normals[t], dir) > 0.0 {
                    1
                } else {
                    -1
                };
            });
            if is_clear {
                return sum > 0;
            }
        }
        // The solid angle of all triangles, which has no edge to hit.
        let turns: f64 = self
            .all_triangles()
            .map(|([a, b, c], n)| {
                let wound = dot(cross(sub(b, a), sub(c, a)), n);
                solid_angle(p, &[a, b, c]) * wound.signum()
            })
            .sum();
        turns > std::f64::consts::TAU
    }

    /// Distance of a point in the frame of the body to its surface.
    pub(super) fn clearance(&self, p: V3) -> f64 {
        (self.soup.nearest_to(p, f64::INFINITY)).map_or(f64::INFINITY, |n| n.distance)
    }

    /// Gives the triangles in the boxes that `meets` accepts, in no particular order.
    pub(super) fn search(&self, meets: impl FnMut(&Box3) -> bool, mut found: impl FnMut(usize)) {
        let walk = self.soup.search(meets, |_, t| {
            found(t);
            ControlFlow::<()>::Continue(())
        });
        debug_assert!(walk.is_continue(), "nothing ends the search");
    }

    /// The box around the placed body. It holds the turned box, so it can be larger than needed.
    pub(super) fn placed_bounds(&self, pose: &Mat4) -> Box3 {
        moved(&self.bounds, pose)
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// PV-CONTACT-1.2: separate squares, flat along each axis in turn.
    #[test]
    fn an_open_sheet_takes_the_same_work_whichever_way_it_faces() {
        let looked_at = [0, 1, 2].map(|flat| {
            let (mut points, mut indices) = (Vec::new(), Vec::new());
            for i in 0..900_u32 {
                let (u, v) = (f64::from(i % 30) * 2.0, f64::from(i / 30) * 2.0);
                let first = i * 4;
                for (a, b) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                    let mut p = [0.0; 3];
                    p[(flat + 1) % 3] = u + a;
                    p[(flat + 2) % 3] = v + b;
                    points.push(p);
                }
                indices.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
            }
            LOOKED_AT.set(0);
            let sheet = Geometry::new(&points, &indices).unwrap();
            assert_eq!(sheet.validity(), Validity::Open { edges: 3600 });
            LOOKED_AT.get()
        });
        let (least, most) = (looked_at.iter().min(), looked_at.iter().max());
        assert!(
            most.zip(least).is_some_and(|(m, l)| *m <= 2 * l),
            "{looked_at:?}"
        );
        // Of 3,600 corners, each of 3,600 edges is near those of one column.
        assert!(looked_at[0] < 3600 * 3600 / 10, "{looked_at:?}");
    }
}
