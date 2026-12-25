//! Triangle meshes and the few solids a board needs: flat faces, walls and prisms.

use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::single::SingleFloatOverlay;

use crate::SceneLayer;
use crate::math::{Mat4, apply, cross, normalize, sub};

/// Most holes triangulated in one piece. Earcut joins each hole to the outline built so far,
/// so one face costs about holes × vertices: a solder mask with 20,000 openings took seconds.
/// A face with more holes is cut in two, recursively, before triangulation.
const MAX_HOLES: usize = 512;
/// Deepest such cut, a bound for degenerate input: 2^24 pieces is far past any board.
const MAX_SPLITS: usize = 24;

/// A 2D point in millimetres.
pub type Xy = [f64; 2];

/// A triangle mesh with one material and flat normals.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    /// Name, shown in viewers and used to pick objects.
    pub name: String,
    /// Index into the material list of whatever owns the mesh.
    pub material: usize,
    /// Vertex positions, millimetres.
    pub positions: Vec<[f32; 3]>,
    /// Vertex normals.
    pub normals: Vec<[f32; 3]>,
    /// Triangles, three vertex indices each, counter-clockwise seen from the front.
    pub indices: Vec<u32>,
}

impl Mesh {
    /// An empty mesh.
    pub fn new(name: impl Into<String>, material: usize) -> Self {
        Self {
            name: name.into(),
            material,
            ..Self::default()
        }
    }

    /// Visibility group for a board mesh from [`crate::Scene::meshes`].
    ///
    /// Inner copper uses one-based `inner_copper_N` IDs in stack order. Annular lands
    /// belong to their foil; plated walls, plated edges and via fill belong to `vias`. A coating can also
    /// require a second visible layer, see [`Self::requires_layer`].
    /// Components are grouped by their component nodes, outside this list.
    pub fn layer_id(&self) -> &str {
        layer_id(&self.name)
    }

