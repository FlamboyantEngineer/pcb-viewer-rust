//! The printed circuit board: outline, stack-up, components and every primitive.
//!
//! Primitives are stored flat in board coordinates. A primitive that belongs to a footprint
//! points at its [`Component`] through `component`, so renderers never need to apply footprint
//! transforms and tools can still group by component.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use crate::geometry::{
    BBox, Color, Contour, Coord, FontFamily, HAlign, PathSegment, Point, Point3, Polygon, Shape,
    Size, Stroke, Text, VAlign, finite_angle, inset_points, normalize_degrees, signed_area, span,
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

    /// Whether a board point lies in this region, excluding holes. This flattens the polygon
    /// on every call; to test many points, flatten once with [`StackRegion::flattened`].
    pub fn contains_point(&self, point: Point) -> bool {
        self.flattened().contains_point(point)
    }

    /// The region's polygon flattened once, for repeated point tests.
    pub fn flattened(&self) -> FlatRegion {
        FlatRegion::new(&self.polygon, 250.0)
    }
}

/// A polygon flattened to vertex rings for repeated point tests.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlatRegion {
    outline: (Vec<Point>, BBox),
    holes: Vec<(Vec<Point>, BBox)>,
}

impl FlatRegion {
    pub(crate) fn new(polygon: &Polygon, tolerance: f64) -> Self {
        let ring = |c: &Contour| {
            let points = c.flatten(tolerance);
            let bbox = points.iter().copied().collect();
            (points, bbox)
        };
        Self {
            outline: ring(&polygon.outline),
            holes: polygon.holes.iter().map(ring).collect(),
        }
    }

    /// The outline followed by any hole boundaries.
    pub(crate) fn rings(&self) -> impl Iterator<Item = &[Point]> {
        std::iter::once(&self.outline)
            .chain(&self.holes)
            .map(|(ring, _)| ring.as_slice())
    }

    /// Whether a board point lies inside the outline and outside every hole.
    pub fn contains_point(&self, point: Point) -> bool {
        let inside = |(points, bounds): &(Vec<Point>, BBox)| {
            if !bounds.contains(point) {
                return false;
            }
            points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .fold(false, |hit, (a, b)| {
                    hit ^ ((a.y > point.y) != (b.y > point.y)
                        && span(a.x, point.x)
                            < span(a.y, point.y) * span(a.x, b.x) / span(a.y, b.y))
                })
        };
        inside(&self.outline) && !self.holes.iter().any(inside)
    }
}

/// A whole board.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Board {
    /// Total finished thickness: the sum of every stack-up layer that has a thickness, outer
    /// copper and both solder masks included (copper, dielectric, adhesive, stiffener, solder
    /// mask; silkscreen and paste count nothing). KiCad stores this sum as `(general
    /// (thickness))`; the Altium reader adds up its main layer stack the same way. Without a
    /// stack-up the source's value or [`crate::layer::DEFAULT_BOARD_THICKNESS`].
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
    /// Layers that take each other's place when a part changes sides, beside those that are a pair by themselves
    /// ([`Layer::flipped`]), such as the mechanical layers that Altium Designer pairs. A layer is in one pair at most.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub layer_pairs: Vec<[Layer; 2]>,
    /// Number of copper layers.
    pub copper_layer_count: u8,
    /// Copper layers stored as negative planes. Layer names alone carry no polarity.
    ///
    /// On a layer listed here, tracks, arcs, fills and graphics stored on that layer are
    /// REMOVED copper. The copper of the layer is the union of the zone outlines on it (the
    /// board area when there is none), minus those items, minus antipads around through pads
    /// and vias that are on another net. A through pad or via crosses the layer without an
    /// explicit annular land. Readers store the items as they read them and only list the
    /// layer; consumers (2D drawing, 3D scene) implement the rule.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub negative_planes: Vec<Layer>,
    /// Clearance of the antipads on the [negative planes](Board::negative_planes), from the edge
    /// of the hole to the plane, when the source sets one. The model has one value for the whole
    /// board, not one per net or hole.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub plane_clearance: Option<Coord>,
    /// Board outlines. Usually one; panels and multi-board files have several. An outline may
    /// lie inside a cut-out (a board island in a panel frame, nesting depth 2, 4, …): it is
    /// solid board again. Use [`crate::outline::board_regions`] to pair every outline with the
    /// cut-outs that lie directly inside it.
    pub outlines: Vec<Contour>,
    /// Internal cut-outs through the board (odd nesting depth).
    pub cutouts: Vec<Contour>,
    /// Nets; primitives refer to them by index.
    pub nets: Vec<Net>,
    /// Placed components. JSON uses a versioned table for repeated embedded
    /// models, and the original array for boards with no shared payloads.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::components"))]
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
    /// Pins of parts that the source has no pads for, from the netlist of a fabrication data set. Vias are not listed.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub test_points: Vec<TestPoint>,
    /// Solder mask color, when the source sets one.
    pub mask_color: Option<Color>,
    /// Silkscreen color, when the source sets one.
    pub silkscreen_color: Option<Color>,
    /// Surface finish name, such as `ENIG`.
    pub finish: Option<String>,
    /// The finish on the copper of the top and the bottom side, where the source describes it as a layer. Its name is
    /// that of [`Board::finish`] when both sides have the same.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::stackup::no_finish")
    )]
    pub finish_layers: [Option<crate::stackup::SurfaceFinish>; 2],
    /// What the source says about how the board is built beside its layers.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "crate::stackup::BuildOptions::is_unset"
        )
    )]
    pub build: crate::stackup::BuildOptions,
    /// The spans that the source allows vias to have, such as those of a layer stack. Empty when it lists none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub via_spans: Vec<crate::stackup::ViaSpan>,
    /// Edges with copper plated on them. Only what the source says is plated: copper that is
    /// drawn up to an edge plates nothing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub plated_edges: Vec<PlatedEdge>,
    /// Thickness of plated copper and the material in filled holes, where the source has them.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Plating::is_unknown")
    )]
    pub plating: Plating,
    /// Differential pairs: explicit in the source (Altium) or inferred from net names (KiCad).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub diff_pairs: Vec<DiffPair>,
    /// Length, matched-length and skew rules from the source.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub length_rules: Vec<LengthRule>,
    /// Signals that run from pin to pin across nets through series parts (Altium xSignals).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub xsignals: Vec<XSignal>,
    /// Pads that a part joins by a wire or inside its body.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub jumpers: Vec<Jumper>,
    /// How the source tool shows the connections of nets, see [`crate::ratsnest`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "NetDisplay::is_plain")
    )]
    pub net_display: NetDisplay,
    /// Routed lengths and delays, from [`crate::length::compute`]. Empty until a program that needs them calls
    /// [`Board::update_lengths`], which it does again after changing the board or a pad's [`Pad::die`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "crate::length::Lengths::is_empty")
    )]
    pub lengths: crate::length::Lengths,
    /// What the source says about lands and holes beside their geometry. Empty where the reader has none.
    #[cfg_attr(
        feature = "serde",
        serde(
            default,
            skip_serializing_if = "crate::fabrication::FabricationData::is_empty"
        )
    )]
    pub fabrication: crate::fabrication::FabricationData,
}

/// A contour of the board that an edge belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(tag = "kind", content = "index", rename_all = "snake_case")
)]
pub enum EdgeContour {
    /// By index in [`Board::outlines`].
    Outline(usize),
    /// By index in [`Board::cutouts`].
    Cutout(usize),
}

/// Copper plated on the routed edge of the board, over a contour or a part of it.
///
/// The contour is the finished edge, as the diameter of a [`Drill`] is the finished hole: the
/// copper lies inside the outline and takes the place of laminate and foil there.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PlatedEdge {
    /// The contour.
    pub contour: EdgeContour,
    /// The plated part, from the first point to the second in the direction the contour is
    /// drawn. Both lie on the contour. `None` for the whole contour.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub part: Option<[Point; 2]>,
    /// Net, when the source gives one. It is not derived from the copper that meets the edge.
    pub net: Option<NetId>,
    /// The copper layers between which the edge is plated.
    pub span: LayerSpan,
    /// Thickness of the copper. `None` leaves it to [`Plating::edge`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub thickness: Option<Coord>,
}

/// What a filled hole is filled with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum HoleFill {
    /// Resin or another insulator.
    Insulating,
    /// Conductive paste or plated copper.
    Conductive,
}

/// Fabrication data of plated copper that holds for the whole board. `None` is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Plating {
    /// Thickness of the copper on the walls of plated holes.
    pub hole_wall: Option<Coord>,
    /// Thickness of the copper that closes a capped hole at each end. It lies inside the hole, flush with the outer
    /// copper.
    pub cap: Option<Coord>,
    /// Thickness of the copper on plated edges that give none of their own.
    pub edge: Option<Coord>,
    /// The material in filled and plugged holes.
    pub fill: Option<HoleFill>,
}

impl Plating {
    /// Whether the source gives none of it.
    pub fn is_unknown(&self) -> bool {
        *self == Self::default()
    }
}

/// A pin that the source knows only as a place to test, without the pad: a record of an IPC-D-356 netlist.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TestPoint {
    /// Designator of the part.
    pub designator: String,
    /// Number of the pin.
    pub pin: String,
    /// Net.
    pub net: Option<NetId>,
    /// Where it is.
    pub position: Point,
    /// The side it can be reached from; `None` for both.
    pub side: Option<Side>,
}

/// A differential pair.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct DiffPair {
    /// Pair name (`USB_D`).
    pub name: String,
    /// Positive net.
    pub positive: NetId,
    /// Negative net.
    pub negative: NetId,
    /// Classes the pair belongs to (Altium differential pair classes).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub classes: Vec<String>,
    /// [`ValueSource::File`] when the source defines the pair, [`ValueSource::Inferred`] when it
    /// was found from net names.
    pub source: ValueSource,
}

/// What a [`LengthRule`] limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LengthRuleKind {
    /// Each net or signal's length lies within `min..=max` (Altium `Length`, KiCad
    /// `constraint length`).
    #[default]
    Length,
    /// All matched nets or signals lie within `tolerance` of the longest one (Altium
    /// `MatchedLengths`).
    Matched,
    /// The two nets of a differential pair differ by at most `tolerance` (KiCad `constraint
    /// skew`, Altium diff-pair matching).
    Skew,
    /// Propagation delay limits, picoseconds in `min_delay_ps`/`max_delay_ps` (KiCad
    /// time-domain `length` constraints).
    Delay,
}

/// A length constraint as the source defines it.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct LengthRule {
    /// Rule name.
    pub name: String,
    /// What it limits.
    pub kind: LengthRuleKind,
    /// The source's scope expression verbatim (Altium `SCOPE1EXPRESSION`, KiCad `condition`).
    pub scope: String,
    /// Nets the scope resolves to, when the reader could resolve it (`InNet`, `InNetClass`,
    /// `InDifferentialPair`, `A.NetName == …`, `A.NetClass == …`). Empty when it could not:
    /// read `scope`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub nets: Vec<NetId>,
    /// xSignals the scope resolves to (Altium `InxSignal`, `InxSignalClass`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub xsignals: Vec<String>,
    /// Minimum length.
    pub min: Option<Coord>,
    /// Preferred length.
    pub target: Option<Coord>,
    /// Maximum length.
    pub max: Option<Coord>,
    /// Allowed difference for [`LengthRuleKind::Matched`] and [`LengthRuleKind::Skew`].
    pub tolerance: Option<Coord>,
    /// The rule compares only the two nets of each differential pair, not all of its nets (KiCad
    /// `within_diff_pairs`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "std::ops::Not::not")
    )]
    pub within_pairs: bool,
    /// Delay limits for [`LengthRuleKind::Delay`], picoseconds.
    pub min_delay_ps: Option<f64>,
    /// Maximum delay, picoseconds.
    pub max_delay_ps: Option<f64>,
    /// Whether the rule is enabled.
    pub enabled: bool,
    /// Priority as the source gives it (Altium: 1 is highest).
    pub priority: Option<i64>,
}

/// Pads that hang together without copper on the board, such as those of a wire jumper. Only pads
/// on one net count as joined.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Jumper {
    /// The pads, by index into [`Board::pads`].
    pub pads: Vec<usize>,
    /// Whether the source tool shows the wire, as a curved line (Altium Designer does).
    #[cfg_attr(feature = "serde", serde(default))]
    pub drawn: bool,
}

/// What a person chose in the source tool about the lines of the ratsnest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct NetDisplay {
    /// Lines of nets with a colour of their own.
    pub colors: BTreeMap<NetId, Color>,
    /// Nets whose missing connections are not shown.
    pub hidden: BTreeSet<NetId>,
    /// The whole ratsnest is switched off.
    pub all_hidden: bool,
}

impl NetDisplay {
    /// Whether nothing was chosen.
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// A pin of a placed component, by designator and pad number.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PinRef {
    /// Component designator (`U3`).
    pub designator: String,
    /// Pad number (`5`).
    pub pad: String,
}

/// A signal from one pin to another that may cross series parts (Altium xSignal).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct XSignal {
    /// Name (`USB_D_R_P-USB_D_P_PP1`).
    pub name: String,
    /// Pins as the source lists them; the first and last are the signal's ends.
    pub pins: Vec<PinRef>,
    /// xSignal classes it belongs to.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub classes: Vec<String>,
}

impl Board {
    /// Finds a net by name. This is a linear scan; readers that look up many names use a
    /// [`NetInterner`]. An empty name is "no net" and gives `None`.
    pub fn net_by_name(&self, name: &str) -> Option<NetId> {
        if name.is_empty() {
            return None;
        }
        self.nets.iter().position(|n| n.name == name)
    }

    /// Returns the id of the net called `name`, adding it when missing. This is a linear scan
    /// per call; readers that intern many names use a [`NetInterner`].
    ///
    /// An empty name is "no net": nothing is stored and the answer is [`NetId::MAX`], for which
    /// `nets.get(id)` is always `None`. Where a name may be empty, use [`NetInterner::intern`],
    /// which answers `None`, and leave the item's `net` at `None`.
    pub fn intern_net(&mut self, name: &str) -> NetId {
        if name.is_empty() {
            return NetId::MAX;
        }
        if let Some(id) = self.net_by_name(name) {
            return id;
        }
        self.nets.push(Net::new(name));
        self.nets.len() - 1
    }

    /// Bounding box of the board outlines, or, when there is no outline, of every primitive
    /// (pads, tracks, vias, graphics, zones, texts, holes and cut-outs). Empty only for a board
    /// without any geometry. An outline without segments does not count. Pads count with their
    /// placed copper on every layer (custom outlines, layer overrides and offsets included),
    /// zones with their outline and fill, strokes with half their width, and visible texts with
    /// an estimated box ([`text_bbox`]) and the plate of a framed knockout; hidden texts are not
    /// drawn and do not count.
    pub fn bbox(&self) -> BBox {
        let mut b = BBox::EMPTY;
        for o in self.outlines.iter().filter(|o| !o.is_empty()) {
            b.union(&o.bbox());
        }
        if !b.is_empty() {
            return b;
        }
        for c in self.cutouts.iter().filter(|c| !c.is_empty()) {
            b.union(&c.bbox());
        }
        for t in self.texts.iter().filter(|t| t.text.visible) {
            b.union(&t.estimated_bbox());
        }
        for h in &self.holes {
            h.drill.include_bounds(&mut b, h.position, 0.0);
        }
        for p in &self.pads {
            if let Some(drill) = p.drill {
                drill.include_bounds(&mut b, p.position, p.rotation);
            }
            b.union(&p.copper_bbox());
        }
        for t in &self.tracks {
            t.include_bounds(&mut b);
        }
        for v in &self.vias {
            v.include_bounds(&mut b);
        }
        for g in &self.graphics {
            g.include_bounds(&mut b);
        }
        for z in &self.zones {
            z.include_bounds(&mut b);
        }
        b
    }

    // Tracks and graphics on negative planes remove copper.
    pub(crate) fn draws_copper(&self, layer: Layer) -> bool {
        layer.is_copper() && !self.negative_planes.contains(&layer)
    }

