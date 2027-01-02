//! Carries out with OpenGL what `draw.rs` and `order.rs` decide. glow's calls are `unsafe` because they
//! talk to the driver directly.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use egui::epaint::ViewportInPixels;
use egui_glow::glow::{self, HasContext as _};

use super::chunks::in_view;
use super::draw::{
    self, Batch, Batches, Boxes, Draw, Eye, Frame, Pass, Row, Setting, Shading, Sides, transform_of,
};
use super::hidden::leave_out;
use super::order::see_through;
use super::store::{Orphan, Resident, abandon, bytes_of, free_orphans};
use super::{BufferKey, CpuMesh};
use crate::field::Surroundings;
use crate::field::gpu::FieldGpu;
use crate::field::vectors::gpu::VectorGpu;
use crate::glsl::{ContextId, Once, Program, adopt, filled, texel_texture, uniforms};
use crate::offscreen::{COMPOSITE_VS, Kept, Step};

/// What a GPU upload of a scene does, decided without a GL context.
#[derive(Debug, Default, PartialEq)]
struct UploadPlan {
    /// Buffer key of every mesh, in scene order.
    order: Vec<BufferKey>,
    /// Keys the scene uses; buffers with other keys are let go.
    keep: HashSet<BufferKey>,
    /// One mesh index per distinct buffer pair that the view does not have yet.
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

/// Bytes of vertices and triangles that one paint gives to the driver before it leaves the rest to the
/// next. All but the largest scenes are there at once.
const BUDGET: usize = 64 << 20;

/// Which of the meshes with these sizes one paint uploads: the largest, of which most is seen, and at
/// least one.
fn affordable(sizes: &[usize]) -> Vec<usize> {
    let mut all: Vec<usize> = (0..sizes.len()).collect();
    all.sort_by_key(|i| std::cmp::Reverse(sizes[*i]));
    let mut left = BUDGET;
    let mut is_first = true;
    all.retain(|i| {
        let fits = std::mem::take(&mut is_first) || sizes[*i] <= left;
        if fits {
            left = left.saturating_sub(sizes[*i]);
        }
        fits
    });
    all
}

/// Names a list of triangles for as long as it is there.
fn address(list: &Arc<[u32]>) -> usize {
    Arc::as_ptr(list).cast::<u32>().addr()
}

/// Some of the triangles of an uploaded mesh.
struct Slice {
    // Keeps the address from being that of another list.
    list: Weak<[u32]>,
    ebo: glow::Buffer,
    count: i32,
}

uniforms!(SceneUniforms {
    vp,
    view,
    eye,
    rows,
    first,
    surface,
    emissive,
    tint,
    fade,
    gaps,
    clip,
    pattern,
    lean,
});

/// Rows of [`Row`] in one line of the texture. 2048 texels are the least that every driver takes.
const ROWS_IN_LINE: usize = 256;

/// The rows of the draws as a texture, which every vertex shader can read at any place. OpenGL 3.3 and
/// WebGL 2 cannot start a draw call at another instance, so rows in vertex buffers would need all their
/// attributes set again for each call.
#[derive(Default)]
struct RowTexture {
    texture: Option<glow::Texture>,
    /// What it holds.
    rows: Vec<Row>,
    /// Rises with each change of them.
    serial: u64,
}

impl RowTexture {
    /// Holds these rows then and is bound to the first unit. The same rows are not given again. `None`
    /// when the driver has no texture.
    fn fill(&mut self, gl: &glow::Context, mut rows: Vec<Row>) -> Option<()> {
        let target = glow::TEXTURE_2D;
        if self.texture.is_none() {
            self.texture = Some(texel_texture(gl)?);
        } else {
            unsafe {
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(target, self.texture);
            }
        }
        rows.resize(rows.len().next_multiple_of(ROWS_IN_LINE), [0.0; 32]);
        if self.rows == rows {
            return Some(());
        }
        let lines = rows.len() / ROWS_IN_LINE;
        let (width, height) = (ROWS_IN_LINE as i32 * 8, lines as i32);
        let (format, kind) = (glow::RGBA, glow::FLOAT);
        let bytes = glow::PixelUnpackData::Slice(Some(bytemuck::cast_slice(&rows)));
        unsafe {
            if self.rows.len() == rows.len() {
                gl.tex_sub_image_2d(target, 0, 0, 0, width, height, format, kind, bytes);
            } else {
                let inner = glow::RGBA32F as i32;
                gl.tex_image_2d(target, 0, inner, width, height, 0, format, kind, bytes);
            }
        }
        self.rows = rows;
        self.serial += 1;
        Some(())
    }
}

/// Scenes with fewer triangles than this are drawn as fast as their picture.
const WORTH_KEEPING: usize = 200_000;

uniforms!(CopyUniforms { area, picture });

const COPY_FS: &str = r"
in vec2 v_uv;
uniform sampler2D u_picture;
out vec4 out_color;
void main() {
    out_color = texture(u_picture, v_uv);
}
";

/// One draw call by all that it depends on beside the rows and the camera.
#[derive(Debug, Clone, PartialEq)]
struct Call {
    /// The pass, or which of the lists over everything it is of.
    step: usize,
    mesh: BufferKey,
    list: Option<usize>,
    shading: Shading,
    setting: Setting,
    batch: Batch,
}

/// All that a picture of the scene depends on.
#[derive(Debug, PartialEq)]
struct Drawn {
    size: (i32, i32),
    eye: Eye,
    /// [`RowTexture::serial`].
    rows: u64,
    /// Another list of triangles can get the address of one that is gone, but not without an upload.
    uploaded: u64,
    calls: Vec<Call>,
}

/// The draw calls of a frame, each pass and list with its own.
struct Calls<'a> {
    draws: Vec<Draw<'a>>,
    passes: [(Pass, Vec<Batch>); 4],
    /// What is drawn over everything ([`draw::marked`]).
    over: Vec<(Vec<Draw<'a>>, Vec<Batch>)>,
}

impl Calls<'_> {
    fn all(&self) -> impl Iterator<Item = (usize, &Draw<'_>, &Batch)> {
        let passes = self
            .passes
            .iter()
            .map(|(_, batches)| (&self.draws, batches));
        let over = self.over.iter().map(|(draws, batches)| (draws, batches));
        let steps = passes.chain(over).enumerate();
        steps.flat_map(|(step, (draws, batches))| {
            batches.iter().map(move |b| (step, &draws[b.draw], b))
        })
    }

