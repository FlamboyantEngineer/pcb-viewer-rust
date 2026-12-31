//! Whether two footprints are the same copper, holes and drawings.

use std::collections::HashMap;

use ecad_model::Owner;
use ecad_model::board::{Board, Drill, KeepOut, Pad, PadKind, ViaMask, ViaProtection};
use ecad_model::geometry::{BBox, Contour, Coord, Dash, Point, Polygon};
use ecad_model::layer::{Layer, LayerSpan, Side};

#[cfg(feature = "serde")]
use serde::Serialize;

/// How far the chords of a curve may be from it, in nanometres. Two curves are cut at different places.
const CURVE: f64 = 100.0;

/// An item of a footprint that is not the same in the other one, see [`compare_footprints`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize))]
#[non_exhaustive]
pub struct FootprintChange {
    /// The item in the first footprint. `None` when only the second has it.
    pub left: Option<Owner>,
    /// The item in the second footprint. `None` when only the first has it. Pads of one number are on both sides; any
    /// other item that changed is gone and new.
    pub right: Option<Owner>,
    /// The number of a pad.
    pub pad: Option<String>,
}

/// What an item is apart from its lines.
#[derive(PartialEq)]
enum Look<'a> {
    Pad {
        number: &'a str,
        kind: PadKind,
        mask: [bool; 2],
        paste: [bool; 2],
        plated: Option<bool>,
    },
    Track(Layer, Coord),
    Via(LayerSpan, [ViaMask; 2], ViaProtection),
    Zone(Layer, Option<KeepOut>),
    Graphic {
        layer: Layer,
        width: Coord,
        dash: Dash,
        filled: bool,
        clear: bool,
        keepout: Option<KeepOut>,
    },
    Hole(Option<LayerSpan>, bool),
}

/// An item with the lines around it on every layer, whatever they begin with and whichever way they go.
struct Item<'a> {
    owner: Owner,
    look: Look<'a>,
    /// A list for each layer or hole.
    lines: Vec<Vec<Vec<Point>>>,
    bounds: BBox,
    /// Keep the source for comparing openings only when both specify margins.
    pad: Option<&'a Pad>,
}

impl<'a> Item<'a> {
    fn new(owner: Owner, look: Look<'a>, lines: Vec<Vec<Vec<Point>>>) -> Self {
        Self {
            owner,
            look,
            bounds: lines.iter().flatten().flatten().copied().collect(),
            lines,
            pad: None,
        }
    }

    fn number(&self) -> Option<&'a str> {
        match self.look {
            Look::Pad { number, .. } => Some(number),
            _ => None,
        }
    }

    fn is_same(&self, other: &Self, tolerance: f64) -> bool {
        let close = |a: Point, b: Point| a.distance(b) <= 2.0 * tolerance;
        self.look == other.look
            && close(self.bounds.min, other.bounds.min)
            && close(self.bounds.max, other.bounds.max)
            && self.lines.len() == other.lines.len()
            && std::iter::zip(&self.lines, &other.lines).all(|(a, b)| same_lines(a, b, tolerance))
            && self
                .pad
                .zip(other.pad)
                .is_none_or(|(a, b)| same_margins(a, b, tolerance))
    }
}

fn same_margins(a: &Pad, b: &Pad, tolerance: f64) -> bool {
    // A library often leaves to the board what a placed part has from its rules.
    let close = |a: Option<Coord>, b| {
        a.zip(b)
            .is_none_or(|(x, y)| x.abs_diff(y) as f64 <= tolerance)
    };
    if !close(a.mask_margin, b.mask_margin) {
        return false;
    }
    if a.paste == [false; 2] || (a.paste_margin_ratio.is_none() && b.paste_margin_ratio.is_none()) {
        return close(a.paste_margin, b.paste_margin);
    }
    // A ratio acts on each local axis. Compare the resulting openings so a
    // rotated pad or a reader that folded the ratio into a distance can match.
    let specified = |p: &Pad| p.paste_margin.is_some() || p.paste_margin_ratio.is_some();
    !specified(a)
        || !specified(b)
        || [Side::Top, Side::Bottom].into_iter().all(|side| {
            same_lines(
                &rings(&a.paste_polygons(side)),
                &rings(&b.paste_polygons(side)),
                tolerance,
            )
        })
}

