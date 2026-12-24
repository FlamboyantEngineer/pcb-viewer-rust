//! Drawing samples on surfaces with OpenGL. Buffers of samples are apart from those of the scene:
//! another frame uploads its values only, and another scale nothing.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use ecad_field::{ColorScale, Grid2, Interpolation, Palette, Samples, Validity};
use egui_glow::glow::{self, HasContext as _};

use super::Inspect;
use super::edges::EdgeGpu;
use super::kept::{Kept, ROOM, Source};
use super::layer::SurfaceSamples;
use crate::glsl::ContextId;
use crate::scene3d::{BufferKey, Clip, CpuMesh, Orphan, Uploads, abandon};

/// One surface to draw.
pub(crate) struct FieldDraw<'a> {
    pub mesh: &'a CpuMesh,
    pub samples: &'a SurfaceSamples,
    pub scale: &'a ColorScale,
    /// How far it is pulled toward the eye, as factor and units of `glPolygonOffset`, for
    /// triangles that are not those of the surface they lie on.
    pub lift: (f32, f32),
    /// Whether nothing drawn so far can be before it, so that it is not to be compared.
    pub first: bool,
    /// What takes parts of it away.
    pub clip: Option<&'a Clip>,
    pub inspect: Inspect,
}

/// Vertices of a mesh with their buffers.
pub(super) struct Surface {
    _vertices: Weak<[f32]>,
    _indices: Weak<[u32]>,
    pub vao: glow::VertexArray,
    pub buffers: Vec<glow::Buffer>,
    pub count: i32,
    /// Bytes uploaded.
    pub size: usize,
}

/// The names of the uniforms, in the order of their locations.
const UNIFORMS: [&str; 19] = [
    "u_vp",
    "u_model",
    "u_grid",
    "u_row",
    "u_size",
    "u_reach",
    "u_values",
    "u_palette",
    "u_log",
    "u_wrap",
    "u_offset",
    "u_gain",
    "u_low",
    "u_high",
    "u_isoline_gain",
    "u_opacity",
    "u_density",
    "u_clip",
    "u_only_gaps",
];

/// The GL objects of one view's fields.
#[derive(Default)]
pub(crate) struct FieldGpu {
    context: Option<ContextId>,
    program: Option<glow::Program>,
    uniforms: HashMap<&'static str, glow::UniformLocation>,
    /// The shaders do not build here.
    pub failed: bool,
    /// Grids larger than a texture may be on this machine, or that the driver refused.
    pub refused: usize,
    pub uploaded: Uploads,
    /// Meshes as they are, for a view that has not uploaded them itself.
    shared: HashMap<BufferKey, Surface>,
    /// Meshes with three vertices of their own for each triangle.
    apart: HashMap<BufferKey, Surface>,
    values: Kept<ValueKey, glow::Buffer, Numbers>,
    /// `None` for a grid that was refused.
    grids: Kept<ValueKey, Option<glow::Texture>, Numbers>,
    palettes: HashMap<Palette, glow::Texture>,
    edges: EdgeGpu,
}

// SAFETY: as for the scene's buffers: raw GL handles, touched only on the thread of their context.
unsafe impl Send for FieldGpu {}

impl Drop for FieldGpu {
    fn drop(&mut self) {
        let Some(context) = self.context.take() else {
            return;
        };
        let surfaces = self.shared.drain().chain(self.apart.drain());
        let mut left: Vec<Orphan> = surfaces.flat_map(|(_, s)| s.orphans()).collect();
        left.extend(self.values.drain().map(Orphan::Buffer));
        let textures = self.grids.drain().flatten();
        let textures = textures.chain(self.palettes.drain().map(|(_, t)| t));
        left.extend(textures.map(Orphan::Texture));
        left.extend(self.program.take().map(Orphan::Program));
        left.extend(self.edges.take());
        abandon(&context, left);
    }
}

impl FieldDraw<'_> {
    /// Sets how it is compared with what is there, and how far it is pulled toward the eye.
    pub fn set_depth(&self, gl: &glow::Context) {
        unsafe {
            gl.depth_func(if self.first {
                glow::ALWAYS
            } else {
                glow::LEQUAL
            });
            if self.lift == (0.0, 0.0) {
                gl.disable(glow::POLYGON_OFFSET_FILL);
            } else {
                gl.enable(glow::POLYGON_OFFSET_FILL);
                gl.polygon_offset(self.lift.0, self.lift.1);
            }
        }
    }
}

