//! Says which colours and which writing a STEP or VRML model has, and writes it with the
//! recommended finishes and without the recommended marks.
//!
//! ```sh
//! cargo run --example modelrefine --features step -- part.step [out.step]
//! ```

use std::error::Error;

use ecad_model::board::ModelFormat;
use pcb_scene3d::refine::{refine, survey};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or("give a STEP or VRML file")?;
    let bytes = std::fs::read(&input)?;
    let format = ModelFormat::from_path(&input);
    let found = survey(&bytes, format)?;
    for c in &found.colors {
        let share = c.share * 100.0;
        println!("{} {share:.1} % -> {}", c.key(), c.suggested.name);
    }
    for m in &found.marks {
        let [width, height, depth] = m.size;
        let at = [0, 1, 2].map(|k| f64::midpoint(m.bounds[0][k], m.bounds[1][k]));
        println!(
            "{} {:?} {:?}, {} pieces, {width:.2} x {height:.2} x {depth:.3} mm at {at:.2?}{}",
            m.id,
            m.form,
            m.kind,
            m.pieces,
            if m.is_recommended { ", to remove" } else { "" }
        );
    }
    if let Some(output) = args.next() {
        let refined = refine(&bytes, format, &found.recommended())?;
        let left = survey(&refined, format)?.marks.len();
        std::fs::write(&output, refined)?;
        println!("{output}: {left} marks left");
    }
    Ok(())
}
