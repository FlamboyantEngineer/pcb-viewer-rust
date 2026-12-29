//! The shader programs of the 2D and 3D views, and what else all painters with OpenGL do alike.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::any::Any;
use std::sync::{Arc, Mutex, Weak};

use egui_glow::glow::{self, HasContext as _};

/// Which GL context an object belongs to. It keeps the context's allocation, not the
/// context, so no later context can have the same identity, as it could with a bare address.
#[derive(Clone)]
pub(crate) struct ContextId(Weak<dyn Any>);

// SAFETY: only the identity and the reference counts are used, never the context, which is dropped
// by its last `Arc` and not here.
unsafe impl Send for ContextId {}
// SAFETY: as above; the counts are atomic.
unsafe impl Sync for ContextId {}

impl ContextId {
    /// The identity of `context`.
    pub(crate) fn of<T: 'static>(context: &Arc<T>) -> Self {
        let weak: Weak<T> = Arc::downgrade(context);
        Self(weak)
    }

    /// Whether the context still exists.
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl PartialEq for ContextId {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.0, &other.0)
    }
}

/// Defines the places of a program's uniforms, one field for each. The field `vp` is `u_vp`.
macro_rules! uniforms {
    ($(#[$doc:meta])* $name:ident { $($field:ident),* $(,)? }) => {
        $(#[$doc])*
        pub(crate) struct $name {
            $(pub $field: Option<glow::UniformLocation>),*
        }

        impl $crate::glsl::Uniforms for $name {
            fn of(at: &dyn Fn(&str) -> Option<glow::UniformLocation>) -> Self {
                Self { $($field: at(concat!("u_", stringify!($field)))),* }
            }
        }
    };
}
pub(crate) use uniforms;

/// The places of the uniforms of a program, looked up once.
pub(crate) trait Uniforms {
    /// `at` gives the place of a name, or `None` when the program does not use it.
    fn of(at: &dyn Fn(&str) -> Option<glow::UniformLocation>) -> Self;
}

/// A linked program with the places of its uniforms.
pub(crate) struct Program<U> {
    pub handle: glow::Program,
    pub at: U,
}

impl<U: Uniforms> Program<U> {
    /// As [`compile`].
    pub(crate) fn new(
        gl: &glow::Context,
        name: &str,
        [vertex, fragment]: [&str; 2],
        attributes: &[&str],
    ) -> Option<Self> {
        let handle = compile(gl, name, vertex, fragment, attributes)?;
        let at = U::of(&|name| unsafe { gl.get_uniform_location(handle, name) });
        Some(Self { handle, at })
    }
}

/// What is made at its first use, once: when the driver refuses it, it is not asked again.
#[derive(Default)]
pub(crate) enum Once<T> {
    #[default]
    New,
    Refused,
    Made(T),
}

impl<T> Once<T> {
    /// Makes it unless that was tried before.
    pub(crate) fn get_or(&mut self, make: impl FnOnce() -> Option<T>) -> Option<&T> {
        if matches!(self, Self::New) {
            *self = make().map_or(Self::Refused, Self::Made);
        }
        self.get()
    }

    pub(crate) fn get(&self) -> Option<&T> {
        match self {
            Self::Made(made) => Some(made),
            Self::New | Self::Refused => None,
        }
    }

    pub(crate) fn is_refused(&self) -> bool {
        matches!(self, Self::Refused)
    }

    pub(crate) fn take(&mut self) -> Option<T> {
        match std::mem::take(self) {
            Self::Made(made) => Some(made),
            Self::New | Self::Refused => None,
        }
    }
}

/// A buffer with these bytes, bound to `target`.
pub(crate) fn filled(gl: &glow::Context, target: u32, bytes: &[u8]) -> Option<glow::Buffer> {
    unsafe {
        let buffer = gl.create_buffer().ok()?;
        gl.bind_buffer(target, Some(buffer));
        gl.buffer_data_u8_slice(target, bytes, glow::STATIC_DRAW);
        Some(buffer)
    }
}

/// A texture without a picture yet, whose texels are read as they are. It is bound to the first unit.
pub(crate) fn texel_texture(gl: &glow::Context) -> Option<glow::Texture> {
    unsafe {
        let made = gl.create_texture().ok()?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(made));
        for (name, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
        }
        Some(made)
    }
}

/// Starts `objects` afresh on another context than the one at `place`: those made so far mean nothing there.
/// They are left to their own context.
pub(crate) fn adopt<T: Default>(
    objects: &mut T,
    context: &ContextId,
    place: fn(&mut T) -> &mut Option<ContextId>,
) {
    if place(objects).as_ref() != Some(context) {
        *objects = T::default();
        *place(objects) = Some(context.clone());
    }
}

/// Has `gpu`, which a view shares with its callbacks, paint over `rect` when egui comes to it. The host
/// asked what `is_refused` tells before that, so another frame is asked for when it changes.
pub(crate) fn paint_with<G: Send + 'static>(
    painter: &egui::Painter,
    rect: egui::Rect,
    gpu: &Arc<Mutex<G>>,
    is_refused: fn(&G) -> bool,
    paint: impl Fn(&mut G, &Arc<glow::Context>) + Send + Sync + 'static,
) {
    let (gpu, ctx) = (Arc::clone(gpu), painter.ctx().clone());
    let callback = egui_glow::CallbackFn::new(move |_, painter| {
        let Ok(mut gpu) = gpu.lock() else {
            return;
        };
        crate::scene3d::free_orphans(painter.gl());
        let before = is_refused(&gpu);
        paint(&mut gpu, painter.gl());
        if is_refused(&gpu) != before {
            ctx.request_repaint();
        }
    });
    painter.add(egui::PaintCallback {
        rect,
        callback: Arc::new(callback),
    });
}

