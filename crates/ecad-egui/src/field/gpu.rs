//! Drawing samples on surfaces with OpenGL. Buffers of samples are apart from those of the scene:
//! another frame uploads its values only, and another scale nothing.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use ecad_field::cycle::Amplitudes;
use ecad_field::geometry::{cross, dot};
use ecad_field::{ColorScale, Cycle, Grid2, Interpolation, Palette, Samples, Stamp, Validity};
use egui_glow::glow::{self, HasContext as _};

use super::Inspect;
use super::SurfaceSamples;
use super::edges::EdgeGpu;
use super::kept::{Kept, ROOM, Source};
use super::pick::Bound;
use crate::glsl::{ContextId, Once, Program, Uniforms, filled, uniforms};
use crate::scene3d::{
    BufferKey, Clip, CpuMesh, Orphan, Scene3dData, Uploads, abandon, out_of_view,
};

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
pub(crate) struct Surface {
    // Held so the allocations, and with them the addresses in a [`BufferKey`], stay unique while the GL
    // objects exist.
    pub _vertices: Weak<[f32]>,
    pub _indices: Weak<[u32]>,
    pub vao: glow::VertexArray,
    /// That of the vertices, then that of the triangles if they have one.
    pub buffers: Vec<glow::Buffer>,
    pub count: i32,
    /// Bytes uploaded.
    pub size: usize,
}

uniforms!(FieldUniforms {
    vp,
    model,
    grid,
    row,
    size,
    reach,
    values,
    palette,
    isoline_gain,
    opacity,
    density,
    clip,
    only_gaps,
    form,
    turn,
});

uniforms!(
    /// The numbers of a [`ColorScale`] that colors.glsl takes, in every program that includes it.
    ScaleUniforms {
        log,
        wrap,
        offset,
        gain,
        low,
        high
    }
);

/// The places of a program's own uniforms and of those of colors.glsl.
pub(crate) struct Coloured<U> {
    pub own: U,
    pub scale: ScaleUniforms,
}

impl<U: Uniforms> Uniforms for Coloured<U> {
    fn of(at: &dyn Fn(&str) -> Option<glow::UniformLocation>) -> Self {
        Self {
            own: U::of(at),
            scale: ScaleUniforms::of(at),
        }
    }
}

impl ScaleUniforms {
    /// Gives a scale to the program in use.
    pub fn set(&self, gl: &glow::Context, scale: &ColorScale) {
        let c = scale.coefficients();
        unsafe {
            gl.uniform_1_i32(self.log.as_ref(), i32::from(c.log));
            gl.uniform_1_i32(self.wrap.as_ref(), i32::from(c.wrap));
            gl.uniform_1_f32(self.offset.as_ref(), c.offset);
            gl.uniform_1_f32(self.gain.as_ref(), c.gain);
            gl.uniform_1_f32(self.low.as_ref(), c.low);
            gl.uniform_1_f32(self.high.as_ref(), c.high);
        }
    }
}

/// The palettes that a painter has used, as textures.
#[derive(Default)]
pub(crate) struct Palettes(HashMap<Palette, glow::Texture>);

impl Palettes {
    /// `None` when the driver refuses it. A new one is bound to the first unit.
    pub fn get(&mut self, gl: &glow::Context, palette: Palette) -> Option<glow::Texture> {
        if let Some(t) = self.0.get(&palette) {
            return Some(*t);
        }
        let format = (glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE);
        let t = texture(gl, [256, 1], format, Some(palette.table().as_flattened()))?;
        self.0.insert(palette, t);
        Some(t)
    }

    /// Bytes on the GPU.
    pub fn size(&self) -> usize {
        self.0.len() * 1024
    }

    /// Gives up its objects, for a view that is gone.
    pub fn take(&mut self) -> impl Iterator<Item = Orphan> + '_ {
        self.0.drain().map(|(_, t)| Orphan::Texture(t))
    }
}

