//! Time and memory of contact checks with as many bodies as large assemblies have.
//!
//! `python3 scripts/clean-build.py run --locked --release -p pcb-scene3d --example contacts`

use std::sync::Arc;
use std::time::Instant;

use pcb_scene3d::contact::{Assembly, Class, Geometry, Settings};
use pcb_scene3d::math::{IDENTITY, mul, rotate_z, translate};
use pcb_scene3d::mesh::{Mesh, circle};

/// A resident size of this program from the system, MB. `None` where it does not tell.
fn memory(line: &str) -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let row = status.lines().find(|l| l.starts_with(line))?;
    let kilobytes: f64 = row.split_whitespace().nth(1)?.parse().ok()?;
    Some(kilobytes / 1024.0)
}

fn part(rings: &[Vec<[f64; 2]>], height: f64) -> Result<Arc<Geometry>, Box<dyn std::error::Error>> {
    let mut mesh = Mesh::new("part", 0);
    mesh.prism(rings, 0.0, height);
    Ok(Arc::new(Geometry::from_meshes([(&mesh, &IDENTITY)])?))
}

/// Boards above each other, each with holes, round parts on it and pins in the holes. Every tenth part
/// stands 0.05 mm above its board, every tenth is sunk into it by 0.2 mm, and every fiftieth has an open
/// surface.
fn stack(boards: u32, side: u32) -> Result<(Assembly, usize, usize), Box<dyn std::error::Error>> {
    let pitch = 5.0;
    let size = f64::from(side) * pitch;
    let mut rings = vec![vec![[0.0, 0.0], [size, 0.0], [size, size], [0.0, size]]];
    for k in 0..side * side {
        let (x, y) = (f64::from(k % side), f64::from(k / side));
        rings.push(circle([x * pitch + 4.0, y * pitch + 4.0], 0.5, 24));
    }
    let plate = part(&rings, 1.6)?;
    // A round part with two collars.
    let mut comb = Mesh::new("comb", 0);
    let post = circle([0.0; 2], 1.4, 96);
    let collar = circle([0.0; 2], 1.0, 96);
    comb.flat(std::slice::from_ref(&post), 0.0, false);
    for k in 0..2 {
        let z = f64::from(k);
        comb.wall(&post, z, z + 0.6, true);
        comb.flat(&[post.clone(), collar.clone()], z + 0.6, true);
        comb.wall(&collar, z + 0.6, z + 1.0, true);
        if k == 0 {
            comb.flat(&[post.clone(), collar.clone()], 1.0, false);
        }
    }
    let mut open = comb.clone();
    comb.flat(&[collar], 2.0, true);
    open.name = "open".into();
    let comb = Arc::new(Geometry::from_meshes([(&comb, &IDENTITY)])?);
    let open = Arc::new(Geometry::from_meshes([(&open, &IDENTITY)])?);
    let pin = part(&[circle([0.0; 2], 0.45, 24)], 3.0)?;

    let mut assembly = Assembly::new(Settings::default())?;
    let (mut id, mut triangles) = (0, 0);
    let mut add = |geometry: &Arc<Geometry>, pose| {
        id += 1;
        triangles += geometry.triangle_count();
        assembly.insert(id, 1, Arc::clone(geometry), pose)
    };
    for level in 0..boards {
        let z = f64::from(level) * 8.0;
        add(&plate, translate(0.0, 0.0, z))?;
        for k in 0..side * side {
            let (x, y) = (f64::from(k % side) * pitch, f64::from(k / side) * pitch);
            let up = match k % 10 {
                3 => 0.05,
                7 => -0.2,
                _ => 0.0,
            };
            let at = translate(x + 1.7, y + 1.7, z + 1.6 + up);
            let kind = if k % 50 == 1 { &open } else { &comb };
            add(kind, mul(&at, &rotate_z(f64::from(k))))?;
            add(&pin, translate(x + 4.0, y + 4.0, z - 1.0))?;
        }
    }
    Ok((assembly, id as usize, triangles))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "bodies  triangles  pairs near  all pairs  build ms  check ms  after a move ms (pairs)  \
         overlaps  unresolved  memory MB (highest)",
    );
    for (boards, side) in [(1, 10), (4, 16), (8, 25)] {
        let begun = Instant::now();
        let (mut assembly, bodies, triangles) = stack(boards, side)?;
        let built = begun.elapsed();
        let begun = Instant::now();
        let report = assembly.check(&|_| true);
        let checked = begun.elapsed();
        let pose = *assembly.pose(2).ok_or("the first part is missing")?;
        assembly.set_pose(2, mul(&translate(0.1, 0.0, 0.0), &pose))?;
        let begun = Instant::now();
        let again = assembly.check(&|_| true);
        let moved = begun.elapsed();
        let megabytes = |line| memory(line).map_or("-".to_owned(), |m| format!("{m:.0}"));
        println!(
            "{bodies:6}  {triangles:9}  {:10}  {:9}  {:8.0}  {:8.0}  {:15.1} ({:5})  {:8}  {:10}  {} ({})",
            report.pairs.len(),
            report.pairs.len() + report.separated_by_box,
            built.as_secs_f64() * 1e3,
            checked.as_secs_f64() * 1e3,
            moved.as_secs_f64() * 1e3,
            again.computed,
            report.count(Class::Overlapping),
            report.count(Class::Unresolved),
            megabytes("VmRSS"),
            megabytes("VmHWM"),
        );
    }
    Ok(())
}
