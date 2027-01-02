//! What a frame shows, and how each mesh of it is drawn: decided here without OpenGL, and carried out by
//! `gl.rs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};

use ecad_field::V3;
use ecad_field::geometry::{add, cross, length, scaled, sub};

use super::Filter;
use super::clip::Equations;
use super::fields::FieldFrame;
use super::look::{Look, is_drawn_as_lines, material};
use super::vectors::VectorFrame;
use super::{
    BufferKey, Clip, CpuMesh, EMPTY_BOX, MeshId, Scene3dData, Surface, cut, grow, normal_matrix,
};
use crate::field::gpu::is_mirrored;
use crate::material::Sign;

/// Where a frame is seen from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Eye {
    /// The view-projection matrix, column-major.
    pub vp: [f32; 16],
    /// [`OrbitCamera::viewpoint`](super::OrbitCamera::viewpoint).
    pub at: [f32; 3],
    pub forward: [f32; 3],
    /// The height of the picture in pixels.
    pub height: f32,
}

/// All that a frame shows.
#[derive(Clone, Copy)]
pub(super) struct Frame<'a> {
    pub data: &'a Scene3dData,
    /// The copper of a highlighted net.
    pub net: Option<&'a Scene3dData>,
    pub look: Look,
    pub eye: Eye,
    /// The components that are highlighted.
    pub selected: &'a BTreeSet<usize>,
    pub filter: &'a Filter,
    pub fields: &'a FieldFrame,
    pub vectors: &'a VectorFrame,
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

/// Which mesh of a frame it is.
#[derive(Debug, Clone, Copy)]
enum Source<'a> {
    /// One of the scene, by its place there.
    Scene(usize),
    /// One of the highlighted net, by its place there.
    Net(usize),
    Cap(&'a cut::Cap),
}

impl<'a> Frame<'a> {
    /// The faces of the cuts.
    fn caps(&self) -> &'a [cut::Cap] {
        &self.fields.cut.caps
    }

    /// Every mesh of the frame, also the hidden ones: those of the scene, then the net's, then the cut
    /// faces.
    fn sources(&self) -> impl Iterator<Item = (Source<'a>, &'a CpuMesh)> + use<'a> {
        let scene = self.data.meshes.iter().enumerate();
        let scene = scene.map(|(i, m)| (Source::Scene(i), m));
        let net = self
            .net
            .into_iter()
            .flat_map(|n| n.meshes.iter().enumerate());
        let net = net.map(|(i, m)| (Source::Net(i), m));
        let caps = self.caps().iter();
        let caps = caps.filter_map(|c| Some((Source::Cap(c), c.mesh()?)));
        scene.chain(net).chain(caps)
    }

    /// The same without where they are from.
    pub fn meshes(&self) -> impl Iterator<Item = &'a CpuMesh> + use<'a> {
        self.sources().map(|(_, m)| m)
    }

    /// Those that are shown and can be seen.
    fn seen(&self) -> impl Iterator<Item = (Source<'a>, &'a CpuMesh)> {
        let all = self.sources();
        all.filter(|(_, m)| self.filter.has(m) && !out_of_view(&self.eye.vp, &m.bounds))
    }
}

/// How opaque a mesh of a frame is drawn, from 0 to 1, with what a field, a highlight and the look of its
/// instance leave of it. `painted` is the look of a piece in another colour, which has these in its
/// presence. The one place that decides it: the renderer sorts by the result and gives it to the shader.
fn opacity_of(
    frame: &Frame<'_>,
    source: Source<'_>,
    mesh: &CpuMesh,
    painted: Option<super::materials::Look>,
    is_lines: bool,
) -> f32 {
    let fields = frame.fields;
    match (source, painted) {
        // Lines are opaque, whatever the faces are.
        (_, Some(look)) if is_lines => look.presence,
        (_, Some(look)) => look.presence * look.color[3],
        // The copper of a net stands out from a field and a highlight, and goes with its board.
        (Source::Net(_), None) => fields.looks.seen(mesh.id),
        (Source::Cap(cap), None) if cap.on_net => fields.looks.seen(mesh.id),
        // A cut face is solid, as that of a clear model is.
        (Source::Cap(cap), None) => fields.presence(cap.of, mesh.id),
        (Source::Scene(i), None) => {
            let own = if is_lines { 1.0 } else { mesh.color[3] };
            own * fields.presence(i, mesh.id)
        }
    }
}

/// When a mesh is drawn. All opaque copper is resolved first. A thin laminate is one optical film, so only
/// its near face is blended over the far-side conductors. What is see-through comes last, blended without
/// writing depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pass {
    Opaque,
    Film,
    /// A see-through colour on a mesh that is opaque. It is seen where that mesh is and nowhere else, so it
    /// needs no order among what is see-through.
    Light,
    Translucent,
}

impl Pass {
    fn of(shading: Shading, opacity: f32, own: f32) -> Self {
        let is_film = matches!(shading, Shading::Surface(Surface::FlexLaminate, _));
        if is_film && opacity >= own {
            Self::Film
        } else if opacity < 0.999 {
            Self::Translucent
        } else {
            Self::Opaque
        }
    }
}

/// How the faces of a mesh are shaded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Shading {
    /// As its material, with how metallic and how rough that is.
    Surface(Surface, [f32; 2]),
    /// In one colour with a [`Sign`](crate::material::Sign) of this size: no weave, grain or gloss that could be taken for a
    /// material.
    Painted { sign: i32, period: f32 },
    /// The face of a cut, with the distance between the lines of its hatch and the angle of the way
    /// across them, in degrees.
    Cut { period: f32, lean: f32 },
    /// The edges of the triangles in place of the faces.
    Lines,
}

/// What the program and OpenGL are set to for a draw. Copies of one mesh with the same are drawn at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Setting {
    /// `u_surface` in `scene.frag`.
    pub surface: i32,
    /// `u_pattern` there.
    pub pattern: i32,
    /// Across the lines of a hatch.
    pub lean: [f32; 2],
    pub emission: [f32; 3],
    pub tint: [f32; 4],
    pub fade: [f32; 4],
    /// The width in pixels of the gaps that let a field show through.
    pub gaps: f32,
    pub clip: Equations,
    /// Factor and units of `glPolygonOffset`.
    pub offset: (f32, f32),
    /// Whether a field with the depth of the mesh was drawn before it. The mesh is left out there.
    pub is_under: bool,
    /// Whether its triangles wind the other way round.
    pub is_mirrored: bool,
}

impl Setting {
    /// For a mesh that nothing lights, tints, fades or moves.
    fn of(shading: Shading, clip: Equations, mesh: &CpuMesh) -> Self {
        let model = Surface::Model as i32;
        let (surface, pattern, lean) = match shading {
            Shading::Surface(surface, _) => (surface as i32, 0, [0.0; 2]),
            Shading::Painted { sign, .. } => (model, sign, [0.0; 2]),
            Shading::Cut { lean, .. } => {
                let (sin, cos) = lean.to_radians().sin_cos();
                (cut::SHADING, 0, [cos, sin])
            }
            Shading::Lines => (model, 0, [0.0; 2]),
        };
        Self {
            surface,
            pattern,
            lean,
            emission: [0.0; 3],
            tint: [0.0; 4],
            fade: [0.0; 4],
            gaps: 0.0,
            clip,
            offset: (0.0, 0.0),
            is_under: false,
            is_mirrored: is_mirrored(&mesh.transform),
        }
    }
}

/// A colour over what a mesh looks like, which the shader mixes in. So it is where the mesh is seen and nowhere
/// else, however near to other surfaces that lies.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Light {
    pub color: [f32; 3],
    /// How much of it there is, from 0 to 1.
    pub amount: f32,
}

fn mixed(from: [f32; 3], to: [f32; 3], amount: f32) -> [f32; 3] {
    std::array::from_fn(|k| from[k] + (to[k] - from[k]) * amount)
}

