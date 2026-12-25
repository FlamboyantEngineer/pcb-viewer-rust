//! Shows a board as the closed solids that `pcb_scene3d::analysis` makes of it, prints them, or
//! saves pictures of them.

mod capture;
mod options;
mod report;
mod window;

use std::process::ExitCode;

use ecad_model::Design;

use options::{Action, Options};
use window::Window;

/// A synthetic board with a castellated pad, plated edges and a filled and capped via.
const DEMO: &str = include_str!("../../boards/plated-edges.json");

fn run(options: Options) -> Result<String, String> {
    let (name, text) = match &options.board {
        None => ("plated-edges.json".to_owned(), DEMO.to_owned()),
        Some(path) => {
            let name = path.display().to_string();
            let text = std::fs::read_to_string(path).map_err(|e| format!("{name}: {e}"))?;
            (name, text)
        }
    };
    let design: Design = serde_json::from_str(&text).map_err(|e| format!("{name}: {e}"))?;
    let board = design.board.ok_or_else(|| format!("{name}: no board"))?;
    let analysis = pcb_scene3d::analysis::build(&board, &options.analysis);
    if matches!(options.action, Action::Report) {
        return Ok(report::text(&name, &board, &analysis));
    }
    let window = Window::new(board, options.analysis, analysis);
    let native = viewer_shell::options(format!("Solids for analysis: {name}"), capture::SIZE);
    if let Action::Capture(folder) = options.action {
        return capture::run(native, window, folder);
    }
    viewer_shell::open("analysis-viewer", native, window)?;
    Ok(String::new())
}

fn main() -> ExitCode {
    viewer_shell::exit(Options::read(std::env::args().skip(1)).and_then(run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pcb_scene3d::analysis::{AnalysisOptions, Severity, build};

    /// PV-SOLID-4.3: the demo gives every thickness, so nothing about it is assumed or wrong
    /// except what the sample leaves out on purpose.
    #[test]
    fn the_demo_board_has_no_contradictions() {
        let design: Design = serde_json::from_str(DEMO).unwrap();
        let analysis = build(&design.board.unwrap(), &AnalysisOptions::default());
        let invalid: Vec<_> = (analysis.findings.iter())
            .filter(|f| f.severity() == Severity::Invalid)
            .collect();
        assert!(invalid.is_empty(), "{invalid:?}");
        assert_eq!(analysis.conductors.len(), 3);
    }
}