    /// The box around the pads, tracks, vias, copper graphics and zones of the selected parts or nets.
    /// A part counts with its position too, so that one without pads is found. Empty when the board has none of them.
    pub fn bbox_of(&self, parts: &BTreeSet<ComponentId>, nets: &BTreeSet<NetId>) -> BBox {
        let mut b = BBox::EMPTY;
        let selected = |part: Option<ComponentId>, net: Option<NetId>| {
            net.is_some_and(|n| nets.contains(&n))
                || part.is_some_and(|c| c < self.components.len() && parts.contains(&c))
        };
        for part in parts.iter().filter_map(|&i| self.components.get(i)) {
            b.include(part.position);
        }
        for p in &self.pads {
            if p.copper.is_some() && selected(p.component, p.net) {
                b.union(&p.copper_bbox());
            }
        }
        for t in &self.tracks {
            if selected(t.component, t.net) && self.draws_copper(t.layer) {
                t.include_bounds(&mut b);
            }
        }
        for v in &self.vias {
            if selected(v.component, v.net) {
                v.include_bounds(&mut b);
            }
        }
        for g in &self.graphics {
            if selected(g.component, g.net) && g.adds_copper(self) {
                g.include_bounds(&mut b);
            }
        }
        for z in &self.zones {
            if selected(z.component, z.net) && z.is_copper() {
                z.include_bounds(&mut b);
            }
        }
        b
    }

    /// An empty board with this many copper layers and the usual thickness
    /// ([`DEFAULT_BOARD_THICKNESS`](crate::layer::DEFAULT_BOARD_THICKNESS)). [`Board::default`] has neither, and so
    /// no bottom layer.
    pub fn new(copper_layers: u8) -> Self {
        Self {
            thickness: crate::layer::DEFAULT_BOARD_THICKNESS,
            copper_layer_count: copper_layers,
            ..Self::default()
        }
    }

    /// [`Board::thickness`], or [`DEFAULT_BOARD_THICKNESS`](crate::layer::DEFAULT_BOARD_THICKNESS) when it is not known.
    pub fn thickness_or_default(&self) -> Coord {
        if self.thickness > 0 {
            self.thickness
        } else {
            crate::layer::DEFAULT_BOARD_THICKNESS
        }
    }

    /// Recomputes [`Board::lengths`] with [`crate::length::compute`].
    pub fn update_lengths(&mut self) {
        self.lengths = crate::length::compute(self);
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

/// Lookups by the names that people and tools use.
impl Board {
    /// The layer of this name, when the board has it, whatever the case: the name in the source (`F.Cu`, `Top Layer`,
    /// a name the user gave it), [`Layer::key`], or a common name from [`Layer::from_alias`]. An exact name in the
    /// source wins, so that layers whose names differ only in case can both be reached.
    ///
    /// A board has its copper layers, the layers that [`Board::layers`] and the stack-up list, and those with artwork
    /// or pad openings on them. Every board has the drill layer.
    pub fn layer_named(&self, name: &str) -> Option<Layer> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let sources = || {
            let stackup = self.stackup.iter();
            let stackup = stackup.filter_map(|e| Some((e.layer?, e.name.as_str())));
            let layers = self.layers.iter().map(|l| (l.layer, l.name.as_str()));
            layers.chain(stackup)
        };
        let exact = sources().find(|(_, n)| *n == name);
        let any_case = || sources().find(|(_, n)| n.eq_ignore_ascii_case(name));
        let named = exact.or_else(any_case).map(|(layer, _)| layer);
        named
            .or_else(|| name.parse().ok())
            .or_else(|| Layer::from_alias(name))
            .filter(|layer| self.has_layer(*layer))
    }

    /// The copper layer of this name. See [`Board::layer_named`].
    pub fn copper_layer_named(&self, name: &str) -> Option<Layer> {
        self.layer_named(name).filter(|layer| layer.is_copper())
    }

    /// The name of a layer: the one in the source, or [`Layer::key`] when the source has none.
    /// [`Board::layer_named`] finds the layer by it.
    pub fn layer_name(&self, layer: Layer) -> Cow<'_, str> {
        let name = self.source_layer_name(layer);
        name.map_or_else(|| layer.key().into(), Cow::from)
    }

    /// The name that the source gives a layer, in [`Board::layers`] or else in the stack-up. For a list that has words
    /// of its own for a layer without one.
    pub fn source_layer_name(&self, layer: Layer) -> Option<&str> {
        let mut layers = self.layers.iter();
        let info = layers.find(|l| l.layer == layer && !l.name.trim().is_empty());
        let mut stackup = self.stackup.iter();
        let entry = stackup.find(|e| e.layer == Some(layer) && !e.name.trim().is_empty());
        let name = info.map(|l| &l.name).or(entry.map(|e| &e.name));
        name.map(String::as_str)
    }

    fn has_layer(&self, layer: Layer) -> bool {
        let openings = |open: fn(&Pad, usize) -> bool, side: Side| {
            self.pads
                .iter()
                .any(|p| open(p, usize::from(side == Side::Bottom)))
        };
        let listed = self.layers.iter().any(|l| l.layer == layer)
            || self.stackup.iter().any(|e| e.layer == Some(layer));
        let drawn = || {
            self.graphics.iter().any(|g| g.layer == layer)
                || self.texts.iter().any(|t| t.layer == layer)
                || self.zones.iter().any(|z| z.layer == layer)
        };
        match layer {
            Layer::Copper(_) => self.copper_layers().contains(&layer),
            Layer::Drill => true,
            Layer::BoardOutline => listed || !self.outlines.is_empty() || drawn(),
            Layer::SolderMask(side) => listed || openings(|p, s| p.mask[s], side) || drawn(),
            Layer::SolderPaste(side) => listed || openings(|p, s| p.paste[s], side) || drawn(),
            Layer::Silkscreen(_)
            | Layer::Adhesive(_)
            | Layer::Courtyard(_)
            | Layer::Fabrication(_)
            | Layer::Mechanical(_)
            | Layer::User(_)
            | Layer::KeepOut => listed || drawn(),
        }
    }

    /// The pads of a part with this number. A part can have several, such as the pieces of an exposed pad, and not
    /// all of them need to be on a net.
    pub fn pads_named(&self, component: ComponentId, number: &str) -> impl Iterator<Item = usize> {
        let pads = self.pads.iter().enumerate();
        let named = pads.filter(move |(_, p)| p.component == Some(component) && p.number == number);
        named.map(|(i, _)| i)
    }
}

/// Interns nets by name in constant time per lookup, for readers that resolve many names.
///
/// It keeps `Board::nets` as the single list (ids are indices into it) and only adds a
/// `HashMap` beside it. Build it from a board that may already hold nets, intern names while
/// reading, and drop it when done:
///
/// ```
/// use ecad_model::board::{Board, NetInterner, ViaProtection};
/// let mut board = Board::default();
/// let mut nets = NetInterner::new(&board);
/// let gnd = nets.intern(&mut board, "GND");
/// assert_eq!(nets.intern(&mut board, "GND"), gnd);
/// assert_eq!(nets.intern(&mut board, ""), None);
/// ```
#[derive(Debug, Clone, Default)]
pub struct NetInterner {
    ids: HashMap<String, NetId>,
}

impl NetInterner {
    /// An interner that knows the nets `board` already has (the first of duplicate names wins,
    /// as with [`Board::net_by_name`]; a net without a name is left out).
    pub fn new(board: &Board) -> Self {
        let mut ids = HashMap::with_capacity(board.nets.len());
        for (i, n) in board.nets.iter().enumerate() {
            if n.name.is_empty() {
                continue;
            }
            ids.entry(n.name.clone()).or_insert(i);
        }
        Self { ids }
    }

    /// The id of the net called `name`, adding it to `board.nets` when missing. An empty name
    /// is "no net" and gives `None` without adding anything. `board` must be the board this
    /// interner was made for, and its nets must only grow through this interner meanwhile.
    pub fn intern(&mut self, board: &mut Board, name: &str) -> Option<NetId> {
        if name.is_empty() {
            return None;
        }
        if let Some(&id) = self.ids.get(name) {
            return Some(id);
        }
        board.nets.push(Net::new(name));
        let id = board.nets.len() - 1;
        self.ids.insert(name.to_owned(), id);
        Some(id)
    }

    /// The id of an already interned net.
    pub fn get(&self, name: &str) -> Option<NetId> {
        self.ids.get(name).copied()
    }
}

/// An electrical net.
///
/// Readers never store a net with an empty name: "no net" is `None` in the primitive's `net`
/// field.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Net {
    /// Net name, as the source writes it; never empty.
    pub name: String,
    /// Net class, when known: the one to show. Of several it is the most important.
    #[cfg_attr(feature = "serde", serde(default))]
    pub class: Option<String>,
    /// All classes of a net that is in several, the most important first. May be empty otherwise.
    /// [`Net::all_classes`] works in either case.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub classes: Vec<String>,
}

impl Net {
    /// A net without a class.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            class: None,
            classes: Vec::new(),
        }
    }

    /// Every class of the net once, the most important first.
    pub fn all_classes(&self) -> impl Iterator<Item = &str> {
        let shown = self.class.as_deref();
        let others = self.classes.iter().map(String::as_str);
        shown
            .into_iter()
            .chain(others.filter(move |c| Some(*c) != shown))
    }

    /// Whether the net is in the class of this name.
    pub fn in_class(&self, name: &str) -> bool {
        self.all_classes().any(|class| class == name)
    }
}

/// A placed component (footprint instance).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Component {
    /// Reference designator, such as `U1`.
    pub designator: String,
    /// Value or comment, such as `10k`.
    pub value: String,
    /// Footprint (pattern) name, without a library prefix (the library goes in `library`);
    /// a schematic's [`crate::schematic::SchSymbol::footprint`] may carry one.
    pub footprint: String,
    /// Library the footprint came from, when known.
    pub library: Option<String>,
    /// Placement origin.
    pub position: Point,
    /// Rotation, degrees counter-clockwise as seen from the top, on both sides. Readers
    /// normalise it to `[0, 360)`. See [`Component::local_to_board`] for the frame it defines.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
    pub rotation: f64,
    /// Mounting side.
    pub side: Side,
    /// Free-form properties (manufacturer, part number, …), under the tool's own key names.
    /// Readers also set the canonical lower-case keys `description` and `datasheet` when the
    /// source has those facts, in addition to the tool's own keys.
    pub properties: BTreeMap<String, String>,
    /// 3D models attached to the footprint, for showing it.
    pub models: Vec<Model3d>,
    /// Detailed 3D models of the same part for analysis, such as one with its lead frame and die.
    /// Empty when the source has none. See [`Component::models_of`].
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub analysis_models: Vec<Model3d>,
    /// Height of the component body, when the source states one. Used for a placeholder box.
    pub height: Option<Coord>,
    /// Excluded from the bill of materials.
    pub exclude_from_bom: bool,
    /// Left out of a file for a placement machine, such as a fiducial or a mechanical part.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
    pub exclude_from_position: bool,
    /// Not populated on the board (do not place).
    pub do_not_populate: bool,
    /// The id that links this part to its schematic symbol ([`crate::schematic::SchSymbol::uid`])
    /// when the source has one: KiCad, the last segment of the footprint's `(path …)`; Altium,
    /// `SOURCEUNIQUEID`. Otherwise the part's own stable id from the source file, if any.
    /// Every placement of a sheet that is used several times can have the same; [`Component::id`] tells them apart.
    pub uid: Option<String>,
    /// The source's own id of this placement, which no other part of the board has and which stays when the part is
    /// moved or renamed, such as KiCad's footprint `uuid`. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
    /// Exists on the board only and has no schematic symbol (KiCad `board_only`), such as a
    /// logo or a fiducial. Reconciliation with a schematic skips such parts.
    #[cfg_attr(feature = "serde", serde(default))]
    pub board_only: bool,
    /// Groups of pads, by their numbers, that copper of this part joins on purpose although each has
    /// a net of its own: a net tie, a printed coil or a shunt drawn in copper. A design rule check
    /// lets the nets of one group touch inside the part.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub net_ties: Vec<Vec<String>>,
}

impl Component {
    /// The models of `set`. A component without models for analysis has those for rendering.
    pub fn models_of(&self, set: ModelSet) -> &[Model3d] {
        match set {
            ModelSet::Analysis if !self.analysis_models.is_empty() => &self.analysis_models,
            ModelSet::Analysis | ModelSet::Rendering => &self.models,
        }
    }

    /// Every model, first those for rendering and then those for analysis.
    pub fn all_models(&self) -> impl Iterator<Item = &Model3d> {
        self.models.iter().chain(&self.analysis_models)
    }

    /// As [`Component::all_models`], to change them.
    pub fn all_models_mut(&mut self) -> impl Iterator<Item = &mut Model3d> {
        self.models.iter_mut().chain(&mut self.analysis_models)
    }

    /// Maps a point of the footprint's own frame (as drawn in the library, Y-up) to board
    /// coordinates.
    ///
    /// The component frame is `T(position) · Rz(rotation)` on the top side and
    /// `T(position) · Rz(rotation) · Rx(180°)` on the bottom side: a bottom part is flipped about
    /// the footprint's own X axis (its Y and Z change sign) and then turned by `rotation`,
    /// counter-clockwise as seen from the top. In 2D that is `position + Rz(rotation)·(x, y)` on
    /// top and `position + Rz(rotation)·(x, −y)` on the bottom. Both KiCad and Altium place
    /// bottom footprints this way for the rotation they store.
    pub fn local_to_board(&self, local: Point) -> Point {
        let p = match self.side {
            Side::Top => local,
            Side::Bottom => Point::new(local.x, local.y.saturating_neg()),
        };
        self.position + p.rotated(Point::ZERO, finite_angle(self.rotation))
    }

    /// The inverse of [`Component::local_to_board`]: a board point in the footprint's own frame.
    pub fn board_to_local(&self, board: Point) -> Point {
        let p = (board - self.position).rotated(Point::ZERO, -finite_angle(self.rotation));
        match self.side {
            Side::Top => p,
            Side::Bottom => Point::new(p.x, p.y.saturating_neg()),
        }
    }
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
        /// File bytes (STEP text, possibly compressed by the source; see `format`). Shared, so
        /// every placement of one embedded file points at the same buffer: readers clone the
        /// `Arc`, not the bytes.
        ///
        /// The serde form writes the bytes as base64 text; JSON written before round 2 has no
        /// bytes and reads back with an empty `data`.
        #[cfg_attr(
            feature = "serde",
            serde(default, with = "crate::serde_util::shared_bytes")
        )]
        data: Arc<[u8]>,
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
    /// IGES 5.3.
    Iges,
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
    /// Guesses the format from a file name's extension (case-insensitive): `step`/`stp`,
    /// `igs`/`iges`, `wrl`/`vrml`, `gltf`/`glb`, `stl`, `obj`, and the gzip-compressed `stpz` (STEP) and
    /// `wrz` (VRML) that KiCad also reads and `pcb-scene3d` inflates. Anything else
    /// is `Unknown`.
    pub fn from_path(path: &str) -> Self {
        let lower = path.to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        match ext {
            "step" | "stp" | "stpz" => ModelFormat::Step,
            "igs" | "iges" => ModelFormat::Iges,
            "wrl" | "vrml" | "wrz" => ModelFormat::Wrl,
            "gltf" | "glb" => ModelFormat::Gltf,
            "stl" => ModelFormat::Stl,
            "obj" => ModelFormat::Obj,
            _ => ModelFormat::Unknown,
        }
    }
}

/// Which 3D models of the components to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ModelSet {
    /// The simplified models that show the board ([`Component::models`]).
    #[default]
    Rendering,
    /// The detailed models for analysis ([`Component::analysis_models`]), and those for rendering
    /// where a component has no others.
    Analysis,
}

/// A 3D model placed with a component.
///
/// The model is placed in the component frame: origin at the component position on the surface
/// of its side, X and Y turned by the component rotation, Z pointing away from the board. In 3D
/// the frame is `T(position, surface) · Rz(rotation)` on the top side and
/// `T(position, surface) · Rz(rotation) · Rx(180°)` on the bottom side: a bottom-side frame is
/// the top-side frame flipped about the footprint's own X axis, so its Y and Z change sign (a
/// proper rotation, determinant +1). This is the frame [`Component::local_to_board`] uses in 2D.
/// Model units are millimetres before `scale`; the model's own transform inside that frame is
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
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle3"))]
    pub rotation: [f64; 3],
    /// Scale along X, Y and Z.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle3"))]
    pub scale: [f64; 3],
    /// Opacity in `[0, 1]`.
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
    pub opacity: f64,
    /// Whether the model is shown.
    pub visible: bool,
}

impl Model3d {
    /// A model from a path with an identity transform.
    pub fn from_path(path: &str) -> Self {
        let path = path.to_owned();
        Self::new(ModelFormat::from_path(&path), ModelSource::Path { path })
    }

    /// A model from the bytes of its file with an identity transform.
    pub fn embedded(name: impl Into<String>, format: ModelFormat, data: Arc<[u8]>) -> Self {
        let name = name.into();
        Self::new(format, ModelSource::Embedded { name, data })
    }

