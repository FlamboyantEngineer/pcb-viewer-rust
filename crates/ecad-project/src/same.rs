//! Whether two footprints are the same copper, holes and drawings.

use ecad_model::Owner;
use ecad_model::board::{Board, Drill, Pad, PadKind};
use ecad_model::geometry::{BBox, Contour, Coord, Point, Polygon};
use ecad_model::layer::{Layer, Side};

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
    Other(String),
}

/// An item with the lines around it on every layer, whatever they begin with and whichever way they go.
struct Item<'a> {
    owner: Owner,
    look: Look<'a>,
    /// A list for each layer or hole.
    lines: Vec<Vec<Vec<Point>>>,
    bounds: BBox,
    /// Expansions of mask and paste, where the source gives them.
    margins: [Option<Coord>; 2],
}

impl<'a> Item<'a> {
    fn new(owner: Owner, look: Look<'a>, lines: Vec<Vec<Vec<Point>>>) -> Self {
        Self {
            owner,
            look,
            bounds: lines.iter().flatten().flatten().copied().collect(),
            lines,
            margins: [None; 2],
        }
    }

    fn is_same(&self, other: &Self, tolerance: f64) -> bool {
        let close = |a: Point, b: Point| a.distance(b) <= 2.0 * tolerance;
        let margins = std::iter::zip(self.margins, other.margins);
        self.look == other.look
            && close(self.bounds.min, other.bounds.min)
            && close(self.bounds.max, other.bounds.max)
            && self.lines.len() == other.lines.len()
            && std::iter::zip(&self.lines, &other.lines)
                .all(|(a, b)| lies_on(a, b, tolerance) && lies_on(b, a, tolerance))
            && margins.into_iter().all(|pair| match pair {
                (Some(a), Some(b)) => a.abs_diff(b) as f64 <= tolerance,
                // A library often leaves to the board what a placed part has from its rules.
                (None, _) | (_, None) => true,
            })
    }
}

/// Whether every corner of `lines` is on one of the lines `on`.
fn lies_on(lines: &[Vec<Point>], on: &[Vec<Point>], tolerance: f64) -> bool {
    lines.iter().flatten().all(|&p| {
        on.iter().any(|line| match line[..] {
            [only] => p.distance(only) <= tolerance,
            _ => (line.windows(2)).any(|ends| distance(p, ends[0], ends[1]) <= tolerance),
        })
    })
}

fn distance(p: Point, a: Point, b: Point) -> f64 {
    let length = a.distance(b);
    if length == 0.0 {
        return p.distance(a);
    }
    let along = |v: Coord, w: Coord| (v - w) as f64;
    let dot = along(p.x, a.x) * along(b.x, a.x) + along(p.y, a.y) * along(b.y, a.y);
    p.distance(a.lerp(b, (dot / length / length).clamp(0.0, 1.0)))
}

fn ring(contour: &Contour) -> Vec<Point> {
    let mut ring = contour.flatten(CURVE);
    ring.extend(ring.first().copied());
    ring
}

fn rings<'p>(polygons: impl IntoIterator<Item = &'p Polygon>) -> Vec<Vec<Point>> {
    let contours = polygons.into_iter();
    let contours = contours.flat_map(|p| std::iter::once(&p.outline).chain(&p.holes));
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
        margins: [pad.mask_margin, pad.paste_margin],
        ..Item::new(Owner::Pad(index), look, lines)
    }
}

/// All items but texts, pads first.
fn items<'a>(footprint: &'a Board, layers: &[Layer]) -> Vec<Item<'a>> {
    let pads = footprint.pads.iter().enumerate();
    let pads = pads.map(|(i, p)| pad(i, p, layers));
    let tracks = footprint.tracks.iter().enumerate().map(|(i, t)| {
        let look = Look::Other(format!("{:?} {}", t.layer, t.width));
        Item::new(Owner::Track(i), look, vec![t.shape.lines(CURVE)])
    });
    let vias = footprint.vias.iter().enumerate().map(|(i, v)| {
        let look = Look::Other(format!("{:?} {:?} {:?}", v.span, v.mask, v.protection));
        let lands = layers.iter().filter_map(|&layer| v.land_on(layer));
        let circles = lands.chain([v.drill]);
        let circles = circles.map(|d| vec![ring(&Contour::circle(v.position, d / 2))]);
        Item::new(Owner::Via(i), look, circles.collect())
    });
    let zones = footprint.zones.iter().enumerate().map(|(i, z)| {
        let look = Look::Other(format!("{:?} {:?}", z.layer, z.keepout));
        let around = std::iter::once(&z.outline).chain(&z.holes).map(ring);
        Item::new(Owner::Zone(i), look, vec![around.collect()])
    });
    let graphics = footprint.graphics.iter().enumerate().map(|(i, g)| {
        let style = (g.stroke.width, g.stroke.dash, g.filled, g.clear, g.keepout);
        let look = Look::Other(format!("{:?} {style:?}", g.layer));
        Item::new(Owner::Graphic(i), look, vec![g.shape.lines(CURVE)])
    });
    let holes = footprint.holes.iter().enumerate().map(|(i, h)| {
        let look = Look::Other(format!("{:?} {}", h.span, h.drill.plated));
        Item::new(Owner::Hole(i), look, vec![hole(&h.drill, h.position, 0.0)])
    });
    let copper = pads.chain(tracks).chain(vias);
    copper.chain(zones).chain(graphics).chain(holes).collect()
}

/// What differs between two footprints, such as that of a library and that of a part that was taken
/// [off a board](Board::footprint_of): pads first. Empty when they are the same.
///
/// Points may be off by `tolerance`, which should be 1 µm or more: a turned part is rounded, and curves are compared by
/// their chords. It does not matter in which order things are, where an outline begins, which way it goes or that a
/// slot is turned by half. Texts and 3D models are not compared, since a part keeps its own, and neither are the fills
/// of zones. Expansions of mask and paste count when both give them.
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
    let lefts = items(left, &layers);
    let mut rights: Vec<Option<Item<'_>>> = items(right, &layers).into_iter().map(Some).collect();
    // Equal ones go together first, so that one that is missing does not look like changes of the others.
    let mut rest = Vec::new();
    for item in lefts {
        let same = |other: &&mut Option<Item<'_>>| {
            other.as_ref().is_some_and(|o| item.is_same(o, tolerance))
        };
        match rights.iter_mut().find(same) {
            Some(found) => *found = None,
            None => rest.push(item),
        }
    }
    let mut out = Vec::new();
    for item in rest {
        let Look::Pad { number, .. } = item.look else {
            out.push(FootprintChange {
                left: Some(item.owner),
                right: None,
                pad: None,
            });
            continue;
        };
        let named = |other: &&mut Option<Item<'_>>| {
            let look = other.as_ref().map(|o| &o.look);
            matches!(look, Some(Look::Pad { number: n, .. }) if *n == number)
        };
        let other = rights.iter_mut().find(named).and_then(Option::take);
        out.push(FootprintChange {
            left: Some(item.owner),
            right: other.map(|o| o.owner),
            pad: Some(number.to_owned()),
        });
    }
    out.extend(rights.into_iter().flatten().map(|item| FootprintChange {
        left: None,
        right: Some(item.owner),
        pad: match item.look {
            Look::Pad { number, .. } => Some(number.to_owned()),
            Look::Other(_) => None,
        },
    }));
    out
}