    /// An additional foil required to show relief above the flat solder mask.
    pub fn requires_layer(&self) -> Option<&'static str> {
        requires_layer(&self.name)
    }

    /// The layer that [`Self::layer_id`] names.
    pub fn layer(&self) -> SceneLayer {
        SceneLayer::from_id(self.layer_id()).unwrap_or(SceneLayer::Board)
    }

    /// The layer that [`Self::requires_layer`] names.
    pub fn requires(&self) -> Option<SceneLayer> {
        self.requires_layer().and_then(SceneLayer::from_id)
    }

    /// Whether the mesh has no triangles.
    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    fn vertex(&mut self, p: [f64; 3], n: [f64; 3]) -> u32 {
        let i = self.positions.len() as u32;
        self.positions.push([p[0] as f32, p[1] as f32, p[2] as f32]);
        self.normals.push([n[0] as f32, n[1] as f32, n[2] as f32]);
        i
    }

    /// Adds a triangle with a computed flat normal.
    pub fn triangle(&mut self, a: [f64; 3], b: [f64; 3], c: [f64; 3]) {
        let n = normalize(cross(sub(b, a), sub(c, a)));
        let i = self.vertex(a, n);
        self.vertex(b, n);
        self.vertex(c, n);
        self.indices.extend([i, i + 1, i + 2]);
    }

    /// Adds a triangle with given vertex normals, falling back to the flat normal where a
    /// normal is missing.
    pub fn triangle_with_normals(&mut self, p: [[f64; 3]; 3], n: [Option<[f64; 3]>; 3]) {
        let flat = normalize(cross(sub(p[1], p[0]), sub(p[2], p[0])));
        let i = self.positions.len() as u32;
        for k in 0..3 {
            let nk = n[k].map_or(flat, normalize);
            // A normal pointing against the winding is a seam artefact; use the flat one.
            let nk = if nk[0] * flat[0] + nk[1] * flat[1] + nk[2] * flat[2] < 0.0 {
                flat
            } else {
                nk
            };
            self.vertex(p[k], nk);
        }
        self.indices.extend([i, i + 1, i + 2]);
    }

    /// Adds a flat face at height `z`: `rings[0]` is the outline and the rest are holes. The
    /// face looks up (+Z) when `up`, down otherwise.
    pub fn flat(&mut self, rings: &[Vec<Xy>], z: f64, up: bool) {
        self.flat_split(rings, z, up, 0);
    }

    fn flat_split(&mut self, rings: &[Vec<Xy>], z: f64, up: bool, depth: usize) {
        if rings.first().is_none_or(|ring| ring.len() < 3) {
            return;
        }
        let rings: Vec<&Vec<Xy>> = rings.iter().filter(|r| r.len() >= 3).collect();
        let outer = rings[0];
        if rings.len() > MAX_HOLES + 1
            && depth < MAX_SPLITS
            && let Some(pieces) = split(&rings)
        {
            for piece in pieces {
                self.flat_split(&piece, z, up, depth + 1);
            }
            return;
        }
        if outer.len() == 3 && rings.len() == 1 {
            self.flat_triangles(&[outer[0], outer[1], outer[2]], &[0, 1, 2], z, up);
            return;
        }
        let mut data: Vec<Xy> = Vec::new();
        let mut holes: Vec<u32> = Vec::new();
        for (i, r) in rings.iter().enumerate() {
            if i > 0 {
                holes.push(data.len() as u32);
            }
            data.extend(r.iter().copied());
        }
        let mut tris: Vec<u32> = Vec::new();
        earcut::Earcut::new().earcut(data.iter().copied(), &holes, &mut tris);
        self.flat_triangles(&data, &tris, z, up);
    }

    fn flat_triangles(&mut self, data: &[Xy], tris: &[u32], z: f64, up: bool) {
        let n = [0.0, 0.0, if up { 1.0 } else { -1.0 }];
        let base = self.positions.len() as u32;
        for p in data {
            self.vertex([p[0], p[1], z], n);
        }
        for t in tris.as_chunks::<3>().0 {
            let (a, b, c) = (
                data[t[0] as usize],
                data[t[1] as usize],
                data[t[2] as usize],
            );
            let ccw = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.0;
            if ccw == up {
                self.indices.extend([base + t[0], base + t[1], base + t[2]]);
            } else {
                self.indices.extend([base + t[0], base + t[2], base + t[1]]);
            }
        }
    }

    /// Adds vertical walls along a closed ring between `z0` and `z1`. Normals face away from
    /// the material: outward for an outline (`solid_inside`), into the opening for a hole.
    pub fn wall(&mut self, ring: &[Xy], z0: f64, z1: f64, solid_inside: bool) {
        if ring.len() < 2 {
            return;
        }
        let ccw = ring_area(ring) > 0.0;
        // Walk the ring so that the material is on the left; outward normals then point right.
        let forward = ccw == solid_inside;
        let n = ring.len();
        for i in 0..n {
            let (a, b) = if forward {
                (ring[i], ring[(i + 1) % n])
            } else {
                (ring[(i + 1) % n], ring[i])
            };
            self.wall_panel(a, b, z0, z1);
        }
    }

    /// One vertical wall from `a` to `b` with the material on its left; the normal points
    /// right. Nothing for a panel without length.
    pub(crate) fn wall_panel(&mut self, a: Xy, b: Xy, z0: f64, z1: f64) {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy);
        if len < 1e-9 {
            return;
        }
        let normal = [dy / len, -dx / len, 0.0];
        let i0 = self.vertex([a[0], a[1], z0], normal);
        self.vertex([b[0], b[1], z0], normal);
        self.vertex([b[0], b[1], z1], normal);
        self.vertex([a[0], a[1], z1], normal);
        self.indices
            .extend([i0, i0 + 1, i0 + 2, i0, i0 + 2, i0 + 3]);
    }

    /// Adds a closed prism: `rings[0]` is the outline, the rest are holes, from `z0` up to `z1`.
    pub fn prism(&mut self, rings: &[Vec<Xy>], z0: f64, z1: f64) {
        if rings.first().is_none_or(|ring| ring.len() < 3) {
            return;
        }
        let (lo, hi) = if z0 <= z1 { (z0, z1) } else { (z1, z0) };
        self.flat(rings, hi, true);
        self.flat(rings, lo, false);
        for (i, r) in rings.iter().enumerate() {
            if r.len() >= 3 {
                self.wall(r, lo, hi, i == 0);
            }
        }
    }

    /// A closed block between its lowest and its highest corner.
    pub fn block(name: impl Into<String>, low: [f64; 3], high: [f64; 3]) -> Self {
        let mut mesh = Self::new(name, 0);
        let ring = rectangle([low[0], low[1]], [high[0], high[1]]);
        mesh.prism(&[ring], low[2], high[2]);
        mesh
    }

    /// Transforms positions and normals in place, retaining outward winding.
    pub fn transform(&mut self, m: &Mat4) {
        let (normal, reversed) = crate::math::normal_transform(m);
        for p in &mut self.positions {
            let q = apply(m, [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]);
            *p = [q[0] as f32, q[1] as f32, q[2] as f32];
        }
        for n in &mut self.normals {
            let [x, y, z] = n.map(f64::from);
            let q =
                normalize([0, 1, 2].map(|i| normal[i] * x + normal[3 + i] * y + normal[6 + i] * z));
            *n = [q[0] as f32, q[1] as f32, q[2] as f32];
        }
        if reversed {
            for t in self.indices.as_chunks_mut::<3>().0 {
                t.swap(1, 2);
            }
        }
    }

    /// Axis-aligned bounds as `(min, max)`, or `None` for an empty mesh.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        let first = *self.positions.first()?;
        let mut lo = first;
        let mut hi = first;
        for p in &self.positions {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        Some((lo, hi))
    }
}