    fn triangles(&self) -> usize {
        let of = |(_, draw, batch): (usize, &Draw<'_>, &Batch)| {
            let indices = draw
                .indices
                .as_ref()
                .map_or(draw.mesh.indices.len(), |l| l.len());
            indices / 3 * batch.count as usize
        };
        self.all().map(of).sum()
    }
}

/// What OpenGL is set to while the scene is drawn, so that only what changes is set.
#[derive(Default)]
struct State {
    setting: Option<Setting>,
    vao: Option<glow::VertexArray>,
    faces: Option<Faces>,
    /// The first row of the draw call.
    first: Option<u32>,
}

/// The faces of a mesh that OpenGL shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Faces {
    All,
    /// All but the front or the back ones.
    Without(u32),
}

/// Whether a part of a setting is not what it was.
fn changes<T: PartialEq>(
    last: Option<&Setting>,
    next: &Setting,
    of: impl Fn(&Setting) -> T,
) -> bool {
    last.is_none_or(|last| of(last) != of(next))
}

impl State {
    /// Something else was drawn between. The uniforms are those of the program and stay.
    fn disturbed(&mut self) {
        self.vao = None;
        self.faces = None;
        if let Some(last) = &mut self.setting {
            last.offset = (0.0, 0.0);
            last.is_under = false;
        }
    }

