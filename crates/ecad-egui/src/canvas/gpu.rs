//! Layer meshes kept on the GPU (glow). Each prepared layer is uploaded once in world
//! millimetres; panning, zooming, hovering and fading change only shader uniforms, so a frame
//! costs a few draw calls instead of re-projecting and re-uploading every vertex.
//!
//! A board layer that is drawn as one coat (copper, and any layer that is translucent or has
//! cut-outs) is not merged on the CPU. Its items are drawn in order into an offscreen target
//! with blending off, so each pixel keeps the last ink that covered it and a clear item
//! writes transparency. The target is then composited once, with the layer's fade, the same
//! way as a coat merged on the CPU: overlaps are not blended twice and cut-outs show the
//! layers beneath.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use ecad_draw::tess::{Mesh2, resolve_fill};
use ecad_draw::{Item, Prim, Rgba, TextFont};
use egui::{Color32, Rect};

use super::Tint;
use crate::camera::Camera2d;
use crate::glsl::ContextId;

/// Net value of a vertex that belongs to no net.
const NO_NET: f32 = -1.0;
/// Net value of a vertex of a clear item: kept in every pass, it erases what is beneath.
const CLEAR: f32 = -2.0;

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// One vertex as the GPU reads it: world position, premultiplied colour and net.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuVertex {
    pos: [f32; 2],
    color: [u8; 4],
    net: f32,
}

/// Areas with at least this many outline points are not triangulated on a coat: the GPU
/// fills them with the stencil buffer instead. Large pours with thousands of antipads cost
/// earcut tens of milliseconds each; the stencil fill costs nothing to prepare.
const STENCIL_FILL_POINTS: usize = 256;

/// A range of the index buffer, drawn in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Plain triangles: `(first index, index count)`.
    Tris(u32, u32),
    /// An even-odd area: a fan per ring, counted in the stencil buffer, then a cover
    /// quad painted where the count is odd.
    Stencil { fan: (u32, u32), cover: (u32, u32) },
}

/// A layer's triangles in world millimetres, ready for upload.
pub(super) struct GpuMesh {
    id: u64,
    vertices: Vec<GpuVertex>,
    indices: Vec<u32>,
    /// The index buffer in drawing order.
    runs: Vec<Run>,
    /// Drawn into the offscreen target and composited as one coat.
    planar: bool,
    /// The nets with artwork in the mesh, ascending.
    nets: Vec<usize>,
}

impl std::fmt::Debug for GpuMesh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuMesh")
            .field("id", &self.id)
            .field("vertices", &self.vertices.len())
            .field("triangles", &(self.indices.len() / 3))
            .field("runs", &self.runs.len())
            .field("planar", &self.planar)
            .field("nets", &self.nets.len())
            .finish()
    }
}

impl GpuMesh {
    pub(super) fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Whether any of the nets of `mask` has artwork in this mesh.
    pub(super) fn has_any(&self, mask: &NetMask) -> bool {
        mask.nets.iter().any(|n| self.nets.binary_search(n).is_ok())
    }

    fn new(planar: bool) -> Self {
        Self {
            id: next_id(),
            vertices: Vec::new(),
            indices: Vec::new(),
            runs: Vec::new(),
            planar,
            nets: Vec::new(),
        }
    }

    fn push(&mut self, mesh: &Mesh2, color: Color32, net: f32) {
        let first = self.vertices.len() as u32;
        let color = color.to_array();
        self.vertices.extend(
            mesh.positions
                .iter()
                .map(|&pos| GpuVertex { pos, color, net }),
        );
        let start = self.indices.len() as u32;
        self.indices.extend(mesh.indices.iter().map(|i| first + i));
        let added = self.indices.len() as u32 - start;
        match self.runs.last_mut() {
            Some(Run::Tris(_, count)) => *count += added,
            _ => self.runs.push(Run::Tris(start, added)),
        }
    }

