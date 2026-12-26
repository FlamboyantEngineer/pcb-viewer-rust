//! Drawing the cut faces of a section with OpenGL, from buffers that stay while the cut does: pan and
//! zoom change one matrix.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use egui_glow::glow::{self, HasContext as _};

use crate::field::gpu::Surface;
use crate::glsl::{ContextId, Once, Program, uniforms};
use crate::scene3d::cut::muted;
use crate::scene3d::{BufferKey, CpuMesh, Orphan, abandon};

const VERTEX: &str = "\
in vec3 a_pos;
uniform mat4 u_vp;
uniform mat4 u_place;
void main() { gl_Position = u_vp * u_place * vec4(a_pos, 1.0); }
";
const FRAGMENT: &str = "\
uniform vec3 u_color;
out vec4 o_color;
void main() { o_color = vec4(u_color, 1.0); }
";

uniforms!(FaceUniforms { vp, place, color });

/// The GL objects of the cut faces of one view.
#[derive(Default)]
pub(super) struct FaceGpu {
    context: Option<ContextId>,
    program: Once<Program<FaceUniforms>>,
    faces: HashMap<BufferKey, Surface>,
}

// SAFETY: as for the scene's buffers: raw GL handles, touched only on the thread of their context.
unsafe impl Send for FaceGpu {}

impl Drop for FaceGpu {
    fn drop(&mut self) {
        if let Some(context) = self.context.take() {
            let faces = self.faces.drain().flat_map(|(_, s)| s.orphans());
            let program = self.program.take().map(|p| Orphan::Program(p.handle));
            abandon(&context, faces.chain(program));
        }
    }
}

impl FaceGpu {
    /// The shaders do not build here.
    pub fn is_refused(&self) -> bool {
        self.program.is_refused()
    }

    /// Draws the faces in order, each in one colour. What the driver refuses is left out.
    pub fn paint<'a>(
        &mut self,
        gl: &Arc<glow::Context>,
        faces: impl Iterator<Item = &'a CpuMesh> + Clone,
        vp: &[f32; 16],
    ) {
        let context = ContextId::of(gl);
        if self.context.as_ref() != Some(&context) {
            *self = Self::default();
            self.context = Some(context);
        }
        let used: HashSet<_> = faces.clone().map(BufferKey::of).collect();
        for (_, unused) in self.faces.extract_if(|key, _| !used.contains(key)) {
            unused.free(gl);
        }
        if used.is_empty() {
            return;
        }
        let made =
            (self.program).get_or(|| Program::new(gl, "section", [VERTEX, FRAGMENT], &["a_pos"]));
        let Some(Program { handle, at }) = made else {
            return;
        };
        unsafe {
            gl.use_program(Some(*handle));
            gl.disable(glow::CULL_FACE);
            gl.uniform_matrix_4_f32_slice(at.vp.as_ref(), false, vp);
        }
        for mesh in faces {
            let key = BufferKey::of(mesh);
            if !self.faces.contains_key(&key) {
                let (vertices, indices) = (&mesh.vertices, &mesh.indices);
                let made = Surface::new(gl, mesh, vertices, 24, Some(indices), indices.len());
                self.faces.extend(made.map(|made| (key, made)));
            }
            let Some(face) = self.faces.get(&key) else {
                continue;
            };
            let [r, g, b, _] = muted(mesh.color);
            unsafe {
                gl.uniform_matrix_4_f32_slice(at.place.as_ref(), false, &mesh.transform);
                gl.uniform_3_f32(at.color.as_ref(), r, g, b);
                gl.bind_vertex_array(Some(face.vao));
                gl.draw_elements(glow::TRIANGLES, face.count, glow::UNSIGNED_INT, 0);
            }
        }
        unsafe { gl.bind_vertex_array(None) };
    }
}