impl Light {
    /// This one with another over it, as one.
    fn under(self, over: Self) -> Self {
        let amount = self.amount + over.amount * (1.0 - self.amount);
        if amount <= 0.0 {
            return self;
        }
        Self {
            color: mixed(self.color, over.color, over.amount / amount),
            amount,
        }
    }
}

/// A mesh, or some of its triangles, with all that decides how it is drawn.
#[derive(Debug, Clone)]
pub(super) struct Draw<'a> {
    pub mesh: &'a CpuMesh,
    /// Its triangles when they are not all of the mesh.
    pub indices: Option<Arc<[u32]>>,
    pub pass: Pass,
    pub shading: Shading,
    pub color: [f32; 3],
    pub opacity: f32,
    pub light: Light,
    pub setting: Setting,
    /// The mesh of the scene that a cut face is in, or itself.
    pub body: &'a CpuMesh,
    pub is_cap: bool,
}

/// Which meshes get one hatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    /// The layers of the board of an instance.
    Board(u32),
    Component(u32, usize),
    /// One body of an instance that is no board, by the index of its first mesh.
    Body(u32, u32),
}

/// The angles of the way across the lines of a hatch. The first two are for boards.
const LEANS: [f32; 6] = [45.0, 135.0, 75.0, 165.0, 15.0, 105.0];

impl Part {
    /// `bodies` has the first mesh of those that are a body with others.
    fn of(mesh: &CpuMesh, bodies: &HashMap<MeshId, u32>) -> Self {
        match mesh.id.component {
            Some(component) => Self::Component(mesh.id.instance, component),
            None if mesh.is_model() => {
                let first = bodies.get(&mesh.id).copied().unwrap_or(mesh.id.index);
                Self::Body(mesh.id.instance, first)
            }
            None => Self::Board(mesh.id.instance),
        }
    }

    /// The lean of its hatch, which follows from its numbers alone, so that it stays when others come or
    /// move. No component leans as a board does, and up to six bodies that follow each other all lean
    /// their own way.
    fn lean(self) -> f32 {
        let at = match self {
            Self::Board(instance) => instance as usize % 2,
            Self::Component(instance, component) => {
                2 + (instance as usize).wrapping_add(component) % 4
            }
            Self::Body(instance, body) => (instance as usize + body as usize) % LEANS.len(),
        };
        LEANS[at]
    }
}

/// The distance between the lines of the hatch of a part of this size, in millimetres. It grows slower
/// than the part, so that a chip has a few lines and a housing many, and only in steps of two, so that a
/// small difference is not seen.
fn hatch(size: f64) -> f32 {
    (0.06 * size.max(1e-3).powf(0.7)).log2().round().exp2() as f32
}

/// The parts that are cut.
#[derive(Default)]
struct CutParts {
    /// The index of the first mesh of its body, for each mesh of a body that is no component.
    bodies: HashMap<MeshId, u32>,
    /// The diagonal of the largest mesh of each in its own frame, which stays while the part and others are
    /// moved and turned.
    sizes: HashMap<Part, f64>,
}

impl CutParts {
    fn of(frame: &Frame<'_>, boxes: &mut Boxes) -> Self {
        let caps = || frame.caps().iter().filter_map(|c| c.mesh());
        let added: HashSet<u32> = (caps())
            .filter(|m| m.id.component.is_none() && m.is_model())
            .map(|m| m.id.instance)
            .collect();
        let bodies = bodies(&frame.data.meshes, &added, boxes);
        let parts = caps().map(|m| (Part::of(m, &bodies), 0.0));
        let mut sizes: HashMap<Part, f64> = parts.collect();
        if !sizes.is_empty() {
            for mesh in &frame.data.meshes {
                if let Some(size) = sizes.get_mut(&Part::of(mesh, &bodies)) {
                    *size = size.max(diagonal(mesh, boxes));
                }
            }
        }
        Self { bodies, sizes }
    }

    /// The hatch of the cut face `mesh`.
    fn shading(&self, mesh: &CpuMesh) -> Shading {
        let part = Part::of(mesh, &self.bodies);
        Shading::Cut {
            period: hatch(self.sizes.get(&part).copied().unwrap_or_default()),
            lean: part.lean(),
        }
    }
}

/// How large a mesh is in the scene, however it is turned.
fn diagonal(mesh: &CpuMesh, boxes: &mut Boxes) -> f64 {
    let (low, high) = boxes.of(mesh);
    // A scale in the transform makes the body larger, and a turn does not.
    let along = |k: usize| {
        let axis = mesh.transform.as_chunks::<4>().0[k];
        let scale = axis[..3].iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
        f64::from(high[k] - low[k]).max(0.0).powi(2) * scale
    };
    (along(0) + along(1) + along(2)).sqrt()
}

/// Which added meshes are one body: the surface of a body in several colours comes in as many meshes, one
/// after the other, and is closed only with the last. Each mesh gets the index of the first. This looks at the
/// surfaces and not at what a plane crosses, so that the hatch stays while the plane moves.
fn bodies(meshes: &[CpuMesh], of: &HashSet<u32>, boxes: &mut Boxes) -> HashMap<MeshId, u32> {
    let mut out = HashMap::new();
    let added = |m: &&CpuMesh| m.id.component.is_none() && m.is_model();
    let own = meshes.iter().filter(|m| of.contains(&m.id.instance));
    // The first mesh of a body that is not closed yet, and what its meshes add up to.
    let mut open: Option<(&CpuMesh, Flux)> = None;
    for mesh in own.filter(added) {
        let flux = boxes.flux(mesh);
        let first = if flux.is_closed() {
            // A body of its own, which can stand between the colours of another.
            mesh
        } else {
            let bits = |m: &CpuMesh| (m.id.instance, m.transform.map(f32::to_bits));
            let with = open.take().filter(|(first, _)| bits(first) == bits(mesh));
            let (first, all) = with.map_or((mesh, flux), |(first, sum)| (first, sum.and(&flux)));
            open = (!all.is_closed()).then_some((first, all));
            first
        };
        out.insert(mesh.id, first.id.index);
    }
    out
}

/// What the places on a surface and the way it faces add up to. For a closed one the areas cancel out, and
/// each axis gives the volume with itself and nothing with another. An open one can do so only by chance.
#[derive(Debug, Clone, Copy, Default)]
struct Flux {
    /// The sum of the areas, as vectors.
    area: V3,
    /// For each axis the sum of the areas times the place along it.
    moments: [V3; 3],
    /// The sum of the sizes of the areas, and that times how far they are away.
    scale: [f64; 2],
}

impl Flux {
    fn add(&mut self, [a, b, c]: [V3; 3]) {
        let area = scaled(cross(sub(b, a), sub(c, a)), 0.5);
        let middle: V3 = std::array::from_fn(|k| (a[k] + b[k] + c[k]) / 3.0);
        let size = length(area);
        self.area = add(self.area, area);
        for (sum, at) in self.moments.iter_mut().zip(middle) {
            *sum = add(*sum, scaled(area, at));
        }
        self.scale[0] += size;
        self.scale[1] += size * length(middle);
    }

    fn and(&self, other: &Self) -> Self {
        Self {
            area: add(self.area, other.area),
            moments: std::array::from_fn(|k| add(self.moments[k], other.moments[k])),
            scale: std::array::from_fn(|k| self.scale[k] + other.scale[k]),
        }
    }

    fn is_closed(&self) -> bool {
        const NONE: f64 = 1e-5;
        let [size, reach] = self.scale;
        let volume = self.moments[0][0];
        let is_even = (0..3).all(|k| {
            let axis = (0..3).map(|j| self.moments[k][j] - if j == k { volume } else { 0.0 });
            axis.into_iter().all(|v| v.abs() <= NONE * reach)
        });
        length(self.area) <= NONE * size && is_even
    }
}

/// The boxes of meshes in their own frames, by their buffers, and what follows from them for the last cut.
#[derive(Default)]
pub(super) struct Boxes {
    known: HashMap<BufferKey, Known>,
    /// With the cut faces that it was made for. A view has others with each change of its scene, so while
    /// it has these, all else is as it was.
    cut: Option<(Arc<Vec<cut::Cap>>, CutParts)>,
}

