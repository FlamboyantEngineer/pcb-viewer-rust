//! Boards as layered display lists.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use ecad_model::Board;
use ecad_model::board::{BoardText, Drill, Pad, PadCopper, ViaProtection};
use ecad_model::geometry::{BBox, Contour, Dash, HAlign, Point, VAlign, normalize_degrees};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::outline::{board_regions, point_in_polygon};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::relate::FloatRelate;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;

use crate::{
    Anchor, Bounds, DrawLayer, Drawing, HAIRLINE, Item, LayerKind, Owner, Prim, Pt, Rgba,
    contour_pts, dash_pattern, dashed, len, polygon_rings, pt, shape_prims, stroke_width,
    tess::{fill_prims, fill_rings, narrow},
    text_prim,
};

mod pad_labels;
mod ratsnest;
mod regions;
mod turn;

pub use pad_labels::{PAD_LABELS_KEY, PadLabel, PadLabelLine, PadLabels, pad_labels};
pub use ratsnest::{JUMPERS_KEY, RATSNEST_KEY, RatsnestLines};

/// Key of the layer of drill holes.
pub const HOLES_KEY: &str = "holes";

/// Display colour of a layer: the values of KiCad's default theme, so that a board looks as it
/// does there (recorded in `THIRD-PARTY.md`).
pub fn layer_color(layer: Layer) -> Rgba {
    Rgba::hex(match layer {
        Layer::Copper(0) => 0xc8_3434,
        Layer::Copper(u8::MAX) => 0x4d_7fc4,
        Layer::Copper(n) => [
            0x7f_c87f, 0xce_7d2c, 0x4f_cbcb, 0xdb_628b, 0xa7_a5c6, 0x28_cccc,
        ][(n as usize - 1) % 6],
        Layer::Silkscreen(Side::Top) => 0xf2_eda1,
        Layer::Silkscreen(Side::Bottom) => 0xe8_b2a7,
        Layer::SolderMask(Side::Top) => 0xd8_64ff,
        Layer::SolderMask(Side::Bottom) => 0x02_ffee,
        Layer::SolderPaste(_) => 0xb4_a0a0,
        Layer::Adhesive(_) => 0x84_8484,
        Layer::Courtyard(Side::Top) => 0xff_26e2,
        Layer::Courtyard(Side::Bottom) => 0x26_e9ff,
        Layer::Fabrication(Side::Top) => 0xaf_afaf,
        Layer::Fabrication(Side::Bottom) => 0x58_5d84,
        Layer::BoardOutline => 0xd0_d2cd,
        Layer::Mechanical(_) => 0xc2_c200,
        Layer::User(_) => 0xc2_c2c2,
        Layer::KeepOut => 0xff_4040,
        Layer::Drill => 0xe3_b72e,
    })
}

/// Colour of an open plated hole, which its copper surrounds.
const HOLE: u32 = 0x1a_1a1a;
/// Colour of an open hole without plating, KiCad's: no copper has to set it off from the board.
const NON_PLATED: u32 = 0x1a_c4d2;
/// Colour of a hole filled with resin.
const FILLED: u32 = 0xb9_b4a6;
/// Colour of a filled hole with copper plated over it.
const CAPPED: u32 = 0xd8_a657;
/// Colour of a hole that only a plug closes.
const PLUGGED: u32 = 0x6f_6b63;

/// Display colour of a hole by what closes it, `None` for an open one: a drawing then has the
/// colour of the layer, or a brighter one where the hole is not plated. Solder mask over a hole
/// does not change it: the mask layers show that.
pub fn hole_color(protection: &ViaProtection) -> Option<Rgba> {
    if protection.capped {
        Some(CAPPED)
    } else if protection.filled {
        Some(FILLED)
    } else if protection.plugged != [false; 2] {
        Some(PLUGGED)
    } else {
        None
    }
    .map(Rgba::hex)
}

/// The colour of a hole that differs from the one of its layer.
fn own_hole_color(protection: ViaProtection, plated: bool) -> Option<Rgba> {
    hole_color(&protection).or_else(|| (!plated).then(|| Rgba::hex(NON_PLATED)))
}

/// A readable default name for a layer.
pub fn layer_name(layer: Layer) -> String {
    let side = |s: Side| if s == Side::Top { "Top" } else { "Bottom" };
    match layer {
        Layer::Copper(0) => "Top copper".into(),
        Layer::Copper(u8::MAX) => "Bottom copper".into(),
        Layer::Copper(n) => format!("Inner {n} copper"),
        Layer::Silkscreen(s) => format!("{} silkscreen", side(s)),
        Layer::SolderMask(s) => format!("{} solder mask", side(s)),
        Layer::SolderPaste(s) => format!("{} paste", side(s)),
        Layer::Adhesive(s) => format!("{} adhesive", side(s)),
        Layer::Courtyard(s) => format!("{} courtyard", side(s)),
        Layer::Fabrication(s) => format!("{} fabrication", side(s)),
        Layer::BoardOutline => "Board outline".into(),
        Layer::Mechanical(n) => format!("Mechanical {n}"),
        Layer::User(n) => format!("User {n}"),
        Layer::KeepOut => "Keep-out".into(),
        Layer::Drill => "Drill drawing".into(),
    }
}

fn kind_of(layer: Layer) -> LayerKind {
    match layer {
        Layer::Copper(_) => LayerKind::Copper,
        Layer::Silkscreen(_) => LayerKind::Silkscreen,
        Layer::SolderMask(_) => LayerKind::SolderMask,
        Layer::SolderPaste(_) => LayerKind::SolderPaste,
        Layer::Fabrication(_) => LayerKind::Fabrication,
        Layer::Courtyard(_) => LayerKind::Courtyard,
        Layer::BoardOutline => LayerKind::Outline,
        _ => LayerKind::Other,
    }
}

/// Options for [`board_drawing`].
#[derive(Debug, Clone, PartialEq)]
pub struct BoardOptions {
    /// The side the board is seen from; the bottom view is mirrored.
    pub side: Side,
    /// Colour behind the board.
    pub background: Rgba,
    /// Substrate colour inside the outline.
    pub substrate: Rgba,
    /// Margin around the board when framing, millimetres.
    pub margin: f32,
    /// Numbers and nets written on the pads of `side`, in a layer over all others.
    pub pad_labels: PadLabels,
    /// Draws the missing connections with such lines, and jumper wires, in layers over all others.
    /// `None` draws neither.
    pub ratsnest: Option<RatsnestLines>,
}

