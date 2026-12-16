//! Builds a 3D scene from an [`ecad_model`] board and writes it as glTF binary (GLB).
//!
//! The scene is in millimetres with Z up and the board centred on the origin: the board body
//! spans `-thickness/2..thickness/2`, the top side faces +Z. Copper, exposed finish, solder paste and
//! silkscreen are flat meshes stacked just above each face. Components carry their 3D models
//! as placements; [`glb::write_glb`] loads them through a [`loaders::ModelLoader`] and turns the
//! scene to the Y-up frame glTF expects.
//!
//! Board text is drawn with the stroke font from `ecad-draw`, placed as the 2D views place it.
//!
//! Without boolean operations the mask is drawn as the board face colour, copper under mask in
//! a lighter tint above it, and exposed copper (pads with mask openings and mask-layer shapes,
//! which is how Gerber sets describe openings) in the finish colour above that.

pub mod glb;
pub mod loaders;
pub mod math;
pub mod mesh;
#[cfg(feature = "step")]
pub mod step;
pub mod vrml;

use ecad_model::board::{Board, ComponentId, Drill, PadCopper, PadKind};
use ecad_model::geometry::{BBox, Color, Contour, Point, Polygon, Shape, arc_steps};
use ecad_model::layer::{Layer, Side, StackMaterial};

use crate::math::{Mat4, mul, rigid_inverse, rotate_x, rotate_y, rotate_z, scale, translate};
use crate::mesh::{Mesh, Xy, circle, ring_contains, stadium};

/// A surface material.
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    /// Name.
    pub name: String,
    /// Linear RGBA base colour.
    pub color: [f32; 4],
    /// Metalness in `[0, 1]`.
    pub metallic: f32,
    /// Roughness in `[0, 1]`.
    pub roughness: f32,
}

impl Material {
    /// A material from an sRGB colour.
    pub fn srgb(name: &str, c: Color, metallic: f32, roughness: f32) -> Self {
        let lin = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        Self {
            name: name.to_owned(),
            color: [lin(c.r), lin(c.g), lin(c.b), f32::from(c.a) / 255.0],
            metallic,
            roughness,
        }
    }
}

/// Indices of the fixed board materials in [`Scene::materials`].
pub mod mat {
    /// Board edge (laminate).
    pub const LAMINATE: usize = 0;
    /// Solder mask (board faces).
    pub const MASK: usize = 1;
    /// Copper seen through the mask.
    pub const COVERED_COPPER: usize = 2;
    /// Exposed copper with its surface finish.
    pub const FINISH: usize = 3;
    /// Silkscreen ink.
    pub const SILK: usize = 4;
    /// Inside of a hole, seen from above where the hole is not cut.
    pub const HOLE: usize = 5;
    /// Placeholder component body.
    pub const BODY: usize = 6;
    /// Solder paste.
    pub const PASTE: usize = 7;
}

/// What to put in the scene and how it looks.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneOptions {
    /// Largest distance a chord may stray from a true arc, millimetres.
    pub tolerance: f64,
    /// Solder mask colour; `None` uses the board's own, else green.
    pub mask_color: Option<Color>,
    /// Silkscreen colour; `None` uses the board's own, else white.
    pub silk_color: Option<Color>,
    /// Exposed copper colour; `None` picks gold for ENIG/immersion gold finishes, else tin.
    pub finish_color: Option<Color>,
    /// Laminate edge colour.
    pub laminate_color: Color,
    /// Draw copper, mask openings and silkscreen.
    pub surface: bool,
    /// Place component models.
    pub components: bool,
    /// Place models of do-not-populate components.
    pub show_dnp: bool,
    /// Give components without a usable model a box over their pads.
    pub placeholders: bool,
}

impl Default for SceneOptions {
    fn default() -> Self {
        Self {
            tolerance: 0.01,
            mask_color: None,
            silk_color: None,
            finish_color: None,
            laminate_color: Color::rgb(0xc8, 0xb4, 0x7a),
            surface: true,
            components: true,
            show_dnp: false,
            placeholders: true,
        }
    }
}

