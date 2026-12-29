//! The edges of the triangles that carry a field. A triangle is drawn once more over itself, with its
//! edges only, so they are as wide everywhere and hidden wherever the surface is.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::collections::{HashMap, HashSet};

use egui_glow::glow::{self, HasContext as _};

use super::gpu::{FieldDraw, Surface};
use crate::glsl::{Once, Program, uniforms};
use crate::scene3d::wire::shared_edges;
use crate::scene3d::{BufferKey, Clip, CpuMesh, Orphan};

uniforms!(EdgeUniforms {
    vp,
    model,
    density,
    ink,
    accent,
    clip
});

/// The GL objects of the edges of one view.
#[derive(Default)]
pub(super) struct EdgeGpu {
    program: Once<Program<EdgeUniforms>>,
    meshes: HashMap<BufferKey, Surface>,
}

/// Triangle boundaries for fields without polygon outlines.
fn outer_edges(mesh: &CpuMesh) -> Vec<u8> {
    let mut outer = vec![0_u8; mesh.indices.len() / 3];
    let edges = shared_edges(&mesh.indices);
    for same in edges.chunk_by(|a, b| a.0 == b.0) {
        let [([from, to], triangle)] = same else {
            continue;
        };
        let t = *triangle as usize;
        let corners = mesh.indices.as_chunks::<3>().0.get(t);
        // An edge goes by the corner opposite to it.
        let corner = corners.and_then(|c| c.iter().position(|i| i != from && i != to));
        if let (Some(k), Some(o)) = (corner, outer.get_mut(t)) {
            *o |= 1 << k;
        }
    }
    outer
}

fn vertices(mesh: &CpuMesh, outlines: Option<&[u8]>) -> Vec<f32> {
    let outer;
    let masks = if let Some(given) = outlines {
        given
    } else {
        outer = outer_edges(mesh);
        &outer
    };
    let points = mesh.vertices.as_chunks::<6>().0;
    let mut out = Vec::with_capacity(
        masks
            .iter()
            .filter(|&&m| m != 0 || outlines.is_none())
            .count()
            * 12,
    );
    for (triangle, outer) in mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(masks.iter().copied())
    {
        if outer == 0 && outlines.is_some() {
            continue;
        }
        for (k, i) in (0_u8..).zip(triangle) {
            let [x, y, z, ..] = points.get(*i as usize).copied().unwrap_or_default();
            out.extend([x, y, z, f32::from(k + 4 * outer)]);
        }
    }
    out
}

impl EdgeGpu {
    /// Gives up its objects, for a view that is gone.
    pub fn take(&mut self) -> Vec<Orphan> {
        let meshes = self.meshes.drain().flat_map(|(_, s)| s.orphans());
        let program = self.program.take().map(|p| Orphan::Program(p.handle));
        meshes.chain(program).collect()
    }

    pub fn size(&self) -> usize {
        self.meshes.values().map(|s| s.size).sum()
    }

    /// Frees what this frame does not draw.
    pub fn sweep(&mut self, gl: &glow::Context, draws: &[FieldDraw<'_>]) {
        if self.meshes.is_empty() {
            return;
        }
        let with = draws.iter().filter(|d| d.inspect.edges);
        let used: HashSet<_> = with.map(|d| BufferKey::of(d.mesh)).collect();
        for (_, unused) in self.meshes.extract_if(|key, _| !used.contains(key)) {
            unused.free(gl);
        }
    }

    fn mesh(
        &mut self,
        gl: &glow::Context,
        draw: &FieldDraw<'_>,
    ) -> Option<(glow::VertexArray, i32)> {
        let mesh = draw.mesh;
        let key = BufferKey::of(mesh);
        if let Some(s) = self.meshes.get(&key) {
            return Some((s.vao, s.count));
        }
        let data = vertices(mesh, draw.outlines.map(|o| o.mask.as_ref()));
        if data.is_empty() {
            return None;
        }
        let made = Surface::new(gl, mesh, &data, 16, None, data.len() / 4)?;
        unsafe {
            gl.bind_vertex_array(Some(made.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, made.buffers.first().copied());
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 1, glow::FLOAT, false, 16, 12);
        }
        let found = (made.vao, made.count);
        self.meshes.insert(key, made);
        Some(found)
    }

    /// Draws the edges of a surface over it. The program in use is another one afterwards.
    pub fn draw(
        &mut self,
        gl: &glow::Context,
        draw: &FieldDraw<'_>,
        vp: &[f32; 16],
        density: f32,
    ) -> Option<()> {
        let (vao, count) = self.mesh(gl, draw)?;
        let Program { handle, at } = self.program.get_or(|| {
            let fragment = concat!(
                include_str!("../scene3d/clip.glsl"),
                include_str!("edges.frag")
            );
            let sources = [include_str!("edges.vert"), fragment];
            Program::new(gl, "edges", sources, &["a_pos", "a_corner"])
        })?;
        unsafe {
            gl.use_program(Some(*handle));
            gl.uniform_matrix_4_f32_slice(at.vp.as_ref(), false, vp);
            gl.uniform_matrix_4_f32_slice(at.model.as_ref(), false, &draw.mesh.transform);
            gl.uniform_1_f32(at.density.as_ref(), density);
            let rgb = |v: [u8; 3]| v.map(|f| f32::from(f) / 255.);
            let (ink, accent) = draw
                .outlines
                .map_or(([-1.; 3], [0.; 3]), |o| (rgb(o.ink), rgb(o.accent)));
            gl.uniform_3_f32_slice(at.ink.as_ref(), &ink);
            gl.uniform_3_f32_slice(at.accent.as_ref(), &accent);
            let planes = Clip::equations(draw.clip);
            gl.uniform_4_f32_slice(at.clip.as_ref(), planes.as_flattened());
            draw.set_depth(gl);
            gl.bind_vertex_array(Some(vao));
            gl.draw_arrays(glow::TRIANGLES, 0, count);
            gl.depth_func(glow::LEQUAL);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::MeshId;

    #[test]
    fn an_edge_of_one_triangle_alone_is_told_from_a_shared_one() {
        let points = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
        let identity = ecad_field::Transform::IDENTITY.matrix().map(|v| v as f32);
        let square = CpuMesh::plain(
            MeshId::default(),
            "m",
            &points,
            &[0, 1, 2, 2, 3, 0],
            identity,
        );
        let list = vertices(&square, None);
        let of: Vec<_> = list.as_chunks::<4>().0.iter().map(|v| v[3] as u8).collect();
        // The diagonal from 0 to 2 is opposite to the second corner of both.
        let outer = 4 * (1 | 4);
        assert_eq!(
            of,
            [outer, outer + 1, outer + 2, outer, outer + 1, outer + 2]
        );
        assert_eq!(list[4..7], [1.0, 0.0, 0.0]);
    }
}
