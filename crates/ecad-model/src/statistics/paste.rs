//! Openings of the paste stencil and what they cover.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::Region;
use super::artwork::{Pieces, WidthSpread, of_sides, overlap_pieces};
use super::measure::{Land, SIDES, note};
use super::pads::{LandUse, PadMounting};
use super::{DetailOptions, Distribution, Located, Measurements, Surface, percent};
use crate::board::PadKind;
use crate::fabrication::LandFunction;
use crate::geometry::Point;
use crate::layer::{Layer, Side};
use crate::{Diagnostic, Owner};

/// Openings of the paste stencil and what they cover.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct PasteStatistics {
    /// Top and bottom. `None` where the source has no paste layer, which does not mean that the pads get no paste.
    pub sides: [Option<PasteSide>; 2],
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// The paste on each face alone, without its apertures and pads.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct PasteSurfaces {
    /// Top and bottom. `None` where the source has no paste layer.
    pub sides: [Option<Surface>; 2],
    /// The objects of these layers that have no area here.
    pub notes: Vec<Diagnostic>,
}

/// The paste artwork of one side.
///
/// An aperture is a connected piece of the artwork that lies at least in part on the board. It counts as drawn.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct PasteSide {
    /// The face of the board under paste, square millimetres. Open holes are not part of the face.
    pub covered_mm2: f64,
    /// The rest of the face, square millimetres. `None` without an outline.
    pub uncovered_mm2: Option<f64>,
    /// The share of the face under paste, percent. `None` without an outline.
    pub covered_percent: Option<f64>,
    /// The share of the rest, percent. `None` without an outline.
    pub uncovered_percent: Option<f64>,
    /// How many apertures there are.
    pub aperture_count: usize,
    /// The areas of the apertures, square millimetres. `None` without an aperture.
    pub aperture_areas_mm2: Option<Distribution>,
    /// The boundary of all apertures, millimetres.
    pub aperture_perimeter_mm: f64,
    /// How wide the apertures are.
    pub aperture_widths: WidthSpread,
    /// The narrowest space between two apertures, micrometres. `None` for fewer than two.
    pub min_spacing_um: Option<Located>,
    /// What the pads of this side get. `None` when nothing tells the pads.
    pub pads: Option<PastePads>,
}

/// Paste on the pads of a side.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct PastePads {
    /// Every surface pad, and every other pad that has paste on it.
    pub pads: Vec<PadPaste>,
    /// How many surface pads there are.
    pub surface_pads: usize,
    /// Surface pads without paste on them.
    pub without_paste: usize,
    /// How many apertures lie on each of `pads`. `None` without one.
    pub apertures_per_pad: Option<Distribution>,
    /// Apertures that lie on no pad.
    pub apertures_without_pad: usize,
    /// Paste as drawn that lies on no pad, square millimetres.
    pub outside_pads_mm2: f64,
    /// The area of the apertures of a pad to that of its copper, percent, over the pads with paste.
    pub ratio_percent: Option<Distribution>,
    /// The part of the copper of a pad under paste, percent, over the pads with paste.
    pub overlap_percent: Option<Distribution>,
    /// `ratio_percent` of the thermal pads alone. `None` where the source calls no pad with paste a thermal one.
    pub thermal_ratio_percent: Option<Distribution>,
    /// `overlap_percent` of the thermal pads alone.
    pub thermal_overlap_percent: Option<Distribution>,
}

/// Paste on one pad.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct PadPaste {
    /// The pad, or the graphic that is one.
    pub owner: Owner,
    /// Its place.
    pub position: Point,
    /// What the source says that it is for.
    pub function: Option<LandFunction>,
    /// The apertures that lie on it.
    pub apertures: usize,
    /// Its copper as drawn, with holes, square millimetres.
    pub copper_mm2: f64,
    /// The area of its apertures, square millimetres. One that lies on several pads is shared out by how much of it is
    /// on each.
    pub aperture_mm2: f64,
    /// Its copper under paste, square millimetres.
    pub overlap_mm2: f64,
    /// The area of its apertures to that of its copper, percent. It is above 100 where they are larger.
    pub ratio_percent: f64,
    /// The part of its copper under paste, percent.
    pub overlap_percent: f64,
}

