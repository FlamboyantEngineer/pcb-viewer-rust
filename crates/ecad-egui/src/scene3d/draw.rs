//! What a frame shows, and how each mesh of it is drawn: decided here without OpenGL, and carried out by
//! `gl.rs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};

use super::fields::FieldFrame;
use super::layers::Filter;
use super::look::{Look, is_drawn_as_lines, material};
use super::vectors::VectorFrame;
use super::{Clip, CpuMesh, EMPTY_BOX, Scene3dData, Surface, cut, grow, normal_matrix};
use crate::field::gpu::is_mirrored;

/// Where a frame is seen from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Eye {
    /// The view-projection matrix, column-major.
    pub vp: [f32; 16],
    /// [`OrbitCamera::viewpoint`](super::OrbitCamera::viewpoint).
    pub at: [f32; 3],
    pub forward: [f32; 3],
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

/// How opaque a mesh of the scene is drawn, from 0 to 1, before what a field or a highlight leaves of it.
/// The one place that decides it: the renderer sorts by the result and gives it to the shader.
pub(super) fn opacity_of(mesh: &CpuMesh, frame: &Frame<'_>) -> f32 {
    if is_drawn_as_lines(frame.look.wireframe, mesh) {
        // Lines are opaque, whatever the faces are.
        1.0
    } else {
        mesh.color[3]
    }
}

/// When a mesh is drawn. All opaque copper is resolved first. A thin laminate is one optical film, so only
/// its near face is blended over the far-side conductors. What is see-through comes last, blended without
/// writing depth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pass {
    Opaque,
    Film,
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
    pub clip: [[f32; 4]; 2],
    /// Factor and units of `glPolygonOffset`.
    pub offset: (f32, f32),
    /// Whether a field with the depth of the mesh was drawn before it. The mesh is left out there.
    pub is_under: bool,
    /// Whether its triangles wind the other way round.
    pub is_mirrored: bool,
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
    /// One body of an instance that is no board.
    Body(u32, u32),
}

/// The angles of the way across the lines of a hatch. The first two are for boards.
const LEANS: [f32; 6] = [45.0, 135.0, 75.0, 165.0, 15.0, 105.0];