    fn new(format: ModelFormat, source: ModelSource) -> Self {
        Self {
            source,
            format,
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
    /// Circle of diameter `max(size.width, size.height)`; readers store equal sizes.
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
    /// Rectangle with chamfered corners; the corners that are not chamfered are rounded to
    /// `corner_radius` (KiCad draws a chamfered pad as a round rectangle with some corners cut).
    Chamfered {
        /// Chamfer leg length.
        chamfer: Coord,
        /// Which corners: top-left, top-right, bottom-left, bottom-right.
        corners: [bool; 4],
        /// Radius of the corners that are not chamfered, zero for square corners (Altium,
        /// Gerber, KiCad `rect` pads). KiCad: `roundrect_rratio × min(width, height)` of a
        /// chamfered `roundrect` pad. Like [`PadShape::RoundRect`], a margin adds to it.
        #[cfg_attr(
            feature = "serde",
            serde(default, skip_serializing_if = "crate::serde_util::is_zero_coord")
        )]
        corner_radius: Coord,
    },
    /// Altium octagon with corners cut by one quarter of the shorter side.
    Octagon,
    /// Trapezoid, in the pad's own frame (Y-up). `size` is the bounding rectangle before the
    /// sides slant; `delta` is the difference between the two parallel sides.
    ///
    /// A positive `delta.width` makes the −X side longer than the +X side (the −X side spans
    /// `size.height + delta.width`, the +X side `size.height − delta.width`); a positive
    /// `delta.height` makes the −Y side longer (`size.width + delta.height` against
    /// `size.width − delta.height`). Only one of the two is normally non-zero. This is KiCad's
    /// `rect_delta` after its Y axis is flipped into the model frame.
    Trapezoid {
        /// Side length difference: `width` between the −X and +X sides, `height` between the
        /// −Y and +Y sides.
        delta: Size,
    },
    /// Free-form copper, in the pad's own frame (origin at the pad center, unrotated).
    Custom {
        /// Copper polygons.
        polygons: Vec<Polygon>,
    },
}

/// An axis-aligned rectangle with the `corners` (top-left, top-right, bottom-left,
/// bottom-right) cut by 45-degree chamfers of leg `chamfer` and the other corners rounded to
/// `radius` (both already clamped to half the shorter side), counter-clockwise from the
/// bottom-left corner.
fn round_chamfered_rect(
    min: Point,
    max: Point,
    radius: Coord,
    chamfer: Coord,
    corners: [bool; 4],
) -> Contour {
    let [tl, tr, bl, br] = corners;
    // Each corner with the direction of the side arriving at it and of the side leaving it.
    let ring = [
        (min, (0, -1), (1, 0), bl),
        (Point::new(max.x, min.y), (1, 0), (0, 1), br),
        (max, (0, 1), (-1, 0), tr),
        (Point::new(min.x, max.y), (-1, 0), (0, -1), tl),
    ];
    let at = |p: Point, (dx, dy): (Coord, Coord), d: Coord| Point::new(p.x + dx * d, p.y + dy * d);
    let mut start: Option<Point> = None;
    let mut segments = Vec::new();
    let mut last = Point::ZERO;
    let mut line_to = |to: Point, arc: Option<Point>| {
        match start {
            None => start = Some(to),
            Some(_) if to != last => segments.push(PathSegment::Line { to }),
            Some(_) => {}
        }
        last = to;
        if let Some(center) = arc {
            let (dx, dy) = (to.x - center.x, to.y - center.y);
            // A quarter turn counter-clockwise about the centre.
            let exit = Point::new(center.x - dy, center.y + dx);
            segments.push(PathSegment::Arc {
                center,
                to: exit,
                sweep: 90.0,
            });
            last = exit;
        }
    };
    for (p, din, dout, cut) in ring {
        let back = (-din.0, -din.1);
        if cut {
            line_to(at(p, back, chamfer), None);
            line_to(at(p, dout, chamfer), None);
        } else if radius > 0 {
            let entry = at(p, back, radius);
            line_to(entry, Some(at(entry, dout, radius)));
        } else {
            line_to(p, None);
        }
    }
    let start = start.unwrap_or(min);
    if segments.last().map(PathSegment::end) != Some(start) {
        segments.push(PathSegment::Line { to: start });
    }
    Contour { start, segments }
}

/// The corners of a `w` by `h` box centred on `o`. They stop at the ends of the [`Coord`] range.
fn box_around(o: Point, w: Coord, h: Coord) -> (Point, Point) {
    let half = Point::new(w / 2, h / 2);
    (o - half, o + half)
}

/// The corners of a trapezoid pad ([`PadShape::Trapezoid`]) of size `w` by `h` centred on `o`,
/// counter-clockwise from the lower left. The short sides end at length zero.
fn trapezoid_points(o: Point, w: Coord, h: Coord, delta: Size) -> [Point; 4] {
    let (min, max) = box_around(o, w, h);
    // Positive `dx` lengthens the -X side, positive `dy` the -Y side.
    let dx = (delta.width / 2).clamp(-(h / 2), h / 2);
    let dy = (delta.height / 2).clamp(-(w / 2), w / 2);
    [
        min - Point::new(dy, dx),
        Point::new(max.x, min.y) + Point::new(dy, dx),
        max - Point::new(dy, dx),
        Point::new(min.x, max.y) + Point::new(dy, dx),
    ]
}

/// Splits an outline that reaches its holes, or parts beside it, through slits without width:
/// where it runs along one edge in both directions, that edge is dropped and the outline falls
/// apart into closed loops. The larger turning direction gives the outlines, the other the
/// holes. `None` for an outline without such an edge.
fn split_slits(outline: &[Point]) -> Option<Vec<Polygon>> {
    let n = outline.len();
    // A vertex on a straight run would hide that the two walls of a slit are one edge.
    let ring: Vec<Point> = (0..n)
        .filter(|&i| {
            let (a, b, c) = (outline[(i + n - 1) % n], outline[i], outline[(i + 1) % n]);
            let (px, py) = (span(a.x, b.x), span(a.y, b.y));
            let (qx, qy) = (span(b.x, c.x), span(b.y, c.y));
            px * qy - py * qx != 0.0 || px * qx + py * qy < 0.0
        })
        .map(|i| outline[i])
        .collect();
    let mut loops: Vec<Vec<Point>> = Vec::new();
    // Start points of the edges walked so far, and where on that walk each edge is.
    let mut walk: Vec<(Point, Point)> = Vec::new();
    let mut at: HashMap<(Point, Point), Vec<usize>> = HashMap::new();
    let mut found = false;
    for (i, &a) in ring.iter().enumerate() {
        let b = ring[(i + 1) % ring.len()];
        let Some(k) = at.get_mut(&(b, a)).and_then(Vec::pop) else {
            at.entry((a, b)).or_default().push(walk.len());
            walk.push((a, b));
            continue;
        };
        found = true;
        // The way out and back: what lies between is a loop of its own.
        for edge in &walk[k + 1..] {
            if let Some(places) = at.get_mut(edge) {
                places.pop();
            }
        }
        loops.push(walk.drain(k..).skip(1).map(|(p, _)| p).collect());
    }
    if !found {
        return None;
    }
    loops.push(walk.into_iter().map(|(p, _)| p).collect());
    let turn = signed_area(&ring);
    let (mut outer, mut holes) = (Vec::new(), Vec::new());
    for ring in loops {
        let area = signed_area(&ring);
        if area * turn > 0.0 {
            outer.push((ring, area.abs()));
        } else if area * turn < 0.0 {
            holes.push(ring);
        }
    }
    // The smallest outline around a hole owns it.
    outer.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut parts: Vec<Polygon> = outer
        .iter()
        .map(|(ring, _)| Polygon::simple(Contour::from_points(ring)))
        .collect();
    for hole in holes {
        let owner = outer
            .iter()
            .position(|(ring, _)| ring_inside(&hole, ring))
            .or_else(|| outer.len().checked_sub(1))?;
        parts[owner].holes.push(Contour::from_points(&hole));
    }
    Some(parts)
}

/// Whether the loop `inner` lies inside `outer`, given that the two do not cross.
fn ring_inside(inner: &[Point], outer: &[Point]) -> bool {
    let bounds = |ring: &[Point]| ring.iter().copied().collect::<BBox>();
    bounds(outer).contains_box(&bounds(inner))
        && inner.iter().all(|p| {
            // A vertex on the edge of `outer` does not decide.
            crate::outline::point_in_polygon(*p, outer)
                || outer.iter().enumerate().any(|(k, a)| {
                    let b = outer[(k + 1) % outer.len()];
                    let along = a.distance(*p) + p.distance(b) - a.distance(b);
                    along.abs() < 1.0
                })
        })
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
    /// pad shapes along their normals. A free-form ([`PadShape::Custom`]) pad offsets each of
    /// its polygons by the margin, flattened within [`crate::outline::DEFAULT_TOLERANCE`]:
    /// outward with mitred corners (KiCad rounds them), inward per piece, which for
    /// overlapping pieces only approximates KiCad's inward offset of their union. An outline
    /// that reaches a hole through a slit without width is cut there first. A zero margin
    /// keeps the authored shape, arcs included.
    fn polygons_with_margin(&self, margin: Coord) -> Vec<Polygon> {
        self.polygons_with_margins(margin, margin)
    }

    /// [`PadCopper::polygons_with_margin`] with a different margin along the pad's own X and
    /// Y axes: the size grows by `2 * margin_x` and `2 * margin_y`; corner radii, chamfers,
    /// octagon cuts and custom outlines grow by the smaller of the two. Equal negative margins
    /// shrink a chamfered pad exactly (the inward offset of its outline), equal margins move
    /// every side of a trapezoid by the margin. Equal margins give exactly the isotropic result.
    fn polygons_with_margins(&self, margin_x: Coord, margin_y: Coord) -> Vec<Polygon> {
        let o = self.offset;
        let margin = margin_x.min(margin_y);
        let expand = |v: Coord, m: Coord| v.saturating_add(m.saturating_mul(2));
        let (w, h) = (
            expand(self.size.width, margin_x),
            expand(self.size.height, margin_y),
        );
        if let PadShape::Trapezoid { delta } = self.shape
            && margin_x == margin_y
            && margin != 0
            && self.size.width > 0
            && self.size.height > 0
        {
            // The offset of the drawn outline. It outlives the mean width: the long side of a
            // tapered pad has room for an opening after its middle has none.
            let pts = trapezoid_points(o, self.size.width, self.size.height, delta);
            return inset_points(&pts, margin.saturating_neg())
                .map(|p| vec![Polygon::simple(Contour::from_points(&p))])
                .unwrap_or_default();
        }
        if (w <= 0 || h <= 0) && !matches!(self.shape, PadShape::Custom { .. }) {
            return Vec::new();
        }
        let (min, max) = box_around(o, w, h);
        let contour = match &self.shape {
            PadShape::Circle => Contour::circle(o, w.max(h) / 2),
            PadShape::Rect => Contour::rect(min, max),
            PadShape::Oval => Contour::rounded_rect(min, max, w.min(h) / 2),
            PadShape::RoundRect { corner_radius } => {
                Contour::rounded_rect(min, max, corner_radius.saturating_add(margin))
            }
            PadShape::Chamfered {
                chamfer,
                corners,
                corner_radius,
            } if *corner_radius > 0 => {
                // KiCad's TransformRoundChamferedRectToPolygon: the radius grows (or shrinks)
                // with the margin like a round rectangle's, each 45-degree cut moves by the
                // same normal distance as the sides.
                let side = w.min(h) / 2;
                let r = corner_radius.saturating_add(margin).clamp(0, side);
                let cut = *chamfer as f64 + margin as f64 * (2.0 - std::f64::consts::SQRT_2);
                let k = cut.round() as Coord;
                if margin_x == margin_y && margin < 0 && k > side {
                    // The cuts meet and take the sides between them away: offset the drawn
                    // outline, as below for a pad without a radius.
                    let (w0, h0) = (self.size.width, self.size.height);
                    let side0 = w0.min(h0) / 2;
                    let (min, max) = box_around(o, w0, h0);
                    let drawn = round_chamfered_rect(
                        min,
                        max,
                        (*corner_radius).clamp(0, side0),
                        (*chamfer).clamp(0, side0),
                        *corners,
                    );
                    return drawn
                        .inset(margin.saturating_neg(), ROUND_CORNER_TOLERANCE)
                        .map(|c| vec![Polygon::simple(c)])
                        .unwrap_or_default();
                }
                round_chamfered_rect(min, max, r, k.clamp(0, side), *corners)
            }
            PadShape::Chamfered {
                chamfer, corners, ..
            } => {
                let [tl, tr, bl, br] = *corners;
                let outline = |min: Point, max: Point, k: Coord| {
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
                    pts
                };
                if margin_x == margin_y && margin < 0 {
                    // An exact inward offset of the drawn outline: once the cuts meet, the
                    // sides between them are gone and the cuts alone bound the aperture.
                    let (w0, h0) = (self.size.width, self.size.height);
                    let k0 = (*chamfer).clamp(0, w0.min(h0) / 2);
                    let (min, max) = box_around(o, w0, h0);
                    return inset_points(&outline(min, max, k0), margin.saturating_neg())
                        .map(|p| vec![Polygon::simple(Contour::from_points(&p))])
                        .unwrap_or_default();
                }
                // Like the octagon: each 45-degree cut moves out by the same normal distance
                // as the sides, and never past half the shorter side.
                let cut = *chamfer as f64 + margin as f64 * (2.0 - std::f64::consts::SQRT_2);
                let k = (cut.round() as Coord).clamp(0, w.min(h) / 2);
                Contour::from_points(&outline(min, max, k))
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
                Contour::from_points(&trapezoid_points(o, w, h, *delta))
            }
            PadShape::Custom { polygons } => {
                let mut placed = polygons.clone();
                if o != Point::ZERO {
                    for poly in &mut placed {
                        poly.move_points(&|p| p + o, false);
                    }
                }
                if margin == 0 {
                    return placed;
                }
                // Each piece moves out (or in) by the margin, as KiCad inflates the merged
                // primitives; holes move the other way and close when they shrink away.
                let tol = crate::outline::DEFAULT_TOLERANCE as f64;
                return placed
                    .iter()
                    .flat_map(|poly| offset_custom(poly, margin, tol))
                    .collect();
            }
        };
        vec![Polygon::simple(contour)]
    }
}

/// How closely an arc is followed where a rounded pad corner is offset as straight edges.
const ROUND_CORNER_TOLERANCE: f64 = 1_000.0;

/// One piece of a custom pad moved out by `margin` (in when negative): its outline and, the
/// other way, its holes. Slits are cut open first ([`split_slits`]).
fn offset_custom(poly: &Polygon, margin: Coord, tolerance: f64) -> Vec<Polygon> {
    let inward = margin.saturating_neg();
    let mut parts = split_slits(&poly.outline.flatten(tolerance))
        .unwrap_or_else(|| vec![Polygon::simple(poly.outline.clone())]);
    for hole in &poly.holes {
        let owner = match parts.len() {
            0 | 1 => parts.len().checked_sub(1),
            n => {
                let ring = hole.flatten(tolerance);
                parts
                    .iter()
                    .position(|p| ring_inside(&ring, &p.outline.flatten(tolerance)))
                    .or(Some(n - 1))
            }
        };
        if let Some(owner) = owner {
            parts[owner].holes.push(hole.clone());
        }
    }
    parts
        .iter()
        .filter_map(|p| {
            let outline = p.outline.inset(inward, tolerance)?;
            let holes: Vec<Contour> = p
                .holes
                .iter()
                .filter_map(|h| h.inset(margin, tolerance))
                .collect();
            // Copper between the edge and a hole that is thinner than both moves is gone.
            let ring = outline.flatten(tolerance);
            let gone = margin < 0
                && holes.iter().any(|h| {
                    let hole = h.flatten(tolerance);
                    ring_inside(&ring, &hole)
                        && !hole
                            .iter()
                            .any(|p| crate::outline::point_in_polygon(*p, &ring))
                });
            (!gone).then_some(Polygon { outline, holes })
        })
        .collect()
}

impl Track {
    fn include_bounds(&self, bounds: &mut BBox) {
        bounds.union(&grown(self.shape.bbox(), self.width / 2));
    }
}

impl Graphic {
    fn include_bounds(&self, bounds: &mut BBox) {
        bounds.union(&grown(self.shape.bbox(), self.stroke.width.max(0) / 2));
    }
}

impl Via {
    /// Adds the widest land.
    fn include_bounds(&self, bounds: &mut BBox) {
        let lands = self.layer_diameters.iter();
        let widest = lands
            .filter(|(layer, _)| self.span.contains(*layer))
            .map(|(_, d)| *d)
            .fold(self.diameter.max(self.drill), Coord::max);
        bounds.include_circle(self.position, widest.max(0) / 2);
    }
}

impl Zone {
    pub(crate) fn is_copper(&self) -> bool {
        self.keepout.is_none() && self.layer.is_copper()
    }