impl PasteSurfaces {
    pub(super) fn of(measured: &Measurements<'_>) -> Self {
        let mut notes = Vec::new();
        let sides = SIDES.map(|side| {
            let surface = covered(measured, side, measured.stencil(side)?);
            notes.extend(measured.artwork_notes(Layer::SolderPaste(side)));
            Some(surface)
        });
        Self { sides, notes }
    }
}

/// The paste on the face of a side, and the rest of the face.
fn covered(measured: &Measurements<'_>, side: Side, drawn: &Region) -> Surface {
    if let Some(face) = measured.face(side).map(Region::merged) {
        Surface::new(drawn.within(&face).area(), Some(face.area()))
    } else {
        let holes = measured.holes(|b| b.opens(Layer::outer_copper(side)));
        Surface::new(drawn.clone().less(&holes).area(), None)
    }
}

impl PasteStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let without_outline = "Without an outline the face beside the paste is unknown.";
        let (sides, notes) = of_sides(measured, without_outline, |side, notes| {
            of_side(measured, side, options, notes)
        });
        Self { sides, notes }
    }
}

fn of_side(
    measured: &Measurements<'_>,
    side: Side,
    options: &DetailOptions,
    notes: &mut Vec<Diagnostic>,
) -> Option<PasteSide> {
    let (layer, copper) = (Layer::SolderPaste(side), Layer::outer_copper(side));
    let board = measured.source;
    let Some(drawn) = measured.stencil(side) else {
        let missing =
            "The source has no paste layer on this side, so nothing tells which pads get paste.";
        notes.push(note("no-paste", missing).on_layer(board.layer_name(layer)));
        return None;
    };
    notes.extend(measured.artwork_notes(layer));
    let surface = covered(measured, side, drawn);
    let (covered, uncovered) = (surface.covered_mm2, surface.uncovered_mm2);
    let whole = uncovered.map(|rest| covered + rest);
    let share = |part: f64| whole.and_then(|w| percent(part, w));
    let apertures = Pieces::new(on_board(drawn, measured.board_on(copper).as_ref()));
    let edges = apertures.edges();
    let widths = edges.widths(options.sample(), options.reach());
    let pads = if measured.knows_lands(side) {
        Some(pads(measured, side, &apertures))
    } else {
        let unknown = "Nothing tells which copper is a pad, so the paste on the pads of this side is unknown.";
        notes.push(note("unknown-lands", unknown).on_layer(board.layer_name(copper)));
        None
    };
    let rows = pads.iter().flat_map(|p| &p.pads);
    let functions = rows.map(|p| p.function);
    if functions.clone().next().is_some() && functions.flatten().next().is_none() {
        let unknown = "The source does not say what the pads of this side are for, so thermal pads are not told apart.";
        notes.push(note("unknown-functions", unknown).on_layer(board.layer_name(copper)));
    }
    Some(PasteSide {
        covered_mm2: covered,
        uncovered_mm2: uncovered,
        covered_percent: share(covered),
        uncovered_percent: uncovered.and_then(share),
        aperture_count: apertures.all.len(),
        aperture_areas_mm2: Distribution::of(apertures.all.iter().map(Region::area)),
        aperture_perimeter_mm: apertures.all.iter().fold(0.0, |sum, a| sum + a.perimeter()),
        aperture_widths: WidthSpread::of(widths, layer, options),
        min_spacing_um: apertures.spacing(layer, options),
        pads,
    })
}

/// The pieces of the artwork that the board has a part of, each whole.
fn on_board(drawn: &Region, board: Option<&Region>) -> Vec<Region> {
    let pieces = drawn.pieces();
    match board {
        Some(board) if !drawn.clone().less(board).is_empty() => pieces
            .filter(|piece| piece.within(board).area() > 0.0)
            .collect(),
        _ => pieces.collect(),
    }
}

