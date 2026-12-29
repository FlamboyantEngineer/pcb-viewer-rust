//! The silkscreen: strokes, texts, clearances and overlaps.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::artwork::{Pieces, WidthSpread, distance, located, overlap_pieces, place_in};
use super::edges::Edges;
use super::measure::{millimetres, note, outer_layer};
use super::{DetailOptions, Located, Measurements, percent};
use crate::board::Graphic;
use crate::geometry::Point;
use crate::layer::{Layer, Side};
use crate::{Diagnostic, Owner};

/// The silkscreen: strokes, texts, clearances and overlaps.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct LegendStatistics {
    /// Top and bottom. `None` where the source has no silkscreen.
    pub sides: [Option<LegendSide>; 2],
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// The silkscreen of one side.
///
/// Strokes, spacing and clearances are those of the ink on the board, before openings and holes interrupt it.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct LegendSide {
    /// All ink as drawn, on the board or not, square millimetres.
    pub drawn_mm2: f64,
    /// The ink on the board that lies clear of openings and holes, square millimetres. `None` without an outline or a
    /// solder mask.
    pub clear_mm2: Option<f64>,
    /// The thinnest pen of a line, micrometres. The pen along the edge of wider ink does not count. `None` without a
    /// line.
    pub min_stroke_um: Option<Located>,
    /// How wide the ink is, whatever it is drawn with. It also measures letters and lines drawn as filled areas.
    pub ink_widths: WidthSpread,
    /// The narrowest space between two separate pieces of ink, micrometres. `None` for fewer than two.
    pub min_spacing_um: Option<Located>,
    /// How many texts there are, also those that became graphics. `None` where the source has artwork only, in which text
    /// looks like other lines.
    pub text_count: Option<usize>,
    /// The smallest character height of a text, millimetres. It is the height that the source gives the text.
    pub min_text_height_mm: Option<Located>,
    /// From the ink to the nearest edge of the board or of a cut-out, micrometres. 0 where it reaches one.
    pub min_profile_clearance_um: Option<Located>,
    /// From the ink to the nearest opening of the solder mask, micrometres. 0 where it lies on one.
    pub min_opening_clearance_um: Option<Located>,
    /// Ink over openings of the solder mask. `None` without a solder mask.
    pub on_openings: Option<LegendOverlap>,
    /// Ink over copper that the openings show. It is a part of the ink over openings.
    pub on_exposed_copper: Option<LegendOverlap>,
    /// Ink over the mouths of drilled holes, also of those that the mask spans.
    pub on_holes: LegendOverlap,
    /// Ink over cut-outs of the board. `None` without an outline.
    pub on_cutouts: Option<LegendOverlap>,
    /// Ink beyond the outer edge of the board. `None` without an outline.
    pub beyond_board: Option<LegendOverlap>,
}

/// Ink that lies on something else.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct LegendOverlap {
    /// The area of it, square millimetres.
    pub area_mm2: f64,
    /// The share of all ink as drawn, percent. `None` without any ink.
    pub percent: Option<f64>,
    /// Each connected piece of it, the largest first.
    pub places: Vec<OverlapPlace>,
}

/// One connected piece of an overlap.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct OverlapPlace {
    /// A place in it.
    pub position: Point,
    /// Its area, square millimetres.
    pub area_mm2: f64,
}

impl LegendOverlap {
    fn of(overlap: &Region, drawn_mm2: f64) -> Self {
        let found = overlap_pieces(overlap).filter_map(|(piece, area_mm2)| {
            Some(OverlapPlace {
                position: point(place_in(&piece)?),
                area_mm2,
            })
        });
        let mut places: Vec<OverlapPlace> = found.collect();
        places.sort_by(|a, b| b.area_mm2.total_cmp(&a.area_mm2));
        let area_mm2 = places.iter().fold(0.0, |sum, p| sum + p.area_mm2);
        Self {
            area_mm2,
            percent: percent(area_mm2, drawn_mm2),
            places,
        }
    }
}

