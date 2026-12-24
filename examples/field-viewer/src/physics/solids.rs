//! Meshes of simple bodies.

use std::f64::consts::{PI, TAU};

use ecad_field::V3;
use ecad_field::geometry::{add, cross, scaled, sub, unit};
use pcb_scene3d::mesh::{Mesh, circle};

/// A round wire along a path, open at its ends.
pub fn tube(name: &str, path: &[V3], radius: f64) -> Mesh {
    const AROUND: usize = 14;
    let mut mesh = Mesh::new(name, 0);
    let along = |i: usize| {
        let before = path.get(i.saturating_sub(1)).or(path.first());
        let after = path.get(i + 1).or(path.last());
        before
            .zip(after)
            .and_then(|(a, b)| unit(sub(*b, *a)))
            .unwrap_or([0.0, 0.0, 1.0])
    };
    // Turned as little as possible from ring to ring, so that the wall has no twist.
    let mut side = [0.0; 3];
    let rings: Vec<[(V3, V3); AROUND]> = (path.iter().enumerate())
        .map(|(i, p)| {
            let t = along(i);
            let flat = |v: V3| unit(cross(cross(t, v), t));
            side = flat(side)
                .or_else(|| flat([0.0, 0.3, 1.0]))
                .or_else(|| flat([1.0, 0.0, 0.0]))
                .unwrap_or([1.0, 0.0, 0.0]);
            let up = cross(t, side);
            std::array::from_fn(|k| {
                let (sin, cos) = (k as f64 * TAU / AROUND as f64).sin_cos();
                let n = add(scaled(side, cos), scaled(up, sin));
                (add(*p, scaled(n, radius)), n)
            })
        })
        .collect();
    for (a, b) in rings.iter().zip(rings.iter().skip(1)) {
        for k in 0..AROUND {
            let next = (k + 1) % AROUND;
            let quad = [a[k], a[next], b[next], b[k]];
            for corners in [[0, 1, 2], [0, 2, 3]] {
                let [p, q, r] = corners.map(|c| quad[c]);
                mesh.triangle_with_normals([p.0, q.0, r.0], [p.1, q.1, r.1].map(Some));
            }
        }
    }
    mesh
}

/// Points and triangles of a sphere.
pub fn sphere(center: V3, radius: f64) -> (Vec<V3>, Vec<u32>) {
    const ROWS: u32 = 32;
    const AROUND: u32 = 64;
    let mut points = Vec::new();
    for i in 0..=ROWS {
        let (out, up) = (PI * f64::from(i) / f64::from(ROWS)).sin_cos();
        for j in 0..=AROUND {
            let (sin, cos) = (TAU * f64::from(j) / f64::from(AROUND)).sin_cos();
            points.push(add(center, scaled([out * cos, out * sin, up], radius)));
        }
    }
    let mut triangles = Vec::new();
    for i in 0..ROWS {
        for j in 0..AROUND {
            let a = i * (AROUND + 1) + j;
            let b = a + AROUND + 1;
            triangles.extend([a, b, b + 1, a, b + 1, a + 1]);
        }
    }
    (points, triangles)
}

/// A ball.
pub fn ball(name: &str, center: V3, radius: f64) -> Mesh {
    let (points, triangles) = sphere(center, radius);
    let mut mesh = Mesh::new(name, 0);
    let normal = |p: &V3| unit(sub(*p, center)).unwrap_or([0.0, 0.0, 1.0]);
    let small = |v: V3| v.map(|v| v as f32);
    mesh.normals = points.iter().map(|p| small(normal(p))).collect();
    mesh.positions = points.into_iter().map(small).collect();
    mesh.indices = triangles;
    mesh
}

/// A round bar along z.
pub fn bar(name: &str, radius: f64, from: f64, to: f64) -> Mesh {
    let mut mesh = Mesh::new(name, 0);
    mesh.prism(&[circle([0.0, 0.0], radius, 64)], from, to);
    mesh
}

/// A block between two corners.
pub fn block(name: &str, low: V3, high: V3) -> Mesh {
    let mut mesh = Mesh::new(name, 0);
    let ring = vec![
        [low[0], low[1]],
        [high[0], low[1]],
        [high[0], high[1]],
        [low[0], high[1]],
    ];
    mesh.prism(&[ring], low[2], high[2]);
    mesh
}

/// A closed circle around the z axis.
pub fn ring(radius: f64, z: f64, pieces: u32) -> Vec<V3> {
    (0..=pieces)
        .map(|i| {
            let (sin, cos) = (TAU * f64::from(i % pieces) / f64::from(pieces)).sin_cos();
            [radius * cos, radius * sin, z]
        })
        .collect()
}