/// Whether a land is one that paste is meant for: on the surface, and neither a via nor a mark, a test point or a
/// contact.
fn takes_paste(measured: &Measurements<'_>, land: &Land, land_use: LandUse) -> bool {
    match land.function {
        Some(LandFunction::SurfaceMount | LandFunction::Bga | LandFunction::Thermal) => true,
        Some(
            LandFunction::ThroughHole
            | LandFunction::Connector
            | LandFunction::Via
            | LandFunction::Test
            | LandFunction::Castellated
            | LandFunction::Fiducial
            | LandFunction::Mechanical,
        ) => false,
        None => {
            if let Owner::Pad(i) = land.owner {
                let pad = measured.source.pads.get(i);
                return pad.is_some_and(|p| p.kind == PadKind::Smd && p.drill.is_none());
            }
            land_use == LandUse::Pad(PadMounting::Unknown) || is_over_vias(measured, land)
        }
    }
}

/// Whether nothing says what a land is for, and it has several holes in it: those are vias under a pad.
fn is_over_vias(measured: &Measurements<'_>, land: &Land) -> bool {
    let is_drawn = land.function.is_none() && matches!(land.owner, Owner::Graphic(_));
    is_drawn && measured.has_several_holes(land)
}

fn pads(measured: &Measurements<'_>, side: Side, apertures: &Pieces) -> PastePads {
    let layer = Layer::outer_copper(side);
    let lands = measured.lands(layer).iter().zip(measured.land_uses(layer));
    let lands = lands.filter(|(l, land_use)| land_use.is_pad() || is_over_vias(measured, l));
    let lands: Vec<(&Land, &LandUse)> = lands.collect();
    // The paste of each aperture on each land, and on all lands that it touches.
    let mut on_all = vec![0.0; apertures.all.len()];
    let mut on_each: Vec<Vec<(usize, f64)>> = Vec::with_capacity(lands.len());
    let mut metal = Region::default();
    for (land, _) in &lands {
        let near = apertures.near(land.region.bounds());
        let shared = near.map(|(i, a)| (i, a.within(&land.region).area()));
        // Less is where two edges lie on each other.
        let shared: Vec<_> = shared.filter(|(_, area)| *area > 1e-6).collect();
        for (i, area) in &shared {
            on_all[*i] += area;
        }
        on_each.push(shared);
        metal.add(land.region.clone());
    }
    let mut out = PastePads {
        apertures_without_pad: on_all.iter().filter(|a| **a <= 0.0).count(),
        ..PastePads::default()
    };
    let mut paste = Region::default();
    apertures.all.iter().for_each(|a| paste.add(a.clone()));
    out.outside_pads_mm2 =
        overlap_pieces(&paste.less(&metal).merged()).fold(0.0, |sum, (_, area)| sum + area);
    for ((land, land_use), shared) in lands.iter().zip(&on_each) {
        let is_surface = takes_paste(measured, land, **land_use);
        out.surface_pads += usize::from(is_surface);
        out.without_paste += usize::from(is_surface && shared.is_empty());
        let copper = land.region.area();
        if copper <= 0.0 || (!is_surface && shared.is_empty()) {
            continue;
        }
        let area = |i: usize| apertures.all.get(i).map_or(0.0, Region::area);
        let aperture = shared
            .iter()
            .fold(0.0, |sum, &(i, part)| sum + area(i) * part / on_all[i]);
        let overlap = shared.iter().fold(0.0, |sum, (_, part)| sum + part);
        out.pads.push(PadPaste {
            owner: land.owner,
            position: land.position,
            function: land.function,
            apertures: shared.len(),
            copper_mm2: copper,
            aperture_mm2: aperture,
            overlap_mm2: overlap,
            ratio_percent: aperture / copper * 100.0,
            overlap_percent: overlap / copper * 100.0,
        });
    }
    out.apertures_per_pad = Distribution::of(out.pads.iter().map(|p| p.apertures as f64));
    let pasted = || out.pads.iter().filter(|p| p.apertures > 0);
    let thermal = || pasted().filter(|p| p.function == Some(LandFunction::Thermal));
    let ratio = |p: &PadPaste| p.ratio_percent;
    let overlap = |p: &PadPaste| p.overlap_percent;
    out.ratio_percent = Distribution::of(pasted().map(ratio));
    out.overlap_percent = Distribution::of(pasted().map(overlap));
    out.thermal_ratio_percent = Distribution::of(thermal().map(ratio));
    out.thermal_overlap_percent = Distribution::of(thermal().map(overlap));
    out
}
