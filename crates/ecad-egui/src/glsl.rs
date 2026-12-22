//! Building the shader programs of the 2D and 3D views.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::any::Any;
use std::sync::{Arc, Weak};

use egui_glow::glow::{self, HasContext as _};

/// Which GL context an object belongs to. It keeps the context's allocation, not the
/// context, so no later context can have the same identity, as it could with a bare address.
#[derive(Clone)]
pub(crate) struct ContextId(Weak<dyn Any>);

// SAFETY: only the identity and the reference counts are used, never the context, which is dropped
// by its last `Arc` and not here.
unsafe impl Send for ContextId {}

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

/// Compiles and links a program for the GLSL version of `gl`, with `attributes` bound to
/// locations 0, 1, 2… Logs what the driver says and frees everything when a step fails.
pub(crate) fn compile(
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
    use super::ContextId;
    use std::sync::Arc;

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
