//! OpenGL resources, and what is decided before they are used: which buffers are uploaded and which
//! meshes are drawn. glow's calls are `unsafe` because they talk to the driver directly.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Weak};

use egui_glow::glow::{self, HasContext as _};

use super::layers::Filter;
use super::look::Look;
use super::{CpuMesh, Scene3dData, cut};
use crate::field::Surroundings;
use crate::field::gpu::FieldGpu;
use crate::field::vectors::gpu::VectorGpu;
use crate::glsl::ContextId;

/// Identity of a mesh's shared vertex and index buffers: placements of one model have
/// the same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct BufferKey(usize, usize);

impl BufferKey {
    pub(crate) fn of(m: &CpuMesh) -> Self {
        Self(
            Arc::as_ptr(&m.vertices).cast::<f32>().addr(),
            Arc::as_ptr(&m.indices).cast::<u32>().addr(),
        )
    }
}

/// What a GPU upload of a scene does, decided without a GL context.
#[derive(Debug, Default, PartialEq)]
struct UploadPlan {
    /// Buffer key of every mesh, in scene order.
    order: Vec<BufferKey>,
    /// Keys the scene uses; resident buffers with other keys are freed.
    keep: std::collections::HashSet<BufferKey>,
    /// One mesh index per distinct buffer pair that is not resident yet.
    create: Vec<usize>,
}

fn upload_plan<'a>(
    meshes: impl IntoIterator<Item = &'a CpuMesh>,
    resident: impl Fn(&BufferKey) -> bool,
) -> UploadPlan {
    let mut plan = UploadPlan::default();
    for (i, m) in meshes.into_iter().enumerate() {
        let key = BufferKey::of(m);
        plan.order.push(key);
        if plan.keep.insert(key) && !resident(&key) {
            plan.create.push(i);
        }
    }
    plan
}

/// Every mesh of a frame: those of the scene, then the overlay's, then the cut faces.
fn all<'a>(
    data: &'a Scene3dData,
    net: Option<&'a Scene3dData>,
    caps: &'a [cut::Cap],
) -> impl Iterator<Item = &'a CpuMesh> {
    let overlay = net.into_iter().flat_map(|n| &n.meshes);
    let faces = caps.iter().filter_map(cut::Cap::mesh);
    data.meshes.iter().chain(overlay).chain(faces)
}

/// Whether `order` still is the buffers of [`all`] meshes. Meshes
/// can be edited in place, so the scene's generation alone does not tell.
fn same_buffers(
    order: &[BufferKey],
    data: &Scene3dData,
    net: Option<&Scene3dData>,
    caps: &[cut::Cap],
) -> bool {
    let meshes = all(data, net, caps);
    meshes.map(BufferKey::of).eq(order.iter().copied())
}

/// Whether a box lies wholly beyond one side of what a view-projection matrix shows. A box that
/// is not finite is taken to be in view.
pub(crate) fn out_of_view(vp: &[f32; 16], (low, high): &([f32; 3], [f32; 3])) -> bool {
    // For each side, how far the corner nearest to it is inside, in clip coordinates.
    let row = |r: usize| [vp[r], vp[4 + r], vp[8 + r], vp[12 + r]];
    let w = row(3);
    [0, 1, 2].into_iter().map(row).any(|axis| {
        [1.0, -1.0].into_iter().any(|sign| {
            let side = [0, 1, 2, 3].map(|i| w[i] + sign * axis[i]);
            let best = [0, 1, 2].map(|i| (side[i] * low[i]).max(side[i] * high[i]));
            best[0] + best[1] + best[2] + side[3] < 0.0
        })
    })
}

/// The meshes to draw: those that are shown and can be seen, each with its place in [`all`].
fn drawn<'a>(
    data: &'a Scene3dData,
    net: Option<&'a Scene3dData>,
    caps: &'a [cut::Cap],
    filter: &Filter,
    vp: &[f32; 16],
) -> Vec<(usize, &'a CpuMesh)> {
    all(data, net, caps)
        .enumerate()
        .filter(|(_, m)| filter.has(m) && !out_of_view(vp, &m.bounds))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    Opaque,
    Film,
    Translucent,
}

impl Pass {
    /// `presence` is how much of the mesh is seen. Without its own surface, in one colour, it is
    /// as opaque as that.
    fn of(m: &CpuMesh, presence: f32, is_painted: bool) -> Self {
        if presence < 1.0 {
            Self::Translucent
        } else if is_painted {
            Self::Opaque
        } else if m.surface == super::Surface::FlexLaminate {
            Self::Film
        } else if m.surface == super::Surface::Model && m.color[3] < 0.999 {
            Self::Translucent
        } else {
            Self::Opaque
        }
    }

    /// What a mesh is compared with by depth. A field has the depth of the mesh it is on, and was
    /// drawn before a see-through one: that is left out where its field is.
    fn depth(self, is_under: bool) -> u32 {
        match self {
            Self::Film | Self::Translucent if is_under => glow::LESS,
            Self::Opaque | Self::Film | Self::Translucent => glow::LEQUAL,
        }
    }

    /// The side that each drawing of a mesh leaves out, where the pass changes it. The far wall
    /// of a translucent body comes before the near one: what is blended last is on top, and
    /// its triangles have no order of their own.
    fn hidden(self) -> &'static [Option<u32>] {
        match self {
            Self::Opaque | Self::Film => &[None],
            Self::Translucent => &[Some(glow::FRONT), Some(glow::BACK)],
        }
    }
}