/// The face `rings` (outline first) cut in two across the longer side of its outline, at the
/// median hole, so that each part has about half the holes. Only the outline and the holes
/// the cut crosses go through the boolean intersection; every other hole is handed to the
/// part that contains it, so a cut costs about linear time. `None` for an outline with no
/// extent or non-finite coordinates.
fn split(rings: &[&Vec<Xy>]) -> Option<Vec<Vec<Vec<Xy>>>> {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in rings[0] {
        for k in 0..2 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    if !(size[0].is_finite() && size[1].is_finite()) || size[0].max(size[1]) <= 0.0 {
        return None;
    }
    let axis = usize::from(size[1] > size[0]);
    let extent = |r: &Vec<Xy>| {
        r.iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| {
                (a.min(p[axis]), b.max(p[axis]))
            })
    };
    let holes: Vec<(&Vec<Xy>, (f64, f64))> = rings[1..].iter().map(|r| (*r, extent(r))).collect();
    let mut at: Vec<f64> = holes
        .iter()
        .map(|(_, (a, b))| f64::midpoint(*a, *b))
        .collect();
    let middle = at.len() / 2;
    let (_, &mut cut, _) = at.select_nth_unstable_by(middle, f64::total_cmp);
    // Keep the cut strictly inside, so that both parts hold part of the face.
    let cut = if cut > lo[axis] && cut < hi[axis] {
        cut
    } else {
        f64::midpoint(lo[axis], hi[axis])
    };
    // Reach past the outline so that no rectangle edge runs along it.
    let margin = size[0].max(size[1]);
    let rect = |a: f64, b: f64| {
        let (x0, x1, y0, y1) = if axis == 0 {
            (a, b, lo[1] - margin, hi[1] + margin)
        } else {
            (lo[0] - margin, hi[0] + margin, a, b)
        };
        rectangle([x0, y0], [x1, y1])
    };
    let mut boundary: Vec<Vec<Xy>> = vec![rings[0].clone()];
    let mut sides: [Vec<&Vec<Xy>>; 2] = [Vec::new(), Vec::new()];
    for (ring, (a, b)) in &holes {
        // A hole that touches the cut goes through the intersection too: earcut does not
        // take a hole that touches the outline.
        if *b < cut {
            sides[0].push(ring);
        } else if *a > cut {
            sides[1].push(ring);
        } else {
            boundary.push((*ring).clone());
        }
    }
    let mut out = Vec::new();
    for (half, inside) in [rect(lo[axis] - margin, cut), rect(cut, hi[axis] + margin)]
        .into_iter()
        .zip(sides)
    {
        let mut pieces = boundary.overlay(&half, OverlayRule::Intersect, FillRule::EvenOdd);
        if let [piece] = &mut pieces[..] {
            piece.extend(inside.into_iter().cloned());
        } else if !pieces.is_empty() {
            for hole in inside {
                // A vertex off the cut lies strictly inside one part.
                let Some(p) = hole
                    .iter()
                    .max_by(|p, q| (p[axis] - cut).abs().total_cmp(&(q[axis] - cut).abs()))
                else {
                    continue;
                };
                if let Some(piece) = pieces.iter_mut().find(|s| contains(&s[0], *p)) {
                    piece.push(hole.clone());
                }
            }
        }
        out.extend(pieces);
    }
    Some(out)
}

