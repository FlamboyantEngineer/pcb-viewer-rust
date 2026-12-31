//! Which triangle a ray meets first.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::sync::Arc;

use ecad_field::geometry::{cross, dot, sub};
use ecad_field::{Transform, V3};

use super::grid::Grid;
use super::{Clip, CpuMesh, ray_box};

/// The corners of one of a mesh's triangles, in the mesh's own frame.
pub fn face(mesh: &CpuMesh, indices: [u32; 3]) -> Option<[[f32; 3]; 3]> {
    let vertices = mesh.vertices.as_chunks::<6>().0;
    let vertex = |index: u32| vertices.get(index as usize)?.first_chunk().copied();
    let [a, b, c] = indices;
    Some([vertex(a)?, vertex(b)?, vertex(c)?])
}

/// Identity of a mesh's shared vertex and index buffers: placements of one model have
/// the same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BufferKey(usize, usize);

#[doc(hidden)]
impl BufferKey {
    pub fn of(m: &CpuMesh) -> Self {
        Self(
            Arc::as_ptr(&m.vertices).cast::<f32>().addr(),
            Arc::as_ptr(&m.indices).cast::<u32>().addr(),
        )
    }
}

/// The vertices and the triangles of a mesh ([`CpuMesh::buffers`]). What is found by a [`BufferKey`] keeps them,
/// so that no other buffers get their addresses.
pub(crate) type Buffers = (Arc<[f32]>, Arc<[u32]>);

/// A surface that a ray may meet.
#[doc(hidden)]
#[derive(Clone)]
pub struct Candidate<'a, T> {
    pub mesh: &'a CpuMesh,
    /// What takes parts of it away.
    pub clip: Option<&'a Clip>,
    pub cut_face: bool,
    /// What is drawn on it, such as fields, the last on top.
    pub parts: Vec<&'a T>,
}

struct Struck {
    distance: f64,
    /// How much of the way along the ray goes across the surface, from 0 to 1.
    steep: f64,
    primitive: u32,
    weights: [f64; 3],
}

/// A place on one of several surfaces.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct Spot {
    /// Which of them.
    pub surface: usize,
    pub triangle: u32,
    /// How much each of its corners counts.
    pub weights: [f64; 3],
}

/// A mesh that was met.
struct Met {
    // Held so that the addresses in its key stay its own.
    _buffers: Buffers,
    grid: Grid,
}

/// The surfaces already met, indexed in their own frame so that placements share them.
#[derive(Default)]
pub struct Picker {
    grids: HashMap<BufferKey, Met>,
}

/// Two-sided, in double precision so that the place it gives is as good as the vertices are.
pub fn intersect(origin: V3, dir: V3, [a, b, c]: [V3; 3]) -> Option<(f64, [f64; 3])> {
    let (ab, ac) = (sub(b, a), sub(c, a));
    let p = cross(dir, ac);
    let det = dot(ab, p);
    if det == 0.0 {
        return None;
    }
    let t = sub(origin, a);
    let u = dot(t, p) / det;
    let q = cross(t, ab);
    let v = dot(dir, q) / det;
    let distance = dot(ac, q) / det;
    // A ray along a shared edge must not slip between the two triangles.
    let edge = -1e-9;
    let inside = u >= edge && v >= edge && u + v <= 1.0 - edge && distance >= 0.0;
    inside.then(|| (distance, [1.0 - u - v, u, v].map(|w| w.clamp(0.0, 1.0))))
}

