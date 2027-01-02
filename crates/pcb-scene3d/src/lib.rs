//! Builds a 3D scene from an [`ecad_model`] board and, with the `glb` feature, writes it as
//! glTF binary (GLB).
//!
//! The scene is in millimetres with Z up and the board's midplane at Z = 0; the top side faces
//! +Z. The laminate body includes structural films and inner copper. The outer copper, exposed
//! finish, solder mask, silkscreen and paste are flat meshes stacked on each face with the
//! stack-up's thicknesses (defaults without one, keeping the board's total thickness), and
//! parts are seated on the paste. Components carry their 3D models
//! as placements; `glb::write_glb` loads them through a [`loaders::ModelLoader`] and turns the
//! scene to the Y-up frame glTF expects.
//!
//! Board text is placed as the 2D views place it. With the `liberation-fonts` feature, text in
//! an outline font is drawn with the bundled faces; the rest uses `ecad-draw`'s stroke font.
//!
//! The substrate, each copper foil and each mask are independent. The raised coating
//! above covered metal is visible only when both its mask and its foil are shown.
//!
//! ```
//! use ecad_model::board::Board;
//! use ecad_model::geometry::{Contour, Point};
//!
//! use pcb_scene3d::{SceneLayer, SceneOptions, build_scene};
//!
//! let board = Board {
//!     outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
//!     ..Board::default()
//! };
//! let scene = build_scene(&board, &SceneOptions::default());
//! assert!(scene.meshes.iter().any(|mesh| mesh.layer == SceneLayer::Board));
//! ```
//!
//! Specifications: [scene](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/SCENE.md), [component models](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/MODELS.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

pub mod analysis;
pub mod archive;
pub mod contact;
mod copper;
mod drills;
mod edges;
#[cfg(feature = "step")]
pub mod edit;
#[cfg(feature = "step")]
pub mod export;
pub mod feature;
#[cfg(feature = "glb")]
pub mod glb;
pub mod gzip;
#[cfg(feature = "step")]
pub mod iges;
pub mod jobs;
#[cfg(feature = "kicad")]
pub mod kicad;
mod layer;
pub mod levels;
pub mod loaders;
pub mod math;
pub mod mesh;
pub mod nearest;
#[cfg(feature = "picture")]
pub mod picture;
pub mod refine;
mod regions;
mod snapshot;
pub mod spacing;
#[cfg(feature = "step")]
pub mod step;
mod surface;
mod sweep;
pub mod vrml;

pub use layer::SceneLayer;
pub use snapshot::SnapshotError;

use std::collections::BTreeSet;

use ecad_model::board::{Board, ComponentId, ModelSet, NetId, PlatedEdge, StackRegion};
use ecad_model::geometry::{BBox, Color, Contour, Point, Polygon, Shape, arc_steps};
use ecad_model::layer::{Layer, Side};
use ecad_model::outline::{bezier_steps, flatten_bezier};

use crate::math::{Mat4, mul, rigid_inverse, rotate_x, rotate_y, rotate_z, scale, translate};
use crate::mesh::{Mesh, Xy, circle, pen, rectangle};
use crate::surface::Region;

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
        Self::from_srgb_f32(
            name,
            [c.r, c.g, c.b, c.a].map(|v| f32::from(v) / 255.0),
            metallic,
            roughness,
        )
    }

    /// A material from sRGB components in `[0, 1]` and a linear alpha, as model files
    /// (VRML `diffuseColor`, STEP `COLOUR_RGB`) write them: KiCad shows those numbers as
    /// display colours, so they are linearised here. A value that is not finite, which a
    /// damaged file can hold, becomes opaque, not metallic or of [`DEFAULT_ROUGHNESS`].
    pub fn from_srgb_f32(name: &str, c: [f32; 4], metallic: f32, roughness: f32) -> Self {
        Self {
            name: name.to_owned(),
            color: [
                srgb_to_linear(c[0]),
                srgb_to_linear(c[1]),
                srgb_to_linear(c[2]),
                fraction_or(c[3], 1.0),
            ],
            metallic: fraction_or(metallic, 0.0),
            roughness: fraction_or(roughness, DEFAULT_ROUGHNESS),
        }
    }

    /// Its base colour as sRGB, with the opacity as it is: the way back from [`Self::from_srgb_f32`].
    pub fn to_srgb(&self) -> [f32; 4] {
        let [r, g, b, a] = self.color;
        [linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b), a]
    }
}

