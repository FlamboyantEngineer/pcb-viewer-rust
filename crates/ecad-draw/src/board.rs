//! Boards as layered display lists.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use ecad_model::Board;
use ecad_model::board::{BoardText, Pad, PadCopper};
use ecad_model::geometry::{Contour, Dash, HAlign, Point, VAlign, finite_angle, normalize_degrees};
use ecad_model::layer::{Layer, LayerSpan, Side};
use ecad_model::outline::board_regions;
use i_overlay::core::{fill_rule::FillRule, overlay_rule::OverlayRule};
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;

use crate::lettering::{Fonts, ink_with, text_ink_with};
use crate::{
    Anchor, Bounds, DrawLayer, Drawing, HAIRLINE, Item, LayerKind, Owner, Prim, Pt, Rgba,
    contour_pts, dash_pattern, dashed, len, polygon_rings, pt, shape_prims, stroke_width,
    tess::{fill_prims, fill_rings, narrow},
    text_prim, turned,
};

mod colors;
mod edge_plating;
mod pad_labels;
mod ratsnest;
mod regions;
mod turn;

pub use colors::{BoardColors, hole_color, layer_color};
pub use ecad_model::plane::{
    NegativePlane, PLANE_CLEARANCE, is_negative_plane, negative_plane, plane_zone_beats, zone_area,
};
pub use edge_plating::{EDGE_PLATING_KEY, EdgePlating, PlatingPlace, edge_plating};
pub use pad_labels::{PAD_LABELS_KEY, PadLabel, PadLabelLine, PadLabels, pad_labels};
pub use ratsnest::{JUMPERS_KEY, RATSNEST_KEY, RatsnestLines};

/// Key of the layer of drill holes.
pub const HOLES_KEY: &str = "holes";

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
    /// Colours.
    pub colors: BoardColors,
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
            colors: BoardColors::kicad(),
            margin: 2.0,
            pad_labels: PadLabels::None,
            ratsnest: None,
        }
    }
}

/// Every layer of `board`, stacked as seen from `options.side`, back to front, with plated edges
/// and drill holes last. Layers with nothing on them are left out, except copper.
pub fn board_drawing(board: &Board, options: &BoardOptions) -> Drawing {
    board_drawing_with(board, options, &Fonts::default())
}

/// [`board_drawing`] with text that is drawn as areas in the `fonts` of the host. A renderer that sets the other texts in
/// them too gives the same ones here.
pub fn board_drawing_with(board: &Board, options: &BoardOptions, fonts: &Fonts<'_>) -> Drawing {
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
            options.colors.layer(board, layer, front),
            look.visible(layer),
        );
        dl.layer = Some(layer);
        fill_layer(&mut dl, board, &by_layer, layer, &area, fonts);
        regions::clip(board, layer, &mut dl);
        if !dl.items.is_empty()
            || layer.is_copper()
            || board.stack_regions.iter().any(|r| r.contains_layer(layer))
        {
            layers.push(dl);
        }
    }

    // Under the holes, which open the plating where they cut the edge.
    if let Some(plating) = edge_plating::layer(board, &options.colors, &layers) {
        layers.push(plating);
    }

    let mut holes = DrawLayer::new(
        HOLES_KEY,
        "Drill holes",
        LayerKind::Drill,
        options.colors.hole,
        true,
    );
    for (i, p) in board.pads.iter().enumerate() {
        if let Some(d) = p.drill.filter(|d| d.diameter > 0) {
            holes.items.push(
                Item::new(Prim::Fill {
                    rings: vec![contour_pts(&d.contour(p.position, p.rotation))],
                })
                .owner(Some(Owner::Pad(i))),
            );
        }
    }
    for (i, v) in board.vias.iter().enumerate().filter(|(_, v)| v.drill > 0) {
        holes.items.push(
            Item::new(Prim::Circle {
                center: pt(v.position),
                radius: len(v.drill) / 2.0,
                width: 0.0,
            })
            .owner(Some(Owner::Via(i))),
        );
    }
    let free = board.holes.iter().enumerate();
    for (i, h) in free.filter(|(_, h)| h.drill.diameter > 0) {
        holes.items.push(
            Item::new(Prim::Fill {
                rings: vec![contour_pts(&h.drill.contour(h.position, 0.0))],
            })
            .owner(Some(Owner::Hole(i))),
        );
    }
    color_holes(&mut holes, board, &options.colors);
    if !holes.items.is_empty() {
        layers.push(holes);
    }

    let substrate = (!area.is_empty()).then(|| {
        (
            area.iter().flatten().cloned().collect(),
            options.colors.substrate,
        )
    });
    let frame = board_frame(board, &layers, options.margin);
    let targets = board_targets(board, &layers, front);
    layers.extend(ratsnest::layers(board, options.ratsnest));
    layers.extend(pad_labels::label_layer(board, options));
    Drawing {
        targets,
        layers,
        frame,
        background: options.colors.background,
        substrate,
        substrate_regions: regions::laminates(board, &area, options.colors.flex),
        mirrored: front == Side::Bottom,
        images: Vec::new(),
    }
}

