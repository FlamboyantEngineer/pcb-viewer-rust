//! Drawing arrows and lines with OpenGL. Every arrow and every piece of a line is an instance of
//! one small mesh, so another phase fills one buffer and another scale none.
#![expect(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "each block only makes glow calls, with the context egui made current and handles of that context"
)]

use std::collections::HashMap;
use std::sync::Arc;

use ecad_field::{Palette, Reading, V3, Validity};
use egui_glow::glow::{self, HasContext as _};

use super::legend::outline;
use super::pick::{ABOVE, Sight, head_length};
use super::{VectorLayer, VectorPaint};
use crate::field::gpu::texture;
use crate::glsl::ContextId;
use crate::scene3d::{Orphan, abandon};

/// The part of a layer that a buffer holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Arrows,
    Dots,
    Pieces,
    Heads,
}

impl Part {
    /// How many numbers each vertex attribute of an instance has.
    fn attributes(self) -> &'static [i32] {
        match self {
            Self::Arrows | Self::Heads => &[3, 3, 2],
            Self::Dots | Self::Pieces => &[3, 2, 3, 2],
        }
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
    count: i32,
    /// Bytes uploaded.
    size: usize,
}

struct Program {
    program: glow::Program,
    uniforms: HashMap<&'static str, glow::UniformLocation>,
}

/// The names of the uniforms of both programs.
const UNIFORMS: [&str; 20] = [
    "u_vp",
    "u_eye",
    "u_pixel",
    "u_lift",
    "u_grow",
    "u_head",
    "u_fixed",
    "u_viewport",
    "u_radius",
    "u_least",
    "u_flat",
    "u_palette",
    "u_log",
    "u_wrap",
    "u_offset",
    "u_gain",
    "u_low",
    "u_high",
    "u_density",
    "u_clip[0]",
];

/// Width of the outline in points.
const OUTLINE: f32 = 1.0;

/// The GL objects of one view's arrows and lines.
#[derive(Default)]
pub(crate) struct VectorGpu {
    context: Option<ContextId>,
    /// For arrows and for lines.
    programs: Option<[Program; 2]>,
    /// The meshes that are drawn for each instance, and how many vertices they have.
    meshes: Option<[(glow::Buffer, i32); 2]>,
    /// The shaders do not build here, or instances cannot be drawn.
    pub failed: bool,
    instances: HashMap<(u64, Part), Instances>,
    palettes: HashMap<Palette, glow::Texture>,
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
            .flat_map(|(_, i)| [Orphan::Array(i.vao), Orphan::Buffer(i.buffer)])
            .collect();
        left.extend(self.palettes.drain().map(|(_, t)| Orphan::Texture(t)));
        let meshes = self.meshes.take().into_iter().flatten();
        left.extend(meshes.map(|(buffer, _)| Orphan::Buffer(buffer)));
        let programs = self.programs.take().into_iter().flatten();
        left.extend(programs.map(|p| Orphan::Program(p.program)));
        abandon(&context, left);
    }
}

/// A cylinder with a cone along it, as triangles: see arrow.vert.
fn arrow_mesh() -> Vec<f32> {
    const SIDES: u32 = 8;
    let mut out = Vec::new();
    for i in 0..SIDES {
        let around = |k: u32| {
            let (s, c) = (std::f32::consts::TAU * k as f32 / SIDES as f32).sin_cos();
            [c, s]
        };
        let (a, b) = (around(i), around(i + 1));
        let mut put = |[x, y]: [f32; 2], along: f32, wide: f32| out.extend([x, y, along, wide]);
        // The tail's face, the shaft, the foot of the cone and the cone.
        for (at, along, wide) in [
            (a, 0.0, 0.0),
            (a, 0.0, 1.0),
            (b, 0.0, 1.0),
            (a, 0.0, 1.0),
            (b, 0.0, 1.0),
            (a, 1.0, 1.0),
            (a, 1.0, 1.0),
            (b, 0.0, 1.0),
            (b, 1.0, 1.0),
            (a, 1.0, 0.0),
            (a, 1.0, 2.0),
            (b, 1.0, 2.0),
            (a, 1.0, 2.0),
            (b, 1.0, 2.0),
            (a, 2.0, 0.0),
        ] {
            put(at, along, wide);
        }
    }
    out
}

/// Both ends of a line and both sides of it, as a strip.
const LINE_MESH: [f32; 8] = [0.0, -1.0, 0.0, 1.0, 1.0, -1.0, 1.0, 1.0];

fn near(p: V3) -> [f32; 3] {
    p.map(|v| v as f32)
}

