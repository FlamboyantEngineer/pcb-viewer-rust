//! Draws the pictures of the README from the demo design into `docs/images`.
//!
//! `pictures [DIR]` writes `board.png` and `net.png` (`ecad-raster`), `return-path.png` (its
//! return path check), `stackup.png` and `stackup-dark.png` (a stack-up from the side), and
//! `schematic.png`, `board-3d.png`, `model-edit.png` and `spacing.png` (the `ecad-egui` views). The views are drawn
//! without a window: they need a system EGL with OpenGL ES 3, such as Mesa's software renderer on Linux.
//! Where that is missing the others are written and the program says what is left out.
#![expect(unsafe_code, reason = "Loading EGL and reading the frame back")]

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use ecad_draw::sheet::{SheetTheme, sheet_drawing};
use ecad_draw::stackup::{StackOptions, side_view};
use ecad_egui::scene3d::{Scene3dData, Scene3dView};
use ecad_egui::{DrawingView, Highlight};
use ecad_model::layer::Layer;
use ecad_raster::checks::{ReturnPathRequest, return_path};
use ecad_raster::{
    CaptureRequest, FrameSpec, Image, ImageSpec, PictureSpec, capture, render_drawing,
};
use egui_glow::glow::{self, HasContext as _};
use pcb_scene3d::SceneOptions;
use pcb_scene3d::loaders::NoModels;

#[path = "pictures/model_edit.rs"]
mod model_edit;
#[path = "pictures/spacing.rs"]
mod spacing;

type Error = Box<dyn std::error::Error>;

fn main() -> Result<(), Error> {
    let dir: PathBuf = std::env::args_os()
        .nth(1)
        .map_or_else(|| "docs/images".into(), Into::into);
    std::fs::create_dir_all(&dir)?;
    let save = |name: &str, image: &Image| -> Result<(), Error> {
        let path = dir.join(name);
        std::fs::write(&path, image.to_png()?)?;
        println!("{} ({} x {})", path.display(), image.width, image.height);
        Ok(())
    };

    let design = pcb_viewer_examples::design();
    let board = design.board.as_ref().ok_or("the demo has a board")?;
    let schematic = design.schematic.as_ref().ok_or("the demo has a sheet")?;
    let nets: BTreeSet<usize> = ["SDA", "SCL"]
        .iter()
        .filter_map(|name| board.net_by_name(name))
        .collect();

    // Images of one request share the frame, so they compare pixel for pixel.
    let captured = capture(
        board,
        &CaptureRequest {
            frame: FrameSpec {
                margin_mm: 1.0,
                ..FrameSpec::default()
            },
            images: vec![
                ImageSpec::default(),
                ImageSpec {
                    layers: Some(vec![
                        Layer::BOTTOM_COPPER,
                        Layer::TOP_COPPER,
                        Layer::BoardOutline,
                    ]),
                    nets: nets.clone(),
                    ..ImageSpec::default()
                },
            ],
        },
    )?;
    save("board.png", &captured.images[0])?;
    save("net.png", &captured.images[1])?;

    let report = return_path(
        board,
        &ReturnPathRequest {
            nets,
            ..ReturnPathRequest::default()
        },
    )?;
    if let Some(image) = report.images.first() {
        save("return-path.png", image)?;
    }

    let hdi = pcb_viewer_examples::hdi_board();
    for (name, dark) in [("stackup.png", false), ("stackup-dark.png", true)] {
        let options = StackOptions {
            dark,
            ..StackOptions::default()
        };
        let drawing = side_view(&hdi.stack(), &hdi.via_types(), &options);
        let spec = PictureSpec {
            max_px: 3000,
            ..PictureSpec::default()
        };
        save(name, &render_drawing(&drawing, &|_| true, &spec)?)?;
    }

    let mut offscreen = match Offscreen::new() {
        Ok(offscreen) => offscreen,
        Err(error) => {
            println!("no EGL with OpenGL ES 3 ({error}): the pictures of the views are left out");
            return Ok(());
        }
    };
    let sheet = sheet_drawing(&schematic.sheets[0], &SheetTheme::kicad());
    let mut view = DrawingView::new(Arc::new(sheet));
    let image = offscreen.draw([1000.0, 710.0], |ui| {
        view.show(ui, &Highlight::default(), &[]);
    })?;
    save("schematic.png", &image)?;

    let scene = Scene3dData::build(board, &SceneOptions::default(), &mut NoModels);
    let mut view = Scene3dView::new(Arc::new(scene));
    view.camera.yaw = -52.0;
    view.camera.pitch = 46.0;
    let size = [900.0, 560.0];
    // The first frame fits the board with room to turn it; come closer than that.
    offscreen.draw(size, |ui| {
        view.show(ui, &BTreeSet::new());
    })?;
    view.camera.distance *= 0.82;
    view.camera.target[0] += 3.7;
    view.camera.target[1] -= 4.7;
    let image = offscreen.draw(size, |ui| {
        view.show(ui, &BTreeSet::new());
    })?;
    save("board-3d.png", &image)?;

    let [before, after] = model_edit::scenes()?;
    let mut views = [before, after].map(|scene| Scene3dView::new(Arc::new(scene)));
    for view in &mut views {
        view.camera.yaw = 38.0;
        view.camera.pitch = 34.0;
    }
    let show = |views: &mut [Scene3dView; 2], ui: &mut egui::Ui| {
        ui.columns(2, |columns| {
            for (view, ui) in views.iter_mut().zip(columns) {
                view.show(ui, &BTreeSet::new());
            }
        });
    };
    let size = [1100.0, 420.0];
    offscreen.draw(size, |ui| show(&mut views, ui))?;
    for view in &mut views {
        view.camera.distance *= 0.84;
    }
    let image = offscreen.draw(size, |ui| show(&mut views, ui))?;
    save("model-edit.png", &image)?;

    let (mut flat, mut solid) = spacing::views().ok_or("the board has both nets")?;
    let mut show = |zoom: f32| {
        solid.camera.distance *= zoom;
        offscreen.draw([1100.0, 420.0], |ui| {
            ui.columns(2, |columns| {
                flat.show(&mut columns[0], &Highlight::default(), &[]);
                solid.show(&mut columns[1], &BTreeSet::new());
            });
        })
    };
    show(1.0)?;
    save("spacing.png", &show(0.8)?)
}

