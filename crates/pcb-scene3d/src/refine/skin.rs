//! A model as faces that share edges, whether its file has exact surfaces or triangles: what the
//! search for writing works on.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::Vec3;
use crate::loaders::LoadedModel;
use crate::math::{cross, dot, length, normalize, sub};
#[cfg(feature = "step")]
use crate::step::source::{Source, Surface};

/// An outline of a face.
pub(super) struct Ring {
    /// Its edges, by their place in [`Skin::sides`].
    pub edges: Vec<usize>,
    /// Points along it; the last one is the first again.
    pub line: Vec<Vec3>,
    /// Whether the face goes on around it, so that something can stand or sink in there.
    pub is_inner: bool,
}

pub(super) struct Face {
    /// The `ADVANCED_FACE` in a STEP file.
    #[cfg(feature = "step")]
    pub id: u64,
    pub rings: Vec<Ring>,
    /// Outward, for a flat face.
    pub flat: Option<Vec3>,
    pub triangles: Vec<[Vec3; 3]>,
    pub area: f64,
    /// Which triangles of a triangle model it is made of: the mesh, and the place in it.
    pub cells: Vec<(usize, usize)>,
}

/// The faces of a model in its coordinates, and which of them meet.
#[derive(Default)]
pub(super) struct Skin {
    pub faces: Vec<Face>,
    /// The faces on each edge.
    pub sides: Vec<Vec<usize>>,
    /// The `EDGE_CURVE` of each edge, in a STEP file.
    #[cfg(feature = "step")]
    pub edge_ids: Vec<u64>,
}

pub(super) fn area(triangles: &[[Vec3; 3]]) -> f64 {
    triangles.iter().map(|t| length(across(t))).sum::<f64>() / 2.0
}

fn across([a, b, c]: &[Vec3; 3]) -> Vec3 {
    cross(sub(*b, *a), sub(*c, *a))
}

/// The diagonal of the box around some points.
fn reach(line: &[Vec3]) -> f64 {
    let (lo, hi) = super::bounds(line.iter().copied());
    length(sub(hi, lo))
}

impl Skin {
    /// Reads the faces of a STEP file. A body that stands in several places is looked at in the first.
    #[cfg(feature = "step")]
    pub fn of_step(source: &Source) -> Result<Self, crate::loaders::ModelError> {
        use crate::math::{IDENTITY, apply, direction};

        let shape = source.shape(&std::sync::atomic::AtomicBool::new(false))?;
        let mut out = Self::default();
        let mut edges: HashMap<u64, usize> = HashMap::new();
        for (&id, face) in source.faces() {
            let body = source.shells().get(&face.shell).map(|s| s.body);
            let body = body.and_then(|b| source.bodies().get(&b));
            let place = body.and_then(|b| b.placements.first()).unwrap_or(&IDENTITY);
            let own = shape.faces.get(&id).map_or(&[][..], Vec::as_slice);
            let triangles: Vec<_> = own.iter().map(|t| t.map(|p| apply(place, p))).collect();
            let mut rings: Vec<Ring> = Vec::new();
            for ring in &face.loops {
                let mut line: Vec<Vec3> = Vec::new();
                for e in &ring.edges {
                    let mut points = source.chords(shape, e.edge);
                    if !e.forward {
                        points.reverse();
                    }
                    let points = points.into_iter().skip(usize::from(!line.is_empty()));
                    line.extend(points.map(|p| apply(place, p)));
                }
                let mut own = Vec::new();
                for e in &ring.edges {
                    let next = edges.len();
                    let place = *edges.entry(e.edge).or_insert(next);
                    if place == next {
                        out.edge_ids.push(e.edge);
                    }
                    own.push(place);
                }
                rings.push(Ring {
                    edges: own,
                    line,
                    is_inner: false,
                });
            }
            let flat = match &face.surface {
                Surface::Plane(frame) => {
                    let sign = if face.is_along_normal { 1.0 } else { -1.0 };
                    Some(normalize(direction(place, frame.axis.map(|v| v * sign))))
                }
                _ => None,
            };
            find_inner(&mut rings, flat.is_some(), &triangles);
            out.faces.push(Face {
                id,
                rings,
                flat,
                area: area(&triangles),
                triangles,
                cells: Vec::new(),
            });
        }
        out.sides = vec![Vec::new(); edges.len()];
        out.meet();
        Ok(out)
    }

    fn meet(&mut self) {
        for (i, face) in self.faces.iter().enumerate() {
            for e in face.rings.iter().flat_map(|r| &r.edges) {
                if !self.sides[*e].contains(&i) {
                    self.sides[*e].push(i);
                }
            }
        }
    }

