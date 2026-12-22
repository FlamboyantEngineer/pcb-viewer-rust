//! Building the shader programs of the 2D and 3D views.
#![allow(unsafe_code)] // glow's calls talk to the driver directly

use egui_glow::glow::{self, HasContext as _};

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
