//! Copper and board holes share one span and one outline per authored drill.

use ecad_model::board::{PadKind, Via};
use ecad_model::layer::{Layer, LayerSpan, Side};

use crate::copper::Foil;
use crate::mesh::{Mesh, Xy, circle, ring_area};
use crate::{Builder, Z_OPEN, mat};

pub(super) struct Bore<'a> {
    pub ring: Vec<Xy>,
    pub span: LayerSpan,
    pub plated: bool,
    via: Option<&'a Via>,
    bounds: Bounds,
}

impl<'a> Builder<'a> {
    pub(super) fn drills(&self, stack: &[Foil]) -> Vec<Bore<'a>> {
        let mut bores = Vec::new();
        let mut add = |mut ring: Vec<Xy>, plated, via: Option<&'a Via>| {
            let area = ring_area(&ring);
            if area.abs() < 1e-12 {
                return;
            }
            if area < 0.0 {
                ring.reverse();
            }
            bores.push(Bore {
                bounds: Bounds::new(&ring),
                ring,
                span: via.map_or(LayerSpan::THROUGH, |v| v.span),
                plated,
                via,
            });
        };
        for p in &self.board.pads {
            if let Some(d) = &p.drill
                && d.diameter > 0
            {
                add(
                    self.ring(&d.contour(p.position, p.rotation)),
                    d.plated && p.kind != PadKind::NonPlated,
                    None,
                );
            }
        }
        for h in &self.board.holes {
            if h.drill.diameter > 0 {
                add(
                    self.ring(&h.drill.contour(h.position, h.rotation)),
                    h.drill.plated,
                    None,
                );
            }
        }
        for v in &self.board.vias {
            // A missing endpoint can't establish the depth of a blind/buried via.
            if v.drill > 0
                && v.diameter >= v.drill
                && [v.span.from, v.span.to]
                    .iter()
                    .all(|&l| stack.iter().any(|f| f.layer == l))
            {
                add(
                    circle(self.xy(v.position), v.drill as f64 / 2e6, 16),
                    true,
                    Some(v),
                );
            }
        }
        bores.sort_by(|a, b| a.bounds.lo[0].total_cmp(&b.bounds.lo[0]));
        bores
    }

    pub(super) fn barrels(&mut self, stack: &[Foil], bores: &[Bore<'_>]) {
        let edge = self.scene.thickness / 2.0 + Z_OPEN;
        let mut plated = Mesh::new("hole_plating", mat::COPPER);
        let mut barrels = Mesh::new("via_barrels", mat::COPPER);
        let mut rings = Mesh::new("via_rings", mat::COPPER);
        let mut covered = Mesh::new("via_covered", mat::COVERED_COPPER);
        let mut tents = Mesh::new("via_tents", mat::MASK);
        for bore in bores {
            let Some(v) = bore.via else {
                if bore.plated {
                    plated.wall(&bore.ring, -edge, edge, false);
                }
                continue;
            };
            let center = self.xy(v.position);
            let radius = v.drill as f64 / 2e6;
            // 0.6 mil of plating extends into the bore; limit it for microvias.
            let inner = circle(center, radius - 0.01524_f64.min(radius / 4.0), 16);
            let outer = circle(center, v.diameter as f64 / 2e6, 16);
            let annulus = [outer, inner];
            let mut top = None;
            let mut bottom = None;
            for foil in stack.iter().filter(|f| bore.span.contains(f.layer)) {
                let z = foil.ring_z();
                top.get_or_insert(z);
                bottom = Some(z);
                if !self.options.surface || foil.negative_plane {
                    continue;
                }
                let side = foil.layer.side();
                let up = side != Some(Side::Bottom);
                if side.is_some_and(|s| v.tented[s as usize]) {
                    covered.flat(&annulus, z, up);
                    tents.flat(&annulus[1..], z, up);
                } else {
                    rings.flat(&annulus, z, up);
                }
            }
            if let (Some(z0), Some(z1)) = (bottom, top)
                && z0 < z1
            {
                barrels.wall(&annulus[1], z0, z1, false);
            }
        }
        self.scene
            .meshes
            .extend([plated, barrels, rings, covered, tents]);
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    lo: Xy,
    hi: Xy,
}

impl Bounds {
    fn new(points: &[Xy]) -> Self {
        let mut lo = points[0];
        let mut hi = points[0];
        for p in &points[1..] {
            for i in 0..2 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        Self { lo, hi }
    }

    fn overlaps(self, other: Self) -> bool {
        (0..2).all(|i| self.hi[i] > other.lo[i] && self.lo[i] < other.hi[i])
    }
}

// Sorted lower bounds narrow the search to a strip around the current triangle.
// Physical drill coordinates do not depend on the viewing side.
pub(super) struct Cuts<'a> {
    holes: Vec<&'a Bore<'a>>,
    width: f64,
}

impl<'a> Cuts<'a> {
    pub fn on(bores: &'a [Bore<'a>], layer: Layer) -> Self {
        let holes: Vec<_> = bores.iter().filter(|b| b.span.contains(layer)).collect();
        let width = holes
            .iter()
            .map(|h| h.bounds.hi[0] - h.bounds.lo[0])
            .fold(0.0, f64::max);
        Self { holes, width }
    }

    /// Remove bores even when only part of a track, via-in-pad, or pour intersects
    /// one. Earcut's inner rings alone cannot describe those edge crossings.
    pub fn apply(&self, mesh: &mut Mesh) {
        if self.holes.is_empty() || mesh.is_empty() {
            return;
        }
        let old = std::mem::take(&mut mesh.indices);
        mesh.indices.reserve(old.len());
        let mut work = Vec::new();
        let mut changed = false;
        for tri in old.as_chunks::<3>().0 {
            let xy = tri.map(|i| {
                let [x, y, _] = mesh.positions[i as usize];
                [f64::from(x), f64::from(y)]
            });
            let bounds = Bounds::new(&xy);
            let start = self
                .holes
                .partition_point(|h| h.bounds.lo[0] + self.width < bounds.lo[0]);
            let up = mesh.normals[tri[0] as usize][2] > 0.0;
            let Some(first) = self.overlap(&xy, up, bounds, start) else {
                mesh.indices.extend(tri);
                continue;
            };
            changed = true;
            let z = f64::from(mesh.positions[tri[0] as usize][2]);
            split(xy.to_vec(), &self.holes[first].ring, first + 1, &mut work);
            while let Some((part, next)) = work.pop() {
                let b = Bounds::new(&part);
                if let Some(index) = self.overlap(&part, up, b, next) {
                    split(part, &self.holes[index].ring, index + 1, &mut work);
                } else {
                    mesh.flat(&[part], z, up);
                }
            }
        }
        if changed {
            // Bounds and GLB accessors include every vertex, even unreferenced
            // ones. Drop vertices owned solely by removed copper.
            let mut remap = vec![u32::MAX; mesh.positions.len()];
            for &i in &mesh.indices {
                remap[i as usize] = 0;
            }
            let mut count = 0;
            for (old, index) in remap.iter_mut().enumerate() {
                if *index != u32::MAX {
                    *index = count as u32;
                    mesh.positions[count] = mesh.positions[old];
                    mesh.normals[count] = mesh.normals[old];
                    count += 1;
                }
            }
            mesh.positions.truncate(count);
            mesh.normals.truncate(count);
            for i in &mut mesh.indices {
                *i = remap[*i as usize];
            }
        }
    }

    fn overlap(&self, p: &[Xy], up: bool, bounds: Bounds, start: usize) -> Option<usize> {
        self.holes[start..]
            .iter()
            .take_while(|h| h.bounds.lo[0] <= bounds.hi[0])
            .position(|h| {
                bounds.overlaps(h.bounds) && !apart(&h.ring, true, p) && !apart(p, up, &h.ring)
            })
            .map(|i| i + start)
    }
}