    /// Adds the outline and the fill.
    fn include_bounds(&self, bounds: &mut BBox) {
        let fills = self.fill.iter().map(|poly| &poly.outline);
        for c in std::iter::once(&self.outline).chain(fills) {
            if !c.is_empty() {
                bounds.union(&c.bbox());
            }
        }
    }
}

impl Drill {
    /// Centre of the drilled aperture in board coordinates, including its rotated offset.
    pub fn center(&self, position: Point, rotation: f64) -> Point {
        position + self.offset.rotated(Point::ZERO, finite_angle(rotation))
    }

    fn axis(&self, center: Point, rotation: f64) -> Option<(Point, Point, f64)> {
        let len = self.slot_length.filter(|&l| l > self.diameter)?;
        let half = len.saturating_sub(self.diameter) / 2;
        let angle = finite_angle(finite_angle(rotation) + finite_angle(self.slot_rotation));
        let a = (center - Point::new(half, 0)).rotated(center, angle);
        let b = (center + Point::new(half, 0)).rotated(center, angle);
        Some((a, b, angle))
    }

    fn include_bounds(&self, bounds: &mut BBox, position: Point, rotation: f64) {
        let center = self.center(position, rotation);
        let r = self.diameter.max(0) / 2;
        if let Some((a, b, _)) = self.axis(center, rotation) {
            bounds.include_circle(a, r);
            bounds.include_circle(b, r);
        } else {
            bounds.include_circle(center, r);
        }
    }

    /// The hole outline in board coordinates, for a hole whose parent (pad or hole) sits at
    /// `position` rotated by `rotation` degrees.
    pub fn contour(&self, position: Point, rotation: f64) -> Contour {
        let center = self.center(position, rotation);
        let r = self.diameter / 2;
        match self.axis(center, rotation) {
            Some((a, b, angle)) => {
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
            None => Contour::circle(center, r),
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
    /// The hole is not plated. The pad may still carry a copper land around it (KiCad
    /// `np_thru_hole` with a pad larger than the drill); [`Pad::copper_on`] decides from the
    /// geometry whether there is copper.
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
    /// Slot direction, degrees counter-clockwise: relative to the pad for a pad's drill
    /// (the direction on the board is the pad rotation plus this value, see
    /// [`Drill::contour`]); absolute for a free [`Hole`].
    #[cfg_attr(feature = "serde", serde(with = "crate::serde_util::angle"))]
    pub slot_rotation: f64,
    /// Hole centre measured from [`Pad::position`] (the centre of the copper shape), in the
    /// pad's own unrotated frame. Zero for a hole centred in its copper. For a [`Hole`] it is
    /// measured from [`Hole::position`] in board axes and is normally zero.
    pub offset: Point,
    /// Whether the hole wall is plated.
    pub plated: bool,
}

/// A pad.
///
/// `Pad::default()` is a round SMD-kind pad of size 0 spanning all copper
/// (`copper: Some(LayerSpan::THROUGH)`), every other field empty, as before round 2.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Pad {
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Pad number or name, such as `1` or `A3`.
    pub number: String,
    /// Kind of pad.
    #[cfg_attr(feature = "serde", serde(default))]
    pub kind: PadKind,
    /// Centre of the copper shape in board coordinates. The hole, if any, is at
    /// `position + rotate(drill.offset, rotation)`.
    pub position: Point,
    /// Rotation in degrees counter-clockwise, board frame (absolute, the component rotation
    /// included). Readers normalise it to `[0, 360)`.
    #[cfg_attr(feature = "serde", serde(default, with = "crate::serde_util::angle"))]
    pub rotation: f64,
    /// Shape on the outer layers (and inner layers unless overridden).
    pub shape: PadShape,
    /// Size before rotation.
    pub size: Size,
    /// Different copper on specific layers (Altium top-middle-bottom or full stacks).
    #[cfg_attr(feature = "serde", serde(default))]
    pub layer_overrides: Vec<(Layer, PadCopper)>,
    /// Copper layers the pad spans. SMD pads span one layer. `None`: the pad has no copper at
    /// all, such as a stencil-only aperture or an Altium pad on a non-copper layer (this
    /// replaces the `LayerSpan::NONE` sentinel of earlier versions, which still reads as `None`).
    #[cfg_attr(
        feature = "serde",
        serde(default, deserialize_with = "crate::serde_util::copper_span")
    )]
    pub copper: Option<LayerSpan>,
    /// Solder mask openings on [top, bottom]: `true` means the mask is OPEN over the pad (the
    /// same sense as [`Via::mask_opening`] returning `Some`).
    #[cfg_attr(feature = "serde", serde(default))]
    pub mask: [bool; 2],
    /// Solder paste on each side.
    #[cfg_attr(feature = "serde", serde(default))]
    pub paste: [bool; 2],
    /// Effective solder mask expansion for this pad, after the tool's inheritance (pad, then
    /// footprint, then board rule). `None` means the source has no value anywhere; treat it
    /// as 0.
    pub mask_margin: Option<Coord>,
    /// Effective paste expansion (usually negative) for this pad, after the tool's inheritance
    /// (pad, then footprint, then board rule). `None` means the source has no value anywhere;
    /// treat it as 0.
    pub paste_margin: Option<Coord>,
    /// Paste expansion that scales with the pad, as a fraction of the pad size per axis (KiCad
    /// `solder_paste_margin_ratio`, effective value after inheritance, usually negative). The
    /// stencil aperture along each axis of the pad's own frame is
    /// `size + 2 * (paste_margin + round(size * ratio))` on that axis, see
    /// [`Pad::paste_margins`]. `None` (and every reader that has no ratio) means 0; a reader
    /// that folds the ratio into `paste_margin` itself leaves it `None`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub paste_margin_ratio: Option<f64>,
    /// The hole, for through-hole pads.
    pub drill: Option<Drill>,
    /// Net.
    pub net: Option<NetId>,
    /// Pad-to-die (pin package) length and delay inside the part, added at this end of every
    /// routed connection ([`crate::length`]). From the board file (KiCad `die_length` /
    /// `die_delay`, Altium pin package length / delay), or set later from a datasheet or an
    /// estimate; [`PinLength::source`] says which.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub die: Option<PinLength>,
    /// What the pin of this pad is called, such as `VCC`, when the board says it (KiCad `pinfunction`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub function: Option<String>,
    /// The source's own id of the pad, as [`Component::id`] is that of a part. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
}

/// Length of the path inside a part from its pad to the die or contact.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PinLength {
    /// Length, nanometres.
    pub length: Coord,
    /// Propagation delay through it, picoseconds, when known. When `None` the delay is
    /// estimated from the length ([`crate::length`]).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub delay_ps: Option<f64>,
    /// Where the value comes from.
    pub source: ValueSource,
    /// Free-form reference: a datasheet name and page, or how an estimate was made.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub note: String,
}

/// Where a value that is not geometry comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum ValueSource {
    /// Read from the design file.
    #[default]
    File,
    /// Taken from a datasheet or package documentation.
    Datasheet,
    /// Estimated (for example by an agent from the package type).
    Estimate,
    /// Derived by a rule, such as diff pairs inferred from net names.
    Inferred,
}

impl Default for Pad {
    fn default() -> Self {
        Self {
            component: None,
            number: String::new(),
            kind: PadKind::default(),
            position: Point::ZERO,
            rotation: 0.0,
            shape: PadShape::default(),
            size: Size::default(),
            layer_overrides: Vec::new(),
            copper: Some(LayerSpan::THROUGH),
            mask: [false; 2],
            paste: [false; 2],
            mask_margin: None,
            paste_margin: None,
            paste_margin_ratio: None,
            drill: None,
            net: None,
            die: None,
            function: None,
            id: None,
        }
    }
}

impl Pad {
    /// The copper on every layer without an override of its own, in the pad's own frame.
    pub fn own_copper(&self) -> PadCopper {
        PadCopper {
            shape: self.shape.clone(),
            size: self.size,
            offset: Point::ZERO,
        }
    }

    /// The box around the placed copper of every layer, without the hole. Empty for a pad without a size.
    pub fn copper_bbox(&self) -> BBox {
        let mut bounds = BBox::EMPTY;
        // A top override can be smaller than the default used on the other layers.
        let base = self.own_copper();
        let others = self.layer_overrides.iter().map(|(_, c)| c);
        for copper in std::iter::once(&base).chain(others) {
            for poly in self.placed_polygons(copper, 0) {
                bounds.union(&poly.outline.bbox());
            }
        }
        bounds
    }

    /// Whether a plated barrel can carry current between this pad's copper layers.
    pub fn has_plated_hole(&self) -> bool {
        self.kind != PadKind::NonPlated && self.drill.is_some_and(|d| d.plated && d.diameter > 0)
    }

    /// Copper geometry on `layer`, or `None` when the pad has no copper there.
    ///
    /// Plating is a property of the hole, not of the land: a pad with an unplated hole
    /// ([`PadKind::NonPlated`] or `drill.plated == false`) has copper on the layers it spans
    /// unless the land does not extend past the hole on that layer.
    pub fn copper_on(&self, layer: Layer) -> Option<PadCopper> {
        if !self.copper.is_some_and(|span| span.contains(layer)) {
            return None;
        }
        let copper = match self.layer_overrides.iter().find(|(l, _)| *l == layer) {
            Some((_, c)) => c.clone(),
            None => self.own_copper(),
        };
        if let Some(drill) = &self.drill
            && !self.has_plated_hole()
            && copper.within_hole(drill)
        {
            return None;
        }
        Some(copper)
    }

    /// Shape for the solder mask and stencil on this side, including layer overrides.
    /// A stencil-only pad can have geometry even when there is no copper on that side.
    pub fn surface_geometry(&self, side: Side) -> PadCopper {
        self.copper_on(Layer::outer_copper(side))
            .unwrap_or_else(|| self.own_copper())
    }

    /// Shape of the solder mask opening on this side, before the mask margin. A plated hole
    /// keeps the opening of its full pad shape where its outer land was removed (stored as a
    /// layer override that does not reach past the hole, such as KiCad's
    /// `remove_unused_layers`): KiCad opens the mask of a plated through-hole pad whether the
    /// land is flashed or not (`PAD::FlashLayer`). Otherwise this is
    /// [`Pad::surface_geometry`].
    pub fn mask_geometry(&self, side: Side) -> PadCopper {
        let geometry = self.surface_geometry(side);
        match &self.drill {
            Some(drill) if self.has_plated_hole() && geometry.within_hole(drill) => {
                self.own_copper()
            }
            _ => geometry,
        }
    }

    /// Place local pad contours once, using the pad's board angle. The layer offset
    /// rotates with the pad. Both faces already use board coordinates, including on
    /// mirrored footprints, so the bottom face needs no further reflection.
    pub fn placed_polygons(&self, copper: &PadCopper, margin: Coord) -> Vec<Polygon> {
        self.placed_polygons_per_axis(copper, margin, margin)
    }

    /// Like [`Pad::placed_polygons`], with a separate margin along the pad's own X and Y axes
    /// (before rotation), as [`Pad::paste_margins`] returns them. Corner radii, chamfers,
    /// octagon cuts and custom outlines grow by the smaller margin. Equal margins give exactly
    /// `placed_polygons(copper, margin)`.
    pub fn placed_polygons_per_axis(
        &self,
        copper: &PadCopper,
        margin_x: Coord,
        margin_y: Coord,
    ) -> Vec<Polygon> {
        let mut polygons = copper.polygons_with_margins(margin_x, margin_y);
        let (sin, cos) = finite_angle(self.rotation).to_radians().sin_cos();
        let place = |p: Point| {
            let (x, y) = (p.x as f64, p.y as f64);
            self.position + Point::from_f64(x * cos - y * sin, x * sin + y * cos)
        };
        for poly in &mut polygons {
            poly.move_points(&place, false);
        }
        polygons
    }

    /// The paste expansion of `copper` along the pad's own X and Y axes:
    /// `paste_margin + round(size.width * ratio)` and `paste_margin + round(size.height * ratio)`,
    /// where `ratio` is [`Pad::paste_margin_ratio`] (0 when `None` or not finite) and a missing
    /// `paste_margin` counts as 0. Draw the stencil with [`Pad::placed_polygons_per_axis`].
    pub fn paste_margins(&self, copper: &PadCopper) -> (Coord, Coord) {
        let base = self.paste_margin.unwrap_or(0);
        let ratio = self
            .paste_margin_ratio
            .filter(|r| r.is_finite())
            .unwrap_or(0.0);
        let part = |v: Coord| (v as f64 * ratio).round() as Coord;
        (
            base.saturating_add(part(copper.size.width)),
            base.saturating_add(part(copper.size.height)),
        )
    }

    /// Whether the mask is open on `side`.
    pub fn mask_open(&self, side: Side) -> bool {
        self.mask[side as usize]
    }

    /// Whether paste is applied on `side`.
    pub fn has_paste(&self, side: Side) -> bool {
        self.paste[side as usize]
    }

    /// The opening of the solder mask on `side` in board coordinates: empty where the mask covers the pad, otherwise
    /// [`Pad::mask_geometry`] grown by [`Pad::mask_margin`], which counts as 0 when missing.
    pub fn mask_polygons(&self, side: Side) -> Vec<Polygon> {
        if !self.mask_open(side) {
            return Vec::new();
        }
        self.placed_polygons(&self.mask_geometry(side), self.mask_margin.unwrap_or(0))
    }

    /// The stencil aperture on `side` in board coordinates: empty without paste there,
    /// otherwise [`Pad::surface_geometry`] grown per axis by [`Pad::paste_margins`]. The one
    /// rule the 2D paste layer and the 3D paste share.
    pub fn paste_polygons(&self, side: Side) -> Vec<Polygon> {
        if !self.has_paste(side) {
            return Vec::new();
        }
        let geometry = self.surface_geometry(side);
        let (x, y) = self.paste_margins(&geometry);
        self.placed_polygons_per_axis(&geometry, x, y)
    }
}

impl BoardText {
    /// The estimated board-frame box of the text as drawn: [`text_bbox`], for a text with a
    /// frame at its place inside that frame, together with the plate of a framed knockout.
    /// Hidden texts have one too.
    pub fn estimated_bbox(&self) -> BBox {
        let Some(frame) = self.frame else {
            return text_bbox(&self.text);
        };
        let (w, h) = (frame.size.width, frame.size.height);
        let place = |x: Coord, y: Coord| {
            let x = if self.text.style.mirrored {
                x.saturating_neg()
            } else {
                x
            };
            self.text.position
                + Point::new(x, y).rotated(Point::ZERO, finite_angle(self.text.rotation))
        };
        let mut text = self.text.clone();
        text.style.h_align = frame.horizontal;
        text.style.v_align = frame.vertical;
        text.position = place(
            match frame.horizontal {
                HAlign::Left => frame.border,
                HAlign::Center => w / 2,
                HAlign::Right => w.saturating_sub(frame.border),
            },
            match frame.vertical {
                VAlign::Bottom => frame.border,
                VAlign::Middle => h / 2,
                VAlign::Top => h.saturating_sub(frame.border),
            },
        );
        let mut b = text_bbox(&text);
        if self.knockout {
            for (x, y) in [(0, 0), (w, 0), (w, h), (0, h)] {
                b.include(place(x, y));
            }
        }
        b
    }
}

/// `b` grown by `d` on every side (unchanged when empty or `d <= 0`).
fn grown(mut b: BBox, d: Coord) -> BBox {
    if !b.is_empty() && d > 0 {
        b.include(b.min - Point::new(d, d));
        b.include(b.max + Point::new(d, d));
    }
    b
}

/// Advance of a stroke font character as a fraction of the glyph width, for a box that holds
/// capitals and digits (0.86 to 0.97), not only the narrower average letter.
const STROKE_ADVANCE: f64 = 0.95;

