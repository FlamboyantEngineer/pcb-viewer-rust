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
use ecad_draw::{Bounds, Item, Prim, Pt, Rgba, TextFont};
use egui::{Color32, Rect};

use super::{Tint, c32};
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

/// Most indices of a run of plain triangles. With fewer a whole board takes more draw calls, and with more a
/// part of it draws more that is out of view.
const RUN: u32 = 3 * 2048;

/// A range of the index buffer, drawn in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Plain triangles: `(first index, index count)`.
    Tris(u32, u32),
    /// Triangles of the rings of an even-odd area, counted in the stencil buffer. They can be in any order, and those that
    /// do not reach a pixel do not change its count.
    Count(u32, u32),
    /// The quad over the area that was counted, painted where the count is odd.
    Cover(u32, u32),
}

/// A layer's triangles in world millimetres, ready for upload.
pub(super) struct GpuMesh {
    id: u64,
    vertices: Vec<GpuVertex>,
    indices: Vec<u32>,
    /// The index buffer in drawing order.
    runs: Vec<Run>,
    /// What each of them covers.
    areas: Vec<Bounds>,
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
            .field("areas", &self.areas.len())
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
            areas: Vec::new(),
            planar,
            nets: Vec::new(),
        }
    }

    /// Adds the triangles of one item and tells where they are.
    fn push(&mut self, mesh: &Mesh2, color: Color32, net: f32) -> Part {
        let first = self.vertices.len() as u32;
        let color = color.to_array();
        let vertex = |&pos| GpuVertex { pos, color, net };
        self.vertices.extend(mesh.positions.iter().map(vertex));
        let start = self.indices.len() as u32;
        self.indices.extend(mesh.indices.iter().map(|i| first + i));
        Part {
            first: start,
            count: self.indices.len() as u32 - start,
            area: Bounds::of(mesh.positions.iter().copied()),
        }
    }

    /// Makes runs of items that follow each other in the index buffer and are of one ink. So their order does not show,
    /// and those that are near each other come together: what is out of view can be left out then, also where
    /// a file has its tracks in no order.
    fn close(&mut self, parts: &mut Vec<Part>) {
        let Some(start) = parts.first().map(|p| p.first) else {
            return;
        };
        let end = self.indices.len() as u32;
        if end - start > RUN {
            let all = Bounds::around_all(parts.iter().map(|p| p.area));
            parts.sort_by_cached_key(|p| morton(p.area.center(), &all));
            let old = self.indices.split_off(start as usize);
            for part in &mut *parts {
                let from = (part.first - start) as usize;
                part.first = self.indices.len() as u32;
                let own = old.get(from..from + part.count as usize);
                self.indices.extend_from_slice(own.unwrap_or_default());
            }
        }
        let mut open: Option<Part> = None;
        for part in parts.drain(..) {
            match &mut open {
                Some(run) if run.count + part.count <= RUN => {
                    run.count += part.count;
                    run.area.union(&part.area);
                }
                _ => {
                    if let Some(run) = open.replace(part) {
                        self.add_run(Run::Tris(run.first, run.count), run.area);
                    }
                }
            }
        }
        if let Some(run) = open {
            self.add_run(Run::Tris(run.first, run.count), run.area);
        }
    }

    fn add_run(&mut self, run: Run, area: Bounds) {
        self.runs.push(run);
        self.areas.push(area);
    }

    /// The runs that reach into `view`, those of one kind that follow each other as one, and what they cover.
    fn seen(&self, view: &Bounds) -> (Vec<Run>, Bounds) {
        let (mut out, mut around) = (Vec::new(), Bounds::EMPTY);
        let all = self.runs.iter().zip(&self.areas);
        for (&run, area) in all.filter(|(_, area)| area.intersects(view)) {
            around.union(area);
            match (out.last_mut(), run) {
                (Some(Run::Tris(first, count)), Run::Tris(next, more))
                | (Some(Run::Count(first, count)), Run::Count(next, more))
                    if *first + *count == next =>
                {
                    *count += more;
                }
                _ => out.push(run),
            }
        }
        (out, around)
    }

    /// Adds an area to be counted in the stencil buffer, and its cover.
    fn push_stencil(&mut self, rings: &[Vec<Pt>], color: Color32, net: f32) {
        let color = color.to_array();
        let all = Bounds::of(rings.iter().flatten().copied());
        // A few triangles are large, whatever they are near to. Apart from the others, they do not widen their runs.
        let large = all.size().into_iter().fold(0.0, f32::max) / 16.0;
        let mut triangles = Vec::new();
        for ring in rings.iter().filter(|r| r.len() >= 3) {
            let first = self.vertices.len() as u32;
            let vertex = |&pos| GpuVertex { pos, color, net };
            self.vertices.extend(ring.iter().map(vertex));
            let at = |i: usize| ring.get(i).copied().unwrap_or_default();
            triangles.extend(nested(ring.len()).map(|corners| {
                let area = Bounds::of(corners.map(at));
                let is_small = area.size().into_iter().all(|side| side < large);
                let place = (is_small, morton(area.center(), &all));
                (place, corners.map(|i| first + i as u32), area)
            }));
        }
        if triangles.is_empty() {
            return;
        }
        triangles.sort_by_key(|(place, ..)| *place);
        for part in triangles.chunk_by(|a, b| a.0.0 == b.0.0) {
            for run in part.chunks(RUN as usize / 3) {
                let first = self.indices.len() as u32;
                self.indices.extend(run.iter().flat_map(|(_, t, _)| *t));
                let area = Bounds::around_all(run.iter().map(|(.., area)| *area));
                self.add_run(Run::Count(first, 3 * run.len() as u32), area);
            }
        }
        let first = self.vertices.len() as u32;
        for pos in all.corners() {
            self.vertices.push(GpuVertex { pos, color, net });
        }
        let start = self.indices.len() as u32;
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        self.add_run(Run::Cover(start, 6), all);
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
        // Items of one ink that no run has yet.
        let (mut parts, mut ink) = (Vec::new(), None);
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
                let ink = (it.color).map_or(layer_color, |ink| ink.faded(layer_color.0[3]));
                (c32(ink), net_of(it))
            } else {
                (c32(base), net_of(it))
            };
            if let Some(n) = it.net.filter(|_| !it.clear) {
                out.nets.push(n);
            }
            if stencil.is_some() || ink != Some(color) {
                out.close(&mut parts);
            }
            ink = Some(color);
            match stencil {
                Some(shapes) => {
                    for rings in &shapes {
                        out.push_stencil(rings, color, net);
                    }
                }
                None => parts.push(out.push(&scratch, color, net)),
            }
        }
        out.close(&mut parts);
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
        let all = Run::Tris(0, out.indices.len() as u32);
        out.add_run(all, Bounds::of(mesh.positions.iter().copied()));
        out
    }
}