    /// Finds the flat faces that the triangles of a model make up. Each other triangle is a face.
    pub fn of_meshes(model: &LoadedModel) -> Self {
        let mut out = Self::default();
        // Triangles over shared corners, whichever mesh they are in.
        let mut corners: HashMap<[u32; 3], u32> = HashMap::new();
        let mut points: Vec<Vec3> = Vec::new();
        let mut cells: Vec<([u32; 3], (usize, usize))> = Vec::new();
        let mut seen = HashSet::new();
        for (m, mesh) in model.meshes.iter().enumerate() {
            for (k, t) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
                let t = t.map(|i| {
                    let p = mesh.positions[i as usize];
                    // Adding 0 makes one zero of both.
                    *corners
                        .entry(p.map(|v| (v + 0.0).to_bits()))
                        .or_insert_with(|| {
                            points.push(p.map(f64::from));
                            points.len() as u32 - 1
                        })
                });
                let mut key = t;
                key.sort_unstable();
                // The back of a two-sided face goes where its front goes.
                let is_line = key[0] == key[1] || key[1] == key[2];
                if seen.insert(key) && !is_line {
                    cells.push((t, (m, k)));
                }
            }
        }
        let sides = split_sides(&cells, &points);
        let mut around: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for (i, own) in sides.iter().enumerate() {
            for &(a, b) in own {
                around.entry((a.min(b), a.max(b))).or_default().push(i);
            }
        }
        let corner = |v: u32| points[v as usize];
        let mesh_of = |i: usize| cells[i].1.0;
        let mut region_of = vec![usize::MAX; cells.len()];
        let mut regions: Vec<(Vec<usize>, Vec3)> = Vec::new();
        // Three corners in a line have no plane of their own. They close the gap between the triangles
        // beside them, whose corners do not meet, and go with one of those.
        let is_thin = |t: &[Vec3; 3]| {
            let sides = [
                length(sub(t[1], t[0])),
                length(sub(t[2], t[1])),
                length(sub(t[0], t[2])),
            ];
            length(across(t)) < 1e-4 * sides.iter().copied().fold(0.0, f64::max).powi(2)
        };
        for first in 0..cells.len() {
            if region_of[first] != usize::MAX || is_thin(&cells[first].0.map(corner)) {
                continue;
            }
            let normal = normalize(across(&cells[first].0.map(corner)));
            let from = corner(cells[first].0[0]);
            region_of[first] = regions.len();
            let mut region = vec![first];
            let mut next = 0;
            while let Some(&t) = region.get(next) {
                next += 1;
                for &(a, b) in &sides[t] {
                    for &other in &around[&(a.min(b), a.max(b))] {
                        let is_flat = || {
                            let own = cells[other].0.map(corner);
                            (own.iter()).all(|p| dot(sub(*p, from), normal).abs() <= FLAT_MM)
                                && (is_thin(&own) || dot(normalize(across(&own)), normal) > 0.99)
                        };
                        if region_of[other] == usize::MAX
                            && mesh_of(other) == mesh_of(first)
                            && is_flat()
                        {
                            region_of[other] = regions.len();
                            region.push(other);
                        }
                    }
                }
            }
            regions.push((region, normal));
        }
        let mut numbers: HashMap<(u32, u32), usize> = HashMap::new();
        for (region, normal) in &regions {
            // The border runs along the sides that no other triangle of the region has.
            let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
            let all = || region.iter().flat_map(|t| sides[*t].iter().copied());
            let own: HashSet<(u32, u32)> = all().collect();
            let mut starts = Vec::new();
            for (a, b) in all().filter(|(a, b)| !own.contains(&(*b, *a))) {
                next.entry(a).or_default().push(b);
                starts.push(a);
            }
            let mut rings = Vec::new();
            for start in starts {
                let mut line = vec![start];
                let mut v = start;
                while let Some(b) = next.get_mut(&v).and_then(Vec::pop) {
                    line.push(b);
                    v = b;
                    if v == start {
                        break;
                    }
                }
                if line.len() < 4 {
                    continue;
                }
                let edges = line.windows(2).map(|p| {
                    let key = (p[0].min(p[1]), p[0].max(p[1]));
                    let next = numbers.len();
                    *numbers.entry(key).or_insert(next)
                });
                rings.push(Ring {
                    edges: edges.collect(),
                    line: line.iter().map(|v| corner(*v)).collect(),
                    is_inner: false,
                });
            }
            let triangles: Vec<_> = region.iter().map(|t| cells[*t].0.map(corner)).collect();
            find_inner(&mut rings, true, &triangles);
            out.faces.push(Face {
                #[cfg(feature = "step")]
                id: 0,
                rings,
                flat: Some(*normal),
                area: area(&triangles),
                triangles,
                cells: region.iter().map(|t| cells[*t].1).collect(),
            });
        }
        out.sides = vec![Vec::new(); numbers.len()];
        out.meet();
        out
    }

    /// Groups of faces that hang together without crossing the inner outlines of a face: for each
    /// face its group.
    pub fn groups(&self) -> Vec<usize> {
        let mut cut = vec![false; self.sides.len()];
        for ring in self.faces.iter().flat_map(|f| &f.rings) {
            for e in ring.edges.iter().filter(|_| ring.is_inner) {
                cut[*e] = true;
            }
        }
        let mut group = vec![usize::MAX; self.faces.len()];
        let mut count = 0;
        for first in 0..self.faces.len() {
            if group[first] != usize::MAX {
                continue;
            }
            let mut open = vec![first];
            group[first] = count;
            while let Some(f) = open.pop() {
                for e in self.faces[f].rings.iter().flat_map(|r| &r.edges) {
                    for &other in self.sides[*e].iter().filter(|_| !cut[*e]) {
                        if group[other] == usize::MAX {
                            group[other] = count;
                            open.push(other);
                        }
                    }
                }
            }
            count += 1;
        }
        group
    }

    /// What is left of the triangles without some faces, as points.
    pub fn points(&self, faces: &BTreeSet<usize>) -> impl Iterator<Item = Vec3> {
        let own = faces.iter().filter_map(|f| self.faces.get(*f));
        own.flat_map(|f| f.triangles.iter().flatten().copied())
    }
}