    fn set(&mut self, gl: &glow::Context, u: &SceneUniforms, next: &Setting) {
        let last = self.setting.replace(*next);
        if last.as_ref() == Some(next) {
            return;
        }
        let last = last.as_ref();
        unsafe {
            if changes(last, next, |s| s.surface) {
                gl.uniform_1_i32(u.surface.as_ref(), next.surface);
            }
            if changes(last, next, |s| s.pattern) {
                gl.uniform_1_i32(u.pattern.as_ref(), next.pattern);
            }
            if changes(last, next, |s| s.lean) {
                gl.uniform_2_f32_slice(u.lean.as_ref(), &next.lean);
            }
            if changes(last, next, |s| s.emission) {
                gl.uniform_3_f32_slice(u.emissive.as_ref(), &next.emission);
            }
            if changes(last, next, |s| s.tint) {
                gl.uniform_4_f32_slice(u.tint.as_ref(), &next.tint);
            }
            if changes(last, next, |s| s.fade) {
                gl.uniform_4_f32_slice(u.fade.as_ref(), &next.fade);
            }
            if changes(last, next, |s| s.gaps) {
                gl.uniform_1_f32(u.gaps.as_ref(), next.gaps);
            }
            if changes(last, next, |s| s.clip) {
                gl.uniform_4_f32_slice(u.clip.as_ref(), next.clip.as_flattened());
            }
            if changes(last, next, |s| s.offset) {
                if next.offset == (0.0, 0.0) {
                    gl.disable(glow::POLYGON_OFFSET_FILL);
                } else {
                    gl.enable(glow::POLYGON_OFFSET_FILL);
                    gl.polygon_offset(next.offset.0, next.offset.1);
                }
            }
            // A field has the depth of the mesh it is on, and was drawn before a see-through one: that is
            // left out where its field is.
            if changes(last, next, |s| s.is_under) {
                let is_nearer = if next.is_under {
                    glow::LESS
                } else {
                    glow::LEQUAL
                };
                gl.depth_func(is_nearer);
            }
        }
    }

    fn show(&mut self, gl: &glow::Context, sides: Sides, is_mirrored: bool) {
        // The triangles of a mirrored mesh wind the other way.
        let next = match (sides, is_mirrored) {
            (Sides::Both, _) => Faces::All,
            (Sides::Near, false) | (Sides::Far, true) => Faces::Without(glow::BACK),
            (Sides::Far, false) | (Sides::Near, true) => Faces::Without(glow::FRONT),
        };
        let last = self.faces.replace(next);
        if last == Some(next) {
            return;
        }
        unsafe {
            match next {
                Faces::All => gl.disable(glow::CULL_FACE),
                Faces::Without(side) => {
                    if !matches!(last, Some(Faces::Without(_))) {
                        gl.enable(glow::CULL_FACE);
                    }
                    gl.cull_face(side);
                }
            }
        }
    }

    fn start_at(&mut self, gl: &glow::Context, u: &SceneUniforms, row: u32) {
        if self.first.replace(row) != Some(row) {
            unsafe { gl.uniform_1_i32(u.first.as_ref(), row as i32) };
        }
    }

    fn bind(&mut self, gl: &glow::Context, vao: glow::VertexArray) {
        if self.vao.replace(vao) != Some(vao) {
            unsafe { gl.bind_vertex_array(Some(vao)) };
        }
    }
}