/// A component's frame and its models.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentNode {
    /// Index in [`Board::components`].
    pub component: ComponentId,
    /// Reference designator.
    pub designator: String,
    /// Mounting side.
    pub side: Side,
    /// Component frame to scene.
    pub transform: Mat4,
    /// Model placements, in the component frame.
    pub models: Vec<ModelNode>,
    /// A box over the pads, for when no model can be shown.
    pub placeholder: Option<Mesh>,
}

/// One model of a component.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelNode {
    /// Index in the component's `models`.
    pub model: usize,
    /// Model frame to component frame.
    pub transform: Mat4,
    /// Mesh for a parametric body, already in the model frame.
    pub generated: Option<Mesh>,
}

/// A board as 3D meshes plus component placements.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene {
    /// The board point placed at the scene origin.
    pub origin: Point,
    /// Board thickness, millimetres.
    pub thickness: f64,
    /// Materials; the first ones are listed in [`mat`].
    pub materials: Vec<Material>,
    /// Board meshes in scene coordinates.
    pub meshes: Vec<Mesh>,
    /// Component placements.
    pub components: Vec<ComponentNode>,
}

// Heights above each board face, millimetres.
const Z_COPPER: f64 = 0.018;
const Z_LEVEL: f64 = 0.0004;
const Z_OPEN: f64 = 0.03;
const Z_PASTE: f64 = 0.033;
const Z_SILK: f64 = 0.036;
const Z_CAP: f64 = 0.042;

/// Builds the scene for a board.
pub fn build_scene(board: &Board, options: &SceneOptions) -> Scene {
    let mut b = Builder::new(board, options);
    b.body();
    if options.surface {
        for side in [Side::Top, Side::Bottom] {
            b.surface(side);
        }
    }
    b.barrels();
    if options.components {
        b.components();
    }
    let mut scene = b.scene;
    scene.meshes.retain(|m| !m.is_empty());
    scene
}

struct Builder<'a> {
    board: &'a Board,
    options: &'a SceneOptions,
    scene: Scene,
    tol_nm: f64,
    /// The outline's bounds; surface shapes entirely outside it (notes and drawings that
    /// fabrication files often carry) are left out.
    limit: Option<BBox>,
}

impl<'a> Builder<'a> {
    fn new(board: &'a Board, options: &'a SceneOptions) -> Self {
        let thickness = if board.thickness > 0 {
            board.thickness
        } else {
            ecad_model::layer::DEFAULT_BOARD_THICKNESS
        };
        let mask = options
            .mask_color
            .or(board.mask_color)
            .or_else(|| {
                board
                    .stackup
                    .iter()
                    .find(|e| e.material == StackMaterial::SolderMask)
                    .and_then(|e| e.color)
            })
            .unwrap_or(Color::rgb(0x1f, 0x6b, 0x3a));
        let silk = options
            .silk_color
            .or(board.silkscreen_color)
            .unwrap_or(Color::rgb(0xf4, 0xf4, 0xf0));
        let gold = board
            .finish
            .as_deref()
            .is_some_and(|f| f.to_ascii_lowercase().contains("gold") || f.contains("ENIG"));
        let finish = options.finish_color.unwrap_or(if gold {
            Color::rgb(0xd8, 0xb0, 0x5a)
        } else {
            Color::rgb(0xc8, 0xc8, 0xc4)
        });
        let lighten = |c: Color, k: f32| {
            let f = |v: u8| (f32::from(v) + (255.0 - f32::from(v)) * k) as u8;
            Color::rgb(f(c.r), f(c.g), f(c.b))
        };
        let materials = vec![
            Material::srgb("laminate", options.laminate_color, 0.0, 0.8),
            Material::srgb("solder_mask", Color { a: 255, ..mask }, 0.0, 0.45),
            Material::srgb(
                "covered_copper",
                lighten(Color { a: 255, ..mask }, 0.22),
                0.0,
                0.4,
            ),
            Material::srgb("finish", finish, 0.5, 0.35),
            Material::srgb("silkscreen", silk, 0.0, 0.7),
            Material::srgb("hole", Color::rgb(0x18, 0x18, 0x18), 0.0, 1.0),
            Material::srgb("body", Color::rgb(0x2a, 0x2a, 0x2e), 0.0, 0.6),
            Material::srgb("solder_paste", Color::rgb(0xa5, 0xa3, 0xa2), 0.55, 0.38),
        ];
        Self {
            board,
            options,
            scene: Scene {
                origin: board.bbox().center(),
                thickness: thickness as f64 / 1e6,
                materials,
                meshes: Vec::new(),
                components: Vec::new(),
            },
            tol_nm: options.tolerance * 1e6,
            limit: {
                let mut b = BBox::EMPTY;
                for o in &board.outlines {
                    b.union(&o.bbox());
                }
                (!b.is_empty()).then_some(b)
            },
        }
    }

