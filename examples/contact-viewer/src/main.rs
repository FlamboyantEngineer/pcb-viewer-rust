//! Starts the example: a window, or the canvas of `web/index.html`.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> Result<(), String> {
    let text = contact_viewer::run(std::env::args().skip(1))?;
    print!("{text}");
    Ok(())
}

#[cfg(target_arch = "wasm32")]
fn main() {
    contact_viewer::start();
}