struct Known {
    // Keep the addresses in the key from being those of another mesh.
    _vertices: Weak<[f32]>,
    _indices: Weak<[u32]>,
    bounds: ([f32; 3], [f32; 3]),
    /// Made when it is asked for.
    flux: Option<Flux>,
    faces: Option<Vec<f32>>,
}

impl Boxes {
    pub fn of(&mut self, mesh: &CpuMesh) -> ([f32; 3], [f32; 3]) {
        self.known(mesh).bounds
    }

    fn flux(&mut self, mesh: &CpuMesh) -> Flux {
        let known = self.known(mesh);
        *known.flux.get_or_insert_with(|| {
            let mut flux = Flux::default();
            let triangles = mesh.indices.as_chunks::<3>().0.iter();
            let corners = triangles.filter_map(|t| mesh.corners(*t));
            corners.for_each(|c| flux.add(c));
            flux
        })
    }

    /// The heights of the faces of a mesh that look up or down in its own frame, up to three of them.
    pub fn faces(&mut self, mesh: &CpuMesh) -> &[f32] {
        self.known(mesh).faces.get_or_insert_with(|| {
            let mut heights: Vec<f32> = Vec::new();
            for &[_, _, z, _, _, up] in mesh.vertices.as_chunks::<6>().0 {
                if up.abs() > 0.5 && !heights.contains(&z) {
                    heights.push(z);
                    if heights.len() == 3 {
                        break;
                    }
                }
            }
            heights
        })
    }

    fn cut_parts(&mut self, frame: &Frame<'_>) -> &CutParts {
        let caps = &frame.fields.cut.caps;
        let kept = self.cut.take().filter(|(of, _)| Arc::ptr_eq(of, caps));
        let cut = kept.unwrap_or_else(|| (Arc::clone(caps), CutParts::of(frame, self)));
        &self.cut.insert(cut).1
    }

    fn known(&mut self, mesh: &CpuMesh) -> &mut Known {
        self.known.entry(BufferKey::of(mesh)).or_insert_with(|| {
            let mut bounds = EMPTY_BOX;
            mesh.positions().for_each(|p| grow(&mut bounds, p));
            Known {
                _vertices: Arc::downgrade(&mesh.vertices),
                _indices: Arc::downgrade(&mesh.indices),
                bounds,
                flux: None,
                faces: None,
            }
        })
    }

    /// Forgets the meshes that are not in `used`.
    pub fn retain(&mut self, used: &HashSet<BufferKey>) {
        self.known.retain(|key, _| used.contains(key));
    }
}

/// Pulls what lies in a surface slightly toward the eye.
const ON_A_SURFACE: (f32, f32) = (-1.0, -4.0);

/// How many steps the faces of a list have that are pulled over each other. More would bring what is far before
/// what is near.
const PULLS: u16 = 4;

/// Whether a mesh is drawn as lines in a frame. Materials are shown on faces, and wireframe waits for them.
fn has_lines(frame: &Frame<'_>, mesh: &CpuMesh) -> bool {
    frame.fields.materials.is_none() && is_drawn_as_lines(frame.look.wireframe, mesh)
}

/// Everything to draw in a frame, in the order of the scene. What has no pixel is not there.
pub(super) fn draws<'a>(frame: &Frame<'a>, boxes: &mut Boxes) -> Vec<Draw<'a>> {
    let cut_parts = boxes.cut_parts(frame);
    let mut out = Vec::new();
    for (source, mesh) in frame.seen() {
        let is_own = match source {
            Source::Scene(_) => true,
            Source::Cap(cap) => !cap.on_net,
            Source::Net(_) => false,
        };
        if is_own && frame.fields.materials.is_none() && frame.look.leaves_out(mesh) {
            continue;
        }
        let pieces = match source {
            Source::Scene(i) => frame.fields.pieces(i, mesh, false, frame.look.fade[3]),
            Source::Cap(c) if !c.on_net => {
                frame.fields.pieces(c.of, mesh, true, frame.look.fade[3])
            }
            Source::Net(_) | Source::Cap(_) => None,
        };
        let draw = |piece| draw(frame, source, mesh, piece, cut_parts);
        let (first, whole) = (out.len(), pieces.as_ref().map_or(1, Vec::len));
        match pieces {
            None => out.extend(draw(None)),
            // With several materials a mesh comes once for each.
            Some(pieces) => out.extend(pieces.into_iter().filter_map(|piece| draw(Some(piece)))),
        }
        if is_own {
            let is_cut = matches!(source, Source::Cap(_));
            let has_lines = has_lines(frame, mesh);
            let is_complete = whole > 0 && out.len() - first == whole;
            let is_opaque = is_complete && out[first..].iter().all(|d| d.pass == Pass::Opaque);
            // Where a field lies over the mesh, a light has to lie over both.
            let has_field = out[first..].iter().any(|d| d.setting.is_under);
            let is_lifted = frame.fields.has_lifted();
            let takes_light = is_complete && !has_lines && !has_field && !is_lifted;
            for piece in frame.fields.over(mesh, is_cut, frame.look.fade[3]) {
                // The lines of a mesh are drawn all at once, so a face has none of its own.
                if has_lines && piece.indices.is_some() {
                    continue;
                }
                let Some(mut over) = draw(Some(piece)) else {
                    continue;
                };
                if takes_light && over.indices.is_none() {
                    let light = Light {
                        color: over.color,
                        amount: over.opacity,
                    };
                    let (base, faces) = out[first..].split_at_mut(whole);
                    for own in base {
                        own.light = own.light.under(light);
                    }
                    // A face that was lit before lies over the mesh and under this light.
                    for face in faces {
                        face.color = mixed(face.color, light.color, light.amount);
                    }
                    continue;
                }
                // It has the same corners as the mesh and so the same depth. Pulled toward the eye it would come
                // before what lies just above the mesh, as the mask does on the laminate.
                over.setting.is_under = false;
                if is_lifted {
                    let (own, on) = (over.setting.offset, ON_A_SURFACE);
                    over.setting.offset = (own.0 + on.0, own.1 + on.1);
                }
                if is_opaque && over.pass == Pass::Translucent {
                    over.pass = Pass::Light;
                }
                out.push(over);
            }
        }
    }
    out
}

