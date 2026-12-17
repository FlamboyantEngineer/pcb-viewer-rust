//! Triangulation of primitives, for GPU renderers.

use crate::{Prim, Pt, Rgba};

mod layer;

/// Coloured triangles in millimetres.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh2 {
    /// Vertex positions.
    pub positions: Vec<Pt>,
    /// Vertex colours.
    pub colors: Vec<Rgba>,
    /// Triangles, three vertex indices each.
    pub indices: Vec<u32>,
}

impl Mesh2 {
    /// Number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    fn vertex(&mut self, p: Pt, c: Rgba) -> u32 {
        let i = self.positions.len() as u32;
        self.positions.push(p);
        self.colors.push(c);
        i
    }

    fn tri(&mut self, a: u32, b: u32, c: u32) {
        self.indices.extend([a, b, c]);
    }

    /// Adds a filled disc.
    pub fn disc(&mut self, center: Pt, radius: f32, color: Rgba) {
        if !(radius.is_finite() && center.iter().all(|v| v.is_finite())) {
            return;
        }
        let n = segments(radius);
        let c = self.vertex(center, color);
        let first = self.positions.len() as u32;
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            self.vertex(
                [center[0] + radius * a.cos(), center[1] + radius * a.sin()],
                color,
            );
        }
        for i in 0..n as u32 {
            self.tri(c, first + i, first + (i + 1) % n as u32);
        }
    }

    /// Adds a ring between `r0` and `r1`.
    pub fn ring(&mut self, center: Pt, r0: f32, r1: f32, color: Rgba) {
        if !(r0.is_finite() && r1.is_finite() && center.iter().all(|v| v.is_finite())) {
            return;
        }
        let n = segments(r1);
        let first = self.positions.len() as u32;
        for i in 0..n {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            let (s, c) = a.sin_cos();
            self.vertex([center[0] + r0 * c, center[1] + r0 * s], color);
            self.vertex([center[0] + r1 * c, center[1] + r1 * s], color);
        }
        for i in 0..n as u32 {
            let (a, b) = (first + 2 * i, first + 2 * ((i + 1) % n as u32));
            self.tri(a, a + 1, b + 1);
            self.tri(a, b + 1, b);
        }
    }

    /// Adds a polyline of `width` with round joins and caps.
    pub fn polyline(&mut self, points: &[Pt], width: f32, closed: bool, color: Rgba) {
        let hw = width / 2.0;
        if hw.is_nan()
            || hw <= 0.0
            || hw.is_infinite()
            || points.is_empty()
            || !points.iter().flatten().all(|v| v.is_finite())
        {
            return;
        }
        let n = points.len();
        let segs = if closed { n } else { n - 1 };
        for i in 0..segs {
            let a = points[i];
            let b = points[(i + 1) % n];
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = (dx * dx + dy * dy).sqrt();
            if l <= 0.0 {
                continue;
            }
            let (nx, ny) = (-dy / l * hw, dx / l * hw);
            let i0 = self.vertex([a[0] + nx, a[1] + ny], color);
            let i1 = self.vertex([b[0] + nx, b[1] + ny], color);
            let i2 = self.vertex([b[0] - nx, b[1] - ny], color);
            let i3 = self.vertex([a[0] - nx, a[1] - ny], color);
            self.tri(i0, i1, i2);
            self.tri(i0, i2, i3);
        }
        for p in points {
            self.disc(*p, hw, color);
        }
    }

    /// Adds an even-odd filled polygon: the first ring is the outline, the rest holes.
    pub fn fill(&mut self, rings: &[Vec<Pt>], color: Rgba) {
        let rings: Vec<&Vec<Pt>> = rings.iter().filter(|r| r.len() >= 3).collect();
        if rings.is_empty()
            || !rings
                .iter()
                .copied()
                .flatten()
                .flatten()
                .all(|v| v.is_finite())
        {
            return;
        }
        // Earcut wants coordinates near the origin for precision; offset by the first point.
        let o = rings[0][0];
        let mut data: Vec<f64> = Vec::new();
        let mut holes = Vec::new();
        for (i, r) in rings.iter().enumerate() {
            if i > 0 {
                holes.push(data.len() / 2);
            }
            for p in *r {
                data.push(f64::from(p[0] - o[0]));
                data.push(f64::from(p[1] - o[1]));
            }
        }
        let Ok(tris) = earcutr::earcut(&data, &holes, 2) else {
            return;
        };
        let first = self.positions.len() as u32;
        for r in &rings {
            for p in *r {
                self.vertex(*p, color);
            }
        }
        for t in tris.as_chunks::<3>().0 {
            self.tri(
                first + t[0] as u32,
                first + t[1] as u32,
                first + t[2] as u32,
            );
        }
    }

    /// Adds an area given as even-odd rings in any order (several outlines, holes, islands),
    /// resolving which ring is a hole of which outline first.
    pub fn fill_even_odd(&mut self, rings: &[Vec<Pt>], color: Rgba) {
        use i_overlay::core::fill_rule::FillRule;
        use i_overlay::float::simplify::SimplifyShape;
        let rings: Vec<Vec<[f64; 2]>> = rings
            .iter()
            .filter(|r| r.len() >= 3)
            .map(|r| r.iter().map(|p| p.map(f64::from)).collect())
            .collect();
        for shape in rings.simplify_shape(FillRule::EvenOdd) {
            let shape: Vec<Vec<Pt>> = shape
                .into_iter()
                .map(|r| r.into_iter().map(|p| p.map(|v| v as f32)).collect())
                .collect();
            self.fill(&shape, color);
        }
    }

    /// Adds a primitive. Stroke-font text is stroked; outline-font text and images are left
    /// to the renderer.
    pub fn add(&mut self, prim: &Prim, color: Rgba) {
        match prim {
            Prim::Fill { rings } => self.fill(rings, color),
            Prim::Stroke {
                points,
                width,
                closed,
            } => self.polyline(points, *width, *closed, color),
            Prim::Circle {
                center,
                radius,
                width,
            } => {
                if *width > 0.0 {
                    self.ring(
                        *center,
                        (radius - width / 2.0).max(0.0),
                        radius + width / 2.0,
                        color,
                    );
                } else {
                    self.disc(*center, *radius, color);
                }
            }
            Prim::Text { .. } => {
                if let Some(t) = prim.stroke_text() {
                    for s in &t.strokes {
                        self.polyline(s, t.pen, false, color);
                    }
                }
            }
            Prim::Image { .. } => {}
        }
    }
}