impl Default for BoardOptions {
    fn default() -> Self {
        Self {
            side: Side::Top,
            background: Rgba::hex(0x00_1023),
            substrate: Rgba::hex(0x0b_2a1a),
            margin: 2.0,
            pad_labels: PadLabels::None,
            ratsnest: None,
        }
    }
}

/// Every layer of `board`, stacked as seen from `options.side`, back to front, with drill
/// holes last. Layers with nothing on them are left out, except copper.
pub fn board_drawing(board: &Board, options: &BoardOptions) -> Drawing {
    draw_board(board, options, |_| {})
}

/// Like [`board_drawing`], with the drilled copper span of each item in the
/// `holes` layer, in drawing order. Pad drills pass through the whole board.
pub fn board_drawing_with_drill_spans(
    board: &Board,
    options: &BoardOptions,
) -> (Drawing, Vec<LayerSpan>) {
    let mut spans = Vec::new();
    let drawing = draw_board(board, options, |span| spans.push(span));
    (drawing, spans)
}

/// The layers `board` can show, back to front as seen from `front`.
fn stack_order(board: &Board, front: Side) -> Vec<Layer> {
    let back = front.flipped();
    let mut copper = board.copper_layers();
    // D4-5: copper that objects or plane settings name but the layer count leaves out (a
    // wrong count, a stray layer) is drawn too, in stack order.
    let named = board
        .zones
        .iter()
        .map(|z| z.layer)
        .chain(board.tracks.iter().map(|t| t.layer))
        .chain(board.graphics.iter().map(|g| g.layer))
        .chain(board.texts.iter().map(|t| t.layer))
        .chain(
            board
                .pads
                .iter()
                .flat_map(|p| p.layer_overrides.iter().map(|(l, _)| *l)),
        )
        .chain(
            board
                .pads
                .iter()
                .filter_map(|p| p.copper)
                .filter(|s| *s != LayerSpan::THROUGH)
                .flat_map(|s| [s.from, s.to]),
        )
        .chain(
            board
                .vias
                .iter()
                .filter(|v| v.span != LayerSpan::THROUGH)
                .flat_map(|v| [v.span.from, v.span.to]),
        )
        .chain(
            board
                .vias
                .iter()
                .flat_map(|v| v.layer_diameters.iter().map(|(l, _)| *l)),
        )
        .chain(board.negative_planes.iter().copied());
    for layer in named {
        if layer.is_copper() && !copper.contains(&layer) {
            copper.push(layer);
        }
    }
    copper.sort_by_key(|l| match l {
        Layer::Copper(n) => *n,
        _ => 0,
    });
    if front == Side::Top {
        copper.reverse();
    }
    let mut order: Vec<Layer> = vec![
        Layer::Silkscreen(back),
        Layer::Fabrication(back),
        Layer::Courtyard(back),
        Layer::SolderPaste(back),
        Layer::SolderMask(back),
    ];
    order.extend(copper);
    order.extend([
        Layer::SolderMask(front),
        Layer::SolderPaste(front),
        Layer::Courtyard(front),
        Layer::Fabrication(front),
        Layer::Silkscreen(front),
    ]);
    regions::order(board, front, &mut order);
    // Any other layer the board uses.
    let mut extra: Vec<Layer> = board
        .graphics
        .iter()
        .map(|g| g.layer)
        .chain(board.texts.iter().map(|t| t.layer))
        .chain(board.zones.iter().map(|z| z.layer))
        .chain(board.tracks.iter().map(|t| t.layer))
        .filter(|l| {
            matches!(
                l,
                Layer::Mechanical(_)
                    | Layer::User(_)
                    | Layer::KeepOut
                    | Layer::Drill
                    | Layer::Adhesive(_)
            )
        })
        .collect();
    extra.sort_by_key(|l| l.key());
    extra.dedup();
    order.extend(extra);
    order.push(Layer::BoardOutline);
    order
}

/// The parts of a layer's look that depend on the side the board is seen from.
struct Look {
    front: Side,
    /// The board has silkscreen artwork on either side.
    silkscreen: bool,
}

impl Look {
    fn new(board: &Board, front: Side) -> Look {
        Look {
            front,
            silkscreen: board
                .graphics
                .iter()
                .any(|g| matches!(g.layer, Layer::Silkscreen(_))),
        }
    }

    /// Whether `layer` is shown when the drawing opens.
    fn visible(&self, layer: Layer) -> bool {
        layer.is_copper()
            || matches!(layer, Layer::Silkscreen(_) | Layer::BoardOutline)
            || (layer == Layer::Fabrication(self.front) && !self.silkscreen)
    }

    /// The colour of `layer`: copper that is not in front lets what lies behind it through.
    fn color(&self, board: &Board, layer: Layer) -> Rgba {
        let color = board
            .layers
            .iter()
            .find(|i| i.layer == layer)
            .and_then(|i| i.color)
            .map_or_else(|| layer_color(layer), Rgba::from);
        if layer.is_copper() && layer.side() != Some(self.front) {
            color.with_alpha(170)
        } else {
            color
        }
    }
}