fn cross(a: Xy, b: Xy, p: Xy) -> f64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

// Separating axes of a convex ring. Touching edges don't require a split.
fn apart(a: &[Xy], ccw: bool, b: &[Xy]) -> bool {
    let sign = if ccw { 1.0 } else { -1.0 };
    a.iter().zip(a.iter().cycle().skip(1)).any(|(&p, &q)| {
        (p[0] - q[0]).abs() + (p[1] - q[1]).abs() > 1e-12
            && b.iter().all(|&v| sign * cross(p, q, v) <= 1e-12)
    })
}

// Successive half-plane cuts leave disjoint convex polygons outside the bore.
// Keep the input winding so the same algorithm handles bottom-side artwork.
fn split(mut piece: Vec<Xy>, hole: &[Xy], next: usize, work: &mut Vec<(Vec<Xy>, usize)>) {
    for (&a, &b) in hole.iter().zip(hole.iter().cycle().skip(1)) {
        if piece.len() < 3 {
            break;
        }
        if piece.iter().all(|&p| cross(a, b, p) >= 0.0) {
            continue;
        }
        let mut outside = Vec::with_capacity(piece.len() + 1);
        let mut inside = Vec::with_capacity(piece.len() + 1);
        let mut prev = piece[piece.len() - 1];
        let mut d0 = cross(a, b, prev);
        for p in piece {
            let d = cross(a, b, p);
            if d0 * d < 0.0 {
                let t = d0 / (d0 - d);
                let q = [
                    prev[0] + t * (p[0] - prev[0]),
                    prev[1] + t * (p[1] - prev[1]),
                ];
                outside.push(q);
                inside.push(q);
            }
            if d <= 0.0 {
                outside.push(p);
            }
            if d >= 0.0 {
                inside.push(p);
            }
            prev = p;
            d0 = d;
        }
        if outside.len() >= 3 && ring_area(&outside).abs() > 1e-12 {
            work.push((outside, next));
        }
        piece = inside;
    }
}