/// Roughness of a surface whose file gives none that can be used: neither matt nor glossy.
pub const DEFAULT_ROUGHNESS: f32 = 0.5;

/// `v` limited to `[0, 1]`, or `fallback` when `v` is NaN or infinite.
fn fraction_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        fallback
    }
}

/// One sRGB component in `[0, 1]` to linear light.
pub fn srgb_to_linear(v: f32) -> f32 {
    let v = if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) };
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// One component of linear light in `[0, 1]` to sRGB.
///
/// ```
/// # use pcb_scene3d::{linear_to_srgb, srgb_to_linear};
/// for v in [0.0, 0.02, 0.5, 1.0] {
///     assert!((linear_to_srgb(srgb_to_linear(v)) - v).abs() < 1e-5);
/// }
/// ```
pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// `v`, or `fallback` when `v` is NaN or infinite.
fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

/// Farthest a point is placed from the scene's origin, millimetres: one kilometre, well past
/// the 100 m that file readers keep coordinates within. A damaged coordinate beyond it would
/// leave the polygon operations no precision for the board itself.
const FARTHEST: f64 = 1e6;

/// A board point in scene millimetres, at most [`FARTHEST`] from the origin on each axis.
fn scene_xy(p: Point, origin: Point) -> Xy {
    [
        p.x.saturating_sub(origin.x) as f64 / 1e6,
        p.y.saturating_sub(origin.y) as f64 / 1e6,
    ]
    .map(|v| v.clamp(-FARTHEST, FARTHEST))
}

/// Indices of the fixed board materials in [`Scene::materials`].
pub mod mat {
    /// Bare laminate on faces, edges and hole walls.
    pub const LAMINATE: usize = 0;
    /// Top solder mask.
    pub const MASK: usize = 1;
    /// Copper seen through the mask.
    pub const COVERED_COPPER: usize = 2;
    /// Exposed copper of the top with its surface finish.
    pub const FINISH: usize = 3;
    /// Silkscreen ink.
    pub const SILK: usize = 4;
    /// Inside of a hole, seen from above where the hole is not cut.
    pub const HOLE: usize = 5;
    /// Placeholder component body.
    pub const BODY: usize = 6;
    /// Solder paste.
    pub const PASTE: usize = 7;
    /// Copper foils, lands and plated via walls.
    pub const COPPER: usize = 8;
    /// Bottom solder mask.
    pub const BOTTOM_MASK: usize = 9;
    /// Raised bottom solder mask above copper.
    pub const BOTTOM_COVERED_COPPER: usize = 10;
    /// Bottom silkscreen ink.
    pub const BOTTOM_SILK: usize = 11;
    /// Flexible insulating film visible between the exposed conductors.
    pub const FLEX: usize = 12;
    /// Resin in a filled or plugged hole.
    pub const VIA_FILL: usize = 13;
    /// Exposed copper of the bottom with its surface finish.
    pub const BOTTOM_FINISH: usize = 14;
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
    /// Finish colour override. Unspecified board finishes use gold.
    pub finish_color: Option<Color>,
    /// Bare laminate colour.
    pub laminate_color: Color,
    /// Draw copper, mask openings and silkscreen.
    pub surface: bool,
    /// Place component models.
    pub components: bool,
    /// Place models of do-not-populate components.
    pub show_dnp: bool,
    /// Give components without a usable model a box over their pads.
    pub placeholders: bool,
    /// Which models of the components to place.
    pub models: ModelSet,
}

