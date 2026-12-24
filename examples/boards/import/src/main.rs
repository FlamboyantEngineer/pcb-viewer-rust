//! Reads a KiCad board and writes it as `ecad-model` JSON. See `examples/boards/README.md`.

use std::error::Error;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(from), Some(to), None) = (args.next(), args.next(), args.next()) else {
        return Err("usage: board-import <board.kicad_pcb> <snapshot.json>".into());
    };
    // The name alone, so the output does not depend on where the checkout lies.
    let name = std::path::Path::new(&from)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("the board has no file name")?;
    let design: ecad_model::Design = kicad_tools::read_board(name, &std::fs::read_to_string(&from)?)?;
    for note in &design.diagnostics {
        println!("{note:?}");
    }
    let mut json = serde_json::to_string(&design)?;
    json.push('\n');
    std::fs::write(to, json)?;
    Ok(())
}