impl Surface {
    pub fn orphans(self) -> impl Iterator<Item = Orphan> {
        let buffers = self.buffers.into_iter().map(Orphan::Buffer);
        std::iter::once(Orphan::Array(self.vao)).chain(buffers)
    }

    /// Uploads positions, three numbers at the start of every `stride` bytes.
    pub fn new(
        gl: &glow::Context,
        mesh: &CpuMesh,
        vertices: &[f32],
        stride: i32,
        indices: Option<&[u32]>,
        count: usize,
    ) -> Option<Self> {
        unsafe {
            let vao = gl.create_vertex_array().ok()?;
            let mut buffers = Vec::new();
            let lists = [
                Some((glow::ARRAY_BUFFER, bytemuck::cast_slice(vertices))),
                indices.map(|i| (glow::ELEMENT_ARRAY_BUFFER, bytemuck::cast_slice(i))),
            ];
            gl.bind_vertex_array(Some(vao));
            for (target, bytes) in lists.into_iter().flatten() {
                let Ok(buffer) = gl.create_buffer() else {
                    gl.delete_vertex_array(vao);
                    for b in buffers {
                        gl.delete_buffer(b);
                    }
                    return None;
                };
                gl.bind_buffer(target, Some(buffer));
                gl.buffer_data_u8_slice(target, bytes, glow::STATIC_DRAW);
                buffers.push(buffer);
            }
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.bind_vertex_array(None);
            Some(Self {
                _vertices: Arc::downgrade(&mesh.vertices),
                _indices: Arc::downgrade(&mesh.indices),
                vao,
                buffers,
                count: count as i32,
                size: size_of_val(vertices) + indices.map_or(0, size_of_val),
            })
        }
    }

    pub fn free(self, gl: &glow::Context) {
        unsafe {
            gl.delete_vertex_array(self.vao);
            for b in self.buffers {
                gl.delete_buffer(b);
            }
        }
    }
}

/// A value as the shader takes it: the number, then a flag for each reason to have none.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct Packed {
    value: f32,
    none: [u8; 4],
}

fn packed(samples: &Samples, i: usize) -> Packed {
    let reading = samples.get(i);
    let flag = |v: Validity| u8::from(reading.validity() == v) * 255;
    Packed {
        value: reading.value().unwrap_or(0.0),
        none: [
            flag(Validity::Masked),
            flag(Validity::Missing),
            flag(Validity::NotFinite),
            0,
        ],
    }
}

/// The values of a draw in the order of its vertices.
fn vertex_values(samples: &SurfaceSamples, triangles: usize) -> Vec<Packed> {
    let threefold = |s: &Samples, of: &dyn Fn(usize) -> usize| {
        (0..triangles).flat_map(|t| [packed(s, of(t)); 3]).collect()
    };
    match samples {
        SurfaceSamples::Vertices(s) => (0..s.len()).map(|i| packed(s, i)).collect(),
        SurfaceSamples::Triangles(s) => threefold(s, &|t| t),
        SurfaceSamples::Cells {
            values,
            of_triangle,
        } => threefold(values, &|t| {
            of_triangle.get(t).map_or(usize::MAX, |c| *c as usize)
        }),
        SurfaceSamples::Grid { .. } => Vec::new(),
    }
}

/// What an upload of values depends on: the samples, and how they are laid out for the shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ValueKey {
    /// One value per vertex, for every mesh with that many.
    Vertices(u64),
    /// Three for each triangle of a mesh.
    Triangles(u64, BufferKey),
    /// The same through a map from triangles to cells, by its address. The [`Numbers`] hold that
    /// address for as long as this key is looked for.
    Cells(u64, BufferKey, usize),
    /// Texels in rows of this length. Where the grid lies is not part of them.
    Grid(u64, [usize; 2]),
}

impl ValueKey {
    fn of(draw: &FieldDraw<'_>) -> Self {
        let version = draw.samples.samples().version();
        let mesh = || BufferKey::of(draw.mesh);
        match draw.samples {
            SurfaceSamples::Vertices(_) => Self::Vertices(version),
            SurfaceSamples::Triangles(_) => Self::Triangles(version, mesh()),
            SurfaceSamples::Cells { of_triangle, .. } => {
                let map = Arc::as_ptr(of_triangle).cast::<u32>().addr();
                Self::Cells(version, mesh(), map)
            }
            SurfaceSamples::Grid { grid, .. } => Self::Grid(version, grid.size()),
        }
    }
}