struct Uploaded {
    // Held so the allocation, and with it the key's addresses, stays unique while the
    // GL objects exist.
    _vertices: Weak<[f32]>,
    _indices: Weak<[u32]>,
    vao: glow::VertexArray,
    vbo: glow::Buffer,
    ebo: glow::Buffer,
    count: i32,
    /// Bytes of both buffers.
    size: usize,
    /// The index buffer of the triangles' edges and its length, made when first drawn.
    lines: Option<(glow::Buffer, i32)>,
}

/// Some of the triangles of an uploaded mesh.
struct Slice {
    // Keeps the address from being that of another list.
    list: Weak<[u32]>,
    ebo: glow::Buffer,
    count: i32,
}

/// Which triangles are drawn: all, or those of a slice.
#[derive(Clone, Copy)]
struct Range {
    ebo: Option<glow::Buffer>,
    count: i32,
}

impl Uploaded {
    /// Draws triangles, once for each side that is left out.
    fn draw(&self, gl: &glow::Context, range: Range, hidden: &[Option<u32>]) {
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            if range.ebo.is_some() {
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, range.ebo);
            }
            for side in hidden {
                if let Some(side) = side {
                    gl.cull_face(*side);
                }
                gl.draw_elements(glow::TRIANGLES, range.count, glow::UNSIGNED_INT, 0);
            }
            if range.ebo.is_some() {
                // The vertex array remembers its index buffer: give it all triangles back.
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ebo));
            }
        }
    }

    /// Draws the edges of `m`'s triangles.
    fn draw_lines(&mut self, gl: &glow::Context, m: &CpuMesh) {
        unsafe {
            gl.bind_vertex_array(Some(self.vao));
            if self.lines.is_none()
                && let Ok(buffer) = gl.create_buffer()
            {
                let edges = super::wire::edges(&m.indices);
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffer));
                gl.buffer_data_u8_slice(
                    glow::ELEMENT_ARRAY_BUFFER,
                    bytemuck::cast_slice(&edges),
                    glow::STATIC_DRAW,
                );
                self.lines = Some((buffer, edges.len() as i32));
            }
            if let Some((buffer, count)) = self.lines {
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffer));
                gl.draw_elements(glow::LINES, count, glow::UNSIGNED_INT, 0);
            }
            // The vertex array remembers its index buffer: give it the triangles back.
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.ebo));
        }
    }
}

/// Where the program keeps its uniforms, looked up once: each lookup is a string
/// comparison in the driver, or a call out of WebAssembly.
#[derive(Clone, Default)]
struct Uniforms {
    vp: Option<glow::UniformLocation>,
    view: Option<glow::UniformLocation>,
    eye: Option<glow::UniformLocation>,
    surface: Option<glow::UniformLocation>,
    finish: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    normal: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
    emissive: Option<glow::UniformLocation>,
    tint: Option<glow::UniformLocation>,
    fade: Option<glow::UniformLocation>,
    ghost: Option<glow::UniformLocation>,
    gaps: Option<glow::UniformLocation>,
    clip: Option<glow::UniformLocation>,
    pattern: Option<glow::UniformLocation>,
    period: Option<glow::UniformLocation>,
}

impl Uniforms {
    fn of(gl: &glow::Context, program: glow::Program) -> Self {
        let at = |name: &str| unsafe { gl.get_uniform_location(program, name) };
        Self {
            vp: at("u_vp"),
            view: at("u_view"),
            eye: at("u_eye"),
            surface: at("u_surface"),
            finish: at("u_finish"),
            model: at("u_model"),
            normal: at("u_normal"),
            color: at("u_color"),
            emissive: at("u_emissive"),
            tint: at("u_tint"),
            fade: at("u_fade"),
            ghost: at("u_ghost"),
            gaps: at("u_gaps"),
            clip: at("u_clip"),
            pattern: at("u_pattern"),
            period: at("u_period"),
        }
    }
}

#[derive(Default)]
pub(super) struct Gpu {
    /// The context the objects below were made in, none before the first paint.
    context: Option<ContextId>,
    program: Option<glow::Program>,
    uniforms: Uniforms,
    /// The shaders do not build here, so the view stays empty.
    pub(super) failed: bool,
    /// Generations of the scene and of the net overlay last uploaded.
    generation: (u64, u64),
    /// One set of GL objects per distinct CPU buffer pair: placements of one model
    /// share them and differ only in `u_model`.
    buffers: HashMap<BufferKey, Uploaded>,
    /// The buffers of each mesh of the scene last uploaded, in scene order, then those
    /// of the net overlay.
    order: Vec<BufferKey>,
    /// Bytes of positions and triangles given to the driver.
    pub(super) uploaded: u64,
    /// The triangles of the parts of divided meshes, by the address of the list.
    slices: HashMap<usize, Slice>,
    pub(super) fields: FieldGpu,
    pub(super) vectors: VectorGpu,
}

// SAFETY: raw GL handles are plain integers or JS objects owned by the one GL context; they are
// only touched from the paint callback, on the thread that owns the context.
unsafe impl Send for Gpu {}

/// A GL object of a dropped view, freed by the next paint on its context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Orphan {
    /// A mesh's vertex array and its vertex and index buffers.
    Mesh(glow::VertexArray, glow::Buffer, glow::Buffer),
    /// A buffer of its own, such as the edges of a mesh or the values of a field.
    Buffer(glow::Buffer),
    /// A vertex array whose buffers are listed apart.
    Array(glow::VertexArray),
    /// A texture.
    Texture(glow::Texture),
    /// A view's shader program.
    Program(glow::Program),
}

/// GL objects of dropped 3D views with the context they belong to. glow handles are
/// plain ids, so a view cannot free them when it drops (it has no context then); the
/// next 3D paint, or 2D GPU paint, on that context does.
static ORPHANS: std::sync::Mutex<Vec<(ContextId, Orphan)>> = std::sync::Mutex::new(Vec::new());