#[derive(Default)]
pub(super) struct Gpu {
    /// The context the objects below were made in, none before the first paint.
    context: Option<ContextId>,
    program: Once<Program<SceneUniforms>>,
    /// Generations of the scene and of the net overlay last uploaded.
    generation: (u64, u64),
    /// One set of GL objects per distinct CPU buffer pair: placements of one model
    /// share them and differ only in their rows.
    buffers: HashMap<BufferKey, Arc<Resident>>,
    /// The buffers of each mesh of the frame last uploaded, in the order of [`Frame::meshes`].
    order: Vec<BufferKey>,
    /// Those that wait for another frame ([`BUDGET`]).
    waiting: HashSet<BufferKey>,
    boxes: Boxes,
    rows: RowTexture,
    /// The last frame of a large scene.
    kept: Kept<Drawn>,
    copy: Once<Program<CopyUniforms>>,
    empty: Once<glow::VertexArray>,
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

impl Drop for Gpu {
    /// Hands every GL object to the next paint on the same context. Runs once the view
    /// and the paint callbacks that shared this `Gpu` are gone. The buffers of the meshes do so
    /// themselves.
    fn drop(&mut self) {
        let Some(context) = self.context.take() else {
            return;
        };
        let slices = self.slices.drain().map(|(_, s)| Orphan::Buffer(s.ebo));
        let program = self.program.take().map(|p| Orphan::Program(p.handle));
        let copy = self.copy.take().map(|p| Orphan::Program(p.handle));
        let empty = self.empty.take().map(Orphan::Array);
        let textures = [self.rows.texture.take(), self.kept.take_picture()];
        let textures = textures.into_iter().flatten().map(Orphan::Texture);
        abandon(
            &context,
            slices
                .chain(program)
                .chain(copy)
                .chain(empty)
                .chain(textures),
        );
    }
}

const VS: &str = include_str!("scene.vert");

const FS: &str = concat!(include_str!("clip.glsl"), include_str!("scene.frag"));

impl Gpu {
    /// Bytes of the vertices and indices that this view uses. Another view may use the same.
    pub(super) fn scene_size(&self) -> usize {
        let slices = self.slices.values().map(|s| s.count as usize * 4);
        let meshes = self.buffers.values().map(|m| m.size());
        meshes.chain(slices).sum::<usize>() + size_of_val(self.rows.rows.as_slice())
    }

    /// The shaders do not build here, so the view stays empty.
    pub(super) fn is_refused(&self) -> bool {
        self.program.is_refused()
    }

    /// As after a driver that did not build them.
    #[cfg(test)]
    pub(super) fn refuse(&mut self) {
        self.program.get_or(|| None);
    }