impl Default for SceneOptions {
    fn default() -> Self {
        Self {
            tolerance: 0.01,
            mask_color: None,
            silk_color: None,
            finish_color: None,
            laminate_color: Color::rgb(0xd4, 0xbf, 0x8c),
            surface: true,
            components: true,
            show_dnp: false,
            placeholders: true,
            models: ModelSet::Rendering,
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
    /// A box over the pads, for when no model can be shown. `None` when the component's models
    /// are all hidden.
    pub placeholder: Option<Mesh>,
}

/// One model of a component.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelNode {
    /// Index in the component's models of [`Scene::model_set`].
    pub model: usize,
    /// Model frame to component frame.
    pub transform: Mat4,
    /// Mesh for a parametric body, already in the model frame.
    pub generated: Option<Mesh>,
    /// `Model3d::opacity` in `[0, 1]`, multiplied into the alpha of a loaded model's
    /// materials (a generated body already carries it in its material).
    pub opacity: f32,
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
    /// The set that [`ModelNode::model`] counts in.
    pub model_set: ModelSet,
}

impl Scene {
    /// Sorts the components so that the models used most often are loaded first: a few files then
    /// complete most of a board, before the large models of single parts. Components with the same
    /// models follow each other. [`ComponentNode::component`] still names the part.
    pub fn repeated_models_first(&mut self, board: &Board) {
        use std::cmp::Reverse;
        use std::collections::HashMap;
        let mut groups = HashMap::new();
        let mut counts: Vec<usize> = Vec::new();
        let mut group_of = vec![0; board.components.len()];
        for c in &self.components {
            let part = &board.components[c.component];
            let models: Vec<_> = c
                .models
                .iter()
                .filter_map(|node| {
                    loaders::ModelKey::new(&part.models_of(self.model_set)[node.model])
                })
                .collect();
            let group = *groups.entry(models).or_insert_with(|| {
                counts.push(0);
                counts.len() - 1
            });
            counts[group] += 1;
            group_of[c.component] = group;
        }
        self.components.sort_by_key(|c| {
            let group = group_of[c.component];
            (Reverse(counts[group]), group)
        });
    }
}

/// Which part of one net's copper [`build_net_overlay`] builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetFilter {
    /// The net.
    pub net: NetId,
    /// The copper layers to build; `None` builds every layer.
    pub layers: Option<Vec<Layer>>,
    /// Build the plated walls of the net's vias and pad holes.
    pub barrels: bool,
}

impl NetFilter {
    /// All of the net's copper: every layer and its plated holes.
    pub fn all(net: NetId) -> Self {
        Self {
            net,
            layers: None,
            barrels: true,
        }
    }
}

/// Builds the copper of one net as meshes that lie exactly on the board's own: the same
/// names, materials and heights as in [`build_scene`], so a viewer can draw them over the
/// board (with a small depth bias) to highlight the net, and hide them with the same layer
/// switches. Each outer layer is split as the board is: copper in a mask opening (`copper_*`
/// and `finish_*`), copper under mask (`mask_relief_*`, at the coating's height) and the
/// foil's edges. Plated walls of the net's vias and pad holes are in `via_barrels` and
/// `hole_plating`. There is no laminate, mask film, paste, silkscreen or component.
///
/// The cost grows with the net's own items, not with the board: drill holes, mask openings
/// and clear artwork are taken from the whole board only where they meet the net.
pub fn build_net_overlay(board: &Board, options: &SceneOptions, filter: &NetFilter) -> Scene {
    build(board, options, Some(Overlay::Net(filter)))
}

/// Builds the copper lands and plated holes of the selected indices in [`Board::pads`].
/// Pads need no net. Other pads, tracks, zones and vias on the same net stay out of
/// the overlay. Holes and mask openings from the whole board still cut the selected
/// copper, with the same layer keys and surface heights as [`build_net_overlay`].
/// Out-of-range indices are ignored. An empty selection produces no meshes.
pub fn build_pad_overlay(board: &Board, options: &SceneOptions, pads: &BTreeSet<usize>) -> Scene {
    build(board, options, Some(Overlay::Pads(pads)))
}

/// Builds the scene for a board.
pub fn build_scene(board: &Board, options: &SceneOptions) -> Scene {
    build(board, options, None)
}

/// The components of a board as [`build_scene`] places them, in the same frame and with the same materials, without a
/// mesh of the board itself. It takes little time also for a large board: a viewer that changes the model of a
/// component keeps the meshes of the board.
pub fn build_components(board: &Board, options: &SceneOptions) -> Scene {
    let mut b = Builder::new(board, options, None);
    if options.components {
        b.components();
    }
    b.scene
}