fn same_lines(a: &[Vec<Point>], b: &[Vec<Point>], tolerance: f64) -> bool {
    a == b || (lies_on(a, b, tolerance) && lies_on(b, a, tolerance))
}

/// Whether every corner of `lines` is on one of the lines `on`.
fn lies_on(lines: &[Vec<Point>], on: &[Vec<Point>], tolerance: f64) -> bool {
    lines.iter().flatten().all(|&p| {
        on.iter().any(|line| match line[..] {
            [only] => p.distance(only) <= tolerance,
            _ => (line.windows(2)).any(|ends| p.distance_to_segment(ends[0], ends[1]) <= tolerance),
        })
    })
}

fn ring(contour: &Contour) -> Vec<Point> {
    let mut ring = contour.flatten(CURVE);
    ring.extend(ring.first().copied());
    ring
}

fn rings<'p>(polygons: impl IntoIterator<Item = &'p Polygon>) -> Vec<Vec<Point>> {
    let contours = polygons.into_iter().flat_map(Polygon::rings);
    contours.map(ring).collect()
}

fn hole(drill: &Drill, position: Point, rotation: f64) -> Vec<Vec<Point>> {
    vec![ring(&drill.contour(position, rotation))]
}

/// A pad with its copper on each of `layers`, its openings and its hole.
fn pad<'a>(index: usize, pad: &'a Pad, layers: &[Layer]) -> Item<'a> {
    let copper = layers.iter().map(|&layer| {
        let copper = pad.copper_on(layer);
        copper.map(|c| rings(&pad.placed_polygons(&c, 0)))
    });
    let open = [Side::Top, Side::Bottom].map(|side| {
        let shape = || rings(&pad.placed_polygons(&pad.mask_geometry(side), 0));
        (pad.mask_open(side) || pad.has_paste(side)).then(shape)
    });
    let drill = (pad.drill.as_ref()).map(|d| hole(d, pad.position, pad.rotation));
    let lines = copper.chain(open).chain([drill]);
    let look = Look::Pad {
        number: &pad.number,
        kind: pad.kind,
        mask: pad.mask,
        paste: pad.paste,
        plated: pad.drill.map(|d| d.plated),
    };
    let mut lines: Vec<_> = lines.map(Option::unwrap_or_default).collect();
    // A pad without copper, openings and hole is still at a place.
    if lines.iter().all(Vec::is_empty) {
        lines.push(vec![vec![pad.position]]);
    }
    Item {
        pad: Some(pad),
        ..Item::new(Owner::Pad(index), look, lines)
    }
}

/// All items but texts, pads first.
fn items<'a>(footprint: &'a Board, layers: &[Layer]) -> impl Iterator<Item = Item<'a>> {
    let pads = footprint.pads.iter().enumerate();
    let pads = pads.map(move |(i, p)| pad(i, p, layers));
    let tracks = footprint.tracks.iter().enumerate().map(|(i, t)| {
        let look = Look::Track(t.layer, t.width);
        Item::new(Owner::Track(i), look, vec![t.shape.lines(CURVE)])
    });
    let vias = footprint.vias.iter().enumerate().map(move |(i, v)| {
        let look = Look::Via(v.span, v.mask, v.protection);
        // Keep an empty entry for a removed land so the layers still line up.
        let lands = layers.iter().map(|&layer| v.land_on(layer));
        let circle = |d| vec![ring(&Contour::circle(v.position, d / 2))];
        let circles = lands
            .chain([Some(v.drill)])
            .map(|d| d.map(circle).unwrap_or_default());
        Item::new(Owner::Via(i), look, circles.collect())
    });
    let zones = footprint.zones.iter().enumerate().map(|(i, z)| {
        let look = Look::Zone(z.layer, z.keepout);
        let around = std::iter::once(&z.outline).chain(&z.holes).map(ring);
        Item::new(Owner::Zone(i), look, vec![around.collect()])
    });
    let graphics = footprint.graphics.iter().enumerate().map(|(i, g)| {
        let look = Look::Graphic {
            layer: g.layer,
            width: g.stroke.width,
            dash: g.stroke.dash,
            filled: g.filled,
            clear: g.clear,
            keepout: g.keepout,
        };
        Item::new(Owner::Graphic(i), look, vec![g.shape.lines(CURVE)])
    });
    let holes = footprint.holes.iter().enumerate().map(|(i, h)| {
        let look = Look::Hole(h.span, h.drill.plated);
        Item::new(Owner::Hole(i), look, vec![hole(&h.drill, h.position, 0.0)])
    });
    let copper = pads.chain(tracks).chain(vias);
    copper.chain(zones).chain(graphics).chain(holes)
}