/// An estimated board-frame box of a text, for framing views: each line `height` tall plus
/// line spacing (1.6 × `height` × `style.line_spacing` from line to line), each character
/// [`FontFamily::advance_ratio`] of the em wide, or for the stroke font 0.95 of the glyph width
/// (`style.width`, or `height` when that is zero); `fit_width` when the source fixes the width,
/// placed by the alignment and rotated about the anchor, with a quarter `height` of slack on
/// every side. Font metrics differ between tools, so the box is an approximation; an empty
/// text or a zero height gives the anchor alone.
pub fn text_bbox(text: &Text) -> BBox {
    let style = &text.style;
    let mut b = BBox::EMPTY;
    b.include(text.position);
    let h = style.height.max(0) as f64;
    if h == 0.0 || text.text.is_empty() {
        return b;
    }
    let family = FontFamily::of(style);
    let em = h / family.cap_ratio();
    let lines = text.text.split('\n');
    let chars = lines.clone().map(|l| l.chars().count()).max().unwrap_or(0) as f64;
    let n = lines.count().max(1) as f64;
    let w = if style.fit_width > 0 {
        style.fit_width as f64
    } else {
        let advance = match family {
            FontFamily::Stroke if style.width > 0 => STROKE_ADVANCE * style.width as f64,
            FontFamily::Stroke => STROKE_ADVANCE * em,
            _ => family.advance_ratio() * em,
        };
        chars * advance
    };
    let tall = h + (n - 1.0) * 1.6 * h * style.effective_line_spacing();
    let (x0, x1) = match style.h_align {
        HAlign::Left => (0.0, w),
        HAlign::Center => (-w / 2.0, w / 2.0),
        HAlign::Right => (-w, 0.0),
    };
    let (x0, x1) = if style.mirrored { (-x1, -x0) } else { (x0, x1) };
    // Y-up: a top-anchored text hangs below its anchor.
    let (y0, y1) = match style.v_align {
        VAlign::Top => (-tall, 0.0),
        VAlign::Middle => (-tall / 2.0, tall / 2.0),
        VAlign::Bottom => (0.0, tall),
    };
    let slack = h / 4.0;
    let (sin, cos) = if text.rotation.is_finite() {
        text.rotation.to_radians().sin_cos()
    } else {
        (0.0, 1.0)
    };
    for (x, y) in [
        (x0 - slack, y0 - slack),
        (x1 + slack, y0 - slack),
        (x1 + slack, y1 + slack),
        (x0 - slack, y1 + slack),
    ] {
        b.include(text.position + Point::from_f64(x * cos - y * sin, x * sin + y * cos));
    }
    b
}

impl PadCopper {
    /// Whether drilling removes the whole land, excluding any plating on the wall.
    /// Both the slot and the land are in the unrotated pad frame.
    pub fn within_hole(&self, drill: &Drill) -> bool {
        if drill.diameter <= 0 {
            return false;
        }
        // A slot is a line segment swept by a disc. A smaller disc fits exactly when
        // its centre is within the difference of the radii of that segment.
        let radius = drill.diameter as f64 / 2.0;
        let half =
            (drill.slot_length.unwrap_or(0).max(drill.diameter) - drill.diameter) as f64 / 2.0;
        let (sin, cos) = if half > 0.0 {
            finite_angle(drill.slot_rotation).to_radians().sin_cos()
        } else {
            (0.0, 1.0)
        };
        let fits = |x: f64, y: f64, r: f64| {
            let x = x - drill.offset.x as f64;
            let y = y - drill.offset.y as f64;
            let along = (x * cos + y * sin).abs();
            let across = y * cos - x * sin;
            (along - half).max(0.0).hypot(across) + r <= radius + 1e-6
        };
        let (x, y) = (self.offset.x as f64, self.offset.y as f64);
        let (w, h) = (self.size.width as f64 / 2.0, self.size.height as f64 / 2.0);
        // Rounded rectangles (including ovals) are the convex hull of four discs.
        let r = match self.shape {
            PadShape::Circle => return fits(x, y, w.max(h)),
            PadShape::Rect => 0.0,
            PadShape::Oval => w.min(h),
            PadShape::RoundRect { corner_radius } => (corner_radius.max(0) as f64).min(w.min(h)),
            _ => {
                // The slot is convex. Check all vertices of straight-edged polygons.
                // Keep curved custom copper for the renderer to clip against the drill.
                return self.polygons().iter().all(|poly| {
                    let inside = |p: Point| fits(p.x as f64, p.y as f64, 0.0);
                    inside(poly.outline.start)
                        && poly
                            .outline
                            .segments
                            .iter()
                            .all(|s| matches!(s, PathSegment::Line { to } if inside(*to)))
                });
            }
        };
        [x - (w - r), x + (w - r)].into_iter().all(|cx| {
            [y - (h - r), y + (h - r)]
                .into_iter()
                .all(|cy| fits(cx, cy, r))
        })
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
    /// The source's own id of the track, as [`Component::id`] is that of a part. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
}

impl Track {
    /// A track without a net.
    pub fn new(layer: Layer, width: Coord, shape: Shape) -> Self {
        Self {
            layer,
            width,
            shape,
            net: None,
            component: None,
            id: None,
        }
    }
}

/// A via.
///
/// The serde form also reads the `tented: [bool; 2]` key written before round 2 (`true` =
/// [`ViaMask::Covered`], `false` = an opening of the land `diameter`).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "crate::serde_util::ViaRepr"))]
pub struct Via {
    /// Center.
    pub position: Point,
    /// Copper land diameter on every spanned layer without an entry in `layer_diameters`.
    pub diameter: Coord,
    /// Drill diameter.
    pub drill: Coord,
    /// Copper layers joined.
    pub span: LayerSpan,
    /// Net.
    pub net: Option<NetId>,
    /// Solder mask on [top, bottom] (index with `side as usize`): covered, or open with a
    /// given opening diameter. Replaces `tented` (where `true` meant covered).
    pub mask: [ViaMask; 2],
    /// Land diameters that differ from `diameter` on specific copper layers (KiCad custom via
    /// padstacks, Altium per-layer via stacks), at most one entry per layer, in any order. A
    /// value at or below `drill` means the via has no annular land on that layer (KiCad's
    /// unused-layer removal): only the plated barrel crosses it. Empty for a uniform via.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub layer_diameters: Vec<(Layer, Coord)>,
    /// What closes the hole besides the solder mask artwork: fill, cap, plugs, covers.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "ViaProtection::is_none")
    )]
    pub protection: ViaProtection,
    /// The part it belongs to, for a via of a footprint.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub component: Option<ComponentId>,
    /// The source's own id of the via, as [`Component::id`] is that of a part. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
}

impl Via {
    /// A via through the whole board without a net, tented on both sides. `diameter` is that of the land.
    pub fn new(position: Point, diameter: Coord, drill: Coord) -> Self {
        Self {
            position,
            diameter,
            drill,
            span: LayerSpan::THROUGH,
            net: None,
            mask: [ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        }
    }

    /// The land diameter on `layer`: `None` when the via does not span that copper layer,
    /// otherwise the `layer_diameters` entry for it or `diameter`. A result `<= drill` means
    /// no annular land there (only the barrel).
    pub fn diameter_on(&self, layer: Layer) -> Option<Coord> {
        if !self.span.contains(layer) {
            return None;
        }
        Some(
            self.layer_diameters
                .iter()
                .find(|(l, _)| *l == layer)
                .map_or(self.diameter, |(_, d)| *d),
        )
    }

    /// The annular land diameter on copper `layer`: [`Via::diameter_on`] when it is larger
    /// than the drill, `None` where the via has no land (outside its span, or a removed
    /// unused-layer land). The one rule the 2D copper layers and the 3D foils share.
    pub fn land_on(&self, layer: Layer) -> Option<Coord> {
        self.diameter_on(layer).filter(|&d| d > self.drill)
    }

    /// The diameter of the solder mask opening on `side`, or `None` when the mask covers the
    /// via there.
    pub fn mask_opening(&self, side: Side) -> Option<Coord> {
        match self.mask[side as usize] {
            ViaMask::Covered => None,
            ViaMask::Open { diameter } => Some(diameter),
        }
    }

    /// Whether the solder mask covers the via on `side` (it is tented).
    pub fn tented(&self, side: Side) -> bool {
        self.mask_opening(side).is_none()
    }

    /// The IPC-4761 type of the via, from its [`Via::protection`] and the mask over it.
    /// `None` for an open via and for a mix the standard has no type for.
    pub fn ipc4761(&self) -> Option<Ipc4761> {
        // A side the via does not reach is `Covered` too, but nothing tents it there.
        let tented = [Side::Top, Side::Bottom]
            .map(|side| self.span.contains(Layer::outer_copper(side)) && self.tented(side));
        self.protection.ipc4761(tented)
    }
}

/// How the hole of a via is closed when the board is made, in the terms of IPC-4761. Tenting,
/// the plain solder mask over a via, is [`Via::mask`] instead.
///
/// Pairs are [top, bottom], indexed with `side as usize`. For a blind or buried via they are
/// the upper and the lower end of its span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ViaProtection {
    /// The hole is filled over its whole depth (resin, or a conductive paste).
    pub filled: bool,
    /// Copper is plated over both ends of the hole, so that a part can be soldered on it.
    pub capped: bool,
    /// Material pushed into one end of the hole closes it there without filling it.
    pub plugged: [bool; 2],
    /// A second layer of mask material lies over the via.
    pub covered: [bool; 2],
}

impl ViaProtection {
    /// Whether nothing closes the hole.
    pub fn is_none(&self) -> bool {
        *self == Self::default()
    }

    /// The protection of an IPC-4761 type. The one-sided types (`a`) do not say which side is
    /// meant; `side` does. Tenting is not part of it, see [`Ipc4761::tents`].
    pub fn from_ipc4761(kind: Ipc4761, side: Side) -> Self {
        let one = [side == Side::Top, side == Side::Bottom];
        let both = [true; 2];
        let none = Self::default();
        match kind {
            Ipc4761::Ia | Ipc4761::Ib => none,
            Ipc4761::IIa => Self {
                covered: one,
                ..none
            },
            Ipc4761::IIb => Self {
                covered: both,
                ..none
            },
            Ipc4761::IIIa => Self {
                plugged: one,
                ..none
            },
            Ipc4761::IIIb => Self {
                plugged: both,
                ..none
            },
            Ipc4761::IVa => Self {
                plugged: one,
                covered: one,
                ..none
            },
            Ipc4761::IVb => Self {
                plugged: both,
                covered: both,
                ..none
            },
            Ipc4761::V => Self {
                filled: true,
                ..none
            },
            Ipc4761::VIa => Self {
                filled: true,
                covered: one,
                ..none
            },
            Ipc4761::VIb => Self {
                filled: true,
                covered: both,
                ..none
            },
            Ipc4761::VII => Self {
                filled: true,
                capped: true,
                ..none
            },
        }
    }

    /// The IPC-4761 type of a via with this protection that solder mask covers on the
    /// `tented` sides. `None` without any protection, and for a mix that has no type. Mask
    /// over a plugged or filled via does not change its type.
    pub fn ipc4761(&self, tented: [bool; 2]) -> Option<Ipc4761> {
        let sides = |pair: [bool; 2]| pair.into_iter().filter(|&set| set).count();
        let (plugged, covered) = (sides(self.plugged), sides(self.covered));
        match (self.filled, self.capped) {
            (true, true) => (covered == 0).then_some(Ipc4761::VII),
            (true, false) => Some(match covered {
                0 => Ipc4761::V,
                1 => Ipc4761::VIa,
                _ => Ipc4761::VIb,
            }),
            // A cap needs a fill to be plated on.
            (false, true) => None,
            (false, false) if plugged > 0 => match (plugged, covered) {
                (1, 0) => Some(Ipc4761::IIIa),
                (_, 0) => Some(Ipc4761::IIIb),
                _ if self.plugged != self.covered => None,
                (1, _) => Some(Ipc4761::IVa),
                _ => Some(Ipc4761::IVb),
            },
            (false, false) => match (covered, sides(tented)) {
                (0, 0) => None,
                (0, 1) => Some(Ipc4761::Ia),
                (0, _) => Some(Ipc4761::Ib),
                (1, _) => Some(Ipc4761::IIa),
                _ => Some(Ipc4761::IIb),
            },
        }
    }
}

/// The via protection types of IPC-4761. `a` is one-sided, `b` two-sided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub enum Ipc4761 {
    /// Tented on one side.
    Ia,
    /// Tented on both sides.
    Ib,
    /// Tented and covered on one side.
    IIa,
    /// Tented and covered on both sides.
    IIb,
    /// Plugged from one side.
    IIIa,
    /// Plugged from both sides.
    IIIb,
    /// Plugged and covered on one side.
    IVa,
    /// Plugged and covered on both sides.
    IVb,
    /// Filled.
    V,
    /// Filled, and covered on one side.
    VIa,
    /// Filled, and covered on both sides.
    VIb,
    /// Filled and capped.
    VII,
}

impl Ipc4761 {
    /// Every type, in the order of the standard.
    pub const ALL: [Self; 12] = [
        Self::Ia,
        Self::Ib,
        Self::IIa,
        Self::IIb,
        Self::IIIa,
        Self::IIIb,
        Self::IVa,
        Self::IVb,
        Self::V,
        Self::VIa,
        Self::VIb,
        Self::VII,
    ];

    /// The name in the standard, such as `VIb`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Ia => "Ia",
            Self::Ib => "Ib",
            Self::IIa => "IIa",
            Self::IIb => "IIb",
            Self::IIIa => "IIIa",
            Self::IIIb => "IIIb",
            Self::IVa => "IVa",
            Self::IVb => "IVb",
            Self::V => "V",
            Self::VIa => "VIa",
            Self::VIb => "VIb",
            Self::VII => "VII",
        }
    }

    /// What the type stands for, such as `Filled and capped`.
    pub fn description(self) -> &'static str {
        match self {
            Self::Ia => "Tented on one side",
            Self::Ib => "Tented on both sides",
            Self::IIa => "Tented and covered on one side",
            Self::IIb => "Tented and covered on both sides",
            Self::IIIa => "Plugged from one side",
            Self::IIIb => "Plugged from both sides",
            Self::IVa => "Plugged and covered on one side",
            Self::IVb => "Plugged and covered on both sides",
            Self::V => "Filled",
            Self::VIa => "Filled, covered on one side",
            Self::VIb => "Filled, covered on both sides",
            Self::VII => "Filled and capped",
        }
    }

    /// The type of a name, in any case. `VI` alone, as the Gerber format writes it, is
    /// [`Ipc4761::VIb`].
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("VI") {
            return Some(Self::VIb);
        }
        Self::ALL
            .into_iter()
            .find(|kind| kind.name().eq_ignore_ascii_case(name))
    }

    /// The sides, [top, bottom], that solder mask tents in this type, with `side` the one a
    /// one-sided type means.
    pub fn tents(self, side: Side) -> [bool; 2] {
        match self {
            Self::Ia | Self::IIa => [side == Side::Top, side == Side::Bottom],
            Self::Ib | Self::IIb => [true; 2],
            Self::IIIa
            | Self::IIIb
            | Self::IVa
            | Self::IVb
            | Self::V
            | Self::VIa
            | Self::VIb
            | Self::VII => [false; 2],
        }
    }
}

/// The solder mask over one side of a [`Via`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
pub enum ViaMask {
    /// The mask covers the via (tented): no opening.
    #[default]
    Covered,
    /// A round opening centred on the via.
    Open {
        /// Opening diameter, nanometres. KiCad: land diameter on that face + 2 × the effective
        /// via mask margin; Altium: the exact opening (from the land, or from the hole edge,
        /// manual or rule expansion). An opening smaller than the drill still uncovers the
        /// barrel; consumers draw exactly this circle.
        diameter: Coord,
    },
}

impl ViaMask {
    /// An opening of `land + 2 * margin`, or [`ViaMask::Covered`] when that is not positive.
    pub fn open_with_margin(land: Coord, margin: Coord) -> Self {
        let diameter = land.saturating_add(margin.saturating_mul(2));
        if diameter > 0 {
            ViaMask::Open { diameter }
        } else {
            ViaMask::Covered
        }
    }
}

/// What a keep-out restricts, in KiCad's and Altium's shared vocabulary. A `true` flag means the
/// object kind is NOT allowed inside the area or on the shape.
///
/// KiCad `(keepout (tracks not_allowed) (vias …) (pads …) (copperpour …) (footprints …))` maps
/// one to one. Altium `KEEPOUTRESTRICTIONS`: via → `vias`, track → `tracks`, copper (fills,
/// regions, polygons) → `pours`, SMD pad or TH pad → `pads`; Altium has no footprint
/// restriction (`footprints = false`), and a missing restriction field means [`KeepOut::ALL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct KeepOut {
    /// Tracks and arcs are not allowed.
    pub tracks: bool,
    /// Vias are not allowed.
    pub vias: bool,
    /// Pads are not allowed.
    pub pads: bool,
    /// Copper pours, fills and regions are not allowed.
    pub pours: bool,
    /// Footprints (components) are not allowed.
    pub footprints: bool,
}

impl KeepOut {
    /// Everything is restricted: the default for a keep-out whose source names no restriction.
    pub const ALL: KeepOut = KeepOut {
        tracks: true,
        vias: true,
        pads: true,
        pours: true,
        footprints: true,
    };
    /// Nothing is restricted: a rule area that only carries rules (KiCad `placement` areas).
    pub const NONE: KeepOut = KeepOut {
        tracks: false,
        vias: false,
        pads: false,
        pours: false,
        footprints: false,
    };
}