    /// Whether meshes are still to be uploaded, which needs another frame.
    pub(super) fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Makes the lists of triangles and edges that `draws` need beside the buffers of their meshes. What
    /// the driver has no room for is not drawn.
    fn prepare(&mut self, gl: &glow::Context, draws: &[Draw<'_>]) {
        // Not into a vertex array that is bound.
        unsafe { gl.bind_vertex_array(None) };
        for draw in draws {
            if draw.shading == Shading::Lines {
                if let Some(mesh) = self.buffers.get(&BufferKey::of(draw.mesh)) {
                    mesh.make_lines(gl, draw.mesh);
                }
            } else if let Some(list) = &draw.indices
                && let Entry::Vacant(place) = self.slices.entry(address(list))
                && let Some(ebo) =
                    filled(gl, glow::ELEMENT_ARRAY_BUFFER, bytemuck::cast_slice(list))
            {
                self.uploaded += 4 * list.len() as u64;
                place.insert(Slice {
                    list: Arc::downgrade(list),
                    ebo,
                    count: list.len() as i32,
                });
            }
        }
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

    /// Starts afresh on another context.
    fn adopt(&mut self, context: &ContextId) {
        adopt(self, context, |g| &mut g.context);
    }

    /// Brings the buffers up to what a frame shows, as far as [`BUDGET`] allows.
    fn upload(&mut self, gl: &Arc<glow::Context>, context: &ContextId, frame: &Frame<'_>) {
        let generation = (
            frame.data.generation(),
            frame.net.map_or(0, super::Scene3dData::generation),
        );
        // Meshes can be edited in place, so the generations alone do not tell.
        let is_known = self.generation == generation
            && !self.is_waiting()
            && frame
                .meshes()
                .map(BufferKey::of)
                .eq(self.order.iter().copied());
        if is_known {
            return;
        }
        // The overlay and the cut faces have their own buffers, so changing the highlighted net
        // or moving a plane uploads only theirs and keeps the board's resident.
        let meshes: Vec<&CpuMesh> = frame.meshes().collect();
        let plan = upload_plan(meshes.iter().copied(), |k| self.buffers.contains_key(k));
        // Let go of what the new scene no longer uses: a layer filter or a replaced
        // scene drops meshes, progressive snapshots keep the earlier ones.
        self.buffers.retain(|key, _| plan.keep.contains(key));
        self.boxes.retain(&plan.keep);
        free_orphans(gl);
        let mut missing = Vec::new();
        for i in plan.create {
            let key = plan.order[i];
            match Resident::find(context, key) {
                Some(mesh) => {
                    self.buffers.insert(key, mesh);
                }
                None => missing.push(meshes[i]),
            }
        }
        let sizes: Vec<usize> = missing.iter().map(|m| bytes_of(m)).collect();
        self.waiting = missing.iter().map(|m| BufferKey::of(m)).collect();
        for i in affordable(&sizes) {
            let key = BufferKey::of(missing[i]);
            self.waiting.remove(&key);
            // A failed upload leaves its meshes undrawn; the rest still draw.
            if let Some(mesh) = Resident::new(gl, context, missing[i]) {
                self.uploaded += sizes[i] as u64;
                self.buffers.insert(key, mesh);
            }
        }
        self.order = plan.order;
        self.generation = generation;
    }

    fn draw(
        &self,
        gl: &glow::Context,
        state: &mut State,
        vp: &[f32; 16],
        draws: &[Draw<'_>],
        batches: &[Batch],
    ) {
        for batch in batches {
            let draw = &draws[batch.draw];
            let Some(mesh) = self.buffers.get(&BufferKey::of(draw.mesh)) else {
                continue;
            };
            let has_lines = draw.shading == Shading::Lines;
            // Triangles other than all of the mesh, or edges in their place.
            let part = if has_lines {
                mesh.lines()
            } else {
                let slice = |list| self.slices.get(&address(list));
                draw.indices
                    .as_ref()
                    .and_then(slice)
                    .map(|s| (s.ebo, s.count))
            };
            let is_whole = !has_lines && draw.indices.is_none();
            let Some(Program { at, .. }) = self.program.get() else {
                return;
            };
            if part.is_none() && !is_whole {
                continue;
            }
            state.set(gl, at, &draw.setting);
            state.show(gl, batch.sides, draw.setting.is_mirrored);
            state.bind(gl, mesh.surface.vao);
            if is_whole && !mesh.chunks.is_empty() {
                // Each copy has other parts in view.
                for row in batch.first..batch.first + batch.count {
                    let Some(transform) = self.rows.rows.get(row as usize).map(transform_of) else {
                        continue;
                    };
                    state.start_at(gl, at, row);
                    for (first, count) in in_view(&mesh.chunks, vp, &transform) {
                        let (first, count) = (4 * first as i32, count as i32);
                        let kind = glow::UNSIGNED_INT;
                        unsafe {
                            gl.draw_elements_instanced(glow::TRIANGLES, count, kind, first, 1);
                        }
                    }
                }
                continue;
            }
            state.start_at(gl, at, batch.first);
            let count = part.map_or(mesh.surface.count, |(_, count)| count);
            let mode = if has_lines {
                glow::LINES
            } else {
                glow::TRIANGLES
            };
            unsafe {
                if let Some((buffer, _)) = part {
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffer));
                }
                let copies = batch.count as i32;
                gl.draw_elements_instanced(mode, count, glow::UNSIGNED_INT, 0, copies);
                if part.is_some() {
                    // The vertex array remembers its index buffer: give it all triangles back.
                    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, mesh.triangles());
                }
            }
        }
    }

