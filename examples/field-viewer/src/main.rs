//! Starts the example: a window, or the canvas of `web/index.html`.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    match field_viewer::run(std::env::args().skip(1)) {
        Ok(saved) => {
            for path in saved {
                println!("{}", path.display());
            }
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    field_viewer::start();
}
