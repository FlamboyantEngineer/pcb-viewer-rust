//! Real pictures of a view, drawn by the software renderer of Mesa on an Xvfb of their own.

use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ecad_egui::Scene3dView;
use egui_glow::glow::{self, HasContext as _};

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(lib: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub const SIZE: [usize; 2] = [800, 600];

/// One screen at a time: a context is current for one thread.
static ONE: Mutex<()> = Mutex::new(());

/// Which OpenGL draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Api {
    /// The OpenGL 3.3 of a desktop.
    Desktop,
    /// OpenGL ES 3.0, whose shaders are those of WebGL 2.
    Embedded,
}

pub struct Screen {
    server: Child,
    gl: Arc<glow::Context>,
    painter: egui_glow::Painter,
    /// The host's own framebuffer, when it draws into one instead of the window's.
    own: Option<glow::Framebuffer>,
    _one: MutexGuard<'static, ()>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.painter.destroy();
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

/// A function of a library as a pointer of type `T`.
///
/// # Safety
/// `T` must be the type of the function with this name.
unsafe fn symbol<T: Copy>(lib: *mut c_void, name: &CStr) -> T {
    // SAFETY: `lib` comes from `dlopen`, and the caller vouches for the type.
    unsafe {
        let p = dlsym(lib, name.as_ptr());
        assert!(!p.is_null(), "{name:?}");
        std::mem::transmute_copy(&p)
    }
}

type Display = *mut c_void;
type Config = *mut c_void;
type Open = unsafe extern "C" fn(*const c_char) -> Display;
type Choose = unsafe extern "C" fn(Display, c_int, *const c_int, *mut c_int) -> *mut Config;
type Create =
    unsafe extern "C" fn(Display, Config, *mut c_void, c_int, *const c_int) -> *mut c_void;
type Buffer = unsafe extern "C" fn(Display, Config, *const c_int) -> usize;
type Current = unsafe extern "C" fn(Display, usize, usize, *mut c_void) -> c_int;
type Find = unsafe extern "C" fn(*const c_char) -> *const c_void;

/// Loads OpenGL with a context of its own on an X server.
///
/// # Safety
/// No other thread may use GLX at the same time.
unsafe fn context(display: &CStr, api: Api) -> glow::Context {
    // SAFETY: each symbol has the type of its C declaration, and the lists of attributes end with 0.
    unsafe {
        let x = dlopen(c"libX11.so.6".as_ptr(), 0x102);
        let lib = dlopen(c"libGL.so.1".as_ptr(), 0x102);
        assert!(!x.is_null() && !lib.is_null(), "libX11 and libGL are there");
        let open: Open = symbol(x, c"XOpenDisplay");
        let choose: Choose = symbol(lib, c"glXChooseFBConfig");
        let buffer: Buffer = symbol(lib, c"glXCreatePbuffer");
        let current: Current = symbol(lib, c"glXMakeContextCurrent");
        let find: Find = symbol(lib, c"glXGetProcAddressARB");
        let found = find(c"glXCreateContextAttribsARB".as_ptr());
        assert!(!found.is_null(), "contexts of a version can be made");
        let create: Create = std::mem::transmute(found);
        let display = open(display.as_ptr());
        assert!(!display.is_null(), "the server answers");
        // A pixel buffer with 8 bits for each of red, green, blue and alpha, 24 for depth and a back buffer,
        // without which Mesa tries to show what is drawn.
        let want = [
            0x8010, 4, 0x8011, 1, 8, 8, 9, 8, 10, 8, 11, 8, 12, 24, 5, 1, 0,
        ];
        let mut count = 0;
        let all = choose(display, 0, want.as_ptr(), &raw mut count);
        assert!(count > 0, "a pixel format fits");
        let config = *all;
        let (version, profile) = match api {
            Api::Desktop => ([3, 3], 1),
            Api::Embedded => ([3, 0], 4),
        };
        let of = [0x2091, version[0], 0x2092, version[1], 0x9126, profile, 0];
        let context = create(display, config, std::ptr::null_mut(), 1, of.as_ptr());
        assert!(!context.is_null(), "{api:?}");
        let [w, h] = SIZE.map(|v| v as c_int);
        let target = buffer(display, config, [0x8041, w, 0x8040, h, 0].as_ptr());
        assert!(current(display, target, target, context) != 0);
        glow::Context::from_loader_function_cstr(|name| find(name.as_ptr()))
    }
}

impl Screen {
    /// `None` on a machine without Xvfb, unless `ECAD_PICTURES` asks for pictures.
    pub fn new(api: Api) -> Option<Self> {
        let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        let mut command = Command::new("Xvfb");
        if std::env::var_os("WSL_DISTRO_NAME").is_some() {
            // WSLg mounts /tmp/.X11-unix read-only. Use Linux's abstract socket
            // on a separate display so that we never shadow WSLg's :0.
            let display = 1000 + std::process::id() % 30000;
            command
                .arg(format!(":{display}"))
                .args(["-nolisten", "unix", "-nolisten", "tcp"]);
        }
        let server = command
            .args(["-displayfd", "1", "-screen", "0", "900x700x24"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut server = match server {
            Ok(server) => server,
            Err(e) if std::env::var_os("ECAD_PICTURES").is_none() => {
                eprintln!("no picture is checked, as Xvfb does not start: {e}");
                return None;
            }
            Err(e) => panic!("Xvfb: {e}"),
        };
        let mut line = String::new();
        let mut said = BufReader::new(server.stdout.take().unwrap());
        said.read_line(&mut line).unwrap();
        let number: u16 = line.trim().parse().expect("Xvfb supplied a display number");
        let display = CString::new(format!(":{number}")).unwrap();
        // SAFETY: the lock lets one thread in at a time.
        let gl = Arc::new(unsafe { context(&display, api) });
        let painter = egui_glow::Painter::new(Arc::clone(&gl), "", None, false).unwrap();
        Some(Self {
            server,
            gl,
            painter,
            own: None,
            _one: one,
        })
    }

    /// Draws into a framebuffer of the host from now on, as a program does that puts the user interface on
    /// a texture.
    #[allow(dead_code, reason = "only the pictures of drawings are drawn there")]
    pub fn own_framebuffer(&mut self) {
        // SAFETY: the context is current here while the lock is held.
        unsafe {
            let [w, h] = SIZE.map(|v| v as i32);
            let color = self.gl.create_renderbuffer().unwrap();
            self.gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
            (self.gl).renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w, h);
            let own = self.gl.create_framebuffer().unwrap();
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(own));
            self.gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(color),
            );
            let status = self.gl.check_framebuffer_status(glow::FRAMEBUFFER);
            assert_eq!(status, glow::FRAMEBUFFER_COMPLETE);
            self.own = Some(own);
        }
    }

