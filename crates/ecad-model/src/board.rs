//! The printed circuit board: outline, stack-up, components and every primitive.
//!
//! Primitives are stored flat in board coordinates. A primitive that belongs to a footprint
//! points at its [`Component`] through `component`, so renderers never need to apply footprint
//! transforms and tools can still group by component.

use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::geometry::{
    BBox, Color, Contour, Coord, PathSegment, Point, Point3, Polygon, Shape, Size, Stroke, Text,
};
use crate::layer::{Layer, LayerInfo, LayerSpan, Side, StackEntry};

/// Index into [`Board::nets`].
pub type NetId = usize;
/// Index into [`Board::components`].
pub type ComponentId = usize;

/// A routed area with its own ordered physical stack, such as a flexible tail.
/// Heights use the primary board's midplane as the datum, positive toward the top.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct StackRegion {
    /// Region name in the document.
    pub name: String,
    /// Name of the stack used in this area.
    pub stack_name: String,
    /// Whether this area bends.
    pub is_flex: bool,
    /// Boundary and optional routed holes in board coordinates.
    pub polygon: Polygon,
    /// Physical members of the regional stack, top to bottom.
    pub layers: Vec<StackEntry>,
    /// Source material names at the corresponding layer indices, empty if unspecified.
    pub materials: Vec<String>,
    /// Upper structural face, excluding surface coatings.
    pub top: Coord,
    /// Lower structural face, excluding surface coatings.
    pub bottom: Coord,
}

impl StackRegion {
    /// Whether this layer is present in the regional stack.
    pub fn contains_layer(&self, layer: Layer) -> bool {
        self.layers.iter().any(|row| row.layer == Some(layer))
    }

    /// Whether a board point lies in this region, excluding holes.
    pub fn contains_point(&self, point: Point) -> bool {
        let inside = |contour: &Contour| {
            let bounds = contour.bbox();
            if point.x < bounds.min.x
                || point.x > bounds.max.x
                || point.y < bounds.min.y
                || point.y > bounds.max.y
            {
                return false;
            }
            let points = contour.flatten(250.0);
            points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .fold(false, |hit, (a, b)| {
                    hit ^ ((a.y > point.y) != (b.y > point.y)
                        && ((point.x - a.x) as f64)
                            < (point.y - a.y) as f64 * (b.x - a.x) as f64 / (b.y - a.y) as f64)
                })
        };
        inside(&self.polygon.outline) && !self.polygon.holes.iter().any(inside)
    }
}

/// A whole board.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Board {
    /// Total finished thickness.
    pub thickness: Coord,
    /// Physical layers, top to bottom. May be empty when the source has no stack-up.
    pub stackup: Vec<StackEntry>,
    /// Areas using distinct physical stacks. Empty for a uniform board.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub stack_regions: Vec<StackRegion>,
    /// Layers used by the design, with their source names, in display order.
    pub layers: Vec<LayerInfo>,
    /// Number of copper layers.
    pub copper_layer_count: u8,
    /// Inner copper layers stored as negative planes. A through pad or via crosses
    /// these layers without an explicit annular land. Layer names alone carry no polarity.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub negative_planes: Vec<Layer>,
    /// Board outlines. Usually one; panels and multi-board files have several.
    pub outlines: Vec<Contour>,
    /// Internal cut-outs through the board.
    pub cutouts: Vec<Contour>,
    /// Nets; primitives refer to them by index.
    pub nets: Vec<Net>,
    /// Placed components.
    pub components: Vec<Component>,
    /// Pads, including those of footprints.
    pub pads: Vec<Pad>,
    /// Copper tracks and arcs.
    pub tracks: Vec<Track>,
    /// Vias.
    pub vias: Vec<Via>,
    /// Copper pours and filled regions.
    pub zones: Vec<Zone>,
    /// Lines, arcs, circles, rectangles and polygons on any layer.
    pub graphics: Vec<Graphic>,
    /// Text on any layer.
    pub texts: Vec<BoardText>,
    /// Holes that are not part of a pad or via.
    pub holes: Vec<Hole>,
    /// Solder mask color, when the source sets one.
    pub mask_color: Option<Color>,
    /// Silkscreen color, when the source sets one.
    pub silkscreen_color: Option<Color>,
    /// Surface finish name, such as `ENIG`.
    pub finish: Option<String>,
}