    /// Puts the program of the scene to use again after something else was drawn.
    fn resume(&self, gl: &glow::Context, state: &mut State) {
        state.disturbed();
        if let Some(program) = self.program.get() {
            unsafe {
                gl.use_program(Some(program.handle));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, self.rows.texture);
                gl.disable(glow::POLYGON_OFFSET_FILL);
                gl.depth_func(glow::LEQUAL);
            }
        }
    }

    /// Draws the fields with their arrows and lines.
    fn paint_fields(&mut self, gl: &Arc<glow::Context>, frame: &Frame<'_>) {
        let (fields, vectors) = (frame.fields, frame.vectors);
        let mut draws = fields.draws(frame.data, frame.filter, frame.eye.at);
        // They come with their mesh, in the buffers of the scene.
        draws.retain(|d| !self.waiting.contains(&BufferKey::of(d.mesh)));
        let buffers = &self.buffers;
        let resident = |m: &CpuMesh| {
            let mesh = buffers.get(&BufferKey::of(m))?;
            Some((mesh.surface.vao, mesh.surface.count))
        };
        let (vp, density) = (&frame.eye.vp, fields.density);
        self.fields.paint(gl, &draws, vp, density, false, resident);
        // As a field does, arrows and lines lie under what is see-through.
        let below = vectors.layers(false);
        self.vectors.paint(gl, &below, &vectors.sight, density);
        for (marks, sight) in vectors.marks.parts() {
            self.vectors.paint(gl, &marks, sight, density);
        }
    }

    pub(super) fn paint(
        &mut self,
        gl: &Arc<glow::Context>,
        viewport: &ViewportInPixels,
        frame: &Frame<'_>,
    ) {
        free_orphans(gl);
        crate::canvas::gpu::sweep(gl);
        let context = ContextId::of(gl);
        self.adopt(&context);
        let made = self
            .program
            .get_or(|| Program::new(gl, "3D", [VS, FS], &["a_pos", "a_normal"]));
        if made.is_none() {
            return;
        }
        self.upload(gl, &context, frame);
        self.sweep_slices(gl);
        let eye = &frame.eye;
        // While the scene is coloured by material the buffers of the fields wait as they are.
        let has_fields = frame.fields.materials.is_none();
        let vectors = frame.vectors.all();
        if has_fields {
            self.vectors.begin(gl, &vectors);
        }
        let mut draws = draw::draws(frame, &mut self.boxes);
        leave_out(frame, &mut draws, &mut self.boxes);
        let marked = draw::marked(frame);
        self.prepare(gl, &draws);
        for list in &marked {
            self.prepare(gl, list);
        }
        let steps = see_through(&draws, eye.at, &mut self.boxes);
        let mut batches = Batches::default();
        let passes = [
            (Pass::Opaque, batches.opaque(&draws)),
            (Pass::Film, batches.blended(&draws, &steps, Pass::Film)),
            (Pass::Light, batches.lights(&draws)),
            (
                Pass::Translucent,
                batches.blended(&draws, &steps, Pass::Translucent),
            ),
        ];
        let over = marked.into_iter().map(|list| {
            let batches = batches.opaque(&list);
            (list, batches)
        });
        let over = over.collect();
        let calls = Calls {
            draws,
            passes,
            over,
        };
        if self.rows.fill(gl, batches.rows).is_none() {
            return;
        }
        // Fields, arrows and lines have much that a picture depends on, and a scene that is still coming changes.
        let is_plain = vectors.is_empty()
            && (!has_fields
                || frame
                    .fields
                    .draws(frame.data, frame.filter, eye.at)
                    .is_empty());
        if self.is_waiting() || !is_plain || calls.triangles() < WORTH_KEEPING {
            if let Some(picture) = self.kept.take_picture() {
                unsafe { gl.delete_texture(picture) };
            }
            return self.render(gl, frame, &calls);
        }
        let drawn = Drawn {
            size: (viewport.width_px, viewport.height_px),
            eye: *eye,
            rows: self.rows.serial,
            uploaded: self.uploaded,
            calls: (calls.all())
                .map(|(step, draw, batch)| Call {
                    step,
                    mesh: BufferKey::of(draw.mesh),
                    list: draw.indices.as_ref().map(address),
                    shading: draw.shading,
                    setting: draw.setting,
                    batch: batch.clone(),
                })
                .collect(),
        };
        let old = |picture| unsafe { gl.delete_texture(picture) };
        let mut kept = std::mem::take(&mut self.kept);
        let has_picture = match kept.step(drawn, old) {
            Step::Draw => false,
            Step::Keep => kept.keep(gl, viewport, |_| self.render(gl, frame, &calls)),
            Step::Show => true,
        };
        let picture = kept.picture().filter(|_| has_picture);
        self.kept = kept;
        if !picture.is_some_and(|picture| self.show(gl, picture)) {
            self.render(gl, frame, &calls);
        }
    }