/// The GL objects of one view's fields.
#[derive(Default)]
pub(crate) struct FieldGpu {
    context: Option<ContextId>,
    program: Once<Program<Coloured<FieldUniforms>>>,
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
    palettes: Palettes,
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
        left.extend(self.grids.drain().flatten().map(Orphan::Texture));
        left.extend(self.palettes.take());
        left.extend(self.program.take().map(|p| Orphan::Program(p.handle)));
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
                let Some(buffer) = filled(gl, target, bytes) else {
                    gl.delete_vertex_array(vao);
                    for b in buffers {
                        gl.delete_buffer(b);
                    }
                    return None;
                };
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

/// How the numbers of samples are given to the shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// As they are.
    Plain,
    /// As the two parts of a number that swings.
    Number,
    /// As the two parts of a vector whose length counts.
    Length,
}

impl Form {
    fn of(samples: &Samples) -> Self {
        match samples.cycle().map(|(cycle, _)| cycle.amplitudes()) {
            None => Self::Plain,
            Some(Amplitudes::Number(_)) => Self::Number,
            Some(Amplitudes::Length(_)) => Self::Length,
        }
    }

    /// Numbers in each part.
    fn width(self) -> usize {
        match self {
            Self::Plain | Self::Number => 1,
            Self::Length => 3,
        }
    }

    fn parts(self) -> usize {
        match self {
            Self::Plain => 1,
            Self::Number | Self::Length => 2,
        }
    }

    /// What a texel holds, and texels for each sample.
    fn texel(self) -> ((u32, u32, u32), usize) {
        match self {
            Self::Plain => ((glow::RG32F, glow::RG, glow::FLOAT), 1),
            Self::Number => ((glow::RGBA32F, glow::RGBA, glow::FLOAT), 1),
            Self::Length => ((glow::RGBA32F, glow::RGBA, glow::FLOAT), 2),
        }
    }
}

/// The two parts of a sample and why it has no value. Plain numbers have a first part only.
fn parts(samples: &Samples, i: usize) -> ([[f32; 3]; 2], Validity) {
    let Some((cycle, _)) = samples.cycle() else {
        let reading = samples.get(i);
        let value = reading.value().unwrap_or(0.0);
        return ([[value, 0.0, 0.0], [0.0; 3]], reading.validity());
    };
    let found = match cycle.amplitudes() {
        Amplitudes::Number(list) => list.get(i).map(|n| n.map(|v| [v, 0.0, 0.0])),
        Amplitudes::Length(list) => list.get(i).copied(),
    };
    (found.unwrap_or_default(), cycle.validity(i))
}

/// The samples of a draw in the order of its vertices, as 32 bits each: the parts, then a byte for
/// each reason to have no value.
fn vertex_values(samples: &SurfaceSamples) -> Vec<u32> {
    let list = samples.samples();
    let form = Form::of(list);
    let mut out = Vec::new();
    let mut put = |i: usize, times: usize| {
        let (parts, validity) = parts(list, i);
        let flag = |v: Validity| u8::from(validity == v) * 255;
        let none = [
            flag(Validity::Masked),
            flag(Validity::Missing),
            flag(Validity::NotFinite),
            0,
        ];
        for _ in 0..times {
            for part in parts.iter().take(form.parts()) {
                out.extend(part.iter().take(form.width()).map(|v| v.to_bits()));
            }
            out.push(u32::from_ne_bytes(none));
        }
    };
    match samples {
        SurfaceSamples::Vertices(s) => (0..s.len()).for_each(|i| put(i, 1)),
        SurfaceSamples::Triangles(s) => (0..s.len()).for_each(|t| put(t, 3)),
        SurfaceSamples::Cells { of_triangle, .. } => {
            of_triangle.iter().for_each(|cell| put(*cell as usize, 3));
        }
        SurfaceSamples::Grid { .. } => {}
    }
    out
}