impl LegendStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let mut notes = Vec::new();
        let sides =
            [Side::Top, Side::Bottom].map(|side| of_side(measured, side, options, &mut notes));
        if measured.board.is_none() && sides.iter().any(Option::is_some) {
            notes.push(note(
                "no-outline",
                "Without an outline nothing tells which ink lies off the board or how far it is from the profile.",
            ));
        }
        Self { sides, notes }
    }
}

fn of_side(
    measured: &Measurements<'_>,
    side: Side,
    options: &DetailOptions,
    notes: &mut Vec<Diagnostic>,
) -> Option<LegendSide> {
    let layer = Layer::Silkscreen(side);
    let name = measured.source.layer_name(layer);
    let of_artwork = measured.artwork_notes(layer);
    let Some(drawn) = measured.legend_ink(side) else {
        let missing = note(
            "no-silkscreen",
            "The source has no silkscreen on this side of the board.",
        );
        if of_artwork.is_empty() {
            notes.push(missing.on_layer(name));
        }
        notes.extend(of_artwork);
        return None;
    };
    notes.extend(of_artwork);
    let board = measured.board_on(outer_layer(side));
    let ink = match &board {
        Some(board) => drawn.within(board),
        None => drawn.clone(),
    };
    let pieces = Pieces::of(&ink);
    let drawn_mm2 = drawn.area();
    let holes = measured.all_holes(|b| b.opens(outer_layer(side))).merged();
    let widths = Edges::new([(0, &ink)]).widths(options.sample(), options.reach());
    let mut out = LegendSide {
        drawn_mm2,
        min_stroke_um: thinnest_pen(measured, layer, &ink),
        ink_widths: WidthSpread::of(widths, layer, options),
        min_spacing_um: pieces.spacing(layer, options),
        on_holes: LegendOverlap::of(&drawn.within(&holes), drawn_mm2),
        ..LegendSide::default()
    };
    texts(measured, layer, &mut out, notes);
    // Where an area with a stack of its own begins the board goes on, so that is no edge.
    if let Some(board) = &measured.board {
        let profile = Edges::new([(0, board)]);
        let nearest = pieces.shortest(&profile, options.reach(), |_, _| true);
        out.min_profile_clearance_um = nearest.map(|(_, gap)| distance(&gap, layer));
        let whole = board.filled(|_| true).merged();
        let cutouts = whole.clone().less(board);
        let over = |area: &Region| LegendOverlap::of(area, drawn_mm2);
        out.on_cutouts = Some(over(&drawn.within(&cutouts)));
        out.beyond_board = Some(over(&drawn.clone().less(&whole).merged()));
    }
    if let Some(openings) = measured.openings(side) {
        let on_openings = drawn.within(openings);
        let overlap = LegendOverlap::of(&on_openings, drawn_mm2);
        // The place of an overlap that leaves the board can lie beyond the edge.
        let on_board = if board.is_none() || overlap.places.is_empty() {
            overlap.clone()
        } else {
            LegendOverlap::of(&ink.within(openings), drawn_mm2)
        };
        out.min_opening_clearance_um = if let Some(largest) = on_board.places.first() {
            let at = millimetres(largest.position);
            Some(located(0.0, layer, at, at))
        } else {
            let edges = Edges::new([(0, openings)]);
            let nearest = pieces.shortest(&edges, options.reach(), |_, _| true);
            nearest.map(|(_, gap)| distance(&gap, layer))
        };
        out.on_openings = Some(overlap);
        out.on_exposed_copper = measured
            .copper_area(outer_layer(side))
            .and(measured.exposed(side))
            .map(|copper| LegendOverlap::of(&drawn.within(copper), drawn_mm2));
        out.clear_mm2 = board.map(|_| ink.less(openings).less(&holes).area());
    } else {
        let missing =
            "Without a solder mask on this side nothing tells which ink lies clear of openings.";
        notes.push(note("no-mask", missing).on_layer(name));
    }
    Some(out)
}

