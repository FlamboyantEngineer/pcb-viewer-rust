//! Pictures of the window.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{ColorImage, Context, Vec2, ViewportCommand};

/// How long one picture may take, for a window system that refuses the size or gives no picture.
const PATIENCE: Duration = Duration::from_secs(60);

/// The way of a picture from the graphics to a later frame, one after the other.
#[derive(Debug)]
pub struct Pictures {
    way: (Sender<Arc<ColorImage>>, Receiver<Arc<ColorImage>>),
    patience: Duration,
    /// When the picture that is waited for was begun.
    begun: Option<Instant>,
    /// The size the window has and the one it was told to take, while they differ.
    refused: Option<[Vec2; 2]>,
}

impl Default for Pictures {
    fn default() -> Self {
        Self {
            way: channel(),
            patience: PATIENCE,
            begun: None,
            refused: None,
        }
    }
}

impl Pictures {
    /// Whether the window has this size in points and these pixels for each point. If not, it is told
    /// to take them.
    pub fn sized(&mut self, ctx: &Context, size: [f32; 2], density: f32) -> bool {
        self.begun.get_or_insert_with(Instant::now);
        let (has, wanted) = (ctx.content_rect().size(), Vec2::from(size));
        let is_there = (has - wanted).abs().max_elem() <= 1.0
            && (ctx.pixels_per_point() - density).abs() < 1e-3;
        self.refused = (!is_there).then_some([has, wanted]);
        if !is_there {
            ctx.set_pixels_per_point(density);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(wanted));
        }
        is_there
    }

    /// Asks for a picture of the frame that is drawn now.
    pub fn request(&mut self, ctx: &Context) {
        self.begun.get_or_insert_with(Instant::now);
        let taken = self.way.0.clone();
        ctx.request_screenshot(move |image| {
            // The window may have been closed meanwhile.
            let _ = taken.send(image);
        });
    }

    /// The picture, in the frame in which it has arrived. To be called in every frame until it
    /// comes.
    ///
    /// # Errors
    /// When the picture takes too long.
    pub fn take(&mut self) -> Result<Option<Arc<ColorImage>>, String> {
        if let Ok(image) = self.way.1.try_recv() {
            self.begun = None;
            return Ok(Some(image));
        }
        if self.begun.is_some_and(|b| b.elapsed() >= self.patience) {
            let why = self
                .refused
                .map(|[has, wanted]| format!("; the window is {has:?} points, not {wanted:?}"));
            return Err(format!("no picture in time{}", why.unwrap_or_default()));
        }
        Ok(None)
    }
}

/// Makes the folder for the pictures.
///
/// # Errors
/// A message for the terminal.
pub fn folder(path: impl Into<PathBuf>) -> Result<PathBuf, String> {
    let path = path.into();
    std::fs::create_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Saves a picture as `name.png` in a folder and gives its path.
///
/// # Errors
/// A message for the terminal.
pub fn save(folder: &Path, name: &str, image: &ColorImage) -> Result<PathBuf, String> {
    let write = |path: &Path| -> Result<(), Box<dyn std::error::Error>> {
        let [width, height] = image.resolution();
        let picture = ecad_raster::Image {
            width: width.try_into()?,
            height: height.try_into()?,
            rgba: image.as_raw().to_vec(),
        };
        Ok(std::fs::write(path, picture.to_png()?)?)
    };
    let path = folder.join(name).with_extension("png");
    write(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// One path in each line.
pub fn lines(paths: &[PathBuf]) -> String {
    let paths = paths.iter().map(|p| p.display().to_string() + "\n");
    paths.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, RawInput, Rect};

    fn frame(size: [f32; 2], mut show: impl FnMut(&Context)) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size.into())),
            ..RawInput::default()
        };
        let mut output = Context::default().run_ui(input, |ui| show(ui.ctx()));
        output.textures_delta.clear();
    }

    #[test]
    fn a_window_that_never_gets_its_size_ends_with_an_error() {
        let mut pictures = Pictures {
            patience: Duration::ZERO,
            ..Pictures::default()
        };
        assert_eq!(pictures.take(), Ok(None), "nothing was asked for");
        frame([300.0, 200.0], |ctx| {
            assert!(!pictures.sized(ctx, [800.0, 600.0], 1.0));
        });
        let error = pictures.take().unwrap_err();
        assert!(error.contains("300") && error.contains("800"), "{error}");
        frame([800.0, 600.0], |ctx| {
            assert!(pictures.sized(ctx, [800.0, 600.0], 1.0));
        });
        assert_eq!(pictures.take(), Err("no picture in time".to_owned()));
    }

    #[test]
    fn a_picture_that_came_is_given_once_and_ends_the_wait() {
        let mut pictures = Pictures::default();
        frame([300.0, 200.0], |ctx| pictures.request(ctx));
        assert_eq!(pictures.take(), Ok(None));
        let image = Arc::new(ColorImage::default());
        pictures.way.0.send(Arc::clone(&image)).unwrap();
        assert_eq!(pictures.take(), Ok(Some(image)));
        pictures.patience = Duration::ZERO;
        assert_eq!(pictures.take(), Ok(None));
    }
}