/// The samples of a grid as texels, row by row. Of a length the second parts come after all rows of
/// the first ones.
fn texels(samples: &Samples) -> Vec<f32> {
    let all = || (0..samples.len()).map(|i| parts(samples, i));
    let why = |v: Validity| f32::from(v as u8);
    match Form::of(samples) {
        Form::Plain => all().flat_map(|([a, _], v)| [a[0], why(v)]).collect(),
        Form::Number => all()
            .flat_map(|([a, b], v)| [a[0], why(v), b[0], 0.0])
            .collect(),
        Form::Length => {
            let first = all().flat_map(|([a, _], v)| [a[0], why(v), a[1], a[2]]);
            let second = all().flat_map(|([_, b], _)| [b[0], 0.0, b[1], b[2]]);
            first.chain(second).collect()
        }
    }
}

/// What an upload of values depends on: what the samples are stored as, by its [`Stamp`], and how it is
/// laid out for the shader. All moments of a cycle share one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ValueKey {
    /// One value per vertex, for every mesh with that many.
    Vertices(u64),
    /// Three for each triangle, for every mesh with that many.
    Triangles(u64),
    /// The same through a map from triangles to cells, by its address. The [`Numbers`] hold that
    /// address for as long as this key is looked for.
    Cells(u64, usize),
    /// Texels in rows of this length. Where the grid lies is not part of them.
    Grid(u64, [usize; 2]),
}

impl ValueKey {
    fn of(draw: &FieldDraw<'_>) -> Self {
        let stored = draw.samples.samples().stamp().number();
        match draw.samples {
            SurfaceSamples::Vertices(_) => Self::Vertices(stored),
            SurfaceSamples::Triangles(_) => Self::Triangles(stored),
            SurfaceSamples::Cells { of_triangle, .. } => {
                let map = Arc::as_ptr(of_triangle).cast::<u32>().addr();
                Self::Cells(stored, map)
            }
            SurfaceSamples::Grid { grid, .. } => Self::Grid(stored, grid.size()),
        }
    }
}

/// What an upload was made of.
struct Numbers {
    stored: Weak<Stamp>,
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
            stored: Arc::downgrade(samples.samples().stamp()),
            map,
        }
    }
}

impl Source for Numbers {
    fn is_held(&self) -> bool {
        self.stored.is_held() && self.map.as_ref().is_none_or(Source::is_held)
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
            + self.palettes.size()
            + self.edges.size()
    }

    /// Whether something of a field cannot be drawn on this machine.
    pub fn is_unavailable(&self) -> bool {
        self.program.is_refused() || self.refused > 0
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
        let (format, each) = Form::of(grid.samples()).texel();
        let [width, height] = grid.size();
        let size = [width, height * each];
        let mut bytes = 0;
        let t = if size.iter().all(|n| *n <= largest) {
            let texels = texels(grid.samples());
            bytes = size_of_val(texels.as_slice());
            self.uploaded.values += bytes as u64;
            let list = Some(bytemuck::cast_slice(&texels));
            texture(gl, size.map(|n| n as i32), format, list)
        } else {
            None
        };
        if t.is_none() {
            log::warn!("a grid of {:?} samples is not drawn", grid.size());
            self.refused += 1;
        }
        let held = t.map_or(0, |_| bytes);
        self.grids.insert(key, t, held, Numbers::of(draw.samples));
        t
    }

