//! Makes a STEP file of an IGES file: `cargo run --example iges2step --features step -- part.igs part.step`.

use std::error::Error;

use pcb_scene3d::iges;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        return Err("give an IGES file and the STEP file to write".into());
    };
    let made = iges::to_step(&std::fs::read(input)?)?;
    std::fs::write(&output, &made.step)?;
    println!(
        "{output}: {} solids, {} open surfaces",
        made.solids, made.sheets
    );
    for left in &made.left_out {
        let iges::LeftOut {
            kind, form, count, ..
        } = left;
        println!("left out: {count} of entity {kind} form {form}");
    }
    Ok(())
}
