//! Drawing arrows and lines with OpenGL. Every arrow and every piece of a line is an instance of
//! one small mesh, so another phase fills one buffer and another scale none.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::cell::Cell;
use std::ops::Range;
use std::sync::{Arc, Weak};

use ecad_field::{Reading, V3, Validity};
use egui_glow::glow::{self, HasContext as _};

use super::legend::outline;
use super::pick::{ABOVE, Sight, head_length};
use super::{DOT, Drawn, Glyphs, Part, Shape, VectorLayer, VectorPaint};
use crate::field::gpu::{Coloured, Palettes};
use crate::field::kept::{Kept, ROOM};
use crate::glsl::{ContextId, Once, Program, filled, uniforms};
use crate::scene3d::{Orphan, abandon};

impl Part {
    /// How many numbers each vertex attribute of an instance has.
    fn attributes(self) -> &'static [i32] {
        match self {
            Self::Arrows | Self::Heads => &[3, 3, 2],
            Self::Dots | Self::Pieces => &[3, 2, 3, 2],
        }
    }

    /// How many bytes an instance has.
    fn stride(self) -> i32 {
        self.attributes().iter().sum::<i32>() * 4
    }
}

/// How a layer is drawn, one after the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pass {
    Outline,
    Soft,
    Solid,
}

struct Instances {
    vao: glow::VertexArray,
    buffer: glow::Buffer,
    part: Part,
    count: usize,
    /// The instance at which a draw call starts.
    first: Cell<usize>,
}

impl Instances {
    /// Draws some of them. Their array and their buffer are bound.
    fn draw(&self, gl: &glow::Context, range: &Range<usize>) {
        if self.first.replace(range.start) != range.start {
            start_at(gl, self.part, range.start);
        }
        let count = range.len() as i32;
        let from = match self.part {
            Part::Pieces | Part::Dots => {
                unsafe { gl.draw_arrays_instanced(glow::TRIANGLE_STRIP, 0, 4, count) };
                return;
            }
            Part::Arrows => 0,
            Part::Heads => CONE,
        };
        let (kind, offset) = (glow::UNSIGNED_SHORT, (from * size_of::<u16>()) as i32);
        let indices = (ARROW_INDICES - from) as i32;
        unsafe { gl.draw_elements_instanced(glow::TRIANGLES, indices, kind, offset, count) };
    }
}

uniforms!(
    /// Those of arrow.vert and line.vert with their fragment shaders. Each has a part of them.
    GlyphUniforms {
        vp,
        eye,
        pixel,
        lift,
        grow,
        head,
        fixed,
        viewport,
        radius,
        marks,
        least,
        flat,
        palette,
        density,
        clip,
    }
);

type GlyphProgram = Program<Coloured<GlyphUniforms>>;

/// The meshes that are drawn for each instance.
struct Meshes {
    arrow: glow::Buffer,
    indices: glow::Buffer,
    line: glow::Buffer,
}

/// Width of the outline in points.
const OUTLINE: f32 = 1.0;

/// The GL objects of one view's arrows and lines.
#[derive(Default)]
pub(crate) struct VectorGpu {
    context: Option<ContextId>,
    /// For arrows and for lines. Refused where the shaders do not build or instances cannot be drawn.
    programs: Once<[GlyphProgram; 2]>,
    meshes: Option<Meshes>,
    instances: Kept<(u64, Part), Instances, Weak<Glyphs>>,
    palettes: Palettes,
}

// SAFETY: as for the scene's buffers: raw GL handles, touched only on the thread of their context.
unsafe impl Send for VectorGpu {}

