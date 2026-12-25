//! The native window, and a script that works it.

use std::process::ExitCode;
use std::sync::mpsc::{Sender, channel};

use eframe::NativeOptions;
use eframe::egui::{Context, ViewportBuilder};
use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Ui, ViewportCommand};

/// What is printed at the end, or what went wrong.
pub type Outcome = Result<String, String>;

/// Prints what a program has to say and gives the code it ends with.
pub fn exit(outcome: Outcome) -> ExitCode {
    match outcome {
        Ok(text) => {
            #[expect(clippy::print_stdout, reason = "the text the program was asked for")]
            {
                print!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            #[expect(clippy::print_stderr, reason = "the end of a program that failed")]
            {
                eprintln!("{error}");
            }
            ExitCode::FAILURE
        }
    }
}

/// A window with a depth buffer for the 3D views, its size in points.
pub fn options(title: impl Into<String>, size: [f32; 2]) -> NativeOptions {
    NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(size),
        depth_buffer: 24,
        renderer: eframe::Renderer::Glow,
        ..NativeOptions::default()
    }
}

/// Opens a window and returns when it is closed.
///
/// # Errors
/// A message for the terminal, when there is no window system or no graphics.
pub fn open(
    name: &str,
    options: NativeOptions,
    app: impl eframe::App + 'static,
) -> Result<(), String> {
    eframe::run_native(name, options, Box::new(|_| Ok(Box::new(app)))).map_err(|e| e.to_string())
}

/// Steps through a window without anyone at the screen.
pub trait Script {
    /// What the pointer and the keys do before the next frame. The input of the person at the screen
    /// is left out.
    fn events(&mut self) -> Vec<Event> {
        Vec::new()
    }

    /// Draws a frame and goes on. Gives the text to print after the last step.
    ///
    /// # Errors
    /// A message for the terminal; the window closes then too.
    fn step(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) -> Result<Option<String>, String>;
}

/// Opens a window, lets the script work it and closes it. Gives the text of the last step.
///
/// # Errors
/// What a step or the graphics gave, or that the window was closed before the last step.
pub fn run(name: &str, options: NativeOptions, script: impl Script + 'static) -> Outcome {
    let (done, outcome) = channel();
    open(
        name,
        options,
        Runner {
            script,
            done: Some(done),
        },
    )?;
    outcome
        .try_recv()
        .map_err(|_| "the window closed before the end".to_owned())?
}

struct Runner<S> {
    script: S,
    /// Gone after the last step.
    done: Option<Sender<Outcome>>,
}

impl<S: Script> eframe::App for Runner<S> {
    fn raw_input_hook(&mut self, _ctx: &Context, input: &mut RawInput) {
        input.events = self.script.events();
        // Without a window manager nothing gives the window the keys.
        input.focused = true;
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        if self.done.is_none() {
            return;
        }
        let Some(outcome) = self.script.step(ui, frame).transpose() else {
            return ui.ctx().request_repaint();
        };
        if let Some(done) = self.done.take() {
            // Without a receiver nobody waits for the outcome.
            let _ = done.send(outcome);
        }
        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
    }
}

/// The primary button of the pointer goes down or up.
pub fn primary(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// A key goes down and up.
pub fn key(key: Key) -> [Event; 2] {
    [true, false].map(|pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App as _;

    struct Countdown(u32);

    impl Script for Countdown {
        fn step(&mut self, _: &mut Ui, _: &mut eframe::Frame) -> Result<Option<String>, String> {
            self.0 = self.0.checked_sub(1).ok_or("one step too many")?;
            Ok((self.0 == 0).then(|| "done".to_owned()))
        }
    }

    #[test]
    fn a_script_is_alone_with_its_window_and_ends_once() {
        let (done, outcome) = channel();
        let script = Countdown(2);
        let mut runner = Runner {
            script,
            done: Some(done),
        };
        let ctx = Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut closed = Vec::new();
        for _ in 0..4 {
            let mut input = RawInput {
                events: vec![Event::PointerMoved(Pos2::ZERO)],
                ..RawInput::default()
            };
            runner.raw_input_hook(&ctx, &mut input);
            assert!(input.events.is_empty() && input.focused);
            let mut output = ctx.run_ui(input, |ui| runner.ui(ui, &mut frame));
            output.textures_delta.clear();
            let mut views = output.viewport_output.values();
            closed.push(views.any(|v| v.commands.contains(&ViewportCommand::Close)));
        }
        assert_eq!(closed, [false, true, false, false]);
        assert_eq!(
            outcome.try_iter().collect::<Vec<_>>(),
            [Ok("done".to_owned())]
        );
    }
}
