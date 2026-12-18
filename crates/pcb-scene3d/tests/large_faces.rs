//! Faces with many holes (a solder mask film with one opening per pad, a drilled board face)
//! triangulate in about linear time, and cover the same area as before (S4-1).

use std::time::{Duration, Instant};

use pcb_scene3d::mesh::{Mesh, Xy, circle, ring_area};

/// A rectangle with `n` round 16-gon holes on a 1 mm grid, outline first.
fn perforated(n: usize) -> Vec<Vec<Xy>> {
    let columns = (n as f64).sqrt().ceil() as usize;
    let rows = n.div_ceil(columns);
    let (w, h) = (columns as f64, rows as f64);
    let mut rings = vec![vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]];
    for i in 0..n {
        let c = [(i % columns) as f64 + 0.5, (i / columns) as f64 + 0.5];
        let mut hole = circle(c, 0.3, 16);
        hole.reverse();
        rings.push(hole);
    }
    rings
}

/// The area the up-facing triangles of `mesh` cover.
fn covered(mesh: &Mesh) -> f64 {
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            let [a, b, c] = t.map(|i| mesh.positions[i as usize].map(f64::from));
            ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0
        })
        .sum()
}

fn time(rings: &[Vec<Xy>]) -> (Duration, Mesh) {
    let mut best = Duration::MAX;
    let mut mesh = Mesh::new("face", 0);
    for _ in 0..2 {
        mesh = Mesh::new("face", 0);
        let start = Instant::now();
        mesh.flat(rings, 0.0, true);
        best = best.min(start.elapsed());
    }
    (best, mesh)
}

#[test]
fn a_face_with_many_holes_triangulates_in_about_linear_time() {
    let small = perforated(5_000);
    let large = perforated(20_000);
    let (t_small, _) = time(&small);
    let (t_large, mesh) = time(&large);
    // Four times the holes: quadratic triangulation takes about 16 times as long.
    assert!(
        t_large < t_small * 8,
        "5,000 holes {t_small:?}, 20,000 holes {t_large:?}"
    );
    let want: f64 = ring_area(&large[0]) + large[1..].iter().map(|r| ring_area(r)).sum::<f64>();
    let got = covered(&mesh);
    assert!(
        (got - want).abs() < 1e-3 * want,
        "covered {got}, area {want}"
    );
    // Every triangle faces up.
    assert!(mesh.normals.iter().all(|n| n[2] > 0.99));
}

#[test]
fn a_face_with_few_holes_is_unchanged_and_many_holes_cover_the_same_area() {
    for n in [10, 600, 3_000] {
        let rings = perforated(n);
        let mut mesh = Mesh::new("face", 0);
        mesh.flat(&rings, 1.0, false);
        let want: f64 = ring_area(&rings[0]) + rings[1..].iter().map(|r| ring_area(r)).sum::<f64>();
        // Seen from below the triangles wind clockwise, so their signed area is negative.
        let got = -covered(&mesh);
        assert!(
            (got - want).abs() < 1e-3 * want,
            "{n}: covered {got}, area {want}"
        );
        assert!(mesh.positions.iter().all(|p| (p[2] - 1.0).abs() < 1e-6));
        assert!(mesh.normals.iter().all(|n| n[2] < -0.99));
    }
}