impl Board {
    /// Finds a net by name.
    pub fn net_by_name(&self, name: &str) -> Option<NetId> {
        self.nets.iter().position(|n| n.name == name)
    }

    /// Returns the id of the net called `name`, adding it when missing.
    pub fn intern_net(&mut self, name: &str) -> NetId {
        if let Some(id) = self.net_by_name(name) {
            return id;
        }
        self.nets.push(Net {
            name: name.to_owned(),
            class: None,
        });
        self.nets.len() - 1
    }

    /// Bounding box of the board outlines, or of every primitive when there is no outline.
    pub fn bbox(&self) -> BBox {
        let mut b = BBox::EMPTY;
        for o in &self.outlines {
            b.union(&o.bbox());
        }
        if !b.is_empty() {
            return b;
        }
        for p in &self.pads {
            b.include_circle(p.position, p.size.width.max(p.size.height) / 2);
        }
        for t in &self.tracks {
            b.union(&t.shape.bbox());
        }
        for v in &self.vias {
            b.include_circle(v.position, v.diameter / 2);
        }
        for g in &self.graphics {
            b.union(&g.shape.bbox());
        }
        for z in &self.zones {
            b.union(&z.outline.bbox());
        }
        b
    }

    /// The copper layers in stack order, top first.
    pub fn copper_layers(&self) -> Vec<Layer> {
        let n = self.copper_layer_count.max(1);
        let mut out = vec![Layer::TOP_COPPER];
        for i in 1..n.saturating_sub(1) {
            out.push(Layer::Copper(i));
        }
        if n > 1 {
            out.push(Layer::BOTTOM_COPPER);
        }
        out
    }
}

/// An electrical net.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Net {
    /// Net name.
    pub name: String,
    /// Net class, when known.
    pub class: Option<String>,
}

/// A placed component (footprint instance).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Component {
    /// Reference designator, such as `U1`.
    pub designator: String,
    /// Value or comment, such as `10k`.
    pub value: String,
    /// Footprint (pattern) name.
    pub footprint: String,
    /// Library the footprint came from, when known.
    pub library: Option<String>,
    /// Placement origin.
    pub position: Point,
    /// Rotation, degrees counter-clockwise as seen from the top.
    pub rotation: f64,
    /// Mounting side.
    pub side: Side,
    /// Free-form properties (manufacturer, part number, …).
    pub properties: BTreeMap<String, String>,
    /// 3D models attached to the footprint.
    pub models: Vec<Model3d>,
    /// Height of the component body, when the source states one. Used for a placeholder box.
    pub height: Option<Coord>,
    /// Excluded from the bill of materials.
    pub exclude_from_bom: bool,
    /// Not populated on the board (do not place).
    pub do_not_populate: bool,
    /// Stable identifier from the source file, if any.
    pub uid: Option<String>,
}

/// Where 3D model data comes from.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum ModelSource {
    /// A path as written in the source, with variables such as `${KICAD9_3DMODEL_DIR}` left in.
    Path {
        /// The path.
        path: String,
    },
    /// Model bytes embedded in the design file.
    Embedded {
        /// Name of the embedded model.
        name: String,
        /// File bytes (STEP text, possibly compressed by the source; see `format`).
        #[cfg_attr(feature = "serde", serde(skip))]
        data: Vec<u8>,
    },
    /// A model generated from parameters, such as an extruded Altium body.
    Extruded {
        /// Footprint of the body, in board coordinates. Heights grow away from the board on
        /// the component's side.
        outline: Contour,
        /// Height above the board where the body starts.
        standoff: Coord,
        /// Height above the board where the body ends.
        height: Coord,
        /// Body color.
        color: Option<Color>,
    },
}

