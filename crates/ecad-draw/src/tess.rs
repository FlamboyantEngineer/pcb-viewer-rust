//! Triangulation of primitives, for GPU renderers.

use crate::{Prim, Pt, Rgba};

mod area;
mod layer;

pub(crate) use area::{Ring, fill_rings, is_near, narrow, signed_area};
pub use area::{fill_prims, resolve_fill};
pub(crate) use layer::{area_outline, letter_outline};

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
        if radius <= 0.0 || !(radius.is_finite() && center.iter().all(|v| v.is_finite())) {
            return;
        }
        let c = self.vertex(center, color);
        let first = self.positions.len() as u32;
        let rim = circle_points(center, radius);
        let n = rim.len();
        for p in rim {
            self.vertex(p, color);
        }
        for i in 0..n as u32 {
            self.tri(c, first + i, first + (i + 1) % n as u32);
        }
    }

    /// Adds a ring between `r0` and `r1`.
    pub fn ring(&mut self, center: Pt, r0: f32, r1: f32, color: Rgba) {
        if r1 <= 0.0 || !(r0.is_finite() && r1.is_finite() && center.iter().all(|v| v.is_finite()))
        {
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

    /// Adds a polyline of `width` with round joins and caps: one quad per segment, a wedge
    /// spanning just the turn at each joint and a half disc at each open end
    /// (shared with the coverage meshes of board layers).
    pub fn polyline(&mut self, points: &[Pt], width: f32, closed: bool, color: Rgba) {
        stroke_pieces(points, width, closed, |piece| {
            // Every piece is convex: a fan from its first vertex covers it.
            let first = self.positions.len() as u32;
            for p in piece {
                self.vertex([p[0] as f32, p[1] as f32], color);
            }
            for i in 1..piece.len().saturating_sub(1) as u32 {
                self.tri(first, first + i, first + i + 1);
            }
        });
    }

    /// Adds a filled polygon: the first ring is the outline, the rest holes, by the rule of
    /// [`resolve_fill`] when they cross or overlap.
    pub fn fill(&mut self, rings: &[Vec<Pt>], color: Rgba) {
        match resolve_fill(rings) {
            None => self.fill_simple(rings, color),
            Some(shapes) => shapes.iter().for_each(|s| self.fill_simple(s, color)),
        }
    }

    /// [`Mesh2::fill`] for rings known not to cross or overlap.
    fn fill_simple(&mut self, rings: &[Vec<Pt>], color: Rgba) {
        let rings: Vec<&Vec<Pt>> = rings.iter().filter(|r| r.len() >= 3).collect();
        if rings.is_empty()
            || !rings
                .iter()
                .copied()
                .flatten()
                .flatten()
                .all(|v| is_near(*v))
        {
            return;
        }
        // Earcut wants coordinates near the origin for precision; offset by the first point.
        let o = rings[0][0];
        let mut data = Vec::with_capacity(rings.iter().map(|r| r.len()).sum());
        let mut holes = Vec::with_capacity(rings.len() - 1);
        for (i, r) in rings.iter().enumerate() {
            if i > 0 {
                holes.push(data.len() as u32);
            }
            data.extend(
                r.iter()
                    .map(|p| [f64::from(p[0] - o[0]), f64::from(p[1] - o[1])]),
            );
        }
        // The `earcut` crate (also pcb-scene3d's triangulator) eliminates holes in near-linear
        // time; `earcutr` was super-quadratic in the hole count, seconds for a pour with a few
        // thousand antipads (DR-1).
        let mut tris: Vec<u32> = Vec::new();
        earcut::Earcut::new().earcut_slice(&data, &holes, &mut tris);
        let first = self.positions.len() as u32;
        self.positions.reserve(data.len());
        for ring in rings {
            self.positions.extend_from_slice(ring);
        }
        self.colors.extend(std::iter::repeat_n(color, data.len()));
        self.indices.extend(tris.into_iter().map(|i| first + i));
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
            self.fill_simple(&narrow(shape), color);
        }
    }

    /// Adds a primitive. Stroke-font text is stroked; outline-font text and images are left
    /// to the renderer.
    pub fn add(&mut self, prim: &Prim, color: Rgba) {
        self.add_grown(prim, 0.0, color);
    }

    /// [`Mesh2::add`] with ink that reaches `g` further on every side.
    pub(crate) fn add_grown(&mut self, prim: &Prim, g: f32, color: Rgba) {
        match prim {
            Prim::Fill { rings } => {
                self.fill(rings, color);
                if g > 0.0 {
                    for ring in rings {
                        self.polyline(ring, 2.0 * g, true, color);
                    }
                }
            }
            Prim::Stroke {
                points,
                width,
                closed,
            } => self.polyline(points, width + 2.0 * g, *closed, color),
            Prim::Circle {
                center,
                radius,
                width,
            } => {
                if *width > 0.0 {
                    self.ring(
                        *center,
                        (radius - width / 2.0 - g).max(0.0),
                        radius + width / 2.0 + g,
                        color,
                    );
                } else {
                    self.disc(*center, radius + g, color);
                }
            }
            Prim::Text { .. } => {
                if let Some(t) = prim.stroke_text() {
                    for s in &t.strokes {
                        self.polyline(s, t.pen + 2.0 * g, false, color);
                    }
                }
            }
            Prim::Image { .. } => {}
        }
    }
}