/// Triangles over a ring of `n` points, of which an odd number cover each point inside and an even number each other one: every
/// second point is cut off, and again from what is left. A fan from one point does that too, with triangles that all
/// reach across the area. A pour with a hundred thousand points then fills the screen hundreds of times.
fn nested(n: usize) -> impl Iterator<Item = [usize; 3]> {
    let last = n.saturating_sub(1);
    let steps = std::iter::successors(Some(1), |step| Some(step * 2));
    steps
        .take_while(move |step| *step < last)
        .flat_map(move |step| {
            let starts = (0..last - step).step_by(2 * step);
            starts.map(move |i| [i, i + step, (i + 2 * step).min(last)])
        })
}

/// The triangles of one or more items, by their place in the index buffer.
struct Part {
    first: u32,
    count: u32,
    area: Bounds,
}

/// The place of a point along a line that stays near what it has passed (Z-order), on a grid of 256 by 256.
fn morton(at: Pt, all: &Bounds) -> u32 {
    let size = all.size();
    let cell = |k: usize| {
        // A point that is not finite goes to the first one.
        let part = (at[k] - all.min[k]) / size[k].max(f32::MIN_POSITIVE);
        u32::from((part * 255.0) as u8)
    };
    (0..8).fold(0, |line, bit| {
        line | (cell(0) >> bit & 1) << (2 * bit) | (cell(1) >> bit & 1) << (2 * bit + 1)
    })
}