impl Part {
    fn of(mesh: &CpuMesh) -> Self {
        match mesh.id.component {
            Some(component) => Self::Component(mesh.id.instance, component),
            None if mesh.surface == Surface::Model => Self::Body(mesh.id.instance, mesh.id.index),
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

/// The size of the parts that are cut: the diagonal of their largest mesh in its own frame, which stays
/// while they and others are moved and turned.
fn sizes(frame: &Frame<'_>, boxes: &mut Boxes) -> HashMap<Part, f64> {
    let parts = frame.caps().iter().filter_map(|c| c.mesh());
    let mut out: HashMap<Part, f64> = parts.map(|m| (Part::of(m), 0.0)).collect();
    if out.is_empty() {
        return out;
    }
    for mesh in &frame.data.meshes {
        if let Some(size) = out.get_mut(&Part::of(mesh)) {
            let (low, high) = boxes.of(mesh);
            // A scale in the transform makes the body larger, and a turn does not.
            let along = |k: usize| {
                let axis = mesh.transform.as_chunks::<4>().0[k];
                let scale = axis[..3].iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
                f64::from(high[k] - low[k]).max(0.0).powi(2) * scale
            };
            *size = size.max((along(0) + along(1) + along(2)).sqrt());
        }
    }
    out
}

/// The boxes of meshes in their own frames, by their buffers.
#[derive(Default)]
pub(super) struct Boxes(HashMap<BufferKey, Known>);

struct Known {
    // Keep the addresses in the key from being those of another mesh.
    _vertices: Weak<[f32]>,
    _indices: Weak<[u32]>,
    bounds: ([f32; 3], [f32; 3]),
}

impl Boxes {
    pub fn of(&mut self, mesh: &CpuMesh) -> ([f32; 3], [f32; 3]) {
        let known = self.0.entry(BufferKey::of(mesh)).or_insert_with(|| {
            let mut bounds = EMPTY_BOX;
            mesh.positions().for_each(|p| grow(&mut bounds, p));
            Known {
                _vertices: Arc::downgrade(&mesh.vertices),
                _indices: Arc::downgrade(&mesh.indices),
                bounds,
            }
        });
        known.bounds
    }

    /// Forgets the meshes that are not in `used`.
    pub fn retain(&mut self, used: &HashSet<BufferKey>) {
        self.0.retain(|key, _| used.contains(key));
    }
}

/// Everything to draw in a frame, in the order of the scene. What has no pixel is not there.
pub(super) fn draws<'a>(frame: &Frame<'a>, boxes: &mut Boxes) -> Vec<Draw<'a>> {
    let sizes = sizes(frame, boxes);
    let mut out = Vec::new();
    for (source, mesh) in frame.seen() {
        let pieces = match source {
            Source::Scene(i) => frame.fields.pieces(i, mesh, false, frame.look.fade[3]),
            Source::Cap(c) if !c.on_net => {
                frame.fields.pieces(c.of, mesh, true, frame.look.fade[3])
            }
            Source::Net(_) | Source::Cap(_) => vec![None],
        };
        // With several materials a mesh comes once for each.
        out.extend((pieces.into_iter()).filter_map(|p| draw(frame, source, mesh, p, &sizes)));
    }
    out
}

/// `piece` is another look than its own that a mesh of the scene, or a part of it, has.
fn draw<'a>(
    frame: &Frame<'a>,
    source: Source<'a>,
    mesh: &'a CpuMesh,
    piece: Option<super::materials::Piece>,
    sizes: &HashMap<Part, f64>,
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
        None => material(mesh, frame.selected),
    };
    // Materials are shown on faces.
    let has_lines = painted.is_none() || fields.materials.is_none();
    let lines = has_lines.then(|| look.lines(mesh, color)).flatten();
    if cap.is_some() && lines.is_some() {
        // A model drawn as lines has no inside to see.
        return None;
    }
    let opacity = match painted {
        Some(_) if lines.is_some() => painted.map_or(1.0, |look| look.presence),
        Some(look) => look.presence * look.color[3],
        None if on_net => 1.0,
        None => {
            // A cut face is solid, as that of a clear model is.
            let own = cap.map_or_else(|| opacity_of(mesh, frame), |_| 1.0);
            own * fields.presence(of, mesh.id)
        }
    };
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
        let part = Part::of(mesh);
        Shading::Cut {
            period: hatch(sizes.get(&part).copied().unwrap_or_default()),
            lean: part.lean(),
        }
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
    let clip = if on_net {
        fields.cut.of_overlay(of)
    } else {
        fields.cut.of(mesh)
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
        setting: Setting {
            surface: match shading {
                Shading::Surface(surface, _) => surface as i32,
                Shading::Painted { .. } | Shading::Lines => Surface::Model as i32,
                Shading::Cut { .. } => cut::SHADING,
            },
            pattern: match shading {
                Shading::Painted { sign, .. } => sign,
                Shading::Surface(..) | Shading::Cut { .. } | Shading::Lines => 0,
            },
            lean: match shading {
                Shading::Cut { lean, .. } => {
                    let (sin, cos) = lean.to_radians().sin_cos();
                    [cos, sin]
                }
                Shading::Surface(..) | Shading::Painted { .. } | Shading::Lines => [0.0; 2],
            },
            emission,
            tint,
            fade,
            gaps: if on_net && cap.is_none() {
                fields.gaps()
            } else {
                0.0
            },
            clip: Clip::equations(clip),
            // The net's copper lies on the board's own surfaces: pull it slightly toward the eye so it
            // wins the depth test.
            offset: match cap {
                Some(cap) => cap.offset(),
                None if on_net => (-1.0, -4.0),
                None => (0.0, 0.0),
            },
            is_under: !on_net && cap.is_none() && fields.is_under(of),
            is_mirrored: is_mirrored(&mesh.transform),
        },
        body,
        is_cap: cap.is_some(),
    })
}

/// The surfaces of the interface looked at, which are drawn over everything in stripes that leave each
/// other to be seen.
pub(super) fn marked<'a>(frame: &Frame<'a>) -> Vec<Draw<'a>> {
    let marks = frame.fields.materials.iter().flat_map(|m| &m.marked);
    let draw = |mark: &super::materials::Marked| {
        let mesh = frame.data.meshes.get(mark.mesh)?;
        let [r, g, b, opacity] = mark.sign.base(None).to_normalized_gamma_f32();
        frame.filter.has(mesh).then(|| Draw {
            mesh,
            indices: mark.indices.clone(),
            pass: Pass::Opaque,
            shading: Shading::Painted {
                sign: mark.sign as i32,
                period: mark.period,
            },
            color: [r, g, b],
            opacity,
            setting: Setting {
                surface: Surface::Model as i32,
                pattern: mark.sign as i32,
                lean: [0.0; 2],
                emission: [0.0; 3],
                tint: [0.0; 4],
                fade: [0.0; 4],
                gaps: 0.0,
                clip: Clip::equations(frame.fields.cut.of(mesh)),
                offset: (0.0, 0.0),
                is_under: false,
                is_mirrored: is_mirrored(&mesh.transform),
            },
            body: mesh,
            is_cap: false,
        })
    };
    marks.filter_map(draw).collect()
}