/// What an upload was made of.
struct Numbers {
    values: Weak<[f32]>,
    /// Also keeps the address of the map in a [`ValueKey`] from being given to another one.
    map: Option<Weak<[u32]>>,
}

impl Numbers {
    fn of(samples: &SurfaceSamples) -> Self {
        let map = match samples {
            SurfaceSamples::Cells { of_triangle, .. } => Some(Arc::downgrade(of_triangle)),
            SurfaceSamples::Vertices(_)
            | SurfaceSamples::Triangles(_)
            | SurfaceSamples::Grid { .. } => None,
        };
        Self {
            values: Arc::downgrade(samples.samples().values()),
            map,
        }
    }
}

impl Source for Numbers {
    fn is_held(&self) -> bool {
        self.values.is_held() && self.map.as_ref().is_none_or(Source::is_held)
    }
}

impl FieldGpu {
    fn adopt(&mut self, context: ContextId) {
        if self.context.as_ref() != Some(&context) {
            *self = Self::default();
            self.context = Some(context);
        }
    }

    /// Bytes of its own vertices, values and textures.
    pub fn size(&self) -> usize {
        let surfaces = self.shared.values().chain(self.apart.values());
        surfaces.map(|s| s.size).sum::<usize>()
            + self.values.size()
            + self.grids.size()
            + self.palettes.len() * 1024
            + self.edges.size()
    }

    fn program(&mut self, gl: &glow::Context) -> Option<glow::Program> {
        if self.program.is_none() && !self.failed {
            self.program = crate::glsl::compile(
                gl,
                "field",
                include_str!("field.vert"),
                concat!(
                    include_str!("../scene3d/clip.glsl"),
                    include_str!("colors.glsl"),
                    include_str!("field.frag")
                ),
                &["a_pos", "a_normal", "a_value", "a_none"],
            );
            self.failed = self.program.is_none();
            if let Some(program) = self.program {
                let at = |name| unsafe { gl.get_uniform_location(program, name) };
                self.uniforms = UNIFORMS.iter().filter_map(|n| Some((*n, at(n)?))).collect();
            }
        }
        self.program
    }