fn net_of(it: &Item) -> f32 {
    // Net ids beyond 2^24 lose precision in a float; no board has that many nets.
    it.net.map_or(NO_NET, |n| n as f32)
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

    /// What is in view, in millimetres.
    fn view(&self) -> Bounds {
        let reach = |k: usize| 1.0 / self.scale[k].abs();
        let corner = |sign: f32| [0, 1].map(|k| self.center[k] + sign * reach(k));
        Bounds::of([corner(-1.0), corner(1.0)])
    }

    /// All that decides what it looks like.
    fn key(&self) -> DrawKey {
        DrawKey {
            mesh: self.mesh.id,
            only: self.only.as_ref().map(|mask| mask.id),
            place: [self.center, self.scale].map(|v| v.map(f32::to_bits)),
            tint: self.tint,
        }
    }
}

/// What tells one [`Draw`] from another.
#[derive(Debug, Clone, Copy, PartialEq)]
struct DrawKey {
    mesh: u64,
    only: Option<u64>,
    place: [[u32; 2]; 2],
    tint: Tint,
}

/// What a view draws: something of egui, or a layer on the GPU.
pub(super) enum Art {
    Egui(egui::Shape),
    Layer(Draw),
}

impl From<egui::Shape> for Art {
    fn from(shape: egui::Shape) -> Self {
        Self::Egui(shape)
    }
}

/// The same as shapes of egui over `rect`. Layers that follow each other are one paint callback, which keeps the
/// picture of them all.
pub(super) fn shapes(art: Vec<Art>, rect: Rect) -> Vec<egui::Shape> {
    let (mut out, mut group, mut groups) = (Vec::new(), Vec::new(), 0);
    let mut close = |group: &mut Vec<Draw>, out: &mut Vec<egui::Shape>| {
        if !group.is_empty() {
            out.push(callback(std::mem::take(group), groups, rect));
            groups += 1;
        }
    };
    for art in art {
        match art {
            Art::Layer(draw) => group.push(draw),
            Art::Egui(shape) => {
                close(&mut group, &mut out);
                out.push(shape);
            }
        }
    }
    close(&mut group, &mut out);
    out
}