fn draw_board(board: &Board, options: &BoardOptions, mut drill: impl FnMut(LayerSpan)) -> Drawing {
    let front = options.side;
    let look = Look::new(board, front);
    let by_layer = ByLayer::new(board);
    let area = board_area(board);
    let mut layers = Vec::new();
    for layer in stack_order(board, front) {
        let name = board.source_layer_name(layer);
        let name = name.map_or_else(|| layer_name(layer), str::to_owned);
        let mut dl = DrawLayer::new(
            layer.key(),
            name,
            kind_of(layer),
            look.color(board, layer),
            look.visible(layer),
        );
        dl.layer = Some(layer);
        fill_layer(&mut dl, board, &by_layer, layer, &area);
        regions::clip(board, layer, &mut dl);
        if !dl.items.is_empty()
            || layer.is_copper()
            || board.stack_regions.iter().any(|r| r.contains_layer(layer))
        {
            layers.push(dl);
        }
    }

    let mut holes = DrawLayer::new(
        HOLES_KEY,
        "Drill holes",
        LayerKind::Drill,
        Rgba::hex(HOLE),
        true,
    );
    for (i, p) in board.pads.iter().enumerate() {
        if let Some(d) = p.drill.filter(|d| d.diameter > 0) {
            drill(LayerSpan::THROUGH);
            holes.items.push(
                Item::new(Prim::Fill {
                    rings: vec![contour_pts(
                        &finite_drill(d).contour(p.position, finite(p.rotation)),
                    )],
                })
                .color(own_hole_color(
                    ViaProtection::default(),
                    p.has_plated_hole(),
                ))
                .owner(Some(Owner::Pad(i))),
            );
        }
    }
    for (i, v) in board.vias.iter().enumerate().filter(|(_, v)| v.drill > 0) {
        drill(v.span);
        holes.items.push(
            Item::new(Prim::Circle {
                center: pt(v.position),
                radius: len(v.drill) / 2.0,
                width: 0.0,
            })
            .color(hole_color(&v.protection))
            .owner(Some(Owner::Via(i))),
        );
    }
    for h in board.holes.iter().filter(|h| h.drill.diameter > 0) {
        drill(h.span.unwrap_or_default());
        holes.items.push(
            Item::new(Prim::Fill {
                rings: vec![contour_pts(&finite_drill(h.drill).contour(h.position, 0.0))],
            })
            .color(own_hole_color(h.protection, h.drill.plated)),
        );
    }
    if !holes.items.is_empty() {
        layers.push(holes);
    }

    let substrate =
        (!area.is_empty()).then(|| (area.iter().flatten().cloned().collect(), options.substrate));
    let frame = board_frame(board, &layers, options.margin);
    let targets = board_targets(board, &layers, front);
    layers.extend(ratsnest::layers(board, options.ratsnest));
    layers.extend(pad_labels::label_layer(board, front, options.pad_labels));
    Drawing {
        targets,
        layers,
        frame,
        background: options.background,
        substrate,
        substrate_regions: regions::laminates(board, &area),
        mirrored: front == Side::Bottom,
        images: Vec::new(),
    }
}

/// The board, or without one everything drawn, with `margin` around it.
fn board_frame(board: &Board, layers: &[DrawLayer], margin: f32) -> Bounds {
    let mut frame = Bounds::EMPTY;
    let bb = board.bbox();
    if bb.is_empty() {
        // The ratsnest runs between copper that is drawn, so it adds nothing.
        for l in layers.iter().filter(|l| l.kind != LayerKind::Ratsnest) {
            frame.union(&l.bounds());
        }
    } else {
        frame.include(pt(bb.min));
        frame.include(pt(bb.max));
    }
    if frame.is_empty() {
        frame = Bounds {
            min: [0.0, 0.0],
            max: [10.0, 10.0],
        };
    }
    frame.expand(margin)
}

/// The board area in millimetres, empty without an outline. See [`board_area_with`].
pub fn board_area(board: &Board) -> Vec<Vec<Vec<Pt>>> {
    board_area_with(board, |c| {
        contour_pts(c)
            .into_iter()
            .map(|p| p.map(f64::from))
            .collect()
    })
    .into_iter()
    .map(|shape| {
        shape
            .into_iter()
            .map(|r| r.into_iter().map(|p| p.map(|v| v as f32)).collect())
            .collect()
    })
    .collect()
}

/// Material shared by the 2D substrate and 3D laminate, before drilling.
/// The caller flattens each contour at its own tolerance and origin. Each returned shape
/// starts with a counter-clockwise outline, followed by its clockwise holes.
/// Subtract each outline's direct cut-outs, preserving islands: a cut-out around a whole
/// outline leaves it solid. A cut-out in no outline can notch an edge, so subtract it from
/// every outline it crosses.
pub fn board_area_with(
    board: &Board,
    flatten: impl Fn(&Contour) -> Vec<[f64; 2]>,
) -> Vec<Vec<Vec<[f64; 2]>>> {
    if board.outlines.is_empty() {
        return Vec::new();
    }
    let regions = board_regions(&board.outlines, &board.cutouts);
    // Each cut on its own first: the lobes of one that crosses itself wind both ways, and
    // would cancel where they lie over another.
    let cutout = |i: usize| -> Vec<Vec<[f64; 2]>> {
        vec![flatten(&board.cutouts[i])]
            .simplify_shape(FillRule::NonZero)
            .into_iter()
            .flatten()
            .collect()
    };
    let mut area = Vec::new();
    for r in &regions {
        let outline = vec![flatten(&board.outlines[r.outline])];
        let holes: Vec<_> = r
            .cutouts
            .iter()
            .chain(&r.notches)
            .flat_map(|&c| cutout(c))
            .collect();
        area.extend(outline.overlay(&holes, OverlayRule::Difference, FillRule::NonZero));
    }
    if regions.len() > 1 {
        area = area.overlay(
            &Vec::<Vec<[f64; 2]>>::new(),
            OverlayRule::Union,
            FillRule::NonZero,
        );
    }
    area
}

// A footprint's authored courtyard takes priority over its silk/fab body.
// Union in the placed pad polygons and drilled holes, but never text: neither `Prim::Text`
// nor lettering drawn as fills (TrueType ink, knockout plates, D4-3).
fn board_targets(board: &Board, layers: &[DrawLayer], front: Side) -> crate::SelectionTargets {
    let mut result = crate::SelectionTargets {
        opposite: mounted_behind(board, front),
        ..crate::SelectionTargets::default()
    };
    let mut boxes = vec![(Bounds::EMPTY, Bounds::EMPTY, Bounds::EMPTY); board.components.len()];
    for (i, pad) in board.pads.iter().enumerate() {
        if let Some(c) = pad.component {
            result.members.insert(Owner::Pad(i), Owner::Component(c));
        }
    }
    for layer in layers {
        for item in &layer.items {
            match item.owner {
                Some(Owner::Component(i))
                    if !item.lettering && !matches!(item.prim, Prim::Text { .. }) =>
                {
                    if let Some((courtyard, body, _)) = boxes.get_mut(i) {
                        match layer.kind {
                            LayerKind::Courtyard => courtyard.union(&item.bounds()),
                            LayerKind::Silkscreen | LayerKind::Fabrication => {
                                body.union(&item.bounds());
                            }
                            _ => {}
                        }
                    }
                }
                Some(Owner::Pad(i))
                    if matches!(layer.kind, LayerKind::Copper | LayerKind::Drill) =>
                {
                    if let Some(index) = board.pads[i].component
                        && let Some((_, _, pads)) = boxes.get_mut(index)
                    {
                        pads.union(&item.bounds());
                    }
                }
                _ => {}
            }
        }
    }
    for (i, (courtyard, body, pads)) in boxes.into_iter().enumerate() {
        let mut bounds = if courtyard.is_empty() {
            body
        } else {
            courtyard
        };
        bounds.union(&pads);
        if bounds.is_empty() {
            bounds.include(pt(board.components[i].position));
        }
        result.bodies.insert(Owner::Component(i), bounds);
    }
    result
}

