//! Boards as layered display lists.

use std::collections::HashMap;

use ecad_model::Board;
use ecad_model::board::{BoardText, Drill, Pad, PadCopper};
use ecad_model::geometry::{Contour, Dash, HAlign, Point, VAlign, normalize_degrees};
use ecad_model::layer::{Layer, Side};
use ecad_model::outline::{board_polygons, point_in_polygon};
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::{simplify::SimplifyShape, single::SingleFloatOverlay};

use crate::{
    Anchor, Bounds, DrawLayer, Drawing, HAIRLINE, Item, LayerKind, Owner, Prim, Pt, Rgba,
    contour_pts, dash_pattern, dashed, len, polygon_rings, pt, shape_prims, stroke_width,
    text_prim,
};

mod regions;

/// Display colour of a layer, after KiCad's default palette.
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
}

impl Default for BoardOptions {
    fn default() -> Self {
        Self {
            side: Side::Top,
            background: Rgba::hex(0x00_1023),
            substrate: Rgba::hex(0x0b_2a1a),
            margin: 2.0,
        }
    }
}

/// Every layer of `board`, stacked as seen from `options.side`, back to front, with drill
/// holes last. Layers with nothing on them are left out, except copper.
pub fn board_drawing(board: &Board, options: &BoardOptions) -> Drawing {
    let front = options.side;
    let back = front.flipped();
    let mut copper = board.copper_layers();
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

    let by_layer = ByLayer::new(board);
    let silk_graphics = by_layer
        .graphics
        .keys()
        .any(|l| matches!(l, Layer::Silkscreen(_)));
    let mut layers = Vec::new();
    for layer in order {
        let source = board.layers.iter().find(|i| i.layer == layer);
        let name = source
            .filter(|i| !i.name.is_empty())
            .map_or_else(|| layer_name(layer), |i| i.name.clone());
        let color = source
            .and_then(|i| i.color)
            .map_or_else(|| layer_color(layer), Rgba::from);
        let visible = layer.is_copper()
            || matches!(layer, Layer::Silkscreen(_) | Layer::BoardOutline)
            || (layer == Layer::Fabrication(front) && !silk_graphics);
        let mut dl = DrawLayer::new(layer.key(), name, kind_of(layer), color, visible);
        fill_layer(&mut dl, board, &by_layer, layer);
        regions::clip(board, layer, &mut dl);
        if layer.is_copper() && layer.side() != Some(front) {
            dl.color = dl.color.with_alpha(170);
        }
        if !dl.items.is_empty()
            || layer.is_copper()
            || board.stack_regions.iter().any(|r| r.contains_layer(layer))
        {
            layers.push(dl);
        }
    }

    let mut holes = DrawLayer::new(
        "holes",
        "Drill holes",
        LayerKind::Drill,
        Rgba::hex(0x1a_1a1a),
        true,
    );
    for (i, p) in board.pads.iter().enumerate() {
        if let Some(d) = &p.drill {
            holes.items.push(
                Item::new(Prim::Fill {
                    rings: vec![contour_pts(&d.contour(p.position, p.rotation))],
                })
                .owner(Some(Owner::Pad(i))),
            );
        }
    }
    for (i, v) in board.vias.iter().enumerate() {
        holes.items.push(
            Item::new(Prim::Circle {
                center: pt(v.position),
                radius: len(v.drill) / 2.0,
                width: 0.0,
            })
            .owner(Some(Owner::Via(i))),
        );
    }
    for h in &board.holes {
        holes.items.push(Item::new(Prim::Fill {
            rings: vec![contour_pts(&h.drill.contour(h.position, 0.0))],
        }));
    }
    if !holes.items.is_empty() {
        layers.push(holes);
    }

    let area = board_area(board);
    let substrate =
        (!area.is_empty()).then(|| (area.iter().flatten().cloned().collect(), options.substrate));
    let mut frame = Bounds::EMPTY;
    let bb = board.bbox();
    if bb.is_empty() {
        for l in &layers {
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
    Drawing {
        targets: board_targets(board, &layers, front),
        layers,
        frame: frame.expand(options.margin),
        background: options.background,
        substrate,
        substrate_regions: regions::laminates(board, &area),
        mirrored: front == Side::Bottom,
        images: Vec::new(),
    }
}

/// The board area as non-overlapping shapes (outline ring first, then its holes): every
/// outline minus the cut-outs directly inside it, islands inside cut-outs included, united
/// (`ecad_model::outline::board_polygons`). Empty when the board has no outline.
pub fn board_area(board: &Board) -> Vec<Vec<Vec<Pt>>> {
    let mut rings: Vec<Vec<[f64; 2]>> = Vec::new();
    for polygon in board_polygons(&board.outlines, &board.cutouts) {
        let f64s = |c: &ecad_model::geometry::Contour| -> Vec<[f64; 2]> {
            contour_pts(c).iter().map(|p| p.map(f64::from)).collect()
        };
        let holes: Vec<_> = polygon.holes.iter().map(f64s).collect();
        for shape in
            vec![f64s(&polygon.outline)].overlay(&holes, OverlayRule::Difference, FillRule::EvenOdd)
        {
            rings.extend(shape);
        }
    }
    rings
        .simplify_shape(FillRule::Positive)
        .into_iter()
        .map(|shape| {
            shape
                .into_iter()
                .map(|r| r.into_iter().map(|p| p.map(|v| v as f32)).collect())
                .collect()
        })
        .collect()
}

// A footprint's authored courtyard takes priority over its silk/fab body.
// Union in the placed pad polygons and drilled holes, but never field text.
fn board_targets(board: &Board, layers: &[DrawLayer], front: Side) -> crate::SelectionTargets {
    let mut result = crate::SelectionTargets::default();
    let mut boxes = vec![(Bounds::EMPTY, Bounds::EMPTY, Bounds::EMPTY); board.components.len()];
    for (i, pad) in board.pads.iter().enumerate() {
        let mount = pad
            .component
            .and_then(|id| board.components.get(id))
            .map(|c| c.side)
            .or_else(|| {
                pad.copper
                    .and_then(|c| (c.from == c.to).then(|| c.from.side()))
                    .flatten()
            });
        if mount.is_some_and(|side| side != front) {
            result.opposite.insert(Owner::Pad(i));
        }
    }
    for layer in layers {
        for item in &layer.items {
            match item.owner {
                Some(Owner::Component(i)) if !matches!(item.prim, Prim::Text { .. }) => {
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
        if board.components[i].side != front {
            result.opposite.insert(Owner::Component(i));
        }
    }
    result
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
    /// the plane, and around every free hole that crosses the layer. Each is the hole grown
    /// radially by [`PLANE_CLEARANCE`] (slots grow both ways).
    pub antipads: Vec<Contour>,
}

/// The plane and antipads of `layer`, or `None` when it is not a negative plane
/// ([`is_negative_plane`]).
///
/// A pad or via is connected to the plane (and gets no antipad) when it has a net and that
/// net is the net of the highest-priority plane zone whose outline contains its position.
/// Everything else is isolated: items with no net, items outside every zone, and every
/// item when the plane has no zone (a board-area plane has no net). Free holes always are.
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
    let rings: Vec<Vec<Vec<Point>>> = zones
        .iter()
        .map(|&i| {
            let z = &board.zones[i];
            std::iter::once(&z.outline)
                .chain(&z.holes)
                .map(|c| c.flatten(PLANE_TOLERANCE))
                .collect()
        })
        .collect();
    let plane_net = |p: Point| {
        zones
            .iter()
            .zip(&rings)
            .filter(|(_, rings)| {
                rings.split_first().is_some_and(|(outline, holes)| {
                    point_in_polygon(p, outline) && !holes.iter().any(|h| point_in_polygon(p, h))
                })
            })
            .map(|(&i, _)| &board.zones[i])
            .max_by_key(|z| z.priority)
            .and_then(|z| z.net)
    };
    let connected = |net: Option<usize>, at: Point| net.is_some() && net == plane_net(at);
    let grown = |d: Drill| Drill {
        diameter: d.diameter.saturating_add(2 * PLANE_CLEARANCE),
        slot_length: d.slot_length.map(|l| l.saturating_add(2 * PLANE_CLEARANCE)),
        ..d
    };
    let mut antipads = Vec::new();
    for p in &board.pads {
        let Some(d) = p.drill.filter(|d| d.diameter > 0) else {
            continue;
        };
        if p.copper.is_some_and(|c| c.contains(layer)) && !connected(p.net, p.position) {
            antipads.push(grown(d).contour(p.position, p.rotation));
        }
    }
    for v in board.vias.iter().filter(|v| v.span.contains(layer)) {
        if !connected(v.net, v.position) {
            let r = (v.drill / 2).saturating_add(PLANE_CLEARANCE);
            antipads.push(Contour::circle(v.position, r));
        }
    }
    for h in board
        .holes
        .iter()
        .filter(|h| h.drill.diameter > 0 && h.span.is_none_or(|s| s.contains(layer)))
    {
        antipads.push(grown(h.drill).contour(h.position, 0.0));
    }
    Some(NegativePlane { zones, antipads })
}

/// Chord tolerance for the zone outlines used to find the plane net at a point, nanometres.
const PLANE_TOLERANCE: f64 = 1_000.0;

/// Draws a negative plane layer (CONTRACT D6): the plane area first (the zone outlines on
/// the layer, or the board area when there are none), then everything stored on the layer
/// and the antipads of [`negative_plane`] as clear items. No positive lands.
fn draw_negative_plane(
    dl: &mut DrawLayer,
    board: &Board,
    by_layer: &ByLayer,
    layer: Layer,
    plane: &NegativePlane,
) {
    if plane.zones.is_empty() {
        let mut area = board_area(board);
        if area.is_empty() {
            let b = board.bbox();
            if !b.is_empty() {
                let [x0, y0] = pt(b.min);
                let [x1, y1] = pt(b.max);
                area.push(vec![vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]]);
            }
        }
        for rings in area {
            dl.items.push(Item::new(Prim::Fill { rings }));
        }
    }
    for &i in &plane.zones {
        let z = &board.zones[i];
        dl.items.push(
            Item::new(Prim::Fill {
                rings: std::iter::once(&z.outline)
                    .chain(&z.holes)
                    .map(contour_pts)
                    .collect(),
            })
            .owner(Some(Owner::Zone(i)))
            .net(z.net),
        );
    }
    let clear = |dl: &mut DrawLayer, item: Item| {
        let mut item = item;
        item.clear = true;
        dl.items.push(item);
    };
    for (i, t) in on(&by_layer.tracks, &board.tracks, layer) {
        for prim in shape_prims(&t.shape, stroke_width(t.width), false) {
            clear(dl, Item::new(prim).owner(Some(Owner::Track(i))).net(t.net));
        }
    }
    for (_, g) in on(&by_layer.graphics, &board.graphics, layer) {
        if g.keepout.is_some() {
            continue;
        }
        for prim in shape_prims(&g.shape, stroke_width(g.stroke.width), g.filled) {
            clear(dl, Item::new(prim).owner(g.component.map(Owner::Component)));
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
    // Keep-out graphics restrict the plane; they are not removed copper (R4, AP16).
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
            dl.items.push(
                Item::new(Prim::Stroke {
                    points,
                    width: HAIRLINE,
                    closed: false,
                })
                .owner(owner)
                .net(net),
            );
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

fn fill_layer(dl: &mut DrawLayer, board: &Board, by_layer: &ByLayer, layer: Layer) {
    if let Some(plane) = negative_plane(board, layer) {
        draw_negative_plane(dl, board, by_layer, layer, &plane);
        return;
    }
    for (i, z) in on(&by_layer.zones, &board.zones, layer) {
        if z.keepout.is_some() || z.fill.is_empty() {
            // A keep-out or a zone saved unfilled: its outline and holes as dashed hairlines
            // (R10), so it can be seen and picked.
            let rings = std::iter::once(&z.outline)
                .chain(&z.holes)
                .map(contour_pts)
                .collect();
            keepout_style(dl, rings, Some(Owner::Zone(i)), z.net);
            continue;
        }
        for p in &z.fill {
            dl.items.push(
                Item::new(Prim::Fill {
                    rings: polygon_rings(p),
                })
                .owner(Some(Owner::Zone(i)))
                .net(z.net),
            );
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
        for prim in shape_prims(&g.shape, stroke_width(g.stroke.width), g.filled) {
            let mut item = Item::new(prim)
                .owner(g.component.map(Owner::Component))
                .net(g.net);
            item.clear = g.clear;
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
            let Some(d) = v.diameter_on(layer).filter(|&d| d > v.drill) else {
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
            let c = p.surface_geometry(side);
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
        for (i, p) in board
            .pads
            .iter()
            .enumerate()
            .filter(|(_, p)| p.has_paste(side))
        {
            let c = p.surface_geometry(side);
            // Each axis grows by the margin plus its own share of the ratio (KP18).
            let (mx, my) = p.paste_margins(&c);
            for prim in p
                .placed_polygons_per_axis(&c, mx, my)
                .iter()
                .map(|poly| Prim::Fill {
                    rings: polygon_rings(poly),
                })
            {
                dl.items.push(Item::new(prim).owner(Some(Owner::Pad(i))));
            }
        }
    }
    for (_, t) in on(&by_layer.texts, &board.texts, layer).filter(|(_, t)| t.text.visible) {
        #[cfg(feature = "liberation-fonts")]
        if let Some(ink) = crate::lettering::ink(t) {
            dl.items.extend(ink.into_iter().map(|rings| {
                Item::new(Prim::Fill { rings })
                    .owner(t.component.map(Owner::Component))
                    .color(t.text.style.color.map(Rgba::from))
            }));
            continue;
        }
        let owner = t.component.map(Owner::Component);
        let color = t.text.style.color.map(Rgba::from);
        let prim = board_text_prim(t);
        if t.knockout
            && let Some(plate) = knockout_plate(&prim)
        {
            // The plate, then the glyphs as clear items: they erase only the plate and what
            // the layer drew before it (CONTRACT D7).
            dl.items.push(Item::new(plate).owner(owner).color(color));
            let mut glyphs = Item::new(prim).owner(owner).color(color);
            glyphs.clear = true;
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
pub fn board_text_prim(t: &BoardText) -> Prim {
    let anchor = Anchor {
        h: t.text.style.h_align,
        v: t.text.style.v_align,
    };
    text_prim(
        &t.text,
        normalize_degrees(t.text.rotation) as f32,
        anchor,
        t.text.style.mirrored,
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
    p.placed_polygons(c, margin)
        .iter()
        .map(|poly| Prim::Fill {
            rings: polygon_rings(poly),
        })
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
