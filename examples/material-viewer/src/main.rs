//! Starts the example: a window, or the canvas of the web page.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    match material_viewer::run(std::env::args().skip(1)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    material_viewer::start();
}