#[derive(Clone, Copy)]
enum Overlay<'a> {
    Net(&'a NetFilter),
    /// The copper of one net or, with `None`, the copper that has no net.
    Conductor(Option<NetId>),
    Pads(&'a BTreeSet<usize>),
}

fn build(board: &Board, options: &SceneOptions, overlay: Option<Overlay<'_>>) -> Scene {
    let plating = ecad_draw::board::edge_plating(board);
    let mut b = Builder::new(board, options, overlay);
    b.plated_edges = &plating.edges;
    if let Some(Overlay::Pads(pads)) = overlay
        && pads.first().is_none_or(|&i| i >= board.pads.len())
    {
        return b.scene;
    }
    b.build_stack_regions();
    if overlay.is_none() && options.components {
        b.components();
    }
    let mut scene = b.scene;
    scene.meshes.retain(|m| !m.is_empty());
    scene
}

struct Builder<'a> {
    board: &'a Board,
    region: Option<&'a StackRegion>,
    /// Heights of the section being built.
    levels: levels::Levels,
    /// Heights of the uniform board.
    board_levels: levels::Levels,
    options: &'a SceneOptions,
    scene: Scene,
    tol_nm: f64,
    /// The bounds of the outlines that enclose something, `None` without one; surface shapes entirely outside it (notes and drawings that
    /// fabrication files often carry) are left out.
    limit: Option<BBox>,
    overlay: Option<Overlay<'a>>,
    /// The holes to drill, all of them without a choice.
    drilled: Option<&'a BTreeSet<analysis::HoleRef>>,
    /// Whether true dimensions are asked for: every arc keeps the tolerance, and what has no
    /// width is left out. A picture limits the corners and shows a hairline.
    for_analysis: bool,
    plating: Plate,
    /// Those that the source states. A picture also has the ones that [`ecad_draw::board::edge_plating`] estimates.
    plated_edges: &'a [PlatedEdge],
}

/// Thickness of plated copper.
#[derive(Clone, Copy)]
struct Plate {
    /// On the walls of holes, nanometres. A picture has walls without thickness.
    hole_wall: Option<i64>,
    /// On edges that give none, millimetres.
    edge: f64,
}

/// Most sides of a circle in a picture.
const PICTURE_SIDES: usize = 96;
/// Most sides of the round end of a stroke in a picture.
const PICTURE_END_SIDES: usize = 12;
/// Most sides of a circle for analysis: the chord of a hole of 100 mm still stays within a
/// micrometre.
const ANALYSIS_SIDES: usize = 720;

impl<'a> Builder<'a> {
    fn new(board: &'a Board, options: &'a SceneOptions, overlay: Option<Overlay<'a>>) -> Self {
        let thickness = board.thickness_or_default();
        let materials = surface::materials(board, options);
        let levels = levels::Levels::board(board, levels::DEFAULT_COPPER);
        let tol_nm = finite_or(options.tolerance, SceneOptions::default().tolerance) * 1e6;
        Self {
            board,
            region: None,
            levels,
            board_levels: levels,
            options,
            scene: Scene {
                origin: board.bbox().center(),
                thickness: thickness as f64 / 1e6,
                materials,
                meshes: Vec::new(),
                components: Vec::new(),
                model_set: options.models,
            },
            tol_nm,
            limit: drills::outline_box(board, tol_nm),
            overlay,
            drilled: None,
            for_analysis: false,
            plating: Plate {
                hole_wall: None,
                edge: edges::DEFAULT_PLATING,
            },
            plated_edges: &board.plated_edges,
        }
    }

    /// A builder of the same board, section and options that starts with no meshes, so a
    /// part of the section can be built on another thread.
    fn fork(&self) -> Self {
        Self {
            scene: Scene {
                origin: self.scene.origin,
                thickness: self.scene.thickness,
                materials: self.scene.materials.clone(),
                meshes: Vec::new(),
                components: Vec::new(),
                model_set: self.scene.model_set,
            },
            ..*self
        }
    }

    fn on_net(&self, net: Option<NetId>) -> bool {
        match self.overlay {
            None => true,
            Some(Overlay::Net(filter)) => net == Some(filter.net),
            Some(Overlay::Conductor(wanted)) => net == wanted,
            Some(Overlay::Pads(_)) => false,
        }
    }

    fn includes_pad(&self, index: usize, net: Option<NetId>) -> bool {
        match self.overlay {
            Some(Overlay::Pads(pads)) => pads.contains(&index),
            _ => self.on_net(net),
        }
    }

    fn xy(&self, p: Point) -> Xy {
        scene_xy(p, self.scene.origin)
    }

    /// The outlines' bounds as `[min x, min y, max x, max y]` in scene millimetres.
    fn limit_box(&self) -> Option<[f64; 4]> {
        let limit = self.limit?;
        let ([x0, y0], [x1, y1]) = (self.xy(limit.min), self.xy(limit.max));
        Some([x0, y0, x1, y1])
    }

    /// Whether a box in scene millimetres lies wholly outside the board's outlines. Such
    /// items cannot show, and one very far away would cost the others their precision: the
    /// polygon operations fit one integer grid to everything they are given.
    fn off_board(&self, b: &[f64; 4]) -> bool {
        self.limit_box()
            .is_some_and(|limit| !surface::overlaps(b, &limit))
    }