/// `piece` is another look than its own that a mesh of the scene, or a part of it, has.
fn draw<'a>(
    frame: &Frame<'a>,
    source: Source<'a>,
    mesh: &'a CpuMesh,
    piece: Option<super::materials::Piece>,
    cut_parts: &CutParts,
) -> Option<Draw<'a>> {
    let (look, fields) = (&frame.look, frame.fields);
    let (cap, on_net) = match source {
        Source::Scene(_) => (None, false),
        Source::Net(_) => (None, true),
        Source::Cap(cap) => (Some(cap), cap.on_net),
    };
    let of = match source {
        Source::Scene(i) | Source::Net(i) => i,
        Source::Cap(cap) => cap.of,
    };
    let painted = piece.as_ref().map(|p| p.look);
    let (color, emission) = match painted {
        Some(look) => (look.color, [0.0; 3]),
        None => material(mesh, frame.selected, frame.look.selected),
    };
    let lines = has_lines(frame, mesh)
        .then(|| look.lines(mesh, color))
        .flatten();
    if cap.is_some() && lines.is_some() {
        // A model drawn as lines has no inside to see.
        return None;
    }
    let opacity = opacity_of(frame, source, mesh, painted, lines.is_some());
    if opacity <= 0.0 {
        return None;
    }
    let (mut tint, mut fade) = look.of(on_net);
    if !on_net && cap.is_none() {
        tint = look.instance_tint(mesh, painted.is_some());
    }
    let (surface, finish, own) = if on_net {
        Look::surface(mesh, true)
    } else {
        (mesh.surface, [mesh.metallic, mesh.roughness], color)
    };
    let shading = if let Some([r, g, b]) = lines {
        // Faded all the way to the line's colour: no light and shade.
        fade = [r, g, b, 1.0];
        Shading::Lines
    } else if cap.is_some() {
        cut_parts.shading(mesh)
    } else if let Some(look) = painted {
        Shading::Painted {
            sign: look.pattern,
            period: look.period,
        }
    } else {
        Shading::Surface(surface, finish)
    };
    if let Some(look) = painted.filter(|_| lines.is_none()) {
        fade[3] = look.fade;
    }
    let color = if cap.is_some() { cut::muted(own) } else { own };
    let clip = match source {
        Source::Scene(_) => Clip::equations(fields.cut.of(mesh)),
        Source::Net(i) => Clip::equations(fields.cut.of_overlay(i)),
        Source::Cap(cap) => fields.cut.beside(cap),
    };
    let body = match cap {
        Some(_) if !on_net => frame.data.meshes.get(of).unwrap_or(mesh),
        Some(_) | None => mesh,
    };
    let [r, g, b, _] = color;
    Some(Draw {
        mesh,
        indices: piece.and_then(|p| p.indices),
        pass: Pass::of(shading, opacity, mesh.color[3]),
        shading,
        color: [r, g, b],
        opacity,
        light: Light::default(),
        setting: Setting {
            emission,
            tint,
            fade,
            gaps: if on_net && cap.is_none() {
                fields.gaps()
            } else {
                0.0
            },
            // The net's copper lies on the board's own surfaces: pull it slightly toward the eye so it
            // wins the depth test.
            offset: match cap {
                Some(cap) => cap.offset(),
                None if on_net => ON_A_SURFACE,
                None => (0.0, 0.0),
            },
            is_under: !on_net && cap.is_none() && fields.is_under(of),
            ..Setting::of(shading, clip, mesh)
        },
        body,
        is_cap: cap.is_some(),
    })
}

/// What is drawn over everything: the highlighted parts that are seen through others, and the surfaces of the
/// interface looked at, in stripes that leave each other to be seen. Of each list only the nearest surface
/// is seen. Parts that are highlighted alike are one list, as a body or a face can be of several meshes.
pub(super) fn marked<'a>(frame: &Frame<'a>) -> Vec<Vec<Draw<'a>>> {
    let marks = frame.fields.materials.iter().flat_map(|m| &m.marked);
    let draw = |mark: &super::materials::Marked| {
        let mesh = frame.data.meshes.get(mark.mesh)?;
        let [r, g, b, opacity] = mark.sign.base(None).to_normalized_gamma_f32();
        let opacity = opacity * frame.fields.looks.seen(mesh.id);
        let shading = Shading::Painted {
            sign: mark.sign as i32,
            period: mark.period,
        };
        let clip = Clip::equations(frame.fields.cut.of(mesh));
        frame.filter.has(mesh).then(|| Draw {
            mesh,
            indices: mark.indices.clone(),
            pass: Pass::Opaque,
            shading,
            color: [r, g, b],
            opacity,
            light: Light::default(),
            setting: Setting::of(shading, clip, mesh),
            body: mesh,
            is_cap: false,
        })
    };
    let meshes = frame.data.meshes.iter().filter(|m| frame.filter.has(m));
    let ghosts = meshes.flat_map(|mesh| frame.fields.through(mesh).map(move |ghost| (mesh, ghost)));
    let mut lists: Vec<(Vec<Draw<'a>>, u16)> = Vec::new();
    let mut places = HashMap::new();
    for (mesh, (color, opacity, indices)) in ghosts {
        let place = *places
            .entry((color.to_opaque(), opacity.to_bits()))
            .or_insert(lists.len());
        if place == lists.len() {
            lists.push((Vec::new(), 0));
        }
        let Some((list, faces)) = lists.get_mut(place) else {
            continue;
        };
        let [r, g, b, _] = color.to_normalized_gamma_f32();
        let shading = Shading::Painted {
            sign: Sign::Plain as i32,
            period: 0.0,
        };
        let clip = Clip::equations(frame.fields.cut.of(mesh));
        let mut setting = Setting::of(shading, clip, mesh);
        if indices.is_some() {
            // Faces of two meshes that touch lie in one plane. One is pulled over the other, so that they do
            // not show in patches.
            let (own, on) = (setting.offset, ON_A_SURFACE);
            let pull = f32::from(*faces % PULLS);
            setting.offset = (own.0 + pull * on.0, own.1 + pull * on.1);
            *faces = faces.wrapping_add(1);
        }
        list.push(Draw {
            mesh,
            indices,
            pass: Pass::Opaque,
            shading,
            color: [r, g, b],
            opacity,
            light: Light::default(),
            setting,
            body: mesh,
            is_cap: false,
        });
    }
    let lists = lists.into_iter().map(|(list, _)| list);
    let marks: Vec<Draw<'a>> = marks.filter_map(draw).collect();
    let marks = (!marks.is_empty()).then_some(marks);
    lists.chain(marks).collect()
}

/// What `scene.vert` reads for each copy of a mesh: eight texels.
pub(super) type Row = [f32; 32];

/// The transform in a row.
pub(super) fn transform_of(row: &Row) -> [f32; 16] {
    let m = row;
    #[rustfmt::skip]
    let transform = [
        m[0], m[1], m[2], 0.0,
        m[4], m[5], m[6], 0.0,
        m[8], m[9], m[10], 0.0,
        m[12], m[13], m[14], 1.0,
    ];
    transform
}

impl Draw<'_> {
    fn row(&self) -> Row {
        let m = &self.mesh.transform;
        let n = normal_matrix(m);
        let ([metal, rough], period) = match self.shading {
            Shading::Surface(_, finish) => (finish, 0.0),
            Shading::Painted { period, .. } | Shading::Cut { period, .. } => ([0.0, 1.0], period),
            Shading::Lines => ([0.0, 1.0], 0.0),
        };
        let [r, g, b] = self.color;
        let Light {
            color: [red, green, blue],
            amount,
        } = self.light;
        #[rustfmt::skip]
        let row = [
            m[0], m[1], m[2], metal,
            m[4], m[5], m[6], rough,
            m[8], m[9], m[10], period,
            m[12], m[13], m[14], amount,
            n[0], n[1], n[2], red,
            n[3], n[4], n[5], green,
            n[6], n[7], n[8], blue,
            r, g, b, self.opacity,
        ];
        row
    }
}

/// Which faces of a mesh a draw call shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sides {
    Both,
    /// Those that look at the eye.
    Near,
    /// Those that look away from it.
    Far,
}

/// One draw call.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Batch {
    /// The first of its copies among the draws given to [`Batches::add`], for the buffers and the setting.
    pub draw: usize,
    pub sides: Sides,
    /// Its first row, and how many follow.
    pub first: u32,
    pub count: u32,
}

/// The draw calls of a frame and the rows that they read.
#[derive(Debug, Default)]
pub(super) struct Batches {
    pub rows: Vec<Row>,
}