    /// Adds an area as stencil fans and a cover quad (see [`Run::Stencil`]).
    fn push_stencil(&mut self, rings: &[Vec<ecad_draw::Pt>], color: Color32, net: f32) {
        let color = color.to_array();
        let fan_start = self.indices.len() as u32;
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for ring in rings.iter().filter(|r| r.len() >= 3) {
            let first = self.vertices.len() as u32;
            for &pos in ring {
                lo = [lo[0].min(pos[0]), lo[1].min(pos[1])];
                hi = [hi[0].max(pos[0]), hi[1].max(pos[1])];
                self.vertices.push(GpuVertex { pos, color, net });
            }
            for i in 1..ring.len() as u32 - 1 {
                self.indices.extend([first, first + i, first + i + 1]);
            }
        }
        let fan = (fan_start, self.indices.len() as u32 - fan_start);
        if fan.1 == 0 {
            return;
        }
        let first = self.vertices.len() as u32;
        for pos in [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]] {
            self.vertices.push(GpuVertex { pos, color, net });
        }
        let cover_start = self.indices.len() as u32;
        self.indices
            .extend([first, first + 1, first + 2, first, first + 2, first + 3]);
        self.runs.push(Run::Stencil {
            fan,
            cover: (cover_start, 6),
        });
    }

    /// The items that `keep` accepts, each tessellated on its own in drawing
    /// order. Nothing is merged: the overlap of two items is resolved by the GPU.
    ///
    /// On a `planar` layer the colours follow [`Mesh2::board_layer`]: authored ink takes the
    /// layer's opacity too, and clear items are kept as transparent erasers.
    pub(super) fn layer(
        items: &[Item],
        layer_color: Rgba,
        planar: bool,
        keep: impl Fn(&Item) -> bool,
    ) -> Self {
        let mut out = Self::new(planar);
        let mut scratch = Mesh2::default();
        for it in items {
            if !keep(it) || (it.clear && !planar) {
                continue;
            }
            scratch.positions.clear();
            scratch.colors.clear();
            scratch.indices.clear();
            let base = it.color.unwrap_or(layer_color);
            let stencil = match &it.prim {
                Prim::Fill { rings } if planar => {
                    let points = rings.iter().map(Vec::len).sum::<usize>();
                    let finite = rings.iter().flatten().flatten().all(|v| v.is_finite());
                    // The stencil counts even-odd: rings that cross are made plain first.
                    (points >= STENCIL_FILL_POINTS && finite)
                        .then(|| resolve_fill(rings).unwrap_or_else(|| vec![rings.clone()]))
                }
                _ => None,
            };
            if stencil.is_none() {
                scratch.add(&it.prim, base);
                if scratch.indices.is_empty() {
                    continue;
                }
            }
            let (color, net) = if it.clear {
                (Color32::TRANSPARENT, CLEAR)
            } else if planar {
                let ink = it.color.map_or(layer_color, |ink| {
                    let alpha = u16::from(ink.0[3]) * u16::from(layer_color.0[3]);
                    ink.with_alpha(((alpha + 127) / 255) as u8)
                });
                (c32(ink), net_of(it))
            } else {
                (c32(base), net_of(it))
            };
            if let Some(n) = it.net.filter(|_| !it.clear) {
                out.nets.push(n);
            }
            match stencil {
                Some(shapes) => {
                    for rings in &shapes {
                        out.push_stencil(rings, color, net);
                    }
                }
                None => out.push(&scratch, color, net),
            }
        }
        out.nets.sort_unstable();
        out.nets.dedup();
        out
    }

    /// A finished mesh in one colour per vertex, with no nets (the substrate).
    pub(super) fn plain(mesh: &Mesh2) -> Self {
        let mut out = Self::new(false);
        let first = 0;
        out.vertices.extend(
            mesh.positions
                .iter()
                .zip(&mesh.colors)
                .map(|(&pos, &c)| GpuVertex {
                    pos,
                    color: c32(c).to_array(),
                    net: NO_NET,
                }),
        );
        out.indices.extend(mesh.indices.iter().map(|i| first + i));
        out.runs.push(Run::Tris(0, out.indices.len() as u32));
        out
    }
}

fn net_of(it: &Item) -> f32 {
    // Net ids beyond 2^24 lose precision in a float; no board has that many nets.
    it.net.map_or(NO_NET, |n| n as f32)
}

