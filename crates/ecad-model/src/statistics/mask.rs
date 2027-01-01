//! Openings and webs of the solder mask.

use std::collections::BTreeSet;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, millimetres, point};
use super::artwork::{
    Pieces, WidthSpread, WindowCoverage, distance, located, of_sides, overlap_pieces, place_in,
};
use super::edges::{Edges, Gap, Width, Widths, has_space};
use super::figures::micrometres;
use super::measure::{Land, counted, note};
use super::pads::LandUse;
use super::protection::Openings;
use super::windows::Windows;
use super::{DetailOptions, Distribution, Located, Measurements, MinimumState};
use crate::Diagnostic;
use crate::board::NetId;
use crate::fabrication::LandDefinition;
use crate::geometry::Contour;
use crate::layer::{Layer, Side};

/// Openings and webs of the solder mask.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MaskStatistics {
    /// Top and bottom. `None` where the source has no solder mask.
    pub sides: [Option<MaskSide>; 2],
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// The solder mask of one side.
///
/// An opening is a connected piece of the openings on the board. Of one that crosses the profile, the part on the board
/// counts.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MaskSide {
    /// How many openings there are.
    pub opening_count: usize,
    /// All openings together, with the holes in them, square millimetres.
    pub opening_area_mm2: f64,
    /// The areas of the openings, square millimetres. `None` without an opening.
    pub opening_areas_mm2: Option<Distribution>,
    /// The boundary of all openings, millimetres.
    pub opening_perimeter_mm: f64,
    /// How wide the openings are.
    pub opening_widths: WidthSpread,
    /// How wide the mask is between two openings, and between two edges of one.
    pub web_widths: WidthSpread,
    /// From an opening to the nearest edge of the board or of a cut-out, micrometres. 0 where an opening reaches it.
    pub min_opening_to_profile_um: Option<Located>,
    /// From the mask to the nearest edge of the board or of a cut-out, micrometres. 0 where the mask reaches it, as it
    /// does on most boards.
    pub min_mask_to_profile_um: Option<Located>,
    /// Bare laminate in the openings and in areas without a mask, square millimetres.
    pub exposed_substrate_mm2: Option<f64>,
    /// Copper that no mask covers, square millimetres.
    pub exposed_copper_mm2: Option<f64>,
    /// Mask on copper, square millimetres.
    pub mask_over_copper_mm2: Option<f64>,
    /// Mask on laminate, square millimetres.
    pub mask_over_substrate_mm2: Option<f64>,
    /// Mask over the mouths of drilled holes, square millimetres.
    pub mask_over_holes_mm2: Option<f64>,
    /// Which of copper and mask gives the pads their size. `None` when nothing tells the pads of this side.
    pub pads: Option<MaskPads>,
    /// How far openings go beyond their pads. `None` without a pad in an opening.
    pub expansion: Option<MaskExpansion>,
    /// From an opening to the nearest copper that does not belong in it, micrometres. 0 where it shows such copper.
    /// `None` when there is none.
    pub min_unrelated_copper_um: Option<Located>,
    /// The share of the board that openings take in windows of each size of [`DetailOptions::windows_mm`].
    pub opening_windows: Vec<WindowCoverage>,
    /// The share of the board that is exposed copper in the same windows.
    pub exposed_copper_windows: Vec<WindowCoverage>,
}

/// The pads of a side by what gives them their size. Lands of vias are not among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct MaskPads {
    /// Their openings lie wholly on their copper: solder mask defined.
    pub mask_defined: usize,
    /// Their copper lies wholly in an opening: not solder mask defined.
    pub copper_defined: usize,
    /// The mask covers part of their edge.
    pub mixed: usize,
    /// No opening shows them.
    pub unclassified: usize,
    /// Those that the source calls the other way round than their geometry shows.
    pub against_source: usize,
    /// Openings that show no known land, not even that of a via. They may show pads that nothing identifies.
    pub openings_without_land: usize,
}

/// From the edges of pads outwards to the edges of their openings, micrometres. It is below 0 where the mask covers a
/// pad.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct MaskExpansion {
    /// The smallest anywhere.
    pub min_um: Located,
    /// The largest anywhere.
    pub max_um: Located,
    /// The median over the pads of the median along the edge of each.
    pub median_um: f64,
}