impl Drop for VectorGpu {
    fn drop(&mut self) {
        let Some(context) = self.context.take() else {
            return;
        };
        let instances = self.instances.drain();
        let mut left: Vec<Orphan> = instances
            .flat_map(|i| [Orphan::Array(i.vao), Orphan::Buffer(i.buffer)])
            .collect();
        left.extend(self.palettes.take());
        let meshes = self.meshes.take().into_iter();
        let meshes = meshes.flat_map(|m| [m.arrow, m.indices, m.line]);
        left.extend(meshes.map(Orphan::Buffer));
        let programs = self.programs.take().into_iter().flatten();
        left.extend(programs.map(|p| Orphan::Program(p.handle)));
        abandon(&context, left);
    }
}

/// Sides of the arrow.
const SIDES: u16 = 8;
/// Where the cone of the arrow begins in the indices.
const CONE: usize = SIDES as usize * 9;
const ARROW_INDICES: usize = SIDES as usize * 15;

/// A cylinder with a cone along it, as corners (see arrow.vert) and triangles, those of the cone
/// last.
fn arrow_mesh() -> (Vec<[f32; 4]>, Vec<u16>) {
    // The middle of the tail, the tip, the middle of the cone's foot, then for each side the ring of
    // the tail, the end of the shaft and the foot of the cone.
    let mut corners = vec![[0.0; 4], [0.0, 0.0, 2.0, 0.0], [0.0, 0.0, 1.0, 0.0]];
    for i in 0..SIDES {
        let (y, x) = (std::f32::consts::TAU * f32::from(i) / f32::from(SIDES)).sin_cos();
        corners.extend([(0.0, 1.0), (1.0, 1.0), (1.0, 2.0)].map(|(t, wide)| [x, y, t, wide]));
    }
    let ring = |side: u16| [0, 1, 2].map(|k| 3 + side % SIDES * 3 + k);
    let sides = (0..SIDES).map(|i| (ring(i), ring(i + 1)));
    let shaft = sides.clone();
    let shaft = shaft.flat_map(|([a, b, _], [c, d, _])| [0, a, c, a, c, b, b, c, d]);
    let cone = sides.flat_map(|([.., a], [.., b])| [2, a, b, a, b, 1]);
    (corners, shaft.chain(cone).collect())
}

/// Both ends of a line and both sides of it, as a strip.
const LINE_MESH: [f32; 8] = [0.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0];

fn near(p: V3) -> [f32; 3] {
    p.map(|v| v as f32)
}

/// The value and why there is none, as the shaders take them.
fn told(reading: Reading) -> [f32; 2] {
    let why = reading.validity();
    match reading {
        Reading::Value(v) if v.is_finite() => [v, 0.0],
        Reading::Value(_) => [0.0, f32::from(Validity::NotFinite as u8)],
        Reading::None(_) => [0.0, f32::from(why as u8)],
    }
}

/// The numbers of all instances of a part, one after the other.
fn numbers(layer: &VectorLayer, part: Part) -> Vec<f32> {
    let shape = layer.shape();
    let mut out: Vec<f32> = Vec::new();
    let mut put = |list: [&[f32]; 4]| out.extend(list.iter().flat_map(|l| l.iter()));
    match part {
        Part::Arrows => {
            for a in shape.arrows() {
                let value = told(Reading::Value(a.magnitude));
                put([&near(a.from), &near(a.vector), &value, &[]]);
            }
        }
        Part::Heads => {
            for h in shape.heads() {
                put([&near(h.at), &near(h.along), &told(h.reading), &[]]);
            }
        }
        Part::Dots => {
            for s in shape.dots() {
                let (at, value) = (near(s.at), told(s.reading));
                match s.on {
                    Some(on) => put([&at, &value, &near(on.normal), &[on.apart as f32, 0.0]]),
                    None => put([&at, &value, &at, &value]),
                }
            }
        }
        Part::Pieces => {
            for s in shape.segments() {
                let [a, b] = s.ends.map(near);
                let [va, vb] = s.readings.map(told);
                put([&a, &va, &b, &vb]);
            }
        }
    }
    out
}

