//! Lists the bodies, volumes and faces of a STEP or VRML model, gives some of them a material, and
//! draws them.
//!
//! ```sh
//! cargo run --example modelpieces --features step,picture -- part.step picture.ppm [1.*=metal f3-f9=gold ~f40=metal]
//! ```
//!
//! A `~` stands for the whole pin that a face is on, and all pins like it.

use std::error::Error;

use ecad_model::board::ModelFormat;
use pcb_scene3d::picture::{Shade, View, draw_pieces};
use pcb_scene3d::refine::{
    Area, Choices, FinishKind, Pieces, RefineError, Spread, finish, pieces, refine,
};

/// The pieces that an argument names.
fn chosen(of: &Pieces, names: &str) -> Result<Vec<String>, RefineError> {
    let Some(from) = names.strip_prefix('~') else {
        return Ok(vec![names.to_owned()]);
    };
    let pin = of.spread(&of.find(&[from])?, Spread::ToInsideCorners);
    Ok(of.names(&of.alike(&pin)))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let input = args.next().ok_or("give a STEP or VRML file")?;
    let output = args.next().ok_or("give a file for the picture")?;
    let bytes = std::fs::read(&input)?;
    let format = ModelFormat::from_path(&input);
    let found = pieces(&bytes, format)?;
    println!("{} parts, {} faces", found.parts.len(), found.faces.len());
    for part in found.parts.iter().take(40) {
        let faces = part.faces.clone().collect();
        let [lo, hi] = found.bounds(&faces).unwrap_or_default();
        println!(
            "{} {:?}: {} faces, {lo:.2?} to {hi:.2?}",
            part.id,
            part.name,
            faces.len()
        );
    }
    let mut areas = Vec::new();
    for arg in args {
        let (names, finish) = arg.split_once('=').ok_or("give pieces=finish")?;
        areas.push(Area {
            name: names.to_owned(),
            pieces: chosen(&found, names)?,
            finish: finish.to_owned(),
        });
    }
    // Each part in a colour of its own, until it gets a material.
    let mut shades: Vec<Shade> = (found.faces.iter())
        .map(|f| {
            let turn = f.part as f64 * 2.4;
            let color = [0.0, 2.1, 4.2].map(|k| (150.0 + 80.0 * (turn + k).cos()) as u8);
            Shade {
                color,
                is_metal: false,
            }
        })
        .collect();
    for area in &areas {
        let finish = finish(&area.finish).ok_or("no such finish")?;
        for face in found.find(&area.pieces)? {
            shades[face] = Shade {
                color: [finish.color.r, finish.color.g, finish.color.b],
                is_metal: finish.kind == FinishKind::Metal,
            };
        }
    }
    let view = View {
        turn: 25.0,
        tilt: -50.0,
        board: false,
    };
    let drawn = draw_pieces(&found, &shades, &view, 800, None)?.picture;
    let mut ppm = format!("P6 {} {} 255\n", drawn.width, drawn.height).into_bytes();
    ppm.extend(drawn.rgba.chunks(4).flat_map(|p| &p[..3]));
    std::fs::write(&output, ppm)?;
    let choices = Choices {
        areas,
        ..Choices::default()
    };
    let refined = refine(&bytes, format, &choices)?;
    println!(
        "{} bytes, {} with the materials",
        bytes.len(),
        refined.len()
    );
    Ok(())
}