    /// The view once it asks for no further frame.
    #[allow(dead_code, reason = "the pictures of drawings have no 3D view")]
    pub fn picture(&mut self, view: &mut Scene3dView, selected: &BTreeSet<usize>) -> Picture {
        let picture = self.picture_of(&mut |ui| {
            view.show(ui, selected);
        });
        assert!(!view.unavailable(), "the shaders build");
        picture
    }

    /// What `show` draws in the whole window, once it asks for no further frame.
    pub fn picture_of(&mut self, show: &mut dyn FnMut(&mut egui::Ui)) -> Picture {
        let ctx = egui::Context::default();
        let [w, h] = SIZE;
        for _ in 0..40 {
            let size = egui::vec2(w as f32, h as f32);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..egui::RawInput::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let panel = egui::CentralPanel::default().frame(egui::Frame::NONE);
                panel.show(ui, &mut *show);
            });
            let shapes = ctx.tessellate(out.shapes, 1.0);
            // SAFETY: the context is current here while the lock is held.
            unsafe {
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, self.own);
                self.gl.clear_color(0.0, 0.0, 0.0, 1.0);
                self.gl.clear(glow::COLOR_BUFFER_BIT);
            }
            let size = SIZE.map(|v| v as u32);
            let textures = &mut out.textures_delta;
            (self.painter).paint_and_update_textures(size, 1.0, &shapes, textures);
            if !ctx.has_requested_repaint() {
                break;
            }
        }
        let mut raw = vec![0_u8; w * h * 4];
        // SAFETY: as above, and the slice holds four bytes for each pixel.
        unsafe {
            let to = glow::PixelPackData::Slice(Some(&mut raw));
            let (w, h) = (w as i32, h as i32);
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, self.own);
            (self.gl).read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, to);
            assert_eq!(self.gl.get_error(), glow::NO_ERROR);
        }
        let rows = raw.chunks_exact(w * 4).rev();
        let pixels = rows.flat_map(|row| row.as_chunks::<4>().0.iter());
        let picture = Picture(pixels.map(|&[r, g, b, _]| [r, g, b]).collect());
        // To look at them, and to compare those of two versions.
        if let Some(dir) = std::env::var_os("ECAD_PICTURE_DIR") {
            static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let test = std::thread::current()
                .name()
                .unwrap_or("picture")
                .to_owned();
            let bytes = picture.0.as_flattened().to_vec();
            let image = image::RgbImage::from_raw(w as u32, h as u32, bytes).unwrap();
            let name = format!("{}-{n}.png", test.replace("::", "-"));
            image.save(std::path::Path::new(&dir).join(name)).unwrap();
        }
        picture
    }
}

/// Pixels as red, green and blue, the top row first.
#[derive(PartialEq)]
pub struct Picture(pub Vec<[u8; 3]>);

impl Picture {
    /// The mean colour of the square of 9 pixels around a point.
    pub fn at(&self, p: egui::Pos2) -> [u8; 3] {
        self.around(p, 4)
            .iter()
            .fold([0_u32; 3], |sum, p| {
                [0, 1, 2].map(|k| sum[k] + u32::from(p[k]))
            })
            .map(|sum| (sum / 81) as u8)
    }

    /// All pixels no farther from a point than this along either side.
    pub fn around(&self, p: egui::Pos2, far: usize) -> Vec<[u8; 3]> {
        let (x, y) = (p.x.round() as usize, p.y.round() as usize);
        let rows = y - far..=y + far;
        rows.flat_map(|y| self.0[y * SIZE[0] + x - far..=y * SIZE[0] + x + far].to_vec())
            .collect()
    }

    /// How many pixels differ from those of another picture by more than this in a colour.
    pub fn differs(&self, other: &Self, by: u8) -> usize {
        let far = |(a, b): &(&[u8; 3], &[u8; 3])| (0..3).any(|k| a[k].abs_diff(b[k]) > by);
        self.0.iter().zip(&other.0).filter(far).count()
    }
}