    fn xy(&self, p: Point) -> Xy {
        [
            (p.x - self.scene.origin.x) as f64 / 1e6,
            (p.y - self.scene.origin.y) as f64 / 1e6,
        ]
    }

    fn ring(&self, c: &Contour) -> Vec<Xy> {
        c.flatten(self.tol_nm)
            .into_iter()
            .map(|p| self.xy(p))
            .collect()
    }

    fn polygon_rings(&self, p: &Polygon) -> Vec<Vec<Xy>> {
        let mut rings = vec![self.ring(&p.outline)];
        rings.extend(p.holes.iter().map(|h| self.ring(h)));
        rings
    }

    fn face_z(&self, side: Side) -> (f64, f64) {
        let half = self.scene.thickness / 2.0;
        match side {
            Side::Top => (half, 1.0),
            Side::Bottom => (-half, -1.0),
        }
    }

    fn circle_segments(&self, radius_mm: f64) -> usize {
        arc_steps(radius_mm * 1e6, 360.0, self.tol_nm).clamp(8, 96)
    }

    /// Every drilled or milled hole in board coordinates, with whether it is plated.
    fn holes(&self) -> Vec<(Contour, bool)> {
        let mut out = Vec::new();
        for p in &self.board.pads {
            if let Some(d) = &p.drill
                && d.diameter > 0
            {
                let plated = d.plated && p.kind != PadKind::NonPlated;
                out.push((d.contour(p.position, p.rotation), plated));
            }
        }
        for v in &self.board.vias {
            if v.drill > 0 {
                out.push((Contour::circle(v.position, v.drill / 2), true));
            }
        }
        for h in &self.board.holes {
            if h.drill.diameter > 0 {
                out.push((h.drill.contour(h.position, h.rotation), h.drill.plated));
            }
        }
        out
    }

    fn body(&mut self) {
        let board = self.board;
        let mut outlines: Vec<Vec<Xy>> = board.outlines.iter().map(|o| self.ring(o)).collect();
        if outlines.is_empty() {
            let b = board.bbox();
            if b.is_empty() {
                return;
            }
            outlines.push(self.ring(&Contour::rect(b.min, b.max)));
        }
        let mut cuts: Vec<Vec<Vec<Xy>>> = vec![Vec::new(); outlines.len()];
        let assign = |cuts: &mut Vec<Vec<Vec<Xy>>>, ring: Vec<Xy>| {
            let Some(&probe) = ring.first() else { return };
            let center = centroid(&ring);
            let probe = if ring_contains(&ring, center) {
                center
            } else {
                probe
            };
            if let Some(i) = outlines.iter().position(|o| ring_contains(o, probe)) {
                cuts[i].push(ring);
            }
        };
        for c in &board.cutouts {
            assign(&mut cuts, self.ring(c));
        }
        for (c, _) in self.holes() {
            assign(&mut cuts, self.ring(&c));
        }
        let half = self.scene.thickness / 2.0;
        let mut faces = Mesh::new("board_faces", mat::MASK);
        let mut edges = Mesh::new("board_edges", mat::LAMINATE);
        for (outline, holes) in outlines.into_iter().zip(cuts) {
            let mut rings = vec![outline];
            rings.extend(holes);
            faces.flat(&rings, half, true);
            faces.flat(&rings, -half, false);
            for (i, r) in rings.iter().enumerate() {
                edges.wall(r, -half, half, i == 0);
            }
        }
        self.scene.meshes.push(faces);
        self.scene.meshes.push(edges);
    }