/// The thinnest line that shows on the board. The pen that traces the edge of wider ink is not a line of the legend.
fn thinnest_pen(measured: &Measurements<'_>, layer: Layer, ink: &Region) -> Option<Located> {
    // The lines of artwork that is drawn the other way round are the places without ink.
    if measured.options.inverted.contains(&layer) {
        return None;
    }
    let pieces = Pieces::of(ink);
    let is_inked = |[x, y]: Xy| {
        let mut near = pieces.near([x, y, x, y]);
        near.any(|(_, piece)| piece.contains([x, y]))
    };
    let shows = |graphic: &Graphic| {
        let beside = graphic.stroke.width as f64 / 1e6 * 0.55;
        let lines = graphic.shape.lines(measured.options.tolerance);
        lines.iter().find_map(|line| {
            // A line of one point is a dot.
            let next = line.get(1..).filter(|rest| !rest.is_empty());
            let ends = line.iter().zip(next.unwrap_or(line));
            ends.map(|(&a, &b)| [millimetres(a), millimetres(b)])
                .find_map(|[a, b]| {
                    let middle = [0, 1].map(|k| f64::midpoint(a[k], b[k]));
                    let d = [b[0] - a[0], b[1] - a[1]];
                    let long = d[0].hypot(d[1]);
                    let normal = if long > 0.0 {
                        [-d[1] / long * beside, d[0] / long * beside]
                    } else {
                        [beside, 0.0]
                    };
                    let sides = [1.0, -1.0].map(|s| [0, 1].map(|k| middle[k] + normal[k] * s));
                    (is_inked(middle) && !sides.into_iter().any(is_inked)).then_some(middle)
                })
        })
    };
    let graphics = measured.source.graphics.iter().enumerate();
    let is_line = |g: &Graphic| {
        g.layer == layer && g.keepout.is_none() && !g.clear && !g.filled && g.stroke.width > 0
    };
    let mut lines: Vec<_> = graphics.filter(|(_, g)| is_line(g)).collect();
    lines.sort_by_key(|(_, g)| g.stroke.width);
    lines.into_iter().find_map(|(i, graphic)| {
        let place = shows(graphic)?;
        Some(Located {
            owners: vec![Owner::Graphic(i)],
            ..located(graphic.stroke.width as f64 / 1e3, layer, place, place)
        })
    })
}

fn texts(
    measured: &Measurements<'_>,
    layer: Layer,
    out: &mut LegendSide,
    notes: &mut Vec<Diagnostic>,
) {
    let board = measured.source;
    let texts = board.texts.iter().enumerate();
    let written: Vec<_> = texts
        .filter(|(_, t)| t.layer == layer && t.text.visible && !t.text.text.trim().is_empty())
        .collect();
    let drawn = board.fabrication.drawn_texts.iter();
    let drawn: Vec<_> = drawn.filter(|t| t.layer == layer).collect();
    if written.is_empty() && drawn.is_empty() && board.graphics.iter().any(|g| g.layer == layer) {
        let missing = "The silkscreen has no text objects, only artwork, in which text cannot be told from other lines.";
        notes.push(note("drawn-text", missing).on_layer(board.layer_name(layer)));
        return;
    }
    out.text_count = Some(written.len() + drawn.len());
    let written = written.iter().map(|(i, t)| {
        let owner = Some(Owner::Text(*i));
        (t.text.style.height, t.text.position, owner)
    });
    let sizes = written.chain(drawn.iter().map(|t| (t.height, t.position, None)));
    let smallest = sizes.filter(|(h, _, _)| *h > 0).min_by_key(|(h, _, _)| *h);
    out.min_text_height_mm = smallest.map(|(height, position, owner)| {
        let at = millimetres(position);
        Located {
            owners: owner.into_iter().collect(),
            ..located(height as f64 / 1e6, layer, at, at)
        }
    });
}
