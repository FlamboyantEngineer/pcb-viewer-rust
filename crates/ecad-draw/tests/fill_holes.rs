//! DR-1: a pour with thousands of holes (antipads, thermal voids) triangulates quickly and
//! completely.

use std::time::{Duration, Instant};

use ecad_draw::tess::Mesh2;
use ecad_draw::{Pt, Rgba};

fn polygon(c: Pt, r: f32, n: usize) -> Vec<Pt> {
    (0..n)
        .map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

#[test]
fn a_fill_with_thousands_of_holes_is_triangulated_quickly() {
    let (cols, rows) = (100, 60);
    let mut rings = vec![vec![
        [0.0, 0.0],
        [cols as f32 * 2.0, 0.0],
        [cols as f32 * 2.0, rows as f32 * 2.0],
        [0.0, rows as f32 * 2.0],
    ]];
    for y in 0..rows {
        for x in 0..cols {
            // Clockwise holes, as a pour's antipads usually come.
            let mut h = polygon([x as f32 * 2.0 + 1.0, y as f32 * 2.0 + 1.0], 0.5, 24);
            h.reverse();
            rings.push(h);
        }
    }
    let holes = cols * rows;
    let vertices = 4 + holes * 24;
    let t = Instant::now();
    let mut mesh = Mesh2::default();
    mesh.fill(&rings, Rgba([255; 4]));
    let took = t.elapsed();
    // A polygon with holes triangulates into vertices + 2 * holes - 2 triangles, and a few more where it is divided.
    let least = vertices + 2 * holes - 2;
    let count = mesh.triangle_count();
    assert!((least..least + least / 100).contains(&count), "{count}");
    let area: f64 = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
            ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs() / 2.0
        })
        .sum();
    let hole = 0.5 * 24.0 * 0.25 * (std::f64::consts::TAU / 24.0).sin();
    let want = (cols * rows) as f64 * (4.0 - hole);
    assert!((area - want).abs() < want * 1e-4, "{area} vs {want}");
    // earcutr took tens of seconds here in a debug build; earcut takes about a second.
    assert!(took < Duration::from_secs(15), "{took:?}");
}