/// Removes and returns the orphans of `context`, and forgets those whose context is gone:
/// they went with it.
pub(super) fn take_orphans(context: &ContextId) -> Vec<Orphan> {
    let Ok(mut all) = ORPHANS.lock() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    all.retain(|(c, o)| {
        let here = c == context;
        if here {
            out.push(*o);
        }
        !here && c.is_alive()
    });
    out
}

/// Leaves objects of `context` to its next paint.
pub(crate) fn abandon(context: &ContextId, objects: impl IntoIterator<Item = Orphan>) {
    if let Ok(mut all) = ORPHANS.lock() {
        all.extend(objects.into_iter().map(|o| (context.clone(), o)));
    }
}

/// Frees the objects that dropped 3D views left in `gl`.
pub(crate) fn free_orphans(gl: &Arc<glow::Context>) {
    for o in take_orphans(&ContextId::of(gl)) {
        unsafe {
            match o {
                Orphan::Mesh(vao, vbo, ebo) => {
                    gl.delete_vertex_array(vao);
                    gl.delete_buffer(vbo);
                    gl.delete_buffer(ebo);
                }
                Orphan::Buffer(buffer) => gl.delete_buffer(buffer),
                Orphan::Array(array) => gl.delete_vertex_array(array),
                Orphan::Texture(texture) => gl.delete_texture(texture),
                Orphan::Program(p) => gl.delete_program(p),
            }
        }
    }
}

impl Drop for Gpu {
    /// Hands every GL object to the next paint on the same context. Runs once the view
    /// and the paint callbacks that shared this `Gpu` are gone.
    fn drop(&mut self) {
        let objects: Vec<Orphan> = self
            .buffers
            .drain()
            .flat_map(|(_, up)| {
                let lines = up.lines.map(|(buffer, _)| Orphan::Buffer(buffer));
                std::iter::once(Orphan::Mesh(up.vao, up.vbo, up.ebo)).chain(lines)
            })
            .chain(self.slices.drain().map(|(_, s)| Orphan::Buffer(s.ebo)))
            .chain(self.program.take().map(Orphan::Program))
            .collect();
        let Some(context) = self.context.take() else {
            return;
        };
        abandon(&context, objects);
    }
}

const VS: &str = include_str!("scene.vert");

const FS: &str = concat!(include_str!("clip.glsl"), include_str!("scene.frag"));

impl Gpu {
    /// Bytes of the vertices and indices.
    pub(super) fn scene_size(&self) -> usize {
        let size = |up: &Uploaded| up.size + up.lines.map_or(0, |(_, n)| n as usize * 4);
        let slices = self.slices.values().map(|s| s.count as usize * 4);
        self.buffers.values().map(size).chain(slices).sum()
    }

    /// The triangles to draw of a mesh with `count` indices. `None` when the driver has no room
    /// for a slice.
    fn range(
        &mut self,
        gl: &glow::Context,
        list: Option<&Arc<[u32]>>,
        count: i32,
    ) -> Option<Range> {
        let Some(list) = list else {
            return Some(Range { ebo: None, count });
        };
        let key = Arc::as_ptr(list).cast::<u32>().addr();
        if !self.slices.contains_key(&key) {
            let ebo = unsafe {
                // Not into the vertex array that is bound.
                gl.bind_vertex_array(None);
                let ebo = gl.create_buffer().ok()?;
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
                let bytes = bytemuck::cast_slice(list);
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
                ebo
            };
            self.uploaded += 4 * list.len() as u64;
            let slice = Slice {
                list: Arc::downgrade(list),
                ebo,
                count: list.len() as i32,
            };
            self.slices.insert(key, slice);
        }
        let slice = self.slices.get(&key)?;
        Some(Range {
            ebo: Some(slice.ebo),
            count: slice.count,
        })
    }

    /// Frees the slices of maps that are gone. Those of a map that is only switched off stay.
    fn sweep_slices(&mut self, gl: &glow::Context) {
        self.slices.retain(|_, slice| {
            let used = slice.list.strong_count() > 0;
            if !used {
                unsafe { gl.delete_buffer(slice.ebo) };
            }
            used
        });
    }