/// An OpenGL ES 3 context without a window, and egui on it.
struct Offscreen {
    gl: Arc<glow::Context>,
    painter: egui_glow::Painter,
    egui: egui::Context,
}

impl Offscreen {
    /// Pixels per egui point: the pictures stay sharp on dense screens.
    const SCALE: f32 = 2.0;

    fn new() -> Result<Self, Error> {
        use khronos_egl as egl;
        const PLATFORM_SURFACELESS_MESA: egl::Enum = 0x31DD;
        // SAFETY: the system's EGL is loaded by its usual name and used as its API asks.
        let egl = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required()? };
        // SAFETY: the surfaceless platform takes the default display.
        let display = unsafe {
            egl.get_platform_display(
                PLATFORM_SURFACELESS_MESA,
                egl::DEFAULT_DISPLAY,
                &[egl::ATTRIB_NONE],
            )?
        };
        egl.initialize(display)?;
        egl.bind_api(egl::OPENGL_ES_API)?;
        let config = egl
            .choose_first_config(
                display,
                &[
                    egl::SURFACE_TYPE,
                    egl::PBUFFER_BIT,
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_ES3_BIT,
                    egl::NONE,
                ],
            )?
            .ok_or("no suitable configuration")?;
        let context = egl.create_context(
            display,
            config,
            None,
            &[egl::CONTEXT_CLIENT_VERSION, 3, egl::NONE],
        )?;
        egl.make_current(display, None, None, Some(context))?;
        // SAFETY: the context made current above stays current until the program ends, and
        // the library stays loaded because the instance is never dropped.
        let gl = Arc::new(unsafe {
            glow::Context::from_loader_function(|name| {
                egl.get_proc_address(name)
                    .map_or(std::ptr::null(), |f| f as *const std::ffi::c_void)
            })
        });
        #[expect(clippy::mem_forget, reason = "the library has to stay loaded")]
        std::mem::forget(egl);
        let painter = egui_glow::Painter::new(gl.clone(), "", None, false)?;
        Ok(Self {
            gl,
            painter,
            egui: egui::Context::default(),
        })
    }

    /// Draws `ui` at `size` points and returns the last of a few frames: fonts and images are
    /// ready from the second one on.
    fn draw(&mut self, size: [f32; 2], mut ui: impl FnMut(&mut egui::Ui)) -> Result<Image, Error> {
        let pixels = size.map(|v| (v * Self::SCALE) as u32);
        let [width, height] = pixels.map(|v| v as i32);
        let target = self.target(width, height)?;
        for _ in 0..4 {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                ..egui::RawInput::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(Self::SCALE);
            let mut out = self.egui.run_ui(input, |root| ui(root));
            let shapes = self.egui.tessellate(out.shapes, out.pixels_per_point);
            // SAFETY: plain OpenGL calls on the current context.
            unsafe { self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target)) };
            self.painter.clear(pixels, [0.0, 0.0, 0.0, 1.0]);
            self.painter.paint_and_update_textures(
                pixels,
                out.pixels_per_point,
                &shapes,
                &mut out.textures_delta,
            );
        }
        self.read(target, width, height)
    }

    /// A multisampled frame with colour and depth.
    fn target(&self, width: i32, height: i32) -> Result<glow::Framebuffer, Error> {
        let gl = &self.gl;
        // SAFETY: plain OpenGL calls on the current context.
        unsafe {
            let target = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target));
            for (attachment, format) in [
                (glow::COLOR_ATTACHMENT0, glow::RGBA8),
                (glow::DEPTH_ATTACHMENT, glow::DEPTH_COMPONENT24),
            ] {
                let buffer = gl.create_renderbuffer()?;
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(buffer));
                gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, 4, format, width, height);
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    attachment,
                    glow::RENDERBUFFER,
                    Some(buffer),
                );
            }
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return Err("the frame is not complete".into());
            }
            Ok(target)
        }
    }

    /// Resolves the samples of `target` and reads its pixels, top row first.
    fn read(&self, target: glow::Framebuffer, width: i32, height: i32) -> Result<Image, Error> {
        let gl = &self.gl;
        let row = width as usize * 4;
        let mut data = vec![0; row * height as usize];
        // SAFETY: plain OpenGL calls on the current context; `data` holds the whole frame.
        unsafe {
            let resolved = gl.create_framebuffer()?;
            let color = gl.create_renderbuffer()?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
            gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, width, height);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(resolved));
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(color),
            );
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(target));
            gl.disable(glow::SCISSOR_TEST);
            gl.blit_framebuffer(
                0,
                0,
                width,
                height,
                0,
                0,
                width,
                height,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(resolved));
            gl.read_pixels(
                0,
                0,
                width,
                height,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut data)),
            );
        }
        let rgba: Vec<u8> = data.chunks_exact(row).rev().flatten().copied().collect();
        Ok(Image {
            width: width as u32,
            height: height as u32,
            rgba,
        })
    }
}