/// Whether `p` lies inside `ring` (even-odd rule).
// anti-slop: allow(copied-block) -- in f64 for cutting meshes; ecad-draw has it in f32 for picking
pub(crate) fn contains(ring: &[Xy], p: Xy) -> bool {
    let mut inside = false;
    let n = ring.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// [`Mesh::layer_id`] of a board mesh with this name.
pub fn layer_id(name: &str) -> &str {
    match name {
        "hole_plating" | "via_barrels" | "via_fill" | "edge_plating" => "vias",
        "mask_top" | "mask_relief_top" => "top_soldermask",
        "mask_bottom" | "mask_relief_bottom" => "bottom_soldermask",
        "copper_top" | "copper_edges_top" | "finish_top" => "top_copper",
        "copper_bottom" | "copper_edges_bottom" | "finish_bottom" => "bottom_copper",
        "paste_top" => "top_paste",
        "paste_bottom" => "bottom_paste",
        "silkscreen_top" => "top_silkscreen",
        "silkscreen_bottom" => "bottom_silkscreen",
        name if name.starts_with("inner_copper_") => name,
        _ => "board",
    }
}

/// [`Mesh::requires_layer`] of a board mesh with this name.
pub fn requires_layer(name: &str) -> Option<&'static str> {
    match name {
        "mask_relief_top" => Some("top_copper"),
        "mask_relief_bottom" => Some("bottom_copper"),
        _ => None,
    }
}

/// Signed area of a ring, positive when counter-clockwise.
pub fn ring_area(ring: &[Xy]) -> f64 {
    let n = ring.len();
    let mut s = 0.0;
    for i in 0..n {
        let (a, b) = (ring[i], ring[(i + 1) % n]);
        s += a[0] * b[1] - b[0] * a[1];
    }
    s / 2.0
}

/// A stadium (a segment `a`–`b` thickened to `width` with round ends), as a ring.
pub fn stadium(a: Xy, b: Xy, width: f64, segments_per_half: usize) -> Vec<Xy> {
    let r = width / 2.0;
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let theta = dy.atan2(dx);
    let half = segments_per_half.max(2);
    let mut out = Vec::with_capacity(2 * half + 2);
    for (center, from) in [
        (b, theta - std::f64::consts::FRAC_PI_2),
        (a, theta + std::f64::consts::FRAC_PI_2),
    ] {
        for i in 0..=half {
            let phi = from + std::f64::consts::PI * i as f64 / half as f64;
            out.push([center[0] + r * phi.cos(), center[1] + r * phi.sin()]);
        }
    }
    out
}