impl Default for KeepOut {
    /// [`KeepOut::ALL`].
    fn default() -> Self {
        Self::ALL
    }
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
    /// Holes in the drawn boundary (KiCad's second and later `polygon` of a zone): the zone
    /// covers `outline` minus these. Empty for most zones.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub holes: Vec<Contour>,
    /// The computed fill, ready to draw. Empty when the source stored no fill.
    #[cfg_attr(feature = "serde", serde(default))]
    pub fill: Vec<Polygon>,
    /// Fill priority: a higher value fills first and wins where pours overlap (KiCad's
    /// meaning; the Altium reader inverts its pour index to match).
    #[cfg_attr(feature = "serde", serde(default))]
    pub priority: i32,
    /// `Some` for a rule area or keep-out rather than copper, saying what it restricts; `None`
    /// for copper. A closed keep-out area is a `Zone` with `keepout: Some(..)` on the layer it
    /// restricts ([`Layer::KeepOut`] when it restricts every copper layer). A rule area that
    /// restricts nothing (KiCad `placement`) is `Some(KeepOut::NONE)`. Was a `bool` before
    /// round 2; the serde form still reads `true` (as [`KeepOut::ALL`]) and `false`.
    #[cfg_attr(
        feature = "serde",
        serde(default, deserialize_with = "crate::serde_util::keepout::deserialize")
    )]
    pub keepout: Option<KeepOut>,
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Name in the source, if any.
    pub name: Option<String>,
    /// The source's own id of the zone, as [`Component::id`] is that of a part. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
    /// How this area is filled, where the source says so for it alone. `None` when it says nothing: the rules of the
    /// board count.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub settings: Option<ZoneSettings>,
}

/// How a [`Zone`] of copper is filled. A value that is `None` is up to the rules of the board.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct ZoneSettings {
    /// Least distance to copper of other nets. The larger one of this and the clearances of the nets counts.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub clearance: Option<Coord>,
    /// Copper that is narrower than this is left out.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub min_width: Option<Coord>,
    /// How the pads of its net join it.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub pads: Option<PadJoin>,
    /// What becomes of parts that nothing of its net touches.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub islands: Option<Islands>,
}

/// How the pads of a net join a [`Zone`] of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum PadJoin {
    /// The copper covers them.
    Solid,
    /// A gap goes around each, with spokes across it.
    Thermal(Thermal),
    /// As [`PadJoin::Thermal`] for pads with a plated hole, and as [`PadJoin::Solid`] for the others.
    ThermalHoles(Thermal),
    /// They are kept apart like copper of another net.
    Apart,
}

/// The gap around a pad in copper of its net and the spokes across it, so that the pad can be soldered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct Thermal {
    /// Width of the gap.
    pub gap: Coord,
    /// Width of a spoke.
    pub spoke: Coord,
}

/// What becomes of the parts of a [`Zone`] that nothing of its net touches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(tag = "kind", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Islands {
    /// They are left out.
    Remove,
    /// They stay.
    Keep,
    /// Those with less than this area are left out.
    RemoveBelow {
        /// In square nanometres.
        area: i64,
    },
}

impl Zone {
    /// A copper area without a net, not filled yet.
    pub fn new(layer: Layer, outline: Contour) -> Self {
        Self {
            layer,
            net: None,
            outline,
            holes: Vec::new(),
            fill: Vec::new(),
            priority: 0,
            keepout: None,
            component: None,
            name: None,
            id: None,
            settings: None,
        }
    }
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
    #[cfg_attr(feature = "serde", serde(default))]
    pub filled: bool,
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Net, for copper graphics.
    pub net: Option<NetId>,
    /// Clear polarity: the shape erases only what was drawn BEFORE it on the same layer, in
    /// [`Board::graphics`] order (Gerber `LPC`, Altium plane voids and cut-out regions).
    /// Consumers must honour that order; later shapes draw over the cleared area again.
    #[cfg_attr(feature = "serde", serde(default))]
    pub clear: bool,
    /// `Some` when the shape is a keep-out (an open or closed keep-out line, arc or shape),
    /// saying what it restricts; it restricts `layer` (every copper layer when `layer` is
    /// [`Layer::KeepOut`]). Drawn in the keep-out style. `None` for ordinary artwork. A closed
    /// keep-out AREA is better a [`Zone`] with `keepout`.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub keepout: Option<KeepOut>,
    /// The source's own id of the drawing, as [`Component::id`] is that of a part. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
}

impl Graphic {
    pub(crate) fn adds_copper(&self, board: &Board) -> bool {
        !self.clear && self.keepout.is_none() && board.draws_copper(self.layer)
    }

    /// An outline that is not filled and belongs to no part and no net.
    pub fn new(layer: Layer, shape: Shape, stroke: Stroke) -> Self {
        Self {
            layer,
            shape,
            stroke,
            filled: false,
            component: None,
            net: None,
            clear: false,
            keepout: None,
            id: None,
        }
    }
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
    pub horizontal: HAlign,
    /// Vertical alignment inside the rectangle.
    pub vertical: VAlign,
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
    #[cfg_attr(feature = "serde", serde(default))]
    pub role: TextRole,
    /// Owning component.
    pub component: Option<ComponentId>,
    /// Knockout (inverted) text, drawn as a filled box with the glyphs removed.
    #[cfg_attr(feature = "serde", serde(default))]
    pub knockout: bool,
    /// Fixed-size knockout rectangle, when specified by the author.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub frame: Option<TextFrame>,
    /// The source's own id of the text, as [`Component::id`] is that of a part. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
}

impl BoardText {
    /// Free text that belongs to no part.
    pub fn new(layer: Layer, text: Text) -> Self {
        Self {
            layer,
            text,
            role: TextRole::default(),
            component: None,
            knockout: false,
            frame: None,
            id: None,
        }
    }
}

/// A hole that is not part of a pad or via, such as a mounting hole drawn as a hole.
///
/// The serde form also reads the `rotation` key written before round 2 (added to
/// `drill.slot_rotation`).
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(from = "crate::serde_util::HoleRepr"))]
pub struct Hole {
    /// Center.
    pub position: Point,
    /// Hole geometry. `drill.slot_rotation` is the slot direction on the board, absolute,
    /// degrees counter-clockwise (a free hole has no parent to be relative to); the outline is
    /// `drill.contour(position, 0.0)`.
    pub drill: Drill,
    /// Copper layers the hole is drilled through; `None` is a through hole (all layers).
    /// Blind and buried drill files fill it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub span: Option<LayerSpan>,
    /// How the hole is closed, where the source says so: the holes of fabrication files are
    /// the vias of the board, without lands or nets.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "ViaProtection::is_none")
    )]
    pub protection: ViaProtection,
    /// The part it belongs to, for a hole of a footprint.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub component: Option<ComponentId>,
    /// The source's own id of the hole, as [`Component::id`] is that of a part. `None` when the reader gives none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub id: Option<String>,
}

impl Hole {
    /// The pad that stands for this hole in a footprint, where every hole is one: unplated,
    /// without a number and only as large as the hole, turned like its slot. `None` when the
    /// hole is plated, does not go through the board or has no size.
    #[must_use]
    pub fn bare_pad(&self) -> Option<Pad> {
        let through = self.span.is_none_or(|span| span == LayerSpan::THROUGH);
        if self.drill.plated || !through || self.drill.diameter <= 0 {
            return None;
        }
        let width = self.drill.diameter;
        let slot_length = self.drill.slot_length.filter(|&l| l > width);
        let rotation = slot_length.map_or(0.0, |_| self.drill.slot_rotation);
        Some(Pad {
            kind: PadKind::NonPlated,
            position: self.drill.center(self.position, 0.0),
            rotation: normalize_degrees(finite_angle(rotation)),
            shape: slot_length.map_or(PadShape::Circle, |_| PadShape::Oval),
            size: Size::new(slot_length.unwrap_or(width), width),
            copper: Some(LayerSpan::THROUGH),
            mask: [true, true],
            drill: Some(Drill {
                diameter: width,
                slot_length,
                ..Drill::default()
            }),
            ..Pad::default()
        })
    }
}

#[cfg(test)]
mod model_tests {
    use super::*;
    use crate::geometry::{Text, mm};

    fn corners(pad: &PadCopper) -> Vec<Point> {
        pad.polygons()[0].outline.flatten(1.0)
    }

    #[test]
    fn a_free_hole_is_a_bare_pad_of_a_footprint() {
        let slot = Hole {
            position: Point::from_mm(2.0, 1.0),
            drill: Drill {
                diameter: mm(1.0),
                slot_length: Some(mm(3.0)),
                slot_rotation: 30.0,
                ..Drill::default()
            },
            ..Hole::default()
        };
        let pad = slot.bare_pad().expect("a slot");
        assert_eq!(
            (pad.kind, &pad.shape),
            (PadKind::NonPlated, &PadShape::Oval)
        );
        assert_eq!(pad.size, Size::new(mm(3.0), mm(1.0)));
        assert!(pad.copper_on(Layer::TOP_COPPER).is_none());
        let drill = pad.drill.expect("its hole");
        assert_eq!(
            drill.contour(pad.position, pad.rotation),
            slot.drill.contour(slot.position, 0.0)
        );
        let change = |f: fn(&mut Hole)| {
            let mut hole = slot.clone();
            f(&mut hole);
            hole.bare_pad()
        };
        // A slot that is no longer than wide is a round hole.
        let round = change(|h| h.drill.slot_length = Some(h.drill.diameter)).expect("a hole");
        assert_eq!((round.shape, round.rotation), (PadShape::Circle, 0.0));
        assert!(change(|h| h.drill.plated = true).is_none());
        assert!(change(|h| h.drill.diameter = 0).is_none());
        let blind = |h: &mut Hole| {
            h.span = Some(LayerSpan::on(Layer::TOP_COPPER));
        };
        assert!(change(blind).is_none());
    }

    #[test]
    fn every_ipc_4761_type_survives_the_round_trip() {
        for side in [Side::Top, Side::Bottom] {
            for kind in Ipc4761::ALL {
                let protection = ViaProtection::from_ipc4761(kind, side);
                assert_eq!(protection.ipc4761(kind.tents(side)), Some(kind), "{kind:?}");
                assert_eq!(Ipc4761::from_name(kind.name()), Some(kind));
                assert!(!kind.description().is_empty(), "{kind:?}");
            }
        }
        assert_eq!(Ipc4761::from_name(" vi "), Some(Ipc4761::VIb));
        assert_eq!(Ipc4761::from_name("None"), None);
    }

    #[test]
    fn protection_without_an_ipc_4761_type_has_none() {
        assert_eq!(ViaProtection::default().ipc4761([false; 2]), None);
        let capped = ViaProtection {
            capped: true,
            ..ViaProtection::default()
        };
        assert_eq!(capped.ipc4761([false; 2]), None);
        let crossed = ViaProtection {
            plugged: [true, false],
            covered: [false, true],
            ..ViaProtection::default()
        };
        assert_eq!(crossed.ipc4761([false; 2]), None);
        // Mask over a filled via leaves it filled.
        let filled = ViaProtection {
            filled: true,
            ..ViaProtection::default()
        };
        assert_eq!(filled.ipc4761([true; 2]), Some(Ipc4761::V));
    }