/// File format of a 3D model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ModelFormat {
    /// ISO 10303 STEP.
    Step,
    /// VRML 2.
    Wrl,
    /// glTF or GLB.
    Gltf,
    /// STL.
    Stl,
    /// Wavefront OBJ.
    Obj,
    /// Parametric body, see [`ModelSource::Extruded`].
    Extruded,
    /// Unrecognised.
    Unknown,
}

impl ModelFormat {
    /// Guesses the format from a file name.
    pub fn from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        match ext {
            "step" | "stp" | "stpz" => ModelFormat::Step,
            "wrl" | "vrml" => ModelFormat::Wrl,
            "gltf" | "glb" => ModelFormat::Gltf,
            "stl" => ModelFormat::Stl,
            "obj" => ModelFormat::Obj,
            _ => ModelFormat::Unknown,
        }
    }
}

/// A 3D model placed with a component.
///
/// The model is placed in the component frame: origin at the component position on the surface
/// of its side, X and Y turned by the component rotation, Z pointing away from the board. A
/// bottom-side component's frame is the top-side frame turned 180 degrees about its own Y axis,
/// so X and Z flip. Model units are millimetres before `scale`; the model's own transform is
/// `translate(offset) * rotate_z * rotate_y * rotate_x * scale`, all angles counter-clockwise.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Model3d {
    /// Model data.
    pub source: ModelSource,
    /// File format.
    pub format: ModelFormat,
    /// Offset from the component origin, in the component's frame.
    pub offset: Point3,
    /// Rotation about X, Y and Z in degrees, applied in that order, in the component's frame.
    pub rotation: [f64; 3],
    /// Scale along X, Y and Z.
    pub scale: [f64; 3],
    /// Opacity in `[0, 1]`.
    pub opacity: f64,
    /// Whether the model is shown.
    pub visible: bool,
}

impl Model3d {
    /// A model from a path with an identity transform.
    pub fn from_path(path: &str) -> Self {
        Self {
            source: ModelSource::Path {
                path: path.to_owned(),
            },
            format: ModelFormat::from_path(path),
            offset: Point3::default(),
            rotation: [0.0; 3],
            scale: [1.0; 3],
            opacity: 1.0,
            visible: true,
        }
    }
}

/// Copper shape of a pad.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum PadShape {
    /// Circle of diameter `size.width`.
    #[default]
    Circle,
    /// Rectangle.
    Rect,
    /// Stadium (obround).
    Oval,
    /// Rectangle with rounded corners.
    RoundRect {
        /// Corner radius.
        corner_radius: Coord,
    },
    /// Rectangle with chamfered corners.
    Chamfered {
        /// Chamfer leg length.
        chamfer: Coord,
        /// Which corners: top-left, top-right, bottom-left, bottom-right.
        corners: [bool; 4],
    },
    /// Altium octagon with corners cut by one quarter of the shorter side.
    Octagon,
    /// Trapezoid; `delta` is the difference between the two parallel sides.
    Trapezoid {
        /// Width difference along X and Y.
        delta: Size,
    },
    /// Free-form copper, in the pad's own frame (origin at the pad center, unrotated).
    Custom {
        /// Copper polygons.
        polygons: Vec<Polygon>,
    },
}

/// Copper geometry of a pad on one layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PadCopper {
    /// Shape.
    pub shape: PadShape,
    /// Size before rotation.
    pub size: Size,
    /// Offset of the copper from the pad origin, in the pad frame.
    pub offset: Point,
}

impl PadCopper {
    /// The copper as polygons in the pad's own frame (origin at the pad center, unrotated),
    /// with `offset` applied.
    pub fn polygons(&self) -> Vec<Polygon> {
        self.polygons_with_margin(0)
    }