    /// Plated barrels in the finish colour, unplated walls in laminate (already part of the
    /// board edges), and dark caps over holes in boards that only know drills (Gerber sets),
    /// where flashed copper would otherwise cover them.
    fn barrels(&mut self) {
        let half = self.scene.thickness / 2.0;
        let mut plated = Mesh::new("hole_plating", mat::FINISH);
        let mut caps = Mesh::new("hole_caps", mat::HOLE);
        let needs_caps = self.options.surface && self.board.pads.is_empty();
        for (c, is_plated) in self.holes() {
            let ring = self.ring(&c);
            if is_plated {
                plated.wall(&ring, -half - Z_COPPER, half + Z_COPPER, false);
            }
            if needs_caps {
                caps.flat(std::slice::from_ref(&ring), half + Z_CAP, true);
                caps.flat(std::slice::from_ref(&ring), -half - Z_CAP, false);
            }
        }
        self.scene.meshes.push(plated);
        self.scene.meshes.push(caps);
    }

    fn surface(&mut self, side: Side) {
        let board = self.board;
        let (face, s) = self.face_z(side);
        let up = side == Side::Top;
        let tag = if up { "top" } else { "bottom" };
        let copper_layer = match side {
            Side::Top => Layer::TOP_COPPER,
            Side::Bottom => Layer::BOTTOM_COPPER,
        };
        let z_copper = face + s * Z_COPPER;
        let z_open = face + s * Z_OPEN;
        let z_paste = face + s * Z_PASTE;
        let z_silk = face + s * Z_SILK;

        let mut covered = Mesh::new(format!("copper_{tag}"), mat::COVERED_COPPER);
        let mut open = Mesh::new(format!("finish_{tag}"), mat::FINISH);
        let mut cleared = Mesh::new(format!("copper_clear_{tag}"), mat::MASK);
        let mut paste = Mesh::new(format!("paste_{tag}"), mat::PASTE);
        let mut silk = Mesh::new(format!("silkscreen_{tag}"), mat::SILK);

        for z in board
            .zones
            .iter()
            .filter(|z| z.layer == copper_layer && !z.keepout)
        {
            for p in &z.fill {
                covered.flat(&self.polygon_rings(p), z_copper, up);
            }
        }
        for t in board.tracks.iter().filter(|t| t.layer == copper_layer) {
            for poly in self.shape_polygons(&t.shape, false, t.width) {
                covered.flat(&poly, z_copper, up);
            }
        }
        // Gerber-style polarity: each run of dark or clear shapes sits a little above the
        // previous run, and clear shapes are painted in the mask colour.
        let mut level = 0usize;
        let mut last_clear = false;
        for g in board.graphics.iter().filter(|g| g.layer == copper_layer) {
            if g.clear != last_clear {
                level += 1;
                last_clear = g.clear;
            }
            let z = z_copper + s * Z_LEVEL * (level.min(20) as f64);
            let target = if g.clear { &mut cleared } else { &mut covered };
            for poly in self.shape_polygons(&g.shape, g.filled, g.stroke.width) {
                target.flat(&poly, z, up);
            }
        }
        for p in &board.pads {
            let copper = p.copper_on(copper_layer);
            if copper.is_none() && !p.has_paste(side) {
                continue;
            }
            let hole = p
                .drill
                .as_ref()
                .filter(|d| d.diameter > 0)
                .map(|d: &Drill| self.ring(&d.contour(p.position, p.rotation)));
            let draw = |target: &mut Mesh, z, geometry: &PadCopper, margin| {
                for poly in p.placed_polygons(geometry, margin) {
                    let mut rings = self.polygon_rings(&poly);
                    if let Some(h) = &hole
                        && h.first().is_some_and(|&q| ring_contains(&rings[0], q))
                    {
                        rings.push(h.clone());
                    }
                    target.flat(&rings, z, up);
                }
            };
            if let Some(c) = &copper {
                // An opening smaller than the copper leaves a covered rim. A larger
                // opening cannot expose more metal than is present on the pad.
                let margin = p.mask_margin.unwrap_or(0).min(0);
                if !p.mask_open(side) || margin < 0 {
                    draw(&mut covered, z_copper, c, 0);
                }
                if p.mask_open(side) {
                    draw(&mut open, z_open, c, margin);
                }
            }
            if p.has_paste(side) {
                let face = copper.unwrap_or_else(|| p.surface_geometry(side));
                draw(&mut paste, z_paste, &face, p.paste_margin.unwrap_or(0));
            }
        }
        for v in board.vias.iter().filter(|v| v.span.contains(copper_layer)) {
            let c = self.xy(v.position);
            let r = v.diameter as f64 / 2e6;
            let n = self.circle_segments(r);
            let mut rings = vec![circle(c, r, n)];
            if v.drill > 0 {
                rings.push(circle(c, v.drill as f64 / 2e6, n));
            }
            if v.tented[side as usize] {
                covered.flat(&rings, z_copper, up);
            } else {
                open.flat(&rings, z_open, up);
            }
        }
        for g in board.graphics.iter().filter(|g| !g.clear) {
            let (target, z) = if g.layer == Layer::SolderMask(side) {
                (&mut open, z_open)
            } else if g.layer == Layer::SolderPaste(side) {
                (&mut paste, z_paste)
            } else if g.layer == Layer::Silkscreen(side) {
                (&mut silk, z_silk)
            } else {
                continue;
            };
            for poly in self.shape_polygons(&g.shape, g.filled, g.stroke.width) {
                target.flat(&poly, z, up);
            }
        }
        for t in board.texts.iter().filter(|t| t.text.visible) {
            let (target, z) = if t.layer == Layer::Silkscreen(side) {
                (&mut silk, z_silk)
            } else if t.layer == Layer::SolderPaste(side) {
                (&mut paste, z_paste)
            } else if t.layer == copper_layer {
                (&mut covered, z_copper)
            } else {
                continue;
            };
            let mut prim = ecad_draw::board::board_text_prim(t);
            // Outline-font text is drawn with the stroke font too.
            if let ecad_draw::Prim::Text { font, .. } = &mut prim {
                *font = ecad_draw::TextFont::Stroke;
            }
            let Some(stroked) = prim.stroke_text() else {
                continue;
            };
            let to_nm = |p: [f32; 2]| Point::from_mm(f64::from(p[0]), f64::from(p[1]));
            let pen = Point::from_mm(f64::from(stroked.pen), 0.0).x;
            for stroke in stroked.strokes {
                let shape = Shape::Polyline {
                    points: stroke.into_iter().map(to_nm).collect(),
                };
                for poly in self.shape_polygons(&shape, false, pen) {
                    target.flat(&poly, z, up);
                }
            }
        }
        self.scene
            .meshes
            .extend([covered, cleared, open, paste, silk]);
    }

