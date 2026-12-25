//! Starts the example: a window, or the canvas of its web page.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    viewer_shell::exit(material_viewer::run(std::env::args().skip(1)))
}

#[cfg(target_arch = "wasm32")]
fn main() {
    material_viewer::start();
}
