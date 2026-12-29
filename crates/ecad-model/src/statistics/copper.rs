//! How the copper of each layer is spread over pieces, and how long its boundary is.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, point};
use super::measure::note;
use super::pieces::{LayerPieces, is_plated};
use super::strokes::Conductors;
use super::{DetailOptions, Located, Measurements, percent};
use crate::Diagnostic;
use crate::layer::Layer;

/// How the copper of each layer is spread over pieces, and how long its boundary is.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct CopperStatistics {
    /// The copper layers from the top.
    pub layers: Vec<CopperLayer>,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// The finished copper of one layer: on the board and drilled.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct CopperLayer {
    /// The layer.
    pub layer: Layer,
    /// Its name in the source.
    pub name: String,
    /// The area of the copper. `None` for a negative plane without an edge, as is all that depends on it.
    pub copper_mm2: Option<f64>,
    /// The copper in percent of the drilled board. `None` for a board without an outline.
    pub copper_percent: Option<f64>,
    /// The part of the drilled board without copper, percent. `None` for a board without an outline.
    pub free_percent: Option<f64>,
    /// The length of the boundary of the copper, with the walls of holes in it and the edge of the board where copper
    /// reaches it.
    pub boundary_mm: Option<f64>,
    /// The length of the boundary for each square millimetre of board, before drilling. `None` for a board without an
    /// outline.
    pub boundary_mm_per_mm2: Option<f64>,
    /// How many pieces of copper there are that no copper of this layer joins.
    pub regions: Option<usize>,
    /// The pieces that nothing uses: no plated hole joins them to another layer, and they have no land. `None` when the
    /// source does not say where the lands are.
    pub islands: Option<CopperIslands>,
    /// Pieces of which the source does not tell whether they are islands.
    pub undecided_regions: usize,
    /// Straight pieces of conductors, as the source divides them. `None` when it draws all copper as areas.
    pub straight_segments: Option<usize>,
    /// Curved pieces of conductors.
    pub curved_segments: Option<usize>,
    /// The length of the centre lines of the conductors.
    pub conductor_length_mm: Option<f64>,
    /// Lines on the layer that do not count as conductors, because they have no net where others have one.
    pub unnamed_strokes: usize,
    /// Lines on the layer that do not count as conductors, because they lie side by side and paint an area.
    pub painting_strokes: usize,
}

/// The isolated copper of a layer.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct CopperIslands {
    /// How many islands there are.
    pub count: usize,
    /// The area of all of them.
    pub total_mm2: f64,
    /// The smallest one and a place in it.
    pub smallest_mm2: Option<Located>,
    /// The largest one and a place in it.
    pub largest_mm2: Option<Located>,
}

impl CopperStatistics {
    pub(super) fn of(measured: &Measurements<'_>, _options: &DetailOptions) -> Self {
        let conductors = Conductors::of(measured);
        let are_lands_known = are_lands_known(measured);
        let layers = measured.copper_layers().into_iter().map(|layer| {
            let copper = measured.copper_area(layer);
            let area = copper.map(Region::area);
            let boundary = copper.map(Region::perimeter);
            let whole = measured.board_on(layer).map(|b| b.area());
            let face = measured.drilled_board(layer).map(Region::area);
            // Rounding can take a full layer a hair past the board.
            let part = area.zip(face).and_then(|(a, f)| percent(a.min(f), f));
            let pieces = measured.pieces().get(&layer);
            let sorted = pieces.map(|p| sort(measured, layer, p));
            let known = |of: fn(&super::strokes::Conductor) -> f64| {
                let own = conductors.found.iter().filter(|c| c.layer == layer);
                (!conductors.is_unknown).then(|| own.map(of).fold(0.0, |sum, v| sum + v))
            };
            CopperLayer {
                layer,
                name: measured.source.layer_name(layer).into_owned(),
                copper_mm2: area,
                copper_percent: part,
                free_percent: part.map(|p| 100.0 - p),
                boundary_mm: boundary,
                boundary_mm_per_mm2: boundary.zip(whole.filter(|&w| w > 0.0)).map(|(b, w)| b / w),
                regions: pieces.map(|p| p.regions.len()),
                undecided_regions: match &sorted {
                    Some(s) if are_lands_known => s.unknown,
                    Some(s) => s.unknown + s.apart.len(),
                    None => 0,
                },
                islands: sorted
                    .filter(|_| are_lands_known)
                    .map(|s| CopperIslands::of(layer, &s.apart)),
                straight_segments: known(|c| c.straight as f64).map(|n| n as usize),
                curved_segments: known(|c| c.curved as f64).map(|n| n as usize),
                conductor_length_mm: known(|c| c.length_mm),
                unnamed_strokes: conductors.unnamed.get(&layer).copied().unwrap_or(0),
                painting_strokes: conductors.painting.get(&layer).copied().unwrap_or(0),
            }
        });
        let layers: Vec<CopperLayer> = layers.collect();
        let mut notes = conductors.notes();
        if measured.board.is_none() {
            notes.push(note(
                "no-outline",
                "The board has no outline, so there is no share of it.",
            ));
        }
        for layer in layers.iter().filter(|l| l.copper_mm2.is_none()) {
            let message = "A negative plane without an outline has no edge and no measured copper.";
            notes.push(note("endless-plane", message).on_layer(&layer.name));
        }
        if !are_lands_known {
            let message = "The source does not say which copper is a land, so islands cannot be told from pads.";
            notes.push(note("lands-unknown", message));
        } else if layers.iter().any(|l| l.undecided_regions > 0) {
            let count: usize = layers.iter().map(|l| l.undecided_regions).sum();
            let count = u32::try_from(count).unwrap_or(u32::MAX);
            let message = "A piece of copper has no land, and only holes of unknown plating, so it may be an island.";
            notes.push(note("island-unknown", message).times(count));
        }
        Self { layers, notes }
    }
}