    /// Local polygons for a copper, mask or stencil face. Margins grow the standard
    /// pad shapes along their normals. Free-form outlines retain their authored shape.
    fn polygons_with_margin(&self, margin: Coord) -> Vec<Polygon> {
        let o = self.offset;
        let expand = |v: Coord| v.saturating_add(margin.saturating_mul(2));
        let (w, h) = (expand(self.size.width), expand(self.size.height));
        if (w <= 0 || h <= 0) && !matches!(self.shape, PadShape::Custom { .. }) {
            return Vec::new();
        }
        let min = Point::new(-w / 2 + o.x, -h / 2 + o.y);
        let max = Point::new(w / 2 + o.x, h / 2 + o.y);
        let contour = match &self.shape {
            PadShape::Circle => Contour::circle(o, w.max(h) / 2),
            PadShape::Rect => Contour::rect(min, max),
            PadShape::Oval => Contour::rounded_rect(min, max, w.min(h) / 2),
            PadShape::RoundRect { corner_radius } => {
                Contour::rounded_rect(min, max, corner_radius.saturating_add(margin))
            }
            PadShape::Chamfered { chamfer, corners } => {
                let k = *chamfer;
                let [tl, tr, bl, br] = *corners;
                let mut pts = Vec::new();
                let mut corner = |p: Point, cut: bool, a: Point, b: Point| {
                    if cut {
                        pts.push(a);
                        pts.push(b);
                    } else {
                        pts.push(p);
                    }
                };
                corner(
                    min,
                    bl,
                    Point::new(min.x, min.y + k),
                    Point::new(min.x + k, min.y),
                );
                corner(
                    Point::new(max.x, min.y),
                    br,
                    Point::new(max.x - k, min.y),
                    Point::new(max.x, min.y + k),
                );
                corner(
                    max,
                    tr,
                    Point::new(max.x, max.y - k),
                    Point::new(max.x - k, max.y),
                );
                corner(
                    Point::new(min.x, max.y),
                    tl,
                    Point::new(min.x + k, max.y),
                    Point::new(min.x, max.y - k),
                );
                Contour::from_points(&pts)
            }
            PadShape::Octagon => {
                // Offset each 45-degree edge by the same normal distance as the sides.
                let cut = self.size.width.min(self.size.height) as f64 / 4.0
                    + margin as f64 * (2.0 - std::f64::consts::SQRT_2);
                let k = (cut.round() as Coord).clamp(0, w.min(h) / 2);
                Contour::from_points(&[
                    Point::new(min.x + k, min.y),
                    Point::new(max.x - k, min.y),
                    Point::new(max.x, min.y + k),
                    Point::new(max.x, max.y - k),
                    Point::new(max.x - k, max.y),
                    Point::new(min.x + k, max.y),
                    Point::new(min.x, max.y - k),
                    Point::new(min.x, min.y + k),
                ])
            }
            PadShape::Trapezoid { delta } => {
                let (dx, dy) = (delta.width / 2, delta.height / 2);
                Contour::from_points(&[
                    Point::new(min.x - dy, min.y + dx),
                    Point::new(max.x + dy, min.y - dx),
                    Point::new(max.x - dy, max.y + dx),
                    Point::new(min.x + dy, max.y - dx),
                ])
            }
            PadShape::Custom { polygons } => {
                let mut placed = polygons.clone();
                if o != Point::ZERO {
                    for poly in &mut placed {
                        poly.outline.translate(o);
                        for hole in &mut poly.holes {
                            hole.translate(o);
                        }
                    }
                }
                return placed;
            }
        };
        vec![Polygon::simple(contour)]
    }
}

impl Drill {
    /// The hole outline in board coordinates, for a hole whose parent (pad or hole) sits at
    /// `position` rotated by `rotation` degrees.
    pub fn contour(&self, position: Point, rotation: f64) -> Contour {
        let center = position + self.offset.rotated(Point::ZERO, rotation);
        let r = self.diameter / 2;
        match self.slot_length {
            Some(len) if len > self.diameter => {
                let half = (len - self.diameter) / 2;
                let angle = rotation + self.slot_rotation;
                let a = Point::new(center.x - half, center.y).rotated(center, angle);
                let b = Point::new(center.x + half, center.y).rotated(center, angle);
                let n = Point::new(0, r).rotated(Point::ZERO, angle);
                Contour {
                    start: a - n,
                    segments: vec![
                        PathSegment::Line { to: b - n },
                        PathSegment::Arc {
                            center: b,
                            to: b + n,
                            sweep: 180.0,
                        },
                        PathSegment::Line { to: a + n },
                        PathSegment::Arc {
                            center: a,
                            to: a - n,
                            sweep: 180.0,
                        },
                    ],
                }
            }
            _ => Contour::circle(center, r),
        }
    }
}