/// The components and pads mounted on the side away from `front`.
fn mounted_behind(board: &Board, front: Side) -> HashSet<Owner> {
    let pads = board.pads.iter().enumerate().filter(|(_, pad)| {
        let mount = pad
            .component
            .and_then(|id| board.components.get(id))
            .map(|c| c.side)
            .or_else(|| {
                pad.copper
                    .and_then(|c| (c.from == c.to).then(|| c.from.side()))
                    .flatten()
            });
        mount.is_some_and(|side| side != front)
    });
    let components = board.components.iter().enumerate();
    pads.map(|(i, _)| Owner::Pad(i))
        .chain(
            components
                .filter(|(_, c)| c.side != front)
                .map(|(i, _)| Owner::Component(i)),
        )
        .collect()
}

/// An angle as drawn: a non-finite one counts as 0 (CONTRACT D9).
fn finite(angle: f64) -> f64 {
    if angle.is_finite() { angle } else { 0.0 }
}

fn finite_drill(d: Drill) -> Drill {
    Drill {
        slot_rotation: finite(d.slot_rotation),
        ..d
    }
}

/// The pad with an angle that can be drawn.
fn finite_pad(p: &Pad) -> Cow<'_, Pad> {
    if p.rotation.is_finite() {
        Cow::Borrowed(p)
    } else {
        Cow::Owned(Pad {
            rotation: 0.0,
            ..p.clone()
        })
    }
}

/// Indices of a board's zones, tracks, graphics and texts by layer, built once so each layer
/// visits only its own items (in their original order).
struct ByLayer {
    zones: HashMap<Layer, Vec<usize>>,
    tracks: HashMap<Layer, Vec<usize>>,
    graphics: HashMap<Layer, Vec<usize>>,
    texts: HashMap<Layer, Vec<usize>>,
}

impl ByLayer {
    fn new(board: &Board) -> Self {
        fn bucket(layers: impl Iterator<Item = Layer>) -> HashMap<Layer, Vec<usize>> {
            let mut m: HashMap<Layer, Vec<usize>> = HashMap::new();
            for (i, l) in layers.enumerate() {
                m.entry(l).or_default().push(i);
            }
            m
        }
        Self {
            zones: bucket(board.zones.iter().map(|z| z.layer)),
            tracks: bucket(board.tracks.iter().map(|t| t.layer)),
            graphics: bucket(board.graphics.iter().map(|g| g.layer)),
            texts: bucket(board.texts.iter().map(|t| t.layer)),
        }
    }
}

/// The items of `items` on `layer`, with their indices, in their original order.
fn on<'a, T>(
    index: &'a HashMap<Layer, Vec<usize>>,
    items: &'a [T],
    layer: Layer,
) -> impl Iterator<Item = (usize, &'a T)> + 'a {
    index
        .get(&layer)
        .into_iter()
        .flatten()
        .map(move |&i| (i, &items[i]))
}

/// Radial clearance of an antipad on a negative plane beyond the hole's edge: Altium's
/// default power-plane clearance (20 mil). The model carries no per-design value.
pub const PLANE_CLEARANCE: i64 = 508_000;

/// Whether `layer` is a negative plane layer (CONTRACT D6): any copper layer listed in
/// `Board.negative_planes`. The 2D drawing and the 3D scene both use this rule.
pub fn is_negative_plane(board: &Board, layer: Layer) -> bool {
    layer.is_copper() && board.negative_planes.contains(&layer)
}

/// The plane and its voids on a negative plane layer (CONTRACT D6), computed once for
/// every view so they cannot drift apart. The copper of the layer is the plane area minus
/// everything stored on the layer (tracks, graphics, texts, which each view outlines with
/// its own tessellation) minus [`NegativePlane::antipads`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NegativePlane {
    /// Indices into `Board.zones` of the zones (not keep-outs) on the layer whose outlines
    /// make up the plane, in board order. Empty: the plane is the board area.
    pub zones: Vec<usize>,
    /// Areas removed from the plane, in board coordinates: around the drill of every
    /// drilled pad and every via whose span contains the layer and that is not connected to
    /// the plane. Each is the hole grown radially by [`PLANE_CLEARANCE`] (slots grow both
    /// ways). Free holes (`Board.holes`, which only the Gerber reader fills) get none: a
    /// Gerber plane image already holds its own antipads and thermal reliefs.
    pub antipads: Vec<Contour>,
}

