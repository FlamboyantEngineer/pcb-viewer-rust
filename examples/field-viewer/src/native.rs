//! The native window and its command line.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use eframe::egui;

use crate::bench::Bench;
use crate::capture::{Capture, Shot};
use crate::cases::Cases;
use crate::state::State;
use crate::viewer::Viewer;

const USAGE: &str = "\
field-viewer [--size WxH] [key=value ...]
    opens a window
field-viewer --capture DIR [--size WxH] [--density N] [key=value ...]
             --shot NAME [--size WxH] [--density N] [key=value ...] [--shot ...]
    saves DIR/NAME.png for each shot, with the words to take it again in DIR/NAME.txt, and
    closes the window; what comes before the first shot
    holds for all of them; with --verify before it, the colours in the 3D view are compared with
    what the probes read, and with the last shot that had no field, arrows or lines
field-viewer --bench
    prints the times and the memory of a large generated board
field-viewer --cases DIR
    draws small scenes with a known answer, compares every place with what is drawn and read
    there, and saves the pictures

keys: view side camera yaw pitch distance target projection center scale hide lid components
      field on around isolines gaps range pad probe arrows lines phase retrace seeds
      length spacing ontop cut cutat cutflip cuts slab plane planeat planeflip source
      handle seccenter secscale edges onlygaps marks hotspots profile along figure
      frame play compare restore case show";

/// The command line, read.
#[derive(Debug, PartialEq)]
struct Options {
    base: Shot,
    capture: Option<PathBuf>,
    verify: bool,
    bench: bool,
    cases: Option<PathBuf>,
    shots: Vec<Shot>,
}

/// Width and height in points, each from 100 to 8000.
fn size(text: &str) -> Option<[f32; 2]> {
    let (w, h) = text.split_once('x')?;
    let side = |v: &str| v.parse::<u16>().ok().filter(|v| (100..=8000).contains(v));
    Some([side(w)?.into(), side(h)?.into()])
}

/// Pixels for each point, from 0.5 to 4.
fn density(text: &str) -> Option<f32> {
    text.parse().ok().filter(|v| (0.5..=4.0).contains(v))
}

/// A name that is a file name and nothing else.
fn name(text: String) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (!text.is_empty() && text.chars().all(plain)).then_some(text)
}

impl Options {
    fn read(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut options = Self {
            base: Shot {
                name: String::new(),
                size: [1280.0, 760.0],
                density: 1.0,
                state: State::default(),
            },
            capture: None,
            verify: false,
            bench: false,
            cases: None,
            shots: Vec::new(),
        };
        while let Some(word) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{word} needs a value"));
            let base = options.base.clone();
            let shot = options.shots.last_mut().unwrap_or(&mut options.base);
            let read = match word.as_str() {
                "--help" => return Err(USAGE.to_owned()),
                "--verify" => {
                    options.verify = true;
                    Some(())
                }
                "--bench" => {
                    options.bench = true;
                    Some(())
                }
                "--cases" => {
                    options.cases = Some(value()?.into());
                    Some(())
                }
                "--capture" => {
                    options.capture = Some(value()?.into());
                    Some(())
                }
                "--shot" => name(value()?).map(|name| options.shots.push(Shot { name, ..base })),
                "--size" => size(&value()?).map(|size| shot.size = size),
                "--density" => density(&value()?).map(|density| shot.density = density),
                _ => {
                    shot.state
                        .set(&word)
                        .map_err(|e| format!("{e}\n\n{USAGE}"))?;
                    Some(())
                }
            };
            read.ok_or_else(|| format!("{word} does not take this value\n\n{USAGE}"))?;
        }
        if options.capture.is_some() == options.shots.is_empty() {
            return Err(format!("--capture and --shot need each other\n\n{USAGE}"));
        }
        Ok(options)
    }
}

/// Opens the window the command line asks for, and returns when it is closed. Gives what is to
/// be printed: the pictures saved, or a table of times.
///
/// # Errors
/// A message for the terminal, when the command line, the graphics or a picture fails.
pub fn run(args: impl Iterator<Item = String>) -> Result<String, String> {
    let options = Options::read(args)?;
    if options.bench {
        let (bench, table) = Bench::new()?;
        return tell(bench, [1280.0, 760.0], &table);
    }
    if let Some(folder) = options.cases {
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let (cases, table) = Cases::new(folder)?;
        return tell(cases, [600.0, 420.0], &table);
    }
    let first = options.shots.first().unwrap_or(&options.base).clone();
    let viewer = Viewer::new(first.state).map_err(|e| e.to_string())?;
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Board fields: analytic test data")
            .with_inner_size(first.size),
        depth_buffer: 24,
        renderer: eframe::Renderer::Glow,
        ..eframe::NativeOptions::default()
    };
    let Some(folder) = options.capture else {
        eframe::run_native("field-viewer", native, Box::new(|_| Ok(Box::new(viewer))))
            .map_err(|e| e.to_string())?;
        return Ok(String::new());
    };
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let (capture, result) = Capture::new(viewer, folder, options.shots, options.verify);
    eframe::run_native("field-viewer", native, Box::new(|_| Ok(Box::new(capture))))
        .map_err(|e| e.to_string())?;
    let saved = result
        .try_recv()
        .map_err(|_| "the window closed before every picture was taken".to_owned())??;
    let lines = saved.iter().map(|path| format!("{}\n", path.display()));
    Ok(lines.collect())
}

/// Runs a program that closes its window by itself, without waiting for the screen between frames.
/// Gives the table it sends.
fn tell(
    app: impl eframe::App + 'static,
    size: [f32; 2],
    table: &Receiver<Result<String, String>>,
) -> Result<String, String> {
    let native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size(size),
        depth_buffer: 24,
        renderer: eframe::Renderer::Glow,
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: false,
            ..eframe::egui_glow::GlowConfiguration::default()
        },
        ..eframe::NativeOptions::default()
    };
    eframe::run_native("field-viewer", native, Box::new(|_| Ok(Box::new(app))))
        .map_err(|e| e.to_string())?;
    table
        .try_recv()
        .map_err(|_| "the window closed before the end".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Result<Options, String> {
        Options::read(line.split_whitespace().map(str::to_owned))
    }

    #[test]
    fn a_shot_starts_from_the_words_before_the_first_one() {
        let options = read(
            "--capture out --size 800x600 lid=on --shot a field=bump --shot b --density 2 lid=off",
        )
        .unwrap();
        let [a, b] = options.shots.as_slice() else {
            panic!("two shots");
        };
        assert_eq!((a.name.as_str(), b.name.as_str()), ("a", "b"));
        assert_eq!((a.size, b.size), ([800.0, 600.0], [800.0, 600.0]));
        assert_eq!((a.density, b.density), (1.0, 2.0));
        assert!(a.state.lid && a.state.field.is_some());
        assert!(!b.state.lid && b.state.field.is_none());
    }

    #[test]
    fn wrong_command_lines_are_refused() {
        for line in [
            "--capture out",
            "--shot a",
            "--capture out --shot ../a",
            "--capture out --shot",
            "--size 10x10",
            "--size 800",
            "--density 0",
            "lid=maybe",
            "--unknown",
        ] {
            assert!(read(line).is_err(), "{line}");
        }
    }
}