impl MaskStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let without_outline = "Without an outline the areas of mask and laminate, distances to the profile and shares are unknown.";
        let mut of_windows = Vec::new();
        let windows = Windows::over(measured, options, &mut of_windows);
        let (sides, mut notes) = of_sides(measured, without_outline, |side, notes| {
            of_side(measured, side, (options, &windows), notes)
        });
        if sides.iter().any(Option::is_some) {
            notes.extend(of_windows);
        }
        Self { sides, notes }
    }
}

fn of_side(
    measured: &Measurements<'_>,
    side: Side,
    (options, windows): (&DetailOptions, &[Windows]),
    notes: &mut Vec<Diagnostic>,
) -> Option<MaskSide> {
    let (layer, copper) = (Layer::SolderMask(side), Layer::outer_copper(side));
    let name = measured.source.layer_name(layer);
    let of_artwork = measured.artwork_notes(layer);
    let is_noted = !of_artwork.is_empty();
    notes.extend(of_artwork);
    let Some(drawn) = measured.openings(side) else {
        if !is_noted {
            let missing = "The source has no solder mask on this side of the board.";
            notes.push(note("no-mask", missing).on_layer(name));
        }
        return None;
    };
    let board = measured.board_on(copper);
    let openings = board
        .as_ref()
        .map_or_else(|| drawn.clone(), |b| drawn.within(b));
    let pieces = Pieces::of(&openings);
    let widths = pieces.edges().widths(options.sample(), options.reach());
    let mut out = MaskSide {
        opening_count: pieces.all.len(),
        opening_area_mm2: openings.area(),
        opening_areas_mm2: Distribution::of(pieces.all.iter().map(Region::area)),
        opening_perimeter_mm: openings.perimeter(),
        opening_widths: WidthSpread::of(widths, layer, options),
        ..MaskSide::default()
    };
    let masked = measured.masked_board(side);
    out.web_widths = webs(measured, side, (drawn, &openings), masked.as_ref(), options);
    // The samples of round openings can miss the place where two are nearest.
    let nearest = pieces.spacing(layer, options);
    let sampled = out.web_widths.narrowest_um.as_ref().map(|l| l.value);
    if let Some(nearest) = nearest.filter(|n| sampled.is_none_or(|s| n.value < s)) {
        let ends = [millimetres(nearest.from), millimetres(nearest.to)];
        // Nothing is a web that a cut-out or a hole interrupts, wherever on the way it lies.
        let is_mask = if let Some(mask) = measured.mask_area(side) {
            mask.along_way(ends).iter().all(|&p| mask.contains(p))
        } else {
            let holes = measured.unspanned_holes(side).merged();
            !holes.along_way(ends).iter().any(|&p| holes.contains(p))
        };
        if is_mask {
            // Further away than the reach, an opening can still have a narrower web between two of its own edges.
            let is_near = nearest.value <= options.reach() * 1e3;
            if is_near || !pieces.all.iter().any(has_space) {
                out.web_widths.completeness.state = MinimumState::Exact;
            }
            out.web_widths.narrowest_um = Some(nearest);
        }
    }
    // Where an area with a stack of its own begins the board goes on, so that is no edge.
    if let Some(whole) = &measured.board {
        let profile = Edges::new([(0, whole)]);
        let reach = options.reach();
        let to_profile = |areas: &Pieces| areas.shortest(&profile, reach, |_, _| true);
        out.min_opening_to_profile_um = to_profile(&pieces).map(|(_, g)| distance(&g, layer));
        let mask = measured.mask_area(side).map(Pieces::of);
        let nearest = mask.as_ref().and_then(to_profile);
        out.min_mask_to_profile_um = nearest.map(|(_, g)| distance(&g, layer));
    }
    areas(measured, side, &mut out);
    for windows in windows {
        // Rounding leaves a hair in windows without board.
        let hair = windows.grid.cell * windows.grid.cell * 1e-6;
        let board = board.as_ref().map(|b| windows.grid.areas(b));
        let board = board.into_iter().flatten();
        let board: Vec<f64> = board.map(|a| if a > hair { a } else { 0.0 }).collect();
        let coverage = |region, layer| WindowCoverage::of(windows, &board, region, layer);
        out.opening_windows.push(coverage(&openings, layer));
        let shown = measured.exposed(side);
        if let Some(shown) = shown.filter(|_| out.exposed_copper_mm2.is_some()) {
            out.exposed_copper_windows.push(coverage(shown, copper));
        }
    }
    let (lands, uses) = (measured.lands(copper), measured.land_uses(copper));
    let filed = Openings::new(&openings);
    let shown = shown_lands(measured, (lands, uses), &filed, None);
    if measured.knows_lands(side) {
        let whole = whole_lands(measured, side, drawn, board.as_ref(), (lands, uses, &shown));
        let (openings, shown_whole) = match &whole {
            Some((openings, filed, shown)) => ((openings, *filed), shown),
            None => ((&pieces, &filed), &shown),
        };
        let with_land: BTreeSet<usize> = shown.iter().flat_map(|s| &s.openings).copied().collect();
        out.pads = Some(MaskPads {
            openings_without_land: pieces.all.len() - with_land.len(),
            ..count_pads(lands, shown_whole)
        });
        let is_turned = measured.options.inverted.contains(&layer);
        let profile = board.as_ref().filter(|_| is_turned);
        let cut = profile.map(|b| Edges::new([(0, b)]));
        out.expansion = expansion(lands, shown_whole, openings, cut.as_ref(), layer, options);
    } else {
        let unknown = "Nothing tells which copper is a pad, so the pads of this side and what gives them their size are unknown.";
        notes.push(note("unknown-lands", unknown).on_layer(measured.source.layer_name(copper)));
    }
    let (nearest, by_connection) =
        unrelated(measured, side, (&pieces, &filed), lands, &shown, options);
    out.min_unrelated_copper_um = nearest;
    if by_connection > 0 {
        let message = "No land with a net is in these openings. Copper that is not connected to what they show counts as unrelated.";
        notes.push(counted(by_connection, "unknown-nets", message).on_layer(name));
    }
    Some(out)
}