    fn values(&mut self, gl: &glow::Context, draw: &FieldDraw<'_>) -> Option<glow::Buffer> {
        let key = ValueKey::of(draw);
        if let Some(v) = self.values.get(&key) {
            return Some(*v);
        }
        let list = vertex_values(draw.samples);
        let bytes: &[u8] = bytemuck::cast_slice(&list);
        let buffer = filled(gl, glow::ARRAY_BUFFER, bytes)?;
        self.uploaded.values += bytes.len() as u64;
        self.values
            .insert(key, buffer, bytes.len(), Numbers::of(draw.samples));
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

    /// Draws in order, over what is there. A depth test compares with `LEQUAL`; in a `flat` view there
    /// is none, and the order decides. `resident` gives the vertex array of a mesh that is already on
    /// the GPU, with positions at location 0.
    pub fn paint(
        &mut self,
        gl: &Arc<glow::Context>,
        draws: &[FieldDraw<'_>],
        vp: &[f32; 16],
        density: f32,
        flat: bool,
        resident: impl Fn(&CpuMesh) -> Option<(glow::VertexArray, i32)>,
    ) {
        if self.context.is_none() && draws.is_empty() {
            return;
        }
        self.adopt(ContextId::of(gl));
        self.sweep(gl, draws);
        if draws.is_empty() {
            return;
        }
        let made = self.program.get_or(|| {
            let fragment = concat!(
                include_str!("../scene3d/clip.glsl"),
                include_str!("colors.glsl"),
                include_str!("field.frag")
            );
            let attributes = ["a_pos", "a_normal", "a_first", "a_none", "a_second"];
            Program::new(
                gl,
                "field",
                [include_str!("field.vert"), fragment],
                &attributes,
            )
        });
        let Some(Program { handle, at }) = made else {
            return;
        };
        let (program, own) = (*handle, &at.own);
        unsafe {
            gl.use_program(Some(program));
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.disable(glow::CULL_FACE);
            gl.uniform_matrix_4_f32_slice(own.vp.as_ref(), false, vp);
            gl.uniform_1_i32(own.values.as_ref(), 0);
            gl.uniform_1_i32(own.palette.as_ref(), 1);
            gl.uniform_1_f32(own.density.as_ref(), density);
        }
        // The draws of a layer follow each other with one scale.
        let mut scale: Option<&ColorScale> = None;
        for draw in in_view(draws, vp) {
            if scale.is_none_or(|s| !std::ptr::eq(s, draw.scale)) {
                scale = self.set_scale(gl, draw.scale).map(|()| draw.scale);
            }
            if scale.is_some() {
                self.draw(gl, draw, flat, &resident);
            }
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

    /// Gives the program the colours of what is drawn next.
    fn set_scale(&mut self, gl: &glow::Context, scale: &ColorScale) -> Option<()> {
        let palette = self.palettes.get(gl, scale.palette())?;
        let at = &self.program.get()?.at;
        at.scale.set(gl, scale);
        unsafe {
            let gain = scale.coefficients().isoline_gain;
            gl.uniform_1_f32(at.own.isoline_gain.as_ref(), gain);
            gl.uniform_1_f32(at.own.opacity.as_ref(), scale.opacity());
            gl.active_texture(glow::TEXTURE1);
            gl.bind_texture(glow::TEXTURE_2D, Some(palette));
        }
        Some(())
    }

    /// Draws one surface. What the driver refuses is left out.
    fn draw(
        &mut self,
        gl: &glow::Context,
        draw: &FieldDraw<'_>,
        flat: bool,
        resident: &impl Fn(&CpuMesh) -> Option<(glow::VertexArray, i32)>,
    ) -> Option<()> {
        let apart = matches!(
            draw.samples,
            SurfaceSamples::Triangles(_) | SurfaceSamples::Cells { .. }
        );
        let there = if apart { None } else { resident(draw.mesh) };
        let (vao, count) = match there {
            Some(found) => found,
            None => self.surface(gl, draw.mesh, apart)?,
        };
        let samples = draw.samples.samples();
        let form = Form::of(samples);
        let mut mode = 0;
        if let SurfaceSamples::Grid { grid, reach } = draw.samples {
            let texture = self.grid(gl, draw, grid)?;
            mode = match grid.interpolation {
                Interpolation::Nearest => 1,
                Interpolation::Linear => 2,
            };
            let rows = grid.rows().map(|r| r.map(|v| v as f32));
            let [w, h] = grid.size().map(|n| n as i32);
            let at = &self.program.get()?.at.own;
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.uniform_4_f32_slice(at.row.as_ref(), rows.as_flattened());
                gl.uniform_2_i32(at.size.as_ref(), w, h);
                gl.uniform_1_f32(at.reach.as_ref(), *reach as f32);
                gl.bind_vertex_array(Some(vao));
            }
        } else {
            let values = self.values(gl, draw)?;
            // The scene has its normals at location 1.
            let part = form.width() as i32;
            let flags = part * form.parts() as i32 * 4;
            unsafe {
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(values));
                for (at, offset) in [(2, 0), (4, part * 4)].into_iter().take(form.parts()) {
                    gl.enable_vertex_attrib_array(at);
                    gl.vertex_attrib_pointer_f32(at, part, glow::FLOAT, false, flags + 4, offset);
                }
                gl.enable_vertex_attrib_array(3);
                gl.vertex_attrib_pointer_f32(3, 3, glow::UNSIGNED_BYTE, true, flags + 4, flags);
            }
        }
        let turn = samples
            .cycle()
            .map_or([1.0, 0.0], |(_, degrees)| Cycle::factors(degrees));
        let at = &self.program.get()?.at.own;
        unsafe {
            gl.uniform_matrix_4_f32_slice(at.model.as_ref(), false, &draw.mesh.transform);
            gl.uniform_1_i32(at.grid.as_ref(), mode);
            gl.uniform_1_i32(at.form.as_ref(), form as i32);
            gl.uniform_2_f32(at.turn.as_ref(), turn[0] as f32, turn[1] as f32);
            gl.uniform_1_i32(at.only_gaps.as_ref(), i32::from(draw.inspect.only_gaps));
            let planes = Clip::equations(draw.clip);
            gl.uniform_4_f32_slice(at.clip.as_ref(), planes.as_flattened());
            draw.set_depth(gl);
            // Where neither the depth nor a solid near side covers it, the far side of a closed body
            // is drawn before its near side, whatever the order of its triangles is. A mirrored one
            // winds the other way.
            let hidden = if is_mirrored(&draw.mesh.transform) {
                [glow::BACK, glow::FRONT]
            } else {
                [glow::FRONT, glow::BACK]
            };
            let passes: &[u32] = if flat || draw.scale.opacity() < 1.0 {
                gl.enable(glow::CULL_FACE);
                &hidden
            } else {
                // Nothing is culled in the one pass.
                &hidden[..1]
            };
            for side in passes {
                gl.cull_face(*side);
                if apart {
                    gl.draw_arrays(glow::TRIANGLES, 0, count);
                } else {
                    gl.draw_elements(glow::TRIANGLES, count, glow::UNSIGNED_INT, 0);
                }
            }
            gl.cull_face(glow::BACK);
            gl.disable(glow::CULL_FACE);
            for at in 2..=4 {
                gl.disable_vertex_attrib_array(at);
            }
            gl.depth_func(glow::LEQUAL);
        }
        Some(())
    }
}

/// Paints fields in a view that looks straight at them and has no depth: those of `order` in that
/// order, by `scale` in place of their own if there is one.
pub(crate) fn paint_flat(
    painter: &egui::Painter,
    rect: egui::Rect,
    gpu: &Arc<Mutex<FieldGpu>>,
    scene: &Arc<Scene3dData>,
    (bound, order): (&Arc<Vec<Bound>>, Vec<usize>),
    scale: Option<Arc<ColorScale>>,
    vp: [f32; 16],
) {
    let (scene, bound, gpu) = (Arc::clone(scene), Arc::clone(bound), Arc::clone(gpu));
    let ctx = painter.ctx().clone();
    let density = ctx.pixels_per_point();
    let paint = egui_glow::CallbackFn::new(move |_, painter| {
        let Ok(mut gpu) = gpu.lock() else {
            return;
        };
        crate::scene3d::free_orphans(painter.gl());
        let draws: Vec<_> = (order.iter())
            .filter_map(|&i| {
                let b = bound.get(i)?;
                Some(FieldDraw {
                    mesh: b.surface(&scene)?,
                    samples: &b.part().samples,
                    scale: scale.as_deref().unwrap_or(b.layer.scale()),
                    lift: (0.0, 0.0),
                    first: false,
                    clip: None,
                    inspect: b.layer.inspect,
                })
            })
            .collect();
        let before = gpu.is_unavailable();
        gpu.paint(painter.gl(), &draws, &vp, density, true, |_| None);
        // The host asked before the frame was painted.
        if gpu.is_unavailable() != before {
            ctx.request_repaint();
        }
    });
    painter.add(egui::PaintCallback {
        rect,
        callback: Arc::new(paint),
    });
}

/// Those that can be seen. The others keep their buffers, so that panning uploads nothing.
fn in_view<'a, 'b>(
    draws: &'a [FieldDraw<'b>],
    vp: &[f32; 16],
) -> impl Iterator<Item = &'a FieldDraw<'b>> {
    let draws = draws.iter();
    draws.filter(|d| !out_of_view(vp, &d.mesh.bounds))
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
        made.program = Once::Made(Program {
            handle: glow::NativeProgram(id),
            at: Coloured::of(&|_| None),
        });
        made.shared.insert(key, surface());
        made.apart.insert(key, surface());
        let numbers = || Numbers {
            stored: Weak::new(),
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
        made.palettes.0.insert(Palette::Viridis, palette);
        made
    }
}

/// Whether a transform, column-major, turns a body into its mirror image.
pub(crate) fn is_mirrored(m: &[f32; 16]) -> bool {
    let column = |k: usize| [m[k], m[k + 1], m[k + 2]].map(f64::from);
    dot(cross(column(0), column(4)), column(8)) < 0.0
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
        // Two meshes with buffers of their own.
        let meshes = [mesh(), mesh()];
        assert_ne!(BufferKey::of(&meshes[0]), BufferKey::of(&meshes[1]));
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        let [a, b] = [(a, &meshes[0]), (b, &meshes[1])].map(|(samples, mesh)| {
            ValueKey::of(&FieldDraw {
                mesh,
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

    /// PV-FIELD-4.10
    #[test]
    fn a_field_beside_the_picture_is_not_drawn() {
        let vp = pcb_scene3d::math::IDENTITY.map(|v| v as f32);
        let samples = SurfaceSamples::Triangles(Samples::new(vec![1.0, 2.0]));
        let scale = ColorScale::linear(0.0, 1.0).unwrap();
        let (seen, mut beside) = (mesh(), mesh());
        beside.bounds = ([2.0, 0.0, 0.0], [3.0, 1.0, 0.0]);
        let draws = [&beside, &seen, &beside].map(|mesh| FieldDraw {
            mesh,
            samples: &samples,
            scale: &scale,
            lift: (0.0, 0.0),
            first: false,
            clip: None,
            inspect: Inspect::default(),
        });
        let drawn: Vec<_> = in_view(&draws, &vp).map(|d| d.mesh.bounds).collect();
        assert_eq!(drawn, [seen.bounds]);
    }

    /// PV-FIELD-4.9
    #[test]
    fn a_grid_that_the_driver_refused_makes_fields_unavailable() {
        let mut gpu = FieldGpu::default();
        assert!(!gpu.is_unavailable());
        gpu.refused = 1;
        assert!(gpu.is_unavailable());
        gpu.refused = 0;
        gpu.program = Once::Refused;
        assert!(gpu.is_unavailable());
    }

    #[test]
    fn an_upload_is_for_one_way_to_give_the_samples() {
        let two = Samples::new(vec![10.0, 20.0]);
        let (straight, crossed): (Arc<[u32]>, Arc<[u32]>) = ([0, 1].into(), [1, 0].into());
        let (a, b) = (cells(&two, &straight), cells(&two, &crossed));
        let triangles = SurfaceSamples::Triangles(two);
        assert!(!shares(&a, &b), "cells of other triangles");
        assert!(!shares(&a, &triangles) && !shares(&b, &triangles));
        let first = |s| vertex_values(s).first().map(|v| f32::from_bits(*v));
        assert_eq!(
            [&a, &b, &triangles].map(first),
            [10.0, 20.0, 10.0].map(Some)
        );
        assert!(shares(&a, &a.clone()), "the same cells on another mesh");
        assert!(shares(&triangles, &triangles.clone()));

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