    #[test]
    fn a_blind_via_is_not_tented_on_the_side_it_does_not_reach() {
        let via = Via {
            position: Point::ZERO,
            diameter: 600_000,
            drill: 300_000,
            span: LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::Copper(1),
            },
            net: None,
            mask: [ViaMask::Covered; 2],
            layer_diameters: Vec::new(),
            protection: ViaProtection::default(),
            component: None,
            id: None,
        };
        assert_eq!(via.ipc4761(), Some(Ipc4761::Ia));
    }

    #[test]
    fn trapezoid_delta_width_lengthens_the_minus_x_side() {
        // The sides x = ±2 are 2.4 mm long, one 0.8 mm longer and the other as much shorter.
        let pad = PadCopper {
            shape: PadShape::Trapezoid {
                delta: Size::new(mm(0.8), 0),
            },
            size: Size::new(mm(4.0), mm(2.4)),
            offset: Point::ZERO,
        };
        assert_eq!(
            corners(&pad),
            [
                Point::from_mm(-2.0, -1.6),
                Point::from_mm(2.0, -0.8),
                Point::from_mm(2.0, 0.8),
                Point::from_mm(-2.0, 1.6),
            ]
        );
        // A positive delta.height makes the -Y side the long one.
        let pad = PadCopper {
            shape: PadShape::Trapezoid {
                delta: Size::new(0, mm(0.8)),
            },
            ..pad
        };
        assert_eq!(
            corners(&pad),
            [
                Point::from_mm(-2.4, -1.2),
                Point::from_mm(2.4, -1.2),
                Point::from_mm(1.6, 1.2),
                Point::from_mm(-1.6, 1.2),
            ]
        );
    }

    fn npth(size: f64, drill: Drill) -> Pad {
        Pad {
            kind: PadKind::NonPlated,
            size: Size::new(mm(size), mm(size)),
            copper: Some(LayerSpan::THROUGH),
            drill: Some(drill),
            ..Pad::default()
        }
    }

    #[test]
    fn unplated_pads_keep_a_land_larger_than_the_hole() {
        let round = |d: f64| Drill {
            diameter: mm(d),
            ..Drill::default()
        };
        // jetson / npth_mask_bridge_test: 6 mm land around a 3.2 mm hole.
        let pad = npth(6.0, round(3.2));
        assert!(pad.copper_on(Layer::TOP_COPPER).is_some());
        assert!(pad.copper_on(Layer::BOTTOM_COPPER).is_some());
        assert!(pad.copper_on(Layer::Silkscreen(Side::Top)).is_none());
        // The land is the hole: no copper.
        assert!(npth(3.2, round(3.2)).copper_on(Layer::TOP_COPPER).is_none());
        assert!(npth(3.0, round(3.2)).copper_on(Layer::TOP_COPPER).is_none());
        // A plated through pad of the hole's size keeps its copper (the barrel).
        let mut plated = npth(1.0, round(1.0));
        plated.kind = PadKind::ThroughHole;
        plated.drill.as_mut().unwrap().plated = true;
        assert!(plated.copper_on(Layer::TOP_COPPER).is_some());
        // An oval land that equals a slot along the pad X axis leaves nothing; turned across
        // the slot it sticks out.
        let slot = |rot: f64| Drill {
            diameter: mm(1.0),
            slot_length: Some(mm(3.0)),
            slot_rotation: rot,
            ..Drill::default()
        };
        let mut oval = npth(0.0, slot(0.0));
        oval.shape = PadShape::Oval;
        oval.size = Size::new(mm(3.0), mm(1.0));
        assert!(oval.copper_on(Layer::TOP_COPPER).is_none());
        oval.drill = Some(slot(90.0));
        assert!(oval.copper_on(Layer::TOP_COPPER).is_some());
        // A land offset from the hole sticks out.
        let mut shifted = npth(3.2, round(3.2));
        shifted.drill.as_mut().unwrap().offset = Point::from_mm(0.5, 0.0);
        assert!(shifted.copper_on(Layer::TOP_COPPER).is_some());
    }

    #[test]
    fn square_corners_and_diagonal_offsets_can_extend_beyond_a_round_drill() {
        let drill = Drill {
            diameter: mm(2.0),
            ..Drill::default()
        };
        let mut pad = npth(2.0, drill);
        pad.shape = PadShape::Rect;
        assert!(pad.copper_on(Layer::TOP_COPPER).is_some());
        pad.size = Size::new(mm(1.0), mm(1.0));
        assert!(pad.copper_on(Layer::TOP_COPPER).is_none());
        pad.shape = PadShape::Circle;
        pad.drill.as_mut().unwrap().offset = Point::from_mm(0.4, 0.4);
        assert!(pad.copper_on(Layer::TOP_COPPER).is_some());
    }

    #[test]
    fn outline_free_bounds_follow_rotated_slots_and_pad_stacks() {
        let mut board = Board::default();
        let slot = Drill {
            diameter: mm(1.0),
            slot_length: Some(mm(5.0)),
            offset: Point::from_mm(1.0, 0.0),
            ..Drill::default()
        };
        board.holes.push(Hole {
            drill: slot,
            ..Hole::default()
        });
        assert_eq!(board.bbox().min, Point::from_mm(-1.5, -0.5));
        assert_eq!(board.bbox().max, Point::from_mm(3.5, 0.5));
        board.holes.clear();
        board.pads.push(Pad {
            rotation: 90.0,
            drill: Some(slot),
            shape: PadShape::Rect,
            size: Size::new(mm(2.0), mm(4.0)),
            layer_overrides: vec![(
                Layer::TOP_COPPER,
                PadCopper {
                    shape: PadShape::Circle,
                    size: Size::new(mm(1.0), mm(1.0)),
                    offset: Point::ZERO,
                },
            )],
            ..Pad::default()
        });
        assert_eq!(board.bbox().min, Point::from_mm(-2.0, -1.5));
        assert_eq!(board.bbox().max, Point::from_mm(2.0, 3.5));
        board.vias.push(Via {
            position: Point::from_mm(10.0, 0.0),
            drill: mm(0.3),
            diameter: mm(0.6),
            span: LayerSpan::THROUGH,
            net: None,
            mask: [ViaMask::Covered; 2],
            layer_diameters: vec![(Layer::Copper(1), mm(1.4))],
            protection: ViaProtection::default(),
            component: None,
            id: None,
        });
        assert_eq!(board.bbox().max.x, mm(10.7));
    }

    #[test]
    fn component_frame_flips_bottom_parts_about_their_own_x_axis() {
        let mut c = Component {
            position: Point::from_mm(10.0, 0.0),
            rotation: 90.0,
            ..Component::default()
        };
        assert_eq!(
            c.local_to_board(Point::from_mm(1.0, 0.0)),
            Point::from_mm(10.0, 1.0)
        );
        assert_eq!(
            c.local_to_board(Point::from_mm(0.0, 1.0)),
            Point::from_mm(9.0, 0.0)
        );
        c.side = Side::Bottom;
        // position + Rz(90)·(x, −y)
        assert_eq!(
            c.local_to_board(Point::from_mm(1.0, 0.0)),
            Point::from_mm(10.0, 1.0)
        );
        assert_eq!(
            c.local_to_board(Point::from_mm(0.0, 1.0)),
            Point::from_mm(11.0, 0.0)
        );
        for side in [Side::Top, Side::Bottom] {
            c.side = side;
            c.rotation = 37.0;
            let local = Point::from_mm(1.25, -0.75);
            assert!(c.board_to_local(c.local_to_board(local)).distance(local) <= 2.0);
        }
    }

    #[test]
    fn bbox_covers_holes_and_texts_without_an_outline() {
        let mut b = Board::default();
        assert!(b.bbox().is_empty());
        assert_eq!(b.bbox().center(), Point::ZERO);
        b.holes.push(Hole {
            position: Point::from_mm(5.0, 5.0),
            drill: Drill {
                diameter: mm(2.0),
                ..Drill::default()
            },
            ..Hole::default()
        });
        let bb = b.bbox();
        assert_eq!(
            (bb.min, bb.max),
            (Point::from_mm(4.0, 4.0), Point::from_mm(6.0, 6.0))
        );
        let mut t = Board::default();
        t.texts.push(BoardText {
            layer: Layer::Silkscreen(Side::Top),
            text: Text {
                text: "X".into(),
                position: Point::from_mm(1.0, 2.0),
                rotation: 0.0,
                style: crate::geometry::TextStyle::default(),
                visible: true,
            },
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        });
        // A left/bottom-anchored text extends right and up from its anchor.
        let tb = t.bbox();
        assert!(tb.min.x < mm(1.0) && tb.min.y < mm(2.0), "{tb:?}");
        assert!(tb.max.x > mm(1.7) && tb.max.y > mm(3.2), "{tb:?}");
    }

    #[test]
    fn net_interner_agrees_with_intern_net() {
        let mut a = Board::default();
        a.intern_net("GND");
        let mut b = a.clone();
        let mut nets = NetInterner::new(&b);
        for name in ["VCC", "GND", "VCC", "SDA"] {
            assert_eq!(nets.intern(&mut b, name), Some(a.intern_net(name)));
        }
        assert_eq!(a.nets, b.nets);
        assert_eq!(nets.intern(&mut b, ""), None);
        assert_eq!(nets.get("SDA"), Some(2));
        assert_eq!(b.nets.len(), 3);
    }

    #[test]
    fn flattened_region_answers_like_the_region() {
        let region = StackRegion {
            name: "flex".into(),
            stack_name: "flex".into(),
            is_flex: true,
            polygon: Polygon {
                outline: Contour::circle(Point::ZERO, mm(5.0)),
                holes: vec![Contour::rect(
                    Point::from_mm(-1.0, -1.0),
                    Point::from_mm(1.0, 1.0),
                )],
            },
            layers: Vec::new(),
            materials: Vec::new(),
            top: 0,
            bottom: 0,
        };
        let flat = region.flattened();
        for (x, y, inside) in [
            (0.0, 0.0, false),
            (3.0, 0.0, true),
            (6.0, 0.0, false),
            (3.6, 3.6, false),
        ] {
            let p = Point::from_mm(x, y);
            assert_eq!(flat.contains_point(p), inside, "{x} {y}");
            assert_eq!(region.contains_point(p), inside, "{x} {y}");
        }
    }

    #[test]
    fn via_lands_and_mask_openings_per_layer_and_side() {
        let v = Via {
            position: Point::ZERO,
            diameter: mm(0.6),
            drill: mm(0.3),
            span: LayerSpan {
                from: Layer::TOP_COPPER,
                to: Layer::Copper(2),
            },
            net: None,
            mask: [
                ViaMask::open_with_margin(mm(0.3), mm(0.03)),
                ViaMask::Covered,
            ],
            layer_diameters: vec![(Layer::Copper(1), mm(0.3))],
            protection: ViaProtection::default(),
            component: None,
            id: None,
        };
        assert_eq!(v.diameter_on(Layer::TOP_COPPER), Some(mm(0.6)));
        assert_eq!(v.diameter_on(Layer::Copper(1)), Some(mm(0.3)));
        assert_eq!(v.diameter_on(Layer::BOTTOM_COPPER), None);
        // A land no larger than the drill is no land (unused-layer removal).
        assert_eq!(v.land_on(Layer::TOP_COPPER), Some(mm(0.6)));
        assert_eq!(v.land_on(Layer::Copper(1)), None);
        assert_eq!(v.land_on(Layer::BOTTOM_COPPER), None);
        assert_eq!(v.mask_opening(Side::Top), Some(mm(0.36)));
        assert!(!v.tented(Side::Top) && v.tented(Side::Bottom));
        assert_eq!(
            ViaMask::open_with_margin(mm(0.3), -mm(0.2)),
            ViaMask::Covered
        );
    }

    #[test]
    fn a_mask_opening_grows_by_the_margin_and_a_closed_mask_has_none() {
        let mut pad = Pad {
            position: Point::from_mm(5.0, 5.0),
            shape: PadShape::Rect,
            size: Size::new(mm(2.0), mm(1.0)),
            mask: [true, false],
            ..Pad::default()
        };
        assert_eq!(pad.own_copper(), pad.surface_geometry(Side::Top));
        let around = |w: f64, h: f64| {
            let half = Point::from_mm(w / 2.0, h / 2.0);
            BBox::from_iter([pad.position - half, pad.position + half])
        };
        let (own, open) = (around(2.0, 1.0), around(2.2, 1.2));
        assert_eq!(pad.copper_bbox(), own);
        assert_eq!(pad.mask_polygons(Side::Top)[0].outline.bbox(), own);
        pad.mask_margin = Some(mm(0.1));
        assert_eq!(pad.mask_polygons(Side::Top)[0].outline.bbox(), open);
        assert_eq!(pad.mask_polygons(Side::Bottom), []);
        assert_eq!(pad.copper_bbox(), own);
    }

    #[test]
    fn an_embedded_model_is_placed_like_one_from_a_file() {
        let data: Arc<[u8]> = b"ISO-10303-21;"[..].into();
        let model = Model3d::embedded("a.step", ModelFormat::Step, data.clone());
        let name = "a.step".to_owned();
        let of_file = Model3d {
            source: ModelSource::Embedded { name, data },
            ..Model3d::from_path("a.step")
        };
        assert_eq!(model, of_file);
    }

    /// KP6-2: a plated pad whose outer land was removed keeps its full mask opening, while
    /// its copper there is the bare hole. A real land override still shapes the opening.
    #[test]
    fn mask_geometry_ignores_a_removed_outer_land() {
        let drill = Drill {
            diameter: mm(1.0),
            slot_length: None,
            slot_rotation: 0.0,
            offset: Point::ZERO,
            plated: true,
        };
        let hole = PadCopper {
            shape: PadShape::Circle,
            size: Size::new(mm(1.0), mm(1.0)),
            offset: Point::ZERO,
        };
        let land = PadCopper {
            shape: PadShape::Rect,
            size: Size::new(mm(1.5), mm(1.5)),
            offset: Point::ZERO,
        };
        let pad = Pad {
            kind: PadKind::ThroughHole,
            shape: PadShape::Circle,
            size: Size::new(mm(2.0), mm(2.0)),
            drill: Some(drill),
            mask: [true, true],
            layer_overrides: vec![
                (Layer::TOP_COPPER, hole.clone()),
                (Layer::BOTTOM_COPPER, land.clone()),
            ],
            ..Pad::default()
        };
        assert_eq!(pad.surface_geometry(Side::Top), hole);
        let top = pad.mask_geometry(Side::Top);
        assert_eq!(
            (top.shape, top.size, top.offset),
            (PadShape::Circle, Size::new(mm(2.0), mm(2.0)), Point::ZERO)
        );
        assert_eq!(pad.mask_geometry(Side::Bottom), land);
        // An unplated hole has no copper to remove: the opening is the pad shape as before.
        let unplated = Pad {
            kind: PadKind::NonPlated,
            drill: Some(Drill {
                plated: false,
                ..drill
            }),
            ..pad.clone()
        };
        assert_eq!(
            unplated.mask_geometry(Side::Top),
            unplated.surface_geometry(Side::Top)
        );
        // A surface pad without a hole keeps its copper shape.
        let smd = Pad {
            kind: PadKind::Smd,
            drill: None,
            ..pad
        };
        assert_eq!(smd.mask_geometry(Side::Top), hole);
    }

    #[test]
    fn paste_ratio_grows_each_axis_by_its_own_size() {
        let pad = Pad {
            shape: PadShape::Rect,
            size: Size::new(mm(2.0), mm(1.0)),
            copper: Some(LayerSpan::on(Layer::TOP_COPPER)),
            paste: [true, false],
            paste_margin: Some(-mm(0.05)),
            paste_margin_ratio: Some(-0.1),
            ..Pad::default()
        };
        let copper = pad.surface_geometry(Side::Top);
        assert_eq!(pad.paste_margins(&copper), (-mm(0.25), -mm(0.15)));
        let (mx, my) = pad.paste_margins(&copper);
        let b = pad.placed_polygons_per_axis(&copper, mx, my)[0]
            .outline
            .bbox();
        assert_eq!((b.width(), b.height()), (mm(1.5), mm(0.7)));
        assert_eq!(
            pad.paste_polygons(Side::Top),
            pad.placed_polygons_per_axis(&copper, mx, my)
        );
        assert!(
            pad.paste_polygons(Side::Bottom).is_empty(),
            "no paste below"
        );
        // Without a ratio both margins equal the absolute one and match the isotropic path.
        let plain = Pad {
            paste_margin_ratio: None,
            ..pad.clone()
        };
        assert_eq!(plain.paste_margins(&copper), (-mm(0.05), -mm(0.05)));
        assert_eq!(
            plain.placed_polygons_per_axis(&copper, -mm(0.05), -mm(0.05)),
            plain.placed_polygons(&copper, -mm(0.05))
        );
        // A pad without copper has none anywhere.
        let none = Pad {
            copper: None,
            ..pad
        };
        assert!(none.copper_on(Layer::TOP_COPPER).is_none());
    }

    fn area(polys: &[Polygon]) -> f64 {
        polys.iter().map(|p| p.outline.signed_area().abs()).sum()
    }

    /// MD2: a custom pad's mask opening and stencil aperture follow the margins.
    #[test]
    fn custom_pads_grow_and_shrink_by_their_margins() {
        let sq = Contour::rect(Point::from_mm(-1.0, -1.0), Point::from_mm(1.0, 1.0));
        let pad = Pad {
            shape: PadShape::Custom {
                polygons: vec![Polygon {
                    outline: sq,
                    holes: vec![Contour::rect(
                        Point::from_mm(-0.3, -0.3),
                        Point::from_mm(0.3, 0.3),
                    )],
                }],
            },
            size: Size::new(mm(2.0), mm(2.0)),
            mask: [true, false],
            paste: [true, false],
            mask_margin: Some(mm(0.1)),
            paste_margin: Some(-mm(0.2)),
            ..Pad::default()
        };
        let c = pad.surface_geometry(Side::Top);
        let copper = pad.placed_polygons(&c, 0);
        assert_eq!(
            copper[0].outline,
            match &pad.shape {
                PadShape::Custom { polygons } => polygons[0].outline.clone(),
                _ => unreachable!(),
            }
        );
        let mm2 = 1e12;
        let mask = pad.placed_polygons(&c, mm(0.1));
        // 2.2² outside, the 0.6 mm hole shrinks to 0.4 mm; the paste hole grows to 1 mm.
        assert!(
            (area(&mask) - 2.2 * 2.2 * mm2).abs() < 1e6,
            "{}",
            area(&mask)
        );
        assert!((mask[0].holes[0].signed_area().abs() - 0.16 * mm2).abs() < 1e6);
        let paste = pad.paste_polygons(Side::Top);
        assert!(
            (area(&paste) - 1.6 * 1.6 * mm2).abs() < 1e6,
            "{}",
            area(&paste)
        );
        assert!((paste[0].holes[0].signed_area().abs() - mm2).abs() < 1e6);
        // A hole that shrinks away closes; a piece that shrinks away is dropped.
        let closed = &pad.placed_polygons(&c, mm(0.4))[0].holes;
        assert!(closed.is_empty(), "{closed:?}");
        let gone = pad.placed_polygons(&c, -mm(1.0));
        assert!(gone.is_empty(), "{gone:?}");
    }

    /// MD5: a margin moves the chamfer cuts with the sides, and a negative one never makes
    /// the outline cross itself.
    #[test]
    fn chamfered_pads_offset_their_cuts_with_the_margin() {
        let pad = Pad {
            shape: PadShape::Chamfered {
                chamfer: mm(0.5),
                corners: [true; 4],
                corner_radius: 0,
            },
            size: Size::new(mm(1.0), mm(1.0)),
            ..Pad::default()
        };
        let c = pad.surface_geometry(Side::Top);
        let mm2 = 1e12;
        // A diamond with its vertices 0.5 mm out; shrunk by 0.1 mm they sit 0.5 - 0.1·√2 out.
        let r = 0.5 - 0.1 * std::f64::consts::SQRT_2;
        let shrunk = pad.placed_polygons(&c, -mm(0.1));
        assert!(
            (area(&shrunk) - 2.0 * r * r * mm2).abs() < 1e7,
            "{}",
            area(&shrunk)
        );
        let b = shrunk[0].outline.bbox();
        assert!((b.width() - mm(2.0 * r)).abs() <= 2, "{b:?}");
        // Grown by 0.1 mm: the sides move 0.1 mm out and the cut leg grows by 0.1·(2 − √2).
        let grown = pad.placed_polygons(&c, mm(0.1));
        let pts = grown[0].outline.flatten(1.0);
        let k = mm(0.5 + 0.1 * (2.0 - std::f64::consts::SQRT_2));
        assert!(pts.contains(&Point::new(-mm(0.6), -mm(0.6) + k)), "{pts:?}");
        // A small chamfer shrinks with the sides (no crossing).
        let small = Pad {
            shape: PadShape::Chamfered {
                chamfer: mm(0.2),
                corners: [true, false, false, false],
                corner_radius: 0,
            },
            ..pad
        };
        let c = small.surface_geometry(Side::Top);
        let a = area(&small.placed_polygons(&c, -mm(0.1)));
        let leg = 0.2 - 0.1 * (2.0 - std::f64::consts::SQRT_2);
        assert!((a - (0.64 - leg * leg / 2.0) * mm2).abs() < 1e7, "{a}");
    }

    /// D5-6 / K5-8: the corners of a chamfered pad that are not cut keep their radius, and a
    /// margin grows the radius like a round rectangle's.
    #[test]
    fn chamfered_pads_round_their_uncut_corners() {
        let pad = Pad {
            shape: PadShape::Chamfered {
                chamfer: mm(0.4),
                corners: [true, false, false, false],
                corner_radius: mm(0.5),
            },
            size: Size::new(mm(2.0), mm(2.0)),
            ..Pad::default()
        };
        let c = pad.surface_geometry(Side::Top);
        let mm2 = 1e12;
        let rounded = |r: f64| r * r * (1.0 - std::f64::consts::FRAC_PI_4);
        let copper = pad.placed_polygons(&c, 0);
        assert_eq!(copper.len(), 1);
        let arcs = copper[0]
            .outline
            .segments
            .iter()
            .filter(|s| matches!(s, PathSegment::Arc { .. }))
            .count();
        assert_eq!(arcs, 3, "{:?}", copper[0].outline);
        let want = 4.0 - 3.0 * rounded(0.5) - 0.4 * 0.4 / 2.0;
        let a = area(&copper);
        assert!((a - want * mm2).abs() < 3e9, "{a} vs {}", want * mm2);
        // The top-left corner is the cut one: (-1, 1 - 0.4) and (-1 + 0.4, 1) are vertices.
        let pts = copper[0].outline.flatten(1.0);
        assert!(pts.contains(&Point::from_mm(-1.0, 0.6)), "{pts:?}");
        assert!(pts.contains(&Point::from_mm(-0.6, 1.0)), "{pts:?}");
        // (Areas are of the outline flattened within 1 µm.)
        // Grown by 0.1 mm: radius 0.6, cut leg 0.4 + 0.1·(2 − √2).
        let grown = pad.placed_polygons(&c, mm(0.1));
        let k = 0.4 + 0.1 * (2.0 - std::f64::consts::SQRT_2);
        let want = 2.2 * 2.2 - 3.0 * rounded(0.6) - k * k / 2.0;
        let a = area(&grown);
        assert!((a - want * mm2).abs() < 3e9, "{a} vs {}", want * mm2);
        // Without a radius nothing changes: square uncut corners.
        let square = Pad {
            shape: PadShape::Chamfered {
                chamfer: mm(0.4),
                corners: [true, false, false, false],
                corner_radius: 0,
            },
            ..pad
        };
        let c = square.surface_geometry(Side::Top);
        let a = area(&square.placed_polygons(&c, 0));
        assert!((a - (4.0 - 0.08) * mm2).abs() < 1e7, "{a}");
    }

    /// MD6: without an outline the box covers custom-pad copper, half stroke widths and an
    /// estimate of each text.
    #[test]
    fn bbox_covers_custom_pads_strokes_and_text_extents() {
        let mut b = Board::default();
        b.pads.push(Pad {
            position: Point::from_mm(10.0, 0.0),
            shape: PadShape::Custom {
                polygons: vec![Polygon::simple(Contour::rect(
                    Point::from_mm(-0.5, -0.5),
                    Point::from_mm(3.0, 0.5),
                ))],
            },
            size: Size::new(mm(1.0), mm(1.0)),
            ..Pad::default()
        });
        let bb = b.bbox();
        assert_eq!((bb.min.x, bb.max.x), (mm(9.5), mm(13.0)));
        b.tracks.push(Track {
            layer: Layer::TOP_COPPER,
            width: mm(1.0),
            shape: Shape::Line {
                start: Point::from_mm(0.0, 0.0),
                end: Point::from_mm(5.0, 0.0),
            },
            net: None,
            component: None,
            id: None,
        });
        let bb = b.bbox();
        assert_eq!(bb.min.x, -mm(0.5));
        let mut t = Board::default();
        t.texts.push(BoardText {
            layer: Layer::Silkscreen(Side::Top),
            text: Text {
                text: "ABCDEFGHIJ".into(),
                position: Point::ZERO,
                rotation: 90.0,
                style: crate::geometry::TextStyle {
                    height: mm(1.0),
                    h_align: HAlign::Left,
                    ..crate::geometry::TextStyle::default()
                },
                visible: true,
            },
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        });
        // Ten stroke-font characters of 0.6 mm, turned to run up from the anchor.
        let bb = t.bbox();
        assert!(bb.max.y >= mm(6.0) && bb.min.y < 0, "{bb:?}");
        assert!(bb.width() >= mm(1.0) && bb.width() < mm(2.0), "{bb:?}");
    }

    /// M4-1: a hidden text is not drawn, so it does not widen the box of a board without an
    /// outline (a footprint with a long hidden description field).
    #[test]
    fn bbox_skips_hidden_texts() {
        let text = |s: &str, x: f64, visible: bool| BoardText {
            layer: Layer::Fabrication(Side::Top),
            text: Text {
                text: s.into(),
                position: Point::from_mm(x, 0.0),
                rotation: 0.0,
                style: crate::geometry::TextStyle::default(),
                visible,
            },
            role: TextRole::Plain,
            component: None,
            knockout: false,
            frame: None,
            id: None,
        };
        let mut b = Board::default();
        b.texts.push(text("R1", 0.0, true));
        let visible = b.bbox();
        b.texts
            .push(text(&"a long hidden description ".repeat(8), -50.0, false));
        assert_eq!(b.bbox(), visible);
        b.texts.clear();
        b.texts.push(text("hidden", 0.0, false));
        assert!(b.bbox().is_empty(), "{:?}", b.bbox());
    }

    /// S3-15: compressed model files name the format they hold.
    #[test]
    fn model_formats_name_only_what_loaders_read() {
        for (path, format) in [
            ("a/b.STEP", ModelFormat::Step),
            ("b.stp", ModelFormat::Step),
            ("b.IGS", ModelFormat::Iges),
            ("b.iges", ModelFormat::Iges),
            ("b.wrl", ModelFormat::Wrl),
            ("b.VRML", ModelFormat::Wrl),
            ("b.glb", ModelFormat::Gltf),
            ("b.stl", ModelFormat::Stl),
            ("b.obj", ModelFormat::Obj),
            ("b.stpz", ModelFormat::Step),
            ("b.WRZ", ModelFormat::Wrl),
            ("b", ModelFormat::Unknown),
        ] {
            assert_eq!(ModelFormat::from_path(path), format, "{path}");
        }
        assert_eq!(Model3d::from_path("x.stpz").format, ModelFormat::Step);
    }
}