/// The mask between openings, which are given as drawn and on the board. Nothing is a web that the edge of the board or a
/// hole without mask interrupts.
fn webs(
    measured: &Measurements<'_>,
    side: Side,
    (drawn, openings): (&Region, &Region),
    board: Option<&Region>,
    options: &DetailOptions,
) -> WidthSpread {
    let outside = board.map_or_else(Region::default, |board| {
        let [a, b] = [board.bounds(), drawn.bounds()];
        let low = point([a[0].min(b[0]) - 1.0, a[1].min(b[1]) - 1.0]);
        let high = point([a[2].max(b[2]) + 1.0, a[3].max(b[3]) + 1.0]);
        Region::contour(&Contour::rect(low, high), 1.0).less(board)
    });
    let holes = measured.unspanned_holes(side).merged();
    let edges = Edges::new([(0, drawn), (1, &outside), (1, &holes)]);
    let Widths { found, mut beyond } = edges.gaps(options.sample(), options.reach());
    let between = found.into_iter().filter(|w| w.tags == [0, 0]);
    // Between openings beside the board, or at both edges of a cut-out, there is a gap and no mask.
    let between = between.filter(|w| {
        let middle = [0, 1].map(|k| f64::midpoint(w.from[k], w.to[k]));
        board.is_none_or(|b| b.contains(middle))
    });
    let is_shown = |p: Xy| board.is_none_or(|b| b.contains(p));
    beyond.retain(|b| b.tag == 0 && is_shown(b.from));
    let found: Vec<Width> = between.collect();
    if found.is_empty() && !has_space(openings) {
        beyond.clear();
    }
    WidthSpread::of(Widths { found, beyond }, Layer::SolderMask(side), options)
}