fn program(
    gl: &glow::Context,
    name: &str,
    [vertex, fragment]: [&str; 2],
    attributes: &[&str],
) -> Option<GlyphProgram> {
    let vertex = format!("{}{vertex}", include_str!("place.glsl"));
    let shared = concat!(include_str!("../colors.glsl"), include_str!("vector.glsl"));
    let fragment = format!("{shared}{fragment}");
    Program::new(gl, name, [&vertex, &fragment], attributes)
}

/// Whether one draw call can draw many instances here. WebGL 2 always can.
fn has_instances(gl: &glow::Context) -> bool {
    let v = gl.version();
    v.is_embedded || (v.major, v.minor) >= (3, 3)
}

/// Has the vertex array that is bound read its instances from `first` on, out of the buffer that is
/// bound. A draw call cannot start at another instance in OpenGL 3.3 and WebGL 2.
fn start_at(gl: &glow::Context, part: Part, first: usize) {
    let stride = part.stride();
    let mut offset = first as i32 * stride;
    for (at, count) in (1..).zip(part.attributes()) {
        unsafe { gl.vertex_attrib_pointer_f32(at, *count, glow::FLOAT, false, stride, offset) };
        offset += count * 4;
    }
}

/// The buffers that layers need.
fn keys(layers: &[&VectorLayer]) -> impl Iterator<Item = (u64, Part)> {
    let of = |l: &&VectorLayer| (l.version, l.shape().parts());
    let all = layers.iter().map(of);
    all.flat_map(|(version, parts)| parts.iter().map(move |part| (version, *part)))
}

impl VectorGpu {
    fn adopt(&mut self, context: ContextId) {
        if self.context.as_ref() != Some(&context) {
            *self = Self::default();
            self.context = Some(context);
        }
    }

    /// Bytes of the arrows, lines and dots.
    pub fn size(&self) -> usize {
        self.instances.size() + self.palettes.size()
    }

    /// Whether arrows and lines cannot be drawn on this machine.
    pub fn is_unavailable(&self) -> bool {
        self.programs.is_refused()
    }

    /// Builds what all layers share. `None` when it cannot be built here.
    fn prepare(&mut self, gl: &glow::Context) -> Option<()> {
        self.programs.get_or(|| {
            if !has_instances(gl) {
                return None;
            }
            let arrow = [include_str!("arrow.vert"), include_str!("arrow.frag")];
            let line = [include_str!("line.vert"), include_str!("line.frag")];
            let of_arrow = ["a_corner", "a_from", "a_vector", "a_value"];
            let of_line = [
                "a_corner",
                "a_start",
                "a_start_value",
                "a_end",
                "a_end_value",
            ];
            let arrow = program(gl, "arrow", arrow, &of_arrow)?;
            let Some(line) = program(gl, "line", line, &of_line) else {
                unsafe { gl.delete_program(arrow.handle) };
                return None;
            };
            Some([arrow, line])
        })?;
        if self.meshes.is_none() {
            let (corners, indices) = arrow_mesh();
            // The indices belong to whatever vertex array is bound.
            unsafe { gl.bind_vertex_array(None) };
            let lists: [(u32, &[u8]); 3] = [
                (glow::ARRAY_BUFFER, bytemuck::cast_slice(&corners)),
                (glow::ELEMENT_ARRAY_BUFFER, bytemuck::cast_slice(&indices)),
                (glow::ARRAY_BUFFER, bytemuck::cast_slice(&LINE_MESH)),
            ];
            let made = lists.map(|(target, bytes)| filled(gl, target, bytes));
            let [Some(arrow), Some(indices), Some(line)] = made else {
                for buffer in made.into_iter().flatten() {
                    unsafe { gl.delete_buffer(buffer) };
                }
                return None;
            };
            self.meshes = Some(Meshes {
                arrow,
                indices,
                line,
            });
        }
        Some(())
    }

