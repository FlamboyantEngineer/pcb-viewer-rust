//! Pictures that are drawn beside the screen: the coats of the 2D view, and what a view keeps of its last
//! frame so that an idle one costs next to nothing.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use egui_glow::glow::{self, HasContext as _};

use crate::glsl::texel_texture;

/// The size of a picture in pixels.
pub(crate) type Size = (i32, i32);

/// The corners of a rectangle of the viewport, from (0, 0) to (1, 1), as a strip of four.
pub(crate) const COMPOSITE_VS: &str = r"
// The corner nearest to (0, 0) and the one across from it.
uniform vec4 u_area;
out vec2 v_uv;
void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1));
    v_uv = mix(u_area.xy, u_area.zw, corner);
    gl_Position = vec4(v_uv * 2.0 - 1.0, 0.0, 1.0);
}
";

/// A colour buffer with a depth and a stencil, multisampled or not, which ends up in a texture.
pub(crate) struct Target {
    /// Where it is drawn: the multisampled framebuffer, or `resolve` itself.
    pub draw: glow::Framebuffer,
    renderbuffers: Vec<glow::Renderbuffer>,
    resolve: glow::Framebuffer,
    pub texture: glow::Texture,
}

/// The framebuffer egui is painted into: the window's, or that of a host that draws egui onto a texture.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn host_framebuffer(gl: &glow::Context) -> Option<glow::Framebuffer> {
    unsafe { gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING) }
}

/// The canvas. Glow panics when it is asked on the web while no other framebuffer is bound.
#[cfg(target_arch = "wasm32")]
pub(crate) fn host_framebuffer(_: &glow::Context) -> Option<glow::Framebuffer> {
    None
}

/// How many samples a pixel of the framebuffer in use has.
pub(crate) fn samples_in_use(gl: &glow::Context) -> i32 {
    unsafe { gl.get_parameter_i32(glow::SAMPLES) }
}

/// A renderbuffer of `format` with `samples` (0 for none).
fn renderbuffer(
    gl: &glow::Context,
    samples: i32,
    format: u32,
    size: Size,
) -> Option<glow::Renderbuffer> {
    unsafe {
        let made = gl.create_renderbuffer().ok()?;
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(made));
        if samples > 1 {
            gl.renderbuffer_storage_multisample(
                glow::RENDERBUFFER,
                samples,
                format,
                size.0,
                size.1,
            );
        } else {
            gl.renderbuffer_storage(glow::RENDERBUFFER, format, size.0, size.1);
        }
        gl.bind_renderbuffer(glow::RENDERBUFFER, None);
        Some(made)
    }
}

/// Binds renderbuffers to the framebuffer in use. Whether it can be drawn into then.
fn is_complete(gl: &glow::Context, parts: &[(u32, glow::Renderbuffer)]) -> bool {
    unsafe {
        for (place, part) in parts {
            gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, *place, glow::RENDERBUFFER, Some(*part));
        }
        gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE
    }
}

impl Target {
    /// Makes one and leaves one of its framebuffers bound. With fewer samples than asked for where the driver has no more.
    /// `None`, with nothing left behind, when it refuses.
    pub(crate) fn new(gl: &glow::Context, size: Size, samples: i32) -> Option<Self> {
        unsafe {
            let texture = texel_texture(gl)?;
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                size.0,
                size.1,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
            let Ok(resolve) = gl.create_framebuffer() else {
                gl.delete_texture(texture);
                return None;
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(resolve));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let most = gl.get_parameter_i32(glow::MAX_SAMPLES);
            let samples = samples.clamp(0, most.max(0));
            // A complete multisample buffer is of no use if its destination texture failed to allocate.
            if samples > 1 && !is_complete(gl, &[]) {
                gl.delete_framebuffer(resolve);
                gl.delete_texture(texture);
                log::warn!("no offscreen texture of {} x {} pixels", size.0, size.1);
                return None;
            }
            if samples > 1
                && let Ok(draw) = gl.create_framebuffer()
            {
                let color = renderbuffer(gl, samples, glow::RGBA8, size);
                let depth = renderbuffer(gl, samples, glow::DEPTH24_STENCIL8, size);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(draw));
                if let (Some(color), Some(depth)) = (color, depth) {
                    let parts = [
                        (glow::COLOR_ATTACHMENT0, color),
                        (glow::DEPTH_STENCIL_ATTACHMENT, depth),
                    ];
                    if is_complete(gl, &parts) {
                        return Some(Self {
                            draw,
                            renderbuffers: vec![color, depth],
                            resolve,
                            texture,
                        });
                    }
                }
                gl.delete_framebuffer(draw);
                for part in [color, depth].into_iter().flatten() {
                    gl.delete_renderbuffer(part);
                }
            }
            // One sample, on the texture itself.
            let depth = renderbuffer(gl, 0, glow::DEPTH24_STENCIL8, size);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(resolve));
            let parts = depth.map(|depth| (glow::DEPTH_STENCIL_ATTACHMENT, depth));
            let complete = depth.is_some() && is_complete(gl, parts.as_slice());
            let target = Self {
                draw: resolve,
                renderbuffers: depth.into_iter().collect(),
                resolve,
                texture,
            };
            if !complete {
                log::warn!("no offscreen target of {} x {} pixels", size.0, size.1);
                target.free(gl);
                return None;
            }
            Some(target)
        }
    }

    /// Brings what was drawn from pixel `from` to pixel `to` into the texture.
    pub(crate) fn finish(&self, gl: &glow::Context, [from, to]: [Size; 2]) {
        if self.draw == self.resolve {
            return;
        }
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.draw));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.resolve));
            gl.blit_framebuffer(
                from.0,
                from.1,
                to.0,
                to.1,
                from.0,
                from.1,
                to.0,
                to.1,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
        }
    }

    /// Frees all of it but the texture.
    fn free_buffers(&self, gl: &glow::Context) {
        unsafe {
            if self.draw != self.resolve {
                gl.delete_framebuffer(self.draw);
            }
            for &part in &self.renderbuffers {
                gl.delete_renderbuffer(part);
            }
            gl.delete_framebuffer(self.resolve);
        }
    }

    pub(crate) fn free(&self, gl: &glow::Context) {
        self.free_buffers(gl);
        unsafe { gl.delete_texture(self.texture) };
    }
}