/// The paint callback that draws these layers of one view over `rect`. `place` tells it from the others of the view.
fn callback(draws: Vec<Draw>, place: usize, rect: Rect) -> egui::Shape {
    let cb = egui_glow::CallbackFn::new(move |info, painter| {
        if let Ok(mut contexts) = SHARED.lock()
            && !of_context(&mut contexts, &ContextId::of(painter.gl())).paint(
                painter.gl(),
                &info.viewport_in_pixels(),
                &draws,
                place,
            )
            && let Some(draw) = draws.first()
        {
            draw.failed.store(true, Ordering::Relaxed);
        }
    });
    egui::Shape::Callback(egui::PaintCallback {
        rect,
        callback: Arc::new(cb),
    })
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
        AtomicBool, Draw, DrawKey, GpuMesh, GpuVertex, HashMap, NetMask, Run, SharedTarget, Tint,
        Weak, target_for,
    };
    use egui::epaint::ViewportInPixels;
    use egui_glow::glow::{self, HasContext as _};
    use std::collections::hash_map::Entry;
    use std::sync::Arc;

    use crate::glsl::{Once, Program, filled, texel_texture, uniforms};
    use crate::offscreen::{COMPOSITE_VS, Kept, Step, Target, host_framebuffer};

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
    }

    uniforms!(InkUniforms {
        center,
        scale,
        only,
        nets,
        nets_width,
        nets_len,
        alpha,
        dim,
    });
    uniforms!(CompositeUniforms {
        alpha,
        dim,
        layer,
        area
    });

    struct Programs {
        ink: Program<InkUniforms>,
        composite: Program<CompositeUniforms>,
        /// An empty vertex array for the attribute-less composite triangle.
        empty: glow::VertexArray,
    }

    /// The table of a [`NetMask`] on the GPU.
    struct Nets {
        mask: u64,
        texture: glow::Texture,
        /// Texels in a row.
        width: i32,
        len: i32,
    }

    #[derive(Default)]
    pub(super) struct Gpu2d {
        programs: Once<Programs>,
        buffers: HashMap<u64, Uploaded>,
        targets: Vec<SharedTarget<Target>>,
        nets: Option<Nets>,
        groups: Vec<Group>,
    }

    /// Layers of a view that follow each other.
    struct Group {
        /// The failure flag that the draws of the view share.
        view: Weak<AtomicBool>,
        place: usize,
        kept: Kept<((i32, i32), Vec<DrawKey>)>,
    }

    /// Fewer layers than this are drawn as fast as their picture.
    const WORTH_KEEPING: usize = 3;

    /// Where layers are drawn.
    #[derive(Clone, Copy)]
    struct Canvas {
        /// The framebuffer, `None` for that of the window.
        into: Option<glow::Framebuffer>,
        /// Where in it, from the lower left corner.
        corner: (i32, i32),
        size: (i32, i32),
        /// Whether egui bounds what is drawn.
        has_scissor: bool,
    }

    // SAFETY: raw GL handles are plain integers or JS objects owned by the one GL context; they are
    // only touched from paint callbacks, on the thread that owns the context.
    unsafe impl Send for Gpu2d {}

    impl Programs {
        fn new(gl: &glow::Context) -> Option<Self> {
            let ink_fs = format!("{TINT}{INK_FS}");
            let of_ink = ["a_pos", "a_color", "a_net"];
            let ink = Program::<InkUniforms>::new(gl, "2D", [INK_VS, &ink_fs], &of_ink);
            let composite_fs = format!("{TINT}{COMPOSITE_FS}");
            let composite =
                Program::<CompositeUniforms>::new(gl, "2D", [COMPOSITE_VS, &composite_fs], &[]);
            let empty = unsafe { gl.create_vertex_array().ok() };
            match (ink, composite, empty) {
                (Some(ink), Some(composite), Some(empty)) => Some(Self {
                    ink,
                    composite,
                    empty,
                }),
                // The parts that were made are never used.
                (ink, composite, empty) => {
                    let programs = [ink.map(|p| p.handle), composite.map(|p| p.handle)];
                    unsafe {
                        for program in programs.into_iter().flatten() {
                            gl.delete_program(program);
                        }
                        if let Some(vao) = empty {
                            gl.delete_vertex_array(vao);
                        }
                    }
                    None
                }
            }
        }
    }

    impl Programs {
        /// Draws a part of a picture over the same part of the viewport.
        fn composite(
            &self,
            gl: &glow::Context,
            picture: glow::Texture,
            tint: Tint,
            area: [f32; 4],
        ) {
            let (alpha, dim) = tint_uniforms(tint);
            let Program { handle, at } = &self.composite;
            unsafe {
                gl.use_program(Some(*handle));
                gl.uniform_1_f32(at.alpha.as_ref(), alpha);
                gl.uniform_4_f32_slice(at.dim.as_ref(), &dim);
                gl.uniform_4_f32_slice(at.area.as_ref(), &area);
                gl.uniform_1_i32(at.layer.as_ref(), 0);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(picture));
                gl.bind_vertex_array(Some(self.empty));
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                gl.bind_vertex_array(None);
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
        }
    }

    impl Uploaded {
        fn new(gl: &glow::Context, mesh: &Arc<GpuMesh>) -> Option<Self> {
            unsafe {
                let vao = gl.create_vertex_array().ok()?;
                gl.bind_vertex_array(Some(vao));
                let lists: [(u32, &[u8]); 2] = [
                    (glow::ARRAY_BUFFER, bytemuck::cast_slice(&mesh.vertices)),
                    (
                        glow::ELEMENT_ARRAY_BUFFER,
                        bytemuck::cast_slice(&mesh.indices),
                    ),
                ];
                let made = lists.map(|(target, bytes)| filled(gl, target, bytes));
                let [Some(vbo), Some(ebo)] = made else {
                    for buffer in made.into_iter().flatten() {
                        gl.delete_buffer(buffer);
                    }
                    gl.delete_vertex_array(vao);
                    return None;
                };
                let stride = size_of::<GpuVertex>() as i32;
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
                gl.enable_vertex_attrib_array(1);
                gl.vertex_attrib_pointer_f32(1, 4, glow::UNSIGNED_BYTE, true, stride, 8);
                gl.enable_vertex_attrib_array(2);
                gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, stride, 12);
                gl.bind_vertex_array(None);
                gl.bind_buffer(glow::ARRAY_BUFFER, None);
                Some(Self {
                    mesh: Arc::downgrade(mesh),
                    vao,
                    vbo,
                    ebo,
                })
            }
        }
    }

    impl Nets {
        fn new(gl: &glow::Context, mask: &NetMask) -> Option<Self> {
            let len = mask.table.len();
            let width = len.clamp(1, 2048);
            let height = len.div_ceil(width).max(1);
            let mut data = mask.table.clone();
            data.resize(width * height, 0);
            let texture = texel_texture(gl)?;
            unsafe {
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
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            }
            Some(Self {
                mask: mask.id,
                texture,
                width: width as i32,
                len: len as i32,
            })
        }
    }

    impl Gpu2d {
        /// [`Self::sweep`] from outside a 2D paint. The offscreen targets, the largest objects of all,
        /// go with the last view that used them, and all of them when no mesh is left.
        pub(super) fn sweep_all(&mut self, gl: &glow::Context) {
            self.sweep(gl);
            let idle = self.buffers.is_empty();
            self.targets.retain(|t| {
                let keep = !idle && t.users.iter().any(|u| u.strong_count() != 0);
                if !keep {
                    t.value.free(gl);
                }
                keep
            });
        }

        /// Frees the buffers of meshes and the pictures of views that no longer exist.
        fn sweep(&mut self, gl: &glow::Context) {
            self.groups.retain_mut(|group| {
                let is_used = group.view.strong_count() > 0;
                if !is_used && let Some(picture) = group.kept.take_picture() {
                    unsafe { gl.delete_texture(picture) };
                }
                is_used
            });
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

        /// The buffers of `mesh`.
        fn upload(
            buffers: &mut HashMap<u64, Uploaded>,
            gl: &glow::Context,
            mesh: &Arc<GpuMesh>,
        ) -> Option<glow::VertexArray> {
            let up = match buffers.entry(mesh.id) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(place) => place.insert(Uploaded::new(gl, mesh)?),
            };
            Some(up.vao)
        }

        /// The table of `mask`, in place of the one before.
        fn table<'a>(
            nets: &'a mut Option<Nets>,
            gl: &glow::Context,
            mask: &NetMask,
        ) -> Option<&'a Nets> {
            if nets.as_ref().is_none_or(|n| n.mask != mask.id) {
                if let Some(old) = nets.take() {
                    unsafe { gl.delete_texture(old.texture) };
                }
                *nets = Nets::new(gl, mask);
            }
            nets.as_ref()
        }

        /// Draws the layers, of which there is one or more; `false` when this context refuses the layer shaders or
        /// another object the drawing needs. `place` tells them from other ones of the view.
        pub(super) fn paint(
            &mut self,
            gl: &Arc<glow::Context>,
            viewport: &ViewportInPixels,
            draws: &[Draw],
            place: usize,
        ) -> bool {
            self.sweep(gl);
            crate::scene3d::free_orphans(gl);
            let size = (viewport.width_px.max(1), viewport.height_px.max(1));
            let host = Canvas {
                into: host_framebuffer(gl),
                corner: (viewport.left_px, viewport.from_bottom_px),
                size,
                has_scissor: true,
            };
            let all = |gpu: &mut Self, canvas| draws.iter().all(|d| gpu.layer(gl, canvas, d));
            let Some(view) = draws.first().map(|d| Arc::downgrade(&d.failed)) else {
                return true;
            };
            if draws.len() < WORTH_KEEPING {
                return all(self, host);
            }
            let is_it = |g: &Group| g.place == place && g.view.ptr_eq(&view);
            let at = self.groups.iter().position(is_it);
            let mut group = at.map_or_else(
                || Group {
                    view: view.clone(),
                    place,
                    kept: Kept::default(),
                },
                |at| self.groups.swap_remove(at),
            );
            let key = (size, draws.iter().map(Draw::key).collect());
            let old = |picture| unsafe { gl.delete_texture(picture) };
            let is_drawn = match group.kept.step(key, old) {
                Step::Draw => all(self, host),
                // A restored camera may see no ink. No layer has needed a shader or drawn a pixel yet.
                Step::Keep if matches!(self.programs, Once::New) => true,
                Step::Keep => {
                    let mut is_drawn = true;
                    let is_kept = group.kept.keep(gl, viewport, |into| {
                        let canvas = Canvas {
                            into: Some(into),
                            corner: (0, 0),
                            size,
                            has_scissor: false,
                        };
                        is_drawn = all(self, canvas);
                    });
                    if is_kept {
                        is_drawn && self.show(gl, &group)
                    } else {
                        all(self, host)
                    }
                }
                Step::Show => self.show(gl, &group),
            };
            self.groups.push(group);
            is_drawn
        }

        /// Draws the picture of layers.
        fn show(&self, gl: &glow::Context, group: &Group) -> bool {
            let (Some(programs), Some(picture)) = (self.programs.get(), group.kept.picture())
            else {
                return false;
            };
            programs.composite(gl, picture, Tint::from(1.0), [0.0, 0.0, 1.0, 1.0]);
            true
        }

        /// Draws one layer.
        fn layer(&mut self, gl: &Arc<glow::Context>, canvas: Canvas, draw: &Draw) -> bool {
            let (runs, around) = draw.mesh.seen(&draw.view());
            if runs.is_empty() {
                return true;
            }
            let Some(programs) = self.programs.get_or(|| Programs::new(gl)) else {
                return false;
            };
            let ink = &programs.ink;
            let Some(vao) = Self::upload(&mut self.buffers, gl, &draw.mesh) else {
                return false;
            };
            let nets = match &draw.only {
                Some(mask) => match Self::table(&mut self.nets, gl, mask) {
                    Some(n) => Some(n),
                    None => return false,
                },
                None => None,
            };
            // Making a target binds a texture on the same unit as the net mask.
            let (size, into) = (canvas.size, canvas.into);
            let target = if draw.mesh.planar {
                // Coats are anti-aliased like the rest of the scene: four samples where the driver offers them.
                let target = target_for(
                    &mut self.targets,
                    &draw.failed,
                    size,
                    || Target::new(gl, size, 4),
                    |t| t.free(gl),
                );
                let Some(target) = target else {
                    unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, into) };
                    return false;
                };
                Some(target)
            } else {
                None
            };
            let (alpha, dim) = tint_uniforms(if target.is_some() {
                Tint::from(1.0)
            } else {
                draw.tint
            });
            unsafe {
                gl.use_program(Some(ink.handle));
                let at = &ink.at;
                gl.uniform_2_f32(at.center.as_ref(), draw.center[0], draw.center[1]);
                gl.uniform_2_f32(at.scale.as_ref(), draw.scale[0], draw.scale[1]);
                gl.uniform_1_i32(at.only.as_ref(), i32::from(nets.is_some()));
                gl.uniform_1_i32(at.nets.as_ref(), 0);
                if let Some(nets) = nets {
                    gl.active_texture(glow::TEXTURE0);
                    gl.bind_texture(glow::TEXTURE_2D, Some(nets.texture));
                    gl.uniform_1_i32(at.nets_width.as_ref(), nets.width);
                    gl.uniform_1_i32(at.nets_len.as_ref(), nets.len);
                }
                gl.uniform_1_f32(at.alpha.as_ref(), alpha);
                gl.uniform_4_f32_slice(at.dim.as_ref(), &dim);

                let Some(target) = target else {
                    // Straight onto the screen, blended like egui's own meshes.
                    gl.bind_vertex_array(Some(vao));
                    draw_runs(gl, &runs);
                    gl.bind_vertex_array(None);
                    return true;
                };

                // Nothing of it is beside these pixels, so the rest of the target stays as it is.
                let [from, to] = pixels(draw, &around, size);
                // Draw the coat: last ink wins, clear items write transparency.
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.draw));
                gl.viewport(0, 0, size.0, size.1);
                let egui_scissor = scissor(gl);
                gl.enable(glow::SCISSOR_TEST);
                gl.scissor(from.0, from.1, to.0 - from.0, to.1 - from.1);
                gl.disable(glow::BLEND);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.stencil_mask(0xff);
                gl.clear_stencil(0);
                gl.clear(glow::COLOR_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
                gl.bind_vertex_array(Some(vao));
                draw_runs(gl, &runs);
                gl.bind_vertex_array(None);
                target.finish(gl, [from, to]);
                // Composite it once, faded, over what was drawn so far.
                gl.bind_framebuffer(glow::FRAMEBUFFER, into);
                gl.viewport(canvas.corner.0, canvas.corner.1, size.0, size.1);
                let [x, y, width, height] = egui_scissor;
                gl.scissor(x, y, width, height);
                if !canvas.has_scissor {
                    gl.disable(glow::SCISSOR_TEST);
                }
                gl.enable(glow::BLEND);
                let part =
                    |(x, y): (i32, i32)| [x as f32 / size.0 as f32, y as f32 / size.1 as f32];
                let ([left, low], [right, high]) = (part(from), part(to));
                programs.composite(gl, target.texture, draw.tint, [left, low, right, high]);
            }
            true
        }
    }

    /// The pixels of a picture of this size that what covers `around` can reach, as two corners of a box.
    fn pixels(draw: &Draw, around: &super::Bounds, size: (i32, i32)) -> [(i32, i32); 2] {
        let along = |k: usize, size: i32| {
            let at = |world: f32| {
                let inside = (world - draw.center[k]) * draw.scale[k];
                (inside * 0.5 + 0.5) * size as f32
            };
            let (a, b) = (at(around.min[k]), at(around.max[k]));
            // A pixel more on each side for rounding.
            let (low, high) = (a.min(b).floor() - 1.0, a.max(b).ceil() + 1.0);
            ((low as i32).clamp(0, size), (high as i32).clamp(0, size))
        };
        let (x, y) = (along(0, size.0), along(1, size.1));
        [(x.0, y.0), (x.1, y.1)]
    }

    fn scissor(gl: &glow::Context) -> [i32; 4] {
        let mut place = [0; 4];
        unsafe { gl.get_parameter_i32_slice(glow::SCISSOR_BOX, &mut place) };
        place
    }

    /// Draws a coat's runs in order. Stencil areas count what covers each pixel (even-odd),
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
                    Run::Count(first, count) => {
                        gl.enable(glow::STENCIL_TEST);
                        gl.color_mask(false, false, false, false);
                        gl.stencil_func(glow::ALWAYS, 0, 0xff);
                        gl.stencil_op(glow::KEEP, glow::KEEP, glow::INVERT);
                        draw((first, count));
                        gl.color_mask(true, true, true, true);
                        gl.disable(glow::STENCIL_TEST);
                    }
                    Run::Cover(first, count) => {
                        gl.enable(glow::STENCIL_TEST);
                        gl.stencil_func(glow::NOTEQUAL, 0, 0xff);
                        gl.stencil_op(glow::ZERO, glow::ZERO, glow::ZERO);
                        draw((first, count));
                        gl.disable(glow::STENCIL_TEST);
                    }
                }
            }
        }
    }

    fn tint_uniforms(t: Tint) -> (f32, [f32; 4]) {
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

    fn square(x: f32, n: usize) -> Vec<Pt> {
        // `n` points around a 1 mm square at `x`.
        (0..n)
            .map(|i| {
                let t = i as f32 / n as f32 * std::f32::consts::TAU;
                [x + 0.5 * t.cos(), 0.5 * t.sin()]
            })
            .collect()
    }

    /// The corners of the triangles that the stencil counts.
    fn counted_triangles(mesh: &GpuMesh) -> Vec<[Pt; 3]> {
        let runs = mesh.runs.iter().filter_map(|run| match *run {
            Run::Count(first, count) => Some(first as usize..(first + count) as usize),
            Run::Tris(..) | Run::Cover(..) => None,
        });
        let triangles = runs.flat_map(|run| mesh.indices[run].as_chunks::<3>().0);
        triangles
            .map(|t| t.map(|i| mesh.vertices[i as usize].pos))
            .collect()
    }

    fn area([a, b, c]: [Pt; 3]) -> f32 {
        ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0
    }

    /// PV-V2D-4.10: KiCad joins the holes of a pour to its outline, which gives one ring with very many points.
    #[test]
    fn a_pour_with_many_holes_is_filled_without_covering_the_view_many_times() {
        // A comb: a square of 100 mm with a slit for each hole.
        let mut ring = vec![[100.0, 0.0], [100.0, 100.0], [0.0, 100.0], [0.0, 0.0]];
        for i in 0..2000 {
            let x = 0.05 * i as f32;
            ring.extend([
                [x + 0.01, 0.0],
                [x + 0.01, 90.0],
                [x + 0.02, 90.0],
                [x + 0.02, 0.0],
            ]);
        }
        let mut layer = DrawLayer::new("c", "c", LayerKind::Copper, Rgba([200, 0, 0, 255]), true);
        layer.items.push(Item::new(Prim::Fill {
            rings: vec![ring.clone()],
        }));
        let mesh = GpuMesh::layer(&layer.items, layer.color, true, |_| true);
        let triangles = counted_triangles(&mesh);
        assert_eq!(triangles.len(), ring.len() - 2);
        let drawn = triangles.into_iter().map(area).sum::<f32>() / 10_000.0;
        let fan: f32 = ring
            .windows(2)
            .map(|w| area([ring[0], w[0], w[1]]))
            .sum::<f32>()
            / 10_000.0;
        assert!(drawn < 15.0 && fan > 500.0, "{drawn} times, {fan} as a fan");
    }

    /// PV-V2D-4.10
    #[test]
    fn only_what_reaches_into_the_view_is_drawn() {
        let mut layer = DrawLayer::new("c", "c", LayerKind::Copper, Rgba([200, 0, 0, 128]), true);
        // Tracks in no order over 100 by 100 mm, and a pour.
        for i in 0..10_000 {
            let i = i * 7919 % 10_000;
            let at =
                |k: usize| [0.0, 0.5].map(|d| (if k == 0 { i % 100 } else { i / 100 }) as f32 + d);
            let ([x, right], [y, top]) = (at(0), at(1));
            let ring = vec![[x, y], [right, y], [right, top], [x, top]];
            layer
                .items
                .push(Item::new(Prim::Fill { rings: vec![ring] }));
        }
        let pour = square(0.0, 20_000)
            .iter()
            .map(|p| p.map(|v| 50.0 * v + 50.0))
            .collect();
        layer
            .items
            .push(Item::new(Prim::Fill { rings: vec![pour] }));
        let mesh = GpuMesh::layer(&layer.items, layer.color, true, |_| true);
        let size = |runs: &[Run]| -> u32 {
            let counts = runs.iter().map(|run| match *run {
                Run::Tris(_, n) | Run::Count(_, n) | Run::Cover(_, n) => n,
            });
            counts.sum()
        };
        let all = mesh.seen(&Bounds::of([[-10.0; 2], [200.0; 2]])).0;
        assert_eq!(size(&all), mesh.indices.len() as u32);
        assert!(all.len() < 6, "{} draw calls", all.len());
        let view = Bounds::of([[20.0, 70.0], [25.0, 75.0]]);
        let (near, around) = mesh.seen(&view);
        assert!(
            size(&near) * 4 < size(&all),
            "{} of {}",
            size(&near),
            size(&all)
        );
        assert!(around.contains([22.0, 72.0]));
        // What is left out does not reach into the view.
        let drawn = |i: u32| {
            near.iter().any(|run| match *run {
                Run::Tris(first, n) | Run::Count(first, n) | Run::Cover(first, n) => {
                    (first..first + n).contains(&i)
                }
            })
        };
        for (i, triangle) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            let corners = triangle.map(|i| mesh.vertices[i as usize].pos);
            assert!(
                drawn(3 * i as u32) || !Bounds::of(corners).intersects(&view),
                "{corners:?}"
            );
        }
        let beside = mesh.seen(&Bounds::of([[500.0; 2], [501.0; 2]]));
        assert_eq!(beside.0, []);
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
        let (counted, rest): (Vec<Run>, Vec<Run>) =
            (m.runs.iter()).partition(|run| matches!(run, Run::Count(..)));
        assert!(matches!(
            rest.as_slice(),
            [
                Run::Tris(..),
                Run::Cover(_, 6),
                Run::Tris(..),
                Run::Tris(..)
            ]
        ));
        assert!(m.runs[1..=counted.len()] == counted, "before their cover");
        assert_eq!(
            counted_triangles(&m).len(),
            STENCIL_FILL_POINTS - 2,
            "as many as in a fan"
        );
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
        let wide: Vec<Pt> = square(0.0, STENCIL_FILL_POINTS)
            .iter()
            .map(|p| p.map(|v| v * 10.0))
            .collect();
        let rings = vec![wide, square(0.0, 32), square(0.5, 32)];
        let mut l = DrawLayer::new("c", "c", LayerKind::Copper, Rgba([200, 0, 0, 255]), true);
        l.items.push(Item::new(Prim::Fill { rings }));
        let m = GpuMesh::layer(&l.items, l.color, true, |_| true);
        let covers = |at: [f32; 2]| {
            let hits = counted_triangles(&m).into_iter().filter(|[a, b, c]| {
                let side = |a: &Pt, b: &Pt| {
                    (b[0] - a[0]) * (at[1] - a[1]) - (b[1] - a[1]) * (at[0] - a[0]) > 0.0
                };
                side(a, b) == side(b, c) && side(b, c) == side(c, a)
            });
            hits.count() % 2 == 1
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
