//! The command line.

use std::path::PathBuf;

use pcb_scene3d::analysis::AnalysisOptions;

const USAGE: &str = "\
analysis-viewer [BOARD.json] [thicknesses]
    opens a window; without a file it shows a synthetic board
analysis-viewer --report [BOARD.json] [thicknesses]
    prints the solids, what they join and what was assumed
analysis-viewer --capture DIR [BOARD.json] [thicknesses]
    saves a picture of each view and closes the window

BOARD.json is an ecad-model design. Thicknesses in millimetres are used where the board gives
none: --foil, --hole-wall, --cap, --edge. --tolerance is the largest distance of a chord from
its arc.";

/// What to do with the solids.
#[derive(Debug, PartialEq)]
pub enum Action {
    Show,
    Report,
    Capture(PathBuf),
}

#[derive(Debug, PartialEq)]
pub struct Options {
    pub board: Option<PathBuf>,
    pub action: Action,
    pub analysis: AnalysisOptions,
}

/// A length in millimetres from 0.1 µm to 1 mm.
fn length(text: &str) -> Option<f64> {
    let value = text.parse().ok()?;
    (1e-4..=1.0).contains(&value).then_some(value)
}

impl Options {
    pub fn read(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            board: None,
            action: Action::Show,
            analysis: AnalysisOptions::default(),
        };
        while let Some(word) = args.next() {
            let mut value = || {
                args.next()
                    .ok_or_else(|| format!("{word} needs a value\n\n{USAGE}"))
            };
            let analysis = &mut options.analysis;
            let target = match word.as_str() {
                "--help" => return Err(USAGE.to_owned()),
                "--report" => {
                    options.action = Action::Report;
                    continue;
                }
                "--capture" => {
                    options.action = Action::Capture(value()?.into());
                    continue;
                }
                "--tolerance" => &mut analysis.tolerance,
                "--foil" => &mut analysis.foil,
                "--hole-wall" => &mut analysis.hole_wall,
                "--cap" => &mut analysis.cap,
                "--edge" => &mut analysis.edge,
                _ if word.starts_with("--") || options.board.is_some() => {
                    return Err(format!("{word} is not known\n\n{USAGE}"));
                }
                _ => {
                    options.board = Some(word.into());
                    continue;
                }
            };
            let text = value()?;
            *target = length(&text)
                .ok_or_else(|| format!("{word} takes 0.0001 to 1 mm, not {text}\n\n{USAGE}"))?;
        }
        Ok(options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Options, String> {
        Options::read(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn a_board_an_action_and_thicknesses_are_read_in_any_order() {
        let options = read("--edge 0.03 a.json --capture out --hole-wall 0.018").unwrap();
        let analysis = AnalysisOptions {
            edge: 0.03,
            hole_wall: 0.018,
            ..AnalysisOptions::default()
        };
        assert_eq!(
            options,
            Options {
                board: Some("a.json".into()),
                action: Action::Capture("out".into()),
                analysis,
            }
        );
    }

    #[test]
    fn wrong_command_lines_are_refused() {
        for line in [
            "a.json b.json",
            "--edge",
            "--edge -1",
            "--edge NaN",
            "--what",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }
}