fn c32(c: Rgba) -> Color32 {
    let [r, g, b, a] = c.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

/// Whether a layer item goes into the GPU layer mesh: everything but outline-font text and
/// images, which egui draws.
pub(super) fn on_gpu(it: &Item) -> bool {
    match &it.prim {
        Prim::Text { font, .. } => matches!(font, TextFont::Stroke),
        Prim::Image { .. } => false,
        _ => true,
    }
}

/// The highlighted nets as a lookup table for the vertex shader.
pub(super) struct NetMask {
    id: u64,
    nets: BTreeSet<usize>,
    /// One byte per net id, 255 when highlighted.
    table: Vec<u8>,
}

/// Net ids from here on are not told apart by the `f32` a vertex carries ([`net_of`]), so the
/// table never grows past it.
const MAX_NET_ID: usize = 1 << 24;

impl NetMask {
    /// The table of `nets` for a drawing whose largest net id is `max_net`: no artwork has a
    /// larger id, so a larger one takes no room.
    pub(super) fn new(nets: &BTreeSet<usize>, max_net: Option<usize>) -> Self {
        let mut table = vec![0; 1];
        let end = max_net.map_or(0, |n| n.min(MAX_NET_ID - 1) + 1);
        for &n in nets.range(..end) {
            table.resize(n + 1, 0);
            table[n] = 255;
        }
        Self {
            id: next_id(),
            nets: nets.clone(),
            table,
        }
    }

    pub(super) fn is_for(&self, nets: &BTreeSet<usize>) -> bool {
        &self.nets == nets
    }
}

/// One draw of a layer mesh.
pub(super) struct Draw {
    pub mesh: Arc<GpuMesh>,
    /// World point at the centre of the view.
    pub center: [f32; 2],
    /// Normalised device units per millimetre in x and y (x negative when mirrored).
    pub scale: [f32; 2],
    pub tint: Tint,
    /// Draw only the items on these nets (and the clear items that erase them).
    pub only: Option<Arc<NetMask>>,
    /// Set when the context refuses the shaders or another object the layers need: the view then draws its
    /// layers on the CPU.
    pub failed: Arc<AtomicBool>,
}

impl Draw {
    pub(super) fn new(
        mesh: Arc<GpuMesh>,
        cam: &Camera2d,
        rect: Rect,
        tint: Tint,
        only: Option<Arc<NetMask>>,
        failed: Arc<AtomicBool>,
    ) -> Self {
        let sx = cam.scale * 2.0 / rect.width();
        let sy = cam.scale * 2.0 / rect.height();
        Self {
            mesh,
            center: cam.center,
            scale: [if cam.mirrored { -sx } else { sx }, sy],
            tint,
            only,
            failed,
        }
    }

    /// The paint callback that draws this mesh over `rect`.
    pub(super) fn shape(self, rect: Rect) -> egui::Shape {
        let cb = egui_glow::CallbackFn::new(move |info, painter| {
            if let Ok(mut contexts) = SHARED.lock()
                && !of_context(&mut contexts, &ContextId::of(painter.gl())).paint(
                    painter.gl(),
                    &info,
                    &self,
                )
            {
                self.failed.store(true, Ordering::Relaxed);
            }
        });
        egui::Shape::Callback(egui::PaintCallback {
            rect,
            callback: Arc::new(cb),
        })
    }
}

/// GL resources shared by the 2D views of each context. Buffers live as long as the mesh
/// they were made from; the next paint frees those of dropped meshes, so switching
/// documents or closing a view does not leak them.
static SHARED: Mutex<Vec<(ContextId, gl::Gpu2d)>> = Mutex::new(Vec::new());

/// What `context` has. A new one takes the place of those that are gone, whose resources went with them.
fn of_context<'a, T: Default>(
    contexts: &'a mut Vec<(ContextId, T)>,
    context: &ContextId,
) -> &'a mut T {
    let at = contexts.iter().position(|(c, _)| c == context);
    let at = at.unwrap_or_else(|| {
        contexts.retain(|(c, _)| c.is_alive());
        contexts.push((context.clone(), T::default()));
        contexts.len() - 1
    });
    &mut contexts[at].1
}

/// Frees what dropped 2D drawings left in `gl`: a host that shows only the 3D view from now on
/// has no 2D paint that would.
pub(crate) fn sweep(gl: &Arc<egui_glow::glow::Context>) {
    if let Ok(mut contexts) = SHARED.lock() {
        let context = ContextId::of(gl);
        if let Some((_, g)) = contexts.iter_mut().find(|(c, _)| *c == context) {
            g.sweep_all(gl);
        }
    }
}

/// A layer target can serve all views of the same pixel size. The failure flag already
/// travels with every draw and identifies a view without keeping it alive.
struct SharedTarget<T> {
    size: (i32, i32),
    users: Vec<Weak<AtomicBool>>,
    value: T,
}

fn target_for<'a, T>(
    targets: &'a mut Vec<SharedTarget<T>>,
    view: &Arc<AtomicBool>,
    size: (i32, i32),
    make: impl FnOnce() -> Option<T>,
    mut free: impl FnMut(&T),
) -> Option<&'a T> {
    let user = Arc::downgrade(view);
    targets.retain_mut(|t| {
        t.users
            .retain(|u| u.strong_count() != 0 && !u.ptr_eq(&user));
        if t.users.is_empty() && t.size != size {
            free(&t.value);
            return false;
        }
        true
    });
    if let Some(i) = targets.iter().position(|t| t.size == size) {
        targets[i].users.push(user);
        return Some(&targets[i].value);
    }
    targets.push(SharedTarget {
        size,
        users: vec![user],
        value: make()?,
    });
    targets.last().map(|t| &t.value)
}

#[expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]
mod gl {
    //! OpenGL calls. glow's calls are `unsafe` because they talk to the driver directly.

    use super::{
        AtomicBool, Draw, GpuMesh, GpuVertex, HashMap, Run, SharedTarget, Weak, target_for,
    };
    use egui_glow::glow::{self, HasContext as _};
    use std::sync::Arc;