    /// Draws the surfaces of the interface looked at over everything, in stripes that leave each
    /// other to be seen.
    fn paint_marked(
        &mut self,
        gl: &glow::Context,
        data: &Scene3dData,
        filter: &Filter,
        fields: &super::fields::FieldFrame,
    ) {
        let marked = fields.materials.iter().flat_map(|m| &m.marked);
        let marked: Vec<_> = marked.collect();
        if marked.is_empty() {
            return;
        }
        unsafe {
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.uniform_1_f32(self.uniforms.ghost.as_ref(), 1.0);
            gl.uniform_1_f32(self.uniforms.gaps.as_ref(), 0.0);
            gl.uniform_1_i32(self.uniforms.surface.as_ref(), super::Surface::Model as i32);
            gl.uniform_4_f32_slice(self.uniforms.tint.as_ref(), &[0.0; 4]);
            gl.uniform_4_f32_slice(self.uniforms.fade.as_ref(), &[0.0; 4]);
            gl.uniform_3_f32(self.uniforms.emissive.as_ref(), 0.0, 0.0, 0.0);
        }
        for mark in marked {
            let (Some(m), Some(key)) = (
                data.meshes.get(mark.mesh),
                self.order.get(mark.mesh).copied(),
            ) else {
                continue;
            };
            let count = m.indices.len() as i32;
            let Some(range) = self.range(gl, mark.indices.as_ref(), count) else {
                continue;
            };
            let Some(up) = self.buffers.get(&key).filter(|_| filter.has(m)) else {
                continue;
            };
            let u = &self.uniforms;
            let [r, g, b, a] = mark.sign.base(None).to_normalized_gamma_f32();
            let planes = super::Clip::equations(fields.cut.of(m));
            unsafe {
                gl.uniform_1_i32(u.pattern.as_ref(), mark.sign as i32);
                gl.uniform_1_f32(u.period.as_ref(), mark.period);
                gl.uniform_4_f32(u.color.as_ref(), r, g, b, a);
                gl.uniform_4_f32_slice(u.clip.as_ref(), planes.as_flattened());
                gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &m.transform);
                let normal = super::normal_matrix(&m.transform);
                gl.uniform_matrix_3_f32_slice(u.normal.as_ref(), false, &normal);
            }
            up.draw(gl, range, &[None]);
        }
    }

    /// Starts afresh on another context: the objects made so far mean nothing there. They
    /// are left to their own context.
    fn adopt(&mut self, context: ContextId) {
        if self.context.as_ref() != Some(&context) {
            *self = Self::default();
            self.context = Some(context);
        }
    }

    fn program(&mut self, gl: &glow::Context) -> Option<glow::Program> {
        if self.failed {
            return None;
        }
        if let Some(p) = self.program {
            return Some(p);
        }
        self.program = crate::glsl::compile(gl, "3D", VS, FS, &["a_pos", "a_normal"]);
        self.failed = self.program.is_none();
        if let Some(p) = self.program {
            self.uniforms = Uniforms::of(gl, p);
        }
        self.program
    }

    fn upload(
        &mut self,
        gl: &glow::Context,
        data: &Scene3dData,
        net: Option<&Scene3dData>,
        caps: &[cut::Cap],
    ) {
        // The overlay and the cut faces have their own buffers, so changing the highlighted net
        // or moving a plane uploads only theirs and keeps the board's resident.
        let meshes: Vec<&CpuMesh> = all(data, net, caps).collect();
        let plan = upload_plan(meshes.iter().copied(), |k| self.buffers.contains_key(k));
        unsafe {
            // Free what the new scene no longer uses: a layer filter or a replaced
            // scene drops meshes, progressive snapshots keep the earlier ones.
            self.buffers.retain(|key, up| {
                let keep = plan.keep.contains(key);
                if !keep {
                    gl.delete_vertex_array(up.vao);
                    gl.delete_buffer(up.vbo);
                    gl.delete_buffer(up.ebo);
                    if let Some((buffer, _)) = up.lines {
                        gl.delete_buffer(buffer);
                    }
                }
                keep
            });
            for &i in &plan.create {
                let m = meshes[i];
                // A failed upload leaves its meshes undrawn; the rest still draw.
                let Ok(vao) = gl.create_vertex_array() else {
                    continue;
                };
                let Ok(vbo) = gl.create_buffer() else {
                    gl.delete_vertex_array(vao);
                    continue;
                };
                let Ok(ebo) = gl.create_buffer() else {
                    gl.delete_vertex_array(vao);
                    gl.delete_buffer(vbo);
                    continue;
                };
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    bytemuck::cast_slice(&m.vertices),
                    glow::STATIC_DRAW,
                );
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
                gl.buffer_data_u8_slice(
                    glow::ELEMENT_ARRAY_BUFFER,
                    bytemuck::cast_slice(&m.indices),
                    glow::STATIC_DRAW,
                );
                let numbers = m.vertices.len() + m.indices.len();
                self.uploaded += 4 * numbers as u64;
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 24, 12);
                gl.bind_vertex_array(None);
                self.buffers.insert(
                    BufferKey::of(m),
                    Uploaded {
                        _vertices: Arc::downgrade(&m.vertices),
                        _indices: Arc::downgrade(&m.indices),
                        vao,
                        vbo,
                        ebo,
                        count: m.indices.len() as i32,
                        size: size_of_val(&*m.vertices) + size_of_val(&*m.indices),
                        lines: None,
                    },
                );
            }
        }
        self.order = plan.order;
        self.generation = (data.generation, net.map_or(0, |n| n.generation));
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "the scene, the camera and what is shown"
    )]
    pub(super) fn paint(
        &mut self,
        gl: &Arc<glow::Context>,
        data: &Scene3dData,
        net: Option<&Scene3dData>,
        look: Look,
        vp: &[f32; 16],
        selected: &BTreeSet<usize>,
        filter: &Filter,
        fields: &super::fields::FieldFrame,
        vectors: &super::vectors::VectorFrame,
        eye: [f32; 3],
        view_dir: [f32; 3],
    ) {
        free_orphans(gl);
        crate::canvas::gpu::sweep(gl);
        self.adopt(ContextId::of(gl));
        let Some(program) = self.program(gl) else {
            return;
        };
        let caps = fields.cut.caps.as_slice();
        if self.generation != (data.generation, net.map_or(0, |n| n.generation))
            || !same_buffers(&self.order, data, net, caps)
        {
            self.upload(gl, data, net, caps);
        }
        self.sweep_slices(gl);
        // While the scene is coloured by material the buffers of the fields wait as they are.
        let materials = fields.materials.as_deref();
        if materials.is_none() {
            self.vectors.begin(gl, &vectors.all());
        }
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(true);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::BLEND);
            gl.disable(glow::CULL_FACE);
            gl.use_program(Some(program));
            let u = self.uniforms.clone();
            gl.uniform_matrix_4_f32_slice(u.vp.as_ref(), false, vp);
            gl.uniform_3_f32(u.view.as_ref(), view_dir[0], view_dir[1], view_dir[2]);
            gl.uniform_3_f32(u.eye.as_ref(), eye[0], eye[1], eye[2]);
            let board = data.meshes.len();
            let bodies = board + net.map_or(0, |n| n.meshes.len());
            let mut offset = (0.0, 0.0);
            // Each mesh with its own look or another one. With several materials it comes once for
            // each.
            let pieces = drawn(data, net, caps, filter, vp).into_iter();
            let meshes: Vec<_> = pieces
                .flat_map(|(i, m)| {
                    let cap = i.checked_sub(bodies).and_then(|k| caps.get(k));
                    let on_net = cap.map_or(i >= board, |c| c.on_net);
                    let pieces = if on_net {
                        vec![None]
                    } else {
                        let of = cap.map_or(i, |c| c.of);
                        fields.pieces(of, m, cap.is_some(), look.fade[3])
                    };
                    pieces.into_iter().map(move |piece| (i, m, piece))
                })
                .collect();
            // Resolve all opaque copper first. A thin laminate is one optical
            // film, so blend only its near face over the far-side conductors.
            // Translucent models come last, blended without writing depth.
            for pass in [Pass::Opaque, Pass::Film, Pass::Translucent] {
                match pass {
                    Pass::Opaque => {}
                    Pass::Film => {
                        gl.enable(glow::BLEND);
                        gl.enable(glow::CULL_FACE);
                        gl.cull_face(glow::BACK);
                    }
                    Pass::Translucent => {
                        gl.enable(glow::CULL_FACE);
                        gl.depth_mask(false);
                    }
                }
                for (i, m, piece) in &meshes {
                    let (i, m) = (*i, *m);
                    let Some(key) = self.order.get(i).copied() else {
                        continue;
                    };
                    let cap = i.checked_sub(bodies).and_then(|k| caps.get(k));
                    let painted = piece.as_ref().map(|p| p.look);
                    let (color, emission) = match painted {
                        Some(look) => (look.color, [0.0; 3]),
                        None => super::material(m, selected),
                    };
                    let lines = match painted {
                        // Materials are shown on faces.
                        Some(_) if materials.is_some() => None,
                        Some(_) | None => look.lines(m, color),
                    };
                    if cap.is_some() && lines.is_some() {
                        // A model drawn as lines has no inside to see.
                        continue;
                    }
                    let on_net = cap.map_or(i >= board, |c| c.on_net);
                    let ghost = match painted {
                        Some(look) => look.presence,
                        None if on_net => 1.0,
                        None => {
                            // A cut face is solid, as that of a clear model is.
                            let own = if cap.is_none() { m.board_alpha() } else { 1.0 };
                            own * fields.presence(cap.map_or(i, |c| c.of), m.id)
                        }
                    };
                    // Lines are opaque, whatever the faces are.
                    let is_flat = lines.is_some() || cap.is_some() || painted.is_some();
                    let own = Pass::of(m, ghost, is_flat);
                    if own != pass || ghost <= 0.0 {
                        continue;
                    }
                    let gaps = if on_net && cap.is_none() {
                        fields.gaps()
                    } else {
                        0.0
                    };
                    gl.uniform_1_f32(u.ghost.as_ref(), ghost);
                    gl.uniform_1_f32(u.gaps.as_ref(), gaps);
                    // The net's copper lies on the board's own surfaces: pull it slightly
                    // toward the eye so it wins the depth test.
                    let wanted = match cap {
                        Some(cap) => cap.offset(),
                        None if on_net => (-1.0, -4.0),
                        None => (0.0, 0.0),
                    };
                    if wanted != offset {
                        if wanted == (0.0, 0.0) {
                            gl.disable(glow::POLYGON_OFFSET_FILL);
                        } else {
                            gl.enable(glow::POLYGON_OFFSET_FILL);
                            gl.polygon_offset(wanted.0, wanted.1);
                        }
                        offset = wanted;
                    }
                    let clip = if on_net {
                        fields
                            .cut
                            .of_overlay(cap.map_or(i.wrapping_sub(board), |c| c.of))
                    } else {
                        fields.cut.of(m)
                    };
                    let planes = cap.map_or_else(
                        || super::Clip::equations(clip),
                        |cap| fields.cut.beside(cap),
                    );
                    gl.uniform_4_f32_slice(u.clip.as_ref(), planes.as_flattened());
                    let (mut tint, mut fade) = look.of(on_net);
                    if !on_net && cap.is_none() {
                        tint = look.instance_tint(m, painted.is_some());
                    }
                    if let Some([r, g, b]) = lines {
                        // Faded all the way to the line's colour: no light and shade.
                        fade = [r, g, b, 1.0];
                    } else if let Some(look) = painted {
                        fade[3] = look.fade;
                    }
                    gl.uniform_4_f32_slice(u.tint.as_ref(), &tint);
                    gl.uniform_4_f32_slice(u.fade.as_ref(), &fade);
                    let part = piece.as_ref().and_then(|p| p.indices.as_ref());
                    let count = m.indices.len() as i32;
                    let Some(range) = self.range(gl, part, count) else {
                        continue;
                    };
                    let Some(up) = self.buffers.get_mut(&key) else {
                        continue;
                    };
                    let pattern = match cap {
                        Some(_) => cut::lean(m.id),
                        None => painted.map_or(0, |look| look.pattern),
                    };
                    gl.uniform_1_i32(u.pattern.as_ref(), pattern);
                    let period = match cap {
                        Some(_) => cut::hatch(data.bounds),
                        None => painted.map_or(0.0, |look| look.period),
                    };
                    gl.uniform_1_f32(u.period.as_ref(), period);
                    let (surface, finish, color) = if on_net {
                        Look::surface(m, true)
                    } else if painted.is_some() {
                        // No weave, grain or gloss that could be taken for a material.
                        (super::Surface::Model, [0.0, 1.0], color)
                    } else {
                        (m.surface, [m.metallic, m.roughness], color)
                    };
                    gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &m.transform);
                    gl.uniform_matrix_3_f32_slice(
                        u.normal.as_ref(),
                        false,
                        &super::normal_matrix(&m.transform),
                    );
                    let shading = cap.map_or(surface as i32, |_| cut::SHADING);
                    gl.uniform_1_i32(u.surface.as_ref(), shading);
                    if surface != super::Surface::Model {
                        gl.uniform_2_f32(u.finish.as_ref(), finish[0], finish[1]);
                    }
                    let color = match cap {
                        Some(_) => cut::muted(color),
                        None => color,
                    };
                    let alpha = if lines.is_some() { 1.0 } else { color[3] };
                    gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], alpha);
                    gl.uniform_3_f32(u.emissive.as_ref(), emission[0], emission[1], emission[2]);
                    let is_under = !on_net && cap.is_none() && fields.is_under(i);
                    gl.depth_func(own.depth(is_under));
                    if lines.is_some() {
                        up.draw_lines(gl, m);
                    } else {
                        up.draw(gl, range, own.hidden());
                    }
                    gl.depth_func(glow::LEQUAL);
                }
                // A field covers opaque surfaces and lies under see-through ones. When it is
                // seen through the board, it is drawn last and hidden by nothing else.
                let through = fields.surroundings == Surroundings::Through;
                let last = if through {
                    Pass::Translucent
                } else {
                    Pass::Opaque
                };
                if pass == last && materials.is_none() {
                    if through {
                        gl.depth_mask(true);
                        gl.clear(glow::DEPTH_BUFFER_BIT);
                    }
                    let buffers = &self.buffers;
                    let resident = |m: &CpuMesh| {
                        let up = buffers.get(&BufferKey::of(m))?;
                        Some((up.vao, up.count))
                    };
                    let draws = fields.draws(data, filter, eye);
                    self.fields
                        .paint(gl, &draws, vp, fields.density, false, resident);
                    // As a field does, arrows and lines lie under what is see-through.
                    let below = vectors.layers(false);
                    self.vectors
                        .paint(gl, &below, &vectors.sight, fields.density);
                    for (marks, sight) in vectors.marks.parts() {
                        self.vectors.paint(gl, &marks, sight, fields.density);
                    }
                    gl.use_program(Some(program));
                    offset = (0.0, 0.0);
                }
            }
            gl.disable(glow::POLYGON_OFFSET_FILL);
            gl.disable(glow::CULL_FACE);
            gl.depth_mask(true);
            self.paint_marked(gl, data, filter, fields);
            let above = vectors.layers(true);
            if !above.is_empty() {
                gl.clear(glow::DEPTH_BUFFER_BIT);
                self.vectors
                    .paint(gl, &above, &vectors.sight, fields.density);
            }
            gl.bind_vertex_array(None);
            gl.disable(glow::DEPTH_TEST);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::data::tests::{cube, mesh};
    use crate::scene3d::{LayerVisibility, OrbitCamera, Projection, SceneLayer, Shown, Surface};

    #[test]
    fn placements_of_one_model_share_one_gpu_buffer() {
        // S3-8: two placements with pointer-equal buffers upload once; a mesh with its own
        // buffers gets its own entry, and resident buffers are not uploaded again.
        let shared = CpuMesh {
            vertices: Arc::from(vec![0.0; 6]),
            indices: Arc::from(vec![0, 0, 0]),
            ..mesh(Some(1), 0.0)
        };
        let other = CpuMesh {
            vertices: Arc::from(vec![1.0; 6]),
            indices: Arc::from(vec![0, 0, 0]),
            ..mesh(Some(3), 0.0)
        };
        let placed = CpuMesh {
            component: Some(2),
            ..shared.clone()
        };
        let meshes = [shared, placed, other];
        let plan = upload_plan(&meshes, |_| false);
        assert_eq!(plan.create, [0, 2]);
        assert_eq!(plan.keep.len(), 2);
        assert_eq!(plan.order[0], plan.order[1]);
        let again = upload_plan(&meshes, |k| *k == plan.order[0]);
        assert_eq!(again.create, [2]);
    }

    #[test]
    fn meshes_edited_by_hand_are_uploaded_again() {
        let own = |x: f32| CpuMesh {
            vertices: Arc::from(vec![x; 6]),
            indices: Arc::from(vec![0, 0, 0]),
            ..mesh(None, x)
        };
        let scene = Scene3dData {
            meshes: vec![own(0.0), own(1.0)],
            ..Default::default()
        };
        let net = Scene3dData {
            meshes: vec![own(2.0)],
            ..Default::default()
        };
        assert!(
            !same_buffers(&[], &scene, None, &[]),
            "a scene made by hand"
        );
        let order = upload_plan(scene.meshes.iter().chain(&net.meshes), |_| false).order;
        assert!(same_buffers(&order, &scene, Some(&net), &[]));
        assert!(!same_buffers(&order, &scene, None, &[]));
        let mut edited = scene;
        edited.meshes.remove(0);
        assert!(!same_buffers(&order, &edited, Some(&net), &[]));
    }

    fn all_layers() -> Filter {
        Filter {
            shown: Shown {
                components: true,
                board: true,
                copper: true,
            },
            layers: LayerVisibility::default(),
            not_fitted: None,
            looks: crate::scene3d::layers::Looks::default(),
        }
    }

    /// PV-V3D-4.10
    #[test]
    fn a_hidden_layer_and_a_mesh_out_of_view_are_not_drawn() {
        let top = |x| cube(SceneLayer::TopCopper, Surface::Copper, x);
        let bottom = |x| cube(SceneLayer::BottomCopper, Surface::Copper, x);
        let data = |meshes| Scene3dData {
            meshes,
            ..Scene3dData::default()
        };
        let board = data(vec![top(-1.0), top(1000.0), bottom(-1.0)]);
        let net = data(vec![top(-1.0), bottom(1000.0), bottom(-1.0)]);
        let mut camera = OrbitCamera::default();
        camera.fit(([-10.0; 3], [10.0; 3]));
        let mut filter = all_layers();
        for projection in [Projection::Perspective, Projection::Parallel] {
            camera.projection = projection;
            let vp = camera.view_proj(1.0, 0.1, 1000.0);
            let places = |filter: &Filter| {
                drawn(&board, Some(&net), &[], filter, &vp)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect::<Vec<_>>()
            };
            filter.layers.set_all(true);
            assert_eq!(places(&filter), [0, 2, 3, 5]);
            filter.layers.set(SceneLayer::TopCopper, false);
            assert_eq!(places(&filter), [2, 5]);
            assert_eq!(drawn(&board, None, &[], &filter, &vp).len(), 1);
        }
    }

    /// PV-V3D-4.10
    #[test]
    fn a_mesh_is_out_of_view_only_when_no_part_of_it_can_be_seen() {
        let mut camera = OrbitCamera::default();
        camera.fit(([-10.0; 3], [10.0; 3]));
        for projection in [Projection::Perspective, Projection::Parallel] {
            camera.projection = projection;
            let vp = camera.view_proj(1.5, 0.1, 1000.0);
            // Around the eye and everything else.
            assert!(!out_of_view(&vp, &([-900.0; 3], [900.0; 3])));
            for i in 0..4000 {
                let at = [7, 31, 113].map(|k| ((i * k) % 401) as f32 / 4.0 - 50.0);
                let seen = {
                    let c = [0, 1, 2, 3]
                        .map(|r| (0..3).map(|k| vp[k * 4 + r] * at[k]).sum::<f32>() + vp[12 + r]);
                    c[3] > 0.0 && c[..3].iter().all(|v| v.abs() <= c[3])
                };
                let around = (at.map(|v| v - 0.5), at.map(|v| v + 0.5));
                assert!(!(seen && out_of_view(&vp, &around)), "{at:?}");
                assert_eq!(out_of_view(&vp, &(at, at)), !seen, "{at:?}");
            }
        }
    }

    /// PV-V3D-1.4
    #[test]
    fn what_closed_views_left_is_freed_without_a_view() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            crate::free_dropped_on_paint(ui.ctx());
        });
        out.textures_delta.clear();
        let primitives = ctx.tessellate(out.shapes, 1.0);
        let calls = primitives.iter().filter(|p| {
            matches!(&p.primitive, egui::epaint::Primitive::Callback(c)
                if c.callback.is::<egui_glow::CallbackFn>())
        });
        assert_eq!(calls.count(), 1, "the renderer is asked to free it");
    }
}