/// The layers `board` can show, back to front as seen from `front`.
fn stack_order(board: &Board, front: Side) -> Vec<Layer> {
    let back = front.flipped();
    // The layers with artwork, each once.
    let mut used: Vec<Layer> = Vec::new();
    let artwork = (board.zones.iter().map(|z| z.layer))
        .chain(board.tracks.iter().map(|t| t.layer))
        .chain(board.graphics.iter().map(|g| g.layer))
        .chain(board.texts.iter().map(|t| t.layer));
    for layer in artwork {
        if !used.contains(&layer) {
            used.push(layer);
        }
    }
    let mut copper = board.copper_layers();
    // D4-5: copper that objects or plane settings name but the layer count leaves out (a
    // wrong count, a stray layer) is drawn too, in stack order.
    let named = used
        .iter()
        .copied()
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
    used.retain(|l| {
        matches!(
            l,
            Layer::Mechanical(_)
                | Layer::User(_)
                | Layer::KeepOut
                | Layer::Drill
                | Layer::Adhesive(_)
        )
    });
    used.sort_by_cached_key(|l| l.key());
    order.extend(used);
    order.push(Layer::BoardOutline);
    order
}

/// What decides which layers are shown when a drawing opens.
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
}

/// Gives every hole that a pad, a via or the board owns its colour in `colors`.
fn color_holes(holes: &mut DrawLayer, board: &Board, colors: &BoardColors) {
    holes.color = colors.hole;
    for item in &mut holes.items {
        if let Some(owner) = item.owner {
            item.color = colors.own_hole(board, owner);
        }
    }
}

/// The board, or without one everything drawn, with `margin` around it.
fn board_frame(board: &Board, layers: &[DrawLayer], margin: f32) -> Bounds {
    let mut frame = Bounds::from(board.bbox());
    if frame.is_empty() {
        // The ratsnest runs between copper that is drawn, so it adds nothing.
        let drawn = layers.iter().filter(|l| l.kind != LayerKind::Ratsnest);
        frame = Bounds::around_all(drawn.map(DrawLayer::bounds));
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

/// The components mounted on the side away from `front`, and the pads that are only on that side.
fn mounted_behind(board: &Board, front: Side) -> HashSet<Owner> {
    let is_through = |pad: &Pad| {
        pad.drill.is_some_and(|d| d.diameter > 0)
            || pad.copper_on(Layer::outer_copper(front)).is_some()
    };
    let pads = board.pads.iter().enumerate().filter(|(_, pad)| {
        if is_through(pad) {
            return false;
        }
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
                bounds: Bounds::of(flat[0].iter().copied()),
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
            let e = Bounds::of([p, q].map(|p| p.map(|v| v as f32)));
            e.intersects(&b)
        })
    })
}