/// What differs between two footprints, such as that of a library and that of a part that was taken
/// [off a board](Board::footprint_of): pads first. Empty when they are the same.
///
/// Points may be off by `tolerance`, which should be 1 µm or more: a turned part is rounded, and curves are compared by
/// their chords. It does not matter in which order things are, where an outline begins, which way it goes or that a
/// slot is turned by half. Texts and 3D models are not compared, since a part keeps its own, and neither are the fills
/// of zones. Expansions of mask and paste count when both give them, including paste ratios on either axis.
///
/// ```
/// use ecad_model::{Point, Side, board::{Board, Component, Pad}, geometry::mm};
/// use ecad_project::compare_footprints;
///
/// let pad = |number: &str, x| Pad {
///     component: Some(0),
///     number: number.into(),
///     position: Point::from_mm(x, 0.0),
///     ..Pad::default()
/// };
/// let library = Board {
///     components: vec![Component::default()],
///     pads: vec![pad("1", -1.0), pad("2", 1.0)],
///     ..Board::new(2)
/// };
/// let mut board = Board::new(4);
/// let part = board.place_footprint(&library, Point::from_mm(9.0, 9.0), 37.0, Side::Bottom);
/// board.pads[1].position.x += mm(0.01);
/// let placed = board.footprint_of(part).expect("the part is on the board");
/// let changes = compare_footprints(&library, &placed, mm(0.001));
/// assert_eq!(changes.len(), 1);
/// assert_eq!(changes[0].pad.as_deref(), Some("2"));
/// ```
pub fn compare_footprints(left: &Board, right: &Board, tolerance: Coord) -> Vec<FootprintChange> {
    let tolerance = tolerance.max(0) as f64 + CURVE;
    let most = left.copper_layer_count.max(right.copper_layer_count);
    let layers = Board::new(most).copper_layers();
    // Keep input order within a number, including pads with no number.
    // Items other than pads share a separate list.
    let mut by_number: HashMap<_, Vec<usize>> = HashMap::new();
    let mut rights = Vec::new();
    for item in items(right, &layers) {
        by_number
            .entry(item.number())
            .or_default()
            .push(rights.len());
        rights.push(Some(item));
    }
    let mut take = |number: Option<&str>, matches: &dyn Fn(&Item<'_>) -> bool| {
        let candidates = by_number.get(&number)?;
        let &i = candidates
            .iter()
            .find(|&&i| rights[i].as_ref().is_some_and(matches))?;
        rights[i].take().map(|item| item.owner)
    };
    // Pair equal items first. Only a number and an owner are needed after
    // this pass, so keep just one left-hand outline at a time.
    let mut rest = Vec::new();
    for item in items(left, &layers) {
        let number = item.number();
        if take(number, &|other| item.is_same(other, tolerance)).is_none() {
            rest.push((item.owner, number));
        }
    }
    let mut out = Vec::new();
    for (owner, number) in rest {
        out.push(FootprintChange {
            left: Some(owner),
            right: number.and_then(|n| take(Some(n), &|_| true)),
            pad: number.map(str::to_owned),
        });
    }
    out.extend(rights.into_iter().flatten().map(|item| FootprintChange {
        left: None,
        right: Some(item.owner),
        pad: item.number().map(str::to_owned),
    }));
    out
}