    /// Frees the meshes that this frame does not draw, and values that are not kept.
    fn sweep(&mut self, gl: &glow::Context, draws: &[FieldDraw<'_>]) {
        let meshes: std::collections::HashSet<_> =
            draws.iter().map(|d| BufferKey::of(d.mesh)).collect();
        for store in [&mut self.shared, &mut self.apart] {
            for (_, surface) in store.extract_if(|key, _| !meshes.contains(key)) {
                surface.free(gl);
            }
        }
        self.edges.sweep(gl, draws);
        let values: std::collections::HashSet<_> = draws.iter().map(ValueKey::of).collect();
        for unused in self.values.turn(&values, ROOM) {
            unsafe { gl.delete_buffer(unused) };
        }
        for unused in self.grids.turn(&values, ROOM).into_iter().flatten() {
            unsafe { gl.delete_texture(unused) };
        }
        let refused = values
            .iter()
            .filter(|key| matches!(self.grids.get(key), Some(None)));
        self.refused = refused.count();
    }

    fn palette(&mut self, gl: &glow::Context, palette: Palette) -> Option<glow::Texture> {
        if let Some(t) = self.palettes.get(&palette) {
            return Some(*t);
        }
        let texels = palette.table();
        let bytes = Some(texels.as_flattened());
        let format = (glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE);
        let t = texture(gl, [256, 1], format, bytes)?;
        self.palettes.insert(palette, t);
        Some(t)
    }

    fn grid(
        &mut self,
        gl: &glow::Context,
        draw: &FieldDraw<'_>,
        grid: &Grid2,
    ) -> Option<glow::Texture> {
        let key = ValueKey::of(draw);
        if let Some(t) = self.grids.get(&key) {
            return *t;
        }
        let largest = unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) }.max(0) as usize;
        let t = if grid.size().iter().all(|n| *n <= largest) {
            let texels: Vec<[f32; 2]> = grid
                .samples()
                .iter()
                .map(|r| {
                    let v = r.value().unwrap_or(0.0);
                    [v, f32::from(r.validity() as u8)]
                })
                .collect();
            self.uploaded.values += size_of_val(texels.as_slice()) as u64;
            let bytes = Some(bytemuck::cast_slice(&texels));
            let format = (glow::RG32F, glow::RG, glow::FLOAT);
            texture(gl, grid.size().map(|n| n as i32), format, bytes)
        } else {
            None
        };
        if t.is_none() {
            log::warn!("a grid of {:?} samples is not drawn", grid.size());
            self.refused += 1;
        }
        let size = t.map_or(0, |_| size_of_val(&**grid.samples().values()) * 2);
        self.grids.insert(key, t, size, Numbers::of(draw.samples));
        t
    }

    fn values(&mut self, gl: &glow::Context, draw: &FieldDraw<'_>) -> Option<glow::Buffer> {
        let key = ValueKey::of(draw);
        if let Some(v) = self.values.get(&key) {
            return Some(*v);
        }
        let list = vertex_values(draw.samples, draw.mesh.indices.len() / 3);
        let buffer = unsafe {
            let buffer = gl.create_buffer().ok()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            let bytes: &[u8] = bytemuck::cast_slice(&list);
            self.uploaded.values += bytes.len() as u64;
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            buffer
        };
        let size = size_of_val(list.as_slice());
        self.values
            .insert(key, buffer, size, Numbers::of(draw.samples));
        Some(buffer)
    }

    fn surface(
        &mut self,
        gl: &glow::Context,
        mesh: &CpuMesh,
        apart: bool,
    ) -> Option<(glow::VertexArray, i32)> {
        let key = BufferKey::of(mesh);
        let store = if apart {
            &mut self.apart
        } else {
            &mut self.shared
        };
        if let Some(s) = store.get(&key) {
            return Some((s.vao, s.count));
        }
        let count = mesh.indices.len();
        let made = if apart {
            let vertices = mesh.vertices.as_chunks::<6>().0;
            let corner = |i: &u32| {
                let v = vertices.get(*i as usize).copied().unwrap_or_default();
                [v[0], v[1], v[2]]
            };
            let corners: Vec<f32> = mesh.indices.iter().flat_map(corner).collect();
            self.uploaded.geometry += size_of_val(corners.as_slice()) as u64;
            Surface::new(gl, mesh, &corners, 12, None, count)?
        } else {
            let bytes = size_of_val(&*mesh.vertices) + size_of_val(&*mesh.indices);
            self.uploaded.geometry += bytes as u64;
            Surface::new(gl, mesh, &mesh.vertices, 24, Some(&mesh.indices), count)?
        };
        let found = (made.vao, made.count);
        store.insert(key, made);
        Some(found)
    }

    /// Draws in order, over what is there. A depth test compares with `LEQUAL`. `resident` gives the
    /// vertex array of a mesh that is already on the GPU, with positions at location 0.
    pub fn paint(
        &mut self,
        gl: &Arc<glow::Context>,
        draws: &[FieldDraw<'_>],
        vp: &[f32; 16],
        density: f32,
        resident: impl Fn(&CpuMesh) -> Option<(glow::VertexArray, i32)>,
    ) {
        self.adopt(ContextId::of(gl));
        self.sweep(gl, draws);
        if draws.is_empty() {
            return;
        }
        let Some(program) = self.program(gl) else {
            return;
        };
        unsafe {
            gl.use_program(Some(program));
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.disable(glow::CULL_FACE);
            gl.uniform_matrix_4_f32_slice(self.uniforms.get("u_vp"), false, vp);
            gl.uniform_1_i32(self.uniforms.get("u_values"), 0);
            gl.uniform_1_i32(self.uniforms.get("u_palette"), 1);
            gl.uniform_1_f32(self.uniforms.get("u_density"), density);
        }
        for draw in draws {
            self.draw(gl, draw, &resident);
            if draw.inspect.edges {
                self.edges.draw(gl, draw, vp, density);
                unsafe { gl.use_program(Some(program)) };
            }
        }
        unsafe {
            gl.disable(glow::POLYGON_OFFSET_FILL);
            gl.bind_vertex_array(None);
            for unit in [glow::TEXTURE1, glow::TEXTURE0] {
                gl.active_texture(unit);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
        }
    }

    /// Draws one surface. What the driver refuses is left out.
    fn draw(
        &mut self,
        gl: &glow::Context,
        draw: &FieldDraw<'_>,
        resident: &impl Fn(&CpuMesh) -> Option<(glow::VertexArray, i32)>,
    ) -> Option<()> {
        let palette = self.palette(gl, draw.scale.palette())?;
        let apart = matches!(
            draw.samples,
            SurfaceSamples::Triangles(_) | SurfaceSamples::Cells { .. }
        );
        let there = if apart { None } else { resident(draw.mesh) };
        let (vao, count) = match there {
            Some(found) => found,
            None => self.surface(gl, draw.mesh, apart)?,
        };
        let mut mode = 0;
        let mut values = None;
        if let SurfaceSamples::Grid { grid, reach } = draw.samples {
            let texture = self.grid(gl, draw, grid)?;
            mode = match grid.interpolation {
                Interpolation::Nearest => 1,
                Interpolation::Linear => 2,
            };
            let rows = grid.rows().map(|r| r.map(|v| v as f32));
            let [w, h] = grid.size().map(|n| n as i32);
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.uniform_4_f32_slice(self.uniforms.get("u_row"), rows.as_flattened());
                gl.uniform_2_i32(self.uniforms.get("u_size"), w, h);
                gl.uniform_1_f32(self.uniforms.get("u_reach"), *reach as f32);
            }
        } else {
            values = Some(self.values(gl, draw)?);
        }
        let u = |name: &str| self.uniforms.get(name);
        let c = draw.scale.coefficients();
        unsafe {
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(palette));
            gl.uniform_matrix_4_f32_slice(u("u_model"), false, &draw.mesh.transform);
            gl.uniform_1_i32(u("u_grid"), mode);
            gl.uniform_1_i32(u("u_only_gaps"), i32::from(draw.inspect.only_gaps));
            gl.uniform_1_i32(u("u_log"), i32::from(c.log));
            gl.uniform_1_i32(u("u_wrap"), i32::from(c.wrap));
            for (name, v) in [
                ("u_offset", c.offset),
                ("u_gain", c.gain),
                ("u_low", c.low),
                ("u_high", c.high),
                ("u_isoline_gain", c.isoline_gain),
                ("u_opacity", draw.scale.opacity()),
            ] {
                gl.uniform_1_f32(u(name), v);
            }
            let planes = Clip::equations(draw.clip);
            gl.uniform_4_f32_slice(u("u_clip"), planes.as_flattened());
            draw.set_depth(gl);
            gl.bind_vertex_array(Some(vao));
            if let Some(values) = values {
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(values));
                // The scene has its normals at location 1.
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, 8, 0);
                gl.enable_vertex_attrib_array(3);
                gl.vertex_attrib_pointer_f32(3, 3, glow::UNSIGNED_BYTE, true, 8, 4);
            }
            if apart {
                gl.draw_arrays(glow::TRIANGLES, 0, count);
            } else {
                gl.draw_elements(glow::TRIANGLES, count, glow::UNSIGNED_INT, 0);
            }
            gl.disable_vertex_attrib_array(2);
            gl.disable_vertex_attrib_array(3);
            gl.depth_func(glow::LEQUAL);
        }
        Some(())
    }
}