/// Whether the board says where its lands are. Artwork alone does not, and a board with tracks or vias has its pads too.
fn are_lands_known(measured: &Measurements<'_>) -> bool {
    let source = measured.source;
    let mut graphics = source.graphics.iter();
    !source.pads.is_empty()
        || !source.vias.is_empty()
        || !source.tracks.is_empty()
        || !source.fabrication.lands.is_empty()
        || !graphics.any(|g| g.layer.is_copper() && !g.clear && g.keepout.is_none())
}

/// The pieces of a layer that have neither a land nor a hole to another layer.
struct Sorted<'a> {
    /// Those without any hole that could join them.
    apart: Vec<&'a Region>,
    /// How many have only holes of unknown plating.
    unknown: usize,
}

fn sort<'a>(measured: &Measurements<'_>, layer: Layer, pieces: &'a LayerPieces) -> Sorted<'a> {
    // `Some(None)` is a hole of unknown plating.
    let mut joined: Vec<Option<Option<bool>>> = vec![None; pieces.regions.len()];
    let layers = measured.copper_layers();
    for (i, bore) in measured.bores.iter().enumerate() {
        let is_on = |&l: &Layer| l != layer && bore.span.contains(l);
        let plated = is_plated(measured, i);
        if plated == Some(false) || !layers.iter().any(is_on) {
            continue;
        }
        for &piece in pieces.touched.get(i).into_iter().flatten() {
            let joined = &mut joined[piece];
            *joined = Some(joined.flatten().or(plated));
        }
    }
    let mut out = Sorted {
        apart: Vec::new(),
        unknown: 0,
    };
    for ((region, has_land), joined) in pieces.regions.iter().zip(&pieces.has_land).zip(joined) {
        match joined {
            _ if *has_land => {}
            None => out.apart.push(region),
            Some(None) => out.unknown += 1,
            Some(Some(_)) => {}
        }
    }
    out
}

impl CopperIslands {
    fn of(layer: Layer, islands: &[&Region]) -> Self {
        let mut areas: Vec<(f64, &Region)> = islands.iter().map(|r| (r.area(), *r)).collect();
        areas.sort_by(|a, b| a.0.total_cmp(&b.0));
        let located = |found: Option<&(f64, &Region)>| {
            let &(value, region) = found?;
            let place = point(region.places_inside(1).into_iter().next()?);
            Some(Located {
                value,
                layer: Some(layer),
                from: place,
                to: place,
                owners: Vec::new(),
            })
        };
        Self {
            count: areas.len(),
            total_mm2: areas.iter().fold(0.0, |sum, a| sum + a.0),
            smallest_mm2: located(areas.first()),
            largest_mm2: located(areas.last()),
        }
    }
}
