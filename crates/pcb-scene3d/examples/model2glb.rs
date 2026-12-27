//! Converts one component model file (STEP, VRML or STL) to GLB, for checking how it loads.
//!
//! `python scripts/clean-build.py run --locked --release -p pcb-scene3d --features step,glb --example model2glb -- part.step part.glb`

use pcb_scene3d::glb::write_model;
use pcb_scene3d::loaders::{model_format, read_bytes};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let (Some(input), Some(output)) = (args.get(1), args.get(2)) else {
        return Err("usage: model2glb <model file> <out.glb>".into());
    };
    let started = std::time::Instant::now();
    let model = read_bytes(&std::fs::read(input)?, model_format(input))?;
    let glb = write_model(&model, input);
    eprintln!("{} bytes in {:?}", glb.len(), started.elapsed());
    std::fs::write(output, glb)?;
    Ok(())
}