/// Made-up objects, for a test of what is left when a view is dropped.
#[cfg(all(test, not(target_arch = "wasm32")))]
impl FieldGpu {
    /// How many [`Self::pretend`] makes.
    pub const PRETENDED: usize = 8;

    /// One object of each kind, under the same number.
    pub fn pretend(context: &ContextId, id: std::num::NonZeroU32) -> Self {
        let surface = || Surface {
            _vertices: Weak::<[f32; 0]>::new(),
            _indices: Weak::<[u32; 0]>::new(),
            vao: glow::NativeVertexArray(id),
            buffers: vec![glow::NativeBuffer(id)],
            count: 0,
            size: 0,
        };
        let key = BufferKey::of(&CpuMesh::plain(
            crate::MeshId::default(),
            "",
            &[],
            &[],
            [0.0; 16],
        ));
        let mut made = Self::default();
        made.context = Some(context.clone());
        made.program = Some(glow::NativeProgram(id));
        made.shared.insert(key, surface());
        made.apart.insert(key, surface());
        let numbers = || Numbers {
            values: Weak::<[f32; 0]>::new(),
            map: None,
        };
        let buffer = glow::NativeBuffer(id);
        made.values
            .insert(ValueKey::Vertices(1), buffer, 0, numbers());
        let texture = Some(glow::NativeTexture(id));
        made.grids
            .insert(ValueKey::Grid(1, [1, 1]), texture, 0, numbers());
        // A grid that the driver refused has no texture.
        made.grids
            .insert(ValueKey::Grid(2, [1, 1]), None, 0, numbers());
        let palette = glow::NativeTexture(id);
        made.palettes.insert(Palette::Viridis, palette);
        made
    }
}

