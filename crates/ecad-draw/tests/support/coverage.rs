//! Helpers for checking which colours cover a point on a copper layer.

use ecad_draw::tess::Mesh2;
use ecad_draw::{Pt, Rgba};

/// The colours of the triangles over `at`, one per coat.
pub(super) fn coats(mesh: &Mesh2, at: Pt) -> Vec<Rgba> {
    let cross = |a: Pt, b: Pt| (b[0] - a[0]) * (at[1] - a[1]) - (at[0] - a[0]) * (b[1] - a[1]);
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|tri| {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            let s = [cross(a, b), cross(b, c), cross(c, a)];
            s.iter().all(|d| *d > 0.0) || s.iter().all(|d| *d < 0.0)
        })
        .map(|t| mesh.colors[t[0] as usize])
        .collect()
}