/// Chords for a full circle of `radius` millimetres within the arc flattening tolerance
/// ([`crate::TOLERANCE`], 5 µm), between 12 and 720, so discs, rings and stroke caps follow
/// the same circle as flattened arcs and contours.
fn segments(radius: f32) -> usize {
    let tol = (crate::TOLERANCE / 1e6) as f32;
    if radius.is_nan() || radius <= tol {
        return 12;
    }
    let step = 2.0 * (1.0 - tol / radius).acos();
    ((std::f32::consts::TAU / step).ceil() as usize).clamp(12, 720)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_with_hole_is_eight_triangles() {
        let mut m = Mesh2::default();
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = vec![[3.0, 3.0], [3.0, 7.0], [7.0, 7.0], [7.0, 3.0]];
        m.fill(&[outer, hole], Rgba::hex(0xff_0000));
        assert_eq!(m.triangle_count(), 8);
    }

    /// DR19: a large circle follows its radius within the flattening tolerance.
    #[test]
    fn large_rings_stay_within_the_flattening_tolerance() {
        let mut m = Mesh2::default();
        m.ring([0.0, 0.0], 49.95, 50.05, Rgba::hex(0));
        let outer: Vec<Pt> = m.positions.iter().copied().skip(1).step_by(2).collect();
        for (a, b) in outer.iter().zip(outer.iter().cycle().skip(1)) {
            let mid = [f32::midpoint(a[0], b[0]), f32::midpoint(a[1], b[1])];
            assert!(50.05 - mid[0].hypot(mid[1]) <= 0.0051, "{mid:?}");
        }
    }

    #[test]
    fn polyline_makes_quads_and_round_joins() {
        let mut m = Mesh2::default();
        m.polyline(&[[0.0, 0.0], [1.0, 0.0]], 0.2, false, Rgba::hex(0));
        assert!(m.triangle_count() >= 2 + 2 * 12);
    }
}