    fn ring(&self, c: &Contour) -> Vec<Xy> {
        c.flatten(self.tol_nm)
            .into_iter()
            .map(|p| self.xy(p))
            .collect()
    }

    /// The area of a polygon (PV-SCN-3.8), see [`surface::filled_area`].
    fn polygon_region(&self, p: &Polygon) -> Region {
        self.area_of(p.rings())
    }

    /// The area of an outline, the first of the contours, less its holes, see [`surface::filled_area`].
    fn area_of<'c>(&self, contours: impl Iterator<Item = &'c Contour>) -> Region {
        surface::filled_area(contours.map(|c| self.ring(c)).collect())
    }

    fn circle_segments(&self, radius_mm: f64) -> usize {
        let most = if self.for_analysis {
            ANALYSIS_SIDES
        } else {
            PICTURE_SIDES
        };
        arc_steps(radius_mm * 1e6, 360.0, self.tol_nm).clamp(8, most)
    }

    /// The sides of the half circle at the end of a stroke.
    fn end_segments(&self, width_mm: f64) -> usize {
        let sides = self.circle_segments(width_mm / 2.0);
        if self.for_analysis {
            sides.div_ceil(2)
        } else {
            (sides / 2).clamp(3, PICTURE_END_SIDES)
        }
    }

    /// Whether a shape stroked `width` wide lies wholly outside the board's outlines.
    fn beyond_limit(&self, shape: &Shape, width: i64) -> bool {
        let Some(limit) = &self.limit else {
            return false;
        };
        let b = shape.bbox();
        let w = width.max(0);
        // Saturate: a stroke width near `i64::MAX` must not overflow (S4-6).
        b.max.x.saturating_add(w) < limit.min.x
            || b.min.x.saturating_sub(w) > limit.max.x
            || b.max.y.saturating_add(w) < limit.min.y
            || b.min.y.saturating_sub(w) > limit.max.y
    }

    /// The filled area a shape covers: its inside when filled and closed, plus a band of
    /// `width` along its path.
    fn shape_polygons(&self, shape: &Shape, filled: bool, width: i64) -> Region {
        let mut out = Vec::new();
        if self.beyond_limit(shape, width) {
            return out;
        }
        let (paths, closed) = self.shape_paths(shape);
        if filled && closed {
            match shape {
                Shape::Polygon(p) => out.extend(self.polygon_region(p)),
                _ => {
                    if let Some(first) = paths.first() {
                        out.push(vec![first.clone()]);
                    }
                }
            }
        }
        if width > 0 {
            let w = width as f64 / 1e6;
            let half = self.end_segments(w);
            for path in &paths {
                if let [only] = path[..] {
                    out.push(vec![circle(only, w / 2.0, half * 2)]);
                }
                out.extend(pen(path, closed, w, half));
            }
        } else if width == 0 && !(filled && closed) && !self.for_analysis {
            // A hairline: give it a visible width of 0.05 mm. Below 0 there is no stroke.
            out.extend(paths.iter().flat_map(|path| pen(path, closed, 0.05, 3)));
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
                // More than a full turn covers nothing new.
                let sweep = finite_or(*sweep, 0.0).clamp(-360.0, 360.0);
                let start_angle = finite_or(*start_angle, 0.0);
                let steps = arc_steps(*radius as f64, sweep, tol).max(1);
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
                let (sr, cr) = finite_or(*rotation, 0.0).to_radians().sin_cos();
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
            Shape::Polygon(p) => (p.rings().map(|r| self.ring(r)).collect(), true),
            Shape::Bezier { points } => (
                vec![
                    flatten_bezier(points, bezier_steps(points, tol))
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
        // Flatten each region once, not once per component (CX32).
        let regions: Vec<_> = board
            .stack_regions
            .iter()
            .filter(|r| regions::is_built(r))
            .map(|r| (r, r.flattened()))
            .collect();
        let mut body_materials = std::collections::HashMap::new();
        body_materials.insert((None, 1.0_f32.to_bits()), mat::BODY);
        // Placeholders only depend on the component's own pads. Index once
        // instead of scanning the entire pad list for every component.
        let pads = self.options.placeholders.then(|| {
            let mut groups = vec![Vec::new(); board.components.len()];
            for pad in &board.pads {
                if let Some(group) = pad.component.and_then(|id| groups.get_mut(id)) {
                    group.push(pad);
                }
            }
            groups
        });
        for (id, comp) in board.components.iter().enumerate() {
            if comp.do_not_populate && !self.options.show_dnp {
                continue;
            }
            let levels = regions
                .iter()
                .find(|(_, flat)| flat.contains_point(comp.position))
                .map_or(self.board_levels, |(r, _)| {
                    levels::Levels::region(r, &self.board_levels)
                });
            let face = levels.seat(comp.side);
            let at = self.xy(comp.position);
            // A non-finite angle, scale or opacity would put NaN into the frames and the GLB
            // (S4-6): use the identity value instead.
            let mut frame = mul(
                &translate(at[0], at[1], face),
                &rotate_z(finite_or(comp.rotation, 0.0)),
            );
            if comp.side == Side::Bottom {
                // Flip about the footprint's own X axis (Y and Z change sign); see `Model3d`.
                frame = mul(&frame, &rotate_x(180.0));
            }
            let inverse = rigid_inverse(&frame);
            let origin = self.scene.origin;
            let local = move |q: Xy| {
                let l = math::apply(&inverse, [q[0], q[1], face]);
                [l[0], l[1]]
            };
            let mut models = Vec::new();
            let source = comp.models_of(self.scene.model_set);
            for (mi, m) in source.iter().enumerate() {
                if !m.visible {
                    continue;
                }
                let opacity = finite_or(m.opacity, 1.0).clamp(0.0, 1.0) as f32;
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
                            .map(|p| local(scene_xy(p, origin)))
                            .collect();
                        // Keep opacity even without an explicit colour, and
                        // multiply the source alpha as for loaded meshes.
                        let material = *body_materials
                            .entry((*color, opacity.to_bits()))
                            .or_insert_with(|| {
                                let mut body = color.map_or_else(
                                    || self.scene.materials[mat::BODY].clone(),
                                    |c| Material::srgb("body", c, 0.0, 0.6),
                                );
                                body.name = format!("body_{}", comp.designator);
                                body.color[3] *= opacity;
                                self.scene.materials.push(body);
                                self.scene.materials.len() - 1
                            });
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
                    let [rx, ry, rz] = m.rotation.map(|a| finite_or(a, 0.0));
                    let [sx, sy, sz] = m.scale.map(|k| finite_or(k, 1.0));
                    let r = mul(&rotate_z(rz), &mul(&rotate_y(ry), &rotate_x(rx)));
                    mul(&t, &mul(&r, &scale(sx, sy, sz)))
                };
                models.push(ModelNode {
                    model: mi,
                    transform,
                    generated,
                    opacity,
                });
            }
            // A part whose models are all hidden is meant to show nothing.
            let hidden = !source.is_empty() && models.is_empty();
            let placeholder = pads.as_ref().filter(|_| !hidden).and_then(|groups| {
                let pads = groups[id].iter().map(|p| {
                    let r = p.size.width.max(p.size.height) as f64 / 2e6;
                    (scene_xy(p.position, origin), r)
                });
                Self::placeholder(pads, comp.height, &local)
            });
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

    /// The box over `pads`, given by their centre in the scene and half their longer side.
    fn placeholder(
        pads: impl ExactSizeIterator<Item = (Xy, f64)>,
        height: Option<i64>,
        local: &impl Fn(Xy) -> Xy,
    ) -> Option<Mesh> {
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        if pads.len() == 0 {
            return None;
        }
        for ([x, y], r) in pads {
            for (dx, dy) in [(-r, -r), (r, -r), (r, r), (-r, r)] {
                let q = local([x + dx, y + dy]);
                for k in 0..2 {
                    lo[k] = lo[k].min(q[k]);
                    hi[k] = hi[k].max(q[k]);
                }
            }
        }
        // Shrink to roughly the body between the pads, keeping a sensible minimum.
        let size = [(hi[0] - lo[0]).max(0.4), (hi[1] - lo[1]).max(0.4)];
        let c = [f64::midpoint(lo[0], hi[0]), f64::midpoint(lo[1], hi[1])];
        let (w, d) = (size[0] * 0.8, size[1] * 0.8);
        // Files write 0 for "not set".
        let h = height
            .filter(|h| *h > 0)
            .map_or_else(|| (w.min(d) * 0.5).clamp(0.3, 3.0), |h| h as f64 / 1e6);
        let ring = rectangle(
            [c[0] - w / 2.0, c[1] - d / 2.0],
            [c[0] + w / 2.0, c[1] + d / 2.0],
        );
        let mut mesh = Mesh::new("placeholder", mat::BODY);
        mesh.prism(&[ring], 0.0, h);
        Some(mesh)
    }
}