impl Batches {
    /// The opaque ones of `draws`. Copies are drawn together, at the place of the first. Depth decides what
    /// is seen, and of what lies at one depth the last: layers of one board keep their order.
    pub fn opaque(&mut self, draws: &[Draw<'_>]) -> Vec<Batch> {
        self.together(draws, Pass::Opaque)
    }

    /// The colours that lie on opaque meshes, copies together as well. Of several on one mesh the later
    /// ones come later, and the far sides before the near ones, which shows where both reach over an edge.
    pub fn lights(&mut self, draws: &[Draw<'_>]) -> Vec<Batch> {
        let all = self.together(draws, Pass::Light).into_iter();
        let of = |b: Batch| [Sides::Far, Sides::Near].map(|sides| Batch { sides, ..b.clone() });
        all.flat_map(of).collect()
    }

    fn together(&mut self, draws: &[Draw<'_>], pass: Pass) -> Vec<Batch> {
        // Most scenes have a few settings and many meshes.
        let mut settings: Vec<&Setting> = Vec::new();
        let mut places = HashMap::new();
        let mut groups: Vec<(usize, Vec<usize>)> = Vec::new();
        // How many lights a mesh has so far.
        let mut lights: HashMap<*const CpuMesh, usize> = HashMap::new();
        for (i, draw) in draws.iter().enumerate().filter(|(_, d)| d.pass == pass) {
            let level = if pass == Pass::Light {
                let count = lights.entry(std::ptr::from_ref(draw.mesh)).or_default();
                *count += 1;
                *count
            } else {
                0
            };
            let known = settings.iter().rposition(|s| **s == draw.setting);
            let setting = known.unwrap_or_else(|| {
                settings.push(&draw.setting);
                settings.len() - 1
            });
            let list = draw.indices.as_ref();
            let list = list.map(|l| Arc::as_ptr(l).cast::<u32>().addr());
            let lines = draw.shading == Shading::Lines;
            let key = (BufferKey::of(draw.mesh), list, lines, setting, level);
            let place = *places.entry(key).or_insert(groups.len());
            match groups.get_mut(place) {
                Some((_, group)) => group.push(i),
                None => groups.push((level, vec![i])),
            }
        }
        groups.sort_by_key(|(level, _)| *level);
        let batches = groups.iter().map(|(_, group)| {
            let first = self.rows.len() as u32;
            self.rows.extend(group.iter().map(|i| draws[*i].row()));
            Batch {
                draw: group[0],
                sides: Sides::Both,
                first,
                count: group.len() as u32,
            }
        });
        batches.collect()
    }

    /// The draws of a pass with something see-through, in the order of `steps`.
    pub fn blended(
        &mut self,
        draws: &[Draw<'_>],
        steps: &[super::order::Step],
        pass: Pass,
    ) -> Vec<Batch> {
        let mut rows = HashMap::new();
        let steps = steps.iter().filter(|s| draws[s.draw].pass == pass);
        let batches = steps.map(|step| {
            let first = *rows.entry(step.draw).or_insert_with(|| {
                self.rows.push(draws[step.draw].row());
                self.rows.len() as u32 - 1
            });
            Batch {
                draw: step.draw,
                sides: step.sides,
                first,
                count: 1,
            }
        });
        batches.collect()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::fixture::{self, cube, mesh};
    use super::super::instance::joined;
    use super::super::pointed::Pointed;
    use super::super::{
        HighlightedMesh, HighlightedSurface, MeshHighlight, OrbitCamera, Projection, SceneLayer,
    };
    use super::super::{Scene3dView, Shown};
    use super::*;
    use crate::scene3d::LayerVisibility;
    use egui::Rect;

    /// What `show` gives to the painter, for a view that looks at all of its scene.
    pub(in crate::scene3d) fn with_frame<T>(
        view: &mut Scene3dView,
        ask: impl FnOnce(&Frame<'_>) -> T,
    ) -> T {
        let data = Arc::clone(view.data());
        view.camera.fit(data.bounds);
        let net = view.net_overlay().cloned();
        view.picture
            .cuts
            .update(view.clip.as_ref(), &data, net.as_deref());
        let filter = view.filter();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let (fields, vectors) = (view.field_frame(1.0), view.vector_frame(rect, &filter));
        ask(&Frame {
            data: &data,
            net: net.as_deref(),
            look: view.frame_look(),
            eye: Eye {
                vp: view.view_proj(1.0),
                at: view.camera.viewpoint(),
                forward: view.camera.basis().1,
                height: 1000.0,
            },
            selected: &BTreeSet::new(),
            filter: &filter,
            fields: &fields,
            vectors: &vectors,
        })
    }

    /// Pass, opacity and shading of every draw.
    fn seen(view: &mut Scene3dView) -> Vec<(Pass, f32, Shading)> {
        with_frame(view, |frame| {
            let draws = draws(frame, &mut Boxes::default());
            let all = draws.iter().map(|d| (d.pass, d.opacity, d.shading));
            all.collect()
        })
    }

    fn scene(meshes: Vec<CpuMesh>) -> Scene3dData {
        let bounds = joined(meshes.iter().map(|m| &m.bounds));
        fixture::scene(meshes, bounds)
    }

    /// The surface of a model is of a body, and any other of a board.
    fn layer_of(surface: Surface) -> SceneLayer {
        if surface == Surface::Model {
            SceneLayer::Models
        } else {
            SceneLayer::Board
        }
    }

    fn colored(surface: Surface, component: Option<usize>, alpha: f32) -> CpuMesh {
        CpuMesh {
            id: MeshId {
                component,
                ..MeshId::default()
            },
            component,
            color: [0.2, 0.8, 0.1, alpha],
            ..cube(layer_of(surface), surface, 0.0)
        }
    }

    /// PV-V3D-4.11
    #[test]
    fn the_alpha_of_a_colour_decides_how_and_when_a_mesh_is_drawn() {
        use Pass::{Film, Opaque, Translucent};
        for (surface, component, alpha, pass) in [
            (Surface::Laminate, None, 1.0, Opaque),
            (Surface::Laminate, None, 0.4, Translucent),
            (Surface::Mask, None, 0.4, Translucent),
            (Surface::Copper, None, 0.4, Translucent),
            (Surface::Model, None, 0.4, Translucent),
            (Surface::Model, Some(1), 0.4, Translucent),
            (Surface::Model, Some(1), 1.0, Opaque),
            (Surface::FlexLaminate, None, 0.6, Film),
        ] {
            let data = scene(vec![colored(surface, component, alpha)]);
            let mut view = Scene3dView::new(Arc::new(data));
            let seen = seen(&mut view);
            assert_eq!(seen.len(), 1, "{surface:?}");
            assert_eq!(seen[0].0, pass, "{surface:?} {alpha}");
            assert!((seen[0].1 - alpha).abs() < 1e-6, "{surface:?} {alpha}");
        }
        let unseen = scene(vec![colored(Surface::Model, Some(1), 0.0)]);
        assert_eq!(seen(&mut Scene3dView::new(Arc::new(unseen))).len(), 0);
    }

    /// PV-V3D-4.5, PV-V3D-4.11
    #[test]
    fn what_a_highlight_leaves_multiplies_with_the_alpha() {
        let board = colored(Surface::Laminate, None, 0.5);
        let film = colored(Surface::FlexLaminate, None, 0.5);
        let part = CpuMesh {
            id: MeshId {
                index: 1,
                ..MeshId::default()
            },
            ..colored(Surface::Laminate, None, 0.5)
        };
        let lines = colored(Surface::Model, Some(3), 0.5);
        let named = HighlightedMesh {
            color: egui::Color32::RED,
            presence: 0.75,
        };
        let highlight = MeshHighlight {
            meshes: [(part.id, named)].into(),
            rest: 0.5,
            ..MeshHighlight::default()
        };
        let data = scene(vec![board, film, part, lines]);
        let mut view = Scene3dView::new(Arc::new(data));
        view.set_highlight(Some(Arc::new(highlight)));
        let faces = seen(&mut view);
        let opacity: Vec<f32> = faces.iter().map(|s| s.1).collect();
        assert_eq!(opacity, [0.25, 0.25, 0.75, 0.25]);
        // The film is no film when it is seen less than it is.
        assert!(faces.iter().all(|s| s.0 == Pass::Translucent), "{faces:?}");
        assert!(matches!(faces[2].2, Shading::Painted { .. }));
        // Lines do not take the alpha of the faces.
        view.wireframe = true;
        let wires = seen(&mut view);
        let opacity: Vec<f32> = wires.iter().map(|s| s.1).collect();
        assert_eq!(opacity, [0.5, 0.5, 0.75, 0.5]);
        assert!(wires.iter().all(|w| w.2 == Shading::Lines), "{wires:?}");
    }

    /// PV-FIELD-24.4
    #[test]
    fn no_part_on_a_board_is_hatched_as_the_board_is() {
        let of = |instance, component, index, surface| {
            let id = MeshId {
                instance,
                component,
                index,
            };
            let mesh = CpuMesh {
                id,
                surface,
                layer: layer_of(surface),
                ..mesh(component, 0.0)
            };
            Part::of(&mesh, &HashMap::new()).lean().to_bits()
        };
        for instance in 0..4 {
            let layer = |index| of(instance, None, index, Surface::Copper);
            assert_eq!(layer(0), layer(1), "the layers of one board");
            let part = |c| of(instance, Some(c), 0, Surface::Model);
            assert!((0..20).all(|c| part(c) != layer(0)));
            assert!((0..20).all(|c| part(c) != part(c + 1) && part(c) != part(c + 2)));
            let body = |index| of(instance, None, index, Surface::Model);
            let next = of(instance + 1, None, 0, Surface::Model);
            assert!(body(0) != body(1) && body(0) != body(2) && body(0) != next);
        }
    }

    /// PV-FIELD-24.4
    #[test]
    fn the_hatch_goes_with_the_size_of_the_part() {
        let bits = |v: f32| v.to_bits();
        assert_eq!(bits(hatch(100.0)), bits(hatch(101.0)));
        assert_eq!(bits(hatch(100.0)), bits(2.0));
        // A chip has a few lines, and what has no size has a period all the same.
        for size in [0.5, 2.0, 5.0] {
            let lines = size / f64::from(hatch(size));
            assert!((5.0..30.0).contains(&lines), "{size}: {lines}");
        }
        assert!(hatch(0.0) > 0.0);
    }

    /// PV-FIELD-24.4, PV-V3D-4.11
    #[test]
    fn the_cut_faces_are_opaque_and_hatched() {
        let half = |x: f64| {
            let mut m = pcb_scene3d::mesh::Mesh::new("body", 0);
            let ring = vec![[x, -1.0], [x + 1.0, -1.0], [x + 1.0, 1.0], [x, 1.0]];
            m.prism(&[ring], 0.0, 1.0);
            let look = pcb_scene3d::Material::from_srgb_f32("m", [0.5, 0.5, 0.5, 0.4], 0.0, 0.5);
            (m, look)
        };
        let data = Scene3dData::from_meshes([half(-1.0), half(0.0)]);
        let mut view = Scene3dView::new(Arc::new(data));
        let plane = ecad_field::Plane::across([0.0; 3], [0.0, -1.0, 0.0]).unwrap();
        view.clip = Some(Clip::new(plane));
        let mut leans = Vec::new();
        for (pass, opacity, shading) in seen(&mut view) {
            if let Shading::Cut { period, lean } = shading {
                assert_eq!((pass, opacity.to_bits()), (Pass::Opaque, 1.0_f32.to_bits()));
                assert!(period > 0.0);
                leans.push(lean.to_bits());
            } else {
                assert_eq!(pass, Pass::Translucent);
            }
        }
        assert_eq!(leans.len(), 2);
        assert_ne!(leans[0], leans[1]);
    }

    /// A box as the outer walls and a lid in another colour, then a pin that is closed by itself.
    fn box_with_lid(x: f64) -> [(pcb_scene3d::mesh::Mesh, pcb_scene3d::Material); 3] {
        let look = pcb_scene3d::Material::from_srgb_f32("m", [0.5, 0.5, 0.5, 1.0], 0.0, 0.5);
        let block = |half: f64, high: f64| {
            let mut m = pcb_scene3d::mesh::Mesh::new("body", 0);
            let ring = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
            m.prism(
                &[ring.map(|[u, v]| [x + half * u, half * v]).to_vec()],
                0.0,
                high,
            );
            m
        };
        let (mut walls, mut lid) = (block(2.0, 1.0), block(2.0, 1.0));
        let is_lid = |m: &pcb_scene3d::mesh::Mesh, t: &[u32; 3]| {
            t.iter().all(|i| m.positions[*i as usize][2] > 0.5)
        };
        let all = walls.indices.as_chunks::<3>().0.to_vec();
        let (up, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|t| is_lid(&walls, t));
        assert!(!up.is_empty() && !rest.is_empty());
        (walls.indices, lid.indices) = (rest.concat(), up.concat());
        [walls, lid, block(0.5, 0.8)].map(|m| (m, look.clone()))
    }

    /// PV-FIELD-24.4
    #[test]
    fn the_colours_of_one_body_have_one_hatch_wherever_the_plane_is() {
        let parts = [box_with_lid(0.0), box_with_lid(10.0)];
        let alone = Scene3dData::from_meshes(parts.into_iter().flatten());
        let mut data = Scene3dData::default();
        let turn = ecad_field::Transform::IDENTITY;
        data.append(&alone, &turn, 3, 0).unwrap();
        let all = [3].into();
        let bodies = bodies(&data.meshes, &all, &mut Boxes::default());
        let first: Vec<u32> = data.meshes.iter().map(|m| bodies[&m.id]).collect();
        assert_eq!(first, [0, 0, 2, 3, 3, 5]);
        // Level planes meet the walls alone, upright ones the lid too.
        let mut view = Scene3dView::new(Arc::new(data));
        let mut leans = Vec::new();
        for normal in [[0.0, 0.0, 1.0], [0.0, -1.0, 0.0]] {
            let plane = ecad_field::Plane::across([0.0, 1.0, 0.5], normal).unwrap();
            view.clip = Some(Clip::new(plane));
            let lean = seen(&mut view).into_iter().filter_map(|s| match s.2 {
                Shading::Cut { lean, .. } => Some(lean.to_bits()),
                _ => None,
            });
            leans.push(lean.collect::<Vec<_>>());
        }
        assert_eq!((leans[0].len(), leans[1].len()), (4, 2));
        assert_eq!(leans[1], [leans[0][0], leans[0][2]]);
        assert_ne!(leans[1][0], leans[1][1]);
    }

    /// PV-FIELD-24.4
    #[test]
    fn a_hatch_is_kept_while_the_camera_turns_and_follows_another_scene() {
        let mut boxes = Boxes::default();
        let mut hatched = |view: &mut Scene3dView| {
            with_frame(view, |frame| {
                let draws = draws(frame, &mut boxes);
                draws.iter().find_map(|d| match d.shading {
                    Shading::Cut { period, .. } => Some(period.to_bits()),
                    _ => None,
                })
            })
        };
        let part = |half: f64| {
            let body = pcb_scene3d::mesh::Mesh::block("part", [-half; 3], [half; 3]);
            let look = pcb_scene3d::Material::from_srgb_f32("m", [0.5, 0.5, 0.5, 1.0], 0.0, 0.5);
            Arc::new(Scene3dData::from_meshes([(body, look)]))
        };
        let mut view = Scene3dView::new(part(1.0));
        let plane = ecad_field::Plane::across([0.0; 3], [0.0, -1.0, 0.0]).unwrap();
        view.clip = Some(Clip::new(plane));
        let small = hatched(&mut view);
        view.camera.yaw += 20.0;
        assert_eq!(hatched(&mut view), small);
        view.set_data(part(10.0));
        let large = hatched(&mut view);
        assert!(small.is_some() && large.is_some() && small != large);
    }

    /// PV-V3D-7.3
    #[test]
    fn a_faded_part_is_faded_in_all_that_is_drawn_of_it() {
        use crate::scene3d::InstanceLook;
        let [_, _, pin] = box_with_lid(0.0);
        let part = Scene3dData::from_meshes([pin]);
        let mut data = Scene3dData::default();
        for i in [1, 2] {
            let place = pcb_scene3d::math::translate(0.0, 0.0, f64::from(i) * 5.0);
            let place = ecad_field::Transform::new(place).unwrap();
            data.append(&part, &place, i, 0).unwrap();
        }
        let ids: Vec<_> = data.meshes.iter().map(|m| m.id).collect();
        // The copper of a net goes with the board, instance 0.
        let net = scene(vec![cube(SceneLayer::TopCopper, Surface::Copper, -1.0)]);
        let mut view = Scene3dView::new(Arc::new(data));
        view.set_net_overlay(Some(Arc::new(net)));
        let plane = ecad_field::Plane::across([0.0; 3], [0.0, -1.0, 0.0]).unwrap();
        view.clip = Some(Clip::new(plane));
        let opacity =
            |view: &mut Scene3dView| -> Vec<f32> { seen(view).iter().map(|s| s.1).collect() };
        // Both bodies, the net and the faces of the cut, one of each body.
        assert_eq!(opacity(&mut view), [1.0; 5]);
        let faded = InstanceLook {
            opacity: 0.25,
            ..InstanceLook::default()
        };
        view.set_instance_look(1, faded.clone());
        assert_eq!(opacity(&mut view), [0.25, 1.0, 1.0, 0.25, 1.0]);
        view.wireframe = true;
        assert_eq!(opacity(&mut view), [0.25, 1.0, 1.0], "lines have no inside");
        view.wireframe = false;
        view.set_instance_look(0, faded);
        assert_eq!(opacity(&mut view), [0.25, 1.0, 0.25, 0.25, 1.0]);
        // One that a highlight names stands out from its look, the rest has both.
        let named = HighlightedMesh {
            color: egui::Color32::RED,
            presence: 0.75,
        };
        view.set_highlight(Some(Arc::new(MeshHighlight {
            meshes: [(ids[1], named)].into(),
            rest: 0.5,
            ..MeshHighlight::default()
        })));
        assert_eq!(opacity(&mut view), [0.125, 0.75, 0.25, 0.125, 0.75]);
        for i in [0, 1, 2] {
            view.set_instance_look(
                i,
                InstanceLook {
                    visible: false,
                    ..InstanceLook::default()
                },
            );
        }
        assert_eq!(opacity(&mut view), [0.0; 0]);
    }

    /// PV-V3D-4.18, PV-V3D-10.2
    #[test]
    fn a_lit_face_and_the_light_of_the_pointer_lie_over_the_colours_of_a_mesh() {
        let mut view = Scene3dView::new(Arc::new(scene(
            [0, 1]
                .map(|i| CpuMesh {
                    vertices: Arc::from([0.0; 18]),
                    ..colored(Surface::Model, Some(i), 1.0)
                })
                .to_vec(),
        )));
        let [one, other] = [0, 1].map(|i| view.data().meshes[i].id);
        assert_ne!(one, other);
        let green = egui::Color32::GREEN;
        let face = HighlightedSurface {
            mesh: one,
            triangles: Some([0, 1, 2].into()),
            look: HighlightedMesh {
                color: green,
                presence: 1.0,
            },
        };
        view.set_highlight(Some(Arc::new(MeshHighlight {
            surfaces: vec![face.clone()],
            ..MeshHighlight::default()
        })));
        view.picture.pointed = Some(Arc::new(Pointed {
            meshes: [other].into(),
            surfaces: Vec::new(),
            color: egui::Color32::RED,
        }));
        let found = |view: &mut Scene3dView| {
            with_frame(view, |frame| {
                let draws = draws(frame, &mut Boxes::default());
                let is_pulled = |d: &Draw<'_>| d.setting.offset != (0.0, 0.0);
                assert!(
                    !draws.iter().any(is_pulled),
                    "each has the depth of its mesh"
                );
                let faces = draws.iter().filter(|d| d.indices.is_some());
                let faces: Vec<_> = faces
                    .map(|d| {
                        let corners = d.indices.as_ref().map(|i| i.len());
                        (d.mesh.id, d.pass, d.color, corners)
                    })
                    .collect();
                let lit = draws.iter().filter(|d| d.light != Light::default());
                let lit: Vec<_> = lit.map(|d| (d.mesh.id, d.pass, d.light.color)).collect();
                let over = draws.iter().filter(|d| d.pass == Pass::Light).count();
                (draws.len(), faces, lit, over)
            })
        };
        let lit = (one, Pass::Opaque, [0.0, 1.0, 0.0], Some(3));
        // All of a mesh is lit in its own draw.
        let pointed = (other, Pass::Opaque, [1.0, 0.0, 0.0]);
        assert_eq!(found(&mut view), (3, vec![lit], vec![pointed], 0));
        // What is named is seen through others only when that is asked for.
        let ghosts = |view: &mut Scene3dView| {
            with_frame(view, |frame| {
                let all = marked(frame);
                let all = all.iter().flatten();
                let all: Vec<_> = all.map(|d| (d.mesh.id, d.opacity)).collect();
                all
            })
        };
        assert_eq!(ghosts(&mut view), []);
        let named = HighlightedMesh {
            color: green,
            presence: 1.0,
        };
        let mut both = MeshHighlight {
            meshes: [(one, named)].into(),
            through: 0.25,
            ..MeshHighlight::default()
        };
        view.set_highlight(Some(Arc::new(both.clone())));
        assert_eq!(ghosts(&mut view), [(one, 0.25)]);
        both.join(MeshHighlight::default());
        assert_eq!(both.through.to_bits(), 0.25_f32.to_bits());
        let tint = HighlightedSurface {
            mesh: other,
            triangles: None,
            look: HighlightedMesh {
                color: green,
                presence: 0.5,
            },
        };
        let mut tinted = both.clone();
        tinted.surfaces.push(tint);
        view.set_highlight(Some(Arc::new(tinted)));
        assert_eq!(ghosts(&mut view), [(one, 0.25), (other, 0.125)]);
        // A face is seen by itself, as when it lies on another part.
        let touching = HighlightedSurface {
            mesh: other,
            ..face.clone()
        };
        view.set_highlight(Some(Arc::new(MeshHighlight {
            surfaces: vec![face, touching],
            through: 0.25,
            ..MeshHighlight::default()
        })));
        assert_eq!(ghosts(&mut view), [(one, 0.25), (other, 0.25)]);
        let corners = with_frame(&mut view, |frame| {
            let [all] = &marked(frame)[..] else {
                panic!("two faces that are lit alike are seen as one surface");
            };
            let offsets: Vec<_> = all.iter().map(|d| d.setting.offset).collect();
            assert_eq!(offsets, [(0.0, 0.0), ON_A_SURFACE]);
            let all: Vec<_> = all
                .iter()
                .map(|d| d.indices.as_ref().map(|i| i.len()))
                .collect();
            all
        });
        assert_eq!(corners, [Some(3), Some(3)]);
        view.set_highlight(Some(Arc::new(both)));
        // As lines a part lights up whole, and a face has none of its own.
        view.wireframe = true;
        assert_eq!(found(&mut view), (3, vec![], vec![], 1));
    }

    /// PV-V3D-4.18: one light with others over it looks as they do when they are blended one after the other.
    #[test]
    fn lights_on_a_mesh_become_one_that_looks_the_same() {
        let blended = |under: [f32; 3], over: Light| mixed(under, over.color, over.amount);
        let light = |color, amount| Light { color, amount };
        let [first, second] = [light([1.0, 0.2, 0.0], 0.5), light([0.0, 0.4, 1.0], 0.45)];
        let own = [0.3, 0.6, 0.9];
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        let apart = blended(blended(own, first), second);
        assert!(near(blended(own, first.under(second)), apart));
        let alone = Light::default().under(first);
        assert!(near(blended(own, alone), blended(own, first)));
        assert_eq!(first.under(Light::default()), first);
        // A face that lies over the mesh and under the second light.
        let face = light(
            mixed(first.color, second.color, second.amount),
            first.amount,
        );
        assert!(near(blended(blended(own, second), face), apart));
    }

    /// PV-V3D-10.2: however many faces are lit, none is pulled over what is well before it.
    #[test]
    fn many_lit_faces_stay_in_their_depth() {
        let meshes = (0..600).map(|i| CpuMesh {
            vertices: Arc::from(vec![0.0; if i == 0 { 18 * 600 } else { 18 }]),
            ..colored(Surface::Model, Some(i), 1.0)
        });
        let mut view = Scene3dView::new(Arc::new(scene(meshes.collect())));
        let ids: Vec<_> = view.data().meshes.iter().map(|m| m.id).collect();
        let look = HighlightedMesh {
            color: egui::Color32::GREEN,
            presence: 1.0,
        };
        let face = |mesh, n: u32| HighlightedSurface {
            mesh,
            triangles: Some([3 * n, 3 * n + 1, 3 * n + 2].into()),
            look,
        };
        let mut seen = |surfaces: Vec<HighlightedSurface>| {
            view.set_highlight(Some(Arc::new(MeshHighlight {
                surfaces,
                through: 0.25,
                ..MeshHighlight::default()
            })));
            with_frame(&mut view, |frame| {
                let [all] = &marked(frame)[..] else {
                    panic!("one colour is one surface");
                };
                let of = |d: &Draw<'_>| (d.indices.as_ref().map(|i| i.len()), d.setting.offset);
                all.iter().map(of).collect::<Vec<_>>()
            })
        };
        // Of one mesh, with one that is given twice.
        let of_one: Vec<_> = (0..600).chain([7]).map(|n| face(ids[0], n)).collect();
        assert_eq!(seen(of_one.clone()), [(Some(1800), (0.0, 0.0))]);
        // All of the mesh in the same look has its faces in it.
        let whole = HighlightedSurface {
            triangles: None,
            ..of_one[0].clone()
        };
        assert_eq!(seen([of_one, vec![whole]].concat()), [(None, (0.0, 0.0))]);
        let of_many = seen(ids.iter().map(|id| face(*id, 0)).collect());
        assert_eq!(of_many.len(), 600);
        assert!(of_many.iter().all(|(_, offset)| offset.1.abs() <= 16.0));
        assert!(of_many.array_windows().all(|[a, b]| a.1 != b.1));
    }

    /// PV-V3D-4.13
    #[test]
    fn copies_of_a_mesh_are_drawn_at_once() {
        let own_buffers = |component| CpuMesh {
            vertices: Arc::from([0.0; 6]),
            transform: crate::scene3d::m32(&pcb_scene3d::math::IDENTITY),
            ..colored(Surface::Model, Some(component), 1.0)
        };
        let body = own_buffers(0);
        let copy = |component, color| CpuMesh {
            component: Some(component),
            color,
            ..body.clone()
        };
        let [red, blue] = [[1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0]];
        let other = own_buffers(3);
        let clear = copy(5, [1.0, 0.0, 0.0, 0.5]);
        let mirrored = CpuMesh {
            transform: {
                let mut m = body.transform;
                m[0] = -m[0];
                m
            },
            ..body.clone()
        };
        let data = scene(vec![copy(1, red), other, copy(2, blue), clear, mirrored]);
        let mut view = Scene3dView::new(Arc::new(data));
        with_frame(&mut view, |frame| {
            let boxes = &mut Boxes::default();
            let draws = draws(frame, boxes);
            let mut batches = Batches::default();
            let opaque = batches.opaque(&draws);
            let calls: Vec<_> = opaque.iter().map(|b| (b.draw, b.first, b.count)).collect();
            assert_eq!(calls, [(0, 0, 2), (1, 2, 1), (4, 3, 1)]);
            let colors: Vec<&[f32]> = batches.rows.iter().map(|r| &r[28..32]).collect();
            assert_eq!(colors[..2], [red, blue]);
            let steps = super::super::order::see_through(&draws, frame.eye.at, boxes);
            let blended = batches.blended(&draws, &steps, Pass::Translucent);
            let calls: Vec<_> = blended
                .iter()
                .map(|b| (b.sides, b.first, b.count))
                .collect();
            assert_eq!(calls, [(Sides::Far, 4, 1), (Sides::Near, 4, 1)]);
        });
    }

    /// PV-V3D-4.13, PV-V3D-4.18
    #[test]
    fn a_light_on_many_copies_is_a_few_draw_calls() {
        let calls = |count: usize| {
            let first = CpuMesh {
                vertices: Arc::from([0.0; 18]),
                ..colored(Surface::Model, Some(0), 1.0)
            };
            let copies = (0..count).map(|i| CpuMesh {
                component: Some(i),
                id: MeshId {
                    component: Some(i),
                    ..MeshId::default()
                },
                ..first.clone()
            });
            let clear = colored(Surface::Model, Some(count), 0.5);
            let data = scene(copies.chain([clear]).collect());
            let ids: Vec<MeshId> = data.meshes.iter().map(|m| m.id).collect();
            let mut view = Scene3dView::new(Arc::new(data));
            // A face of the first and the last copy, below the light.
            let triangles: Arc<[u32]> = [0, 1, 2].into();
            let tints = [0, count - 1].map(|i| HighlightedSurface {
                mesh: ids[i],
                triangles: Some(Arc::clone(&triangles)),
                look: HighlightedMesh {
                    color: egui::Color32::GREEN,
                    presence: 0.5,
                },
            });
            view.set_highlight(Some(Arc::new(MeshHighlight {
                surfaces: tints.into(),
                ..MeshHighlight::default()
            })));
            view.picture.pointed = Some(Arc::new(Pointed {
                meshes: ids.iter().copied().collect(),
                surfaces: Vec::new(),
                color: egui::Color32::RED,
            }));
            with_frame(&mut view, |frame| {
                let boxes = &mut Boxes::default();
                let draws = draws(frame, boxes);
                let mut batches = Batches::default();
                let opaque = batches.opaque(&draws);
                assert_eq!(opaque.len(), 1, "the light comes with the copies");
                assert_eq!(batches.rows.len(), count);
                let red = |row: &Row| row[19] > 0.9 && row[15] > 0.4;
                assert!(batches.rows.iter().all(red), "each copy is lit");
                let lights = batches.lights(&draws);
                let drawn: u32 = lights.iter().map(|b| b.count).sum();
                assert_eq!(drawn, 4, "both sides of each face");
                let steps = super::super::order::see_through(&draws, frame.eye.at, boxes);
                assert_eq!(steps.len(), 2, "only what is see-through itself is sorted");
                lights.len()
            })
        };
        assert_eq!(calls(3), 2);
        assert_eq!(calls(500), 2);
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
            looks: super::super::Looks::default(),
        }
    }

    /// PV-V3D-4.10
    #[test]
    fn a_hidden_layer_and_a_mesh_out_of_view_are_not_drawn() {
        let top = |x| cube(SceneLayer::TopCopper, Surface::Copper, x);
        let bottom = |x| cube(SceneLayer::BottomCopper, Surface::Copper, x);
        let board = scene(vec![top(-1.0), top(1000.0), bottom(-1.0)]);
        let net = scene(vec![top(-1.0), bottom(1000.0), bottom(-1.0)]);
        let mut camera = OrbitCamera::default();
        camera.fit(([-10.0; 3], [10.0; 3]));
        let mut view = Scene3dView::new(Arc::default());
        let mut filter = all_layers();
        for projection in [Projection::Perspective, Projection::Parallel] {
            camera.projection = projection;
            view.camera = camera;
            let vp = camera.view_proj(1.0, 0.1, 1000.0);
            let mut places = |filter: &Filter, net| {
                with_frame(&mut view, |frame| {
                    let eye = Eye { vp, ..frame.eye };
                    let frame = Frame {
                        data: &board,
                        net,
                        filter,
                        eye,
                        ..*frame
                    };
                    let seen = frame.seen().map(|(source, _)| match source {
                        Source::Scene(i) => i,
                        Source::Net(i) => 10 + i,
                        Source::Cap(_) => 100,
                    });
                    seen.collect::<Vec<_>>()
                })
            };
            filter.layers.set_all(true);
            assert_eq!(places(&filter, Some(&net)), [0, 2, 10, 12]);
            filter.layers.set(SceneLayer::TopCopper, false);
            assert_eq!(places(&filter, Some(&net)), [2, 12]);
            assert_eq!(places(&filter, None), [2]);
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
}