    /// The filled area a shape covers: its inside when filled and closed, plus a band of
    /// `width` along its path.
    fn shape_polygons(&self, shape: &Shape, filled: bool, width: i64) -> Vec<Vec<Vec<Xy>>> {
        let mut out = Vec::new();
        if let Some(limit) = &self.limit {
            let b = shape.bbox();
            let w = width.max(0);
            if b.max.x + w < limit.min.x
                || b.min.x - w > limit.max.x
                || b.max.y + w < limit.min.y
                || b.min.y - w > limit.max.y
            {
                return out;
            }
        }
        let (paths, closed) = self.shape_paths(shape);
        if filled && closed {
            match shape {
                Shape::Polygon(p) => out.push(self.polygon_rings(p)),
                _ => {
                    if let Some(first) = paths.first() {
                        out.push(vec![first.clone()]);
                    }
                }
            }
        }
        if width > 0 {
            let w = width as f64 / 1e6;
            let half = (self.circle_segments(w / 2.0) / 2).clamp(3, 12);
            for path in &paths {
                let n = path.len();
                if n == 1 {
                    out.push(vec![circle(path[0], w / 2.0, half * 2)]);
                }
                let segs = if closed { n } else { n.saturating_sub(1) };
                for i in 0..segs {
                    let (a, b) = (path[i], path[(i + 1) % n]);
                    out.push(vec![stadium(a, b, w, half)]);
                }
            }
        } else if !(filled && closed) {
            // A hairline: give it a visible width of 0.05 mm.
            for path in &paths {
                let n = path.len();
                let segs = if closed { n } else { n.saturating_sub(1) };
                for i in 0..segs {
                    out.push(vec![stadium(path[i], path[(i + 1) % n], 0.05, 3)]);
                }
            }
        }
        out
    }