#[cfg(all(test, feature = "serde"))]
mod tests {
    use super::*;

    /// M4-8: placements that share one embedded model buffer share one again after reading.
    #[test]
    fn embedded_models_stay_shared_through_json() {
        let model = |data: &Arc<[u8]>| Model3d {
            source: ModelSource::Embedded {
                name: "part.step".into(),
                data: Arc::clone(data),
            },
            ..Model3d::from_path("part.step")
        };
        let shared: Arc<[u8]> = Arc::from(&b"ISO-10303-21; shared"[..]);
        let other: Arc<[u8]> = Arc::from(&b"ISO-10303-21; other"[..]);
        let mut board = Board::default();
        for data in [&shared, &shared, &shared, &other] {
            board.components.push(Component {
                models: vec![model(data)],
                ..Component::default()
            });
        }
        let json = serde_json::to_string(&board).unwrap();
        let encoded = crate::base64::encode(&shared);
        assert_eq!(json.matches(&encoded).count(), 1);
        let stored: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(stored["components"]["version"], 1);
        let mut old = stored.clone();
        old["components"] = serde_json::to_value(&board.components).unwrap();
        assert_eq!(serde_json::from_value::<Board>(old).unwrap(), board);
        for (field, value) in [
            ("version", serde_json::json!(2)),
            ("references", serde_json::json!([0, 0, 0, 42])),
            ("references", serde_json::json!([0, 0, 0])),
            ("references", serde_json::json!([0, 0, 0, 1, 1])),
        ] {
            let mut invalid = stored.clone();
            invalid["components"][field] = value;
            assert!(serde_json::from_value::<Board>(invalid).is_err(), "{field}");
        }
        let back: Board = serde_json::from_str(&json).unwrap();
        let data: Vec<&Arc<[u8]>> = back
            .components
            .iter()
            .map(|c| match &c.models[0].source {
                ModelSource::Embedded { data, .. } => data,
                _ => panic!("embedded model expected"),
            })
            .collect();
        assert!(Arc::ptr_eq(data[0], data[1]) && Arc::ptr_eq(data[0], data[2]));
        assert!(!Arc::ptr_eq(data[0], data[3]));
        assert_eq!((&data[0][..], &data[3][..]), (&shared[..], &other[..]));
    }

    /// PV-BOARD-4.8, PV-JSON-2.2: the detailed models are a set of their own. They share repeated
    /// bytes with the others in JSON, and the text of a board without any does not name them.
    #[test]
    fn models_for_analysis_are_kept_apart() {
        let model = |name: &str| Model3d {
            source: ModelSource::Embedded {
                name: name.into(),
                data: Arc::from(name.as_bytes()),
            },
            ..Model3d::from_path(name)
        };
        let plain = Component {
            models: vec![model("a.step")],
            ..Component::default()
        };
        let both = Component {
            analysis_models: vec![model("a.analysis.step"), model("a.step")],
            ..plain.clone()
        };
        assert_eq!(plain.models_of(ModelSet::Analysis), plain.models);
        assert_eq!(both.models_of(ModelSet::Rendering), plain.models);
        assert_eq!(both.models_of(ModelSet::Analysis), both.analysis_models);
        assert_eq!(both.all_models().count(), 3);

        let json = serde_json::to_string(&plain).unwrap();
        assert!(!json.contains("analysis"), "{json}");
        let board = Board {
            components: vec![both.clone(), plain, both],
            ..Board::default()
        };
        let json: serde_json::Value = serde_json::to_value(&board).unwrap();
        let references = &json["components"]["references"];
        assert_eq!(*references, serde_json::json!([0, 1, 0, 0, 0, 1, 0]));
        assert_eq!(serde_json::from_value::<Board>(json).unwrap(), board);
    }

    #[test]
    fn non_finite_angles_and_embedded_bytes_round_trip() {
        let mut board = Board::default();
        board.pads.push(Pad {
            rotation: f64::NAN,
            ..Pad::default()
        });
        board.components.push(Component {
            rotation: f64::INFINITY,
            models: vec![Model3d {
                source: ModelSource::Embedded {
                    name: "part.step".into(),
                    data: Arc::from(&b"ISO-10303-21;"[..]),
                },
                rotation: [f64::NAN, 0.0, 90.0],
                ..Model3d::from_path("part.step")
            }],
            ..Component::default()
        });
        board.graphics.push(Graphic {
            layer: Layer::BoardOutline,
            shape: Shape::Arc {
                center: Point::ZERO,
                radius: 10,
                start_angle: f64::NAN,
                sweep: f64::NEG_INFINITY,
            },
            stroke: Stroke::default(),
            filled: false,
            component: None,
            net: None,
            clear: false,
            keepout: None,
            id: None,
        });
        let json = serde_json::to_string(&board).unwrap();
        assert!(json.contains(r#""rotation":"inf""#), "{json}");
        let back: Board = serde_json::from_str(&json).unwrap();
        assert!(back.pads[0].rotation.is_nan());
        assert_eq!(
            back.components[0].rotation.to_bits(),
            f64::INFINITY.to_bits()
        );
        let r = back.components[0].models[0].rotation;
        assert!(r[0].is_nan());
        assert_eq!(
            r[1..].iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            [0.0f64.to_bits(), 90.0f64.to_bits()]
        );
        let ModelSource::Embedded { name, data } = &back.components[0].models[0].source else {
            panic!("embedded model expected");
        };
        assert_eq!(
            (name.as_str(), &data[..]),
            ("part.step", &b"ISO-10303-21;"[..])
        );
        assert!(matches!(
            back.graphics[0].shape,
            Shape::Arc { start_angle, sweep, .. }
                if start_angle.is_nan() && sweep == f64::NEG_INFINITY
        ));
        // `null`, as versions before round 1 wrote a NaN, reads as 0; a model without its
        // bytes (written before round 2) reads with empty data.
        let old = json
            .replace(r#""rotation":"NaN""#, r#""rotation":null"#)
            .replace(r#","data":"SVNPLTEwMzAzLTIxOw==""#, "");
        assert_ne!(old, json);
        let back: Board = serde_json::from_str(&old).unwrap();
        assert_eq!(back.pads[0].rotation.to_bits(), 0.0f64.to_bits());
        let ModelSource::Embedded { data, .. } = &back.components[0].models[0].source else {
            panic!("embedded model expected");
        };
        assert!(data.is_empty(), "{data:?}");
    }

    #[test]
    fn earlier_layouts_of_vias_holes_pads_and_zones_still_read() {
        let via = r#"{"position":{"x":0,"y":0},"diameter":600000,"drill":300000,
            "span":{"from":{"kind":"copper","index":0},"to":{"kind":"copper","index":255}},
            "net":null,"tented":[true,false]}"#;
        let v: Via = serde_json::from_str(via).unwrap();
        assert_eq!(
            v.mask,
            [ViaMask::Covered, ViaMask::Open { diameter: 600_000 }]
        );
        let json = serde_json::to_string(&v).unwrap();
        assert!(!json.contains("protection"), "{json}");
        assert_eq!(serde_json::from_str::<Via>(&json).unwrap(), v);
        let filled = Via {
            protection: ViaProtection::from_ipc4761(Ipc4761::VII, Side::Top),
            ..v
        };
        let json = serde_json::to_string(&filled).unwrap();
        assert_eq!(serde_json::from_str::<Via>(&json).unwrap(), filled);

        let hole = r#"{"position":{"x":0,"y":0},"rotation":30.0,
            "drill":{"diameter":1,"slot_length":5,"slot_rotation":15.0,"offset":{"x":0,"y":0},"plated":false}}"#;
        let h: Hole = serde_json::from_str(hole).unwrap();
        assert!((h.drill.slot_rotation - 45.0).abs() < 1e-12);
        assert_eq!(
            serde_json::from_str::<Hole>(&serde_json::to_string(&h).unwrap()).unwrap(),
            h
        );

        let mut pad = serde_json::to_value(Pad::default()).unwrap();
        pad["copper"] = serde_json::json!({"from":{"kind":"drill"},"to":{"kind":"drill"}});
        assert_eq!(
            serde_json::from_value::<Pad>(pad.clone()).unwrap().copper,
            None
        );
        pad["copper"] = serde_json::json!({"from":{"kind":"copper","index":0},"to":{"kind":"copper","index":0}});
        assert_eq!(
            serde_json::from_value::<Pad>(pad).unwrap().copper,
            Some(LayerSpan::on(Layer::TOP_COPPER))
        );

        let zone = Zone {
            layer: Layer::TOP_COPPER,
            net: None,
            outline: Contour::rect(Point::ZERO, Point::new(10, 10)),
            holes: Vec::new(),
            fill: Vec::new(),
            priority: 0,
            keepout: Some(KeepOut {
                vias: false,
                ..KeepOut::ALL
            }),
            component: None,
            name: None,
            id: None,
            settings: None,
        };
        let mut z = serde_json::to_value(&zone).unwrap();
        assert_eq!(serde_json::from_value::<Zone>(z.clone()).unwrap(), zone);
        z["keepout"] = serde_json::json!(true);
        assert_eq!(
            serde_json::from_value::<Zone>(z.clone()).unwrap().keepout,
            Some(KeepOut::ALL)
        );
        z["keepout"] = serde_json::json!(false);
        assert_eq!(
            serde_json::from_value::<Zone>(z.clone()).unwrap().keepout,
            None
        );
        z.as_object_mut().unwrap().remove("keepout");
        assert_eq!(serde_json::from_value::<Zone>(z).unwrap().keepout, None);
    }

    #[test]
    fn plane_identity_roundtrips_and_missing_planes_default_to_signal_copper() {
        let mut board = Board {
            copper_layer_count: 4,
            ..Board::default()
        };
        let previous = serde_json::to_value(&board).unwrap();
        assert!(previous.get("negative_planes").is_none());
        assert!(previous.get("plane_clearance").is_none());
        assert_eq!(serde_json::from_value::<Board>(previous).unwrap(), board);
        board.negative_planes.push(Layer::Copper(2));
        board.plane_clearance = Some(200_000);
        let stored = serde_json::to_value(&board).unwrap();
        assert_eq!(serde_json::from_value::<Board>(stored).unwrap(), board);
    }

    /// PV-BOARD-12.1, PV-BOARD-12.4, PV-JSON-1.5
    #[cfg(feature = "serde")]
    #[test]
    fn plating_is_saved_and_missing_plating_stays_unknown() {
        let mut board = Board::default();
        let plain = serde_json::to_string(&board).unwrap();
        assert!(!plain.contains("plat"), "{plain}");
        let read: Board = serde_json::from_str(&plain).unwrap();
        assert!(read.plated_edges.is_empty() && read.plating.is_unknown());

        board.plated_edges.push(PlatedEdge {
            contour: EdgeContour::Cutout(1),
            part: Some([Point::ZERO, Point::from_mm(1.0, 0.0)]),
            net: Some(2),
            span: LayerSpan::THROUGH,
            thickness: None,
        });
        board.plating.fill = Some(HoleFill::Conductive);
        let text = serde_json::to_string(&board).unwrap();
        assert!(
            text.contains(r#""contour":{"kind":"cutout","index":1}"#),
            "{text}"
        );
        assert_eq!(serde_json::from_str::<Board>(&text).unwrap(), board);
    }
}