/// What the mask covers and what it shows. The five areas and the open holes make up the board.
fn areas(measured: &Measurements<'_>, side: Side, out: &mut MaskSide) {
    let copper = Layer::outer_copper(side);
    let metal = measured.copper_area(copper).map(Region::area);
    let shown = measured.exposed(side).map(Region::area);
    out.exposed_copper_mm2 = shown.filter(|_| metal.is_some());
    // All finished copper that no opening shows is under the mask.
    out.mask_over_copper_mm2 = metal.zip(shown).map(|(m, s)| (m - s).max(0.0));
    let mouths = measured.holes(|b| b.opens(copper)).merged();
    let mask = measured.mask_area(side);
    let over_holes = mask.map(|m| m.within(&mouths).area());
    out.mask_over_holes_mm2 = over_holes;
    let on_board = mask.map(Region::area).zip(over_holes).map(|(m, h)| m - h);
    let over_copper = out.mask_over_copper_mm2;
    out.mask_over_substrate_mm2 = on_board.zip(over_copper).map(|(m, c)| (m - c).max(0.0));
    let face = measured.drilled_board(copper).map(Region::area);
    let open = face.zip(on_board).map(|(f, m)| f - m);
    let exposed = open.zip(out.exposed_copper_mm2);
    out.exposed_substrate_mm2 = exposed.map(|(o, c)| (o - c).max(0.0));
}

/// Which of copper and mask gives a pad its size.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Defined {
    Mask,
    Copper,
    Mixed,
}

/// A land and the openings that show it.
struct Shown {
    region: Region,
    /// The numbers of the openings.
    openings: Vec<usize>,
    /// `None` when no opening shows the land.
    defined: Option<Defined>,
    /// Whether the land is a pad.
    is_pad: bool,
}

/// The lands and the openings as drawn, where the profile cuts either: an opening that goes around a land beyond the edge
/// of the board is no smaller than the land. A land that no opening on the board shows is not shown. `None` where nothing
/// is cut.
///
/// A mask that is drawn the other way round has no openings beyond the board, so there the lands end at it too.
fn whole_lands<'a>(
    measured: &'a Measurements<'_>,
    side: Side,
    drawn: &Region,
    board: Option<&Region>,
    (lands, uses, on_board): (&[Land], &[LandUse], &[Shown]),
) -> Option<(Pieces, &'a Openings, Vec<Shown>)> {
    let board = board?;
    let is_turned = measured.options.inverted.contains(&Layer::SolderMask(side));
    if !is_turned && drawn.clone().less(board).is_empty() {
        return None;
    }
    let filed = measured.filed_openings(side)?;
    let clip = is_turned.then_some(board);
    let mut shown = shown_lands(measured, (lands, uses), filed, clip);
    for (whole, on_board) in shown.iter_mut().zip(on_board) {
        if on_board.defined.is_none() {
            whole.defined = None;
        }
    }
    Some((Pieces::of(drawn), filed, shown))
}

fn shown_lands(
    measured: &Measurements<'_>,
    (lands, uses): (&[Land], &[LandUse]),
    openings: &Openings,
    clip: Option<&Region>,
) -> Vec<Shown> {
    // Edges that lie on each other can differ by the tolerance of a curve, so such a strip counts for nothing.
    let strip = measured.options.tolerance.max(1.0) / 1e6;
    let show = |(land, land_use): (&Land, &LandUse)| {
        let region = match clip {
            Some(board) => land.region.within(board),
            None => land.region.clone(),
        };
        let least = region.perimeter() * strip;
        let mut shared = openings.shared(&region);
        shared.retain(|(_, area)| *area > least);
        let both = shared.iter().fold(0.0, |sum, (_, area)| sum + area);
        let open = shared
            .iter()
            .fold(0.0, |sum, (i, _)| sum + openings.area(*i));
        let defined = (!shared.is_empty()).then(|| {
            if region.area() - both <= least {
                Defined::Copper
            } else if open - both <= least {
                Defined::Mask
            } else {
                Defined::Mixed
            }
        });
        Shown {
            region,
            openings: shared.into_iter().map(|(i, _)| i).collect(),
            defined,
            is_pad: land_use.is_pad(),
        }
    };
    lands.iter().zip(uses).map(show).collect()
}

