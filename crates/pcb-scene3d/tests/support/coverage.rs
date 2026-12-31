//! The same probe for a flat drawing and for a scene seen from above.

/// Projected walls have no area. A point on the edge of a face counts on either winding.
pub fn covers<const N: usize>(vertices: &[[f32; N]], indices: &[u32], [x, y]: [f32; 2]) -> bool {
    indices.as_chunks::<3>().0.iter().any(|tri| {
        let [a, b, c] = tri.map(|i| vertices[i as usize]);
        let edge =
            |p: [f32; N], q: [f32; N]| (q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0]);
        let d = [edge(a, b), edge(b, c), edge(c, a)];
        let area = d.iter().sum::<f32>();
        area.abs() > 1e-8 && d.iter().all(|v| *v * area.signum() >= -1e-7)
    })
}