/// What kind of pad this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PadKind {
    /// Surface mount, copper on one side only.
    #[default]
    Smd,
    /// Plated through-hole.
    ThroughHole,
    /// Non-plated hole with no copper.
    NonPlated,
    /// Edge connector or other copper-only contact without paste.
    Connector,
}

/// A drilled or milled hole.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Drill {
    /// Hole diameter (the slot width for slots).
    pub diameter: Coord,
    /// Slot length end to end; `None` for a round hole.
    pub slot_length: Option<Coord>,
    /// Slot direction relative to the pad, degrees.
    pub slot_rotation: f64,
    /// Hole offset from the pad origin, in the pad frame.
    pub offset: Point,
    /// Whether the hole wall is plated.
    pub plated: bool,
}

/// A pad.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Pad {
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Pad number or name, such as `1` or `A3`.
    pub number: String,
    /// Kind of pad.
    pub kind: PadKind,
    /// Pad origin in board coordinates.
    pub position: Point,
    /// Rotation in degrees counter-clockwise, board frame.
    pub rotation: f64,
    /// Shape on the outer layers (and inner layers unless overridden).
    pub shape: PadShape,
    /// Size before rotation.
    pub size: Size,
    /// Different copper on specific layers (Altium top-middle-bottom or full stacks).
    pub layer_overrides: Vec<(Layer, PadCopper)>,
    /// Copper layers the pad spans. SMD pads span one layer.
    pub copper: LayerSpan,
    /// Solder mask openings on each side.
    pub mask: [bool; 2],
    /// Solder paste on each side.
    pub paste: [bool; 2],
    /// Solder mask expansion, when the pad overrides the board rule.
    pub mask_margin: Option<Coord>,
    /// Paste expansion (usually negative), when the pad overrides the board rule.
    pub paste_margin: Option<Coord>,
    /// The hole, for through-hole pads.
    pub drill: Option<Drill>,
    /// Net.
    pub net: Option<NetId>,
}

impl Pad {
    /// Copper geometry on `layer`, or `None` when the pad has no copper there.
    pub fn copper_on(&self, layer: Layer) -> Option<PadCopper> {
        if !self.copper.contains(layer) || self.kind == PadKind::NonPlated {
            return None;
        }
        if let Some((_, c)) = self.layer_overrides.iter().find(|(l, _)| *l == layer) {
            return Some(c.clone());
        }
        Some(PadCopper {
            shape: self.shape.clone(),
            size: self.size,
            offset: Point::ZERO,
        })
    }

    /// Shape for the solder mask and stencil on this side, including layer overrides.
    /// A stencil-only pad can have geometry even when there is no copper on that side.
    pub fn surface_geometry(&self, side: Side) -> PadCopper {
        let layer = match side {
            Side::Top => Layer::TOP_COPPER,
            Side::Bottom => Layer::BOTTOM_COPPER,
        };
        self.copper_on(layer).unwrap_or_else(|| PadCopper {
            shape: self.shape.clone(),
            size: self.size,
            offset: Point::ZERO,
        })
    }

    /// Place local pad contours once, using the pad's board angle. The layer offset
    /// rotates with the pad. Both faces already use board coordinates, including on
    /// mirrored footprints, so the bottom face needs no further reflection.
    pub fn placed_polygons(&self, copper: &PadCopper, margin: Coord) -> Vec<Polygon> {
        let mut polygons = copper.polygons_with_margin(margin);
        let (sin, cos) = self.rotation.to_radians().sin_cos();
        let place = |p: &mut Point| {
            let (x, y) = (p.x as f64, p.y as f64);
            *p = self.position + Point::from_f64(x * cos - y * sin, x * sin + y * cos);
        };
        for poly in &mut polygons {
            for contour in std::iter::once(&mut poly.outline).chain(&mut poly.holes) {
                place(&mut contour.start);
                for segment in &mut contour.segments {
                    match segment {
                        PathSegment::Line { to } => place(to),
                        PathSegment::Arc { center, to, .. } => {
                            place(center);
                            place(to);
                        }
                    }
                }
            }
        }
        polygons
    }