fn count_pads(lands: &[Land], shown: &[Shown]) -> MaskPads {
    let mut pads = MaskPads::default();
    for (land, shown) in lands.iter().zip(shown).filter(|(_, s)| s.is_pad) {
        let opposite = match shown.defined {
            Some(Defined::Mask) => {
                pads.mask_defined += 1;
                Some(LandDefinition::Copper)
            }
            Some(Defined::Copper) => {
                pads.copper_defined += 1;
                Some(LandDefinition::SolderMask)
            }
            Some(Defined::Mixed) => {
                pads.mixed += 1;
                None
            }
            None => {
                pads.unclassified += 1;
                None
            }
        };
        if opposite.is_some() && land.definition == opposite {
            pads.against_source += 1;
        }
    }
    pads
}

/// This near to the profile an edge lies on it, millimetres.
const ON_PROFILE: f64 = 1e-5;

/// Places along some edges: the ends and the middle of each, and one every `step` millimetres.
fn along_edges(edges: impl IntoIterator<Item = [Xy; 2]>, step: f64) -> impl Iterator<Item = Xy> {
    edges.into_iter().flat_map(move |[a, b]| {
        let long = (b[0] - a[0]).hypot(b[1] - a[1]);
        let parts = ((long / step).ceil().clamp(1.0, 1e6) as usize).next_multiple_of(2);
        (0..parts).map(move |i| {
            let t = i as f64 / parts as f64;
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        })
    })
}