    /// A shape's vertex paths in scene millimetres, and whether they are closed loops.
    fn shape_paths(&self, shape: &Shape) -> (Vec<Vec<Xy>>, bool) {
        let tol = self.tol_nm;
        match shape {
            Shape::Line { start, end } => (vec![vec![self.xy(*start), self.xy(*end)]], false),
            Shape::Arc {
                center,
                radius,
                start_angle,
                sweep,
            } => {
                let steps = arc_steps(*radius as f64, *sweep, tol);
                let r = *radius as f64 / 1e6;
                let c = self.xy(*center);
                let pts = (0..=steps)
                    .map(|i| {
                        let a = (start_angle + sweep * i as f64 / steps as f64).to_radians();
                        [c[0] + r * a.cos(), c[1] + r * a.sin()]
                    })
                    .collect();
                (vec![pts], false)
            }
            Shape::Circle { center, radius } => {
                let r = *radius as f64 / 1e6;
                (
                    vec![circle(self.xy(*center), r, self.circle_segments(r))],
                    true,
                )
            }
            Shape::Ellipse {
                center,
                radius_x,
                radius_y,
                rotation,
            } => {
                let (rx, ry) = (*radius_x as f64 / 1e6, *radius_y as f64 / 1e6);
                let n = self.circle_segments(rx.max(ry));
                let c = self.xy(*center);
                let (sr, cr) = rotation.to_radians().sin_cos();
                let pts = (0..n)
                    .map(|i| {
                        let a = std::f64::consts::TAU * i as f64 / n as f64;
                        let (x, y) = (rx * a.cos(), ry * a.sin());
                        [c[0] + x * cr - y * sr, c[1] + x * sr + y * cr]
                    })
                    .collect();
                (vec![pts], true)
            }
            Shape::Rect {
                min,
                max,
                corner_radius,
            } => {
                let lo = Point::new(min.x.min(max.x), min.y.min(max.y));
                let hi = Point::new(min.x.max(max.x), min.y.max(max.y));
                (
                    vec![self.ring(&Contour::rounded_rect(lo, hi, *corner_radius))],
                    true,
                )
            }
            Shape::Polyline { points } => {
                (vec![points.iter().map(|p| self.xy(*p)).collect()], false)
            }
            Shape::Polygon(p) => {
                let mut paths = vec![self.ring(&p.outline)];
                paths.extend(p.holes.iter().map(|h| self.ring(h)));
                (paths, true)
            }
            Shape::Bezier { points } => (
                vec![
                    ecad_model::outline::flatten_bezier(points, 24)
                        .into_iter()
                        .map(|p| self.xy(p))
                        .collect(),
                ],
                false,
            ),
        }
    }