    /// A vertex array for a part, with an empty buffer.
    fn array(&self, gl: &glow::Context, part: Part) -> Option<Instances> {
        let meshes = self.meshes.as_ref()?;
        let (mesh, size, indices) = match part {
            Part::Arrows | Part::Heads => (meshes.arrow, 4, Some(meshes.indices)),
            Part::Dots | Part::Pieces => (meshes.line, 2, None),
        };
        unsafe {
            let vao = gl.create_vertex_array().ok()?;
            let Ok(buffer) = gl.create_buffer() else {
                gl.delete_vertex_array(vao);
                return None;
            };
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, indices);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(mesh));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, size, glow::FLOAT, false, 0, 0);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            for at in 1..=part.attributes().len() as u32 {
                gl.enable_vertex_attrib_array(at);
                gl.vertex_attrib_divisor(at, 1);
            }
            start_at(gl, part, 0);
            gl.bind_vertex_array(None);
            Some(Instances {
                vao,
                buffer,
                part,
                count: 0,
                first: Cell::new(0),
            })
        }
    }

    /// Uploads what `layers` have and the GPU has not. Buffers that are not kept are filled again
    /// before new ones are made, and freed when none is needed.
    fn upload(&mut self, gl: &glow::Context, layers: &[&VectorLayer]) {
        let mut spare = self.instances.turn(&keys(layers).collect(), ROOM);
        for layer in layers {
            for &part in layer.shape().parts() {
                let key = (layer.version, part);
                if self.instances.get(&key).is_some() {
                    continue;
                }
                let list = numbers(layer, part);
                let kept = spare.iter().position(|s| s.part == part);
                let made = match kept {
                    Some(i) => Some(spare.swap_remove(i)),
                    None => self.array(gl, part),
                };
                let Some(mut made) = made else {
                    continue;
                };
                let bytes: &[u8] = bytemuck::cast_slice(&list);
                made.count = bytes.len() / part.stride() as usize;
                unsafe {
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(made.buffer));
                    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
                }
                self.instances.insert(key, made, bytes.len(), layer.held());
            }
        }
        for unused in spare {
            unsafe {
                gl.delete_vertex_array(unused.vao);
                gl.delete_buffer(unused.buffer);
            }
        }
    }

    /// Takes up `layers`, all that this frame draws in one call of [`Self::paint`] or several.
    pub fn begin(&mut self, gl: &Arc<glow::Context>, layers: &[&VectorLayer]) {
        if self.context.is_none() && layers.is_empty() {
            return;
        }
        self.adopt(ContextId::of(gl));
        if layers.is_empty() || self.prepare(gl).is_some() {
            self.upload(gl, layers);
        }
    }

    /// Draws layers in order, by the depth test as it is set, and writes depth. `density` is the physical pixels of a
    /// point. The program and the vertex array are not those from before.
    pub fn paint(&mut self, gl: &glow::Context, layers: &[Drawn<'_>], sight: &Sight, density: f32) {
        if layers.is_empty() || self.meshes.is_none() {
            return;
        }
        let Some(programs) = self.programs.get() else {
            return;
        };
        let size = sight.rect.size() * density;
        for p in programs {
            let at = &p.at.own;
            unsafe {
                gl.use_program(Some(p.handle));
                gl.uniform_matrix_4_f32_slice(at.vp.as_ref(), false, &sight.vp);
                gl.uniform_4_f32_slice(at.eye.as_ref(), &sight.eye);
                gl.uniform_1_f32(at.pixel.as_ref(), sight.pixel(size.y));
                gl.uniform_2_f32(at.viewport.as_ref(), size.x, size.y);
                gl.uniform_4_f32_slice(at.clip.as_ref(), sight.clip.as_flattened());
                gl.uniform_1_i32(at.palette.as_ref(), 0);
                gl.uniform_1_f32(at.density.as_ref(), density);
            }
        }
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::POLYGON_OFFSET_FILL);
        }
        for layer in layers {
            self.draw(gl, *layer, sight, density);
        }
        unsafe {
            gl.bind_vertex_array(None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    /// Draws one layer: the outlines, then what they are around. What the driver refuses is left
    /// out.
    fn draw(
        &mut self,
        gl: &glow::Context,
        Drawn { layer, only }: Drawn<'_>,
        sight: &Sight,
        density: f32,
    ) -> Option<()> {
        let scale = layer.paint().scale();
        let palette = match scale {
            Some(scale) => Some(self.palettes.get(gl, scale.palette())?),
            None => None,
        };
        let opaque = |c: [u8; 3]| {
            let [r, g, b] = c.map(|v| f32::from(v) / 255.0);
            [r, g, b, 1.0]
        };
        let ink = match layer.paint() {
            VectorPaint::Flat(c) => opaque(*c),
            VectorPaint::Magnitude(_) => [0.0; 4],
        };
        let edge = opaque(outline(layer.kind()));
        let programs = self.programs.get()?;
        for p in programs {
            unsafe {
                gl.use_program(Some(p.handle));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, palette);
            }
            if let Some(scale) = scale {
                p.at.scale.set(gl, scale);
            }
        }
        let width = layer.shape().width() / 2.0;
        let marks = matches!(layer.shape(), Shape::Dots(_));
        let dot = if marks { 0.0 } else { DOT };
        // The outlines all lie behind: that of one piece would else cover its neighbour, as it is
        // wider than the piece. Then the soft edges, which must not keep what comes after them from
        // the same pixel, and last what is solid.
        for pass in [Pass::Outline, Pass::Soft, Pass::Solid] {
            let (color, grow) = match pass {
                Pass::Outline => (edge, OUTLINE),
                Pass::Soft | Pass::Solid => (ink, 0.0),
            };
            unsafe { gl.depth_mask(pass == Pass::Solid) };
            for &part in layer.shape().parts() {
                let Some(i) = self.instances.get(&(layer.version, part)) else {
                    continue;
                };
                if i.count == 0 {
                    continue;
                }
                let line = matches!(part, Part::Pieces | Part::Dots);
                // Arrows have hard edges.
                if !line && pass == Pass::Soft {
                    continue;
                }
                let p = &programs[usize::from(line)];
                let at = &p.at.own;
                let half = if part == Part::Dots { dot } else { width };
                let fixed = if part == Part::Heads {
                    head_length(width) * density
                } else {
                    0.0
                };
                let lift = if part == Part::Heads { ABOVE } else { 0.0 };
                unsafe {
                    gl.use_program(Some(p.handle));
                    gl.uniform_4_f32_slice(at.flat.as_ref(), &color);
                    gl.uniform_1_f32(at.lift.as_ref(), sight.lift + lift);
                    gl.uniform_1_f32(at.grow.as_ref(), grow * density);
                    gl.uniform_1_f32(at.head.as_ref(), layer.shape().head());
                    gl.uniform_1_f32(at.fixed.as_ref(), fixed);
                    gl.uniform_1_f32(at.radius.as_ref(), (half + grow) * density);
                    gl.uniform_1_i32(at.marks.as_ref(), i32::from(marks));
                    let least = if pass == Pass::Solid { 0.99 } else { 0.05 };
                    gl.uniform_1_f32(at.least.as_ref(), least);
                    gl.bind_vertex_array(Some(i.vao));
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(i.buffer));
                }
                let all = 0..i.count;
                for range in only.unwrap_or(std::slice::from_ref(&all)) {
                    i.draw(gl, range);
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene3d::Scene3dData;
    use ecad_field::arrows::{Arrow, Still};
    use ecad_field::{Arrows, FieldInfo, SnapshotKey};

    #[test]
    fn a_zero_vector_is_a_dot_and_every_number_uploaded_is_finite() {
        let arrow = |vector: V3, magnitude| Arrow {
            from: [1.0, 2.0, 3.0],
            vector,
            magnitude,
            sample: 0,
            at: [1.0, 2.0, 3.0],
            shortened: false,
        };
        let arrows = Arrows {
            items: vec![
                arrow([0.0, 0.0, 2.0], 5.0),
                arrow([0.0; 3], 0.0),
                arrow([f64::INFINITY, 0.0, 0.0], 1.0),
                arrow([1.0, 0.0, 0.0], f32::NAN),
            ],
            zero: vec![Still {
                at: [4.0; 3],
                sample: 1,
            }],
            ..Arrows::default()
        };
        let layer = VectorLayer::arrows(
            &Scene3dData::default(),
            FieldInfo::default(),
            SnapshotKey::default(),
            arrows,
            VectorPaint::Flat([0; 3]),
        );
        let list = numbers(&layer, Part::Arrows);
        assert_eq!(list[..8], [1.0, 2.0, 3.0, 0.0, 0.0, 2.0, 5.0, 0.0]);
        assert_eq!(list[14..], [0.0, 3.0], "not a number");
        let dots = numbers(&layer, Part::Dots);
        assert_eq!(dots, [4.0, 4.0, 4.0, 0.0, 0.0, 4.0, 4.0, 4.0, 0.0, 0.0]);
        assert!(list.iter().chain(&dots).all(|v| v.is_finite()));
        assert_eq!(numbers(&layer, Part::Pieces).len(), 0);
    }

    /// How often each edge is used, by its corners.
    fn edges(indices: &[u16]) -> std::collections::BTreeMap<[u16; 2], usize> {
        let mut out = std::collections::BTreeMap::new();
        for &[a, b, c] in indices.as_chunks::<3>().0 {
            for [p, q] in [[a, b], [b, c], [c, a]] {
                *out.entry([p.min(q), p.max(q)]).or_default() += 1;
            }
        }
        out
    }

    #[test]
    fn the_arrow_is_closed_and_ends_in_a_point() {
        let (corners, indices) = arrow_mesh();
        assert_eq!((corners.len(), indices.len()), (27, ARROW_INDICES));
        assert!(indices.iter().all(|i| usize::from(*i) < corners.len()));
        let tips: Vec<_> = corners.iter().filter(|c| c[2] > 1.5).collect();
        assert!(matches!(tips.as_slice(), [[.., wide]] if *wide == 0.0));
        let (shaft, cone) = indices.split_at(CONE);
        // The cone alone is what a head on a line shows, so it has no opening.
        assert!(edges(cone).values().all(|n| *n == 2));
        // The shaft is open where it ends in the foot of the cone.
        let open: Vec<_> = edges(shaft).into_iter().filter(|(_, n)| *n != 2).collect();
        assert_eq!(open.len(), usize::from(SIDES));
        let at_neck = |i: u16| corners[usize::from(i)][2..] == [1.0, 1.0];
        assert!(
            open.iter()
                .all(|([a, b], n)| *n == 1 && at_neck(*a) && at_neck(*b))
        );
    }

    #[test]
    fn a_layer_has_buffers_for_what_its_shape_can_have_only() {
        let scene = Scene3dData::default();
        let paint = || VectorPaint::Flat([0; 3]);
        let (info, now) = (FieldInfo::default, SnapshotKey::default());
        let arrows = VectorLayer::arrows(&scene, info(), now, Arrows::default(), paint());
        let scale = ecad_field::ColorScale::linear(0.0, 1.0).unwrap();
        let dots = VectorLayer::dots(&scene, info(), Vec::new(), scale);
        let made = ecad_field::StreamLines::supplied(Vec::new(), now).unwrap();
        let style = super::super::LineStyle::default();
        let lines = VectorLayer::lines(&scene, info(), made, style, paint()).unwrap();
        let of = |l: &VectorLayer| keys(&[l]).map(|(_, part)| part).collect::<Vec<_>>();
        assert_eq!(of(&arrows), [Part::Dots, Part::Arrows]);
        assert_eq!(of(&dots), [Part::Dots]);
        assert_eq!(of(&lines), [Part::Pieces, Part::Heads]);
    }
}