/// How far the openings go beyond the pads. Where the opening is the outer one it is measured from the edge of the pad,
/// and where the pad is, from the edge of the opening: an even margin has one value then, at the corners too. Edges on the
/// profile in `cut` are none of either.
fn expansion(
    lands: &[Land],
    shown: &[Shown],
    (pieces, filed): (&Pieces, &Openings),
    cut: Option<&Edges>,
    layer: Layer,
    options: &DetailOptions,
) -> Option<MaskExpansion> {
    let step = options.sample();
    let open_edges = pieces.edges();
    let land_edges = Edges::new(shown.iter().map(|s| &s.region).enumerate());
    let is_cut = |p: Xy| {
        let near = cut.and_then(|profile| profile.from_place(p, ON_PROFILE, |_| true));
        near.is_some()
    };
    let is_whole = |[a, b]: [Xy; 2]| {
        let middle = [0, 1].map(|k| f64::midpoint(a[k], b[k]));
        !(is_cut(a) && is_cut(b) && is_cut(middle))
    };
    let nearest = |edges: &Edges, p: Xy, of_it: &dyn Fn(usize) -> bool| -> Option<Gap> {
        edges.nearest_to([p, p], f64::INFINITY, |tag, ends| {
            of_it(tag) && is_whole(ends)
        })
    };
    let mut medians = Vec::new();
    let mut ends: Option<[Located; 2]> = None;
    let pads = lands.iter().zip(shown).enumerate();
    for (number, (land, shown)) in pads.filter(|(_, (_, s))| s.is_pad) {
        let Some(defined) = shown.defined else {
            continue;
        };
        let of_it = |tag| shown.openings.binary_search(&tag).is_ok();
        let mut found: Vec<(f64, Xy, Xy)> = Vec::new();
        if defined != Defined::Mask {
            let places = along_edges(shown.region.edges(), step);
            let is_open = |p: Xy| defined == Defined::Copper || filed.at(p).is_some_and(of_it);
            for p in places.filter(|&p| is_open(p) && !is_cut(p)) {
                let gap = nearest(open_edges, p, &of_it);
                found.extend(gap.map(|g| (g.width, g.from, g.to)));
            }
        }
        if defined != Defined::Copper {
            // What of its openings is not near the land is not on it.
            let near = open_edges.near_box(shown.region.bounds(), of_it);
            let places = along_edges(near, step);
            let is_land = |p: Xy| defined == Defined::Mask || shown.region.contains(p);
            for p in places.filter(|&p| is_land(p) && !is_cut(p)) {
                let gap = nearest(&land_edges, p, &|tag| tag == number);
                found.extend(gap.map(|g| (-g.width, g.to, g.from)));
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        medians.extend(Distribution::of(found.iter().map(|f| f.0)).map(|d| d.median));
        let place = |&(width, from, to): &(f64, Xy, Xy)| Located {
            owners: vec![land.owner],
            ..located(micrometres(width), layer, from, to)
        };
        let (Some(least), Some(most)) = (found.first(), found.last()) else {
            continue;
        };
        let (least, most) = (place(least), place(most));
        if let Some([min, max]) = &mut ends {
            if least.value < min.value {
                *min = least;
            }
            if most.value > max.value {
                *max = most;
            }
        } else {
            ends = Some([least, most]);
        }
    }
    let [min_um, max_um] = ends?;
    Some(MaskExpansion {
        min_um,
        max_um,
        median_um: micrometres(Distribution::of(medians)?.median),
    })
}

/// The shortest way from an opening to copper that does not belong in it, and the number of openings for which only
/// the connection of the copper could tell.
fn unrelated(
    measured: &Measurements<'_>,
    side: Side,
    (pieces, filed): (&Pieces, &Openings),
    lands: &[Land],
    shown: &[Shown],
    options: &DetailOptions,
) -> (Option<Located>, usize) {
    let (layer, copper) = (Layer::SolderMask(side), Layer::outer_copper(side));
    let nets = measured.net_copper(copper);
    let mut metal: Vec<(Option<NetId>, Region)> = Vec::new();
    for (&net, region) in nets {
        if net.is_some() {
            metal.push((net, region.clone()));
        } else {
            metal.extend(region.pieces().map(|piece| (None, piece)));
        }
    }
    if nets.is_empty() {
        let whole = measured.copper_area(copper).into_iter();
        metal.extend(whole.flat_map(Region::pieces).map(|piece| (None, piece)));
    }
    let mut land_nets: Vec<BTreeSet<NetId>> = vec![BTreeSet::new(); pieces.all.len()];
    for (land, shown) in lands.iter().zip(shown) {
        for &i in &shown.openings {
            land_nets[i].extend(land.net);
        }
    }
    // The metal that each opening shows, and the largest piece of it that does not belong there.
    let mut seen: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); pieces.all.len()];
    let mut wrong: Option<(f64, Xy)> = None;
    for (number, (net, region)) in metal.iter().enumerate() {
        let open = filed.gathered(region.bounds());
        let overlap = region.within(&open);
        let parts = overlap_pieces(&overlap).filter_map(|(part, _)| place_in(&part));
        let shows: BTreeSet<usize> = parts.filter_map(|place| filed.at(place)).collect();
        for i in shows {
            seen[i].insert(number);
            let is_wrong =
                net.is_some_and(|n| !land_nets[i].is_empty() && !land_nets[i].contains(&n));
            if !is_wrong {
                continue;
            }
            // The tiles may have cut the overlap, so its largest piece is that with the whole opening.
            for (part, area) in overlap_pieces(&region.within(&pieces.all[i])) {
                if wrong.is_none_or(|(most, _)| area > most) {
                    wrong = place_in(&part).map(|place| (area, place)).or(wrong);
                }
            }
        }
    }
    let by_connection = land_nets.iter().filter(|nets| nets.is_empty()).count();
    if let Some((_, place)) = wrong {
        return (Some(located(0.0, layer, place, place)), by_connection);
    }
    let is_unrelated = |i: usize, number: usize| {
        let is_shown = seen[i].contains(&number);
        match metal.get(number).and_then(|(net, _)| *net) {
            Some(net) if !land_nets[i].is_empty() => !land_nets[i].contains(&net),
            _ => !is_shown,
        }
    };
    // An opening without unrelated copper would look all over the board for it.
    let has_unrelated = |i: usize| (0..metal.len()).any(|number| is_unrelated(i, number));
    let with: Vec<usize> = (0..pieces.all.len())
        .filter(|&i| has_unrelated(i))
        .collect();
    let from = Pieces::new(with.iter().map(|&i| pieces.all[i].clone()).collect());
    let edges = Edges::new(metal.iter().map(|(_, region)| region).enumerate());
    let nearest = from.shortest(&edges, options.reach(), |i, number| {
        is_unrelated(with[i], number)
    });
    (nearest.map(|(_, gap)| distance(&gap, layer)), by_connection)
}