/// The plane and antipads of `layer`, or `None` when it is not a negative plane
/// ([`is_negative_plane`]).
///
/// A pad or via is connected to the plane (and gets no antipad) when it has a net and that
/// net is the net of the winning plane zone at its position (see [`plane_zone_beats`]).
/// Everything else is isolated: items with no net, items outside every zone, and every
/// item when the plane has no zone (a board-area plane has no net). Free holes get no
/// antipad (see [`NegativePlane::antipads`]); the hole itself is still drilled.
pub fn negative_plane(board: &Board, layer: Layer) -> Option<NegativePlane> {
    if !is_negative_plane(board, layer) {
        return None;
    }
    let zones: Vec<usize> = board
        .zones
        .iter()
        .enumerate()
        .filter(|(_, z)| z.layer == layer && z.keepout.is_none())
        .map(|(i, _)| i)
        .collect();
    // Each zone's outline, then its holes: a point in a hole is not in the zone (KP18).
    let rings: Vec<(BBox, Vec<Vec<Point>>)> = zones
        .iter()
        .map(|&i| {
            let rings: Vec<Vec<Point>> = zone_area(&board.zones[i])
                .map(|c| c.flatten(PLANE_TOLERANCE))
                .collect();
            let mut bounds = BBox::EMPTY;
            for p in rings.first().into_iter().flatten() {
                bounds.include(*p);
            }
            (bounds, rings)
        })
        .collect();
    // Many vias can lie in one split. Compare a pair of zones only once.
    let mut winners = HashMap::new();
    let mut plane_net = |p: Point| {
        zones
            .iter()
            .zip(&rings)
            .filter(|(_, (b, rings))| {
                // The cheap box test first: most zones are far from the hole.
                (b.min.x..=b.max.x).contains(&p.x)
                    && (b.min.y..=b.max.y).contains(&p.y)
                    && rings.split_first().is_some_and(|(outline, holes)| {
                        in_outline(p, outline) && !holes.iter().any(|h| in_outline(p, h))
                    })
            })
            .map(|(&i, _)| i)
            .reduce(|i, j| {
                *winners
                    .entry((i, j))
                    .or_insert_with(|| if plane_zone_beats(board, j, i) { j } else { i })
            })
            .and_then(|i| board.zones[i].net)
    };
    let mut connected = |net: Option<usize>, at: Point| net.is_some() && net == plane_net(at);
    let grown = |d: Drill| Drill {
        diameter: d.diameter.saturating_add(2 * PLANE_CLEARANCE),
        slot_length: d.slot_length.map(|l| l.saturating_add(2 * PLANE_CLEARANCE)),
        ..d
    };
    let mut antipads = Vec::new();
    for p in &board.pads {
        let Some(d) = p.drill.filter(|d| d.diameter > 0).map(finite_drill) else {
            continue;
        };
        let rotation = finite(p.rotation);
        if p.copper.is_some_and(|c| c.contains(layer))
            && !connected(p.net, d.center(p.position, rotation))
        {
            antipads.push(grown(d).contour(p.position, rotation));
        }
    }
    for v in board.vias.iter().filter(|v| v.span.contains(layer)) {
        if !connected(v.net, v.position) {
            let r = (v.drill / 2).saturating_add(PLANE_CLEARANCE);
            antipads.push(Contour::circle(v.position, r));
        }
    }
    Some(NegativePlane { zones, antipads })
}

/// The rings of a plane zone's area: its outline, then its holes (KP18), which are not
/// part of the plane. Every view draws a [`NegativePlane`] zone from these rings by the rule
/// of [`crate::tess::resolve_fill`] (the inside of the outline by non-zero winding, less the
/// inside of every hole), and [`negative_plane`] finds the plane net at a point with the same rule.
pub fn zone_area(zone: &ecad_model::board::Zone) -> impl Iterator<Item = &Contour> {
    std::iter::once(&zone.outline).chain(&zone.holes)
}

/// Whether `p` is inside a ring by the rule every fill is drawn by: in it by the even-odd
/// rule (which also settles points on the edge), or where it winds more than once.
fn in_outline(p: Point, ring: &[Point]) -> bool {
    if point_in_polygon(p, ring) {
        return true;
    }
    let mut turns = 0i64;
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        if (a.y > p.y) != (b.y > p.y) {
            let t = (p.y as f64 - a.y as f64) / (b.y as f64 - a.y as f64);
            if (p.x as f64) < a.x as f64 + t * (b.x as f64 - a.x as f64) {
                turns += if b.y > a.y { 1 } else { -1 };
            }
        }
    }
    turns != 0
}

/// Chord tolerance for the zone outlines used to find the plane net at a point, nanometres.
const PLANE_TOLERANCE: f64 = 1_000.0;

/// Whether plane zone `j` wins over plane zone `i` on a negative plane.
/// Higher priority wins. Altium split-plane islands can have the same priority as
/// their host and occur in either order. A strictly nested island owns its copper.
/// Keep the later zone for other ties, including partial overlaps.
pub fn plane_zone_beats(board: &Board, j: usize, i: usize) -> bool {
    let zones = &board.zones;
    if zones[j].priority != zones[i].priority || i == j {
        return zones[j].priority > zones[i].priority;
    }
    // Only an earlier island can overturn the file-order fallback.
    let earlier = &zones[j.min(i)];
    let later = &zones[j.max(i)];
    let a = earlier.outline.bbox();
    let b = later.outline.bbox();
    if a.is_empty()
        || a.min.x <= b.min.x
        || a.min.y <= b.min.y
        || a.max.x >= b.max.x
        || a.max.y >= b.max.y
    {
        return j > i;
    }
    let rings = |zone| -> Vec<Vec<[f64; 2]>> {
        zone_area(zone)
            .map(|c| {
                c.flatten(PLANE_TOLERANCE)
                    .into_iter()
                    .map(|p| [p.x as f64, p.y as f64])
                    .collect()
            })
            .collect()
    };
    // Even-odd fill with an enclosing rectangle gives the host's exterior,
    // including its holes. Crossing or touching any boundary rules out a split.
    let (x0, y0) = (
        b.min.x as f64 - PLANE_TOLERANCE,
        b.min.y as f64 - PLANE_TOLERANCE,
    );
    let (x1, y1) = (
        b.max.x as f64 + PLANE_TOLERANCE,
        b.max.y as f64 + PLANE_TOLERANCE,
    );
    let mut outside = rings(later);
    outside.push(vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]);
    let nested = rings(earlier).disjoint_as::<i64>(&outside);
    if nested { j < i } else { j > i }
}

fn rings_bounds(rings: &[Vec<Pt>]) -> Bounds {
    let mut b = Bounds::EMPTY;
    rings.iter().flatten().for_each(|p| b.include(*p));
    b
}

