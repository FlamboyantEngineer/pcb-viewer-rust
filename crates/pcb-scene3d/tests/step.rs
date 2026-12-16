//! Writes a box as STEP with truck and reads it back through the scene's STEP loader.
#![cfg(feature = "step")]

use truck_modeling::{Point3, Vector3, builder};
use truck_stepio::out;

fn box_step(w: f64, d: f64, h: f64) -> String {
    let v = builder::vertex(Point3::new(0.0, 0.0, 0.0));
    let e = builder::tsweep(&v, Vector3::new(w, 0.0, 0.0));
    let f = builder::tsweep(&e, Vector3::new(0.0, d, 0.0));
    let solid = builder::tsweep(&f, Vector3::new(0.0, 0.0, h));
    let compressed = solid.compress();
    out::CompleteStepDisplay::new(
        out::StepModel::from(&compressed),
        out::StepHeaderDescriptor::default(),
    )
    .to_string()
}

#[test]
fn reads_a_box() {
    let text = box_step(2.0, 3.0, 4.0);
    let model = pcb_scene3d::step::parse(&text).expect("box parses");
    let tris: usize = model
        .meshes
        .iter()
        .map(pcb_scene3d::mesh::Mesh::triangle_count)
        .sum();
    assert!(tris >= 12, "{tris} triangles");
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for m in &model.meshes {
        let (a, b) = m.bounds().unwrap();
        for k in 0..3 {
            lo[k] = lo[k].min(a[k]);
            hi[k] = hi[k].max(b[k]);
        }
    }
    for (k, want) in [2.0f32, 3.0, 4.0].into_iter().enumerate() {
        assert!(
            lo[k].abs() < 1e-4 && (hi[k] - want).abs() < 1e-4,
            "{lo:?} {hi:?}"
        );
    }
    // Normals point out of the box: triangles on the top face have +Z normals.
    let mut top = 0;
    for m in &model.meshes {
        for t in m.indices.as_chunks::<3>().0 {
            if t.iter()
                .all(|&i| (m.positions[i as usize][2] - 4.0).abs() < 1e-4)
            {
                top += 1;
                for &i in t {
                    assert!(m.normals[i as usize][2] > 0.99);
                }
            }
        }
    }
    assert!(top >= 2, "{top} top triangles");
}

#[test]
fn rejects_garbage() {
    assert!(pcb_scene3d::step::parse("not a step file").is_none());
}
