//! Converts one component model file (STEP, VRML or STL) to GLB, for checking how it loads.
//!
//! `python scripts/clean-build.py run --locked --release -p pcb-scene3d --features step,glb --example model2glb -- part.step part.glb`

use ecad_model::board::{Board, Component, Model3d};
use pcb_scene3d::loaders::FileLoader;
use pcb_scene3d::{SceneOptions, build_scene, glb::write_glb};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(input), Some(output)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: model2glb <model file> <out.glb>");
        std::process::exit(2);
    };
    let path = std::fs::canonicalize(input).expect("model file");
    let board = Board {
        components: vec![Component {
            designator: "U1".into(),
            models: vec![Model3d::from_path(&path.to_string_lossy())],
            ..Component::default()
        }],
        ..Board::default()
    };
    let options = SceneOptions {
        placeholders: false,
        ..SceneOptions::default()
    };
    let scene = build_scene(&board, &options);
    let started = std::time::Instant::now();
    let glb = write_glb(&scene, &board, &mut FileLoader::default());
    eprintln!("{} bytes in {:?}", glb.len(), started.elapsed());
    std::fs::write(output, glb).expect("write output");
}