/// How a frame gets onto the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// It is drawn: it is another one than the last.
    Draw,
    /// It is drawn into a picture that is kept, for it came twice and may come again.
    Keep,
    /// The picture is shown.
    Show,
}

/// The last frame of a view by all that decides what it looks like, and its picture once it came twice. So a view that
/// turns or moves draws at no further cost, and one that is only painted again, as egui does for every movement
/// of the pointer, shows a texture.
pub(crate) struct Kept<K> {
    last: Option<K>,
    picture: Option<glow::Texture>,
    /// The driver had no room for a picture of the last frame.
    is_refused: bool,
}

impl<K> Default for Kept<K> {
    fn default() -> Self {
        Self {
            last: None,
            picture: None,
            is_refused: false,
        }
    }
}

impl<K: PartialEq> Kept<K> {
    /// What is to be done for the frame that `next` stands for. `old` frees the picture of another one.
    pub(crate) fn step(&mut self, next: K, old: impl FnOnce(glow::Texture)) -> Step {
        if self.last.as_ref() != Some(&next) {
            self.last = Some(next);
            self.is_refused = false;
            if let Some(picture) = self.picture.take() {
                old(picture);
            }
            return Step::Draw;
        }
        match self.picture {
            Some(_) => Step::Show,
            None if self.is_refused => Step::Draw,
            None => Step::Keep,
        }
    }

    pub(crate) fn picture(&self) -> Option<glow::Texture> {
        self.picture
    }

    pub(crate) fn take_picture(&mut self) -> Option<glow::Texture> {
        self.last = None;
        self.picture.take()
    }

    /// Draws the picture of the last frame with `paint`, which finds a framebuffer of this size to fill. The host's is in
    /// use again after it, with its viewport. `false` when there is no room, and then nothing was drawn.
    pub(crate) fn keep(
        &mut self,
        gl: &glow::Context,
        viewport: &egui::epaint::ViewportInPixels,
        paint: impl FnOnce(glow::Framebuffer),
    ) -> bool {
        let host = host_framebuffer(gl);
        let size = (viewport.width_px, viewport.height_px);
        let target = Target::new(gl, size, samples_in_use(gl));
        if let Some(target) = &target {
            unsafe {
                gl.viewport(0, 0, size.0, size.1);
                gl.disable(glow::SCISSOR_TEST);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
            }
            paint(target.draw);
            target.finish(gl, [(0, 0), size]);
            target.free_buffers(gl);
            self.picture = Some(target.texture);
        }
        self.is_refused = target.is_none();
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, host);
            gl.enable(glow::SCISSOR_TEST);
            gl.viewport(viewport.left_px, viewport.from_bottom_px, size.0, size.1);
        }
        target.is_some()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    /// PV-V3D-1.8, PV-V2D-4.11
    #[test]
    fn a_frame_that_comes_twice_is_kept_until_another_one_comes() {
        let mut kept = Kept::default();
        let mut freed = 0;
        let mut step = |kept: &mut Kept<u8>, key| kept.step(key, |_| freed += 1);
        assert_eq!(step(&mut kept, 1), Step::Draw);
        assert_eq!(step(&mut kept, 2), Step::Draw, "a view that turns");
        assert_eq!(step(&mut kept, 2), Step::Keep);
        // What `keep` leaves behind.
        kept.picture = NonZeroU32::new(7).map(glow::NativeTexture);
        assert_eq!(step(&mut kept, 2), Step::Show);
        assert_eq!(step(&mut kept, 2), Step::Show);
        assert_eq!(step(&mut kept, 3), Step::Draw);
        assert!(kept.picture().is_none());
        assert_eq!(step(&mut kept, 3), Step::Keep);
        kept.is_refused = true;
        assert_eq!(
            step(&mut kept, 3),
            Step::Draw,
            "no room is not asked for again"
        );
        assert_eq!(step(&mut kept, 4), Step::Draw);
        assert_eq!(step(&mut kept, 4), Step::Keep, "another size may fit");
        assert_eq!(freed, 1);
    }
}