/// The copper of every zone of a plane as simple shapes: its area less the zones of other
/// nets that win over it (D4-10: an island of another net inside the zone is not this zone's
/// copper), ending at routed edges and cut-outs as in the 3D foil. Zones that lie apart cost
/// nothing but a comparison of their boxes, and a zone that no board edge comes near is not
/// clipped.
fn plane_zone_shapes(
    board: &Board,
    plane: &NegativePlane,
    board_area: &[Vec<Vec<Pt>>],
) -> Vec<(usize, Vec<Vec<Vec<Pt>>>)> {
    struct Area {
        zone: usize,
        rings: Vec<Vec<[f64; 2]>>,
        bounds: Bounds,
    }
    let zones: Vec<Area> = plane
        .zones
        .iter()
        .map(|&zone| {
            let flat: Vec<Vec<Pt>> = zone_area(&board.zones[zone]).map(contour_pts).collect();
            let mut rings = Vec::new();
            fill_rings(&flat, &mut rings);
            Area {
                zone,
                rings,
                bounds: rings_bounds(&flat[..1]),
            }
        })
        .collect();
    let mut edge = Vec::new();
    for shape in board_area {
        fill_rings(shape, &mut edge);
    }
    let area = narrow(edge.clone());
    let on_board = |p: [f64; 2]| {
        let p = p.map(|v| v as f32);
        let around = |ring: &&Vec<Pt>| crate::point_in_ring(ring, p);
        area.iter().filter(around).count() % 2 == 1
    };
    zones
        .iter()
        .map(|z| {
            // Closed boxes, so that zones that touch still take part.
            let winners: Vec<Vec<[f64; 2]>> = zones
                .iter()
                .filter(|w| {
                    w.bounds.intersects(&z.bounds)
                        && board.zones[w.zone].net != board.zones[z.zone].net
                        && plane_zone_beats(board, w.zone, z.zone)
                })
                .flat_map(|w| w.rings.iter().cloned())
                .collect();
            // Also splits the rings into one shape per outline.
            let mut shapes = z
                .rings
                .overlay(&winners, OverlayRule::Difference, FillRule::NonZero);
            if !board.outlines.is_empty() {
                if edge_near(&edge, &z.bounds) {
                    shapes = shapes.overlay(&edge, OverlayRule::Intersect, FillRule::NonZero);
                } else if !z.rings.first().is_some_and(|r| on_board(r[0])) {
                    // Wholly beside the board, or in one of its cut-outs.
                    shapes.clear();
                }
            }
            (z.zone, shapes.into_iter().map(narrow).collect())
        })
        .collect()
}

/// Whether an edge of `rings` comes near `b`, by the boxes of the edges.
fn edge_near(rings: &[Vec<[f64; 2]>], b: &Bounds) -> bool {
    let b = b.expand(1e-3);
    rings.iter().any(|r| {
        r.iter().zip(r.iter().cycle().skip(1)).any(|(p, q)| {
            let mut e = Bounds::EMPTY;
            e.include(p.map(|v| v as f32));
            e.include(q.map(|v| v as f32));
            e.intersects(&b)
        })
    })
}

/// Draws a negative plane layer (CONTRACT D6): the plane area first (each zone on the layer
/// less the zones of other nets that win over it ([`plane_zone_beats`]), or the board area
/// when there are none), then the layer's graphics in order, then its tracks, texts and the
/// antipads of [`negative_plane`] as clear items. A graphic removes copper; a clear graphic
/// (Gerber `%LPC`) restores what earlier graphics removed, within the plane (CONTRACT D7, as
/// in the 3D plane). No positive lands. Keep-out zones and graphics are drawn in the
/// keep-out style.
fn draw_negative_plane(
    dl: &mut DrawLayer,
    board: &Board,
    by_layer: &ByLayer,
    layer: Layer,
    plane: &NegativePlane,
    board_area: &[Vec<Vec<Pt>>],
) {
    // The plane as (rings, owner, net) pieces: one simple shape each, which do not overlap
    // pieces of another net.
    type Piece = (Vec<Vec<Pt>>, Option<Owner>, Option<usize>);
    let mut pieces: Vec<Piece> = Vec::new();
    if plane.zones.is_empty() {
        let mut area = board_area.to_vec();
        if board.outlines.is_empty() {
            let b = board.bbox();
            if !b.is_empty() {
                let [x0, y0] = pt(b.min);
                let [x1, y1] = pt(b.max);
                area.push(vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]]);
            }
        }
        pieces.extend(area.into_iter().map(|rings| (rings, None, None)));
    }
    for (i, shapes) in plane_zone_shapes(board, plane, board_area) {
        let (owner, net) = (Some(Owner::Zone(i)), board.zones[i].net);
        pieces.extend(shapes.into_iter().map(|rings| (rings, owner, net)));
    }
    for (rings, owner, net) in &pieces {
        dl.items.push(
            Item::new(Prim::Fill {
                rings: rings.clone(),
            })
            .owner(*owner)
            .net(*net),
        );
    }
    let bounds: Vec<Bounds> = pieces.iter().map(|(r, ..)| rings_bounds(r)).collect();
    let clear = |dl: &mut DrawLayer, item: Item| {
        let mut item = item;
        item.clear = true;
        dl.items.push(item);
    };
    for (_, g) in on(&by_layer.graphics, &board.graphics, layer) {
        if g.keepout.is_some() {
            continue;
        }
        let owner = g.component.map(Owner::Component);
        let prims = board_graphic_prims(g);
        if g.clear {
            // D4-2: in a negative image a clear object is copper again, but only on the plane.
            let area = crate::tess::area_outline(&prims);
            if area.is_empty() {
                continue;
            }
            let reach = rings_bounds(&area);
            for ((rings, zone, net), _) in pieces
                .iter()
                .zip(&bounds)
                .filter(|(_, b)| b.intersects(&reach))
            {
                for rings in area.overlay(rings, OverlayRule::Intersect, FillRule::EvenOdd) {
                    dl.items
                        .push(Item::new(Prim::Fill { rings }).owner(*zone).net(*net));
                }
            }
        } else {
            for prim in prims {
                clear(dl, Item::new(prim).owner(owner));
            }
        }
    }
    for (i, t) in on(&by_layer.tracks, &board.tracks, layer) {
        for prim in shape_prims(&t.shape, stroke_width(t.width), false) {
            clear(dl, Item::new(prim).owner(Some(Owner::Track(i))).net(t.net));
        }
    }
    for (_, t) in on(&by_layer.texts, &board.texts, layer).filter(|(_, t)| t.text.visible) {
        clear(
            dl,
            Item::new(board_text_prim(t)).owner(t.component.map(Owner::Component)),
        );
    }
    for antipad in &plane.antipads {
        clear(
            dl,
            Item::new(Prim::Fill {
                rings: vec![contour_pts(antipad)],
            }),
        );
    }
    // Keep-outs restrict the plane; they are not removed copper (R4, AP16).
    for (i, z) in on(&by_layer.zones, &board.zones, layer) {
        if z.keepout.is_some() {
            let rings = zone_area(z).map(contour_pts).collect();
            keepout_style(dl, rings, Some(Owner::Zone(i)), z.net);
        }
    }
    for (_, g) in on(&by_layer.graphics, &board.graphics, layer) {
        if g.keepout.is_some() {
            keepout_graphic(dl, g);
        }
    }
}