/// A rectangle as a counter-clockwise ring, from its lowest to its highest corner.
pub fn rectangle([x0, y0]: Xy, [x1, y1]: Xy) -> Vec<Xy> {
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

/// A circle as a ring.
pub fn circle(center: Xy, radius: f64, segments: usize) -> Vec<Xy> {
    let n = segments.max(6);
    (0..n)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / n as f64;
            [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_uniform_and_mirrored_scales_keep_normals_perpendicular() {
        use crate::math::{dot, mul, rotate_z, scale};
        for sx in [4.0_f64, -4.0, 0.000_004] {
            let mut mesh = Mesh::new("slope", 0);
            mesh.triangle([0.0; 3], [1.0, -1.0, 0.0], [0.0, 0.0, 1.0]);
            let unit = sx.abs() / 4.0_f64;
            mesh.transform(&mul(&rotate_z(35.0), &scale(sx, unit, unit)));
            let [a, b, c] = [0, 1, 2].map(|i| mesh.positions[mesh.indices[i] as usize]);
            let normal = normalize(cross(sub(b, a), sub(c, a)));
            assert!(
                dot(normal, mesh.normals[0]) > 0.99999,
                "{normal:?} vs {:?}",
                mesh.normals[0]
            );
        }
    }

    #[test]
    fn a_missing_outline_never_promotes_a_cutout_to_a_solid() {
        let mut mesh = Mesh::new("missing", 0);
        mesh.prism(
            &[vec![], vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]]],
            0.0,
            1.0,
        );
        assert!(mesh.is_empty());
    }

    #[test]
    fn a_block_is_closed_and_has_the_volume_of_its_sides() {
        use crate::math::dot;
        let mesh = Mesh::block("block", [-1.0, 2.0, 0.5], [3.0, 4.0, 3.0]);
        assert_eq!(mesh.bounds(), Some(([-1.0, 2.0, 0.5], [3.0, 4.0, 3.0])));
        let mut volume = 0.0;
        let mut sides = std::collections::HashMap::<_, i32>::new();
        for t in mesh.indices.as_chunks::<3>().0 {
            let t = t.map(|i| mesh.positions[i as usize]);
            for k in 0..3 {
                let (from, to) = (t[k].map(f32::to_bits), t[(k + 1) % 3].map(f32::to_bits));
                *sides.entry((from, to)).or_default() += 1;
                *sides.entry((to, from)).or_default() -= 1;
            }
            let [a, b, c] = t.map(|p| p.map(f64::from));
            volume += dot(a, cross(b, c)) / 6.0;
        }
        assert!(sides.values().all(|n| *n == 0));
        assert!((volume - 4.0 * 2.0 * 2.5).abs() < 1e-9, "{volume}");
    }

    #[test]
    fn square_with_hole_prism() {
        let outer = rectangle([0.0, 0.0], [10.0, 10.0]);
        let hole = circle([5.0, 5.0], 2.0, 16);
        let mut m = Mesh::new("t", 0);
        m.prism(&[outer, hole], 0.0, 1.6);
        // 4 + 16 = 20 ring vertices -> 20 triangles per face, plus 2 per wall quad.
        assert_eq!(m.triangle_count(), 20 * 2 + 20 * 2);
        let (lo, hi) = m.bounds().unwrap();
        assert_eq!(lo, [0.0, 0.0, 0.0]);
        assert!((hi[2] - 1.6).abs() < 1e-6);
        // Top-face triangles wind counter-clockwise seen from +Z.
        for t in m.indices.as_chunks::<3>().0.iter().take(20) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| m.positions[i as usize]);
            let z = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            assert!(z > 0.0);
        }
    }

    /// Whether `p` lies inside the ring (even-odd rule).
    fn ring_contains(ring: &[Xy], p: Xy) -> bool {
        let mut inside = false;
        let n = ring.len();
        let mut j = n.wrapping_sub(1);
        for i in 0..n {
            let (a, b) = (ring[i], ring[j]);
            if (a[1] > p[1]) != (b[1] > p[1])
                && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
            {
                inside = !inside;
            }
            j = i;
        }
        inside
    }

    #[test]
    fn stadium_and_containment() {
        let s = stadium([0.0, 0.0], [10.0, 0.0], 2.0, 8);
        assert!(ring_contains(&s, [5.0, 0.5]));
        assert!(ring_contains(&s, [10.5, 0.0]));
        assert!(!ring_contains(&s, [5.0, 1.5]));
        assert!((ring_area(&s).abs() - (20.0 + std::f64::consts::PI)).abs() < 0.1);
    }
}