/// A circle as the points of its [`segments`] chords, counter-clockwise from the right.
fn circle_points(center: Pt, radius: f32) -> Vec<Pt> {
    on_circle(center, radius, segments(radius))
}

/// A circle as a line or an area of the drawing, where its chords must not turn like corners: at least 16.
pub(crate) fn circle_path(center: Pt, radius: f32) -> Vec<Pt> {
    on_circle(center, radius, segments(radius).max(16))
}

fn on_circle(center: Pt, radius: f32, n: usize) -> Vec<Pt> {
    (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
        })
        .collect()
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

/// The convex pieces whose union is a stroke of `width` along `points`, each wound
/// counter-clockwise: a quad per segment, at each joint a wedge on the outer side spanning
/// exactly the turn (a round join, as SVG's `stroke-linejoin="round"`), and at each open end
/// a half disc (a round cap). A stroke with no length is a disc. Arcs follow the chord count
/// of [`segments`]. Nothing is produced for a width that is not positive or for
/// numbers that are not finite or not [near](is_near). Every triangle mesh and every coverage mesh strokes through this one
/// function, so a line has the same outline everywhere.
pub(crate) fn stroke_pieces(
    points: &[Pt],
    width: f32,
    closed: bool,
    mut piece: impl FnMut(&[[f64; 2]]),
) {
    if width.is_nan()
        || width <= 0.0
        || !is_near(width)
        || points.is_empty()
        || !points.iter().flatten().all(|v| is_near(*v))
    {
        return;
    }
    let r = f64::from(width) / 2.0;
    let step = std::f64::consts::TAU / segments(width / 2.0) as f64;
    let mut pts: Vec<[f64; 2]> = Vec::with_capacity(points.len());
    for p in points {
        let p = p.map(f64::from);
        if pts.last() != Some(&p) {
            pts.push(p);
        }
    }
    if closed && pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    let arc = |out: &mut Vec<[f64; 2]>, c: [f64; 2], start: f64, sweep: f64| {
        let n = ((sweep / step).ceil() as usize).max(1);
        for i in 0..=n {
            let (s, k) = (start + sweep * i as f64 / n as f64).sin_cos();
            out.push([c[0] + r * k, c[1] + r * s]);
        }
    };
    if pts.len() == 1 {
        let mut disc = Vec::new();
        arc(&mut disc, pts[0], 0.0, std::f64::consts::TAU);
        disc.pop();
        piece(&disc);
        return;
    }
    // Two points closed are one segment drawn twice.
    let closed = closed && pts.len() > 2;
    let count = if closed { pts.len() } else { pts.len() - 1 };
    let angle = |i: usize| {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        (b[1] - a[1]).atan2(b[0] - a[0])
    };
    let mut ring = Vec::new();
    for i in 0..count {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        let (s, c) = angle(i).sin_cos();
        let (nx, ny) = (-s * r, c * r);
        piece(&[
            [a[0] - nx, a[1] - ny],
            [b[0] - nx, b[1] - ny],
            [b[0] + nx, b[1] + ny],
            [a[0] + nx, a[1] + ny],
        ]);
    }
    let joints = if closed { 0..count } else { 1..count };
    for j in joints {
        let (into, out) = (angle((j + count - 1) % count), angle(j));
        let turn = (out - into + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)
            - std::f64::consts::PI;
        if turn.abs() < 1e-9 {
            continue;
        }
        // The outer side is right of a left turn and left of a right turn; the wedge runs
        // counter-clockwise from one segment's edge to the other's.
        let start = if turn > 0.0 {
            into - std::f64::consts::FRAC_PI_2
        } else {
            into + std::f64::consts::FRAC_PI_2 + turn
        };
        ring.clear();
        ring.push(pts[j]);
        arc(&mut ring, pts[j], start, turn.abs());
        piece(&ring);
    }
    if !closed {
        let last = pts.len() - 1;
        for (p, start) in [
            (pts[0], angle(0) + std::f64::consts::FRAC_PI_2),
            (pts[last], angle(count - 1) - std::f64::consts::FRAC_PI_2),
        ] {
            ring.clear();
            arc(&mut ring, p, start, std::f64::consts::PI);
            piece(&ring);
        }
    }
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
    fn polyline_makes_quads_and_round_caps() {
        let mut m = Mesh2::default();
        m.polyline(&[[0.0, 0.0], [1.0, 0.0]], 0.2, false, Rgba::hex(0));
        // A quad and two half discs of six chords each.
        assert_eq!(m.triangle_count(), 2 + 2 * 5);
    }

    /// DR23: a straight polyline is one quad per segment and two caps; joints add nothing.
    #[test]
    fn straight_polylines_have_no_joint_discs() {
        let mut m = Mesh2::default();
        let points: Vec<Pt> = (0..10).map(|i| [i as f32, 0.0]).collect();
        m.polyline(&points, 0.2, false, Rgba::hex(0));
        let caps = 2 * (segments(0.1).div_ceil(2) - 1);
        assert_eq!(m.triangle_count(), 2 * 9 + caps);
    }

    /// DR23: a joint is a wedge over the turn on the outer side, so the stroke follows the
    /// offset curve there and nothing is drawn beyond the pen on the inner side.
    #[test]
    fn joints_are_wedges_on_the_outer_side() {
        let mut m = Mesh2::default();
        let w = 0.2;
        m.polyline(
            &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
            w,
            false,
            Rgba::hex(0),
        );
        // Every vertex lies within half the pen of the polyline.
        for p in &m.positions {
            let d = crate::dist_to_polyline(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]], false, *p);
            assert!(d <= w / 2.0 + 1e-5, "{p:?} {d}");
        }
        // The outer corner (below and right of the joint) is rounded, covered up to the pen.
        let outer = [1.06, -0.06];
        assert!(covered(&m, outer), "outer joint");
        // Two quads, a quarter wedge and two caps: far fewer than a disc per vertex.
        let wedge = (segments(0.1) as f32 / 4.0).ceil() as usize;
        let caps = 2 * (segments(0.1).div_ceil(2) - 1);
        assert_eq!(m.triangle_count(), 4 + wedge + caps);
    }

    /// DR26 (b): triangle meshes and coverage meshes stroke the same outline.
    #[test]
    fn mesh_and_coverage_strokes_cover_the_same_points() {
        let pts = [[0.0, 0.0], [2.0, 0.0], [2.5, 1.0], [0.5, 1.5]];
        let mut m = Mesh2::default();
        m.polyline(&pts, 0.4, false, Rgba::hex(0));
        let mut layer =
            crate::DrawLayer::new("c", "c", crate::LayerKind::Copper, Rgba::hex(0), true);
        layer.items.push(crate::Item::new(Prim::Stroke {
            points: pts.to_vec(),
            width: 0.4,
            closed: false,
        }));
        let coverage = Mesh2::board_layer(&layer);
        for i in 0..60 {
            for j in 0..30 {
                let p = [-0.5 + i as f32 * 0.06, -0.5 + j as f32 * 0.09];
                let d = crate::dist_to_polyline(&pts, false, p);
                if (d - 0.2).abs() < 0.01 {
                    continue;
                }
                assert_eq!(covered(&m, p), covered(&coverage, p), "{p:?}");
            }
        }
    }

    fn covered(m: &Mesh2, p: Pt) -> bool {
        m.indices.as_chunks::<3>().0.iter().any(|t| {
            let [a, b, c] = t.map(|i| m.positions[i as usize]);
            let s = |u: Pt, v: Pt| (v[0] - u[0]) * (p[1] - u[1]) - (v[1] - u[1]) * (p[0] - u[0]);
            let (x, y, z) = (s(a, b), s(b, c), s(c, a));
            (x >= 0.0 && y >= 0.0 && z >= 0.0) || (x <= 0.0 && y <= 0.0 && z <= 0.0)
        })
    }
}