/// Draws closed rings in the keep-out style: dashed [`HAIRLINE`]s, so an area that holds
/// no copper (a keep-out, a rule area, a zone saved unfilled) is seen and can be picked
/// without being taken for copper.
fn keepout_style(
    dl: &mut DrawLayer,
    rings: Vec<Vec<Pt>>,
    owner: Option<Owner>,
    net: Option<usize>,
) {
    let pattern = dash_pattern(Dash::Dash, HAIRLINE).unwrap_or_default();
    for ring in rings {
        for points in dashed(&ring, true, &pattern) {
            let mut it = Item::new(Prim::Stroke {
                points,
                width: HAIRLINE,
                closed: false,
            })
            .owner(owner)
            .net(net);
            it.keepout = true;
            dl.items.push(it);
        }
    }
}

/// A keep-out graphic (R4, AP16): the outline of the area its shape covers, as drawn with
/// its stroke and fill, in the keep-out style. It never adds or removes copper.
fn keepout_graphic(dl: &mut DrawLayer, g: &ecad_model::board::Graphic) {
    let prims = shape_prims(&g.shape, stroke_width(g.stroke.width), g.filled);
    keepout_style(
        dl,
        crate::tess::area_outline(&prims),
        g.component.map(Owner::Component),
        None,
    );
}

/// A board graphic as drawn: [`crate::graphic_prims`], with a dashed or dotted outline split
/// into its marks; fills and line-ending figures stay solid.
fn board_graphic_prims(g: &ecad_model::board::Graphic) -> Vec<Prim> {
    let width = stroke_width(g.stroke.width);
    let mut prims = Vec::new();
    for prim in crate::body_prims(&g.shape, &g.stroke, width, g.filled) {
        prims.extend(crate::dash_prim(prim, g.stroke.dash));
    }
    prims.extend(crate::ending_prims(&g.shape, &g.stroke, width));
    prims
}

fn fill_layer(
    dl: &mut DrawLayer,
    board: &Board,
    by_layer: &ByLayer,
    layer: Layer,
    area: &[Vec<Vec<Pt>>],
) {
    if let Some(plane) = negative_plane(board, layer) {
        draw_negative_plane(dl, board, by_layer, layer, &plane, area);
        return;
    }
    for (i, z) in on(&by_layer.zones, &board.zones, layer) {
        if z.keepout.is_some() || z.fill.is_empty() {
            // A keep-out or a zone saved unfilled: its outline and holes as dashed hairlines
            // (R10), so it can be seen and picked.
            let rings = zone_area(z).map(contour_pts).collect();
            keepout_style(dl, rings, Some(Owner::Zone(i)), z.net);
            continue;
        }
        for prim in z.fill.iter().flat_map(|p| fill_prims(polygon_rings(p))) {
            dl.items
                .push(Item::new(prim).owner(Some(Owner::Zone(i))).net(z.net));
        }
    }
    for (i, t) in on(&by_layer.tracks, &board.tracks, layer) {
        for prim in shape_prims(&t.shape, stroke_width(t.width), false) {
            dl.items
                .push(Item::new(prim).owner(Some(Owner::Track(i))).net(t.net));
        }
    }
    for (_, g) in on(&by_layer.graphics, &board.graphics, layer) {
        if g.keepout.is_some() {
            keepout_graphic(dl, g);
            continue;
        }
        // A zero width is a hairline, a negative one draws only the fill (R10, DR18).
        for prim in board_graphic_prims(g) {
            let mut item = Item::new(prim)
                .owner(g.component.map(Owner::Component))
                .net(g.net);
            item.clear = g.clear;
            item.rim = g.filled && matches!(item.prim, Prim::Stroke { .. });
            dl.items.push(item);
        }
    }
    if layer.is_copper() {
        for (i, p) in board.pads.iter().enumerate() {
            if let Some(c) = p.copper_on(layer) {
                for prim in pad_prims(p, &c, 0) {
                    dl.items
                        .push(Item::new(prim).owner(Some(Owner::Pad(i))).net(p.net));
                }
            }
        }
        for (i, v) in board.vias.iter().enumerate() {
            // The land on this layer (KP18: per-layer diameters); none where it is no larger
            // than the drill.
            let Some(d) = v.land_on(layer) else {
                continue;
            };
            dl.items.push(
                Item::new(Prim::Circle {
                    center: pt(v.position),
                    radius: len(d) / 2.0,
                    width: 0.0,
                })
                .owner(Some(Owner::Via(i)))
                .net(v.net),
            );
        }
    }
    if let Layer::SolderMask(side) = layer {
        for (i, p) in board
            .pads
            .iter()
            .enumerate()
            .filter(|(_, p)| p.mask_open(side))
        {
            let c = p.mask_geometry(side);
            for prim in pad_prims(p, &c, p.mask_margin.unwrap_or(0)) {
                dl.items.push(Item::new(prim).owner(Some(Owner::Pad(i))));
            }
        }
        for (i, v) in board
            .vias
            .iter()
            .enumerate()
            .filter(|(_, v)| v.span.contains(side_copper(side)))
        {
            let Some(opening) = v.mask_opening(side) else {
                continue;
            };
            dl.items.push(
                Item::new(Prim::Circle {
                    center: pt(v.position),
                    radius: len(opening) / 2.0,
                    width: 0.0,
                })
                .owner(Some(Owner::Via(i))),
            );
        }
    }
    if let Layer::SolderPaste(side) = layer {
        for (i, p) in board.pads.iter().enumerate() {
            // Each axis grows by the margin plus its own share of the ratio (KP18).
            for prim in finite_pad(p)
                .paste_polygons(side)
                .iter()
                .flat_map(|poly| fill_prims(polygon_rings(poly)))
            {
                dl.items.push(Item::new(prim).owner(Some(Owner::Pad(i))));
            }
        }
    }
    for (_, t) in on(&by_layer.texts, &board.texts, layer).filter(|(_, t)| t.text.visible) {
        #[cfg(feature = "liberation-fonts")]
        if let Some(ink) = crate::lettering::ink(t) {
            dl.items.extend(ink.into_iter().map(|rings| {
                let mut item = Item::new(Prim::Fill { rings })
                    .owner(t.component.map(Owner::Component))
                    .color(t.text.style.color.map(Rgba::from));
                item.lettering = true;
                item
            }));
            continue;
        }
        let owner = t.component.map(Owner::Component);
        let color = t.text.style.color.map(Rgba::from);
        let prim = board_text_prim(t);
        let plate = if t.knockout {
            text_frame_ring(t)
                .map(|ring| Prim::Fill { rings: vec![ring] })
                .or_else(|| knockout_plate(&prim))
        } else {
            None
        };
        if let Some(plate) = plate {
            // The plate, then the glyphs as clear items: they erase only the plate and what
            // the layer drew before it (CONTRACT D7).
            let mut plate = Item::new(plate).owner(owner).color(color);
            plate.lettering = true;
            dl.items.push(plate);
            let mut glyphs = Item::new(prim).owner(owner).color(color);
            glyphs.clear = true;
            glyphs.lettering = true;
            dl.items.push(glyphs);
            continue;
        }
        dl.items.push(Item::new(prim).owner(owner).color(color));
    }
}