/// Compiles and links a program for the GLSL version of `gl`, with `attributes` bound to
/// locations 0, 1, 2… Logs what the driver says and frees everything when a step fails.
fn compile(
    gl: &glow::Context,
    name: &str,
    vertex: &str,
    fragment: &str,
    attributes: &[&str],
) -> Option<glow::Program> {
    let version = egui_glow::ShaderVersion::get(gl);
    let precision = if version.is_embedded() {
        "precision highp float;\nprecision highp int;\n"
    } else {
        ""
    };
    let header = format!("{}\n{precision}", version.version_declaration());
    unsafe {
        let program = gl.create_program().ok()?;
        let mut shaders = Vec::new();
        // Frees what was made so far when a step fails.
        let discard = |shaders: &[glow::Shader]| {
            for &s in shaders {
                gl.delete_shader(s);
            }
            gl.delete_program(program);
        };
        for (kind, src) in [
            (glow::VERTEX_SHADER, vertex),
            (glow::FRAGMENT_SHADER, fragment),
        ] {
            let Ok(s) = gl.create_shader(kind) else {
                discard(&shaders);
                return None;
            };
            shaders.push(s);
            gl.shader_source(s, &format!("{header}{src}"));
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                log::warn!("{name} shader: {}", gl.get_shader_info_log(s));
                discard(&shaders);
                return None;
            }
            gl.attach_shader(program, s);
        }
        for (i, a) in attributes.iter().enumerate() {
            gl.bind_attrib_location(program, i as u32, a);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            log::warn!("{name} program: {}", gl.get_program_info_log(program));
            discard(&shaders);
            return None;
        }
        for s in shaders {
            gl.detach_shader(program, s);
            gl.delete_shader(s);
        }
        Some(program)
    }
}

#[cfg(test)]
mod tests {
    use super::{ContextId, Once, adopt};
    use std::sync::Arc;

    #[test]
    fn what_the_driver_refused_is_not_asked_for_again() {
        let mut made = Once::default();
        assert!(!made.is_refused());
        assert_eq!(made.get_or(|| None::<u8>), None);
        assert_eq!(made.get_or(|| Some(1)), None);
        assert!(made.is_refused() && made.take().is_none());
        assert_eq!(made.get_or(|| Some(2)), Some(&2));
        assert_eq!(made.get_or(|| None), Some(&2));
    }

    #[test]
    fn what_was_made_on_another_context_is_not_used() {
        let [first, second] = [Arc::new(1_u8), Arc::new(2_u8)];
        let mut objects = (None, 0);
        for (context, before) in [(&first, 0), (&first, 7), (&second, 0), (&first, 0)] {
            let id = ContextId::of(context);
            adopt(&mut objects, &id, |o| &mut o.0);
            assert!(objects.0 == Some(id) && objects.1 == before);
            objects.1 = 7;
        }
    }

    #[test]
    fn a_new_context_is_never_taken_for_a_dead_one() {
        let first = Arc::new(1_u64);
        let key = ContextId::of(&first);
        assert!(ContextId::of(&Arc::clone(&first)) == key && key.is_alive());
        drop(first);
        // The allocator would like to give the freed address to one of these.
        let next: Vec<Arc<u64>> = (0..64).map(Arc::new).collect();
        assert!(next.iter().all(|gl| ContextId::of(gl) != key));
    }
}