    fn components(&mut self) {
        let board = self.board;
        for (id, comp) in board.components.iter().enumerate() {
            if comp.do_not_populate && !self.options.show_dnp {
                continue;
            }
            let (face, _) = self.face_z(comp.side);
            let at = self.xy(comp.position);
            let mut frame = mul(&translate(at[0], at[1], face), &rotate_z(comp.rotation));
            if comp.side == Side::Bottom {
                frame = mul(&frame, &rotate_y(180.0));
            }
            let inverse = rigid_inverse(&frame);
            let origin = self.scene.origin;
            let local = move |p: Point| {
                let q = [(p.x - origin.x) as f64 / 1e6, (p.y - origin.y) as f64 / 1e6];
                let l = math::apply(&inverse, [q[0], q[1], face]);
                [l[0], l[1]]
            };
            let mut models = Vec::new();
            for (mi, m) in comp.models.iter().enumerate() {
                if !m.visible {
                    continue;
                }
                let generated = match &m.source {
                    ecad_model::board::ModelSource::Extruded {
                        outline,
                        standoff,
                        height,
                        color,
                    } => {
                        let ring: Vec<Xy> = outline
                            .flatten(self.tol_nm)
                            .into_iter()
                            .map(local)
                            .collect();
                        let material = match color {
                            Some(c) => {
                                self.scene.materials.push(Material::srgb(
                                    &format!("body_{}", comp.designator),
                                    Color {
                                        a: (m.opacity.clamp(0.0, 1.0) * 255.0) as u8,
                                        ..*c
                                    },
                                    0.0,
                                    0.6,
                                ));
                                self.scene.materials.len() - 1
                            }
                            None => mat::BODY,
                        };
                        let mut mesh = Mesh::new(format!("{}_body", comp.designator), material);
                        mesh.prism(&[ring], *standoff as f64 / 1e6, *height as f64 / 1e6);
                        Some(mesh)
                    }
                    _ => None,
                };
                let transform = if generated.is_some() {
                    math::IDENTITY
                } else {
                    let o = m.offset;
                    let t = translate(o.x as f64 / 1e6, o.y as f64 / 1e6, o.z as f64 / 1e6);
                    let r = mul(
                        &rotate_z(m.rotation[2]),
                        &mul(&rotate_y(m.rotation[1]), &rotate_x(m.rotation[0])),
                    );
                    mul(&t, &mul(&r, &scale(m.scale[0], m.scale[1], m.scale[2])))
                };
                models.push(ModelNode {
                    model: mi,
                    transform,
                    generated,
                });
            }
            let placeholder = if self.options.placeholders {
                self.placeholder(id, comp.height, &local)
            } else {
                None
            };
            self.scene.components.push(ComponentNode {
                component: id,
                designator: comp.designator.clone(),
                side: comp.side,
                transform: frame,
                models,
                placeholder,
            });
        }
    }

    fn placeholder(
        &self,
        id: ComponentId,
        height: Option<i64>,
        local: &impl Fn(Point) -> Xy,
    ) -> Option<Mesh> {
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        let mut any = false;
        for p in self.board.pads.iter().filter(|p| p.component == Some(id)) {
            let r = p.size.width.max(p.size.height) / 2;
            for (dx, dy) in [(-r, -r), (r, -r), (r, r), (-r, r)] {
                let q = local(Point::new(p.position.x + dx, p.position.y + dy));
                for k in 0..2 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
            }
            any = true;
        }
        if !any {
            return None;
        }
        // Shrink to roughly the body between the pads, keeping a sensible minimum.
        let size = [(hi[0] - lo[0]).max(0.4), (hi[1] - lo[1]).max(0.4)];
        let c = [f64::midpoint(lo[0], hi[0]), f64::midpoint(lo[1], hi[1])];
        let (w, d) = (size[0] * 0.8, size[1] * 0.8);
        let h = height.map_or_else(|| (w.min(d) * 0.5).clamp(0.3, 3.0), |h| h as f64 / 1e6);
        let ring = vec![
            [c[0] - w / 2.0, c[1] - d / 2.0],
            [c[0] + w / 2.0, c[1] - d / 2.0],
            [c[0] + w / 2.0, c[1] + d / 2.0],
            [c[0] - w / 2.0, c[1] + d / 2.0],
        ];
        let mut mesh = Mesh::new("placeholder", mat::BODY);
        mesh.prism(&[ring], 0.0, h);
        Some(mesh)
    }
}

fn centroid(ring: &[Xy]) -> Xy {
    let n = ring.len().max(1) as f64;
    let (x, y) = ring
        .iter()
        .fold((0.0, 0.0), |(x, y), p| (x + p[0], y + p[1]));
    [x / n, y / n]
}