    const INK_VS: &str = r"
in vec2 a_pos;
in vec4 a_color;
in float a_net;
uniform vec2 u_center;
uniform vec2 u_scale;
uniform int u_only;
uniform highp sampler2D u_nets;
uniform int u_nets_width;
uniform int u_nets_len;
out vec4 v_color;
void main() {
    bool keep = true;
    if (u_only == 1 && a_net != -2.0) {
        int n = int(a_net);
        keep = a_net >= 0.0 && n < u_nets_len
            && texelFetch(u_nets, ivec2(n % u_nets_width, n / u_nets_width), 0).r > 0.5;
    }
    // Every vertex of a triangle has the same net, so a dropped triangle is dropped whole.
    gl_Position = keep ? vec4((a_pos - u_center) * u_scale, 0.0, 1.0) : vec4(2.0, 2.0, 2.0, 1.0);
    v_color = a_color;
}
";

    const TINT: &str = r"
uniform vec4 u_dim;
uniform float u_alpha;
// Tint::apply: dim towards the background at the ink's own coverage, then fade.
vec4 tint(vec4 c) {
    vec3 rgb = min(c.rgb * u_dim.a + u_dim.rgb * c.a * (1.0 - u_dim.a), vec3(c.a));
    return vec4(rgb, c.a) * u_alpha;
}
";

    const INK_FS: &str = r"
in vec4 v_color;
out vec4 out_color;
void main() {
    out_color = tint(v_color);
}
";

    const COMPOSITE_VS: &str = r"
out vec2 v_uv;
void main() {
    // One triangle covering the viewport.
    vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    v_uv = p;
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}
";

    const COMPOSITE_FS: &str = r"
in vec2 v_uv;
uniform sampler2D u_layer;
out vec4 out_color;
void main() {
    out_color = tint(texture(u_layer, v_uv));
}
";

    struct Uploaded {
        mesh: Weak<GpuMesh>,
        vao: glow::VertexArray,
        vbo: glow::Buffer,
        ebo: glow::Buffer,
        count: i32,
    }

    struct Programs {
        ink: glow::Program,
        composite: glow::Program,
        /// An empty vertex array for the attribute-less composite triangle.
        empty: glow::VertexArray,
    }

    /// The offscreen target of a coat: a colour buffer with a stencil, multisampled where
    /// the driver allows, resolved into a texture.
    struct Target {
        /// Where the coat is drawn: the multisampled framebuffer, or `resolve` itself.
        draw: glow::Framebuffer,
        renderbuffers: Vec<glow::Renderbuffer>,
        resolve: glow::Framebuffer,
        texture: glow::Texture,
    }

    #[derive(Default)]
    pub(super) struct Gpu2d {
        programs: Option<Programs>,
        failed: bool,
        buffers: HashMap<u64, Uploaded>,
        targets: Vec<SharedTarget<Target>>,
        nets: Option<(u64, glow::Texture, i32, i32)>,
    }

    // SAFETY: raw GL handles are plain integers or JS objects owned by the one GL context; they are
    // only touched from paint callbacks, on the thread that owns the context.
    unsafe impl Send for Gpu2d {}

    /// A renderbuffer of `format` with `samples` (0 for none).
    unsafe fn renderbuffer(
        gl: &glow::Context,
        samples: i32,
        format: u32,
        size: (i32, i32),
    ) -> Option<glow::Renderbuffer> {
        unsafe {
            let rb = gl.create_renderbuffer().ok()?;
            gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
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
            Some(rb)
        }
    }

    unsafe fn delete_target(gl: &glow::Context, t: &Target) {
        unsafe {
            if t.draw != t.resolve {
                gl.delete_framebuffer(t.draw);
            }
            for &rb in &t.renderbuffers {
                gl.delete_renderbuffer(rb);
            }
            gl.delete_framebuffer(t.resolve);
            gl.delete_texture(t.texture);
        }
    }