/// `NO_DATA` of colors.glsl: a sample whose value is missing has the sign of the list of gaps.
const NO_DATA: f32 = 4.0;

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
                let at = near(s.at);
                let mut value = told(s.reading);
                if s.reading == Reading::None(Validity::Missing) {
                    value[1] = NO_DATA;
                }
                put([&at, &value, &at, &value]);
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
) -> Option<Program> {
    let vertex = format!("{}{vertex}", include_str!("place.glsl"));
    let shared = concat!(include_str!("../colors.glsl"), include_str!("vector.glsl"));
    let fragment = format!("{shared}{fragment}");
    let program = crate::glsl::compile(gl, name, &vertex, &fragment, attributes)?;
    let at = |name| unsafe { gl.get_uniform_location(program, name) };
    let uniforms = UNIFORMS.iter().filter_map(|n| Some((*n, at(n)?))).collect();
    Some(Program { program, uniforms })
}

/// Whether one draw call can draw many instances here. WebGL 2 always can.
fn has_instances(gl: &glow::Context) -> bool {
    let v = gl.version();
    v.is_embedded || (v.major, v.minor) >= (3, 3)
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
        self.instances.values().map(|i| i.size).sum::<usize>() + self.palettes.len() * 1024
    }

    /// Builds what all layers share. `None` when it cannot be built here.
    fn prepare(&mut self, gl: &glow::Context) -> Option<()> {
        if self.programs.is_none() && !self.failed {
            self.programs = has_instances(gl)
                .then(|| {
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
                        unsafe { gl.delete_program(arrow.program) };
                        return None;
                    };
                    Some([arrow, line])
                })
                .flatten();
            self.failed = self.programs.is_none();
        }
        if self.programs.is_some() && self.meshes.is_none() {
            let filled = |list: &[f32], each: usize| unsafe {
                let buffer = gl.create_buffer().ok()?;
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
                let bytes = bytemuck::cast_slice(list);
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
                Some((buffer, (list.len() / each) as i32))
            };
            let arrow = filled(&arrow_mesh(), 4)?;
            let Some(line) = filled(&LINE_MESH, 2) else {
                unsafe { gl.delete_buffer(arrow.0) };
                return None;
            };
            self.meshes = Some([arrow, line]);
        }
        self.meshes.map(|_| ())
    }

    fn palette(&mut self, gl: &glow::Context, palette: Palette) -> Option<glow::Texture> {
        if let Some(t) = self.palettes.get(&palette) {
            return Some(*t);
        }
        let format = (glow::RGBA8, glow::RGBA, glow::UNSIGNED_BYTE);
        let t = texture(gl, [256, 1], format, Some(palette.table().as_flattened()))?;
        self.palettes.insert(palette, t);
        Some(t)
    }

    /// A vertex array for a part, with an empty buffer.
    fn array(&self, gl: &glow::Context, part: Part) -> Option<Instances> {
        let [arrow, line] = self.meshes?;
        let (mesh, size) = match part {
            Part::Arrows | Part::Heads => (arrow.0, 4),
            Part::Dots | Part::Pieces => (line.0, 2),
        };
        unsafe {
            let vao = gl.create_vertex_array().ok()?;
            let Ok(buffer) = gl.create_buffer() else {
                gl.delete_vertex_array(vao);
                return None;
            };
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(mesh));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, size, glow::FLOAT, false, 0, 0);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            let stride = part.attributes().iter().sum::<i32>() * 4;
            let mut offset = 0;
            for (at, count) in (1..).zip(part.attributes()) {
                gl.enable_vertex_attrib_array(at);
                gl.vertex_attrib_pointer_f32(at, *count, glow::FLOAT, false, stride, offset);
                gl.vertex_attrib_divisor(at, 1);
                offset += count * 4;
            }
            gl.bind_vertex_array(None);
            Some(Instances {
                vao,
                buffer,
                part,
                count: 0,
                size: 0,
            })
        }
    }

    /// Uploads what `layers` have and the GPU has not. Buffers that no layer uses any more are filled
    /// again before new ones are made, and freed when none is needed.
    fn upload(&mut self, gl: &glow::Context, layers: &[&VectorLayer]) {
        let wanted: std::collections::HashSet<u64> = layers.iter().map(|l| l.version).collect();
        let old = self.instances.extract_if(|(v, _), _| !wanted.contains(v));
        let mut spare: Vec<Instances> = old.map(|(_, i)| i).collect();
        for layer in layers {
            for part in [Part::Arrows, Part::Dots, Part::Pieces, Part::Heads] {
                let key = (layer.version, part);
                if self.instances.contains_key(&key) {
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
                let each = part.attributes().iter().sum::<i32>() as usize;
                made.count = (list.len() / each) as i32;
                let bytes: &[u8] = bytemuck::cast_slice(&list);
                made.size = bytes.len();
                unsafe {
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(made.buffer));
                    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::DYNAMIC_DRAW);
                }
                self.instances.insert(key, made);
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
    pub fn paint(
        &mut self,
        gl: &glow::Context,
        layers: &[&VectorLayer],
        sight: &Sight,
        density: f32,
    ) {
        if layers.is_empty() || self.meshes.is_none() {
            return;
        }
        let Some(programs) = &self.programs else {
            return;
        };
        let size = sight.rect.size() * density;
        for p in programs {
            let u = |name: &str| p.uniforms.get(name);
            unsafe {
                gl.use_program(Some(p.program));
                gl.uniform_matrix_4_f32_slice(u("u_vp"), false, &sight.vp);
                gl.uniform_4_f32_slice(u("u_eye"), &sight.eye);
                gl.uniform_1_f32(u("u_pixel"), sight.pixel(size.y));
                gl.uniform_2_f32(u("u_viewport"), size.x, size.y);
                gl.uniform_4_f32_slice(u("u_clip[0]"), sight.clip.as_flattened());
                gl.uniform_1_i32(u("u_palette"), 0);
                gl.uniform_1_f32(u("u_density"), density);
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
            self.draw(gl, layer, sight, density);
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
        layer: &VectorLayer,
        sight: &Sight,
        density: f32,
    ) -> Option<()> {
        let scale = layer.paint().scale();
        let palette = match scale {
            Some(scale) => Some(self.palette(gl, scale.palette())?),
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
        let programs = self.programs.as_ref()?;
        let [arrow_mesh, line_mesh] = self.meshes?;
        for p in programs {
            let u = |name: &str| p.uniforms.get(name);
            unsafe {
                gl.use_program(Some(p.program));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, palette);
                if let Some(c) = scale.map(ecad_field::ColorScale::coefficients) {
                    gl.uniform_1_i32(u("u_log"), i32::from(c.log));
                    gl.uniform_1_i32(u("u_wrap"), i32::from(c.wrap));
                    gl.uniform_1_f32(u("u_offset"), c.offset);
                    gl.uniform_1_f32(u("u_gain"), c.gain);
                    gl.uniform_1_f32(u("u_low"), c.low);
                    gl.uniform_1_f32(u("u_high"), c.high);
                }
            }
        }
        let width = layer.shape().width() / 2.0;
        // The outlines all lie behind: that of one piece would else cover its neighbour, as it is
        // wider than the piece. Then the soft edges, which must not keep what comes after them from
        // the same pixel, and last what is solid.
        for pass in [Pass::Outline, Pass::Soft, Pass::Solid] {
            let (color, grow) = match pass {
                Pass::Outline => (edge, OUTLINE),
                Pass::Soft | Pass::Solid => (ink, 0.0),
            };
            unsafe { gl.depth_mask(pass == Pass::Solid) };
            // Heads last, on their lines.
            for part in [Part::Pieces, Part::Dots, Part::Arrows, Part::Heads] {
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
                let u = |name: &str| p.uniforms.get(name);
                let half = if part == Part::Dots { layer.dot } else { width };
                let fixed = if part == Part::Heads {
                    head_length(width) * density
                } else {
                    0.0
                };
                let lift = if part == Part::Heads { ABOVE } else { 0.0 };
                unsafe {
                    gl.use_program(Some(p.program));
                    gl.uniform_4_f32_slice(u("u_flat"), &color);
                    gl.uniform_1_f32(u("u_lift"), sight.lift + lift);
                    gl.uniform_1_f32(u("u_grow"), grow * density);
                    gl.uniform_1_f32(u("u_head"), layer.shape().head());
                    gl.uniform_1_f32(u("u_fixed"), fixed);
                    gl.uniform_1_f32(u("u_radius"), (half + grow) * density);
                    let least = if pass == Pass::Solid { 0.99 } else { 0.05 };
                    gl.uniform_1_f32(u("u_least"), least);
                    gl.bind_vertex_array(Some(i.vao));
                    let (mode, mesh) = if line {
                        (glow::TRIANGLE_STRIP, line_mesh)
                    } else {
                        (glow::TRIANGLES, arrow_mesh)
                    };
                    gl.draw_arrays_instanced(mode, 0, mesh.1, i.count);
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

    #[test]
    fn the_arrow_is_closed_and_ends_in_a_point() {
        let mesh = arrow_mesh();
        let corners = mesh.as_chunks::<4>().0;
        assert_eq!(corners.len(), 8 * 15);
        let tips = corners.iter().filter(|c| c[2] > 1.5);
        assert!(tips.clone().all(|c| c[3] == 0.0) && tips.count() == 8);
    }
}