/// How far a triangle may leave the plane of a flat face, mm: the rounding of a file's coordinates.
const FLAT_MM: f64 = 1e-3;

fn edges_of([a, b, c]: [u32; 3]) -> [(u32, u32); 3] {
    [(a, b), (b, c), (c, a)]
}

/// The sides of each triangle, cut where the corner of another one lies on them: programs that cut
/// faces into triangles leave out corners in the middle of a straight line.
fn split_sides(cells: &[([u32; 3], (usize, usize))], points: &[Vec3]) -> Vec<Vec<(u32, u32)>> {
    let mut out: Vec<Vec<(u32, u32)>> = cells.iter().map(|c| edges_of(c.0).to_vec()).collect();
    let mut uses: HashMap<(u32, u32), usize> = HashMap::new();
    for (a, b) in out.iter().flatten() {
        *uses.entry((*a.min(b), *a.max(b))).or_default() += 1;
    }
    let is_open = |(a, b): &(u32, u32)| uses.get(&(*a.min(b), *a.max(b))) == Some(&1);
    let ends = out.iter().flatten().filter(|s| is_open(s));
    let ends: BTreeSet<u32> = ends.flat_map(|(a, b)| [*a, *b]).collect();
    let at = |v: u32| points[v as usize];
    let mut ends: Vec<u32> = ends.into_iter().collect();
    ends.sort_by(|a, b| at(*a)[0].total_cmp(&at(*b)[0]));
    let mut work = 0;
    for own in &mut out {
        let mut cut = Vec::with_capacity(own.len());
        for &(a, b) in own.iter() {
            let (pa, pb) = (at(a), at(b));
            let way = sub(pb, pa);
            let long = length(way);
            let mut between: Vec<(f64, u32)> = Vec::new();
            if is_open(&(a, b)) && long > 0.0 && work < MAX_WORK {
                let (low, high) = (pa[0].min(pb[0]) - ON_MM, pa[0].max(pb[0]) + ON_MM);
                let first = ends.partition_point(|v| at(*v)[0] < low);
                let near = ends[first..].iter().take_while(|v| at(**v)[0] <= high);
                for &v in near {
                    work += 1;
                    let from = sub(at(v), pa);
                    let along = dot(from, way) / long;
                    let off = length(cross(from, way)) / long;
                    if off < ON_MM && along > ON_MM && along < long - ON_MM {
                        between.push((along, v));
                    }
                }
            }
            between.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut from = a;
            for v in between.into_iter().map(|(_, v)| v).chain([b]) {
                cut.push((from, v));
                from = v;
            }
        }
        *own = cut;
    }
    out
}

/// How near a corner is to a side that it lies on, mm.
const ON_MM: f64 = 1e-4;
/// Most corners looked at for that. A model of loose triangles alone has no faces to find.
const MAX_WORK: usize = 50_000_000;

/// Tells the outer outline of a face from those within it. Not every writer names the outer one.
fn find_inner(rings: &mut [Ring], is_flat: bool, triangles: &[[Vec3; 3]]) {
    let sizes: Vec<f64> = rings.iter().map(|r| reach(&r.line)).collect();
    let outer = (0..rings.len()).max_by(|&a, &b| sizes[a].total_cmp(&sizes[b]));
    for (i, ring) in rings.iter_mut().enumerate() {
        if Some(i) == outer {
            continue;
        }
        // Both ends of a tube are outlines too, but there the surface goes on across the plane of the
        // outline and not along it.
        ring.is_inner = is_flat
            || super::plane_of(&ring.line).is_some_and(|n| {
                let own: HashSet<[i64; 3]> = ring.line.iter().map(rounded).collect();
                let at_ring = |t: &&[Vec3; 3]| t.iter().any(|p| own.contains(&rounded(p)));
                let (mut along, mut whole) = (0.0, 0.0);
                for t in triangles.iter().filter(at_ring) {
                    let twice = across(t);
                    along += dot(twice, n).abs();
                    whole += length(twice);
                }
                along > 0.7 * whole
            });
    }
}

/// A point to compare by, to a tenth of a micrometre.
fn rounded(p: &Vec3) -> [i64; 3] {
    p.map(|v| (v * 1e4).round() as i64)
}