    /// Makes the target of a coat and leaves one of its framebuffers bound. `None`, with nothing left
    /// behind, when the driver refuses it.
    unsafe fn make_target(gl: &glow::Context, size: (i32, i32)) -> Option<Target> {
        unsafe {
            let texture = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
            for (p, v) in [
                (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
            }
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
            // Coats are anti-aliased like the rest of the scene: four samples where the
            // driver offers them, else one sample with a stencil on the texture itself.
            let samples = gl.get_parameter_i32(glow::MAX_SAMPLES).clamp(0, 4);
            if samples > 1
                && let Ok(fb) = gl.create_framebuffer()
            {
                let color = renderbuffer(gl, samples, glow::RGBA8, size);
                let stencil = renderbuffer(gl, samples, glow::DEPTH24_STENCIL8, size);
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
                if let (Some(c), Some(st)) = (color, stencil) {
                    gl.framebuffer_renderbuffer(
                        glow::FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::RENDERBUFFER,
                        Some(c),
                    );
                    gl.framebuffer_renderbuffer(
                        glow::FRAMEBUFFER,
                        glow::DEPTH_STENCIL_ATTACHMENT,
                        glow::RENDERBUFFER,
                        Some(st),
                    );
                    if gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE
                    {
                        return Some(Target {
                            draw: fb,
                            renderbuffers: vec![c, st],
                            resolve,
                            texture,
                        });
                    }
                }
                gl.delete_framebuffer(fb);
                for rb in [color, stencil].into_iter().flatten() {
                    gl.delete_renderbuffer(rb);
                }
            }
            let stencil = renderbuffer(gl, 0, glow::DEPTH24_STENCIL8, size);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(resolve));
            if let Some(st) = stencil {
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    glow::DEPTH_STENCIL_ATTACHMENT,
                    glow::RENDERBUFFER,
                    Some(st),
                );
            }
            let complete = stencil.is_some()
                && gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            let target = Target {
                draw: resolve,
                renderbuffers: stencil.into_iter().collect(),
                resolve,
                texture,
            };
            if !complete {
                log::warn!("2D: no offscreen target of {} x {} pixels", size.0, size.1);
                delete_target(gl, &target);
                return None;
            }
            Some(target)
        }
    }

    impl Gpu2d {
        fn programs(&mut self, gl: &glow::Context) -> Option<&Programs> {
            if self.failed {
                return None;
            }
            if self.programs.is_none() {
                let ink = crate::glsl::compile(
                    gl,
                    "2D",
                    INK_VS,
                    &format!("{TINT}{INK_FS}"),
                    &["a_pos", "a_color", "a_net"],
                );
                let composite = crate::glsl::compile(
                    gl,
                    "2D",
                    COMPOSITE_VS,
                    &format!("{TINT}{COMPOSITE_FS}"),
                    &[],
                );
                let empty = unsafe { gl.create_vertex_array().ok() };
                let (Some(ink), Some(composite), Some(empty)) = (ink, composite, empty) else {
                    // Free the parts that were made: they are never used.
                    unsafe {
                        ink.into_iter()
                            .chain(composite)
                            .for_each(|p| gl.delete_program(p));
                        if let Some(vao) = empty {
                            gl.delete_vertex_array(vao);
                        }
                    }
                    self.failed = true;
                    return None;
                };
                self.programs = Some(Programs {
                    ink,
                    composite,
                    empty,
                });
            }
            self.programs.as_ref()
        }

        /// [`Self::sweep`] from outside a 2D paint. The offscreen targets, the largest objects of all,
        /// go with the last view that used them, and all of them when no mesh is left.
        pub(super) fn sweep_all(&mut self, gl: &glow::Context) {
            self.sweep(gl);
            let idle = self.buffers.is_empty();
            self.targets.retain(|t| {
                let keep = !idle && t.users.iter().any(|u| u.strong_count() != 0);
                if !keep {
                    unsafe { delete_target(gl, &t.value) };
                }
                keep
            });
        }

        /// Frees the buffers of meshes that no longer exist.
        fn sweep(&mut self, gl: &glow::Context) {
            self.buffers.retain(|_, up| {
                if up.mesh.strong_count() > 0 {
                    return true;
                }
                unsafe {
                    gl.delete_vertex_array(up.vao);
                    gl.delete_buffer(up.vbo);
                    gl.delete_buffer(up.ebo);
                }
                false
            });
        }

        fn upload(
            &mut self,
            gl: &glow::Context,
            mesh: &Arc<GpuMesh>,
        ) -> Option<(glow::VertexArray, i32)> {
            if let Some(up) = self.buffers.get(&mesh.id) {
                return Some((up.vao, up.count));
            }
            unsafe {
                let vao = gl.create_vertex_array().ok()?;
                let (vbo, ebo) = match (gl.create_buffer(), gl.create_buffer()) {
                    (Ok(vbo), Ok(ebo)) => (vbo, ebo),
                    (vbo, ebo) => {
                        vbo.into_iter().chain(ebo).for_each(|b| gl.delete_buffer(b));
                        gl.delete_vertex_array(vao);
                        return None;
                    }
                };
                gl.bind_vertex_array(Some(vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
                gl.buffer_data_u8_slice(
                    glow::ARRAY_BUFFER,
                    bytemuck::cast_slice(&mesh.vertices),
                    glow::STATIC_DRAW,
                );
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ebo));
                gl.buffer_data_u8_slice(
                    glow::ELEMENT_ARRAY_BUFFER,
                    bytemuck::cast_slice(&mesh.indices),
                    glow::STATIC_DRAW,
                );
                let stride = size_of::<GpuVertex>() as i32;
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 4, glow::UNSIGNED_BYTE, true, stride, 8);
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, stride, 12);
                gl.bind_vertex_array(None);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
                let count = mesh.indices.len() as i32;
                self.buffers.insert(
                    mesh.id,
                    Uploaded {
                        mesh: Arc::downgrade(mesh),
                        vao,
                        vbo,
                        ebo,
                        count,
                    },
                );
                Some((vao, count))
            }
        }

        /// Uploads the highlighted-net table; returns its width and length.
        fn nets(
            &mut self,
            gl: &glow::Context,
            mask: &super::NetMask,
        ) -> Option<(glow::Texture, i32, i32)> {
            if let Some((id, tex, w, len)) = self.nets
                && id == mask.id
            {
                return Some((tex, w, len));
            }
            unsafe {
                if let Some((_, tex, _, _)) = self.nets.take() {
                    gl.delete_texture(tex);
                }
                let len = mask.table.len();
                let width = len.clamp(1, 2048);
                let height = len.div_ceil(width).max(1);
                let mut data = mask.table.clone();
                data.resize(width * height, 0);
                let tex = gl.create_texture().ok()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::R8 as i32,
                    width as i32,
                    height as i32,
                    0,
                    glow::RED,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&data)),
                );
                for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                    gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
                }
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                self.nets = Some((mask.id, tex, width as i32, len as i32));
                Some((tex, width as i32, len as i32))
            }
        }

        /// The offscreen target for `size` pixels, shared by the views of that size.
        fn target(
            &mut self,
            gl: &glow::Context,
            view: &Arc<AtomicBool>,
            size: (i32, i32),
        ) -> Option<&Target> {
            target_for(
                &mut self.targets,
                view,
                size,
                || unsafe { make_target(gl, size) },
                |t| unsafe { delete_target(gl, t) },
            )
        }

        /// Draws `draw`; `false` when this context refuses the layer shaders or another
        /// object the drawing needs (nothing is drawn then).
        pub(super) fn paint(
            &mut self,
            gl: &Arc<glow::Context>,
            info: &egui::PaintCallbackInfo,
            draw: &Draw,
        ) -> bool {
            if draw.mesh.is_empty() {
                return true;
            }
            self.sweep(gl);
            crate::scene3d::free_orphans(gl);
            let Some(programs) = self.programs(gl) else {
                return false;
            };
            let (ink, composite, empty) = (programs.ink, programs.composite, programs.empty);
            let Some((vao, count)) = self.upload(gl, &draw.mesh) else {
                return false;
            };
            let nets = match &draw.only {
                Some(mask) => match self.nets(gl, mask) {
                    Some(n) => Some(n),
                    None => return false,
                },
                None => None,
            };
            let (alpha, dim) = tint_uniforms(draw.tint);
            let identity = (1.0, [0.0, 0.0, 0.0, 1.0]);
            unsafe {
                gl.use_program(Some(ink));
                let loc = |n: &str| gl.get_uniform_location(ink, n);
                gl.uniform_2_f32(loc("u_center").as_ref(), draw.center[0], draw.center[1]);
                gl.uniform_2_f32(loc("u_scale").as_ref(), draw.scale[0], draw.scale[1]);
                gl.uniform_1_i32(loc("u_only").as_ref(), i32::from(nets.is_some()));
                gl.uniform_1_i32(loc("u_nets").as_ref(), 0);
                if let Some((tex, width, len)) = nets {
                    gl.active_texture(glow::TEXTURE0);
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                    gl.uniform_1_i32(loc("u_nets_width").as_ref(), width);
                    gl.uniform_1_i32(loc("u_nets_len").as_ref(), len);
                }
                let (a, d) = if draw.mesh.planar {
                    identity
                } else {
                    (alpha, dim)
                };
                gl.uniform_1_f32(loc("u_alpha").as_ref(), a);
                gl.uniform_4_f32_slice(loc("u_dim").as_ref(), &d);

                if !draw.mesh.planar {
                    // Straight onto the screen, blended like egui's own meshes.
                    gl.bind_vertex_array(Some(vao));
                    gl.draw_elements(glow::TRIANGLES, count, glow::UNSIGNED_INT, 0);
                    gl.bind_vertex_array(None);
                    return true;
                }

                let vp = info.viewport_in_pixels();
                let size = (vp.width_px.max(1), vp.height_px.max(1));
                let into = host_framebuffer(gl);
                let Some(t) = self.target(gl, &draw.failed, size) else {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, into);
                    return false;
                };
                let (draw_fb, resolve, texture) = (t.draw, t.resolve, t.texture);
                // Draw the coat: last ink wins, clear items write transparency.
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(draw_fb));
                gl.viewport(0, 0, size.0, size.1);
                gl.disable(glow::SCISSOR_TEST);
                gl.disable(glow::BLEND);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.stencil_mask(0xff);
                gl.clear_stencil(0);
                gl.clear(glow::COLOR_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
                gl.use_program(Some(ink));
                gl.bind_vertex_array(Some(vao));
                draw_runs(gl, &draw.mesh.runs);
                gl.bind_vertex_array(None);
                if draw_fb != resolve {
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(draw_fb));
                    gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(resolve));
                    gl.blit_framebuffer(
                        0,
                        0,
                        size.0,
                        size.1,
                        0,
                        0,
                        size.0,
                        size.1,
                        glow::COLOR_BUFFER_BIT,
                        glow::NEAREST,
                    );
                }
                // Composite it once, faded, over what egui has drawn so far.
                gl.bind_framebuffer(glow::FRAMEBUFFER, into);
                gl.viewport(vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px);
                gl.enable(glow::SCISSOR_TEST);
                gl.enable(glow::BLEND);
                gl.use_program(Some(composite));
                let loc = |n: &str| gl.get_uniform_location(composite, n);
                gl.uniform_1_f32(loc("u_alpha").as_ref(), alpha);
                gl.uniform_4_f32_slice(loc("u_dim").as_ref(), &dim);
                gl.uniform_1_i32(loc("u_layer").as_ref(), 0);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.bind_vertex_array(Some(empty));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.bind_vertex_array(None);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
            true
        }
    }

    /// The framebuffer egui is painted into: the window's, or that of a host that draws egui onto a texture.
    #[cfg(not(target_arch = "wasm32"))]
    unsafe fn host_framebuffer(gl: &glow::Context) -> Option<glow::Framebuffer> {
        // SAFETY: a query without side effects on the current context.
        unsafe { gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING) }
    }

    /// The canvas. Glow panics when it is asked on the web while no other framebuffer is bound.
    #[cfg(target_arch = "wasm32")]
    unsafe fn host_framebuffer(_: &glow::Context) -> Option<glow::Framebuffer> {
        None
    }

    /// Draws a coat's runs in order. Stencil areas count their fans' coverage (even-odd),
    /// then paint the cover where it is odd and reset the count for the next area.
    unsafe fn draw_runs(gl: &glow::Context, runs: &[Run]) {
        let draw = |(first, count): (u32, u32)| unsafe {
            gl.draw_elements(
                glow::TRIANGLES,
                count as i32,
                glow::UNSIGNED_INT,
                first as i32 * 4,
            );
        };
        unsafe {
            for run in runs {
                match *run {
                    Run::Tris(first, count) => draw((first, count)),
                    Run::Stencil { fan, cover } => {
                        gl.enable(glow::STENCIL_TEST);
                        gl.color_mask(false, false, false, false);
                        gl.stencil_func(glow::ALWAYS, 0, 0xff);
                        gl.stencil_op(glow::KEEP, glow::KEEP, glow::INVERT);
                        draw(fan);
                        gl.color_mask(true, true, true, true);
                        gl.stencil_func(glow::NOTEQUAL, 0, 0xff);
                        gl.stencil_op(glow::ZERO, glow::ZERO, glow::ZERO);
                        draw(cover);
                        gl.disable(glow::STENCIL_TEST);
                    }
                }
            }
        }
    }

    fn tint_uniforms(t: super::Tint) -> (f32, [f32; 4]) {
        let dim = match t.dim {
            Some((bg, keep)) => {
                let [r, g, b, _] = bg.to_array();
                [
                    f32::from(r) / 255.0,
                    f32::from(g) / 255.0,
                    f32::from(b) / 255.0,
                    keep,
                ]
            }
            None => [0.0, 0.0, 0.0, 1.0],
        };
        (t.alpha, dim)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecad_draw::{DrawLayer, LayerKind};

    fn square(x: f32, n: usize) -> Vec<ecad_draw::Pt> {
        // `n` points around a 1 mm square at `x`.
        (0..n)
            .map(|i| {
                let t = i as f32 / n as f32 * std::f32::consts::TAU;
                [x + 0.5 * t.cos(), 0.5 * t.sin()]
            })
            .collect()
    }

    #[test]
    fn coats_keep_item_order_clear_items_and_large_areas_for_the_stencil() {
        let mut l = DrawLayer::new("c", "c", LayerKind::Copper, Rgba([200, 0, 0, 128]), true);
        let fill = |n| Prim::Fill {
            rings: vec![square(0.0, n)],
        };
        let mut a = Item::new(fill(8));
        a.net = Some(3);
        l.items.push(a);
        let mut big = Item::new(fill(STENCIL_FILL_POINTS));
        big.net = Some(7);
        l.items.push(big);
        let mut clear = Item::new(fill(8));
        clear.clear = true;
        l.items.push(clear);
        let mut ink = Item::new(fill(8));
        ink.color = Some(Rgba([0, 0, 255, 128]));
        l.items.push(ink);

        let m = GpuMesh::layer(&l.items, l.color, true, |_| true);
        assert!(m.planar);
        assert_eq!(m.nets, vec![3, 7]);
        assert!(matches!(
            m.runs.as_slice(),
            [Run::Tris(..), Run::Stencil { .. }, Run::Tris(..)]
        ));
        let Run::Stencil { fan, cover } = m.runs[1] else {
            unreachable!()
        };
        assert_eq!(fan.1 as usize, 3 * (STENCIL_FILL_POINTS - 2));
        assert_eq!(cover.1, 6);
        // The clear item erases: transparent, kept in every pass.
        assert!(
            m.vertices
                .iter()
                .any(|v| v.net == CLEAR && v.color == [0; 4])
        );
        // Authored ink takes the layer's opacity too, as on the merged coat.
        let last = m.vertices.last().unwrap();
        assert_eq!(last.color, c32(Rgba([0, 0, 255, 64])).to_array());
        // Not one coat: no clear items, no stencil areas.
        let m = GpuMesh::layer(&l.items, l.color, false, |_| true);
        assert!(m.vertices.iter().all(|v| v.net != CLEAR));
        assert!(m.runs.iter().all(|r| matches!(r, Run::Tris(..))));
    }

    /// The stencil counts even-odd, which holes that overlap would fill again.
    #[test]
    fn a_large_area_whose_holes_overlap_is_plain_in_the_stencil() {
        let wide: Vec<ecad_draw::Pt> = square(0.0, STENCIL_FILL_POINTS)
            .iter()
            .map(|p| p.map(|v| v * 10.0))
            .collect();
        let rings = vec![wide, square(0.0, 32), square(0.5, 32)];
        let mut l = DrawLayer::new("c", "c", LayerKind::Copper, Rgba([200, 0, 0, 255]), true);
        l.items.push(Item::new(Prim::Fill { rings }));
        let m = GpuMesh::layer(&l.items, l.color, true, |_| true);
        let covers = |at: [f32; 2]| {
            m.runs.iter().any(|r| {
                let Run::Stencil { fan, .. } = *r else {
                    return false;
                };
                let fans = &m.indices[fan.0 as usize..(fan.0 + fan.1) as usize];
                let hits = fans.as_chunks::<3>().0.iter().filter(|t| {
                    let [a, b, c] = t.map(|i| m.vertices[i as usize].pos);
                    let side = |a: [f32; 2], b: [f32; 2]| {
                        (b[0] - a[0]) * (at[1] - a[1]) - (b[1] - a[1]) * (at[0] - a[0]) > 0.0
                    };
                    side(a, b) == side(b, c) && side(b, c) == side(c, a)
                });
                hits.count() % 2 == 1
            })
        };
        assert!(covers([-2.03, 0.11]));
        for at in [[-0.31, 0.03], [0.26, 0.03], [0.81, 0.03]] {
            assert!(!covers(at), "{at:?}");
        }
    }

    #[test]
    fn split_views_share_sizes_and_release_them_on_resize_or_drop() {
        let mut targets = Vec::new();
        let mut allocated = 0;
        let mut freed = Vec::new();
        let mut paint = |view: &Arc<AtomicBool>, width| {
            *target_for(
                &mut targets,
                view,
                (width, 600),
                || {
                    allocated += 1;
                    Some(allocated)
                },
                |id| freed.push(*id),
            )
            .unwrap()
        };
        let a = Arc::default();
        let b = Arc::default();
        for _ in 0..3 {
            assert_eq!(paint(&a, 400), 1);
            assert_eq!(paint(&b, 600), 2);
        }
        assert_eq!(paint(&a, 600), 2);
        assert_eq!(paint(&b, 700), 3);
        drop(a);
        assert_eq!(paint(&b, 700), 3);
        assert_eq!(freed, [1, 2]);
    }

    /// PV-V2D-4.5: two contexts that take turns keep what each has.
    #[test]
    fn each_context_keeps_its_own_resources() {
        let mut contexts = Vec::new();
        let (first, second) = (Arc::new(1_u8), Arc::new(2_u8));
        let [a, b] = [&first, &second].map(ContextId::of);
        *of_context(&mut contexts, &a) = "a";
        *of_context(&mut contexts, &b) = "b";
        assert_eq!(*of_context(&mut contexts, &a), "a");
        assert_eq!(*of_context(&mut contexts, &b), "b");
        drop(first);
        let third = Arc::new(3_u8);
        assert_eq!(*of_context(&mut contexts, &ContextId::of(&third)), "");
        assert_eq!(contexts.len(), 2, "the one that is gone made room");
        assert_eq!(*of_context(&mut contexts, &b), "b");
    }

    #[test]
    fn net_masks_mark_the_highlighted_nets() {
        let nets = BTreeSet::from([2, 5]);
        let mask = NetMask::new(&nets, Some(7));
        assert_eq!(mask.table, vec![0, 0, 255, 0, 0, 255]);
        assert!(mask.is_for(&nets));
        assert!(!mask.is_for(&BTreeSet::from([2])));
        // Ids that no artwork has take no room.
        let far = BTreeSet::from([2, 5, 1_000_000_000, usize::MAX]);
        let mask = NetMask::new(&far, Some(7));
        assert_eq!(mask.table, vec![0, 0, 255, 0, 0, 255]);
        assert!(mask.is_for(&far));
        assert_eq!(NetMask::new(&far, None).table, vec![0]);
        assert_eq!(NetMask::new(&far, Some(usize::MAX)).table.len(), 6);
    }
}