/// Draws a negative plane layer (CONTRACT D6): the plane area first (each zone on the layer
/// less the zones of other nets that win over it ([`plane_zone_beats`]), or the board area
/// when there are none), then the layer's graphics in order, then its tracks, texts ([`text_area`]) and the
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
    fonts: &Fonts<'_>,
) {
    // The plane as (rings, owner, net) pieces: one simple shape each, which do not overlap
    // pieces of another net.
    type Piece = (Vec<Vec<Pt>>, Option<Owner>, Option<usize>);
    let mut pieces: Vec<Piece> = Vec::new();
    if plane.zones.is_empty() {
        let mut area = board_area.to_vec();
        if board.outlines.is_empty() {
            let b = Bounds::from(board.bbox());
            if !b.is_empty() {
                area.push(vec![b.corners().to_vec()]);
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
    let bounds: Vec<Bounds> = (pieces.iter())
        .map(|(rings, ..)| Bounds::of(rings.iter().flatten().copied()))
        .collect();
    let clear = |dl: &mut DrawLayer, item: Item| {
        let mut item = item;
        item.clear = true;
        dl.items.push(item);
    };
    for (i, g) in on(&by_layer.graphics, &board.graphics, layer) {
        if g.keepout.is_some() {
            continue;
        }
        let owner = Some(graphic_owner(i, g));
        let prims = board_graphic_prims(g);
        if g.clear {
            // D4-2: in a negative image a clear object is copper again, but only on the plane.
            let area = crate::tess::area_outline(&prims);
            if area.is_empty() {
                continue;
            }
            let reach = Bounds::of(area.iter().flatten().copied());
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
    for (i, t) in on(&by_layer.texts, &board.texts, layer).filter(|(_, t)| t.text.visible) {
        for prim in text_area(t, fonts) {
            let mut item = Item::new(prim).owner(Some(text_owner(i, t)));
            item.lettering = true;
            clear(dl, item);
        }
    }
    for antipad in &plane.antipads {
        for prim in fill_prims(vec![contour_pts(antipad)]) {
            clear(dl, Item::new(prim));
        }
    }
    // Keep-outs restrict the plane; they are not removed copper (R4, AP16).
    for (i, z) in on(&by_layer.zones, &board.zones, layer) {
        if z.keepout.is_some() {
            let rings = zone_area(z).map(contour_pts).collect();
            keepout_style(dl, rings, Some(Owner::Zone(i)), z.net);
        }
    }
    for (i, g) in on(&by_layer.graphics, &board.graphics, layer) {
        if g.keepout.is_some() {
            keepout_graphic(dl, i, g);
        }
    }
}

/// What a text covers, as primitives that do not take anything away from each other: the letters, or the plate of a
/// knockout text without its letters. Letters of an outline font are areas where `fonts` can set them, and are left to the
/// renderer otherwise.
fn text_area(t: &BoardText, fonts: &Fonts<'_>) -> Vec<Prim> {
    let fills = |shapes: Vec<Vec<Vec<Pt>>>| {
        let fills = shapes.into_iter().map(|rings| Prim::Fill { rings });
        fills.collect()
    };
    if let Some(ink) = ink_with(t, fonts) {
        return fills(ink);
    }
    let prim = drawn_prim(t);
    if let Some(plate) = text_plate(t, &prim) {
        let letters = crate::tess::letter_outline(&prim, fonts);
        return fills(plate.overlay(&letters, OverlayRule::Difference, FillRule::NonZero));
    }
    (Some(&prim).filter(|prim| fonts.can_set(prim)))
        .and_then(|prim| text_ink_with(prim, fonts))
        .map_or_else(|| vec![prim], fills)
}

/// [`board_text_prim`] as a layer shows it where it is not ink: a knockout in an outline font without a frame has no
/// plate, and is set in the stroke font, which has one.
fn drawn_prim(t: &BoardText) -> Prim {
    let mut prim = board_text_prim(t);
    if t.knockout
        && t.frame.is_none()
        && let Prim::Text { font, .. } = &mut prim
    {
        *font = crate::TextFont::Stroke;
    }
    prim
}

/// What a graphic is picked as: its footprint, or itself.
fn graphic_owner(i: usize, g: &ecad_model::board::Graphic) -> Owner {
    g.component.map_or(Owner::Graphic(i), Owner::Component)
}

/// What a text is picked as: its footprint, or itself.
fn text_owner(i: usize, t: &BoardText) -> Owner {
    t.component.map_or(Owner::Text(i), Owner::Component)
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
fn keepout_graphic(dl: &mut DrawLayer, i: usize, g: &ecad_model::board::Graphic) {
    let prims = shape_prims(&g.shape, stroke_width(g.stroke.width), g.filled);
    keepout_style(
        dl,
        crate::tess::area_outline(&prims),
        Some(graphic_owner(i, g)),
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
    fonts: &Fonts<'_>,
) {
    if let Some(plane) = negative_plane(board, layer) {
        draw_negative_plane(dl, board, by_layer, layer, &plane, area, fonts);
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
    for (i, g) in on(&by_layer.graphics, &board.graphics, layer) {
        if g.keepout.is_some() {
            keepout_graphic(dl, i, g);
            continue;
        }
        // A zero width is a hairline, a negative one draws only the fill (R10, DR18).
        for prim in board_graphic_prims(g) {
            let mut item = Item::new(prim).owner(Some(graphic_owner(i, g))).net(g.net);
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
            .filter(|(_, v)| v.span.contains(Layer::outer_copper(side)))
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
            for prim in p
                .paste_polygons(side)
                .iter()
                .flat_map(|poly| fill_prims(polygon_rings(poly)))
            {
                dl.items.push(Item::new(prim).owner(Some(Owner::Pad(i))));
            }
        }
    }
    for (i, t) in on(&by_layer.texts, &board.texts, layer).filter(|(_, t)| t.text.visible) {
        let owner = Some(text_owner(i, t));
        let color = t.text.style.color.map(Rgba::from);
        if let Some(ink) = ink_with(t, fonts) {
            dl.items.extend(ink.into_iter().map(|rings| {
                let mut item = Item::new(Prim::Fill { rings }).owner(owner).color(color);
                item.lettering = true;
                item
            }));
            continue;
        }
        let prim = drawn_prim(t);
        if let Some(rings) = text_plate(t, &prim) {
            // The plate, then the glyphs as clear items: they erase only the plate and what
            // the layer drew before it (CONTRACT D7).
            let mut plate = Item::new(Prim::Fill { rings }).owner(owner).color(color);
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
    let ([ox, oy], turn) = (*position, rotation.to_radians().sin_cos());
    let turn_corner = |[x, y]: Pt| turned(*position, [x - ox, y - oy], turn);
    let ring = b.corners().map(turn_corner).to_vec();
    Some(Prim::Fill { rings: vec![ring] })
}

/// What stands behind the letters of a knockout text, `prim` being the text as drawn: its frame
/// ([`text_frame_ring`]), or without one its [`knockout_plate`]. `None` for other text, and for
/// outline-font text without a frame.
pub fn text_plate(t: &BoardText, prim: &Prim) -> Option<Vec<Vec<Pt>>> {
    if !t.knockout {
        return None;
    }
    if let Some(ring) = text_frame_ring(t) {
        return Some(vec![ring]);
    }
    match knockout_plate(prim)? {
        Prim::Fill { rings } => Some(rings),
        _ => None,
    }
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
    let (sin, cos) = finite_angle(text.rotation)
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

/// The pad's copper on one layer as fills in board coordinates, grown by `margin`
/// nanometres (for mask and paste openings).
pub fn pad_prims(p: &Pad, c: &PadCopper, margin: i64) -> Vec<Prim> {
    p.placed_polygons(c, margin)
        .iter()
        .flat_map(|poly| fill_prims(polygon_rings(poly)))
        .collect()
}

/// Turns text so it reads left to right or bottom to top, flipping the anchor to keep the
/// text in place. Schematic sheets use it; board text is drawn at its stored angle.
pub fn readable(rotation: f64, anchor: Anchor) -> (f32, Anchor) {
    let r = normalize_degrees(rotation);
    if r > 90.0 + 1e-3 && r <= 270.0 + 1e-3 {
        let anchor = Anchor {
            h: anchor.h.flipped(),
            v: anchor.v.flipped(),
        };
        (normalize_degrees(r - 180.0) as f32, anchor)
    } else {
        (r as f32, anchor)
    }
}

#[cfg(test)]
mod tests {
    use ecad_model::geometry::{Contour, Point};

    use super::*;

    /// PV-DRAW-1.9
    #[test]
    fn an_antipad_that_crosses_itself_is_cleared_all_over() {
        let plane = Layer::Copper(1);
        let square = [[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]];
        // The middle of the star is wound round twice.
        let tip = |k: u32| (f64::from(k) * 144.0 + 90.0).to_radians().sin_cos();
        let star: Vec<Point> = (0..5)
            .map(|k| Point::from_mm(tip(k).1 * 4.0, tip(k).0 * 4.0))
            .collect();
        let whole = NegativePlane {
            zones: Vec::new(),
            antipads: vec![Contour::from_points(&star)],
        };
        let board = Board::default();
        let mut drawn = DrawLayer::new("plane", "Plane", LayerKind::Copper, Rgba([255; 4]), true);
        let area = [vec![square.to_vec()]];
        draw_negative_plane(
            &mut drawn,
            &board,
            &ByLayer::new(&board),
            plane,
            &whole,
            &area,
            &Fonts::default(),
        );
        let clear: Vec<_> = drawn.items.iter().filter(|i| i.clear).collect();
        assert_ne!(clear.len(), 0);
        for item in clear {
            let Prim::Fill { rings } = &item.prim else {
                panic!("{item:?}");
            };
            assert_eq!(crate::tess::resolve_fill(rings), None, "it is plain now");
            // Both rules agree on its middle.
            let crossed = rings.iter().map(|ring| {
                let ends = ring.iter().zip(ring.iter().cycle().skip(1));
                let up = ends.filter(|(a, b)| (a[1] > 0.0) != (b[1] > 0.0));
                up.filter(|(a, b)| a[0] - a[1] * (b[0] - a[0]) / (b[1] - a[1]) > 0.0)
                    .count()
            });
            assert_eq!(crossed.sum::<usize>() % 2, 1);
        }
    }
}
