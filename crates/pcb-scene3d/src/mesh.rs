//! Triangle meshes and the few solids a board needs: flat faces, walls and prisms.

use crate::math::{Mat4, apply};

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
    /// belong to their foil and plated walls belong to `vias`. A coating can also
    /// require a second visible layer, see [`Self::requires_layer`].
    /// Components are grouped by their component nodes, outside this list.
    pub fn layer_id(&self) -> &str {
        match self.name.as_str() {
            "hole_plating" | "via_barrels" => "vias",
            "mask_top" | "mask_relief_top" => "top_soldermask",
            "mask_bottom" | "mask_relief_bottom" => "bottom_soldermask",
            "copper_top" | "copper_edges_top" | "finish_top" => "top_copper",
            "copper_bottom" | "copper_edges_bottom" | "finish_bottom" => "bottom_copper",
            "paste_top" => "top_paste",
            "paste_bottom" => "bottom_paste",
            "silkscreen_top" => "top_silkscreen",
            "silkscreen_bottom" => "bottom_silkscreen",
            name if name.starts_with("inner_copper_") => {
                name.strip_suffix("_clear").unwrap_or(name)
            }
            _ => "board",
        }
    }

    /// An additional foil required to show relief above the flat solder mask.
    pub fn requires_layer(&self) -> Option<&'static str> {
        match self.name.as_str() {
            "mask_relief_top" => Some("top_copper"),
            "mask_relief_bottom" => Some("bottom_copper"),
            _ => None,
        }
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
        let rings: Vec<&Vec<Xy>> = rings.iter().filter(|r| r.len() >= 3).collect();
        let Some(outer) = rings.first() else {
            return;
        };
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
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len = dx.hypot(dy);
            if len < 1e-9 {
                continue;
            }
            let normal = [dy / len, -dx / len, 0.0];
            let i0 = self.vertex([a[0], a[1], z0], normal);
            self.vertex([b[0], b[1], z0], normal);
            self.vertex([b[0], b[1], z1], normal);
            self.vertex([a[0], a[1], z1], normal);
            self.indices
                .extend([i0, i0 + 1, i0 + 2, i0, i0 + 2, i0 + 3]);
        }
    }

    /// Adds a closed prism: `rings[0]` is the outline, the rest are holes, from `z0` up to `z1`.
    pub fn prism(&mut self, rings: &[Vec<Xy>], z0: f64, z1: f64) {
        let (lo, hi) = if z0 <= z1 { (z0, z1) } else { (z1, z0) };
        self.flat(rings, hi, true);
        self.flat(rings, lo, false);
        for (i, r) in rings.iter().enumerate() {
            self.wall(r, lo, hi, i == 0);
        }
    }

    /// Appends another mesh's triangles, ignoring its material.
    pub fn append(&mut self, other: &Mesh) {
        let base = self.positions.len() as u32;
        self.positions.extend_from_slice(&other.positions);
        self.normals.extend_from_slice(&other.normals);
        self.indices.extend(other.indices.iter().map(|i| i + base));
    }

    /// Transforms positions and normals in place. `m` must not shear.
    pub fn transform(&mut self, m: &Mat4) {
        let mut linear = *m;
        linear[12] = 0.0;
        linear[13] = 0.0;
        linear[14] = 0.0;
        let det = m[0] * (m[5] * m[10] - m[9] * m[6]) - m[4] * (m[1] * m[10] - m[9] * m[2])
            + m[8] * (m[1] * m[6] - m[5] * m[2]);
        for p in &mut self.positions {
            let q = apply(m, [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]);
            *p = [q[0] as f32, q[1] as f32, q[2] as f32];
        }
        for n in &mut self.normals {
            let q = normalize(apply(
                &linear,
                [f64::from(n[0]), f64::from(n[1]), f64::from(n[2])],
            ));
            *n = [q[0] as f32, q[1] as f32, q[2] as f32];
        }
        if det < 0.0 {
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

/// Whether `p` lies inside the ring (even-odd rule).
pub fn ring_contains(ring: &[Xy], p: Xy) -> bool {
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

/// Adds a cylinder wall (a hole barrel) between `z0` and `z1`, facing into the hole.
pub fn barrel(mesh: &mut Mesh, ring: &[Xy], z0: f64, z1: f64) {
    mesh.wall(ring, z0, z1, false);
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l < 1e-12 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)]
mod tests {
    use super::*;

    #[test]
    fn square_with_hole_prism() {
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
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

    #[test]
    fn stadium_and_containment() {
        let s = stadium([0.0, 0.0], [10.0, 0.0], 2.0, 8);
        assert!(ring_contains(&s, [5.0, 0.5]));
        assert!(ring_contains(&s, [10.5, 0.0]));
        assert!(!ring_contains(&s, [5.0, 1.5]));
        assert!((ring_area(&s).abs() - (20.0 + std::f64::consts::PI)).abs() < 0.1);
    }
}