/// The filled box behind knockout stroke text: the ink's box in the text's own frame, grown
/// by KiCad's knockout margin (the larger of half the pen and a ninth of the text size), then
/// turned with the text. `None` for outline-font text and for anything but `Prim::Text`.
/// The glyphs are then removed from it; the 2D drawing and the 3D silkscreen both use it.
pub fn knockout_plate(prim: &Prim) -> Option<Prim> {
    let Prim::Text {
        position,
        height,
        rotation,
        ..
    } = prim
    else {
        return None;
    };
    let mut upright = prim.clone();
    if let Prim::Text { rotation, .. } = &mut upright {
        *rotation = 0.0;
    }
    let laid = upright.stroke_text()?;
    if laid.bounds.is_empty() {
        return None;
    }
    let b = laid.bounds.expand((laid.pen / 2.0).max(height / 9.0));
    let (s, c) = rotation.to_radians().sin_cos();
    let [ox, oy] = *position;
    let ring = [b.min, [b.max[0], b.min[1]], b.max, [b.min[0], b.max[1]]]
        .map(|[x, y]| {
            let (x, y) = (x - ox, y - oy);
            [ox + x * c - y * s, oy + x * s + y * c]
        })
        .to_vec();
    Some(Prim::Fill { rings: vec![ring] })
}

/// The text primitive for a piece of board text, drawn as the model stores it: at
/// `Text.rotation`, anchored by its stored alignment, mirrored exactly when
/// `TextStyle.mirrored` says so (CONTRACT D5; readers resolve tool rules such as KiCad's
/// keep-upright). `TextStyle.metrics` only selects glyph metrics and anchor placement.
///
/// Text with a [`BoardText::frame`] sits inside the frame, whose corner is the text position:
/// anchored at the frame's alignment point (`border` in from the edge it is aligned to, or
/// the middle), turned and mirrored with the text.
pub fn board_text_prim(t: &BoardText) -> Prim {
    let mut anchor = Anchor {
        h: t.text.style.h_align,
        v: t.text.style.v_align,
    };
    let mut text = Cow::Borrowed(&t.text);
    if let Some(frame) = t.frame {
        let (w, h, border) = (
            frame.size.width as f64,
            frame.size.height as f64,
            frame.border as f64,
        );
        let x = match frame.horizontal {
            HAlign::Left => border,
            HAlign::Center => w / 2.0,
            HAlign::Right => w - border,
        };
        let y = match frame.vertical {
            VAlign::Bottom => border,
            VAlign::Middle => h / 2.0,
            VAlign::Top => h - border,
        };
        let at = frame_point(&t.text, x, y);
        let owned = text.to_mut();
        owned.position = Point::from_f64(at[0], at[1]);
        anchor = Anchor {
            h: frame.horizontal,
            v: frame.vertical,
        };
    }
    text_prim(
        &text,
        normalize_degrees(t.text.rotation) as f32,
        anchor,
        t.text.style.mirrored,
    )
}

/// A point given in a text frame's own axes (x along the text, y up, nanometres from the
/// frame corner at the text position), in board nanometres: mirrored and turned with the
/// text, as [`crate::lettering`] places the frame.
fn frame_point(text: &ecad_model::geometry::Text, x: f64, y: f64) -> [f64; 2] {
    let (sin, cos) = finite(text.rotation)
        .rem_euclid(360.0)
        .to_radians()
        .sin_cos();
    let x = if text.style.mirrored { -x } else { x };
    [
        text.position.x as f64 + cos * x - sin * y,
        text.position.y as f64 + sin * x + cos * y,
    ]
}

/// The rectangle of a text's [`BoardText::frame`] in board coordinates, or `None` without a
/// frame. A knockout text with a frame uses it as its plate.
pub fn text_frame_ring(t: &BoardText) -> Option<Vec<Pt>> {
    let frame = t.frame?;
    let (w, h) = (frame.size.width as f64, frame.size.height as f64);
    Some(
        [[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]]
            .map(|[x, y]| {
                let [bx, by] = frame_point(&t.text, x, y);
                pt(Point::from_f64(bx, by))
            })
            .to_vec(),
    )
}

fn side_copper(side: Side) -> Layer {
    if side == Side::Top {
        Layer::TOP_COPPER
    } else {
        Layer::BOTTOM_COPPER
    }
}

/// The pad's copper on one layer as fills in board coordinates, grown by `margin`
/// nanometres (for mask and paste openings).
pub fn pad_prims(p: &Pad, c: &PadCopper, margin: i64) -> Vec<Prim> {
    finite_pad(p)
        .placed_polygons(c, margin)
        .iter()
        .flat_map(|poly| fill_prims(polygon_rings(poly)))
        .collect()
}

/// Turns text so it reads left to right or bottom to top, flipping the anchor to keep the
/// text in place. Schematic sheets use it; board text is drawn at its stored angle.
pub fn readable(rotation: f64, anchor: Anchor) -> (f32, Anchor) {
    let r = normalize_degrees(rotation);
    if r > 90.0 + 1e-3 && r <= 270.0 + 1e-3 {
        let h = match anchor.h {
            HAlign::Left => HAlign::Right,
            HAlign::Right => HAlign::Left,
            HAlign::Center => HAlign::Center,
        };
        let v = match anchor.v {
            VAlign::Top => VAlign::Bottom,
            VAlign::Bottom => VAlign::Top,
            VAlign::Middle => VAlign::Middle,
        };
        ((normalize_degrees(r - 180.0)) as f32, Anchor { h, v })
    } else {
        (r as f32, anchor)
    }
}