    /// Draws a picture over the whole view. `false` when the driver refuses the shaders for it.
    fn show(&mut self, gl: &glow::Context, picture: glow::Texture) -> bool {
        let made = self
            .copy
            .get_or(|| Program::new(gl, "3D copy", [COMPOSITE_VS, COPY_FS], &[]));
        let Some(Program { handle, at }) = made else {
            return false;
        };
        let Some(&empty) = self
            .empty
            .get_or(|| unsafe { gl.create_vertex_array().ok() })
        else {
            return false;
        };
        unsafe {
            gl.use_program(Some(*handle));
            gl.uniform_4_f32(at.area.as_ref(), 0.0, 0.0, 1.0, 1.0);
            gl.uniform_1_i32(at.picture.as_ref(), 0);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(picture));
            gl.bind_vertex_array(Some(empty));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        true
    }

    /// Draws the scene into the framebuffer in use.
    fn render(&mut self, gl: &Arc<glow::Context>, frame: &Frame<'_>, calls: &Calls<'_>) {
        let (fields, eye) = (frame.fields, &frame.eye);
        let has_fields = fields.materials.is_none();
        let Some(Program { handle, at }) = self.program.get() else {
            return;
        };
        let mut state = State::default();
        unsafe {
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(true);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.disable(glow::BLEND);
            gl.use_program(Some(*handle));
            gl.uniform_matrix_4_f32_slice(at.vp.as_ref(), false, &eye.vp);
            gl.uniform_3_f32_slice(at.view.as_ref(), &eye.forward);
            gl.uniform_3_f32_slice(at.eye.as_ref(), &eye.at);
            gl.uniform_1_i32(at.rows.as_ref(), 0);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, self.rows.texture);
        }
        // A field covers opaque surfaces and lies under see-through ones. When it is
        // seen through the board, it is drawn last and hidden by nothing else.
        let through = fields.surroundings == Surroundings::Through;
        let last = if through {
            Pass::Translucent
        } else {
            Pass::Opaque
        };
        for (pass, batches) in &calls.passes {
            unsafe {
                match pass {
                    Pass::Opaque => {}
                    Pass::Film => gl.enable(glow::BLEND),
                    Pass::Light | Pass::Translucent => gl.depth_mask(false),
                }
            }
            self.draw(gl, &mut state, &eye.vp, &calls.draws, batches);
            if *pass == last && has_fields {
                self.resume(gl, &mut state);
                if through {
                    unsafe {
                        gl.depth_mask(true);
                        gl.clear(glow::DEPTH_BUFFER_BIT);
                    }
                }
                self.paint_fields(gl, frame);
                self.resume(gl, &mut state);
            }
        }
        unsafe { gl.depth_mask(true) };
        for (list, batches) in &calls.over {
            unsafe { gl.clear(glow::DEPTH_BUFFER_BIT) };
            if list.iter().any(|d| d.opacity < 1.0) {
                // The depth of the nearest surface first, so that nothing of the list behind it is blended too.
                unsafe { gl.color_mask(false, false, false, false) };
                self.draw(gl, &mut state, &eye.vp, list, batches);
                unsafe { gl.color_mask(true, true, true, true) };
            }
            self.draw(gl, &mut state, &eye.vp, list, batches);
        }
        self.resume(gl, &mut state);
        unsafe { gl.disable(glow::CULL_FACE) };
        let above = frame.vectors.layers(true);
        if !above.is_empty() {
            unsafe { gl.clear(glow::DEPTH_BUFFER_BIT) };
            let sight = &frame.vectors.sight;
            self.vectors.paint(gl, &above, sight, fields.density);
        }
        unsafe {
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.disable(glow::DEPTH_TEST);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::fixture::mesh;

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

    /// PV-V3D-1.6
    #[test]
    fn one_frame_uploads_the_largest_meshes_that_its_budget_holds() {
        let part = BUDGET / 4;
        assert_eq!(affordable(&[]), [0; 0]);
        assert_eq!(affordable(&[1, part, 2]), [1, 2, 0]);
        assert_eq!(
            affordable(&[part, 3 * part, 2 * part, 1]),
            [1, 0],
            "as many as fit"
        );
        assert_eq!(
            affordable(&[1, 5 * part]),
            [1],
            "one that is larger goes alone"
        );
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
    use super::super::fixture::mesh;
    use super::super::store::take_orphans;
    use super::super::store::tests::{id, pretend};
    use super::{
        Arc, BufferKey, ContextId, FieldGpu, Gpu, Once, Orphan, Program, SceneUniforms, glow,
    };
    use crate::glsl::Uniforms as _;

    fn program(n: u32) -> Once<Program<SceneUniforms>> {
        Once::Made(Program {
            handle: glow::NativeProgram(id(n)),
            at: SceneUniforms::of(&|_| None),
        })
    }

    #[test]
    fn a_view_on_a_new_context_starts_afresh_and_frees_nothing_there() {
        // Stand-ins for two GL contexts.
        let (first, second) = (Arc::new(1_u8), Arc::new(2_u8));
        let painted = |context: &Arc<u8>| {
            let mut gpu = Gpu::default();
            gpu.adopt(&ContextId::of(context));
            gpu.program = program(7);
            gpu.generation = (3, 0);
            gpu
        };
        let mut gpu = painted(&first);
        gpu.adopt(&ContextId::of(&first));
        assert!(
            gpu.program.get().is_some(),
            "the same context keeps its objects"
        );
        gpu.adopt(&ContextId::of(&second));
        assert!(gpu.program.get().is_none());
        assert_eq!(gpu.generation, (0, 0));
        gpu.refuse();
        gpu.adopt(&ContextId::of(&first));
        assert!(!gpu.is_refused(), "another context may build them");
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
            gpu.adopt(&context);
            gpu.program = program(1);
            gpu.rows.texture = Some(glow::NativeTexture(id(1)));
            gpu.empty = Once::Made(glow::NativeVertexArray(id(9)));
            gpu.fields = FieldGpu::pretend(&context, id(round + 2));
            let mesh = mesh(None, 0.0);
            let kept = pretend(&context, &mesh, 1);
            gpu.buffers.insert(BufferKey::of(&mesh), kept);
            drop(gpu);
            // What `free_orphans` takes at the start of the paint of another view: also the array, the
            // three buffers of the mesh, and the texture of the rows.
            let left = take_orphans(&context);
            assert!(left.contains(&Orphan::Array(glow::NativeVertexArray(id(9)))));
            assert_eq!(left.len(), 7 + FieldGpu::PRETENDED, "{round}");
            assert_eq!(take_orphans(&context), []);
        }
        // A view that was never painted made nothing and hands nothing over.
        drop(Gpu::default());
        assert_eq!(take_orphans(&context), []);
    }
}