/// No GL here, so the handles are made up: what is checked is that a dropped view
/// hands every object it made to the sweep of its context, and only of its context.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod orphan_tests {
    use super::super::{CpuMesh, Surface, material};
    use super::{ContextId, Gpu, Orphan, Pass, Uploaded, glow, take_orphans};
    use std::collections::BTreeSet;
    use std::num::NonZeroU32;
    use std::sync::Arc;

    fn id(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
    }

    #[test]
    fn a_selected_mesh_is_drawn_in_the_pass_of_its_alpha() {
        let selected = BTreeSet::from([1]);
        for (alpha, pass) in [
            (1.0, Pass::Opaque),
            (0.5, Pass::Translucent),
            (0.0, Pass::Translucent),
        ] {
            let mesh = CpuMesh {
                id: super::super::MeshId::default(),
                name: "".into(),
                vertices: Arc::default(),
                indices: Arc::default(),
                color: [0.2, 0.8, 0.1, alpha],
                surface: Surface::Model,
                metallic: 0.0,
                roughness: 0.5,
                transform: [0.0; 16],
                component: Some(1),
                layer: super::super::SceneLayer::Models,
                requires: None,
                bounds: ([0.0; 3], [1.0; 3]),
            };
            let (color, _) = material(&mesh, &selected);
            assert_eq!(color[3].to_bits(), alpha.to_bits());
            assert_eq!(Pass::of(&mesh, 1.0, false), pass, "alpha {alpha}");
        }
    }

    /// PV-V3D-4.11
    #[test]
    fn a_bare_board_is_as_clear_as_the_alpha_of_its_colour() {
        for (surface, seen) in [
            (Surface::Laminate, 0.4),
            (Surface::Mask, 0.4),
            (Surface::Copper, 0.4),
            // The shader takes the alpha of these.
            (Surface::Model, 1.0),
            (Surface::FlexLaminate, 1.0),
        ] {
            let mesh = CpuMesh {
                id: super::super::MeshId::default(),
                name: "".into(),
                vertices: Arc::default(),
                indices: Arc::default(),
                color: [0.2, 0.8, 0.1, 0.4],
                surface,
                metallic: 0.0,
                roughness: 0.5,
                transform: [0.0; 16],
                component: None,
                layer: super::super::SceneLayer::Models,
                requires: None,
                bounds: ([0.0; 3], [1.0; 3]),
            };
            assert!((mesh.board_alpha() - seen).abs() < 1e-6, "{surface:?}");
            let pass = Pass::of(&mesh, mesh.board_alpha(), false);
            if surface != Surface::FlexLaminate {
                assert_eq!(pass, Pass::Translucent, "{surface:?}");
            }
        }
    }

    /// PV-FIELD-4.1
    #[test]
    fn a_see_through_mesh_leaves_the_field_on_it_as_it_is() {
        for (pass, under) in [
            (Pass::Opaque, glow::LEQUAL),
            (Pass::Film, glow::LESS),
            (Pass::Translucent, glow::LESS),
        ] {
            assert_eq!(pass.depth(true), under);
            assert_eq!(pass.depth(false), glow::LEQUAL);
        }
    }

    #[test]
    fn the_far_side_of_a_translucent_mesh_is_drawn_first() {
        let sides = [Some(glow::FRONT), Some(glow::BACK)];
        assert_eq!(Pass::Translucent.hidden(), sides);
        assert_eq!(Pass::Opaque.hidden(), [None]);
        assert_eq!(Pass::Film.hidden(), [None]);
    }

    #[test]
    fn a_view_on_a_new_context_starts_afresh_and_frees_nothing_there() {
        // Stand-ins for two GL contexts.
        let (first, second) = (Arc::new(1_u8), Arc::new(2_u8));
        let painted = |context: &Arc<u8>| {
            let mut gpu = Gpu::default();
            gpu.adopt(ContextId::of(context));
            gpu.program = Some(glow::NativeProgram(id(7)));
            gpu.generation = (3, 0);
            gpu
        };
        let mut gpu = painted(&first);
        gpu.adopt(ContextId::of(&first));
        assert!(gpu.program.is_some(), "the same context keeps its objects");
        gpu.failed = true;
        gpu.adopt(ContextId::of(&second));
        assert!(gpu.program.is_none() && !gpu.failed);
        assert_eq!(gpu.generation, (0, 0));
        drop(gpu);
        let program = Orphan::Program(glow::NativeProgram(id(7)));
        assert!(
            take_orphans(&ContextId::of(&second)).is_empty(),
            "another context"
        );
        assert_eq!(take_orphans(&ContextId::of(&first)), [program]);

        // A context that ended, whose address the next one would be given.
        drop(painted(&first));
        let gone = ContextId::of(&first);
        drop(first);
        let next: Vec<Arc<u8>> = (0..64).map(Arc::new).collect();
        for context in &next {
            assert!(ContextId::of(context) != gone);
            assert!(
                take_orphans(&ContextId::of(context)).is_empty(),
                "not theirs"
            );
        }
        assert!(
            take_orphans(&gone).is_empty(),
            "forgotten with their context"
        );
    }

    #[test]
    fn views_opened_and_closed_over_and_over_leave_all_to_the_next_paint() {
        let here = Arc::new(3_u8);
        let context = ContextId::of(&here);
        for round in 0..100_u32 {
            let mut gpu = Gpu::default();
            gpu.adopt(context.clone());
            gpu.program = Some(glow::NativeProgram(id(1)));
            gpu.fields = super::FieldGpu::pretend(&context, id(round + 2));
            drop(gpu);
            // What `free_orphans` takes at the start of the paint of another view.
            let left = take_orphans(&context);
            assert_eq!(left.len(), 1 + super::FieldGpu::PRETENDED, "{round}");
            assert_eq!(take_orphans(&context), []);
        }
    }

    #[test]
    fn dropped_view_hands_its_buffers_to_the_sweep() {
        // Stand-ins for two GL contexts.
        let (here, other) = (Arc::new(1_u8), Arc::new(2_u8));
        let context = ContextId::of(&here);
        let vertices: Arc<[f32]> = Arc::from(vec![0.0_f32; 6]);
        let indices: Arc<[u32]> = Arc::from(vec![0_u32; 3]);
        let mut gpu = Gpu::default();
        gpu.context = Some(context.clone());
        gpu.program = Some(glow::NativeProgram(id(9)));
        for k in 1..=2_u32 {
            gpu.buffers.insert(
                super::BufferKey(k as usize, 0),
                Uploaded {
                    _vertices: Arc::downgrade(&vertices),
                    _indices: Arc::downgrade(&indices),
                    vao: glow::NativeVertexArray(id(k)),
                    vbo: glow::NativeBuffer(id(10 + k)),
                    ebo: glow::NativeBuffer(id(20 + k)),
                    count: 3,
                    size: 0,
                    // Only the second was drawn as a wireframe.
                    lines: (k == 2).then(|| (glow::NativeBuffer(id(30 + k)), 6)),
                },
            );
        }
        // A view that was never painted made nothing and hands nothing over.
        drop(Gpu::default());
        drop(gpu);
        assert!(
            take_orphans(&ContextId::of(&other)).is_empty(),
            "another context"
        );
        let mut freed = take_orphans(&context);
        freed.sort_by_key(|o| format!("{o:?}"));
        let mesh = |k: u32| {
            Orphan::Mesh(
                glow::NativeVertexArray(id(k)),
                glow::NativeBuffer(id(10 + k)),
                glow::NativeBuffer(id(20 + k)),
            )
        };
        let mut want = vec![
            mesh(1),
            mesh(2),
            Orphan::Buffer(glow::NativeBuffer(id(32))),
            Orphan::Program(glow::NativeProgram(id(9))),
        ];
        want.sort_by_key(|o| format!("{o:?}"));
        assert_eq!(freed, want);
        assert!(
            take_orphans(&context).is_empty(),
            "the sweep empties the list"
        );
    }
}