/// A texture whose texels are read as they are. `None` when the driver refuses it.
pub(crate) fn texture(
    gl: &glow::Context,
    [width, height]: [i32; 2],
    (internal, format, kind): (u32, u32, u32),
    bytes: Option<&[u8]>,
) -> Option<glow::Texture> {
    unsafe {
        let t = gl.create_texture().ok()?;
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        for (name, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, name, value as i32);
        }
        // egui leaves its own row alignment and size behind.
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
        while gl.get_error() != glow::NO_ERROR {}
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            internal as i32,
            width,
            height,
            0,
            format,
            kind,
            glow::PixelUnpackData::Slice(bytes),
        );
        if gl.get_error() != glow::NO_ERROR {
            gl.delete_texture(t);
            return None;
        }
        Some(t)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles.
    fn mesh() -> CpuMesh {
        let corners = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]];
        let id = crate::MeshId::default();
        CpuMesh::plain(id, "", &corners, &[0, 1, 2, 0, 2, 3], [0.0; 16])
    }

    fn cells(values: &Samples, of_triangle: &Arc<[u32]>) -> SurfaceSamples {
        SurfaceSamples::Cells {
            values: values.clone(),
            of_triangle: Arc::clone(of_triangle),
        }
    }

    fn grid(values: &Samples, size: [usize; 2], x: f64) -> SurfaceSamples {
        let step = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let grid = Grid2::new(size, [x, 0.0, 0.0], step, values.clone()).unwrap();
        SurfaceSamples::Grid {
            grid: Arc::new(grid),
            reach: 0.1,
        }
    }

    /// The same upload may serve both only when every vertex or texel of it is the same.
    fn shares(a: &SurfaceSamples, b: &SurfaceSamples) -> bool {
        let mesh = mesh();
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        let [a, b] = [a, b].map(|samples| {
            ValueKey::of(&FieldDraw {
                mesh: &mesh,
                samples,
                scale: &scale,
                lift: (0.0, 0.0),
                first: false,
                clip: None,
                inspect: Inspect::default(),
            })
        });
        a == b
    }

    #[test]
    fn an_upload_is_for_one_way_to_give_the_samples() {
        let two = Samples::new(vec![10.0, 20.0]);
        let (straight, crossed): (Arc<[u32]>, Arc<[u32]>) = ([0, 1].into(), [1, 0].into());
        let (a, b) = (cells(&two, &straight), cells(&two, &crossed));
        let triangles = SurfaceSamples::Triangles(two);
        assert!(!shares(&a, &b), "cells of other triangles");
        assert!(!shares(&a, &triangles) && !shares(&b, &triangles));
        let first = |s| vertex_values(s, 2).first().map(|v| v.value);
        assert_eq!(
            [&a, &b, &triangles].map(first),
            [10.0, 20.0, 10.0].map(Some)
        );
        assert!(shares(&a, &a.clone()), "the same cells again");

        let six = Samples::new(vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        let wide = grid(&six, [3, 2], 0.0);
        assert!(
            !shares(&wide, &grid(&six, [2, 3], 0.0)),
            "rows of other lengths"
        );
        assert!(
            shares(&wide, &grid(&six, [3, 2], 7.0)),
            "only its place differs"
        );
        assert!(!shares(&wide, &SurfaceSamples::Vertices(six)));
    }

    #[test]
    fn a_map_that_is_gone_leaves_its_address_to_the_upload() {
        let map: Arc<[u32]> = vec![0; 1000].into();
        let address = Arc::as_ptr(&map).cast::<u32>().addr();
        let kept = Arc::downgrade(&map);
        drop(map);
        let next: Vec<Arc<[u32]>> = (0..64).map(|_| vec![1; 1000].into()).collect();
        let taken = |m: &Arc<[u32]>| Arc::as_ptr(m).cast::<u32>().addr() == address;
        assert!(!next.iter().any(taken));
        assert_eq!(kept.strong_count(), 0);
    }
}