    /// Whether the mask is open on `side`.
    pub fn mask_open(&self, side: Side) -> bool {
        self.mask[side as usize]
    }

    /// Whether paste is applied on `side`.
    pub fn has_paste(&self, side: Side) -> bool {
        self.paste[side as usize]
    }
}

/// A copper track segment or arc.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Track {
    /// Copper layer.
    pub layer: Layer,
    /// Width.
    pub width: Coord,
    /// [`Shape::Line`] or [`Shape::Arc`].
    pub shape: Shape,
    /// Net.
    pub net: Option<NetId>,
    /// Owning component, for tracks drawn inside a footprint.
    pub component: Option<ComponentId>,
}

/// A via.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Via {
    /// Center.
    pub position: Point,
    /// Copper diameter.
    pub diameter: Coord,
    /// Drill diameter.
    pub drill: Coord,
    /// Copper layers joined.
    pub span: LayerSpan,
    /// Net.
    pub net: Option<NetId>,
    /// Solder mask covers the via on [top, bottom].
    pub tented: [bool; 2],
}

/// A copper pour or filled region.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Zone {
    /// Layer the fill is on. Copper for pours; may be any layer for plain filled regions.
    pub layer: Layer,
    /// Net.
    pub net: Option<NetId>,
    /// The drawn boundary of the pour.
    pub outline: Contour,
    /// The computed fill, ready to draw. Empty when the source stored no fill.
    pub fill: Vec<Polygon>,
    /// Priority, higher pours over lower.
    pub priority: i32,
    /// A rule area or keep-out rather than copper.
    pub keepout: bool,
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Name in the source, if any.
    pub name: Option<String>,
}

/// A drawn shape on a layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Graphic {
    /// Layer.
    pub layer: Layer,
    /// Geometry.
    pub shape: Shape,
    /// Outline stroke.
    pub stroke: Stroke,
    /// Whether the closed shape is filled.
    pub filled: bool,
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Net, for copper graphics.
    pub net: Option<NetId>,
    /// Gerber clear polarity: the shape erases what was drawn before it on the same layer.
    pub clear: bool,
}

/// What a text on the board represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum TextRole {
    /// Free text.
    #[default]
    Plain,
    /// The component designator.
    Designator,
    /// The component value or comment.
    Value,
}

/// Fixed backdrop of a framed board inscription, in local, pre-rotation coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TextFrame {
    /// Size of the rectangle, including the clear border.
    pub size: Size,
    /// Inset from the rectangle when aligned to an edge.
    pub border: Coord,
    /// Alignment of the inscription inside its rectangle.
    pub horizontal: crate::geometry::HAlign,
    /// Vertical alignment inside the rectangle.
    pub vertical: crate::geometry::VAlign,
}

/// Text on a board layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct BoardText {
    /// Layer.
    pub layer: Layer,
    /// The text and its placement.
    pub text: Text,
    /// What it shows.
    pub role: TextRole,
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Knockout (inverted) text, drawn as a filled box with the glyphs removed.
    pub knockout: bool,
    /// Fixed-size knockout rectangle, when specified by the author.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<TextFrame>,
}

/// A hole that is not part of a pad or via, such as a mounting hole drawn as a hole.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Hole {
    /// Center.
    pub position: Point,
    /// Hole geometry.
    pub drill: Drill,
    /// Rotation of a slot, degrees.
    pub rotation: f64,
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;

    #[test]
    fn plane_identity_roundtrips_and_missing_planes_default_to_signal_copper() {
        let mut board = Board {
            copper_layer_count: 4,
            ..Board::default()
        };
        let previous = serde_json::to_value(&board).unwrap();
        assert!(previous.get("negative_planes").is_none());
        assert_eq!(serde_json::from_value::<Board>(previous).unwrap(), board);
        board.negative_planes.push(Layer::Copper(2));
        let stored = serde_json::to_value(&board).unwrap();
        assert_eq!(serde_json::from_value::<Board>(stored).unwrap(), board);
    }
}