/// What `scene.vert` reads for each copy of a mesh: eight texels.
pub(super) type Row = [f32; 32];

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
        #[rustfmt::skip]
        let row = [
            m[0], m[1], m[2], metal,
            m[4], m[5], m[6], rough,
            m[8], m[9], m[10], period,
            m[12], m[13], m[14], 0.0,
            n[0], n[1], n[2], 0.0,
            n[3], n[4], n[5], 0.0,
            n[6], n[7], n[8], 0.0,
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
        // Most scenes have a few settings and many meshes.
        let mut settings: Vec<&Setting> = Vec::new();
        let mut places = HashMap::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        let opaque = draws.iter().enumerate();
        for (i, draw) in opaque.filter(|(_, d)| d.pass == Pass::Opaque) {
            let known = settings.iter().rposition(|s| **s == draw.setting);
            let setting = known.unwrap_or_else(|| {
                settings.push(&draw.setting);
                settings.len() - 1
            });
            let list = draw.indices.as_ref();
            let list = list.map(|l| Arc::as_ptr(l).cast::<u32>().addr());
            let lines = draw.shading == Shading::Lines;
            let key = (BufferKey::of(draw.mesh), list, lines, setting);
            let place = *places.entry(key).or_insert(groups.len());
            match groups.get_mut(place) {
                Some(group) => group.push(i),
                None => groups.push(vec![i]),
            }
        }
        let batches = groups.iter().map(|group| {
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
mod tests {
    use super::super::data::tests::{cube, mesh};
    use super::super::{HighlightedMesh, MeshHighlight, OrbitCamera, Projection, SceneLayer};
    use super::super::{MeshId, Scene3dView, Shown};
    use super::*;
    use crate::scene3d::LayerVisibility;
    use egui::Rect;

    /// What `show` gives to the painter, for a view that looks at all of its scene.
    fn with_frame<T>(view: &mut Scene3dView, ask: impl FnOnce(&Frame<'_>) -> T) -> T {
        let data = Arc::clone(view.data());
        view.camera.fit(data.bounds);
        let net = view.net_overlay().cloned();
        view.cuts.update(view.clip.as_ref(), &data, net.as_deref());
        let filter = view.filter();
        let rect = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let (fields, vectors) = (view.field_frame(1.0), view.vector_frame(rect, &filter));
        ask(&Frame {
            data: &data,
            net: net.as_deref(),
            look: view.look(),
            eye: Eye {
                vp: view.view_proj(1.0),
                at: view.camera.viewpoint(),
                forward: view.camera.basis().1,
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
        let mut bounds = EMPTY_BOX;
        for m in &meshes {
            grow(&mut bounds, m.bounds.0);
            grow(&mut bounds, m.bounds.1);
        }
        Scene3dData {
            meshes,
            bounds,
            ..Scene3dData::default()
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
            ..cube(SceneLayer::Models, surface, 0.0)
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
            ..colored(Surface::Model, None, 0.5)
        };
        let lines = colored(Surface::Model, Some(3), 0.5);
        let named = HighlightedMesh {
            color: egui::Color32::RED,
            presence: 0.75,
        };
        let highlight = MeshHighlight {
            meshes: [(part.id, named)].into(),
            rest: 0.5,
        };
        let data = scene(vec![board, film, part, lines]);
        let mut view = Scene3dView::new(Arc::new(data));
        view.wireframe = true;
        view.set_highlight(Some(Arc::new(highlight)));
        let seen = seen(&mut view);
        let opacity: Vec<f32> = seen.iter().map(|s| s.1).collect();
        assert_eq!(opacity, [0.25, 0.25, 0.75, 0.5]);
        // The film is no film when it is seen less than it is.
        assert!(seen.iter().all(|s| s.0 == Pass::Translucent), "{seen:?}");
        assert!(matches!(seen[2].2, Shading::Painted { .. }));
        assert_eq!(seen[3].2, Shading::Lines);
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
                ..mesh(component, 0.0)
            };
            Part::of(&mesh).lean().to_bits()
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

    fn all_layers() -> Filter {
        Filter {
            shown: Shown {
                components: true,
                board: true,
                copper: true,
            },
            layers: LayerVisibility::default(),
            not_fitted: None,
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