impl Picker {
    /// Forgets all surfaces but these.
    pub fn retain<'a>(&mut self, meshes: impl IntoIterator<Item = &'a CpuMesh>) {
        let used: std::collections::HashSet<_> = meshes.into_iter().map(BufferKey::of).collect();
        self.keep(|key| used.contains(key));
    }

    /// How many surfaces it has indexed.
    pub fn indexed(&self) -> usize {
        self.grids.len()
    }

    /// Forgets all surfaces but those whose buffers `is_used` knows.
    pub fn keep(&mut self, is_used: impl Fn(&BufferKey) -> bool) {
        self.grids.retain(|key, _| is_used(key));
    }

    /// The first place at which the ray meets the mesh where `clip` leaves it.
    fn hit(
        &mut self,
        mesh: &CpuMesh,
        clip: Option<&Clip>,
        origin: V3,
        dir: V3,
        limit: f64,
    ) -> Option<Struck> {
        let there = |distance: f64| clip.is_none_or(|c| !c.removes_along(origin, dir, distance));
        let single = |v: V3| v.map(|x| x as f32);
        let (near, _) = ray_box(single(origin), single(dir), &padded(&mesh.bounds))?;
        // Avoid indexing a board behind a component. Leave room for the
        // single-precision box intersection at a distant camera.
        if f64::from(near) > limit + 8.0 * slack(limit) {
            return None;
        }
        let back = Transform::new(mesh.transform.map(f64::from))
            .ok()?
            .inverse();
        let (origin, dir) = (back.point(origin), back.direction(dir));
        let met = (self.grids.entry(BufferKey::of(mesh))).or_insert_with(|| Met {
            _buffers: mesh.buffers(),
            grid: Grid::new(mesh),
        });
        let (near, far) = ray_box(single(origin), single(dir), &padded(&met.grid.bounds))?;
        let far = far.min(limit as f32);
        let mut best: Option<Struck> = None;
        for i in (met.grid).along(single(origin), single(dir), near, far) {
            let Some(corners) = mesh.triangle(i as usize) else {
                continue;
            };
            if let Some((distance, weights)) = intersect(origin, dir, corners)
                && best.as_ref().is_none_or(|b| distance < b.distance)
                && there(distance)
            {
                let across = cross(sub(corners[1], corners[0]), sub(corners[2], corners[0]));
                let long = (dot(across, across) * dot(dir, dir)).sqrt();
                best = Some(Struck {
                    distance,
                    steep: (dot(across, dir) / long).abs().max(1e-3),
                    primitive: i,
                    weights,
                });
            }
        }
        best
    }

    /// The nearest of the surfaces on the ray, with the distance and the place on it. Of surfaces at the same place it is one
    /// that something is drawn on before one without, then the last.
    pub fn place<'a, T: 'a, C: Borrow<Candidate<'a, T>>>(
        &mut self,
        candidates: impl IntoIterator<Item = C>,
        origin: V3,
        dir: V3,
    ) -> Option<(f64, Spot, C)> {
        let (surface, hit, on) = self.first(candidates, origin, dir)?;
        let spot = Spot {
            surface,
            triangle: hit.primitive,
            weights: hit.weights,
        };
        Some((hit.distance, spot, on))
    }

    /// The place in the list and the distance of the surface that [`Self::place`] finds.
    pub fn nearest<'a, T: 'a, C: Borrow<Candidate<'a, T>>>(
        &mut self,
        candidates: impl IntoIterator<Item = C>,
        origin: V3,
        dir: V3,
    ) -> Option<(usize, f64)> {
        let (place, hit, _) = self.first(candidates, origin, dir)?;
        Some((place, hit.distance))
    }

    /// Whether the ray meets any of the surfaces nearer than at `before`. The first one found is
    /// enough.
    pub fn hides<'a, T: 'a, C: Borrow<Candidate<'a, T>>>(
        &mut self,
        candidates: impl IntoIterator<Item = C>,
        origin: V3,
        dir: V3,
        before: f64,
    ) -> bool {
        candidates.into_iter().any(|on| {
            let on = on.borrow();
            let hit = self.hit(on.mesh, on.clip, origin, dir, before);
            hit.is_some_and(|hit| hit.distance < before)
        })
    }

    fn first<'a, T: 'a, C: Borrow<Candidate<'a, T>>>(
        &mut self,
        candidates: impl IntoIterator<Item = C>,
        origin: V3,
        dir: V3,
    ) -> Option<(usize, Struck, C)> {
        let mut best: Option<(usize, Struck, C)> = None;
        for (place, item) in candidates.into_iter().enumerate() {
            let candidate = item.borrow();
            // Surfaces in one plane are found apart by the more the lower the ray meets them.
            let limit = best.as_ref().map_or(f64::INFINITY, |(_, h, _)| {
                h.distance + slack(h.distance) / h.steep
            });
            let Some(hit) = self.hit(candidate.mesh, candidate.clip, origin, dir, limit) else {
                continue;
            };
            let wins = best.as_ref().is_none_or(|(_, old, on)| {
                let gap = hit.distance - old.distance;
                if gap.abs() * hit.steep.max(old.steep) <= slack(old.distance) {
                    !candidate.parts.is_empty() || on.borrow().parts.is_empty()
                } else {
                    gap < 0.0
                }
            });
            if wins {
                best = Some((place, hit, item));
            }
        }
        best
    }
}

/// What rounding can move a hit by, across the surface: far less than the thickness of a coating.
pub fn slack(distance: f64) -> f64 {
    distance.abs() * 1e-7 + 1e-5
}

/// A box with room for rounding, also when it is flat.
pub fn padded(b: &([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
    let pad = |v: f32| v.abs() * 1e-6 + 1e-4;
    (b.0.map(|v| v - pad(v)), b.1.map(|v| v + pad(v)))
}
