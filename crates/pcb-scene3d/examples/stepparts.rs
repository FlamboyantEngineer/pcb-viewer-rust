//! Lists the parts of a STEP file: `cargo run -p pcb-scene3d --features step --example stepparts -- part.step`.

fn main() {
    let path = std::env::args().nth(1).expect("a STEP file");
    let text = std::fs::read_to_string(&path).expect("readable");
    for p in pcb_scene3d::step::parts(&text).expect("a STEP model") {
        let b = p
            .mesh
            .positions
            .iter()
            .fold([[f32::MAX; 3], [f32::MIN; 3]], |[lo, hi], q| {
                [
                    [0, 1, 2].map(|k| lo[k].min(q[k])),
                    [0, 1, 2].map(|k| hi[k].max(q[k])),
                ]
            });
        println!(
            "{:<6} {:<16} {:?} {:.2?} {:.2?}",
            p.id, p.name, p.color, b[0], b[1]
        );
    }
}
