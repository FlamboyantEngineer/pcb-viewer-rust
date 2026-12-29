//! Widths of conductors and copper, and clearances.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::edges::{Edges, Gap, Width, runs_by};
use super::figures::least;
use super::holes::Bore;
use super::measure::{Feature, millimetres, note};
use super::pieces::{LayerPieces, are_apart, filled, is_plated};
use super::strokes::Conductors;
use super::{DetailOptions, Distribution, Interval, Located, Measurements, intervals};
use crate::board::NetId;
use crate::layer::Layer;
use crate::{Diagnostic, Owner};

/// Widths of conductors and copper, and clearances.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ConductorStatistics {
    /// The copper layers from the top.
    pub layers: Vec<ConductorLayer>,
    /// The smallest value of each measurement over all layers.
    pub limits: ConductorLimits,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// The spread of one measurement on one layer.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct Spread {
    /// The values. The smallest is that of `least_um`, which can lie between two samples. `None` when there is none.
    pub spread_um: Option<Distribution>,
    /// The smallest value and both ends of it.
    pub least_um: Option<Located>,
    /// How many values lie in each interval of [`DetailOptions::width_intervals_um`]. The weight is a length in
    /// millimetres where the field says so, and else the count.
    pub intervals_um: Vec<Interval>,
    /// Objects without a value, because nothing is across from them within [`DetailOptions::reach_mm`]. For
    /// [`ConductorLayer::net_clearance`] they are samples.
    pub beyond_reach: usize,
}

/// The smallest value of each measurement of a board.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ConductorLimits {
    /// Of [`ConductorLayer::nominal`].
    pub nominal_um: Option<Located>,
    /// Of [`ConductorLayer::width`].
    pub width_um: Option<Located>,
    /// Of [`ConductorLayer::neck`].
    pub neck_um: Option<Located>,
    /// Of [`ConductorLayer::gap`].
    pub gap_um: Option<Located>,
    /// Of [`ConductorLayer::piece_gap`].
    pub piece_gap_um: Option<Located>,
    /// Of [`ConductorLayer::net_clearance`].
    pub net_clearance_um: Option<Located>,
    /// Of [`ConductorLayer::to_edge`].
    pub to_edge_um: Option<Located>,
    /// Of [`ConductorLayer::to_cutout`].
    pub to_cutout_um: Option<Located>,
    /// Of [`ConductorLayer::to_unplated_hole`].
    pub to_unplated_hole_um: Option<Located>,
    /// Of [`ConductorLayer::to_plated_hole`].
    pub to_plated_hole_um: Option<Located>,
}

/// The widths and clearances of the finished copper of one layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct ConductorLayer {
    /// The layer.
    pub layer: Layer,
    /// Its name in the source.
    pub name: String,
    /// The width of the pen of each conductor. The mean, the deviation and the percentiles are those of its length, and
    /// so is the weight of the intervals. `None` when the source draws all copper as areas.
    pub nominal: Option<Spread>,
    /// How wide the copper is along its boundary, whatever it was drawn with. A plated hole within the copper counts as
    /// copper here, because its wall conducts. The weight is the length of the boundary.
    pub width: Spread,
    /// The narrowest place of each neck: a stretch that ends in wider copper.
    pub neck: Spread,
    /// The narrowest width of each connected piece of copper.
    pub piece_width: Spread,
    /// How wide the gaps are along the boundary of the copper, with slots and notches in one piece. A drilled hole within
    /// the copper is no gap. The weight is the length of the boundary.
    pub gap: Spread,
    /// The shortest way from each piece of copper to another one.
    pub piece_gap: Spread,
    /// The shortest way to copper of another net, along the boundary of copper whose net is known. The weight is the
    /// length of the boundary. `None` when no copper of the layer has a known net.
    pub net_clearance: Option<Spread>,
    /// The shortest way from each piece of copper to the outer edge of the board. `None` without an outline.
    pub to_edge: Option<Spread>,
    /// The shortest way from each piece of copper to a cut-out. `None` without an outline.
    pub to_cutout: Option<Spread>,
    /// The shortest way from the wall of each unplated hole to copper.
    pub to_unplated_hole: Spread,
    /// The shortest way from the wall of each plated hole to copper that does not belong to it.
    pub to_plated_hole: Spread,
    /// Holes that are in neither of the two, because their plating or their own copper is not known.
    pub undecided_holes: usize,
}

impl ConductorStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let conductors = Conductors::of(measured);
        let mut notes = conductors.notes();
        let finder = Finder {
            measured,
            starts: &options.width_intervals_um,
            step: options.sample(),
            reach: options.reach(),
            outer: measured
                .board
                .as_ref()
                .map(|b| edges_of(&b.enclosing(false))),
            inner: measured
                .board
                .as_ref()
                .map(|b| edges_of(&b.enclosing(true))),
            holes: holes(measured),
        };
        let layers: Vec<ConductorLayer> = measured
            .copper_layers()
            .into_iter()
            .map(|layer| finder.layer(layer, &conductors))
            .collect();
        if measured.board.is_none() {
            let message = "The board has no outline, so copper has no distance to its edge.";
            notes.push(note("no-outline", message));
        }
        for layer in layers
            .iter()
            .filter(|l| !measured.pieces().contains_key(&l.layer))
        {
            let message = "A negative plane without an outline has no edge and no measured copper.";
            notes.push(note("endless-plane", message).on_layer(&layer.name));
        }
        let nets = || measured.pieces().values().flat_map(|l| &l.nets);
        let unnamed = nets().filter(|n| n.is_empty()).count();
        if unnamed > 0 {
            let message =
                "A piece of copper has no known net, so its clearance to other nets is unknown.";
            let times = u32::try_from(unnamed).unwrap_or(u32::MAX);
            notes.push(note("copper-without-net", message).times(times));
        }
        let undecided: usize = layers.iter().map(|l| l.undecided_holes).sum();
        if undecided > 0 {
            let message = "A hole of unknown plating, or a plated one that touches no copper and has no net, is in no \
                           clearance. It counts once for each layer.";
            let times = u32::try_from(undecided).unwrap_or(u32::MAX);
            notes.push(note("hole-undecided", message).times(times));
        }
        Self {
            limits: limits(&layers),
            layers,
            notes,
        }
    }
}

/// Rounded to 10 nm. Areas have their corners on a grid of up to 1 nm, and without this a width of 200 µm would be in the
/// interval below as often as in its own.
fn micrometres(mm: f64) -> f64 {
    (mm * 1e5).round() / 1e2
}

fn edges_of(region: &Region) -> Edges {
    Edges::new([(0, region)])
}

fn limits(layers: &[ConductorLayer]) -> ConductorLimits {
    let over = |of: fn(&ConductorLayer) -> Option<&Spread>| {
        least(layers.iter().filter_map(|l| of(l)?.least_um.clone()))
    };
    ConductorLimits {
        nominal_um: over(|l| l.nominal.as_ref()),
        width_um: over(|l| Some(&l.width)),
        neck_um: over(|l| Some(&l.neck)),
        gap_um: over(|l| Some(&l.gap)),
        piece_gap_um: over(|l| Some(&l.piece_gap)),
        net_clearance_um: over(|l| l.net_clearance.as_ref()),
        to_edge_um: over(|l| l.to_edge.as_ref()),
        to_cutout_um: over(|l| l.to_cutout.as_ref()),
        to_unplated_hole_um: over(|l| Some(&l.to_unplated_hole)),
        to_plated_hole_um: over(|l| Some(&l.to_plated_hole)),
    }
}

/// A hole and the copper that belongs to it.
struct Drilled<'a> {
    bore: &'a Bore,
    region: Region,
    /// `None` when it is not known.
    plated: Option<bool>,
    nets: Vec<NetId>,
    /// The numbers of the [conductors](LayerPieces::conductors) that its wall touches.
    conductors: Vec<usize>,
}

fn holes<'a>(measured: &'a Measurements<'_>) -> Vec<Drilled<'a>> {
    let bores = measured.bores.iter().enumerate();
    bores
        .map(|(i, bore)| {
            let mut nets: Vec<NetId> = bore.owner.net(measured.source).into_iter().collect();
            let is_named = !nets.is_empty();
            let mut conductors = Vec::new();
            for layer in measured.pieces().values() {
                for &piece in layer.touched.get(i).into_iter().flatten() {
                    conductors.push(layer.conductors[piece]);
                    if !is_named {
                        nets.extend(&layer.nets[piece]);
                    }
                }
            }
            Drilled {
                bore,
                region: measured.hole(bore),
                plated: is_plated(measured, i),
                nets,
                conductors,
            }
        })
        .collect()
}

impl Drilled<'_> {
    /// Whether a piece of copper is not this hole's own: by the nets of both, or else because nothing joins them.
    fn is_apart(&self, pieces: &LayerPieces, piece: usize) -> bool {
        are_apart(&self.nets, &pieces.nets[piece])
            .unwrap_or_else(|| !self.conductors.contains(&pieces.conductors[piece]))
    }
}

/// One layer that is looked at.
struct Sheet<'a> {
    layer: Layer,
    pieces: &'a LayerPieces,
    /// The copper of each object with its box, millimetres.
    features: Vec<([f64; 4], &'a Feature)>,
}

impl Sheet<'_> {
    /// The places that limit a measurement, with the objects at both ends.
    fn located(&self, gap: Gap, hole: Option<Owner>) -> Located {
        let mut owners: Vec<Owner> = hole.into_iter().collect();
        for end in [gap.from, gap.to] {
            let is_near = |b: &[f64; 4]| {
                (0..2).all(|k| b[k] - ROUNDING <= end[k] && end[k] <= b[k + 2] + ROUNDING)
            };
            let near = self.features.iter().filter(|(b, _)| is_near(b));
            let mut at_end = near.filter(|(_, f)| runs_by(&f.region, end, ROUNDING));
            // At most one object for each end.
            if owners.len() < 2
                && let Some((_, found)) = at_end.next()
                && !owners.contains(&found.owner)
            {
                owners.push(found.owner);
            }
        }
        Located {
            value: micrometres(gap.width),
            layer: Some(self.layer),
            from: point(gap.from),
            to: point(gap.to),
            owners,
        }
    }
}

struct Finder<'a> {
    measured: &'a Measurements<'a>,
    starts: &'a [f64],
    step: f64,
    reach: f64,
    outer: Option<Edges>,
    inner: Option<Edges>,
    holes: Vec<Drilled<'a>>,
}

/// The smallest of some gaps.
fn smallest(gaps: impl IntoIterator<Item = Gap>) -> Option<Gap> {
    gaps.into_iter()
        .reduce(|a, b| if b.width < a.width { b } else { a })
}

fn gap_of(width: &Width) -> Gap {
    Gap {
        width: width.width,
        from: width.from,
        to: width.to,
        tag: width.tags[1],
    }
}

impl Finder<'_> {
    fn layer(&self, layer: Layer, conductors: &Conductors) -> ConductorLayer {
        let mut out = ConductorLayer {
            layer,
            name: self.measured.source.layer_name(layer).into_owned(),
            nominal: (!conductors.is_unknown).then(|| self.nominal(layer, conductors)),
            width: self.none(),
            neck: self.none(),
            piece_width: self.none(),
            gap: self.none(),
            piece_gap: self.none(),
            net_clearance: None,
            to_edge: None,
            to_cutout: None,
            to_unplated_hole: self.none(),
            to_plated_hole: self.none(),
            undecided_holes: 0,
        };
        if let Some(pieces) = self.measured.pieces().get(&layer) {
            let features = self.measured.features(layer).iter();
            let sheet = Sheet {
                layer,
                pieces,
                features: features.map(|f| (f.region.bounds(), f)).collect(),
            };
            self.widths(&mut out, &sheet);
            self.gaps(&mut out, &sheet);
            let to_board = |edges: &Option<Edges>| {
                let edges = edges.as_ref()?;
                let ways = pieces.regions.iter();
                let ways = ways.map(|r| edges.from_area(r, self.reach, |_| true));
                Some(self.of_objects(&sheet, ways.map(|gap| (gap, None))))
            };
            out.to_edge = to_board(&self.outer);
            out.to_cutout = to_board(&self.inner);
            self.to_holes(&mut out, &sheet);
        }
        out
    }

    fn none(&self) -> Spread {
        Spread {
            intervals_um: intervals([], self.starts),
            ..Spread::default()
        }
    }

    /// Values in millimetres with their weights, and the smallest of all, which can be another one.
    fn measurement(
        &self,
        values: &[(f64, f64)],
        least: Option<Located>,
        beyond_reach: usize,
    ) -> Spread {
        let mut spread = Distribution::of(values.iter().map(|&(v, _)| micrometres(v)));
        if let Some((spread, least)) = spread.as_mut().zip(least.as_ref()) {
            spread.min = spread.min.min(least.value);
        }
        let in_um = values.iter().map(|&(v, weight)| (micrometres(v), weight));
        Spread {
            spread_um: spread,
            least_um: least,
            intervals_um: intervals(in_um, self.starts),
            beyond_reach,
        }
    }

    /// The spread of one value for each object, with the hole it is of.
    fn of_objects(
        &self,
        sheet: &Sheet<'_>,
        ways: impl IntoIterator<Item = (Option<Gap>, Option<Owner>)>,
    ) -> Spread {
        let mut beyond = 0;
        let mut values = Vec::new();
        let mut best: Option<(Gap, Option<Owner>)> = None;
        for (gap, owner) in ways {
            let Some(gap) = gap else {
                beyond += 1;
                continue;
            };
            values.push((gap.width, 1.0));
            if best.is_none_or(|(b, _)| gap.width < b.width) {
                best = Some((gap, owner));
            }
        }
        let least = best.map(|(gap, owner)| sheet.located(gap, owner));
        self.measurement(&values, least, beyond)
    }

    fn nominal(&self, layer: Layer, conductors: &Conductors) -> Spread {
        let own: Vec<_> = conductors
            .found
            .iter()
            .filter(|c| c.layer == layer)
            .collect();
        let widths: Vec<(f64, f64)> = own
            .iter()
            .map(|c| (c.width as f64 / 1e6, c.length_mm))
            .collect();
        let narrowest = own.iter().map(|c| Located {
            value: c.width as f64 / 1e3,
            layer: Some(layer),
            from: c.ends[0],
            to: c.ends[1],
            owners: vec![c.owner],
        });
        Spread {
            spread_um: Distribution::weighted(widths.iter().map(|&(v, w)| (micrometres(v), w))),
            ..self.measurement(&widths, least(narrowest), 0)
        }
    }

    /// The samples of some widths, or all of them where the copper is too small for a sample, and the smallest.
    fn sampled(&self, sheet: &Sheet<'_>, widths: &[Width]) -> Spread {
        // Two samples stand for the boundary between them.
        let of = |all: bool| -> Vec<(f64, f64)> {
            let samples = widths.iter().filter(|w| all || w.is_sample);
            samples.map(|w| (w.width, self.step)).collect()
        };
        let mut values = of(false);
        if values.is_empty() {
            values = of(true);
        }
        let least = smallest(widths.iter().map(gap_of));
        self.measurement(&values, least.map(|g| sheet.located(g, None)), 0)
    }

    /// Without the cracks and slivers that rounding leaves between shapes that share an edge.
    fn real(&self, widths: Vec<Width>) -> Vec<Width> {
        let least = self.measured.options.tolerance / 1e6;
        let is_real = |w: &Width| w.width >= least;
        widths.into_iter().filter(is_real).collect()
    }

    fn widths(&self, out: &mut ConductorLayer, sheet: &Sheet<'_>) {
        let pieces = sheet.pieces;
        let plated = self.holes.iter().filter(|h| h.plated != Some(false));
        let solid = filled(&pieces.regions, plated.map(|h| &h.region));
        let edges = Edges::new(solid.iter().enumerate());
        let (widths, necks) = edges.widths_and_necks(self.step, self.reach);
        let (widths, necks) = (self.real(widths), self.real(necks));
        out.width = self.sampled(sheet, &widths);
        let necks = necks.iter().map(|w| (Some(gap_of(w)), None));
        out.neck = self.of_objects(sheet, necks);
        let mut narrowest = vec![None::<Gap>; pieces.regions.len()];
        for width in &widths {
            let best = &mut narrowest[width.tags[0]];
            if best.is_none_or(|b| width.width < b.width) {
                *best = Some(gap_of(width));
            }
        }
        out.piece_width = self.of_objects(sheet, narrowest.into_iter().map(|g| (g, None)));
    }

    fn gaps(&self, out: &mut ConductorLayer, sheet: &Sheet<'_>) {
        let pieces = sheet.pieces;
        let solid = filled(&pieces.regions, self.holes.iter().map(|h| &h.region));
        let edges = Edges::new(solid.iter().enumerate());
        let gaps = self.real(edges.gaps(self.step, self.reach));
        // A gap to another piece that was found already bounds the shortest way there.
        let mut limits = vec![self.reach; solid.len()];
        for gap in gaps.iter().filter(|g| g.tags[0] != g.tags[1]) {
            let limit = &mut limits[gap.tags[0]];
            *limit = limit.min(gap.width * (1.0 + 1e-9));
        }
        let between: Vec<Option<Gap>> = solid
            .iter()
            .zip(limits)
            .enumerate()
            .map(|(i, (region, limit))| edges.from_area(region, limit, |tag| tag != i))
            .collect();
        out.gap = self.sampled(sheet, &gaps);
        out.piece_gap = self.of_objects(sheet, between.iter().map(|g| (*g, None)));
        // The way from piece to piece is exact, and a gap in a notch can still be smaller.
        let of_pieces = out.piece_gap.least_um.clone();
        if let Some(least) = least(out.gap.least_um.take().into_iter().chain(of_pieces)) {
            if let Some(spread) = &mut out.gap.spread_um {
                spread.min = spread.min.min(least.value);
            }
            out.gap.least_um = Some(least);
        }
        if pieces.nets.iter().any(|n| !n.is_empty()) {
            out.net_clearance = Some(self.net_clearance(sheet, (&solid, &edges), &between));
        }
    }

    fn net_clearance(
        &self,
        sheet: &Sheet<'_>,
        (solid, edges): (&[Region], &Edges),
        between: &[Option<Gap>],
    ) -> Spread {
        let pieces = sheet.pieces;
        let mut best: Option<Gap> = None;
        for (i, (region, nearest)) in solid.iter().zip(between).enumerate() {
            let Some(nearest) = nearest.filter(|_| !pieces.nets[i].is_empty()) else {
                continue;
            };
            let limit = best.map_or(self.reach, |b| b.width);
            if nearest.width >= limit {
                continue;
            }
            let way = if pieces.differ(i, nearest.tag) {
                Some(nearest)
            } else {
                let other = |tag| pieces.differ(i, tag);
                edges.from_area(region, limit, other)
            };
            best = smallest(best.into_iter().chain(way));
        }
        let mut beyond = 0;
        let mut values = Vec::new();
        // The last sample of a piece with nothing near, and how far away the nearest copper of another net is at least.
        // Further than needed is looked, so that the samples around it need no search.
        let mut far: Option<(usize, Xy, f64)> = None;
        for (piece, place) in edges.samples(self.step) {
            if pieces.nets[piece].is_empty() {
                continue;
            }
            let is_far = |(of, p, width): (usize, Xy, f64)| {
                of == piece && width - (place[0] - p[0]).hypot(place[1] - p[1]) > self.reach
            };
            if far.is_some_and(is_far) {
                beyond += 1;
                continue;
            }
            let other = |tag| pieces.differ(piece, tag);
            let ahead = self.reach * 2.0;
            let width = edges
                .from_place(place, ahead, other)
                .map_or(ahead, |gap| gap.width);
            if width <= self.reach {
                values.push((width, self.step));
            } else {
                beyond += 1;
                far = Some((piece, place, width));
            }
        }
        let least = best.map(|gap| sheet.located(gap, None));
        self.measurement(&values, least, beyond)
    }

    fn way_from_hole(
        &self,
        pieces: &LayerPieces,
        hole: &Drilled<'_>,
        counts: impl Fn(usize) -> bool,
    ) -> Option<Gap> {
        if hole.bore.drill.slot_length.is_some() {
            return pieces.edges.from_area(&hole.region, self.reach, counts);
        }
        // The shortest way from a round wall lies on a line from its centre.
        let radius = hole.bore.drill.diameter as f64 / 2e6;
        let center = millimetres(hole.bore.center);
        let gap = pieces
            .edges
            .from_place(center, self.reach + radius, counts)?;
        let share = (radius / gap.width).min(1.0);
        Some(Gap {
            width: (gap.width - radius).max(0.0),
            from: [0, 1].map(|k| center[k] + (gap.to[k] - center[k]) * share),
            ..gap
        })
    }

    fn to_holes(&self, out: &mut ConductorLayer, sheet: &Sheet<'_>) {
        let pieces = sheet.pieces;
        let mut found = [Vec::new(), Vec::new()];
        for hole in self
            .holes
            .iter()
            .filter(|h| h.bore.span.contains(out.layer))
        {
            let is_known =
                |plated: &bool| !plated || !hole.nets.is_empty() || !hole.conductors.is_empty();
            let Some(plated) = hole.plated.filter(is_known) else {
                out.undecided_holes += 1;
                continue;
            };
            let counts = |piece: usize| !plated || hole.is_apart(pieces, piece);
            let center: Xy = millimetres(hole.bore.center);
            // Copper over a hole that a cap closes, or that is not taken out, is no distance away.
            let over = pieces.edges.around(center).filter(|&p| counts(p));
            let way = match over {
                Some(tag) => Some(Gap {
                    width: 0.0,
                    from: center,
                    to: center,
                    tag,
                }),
                None => self.way_from_hole(pieces, hole, counts),
            };
            found[usize::from(plated)].push((way, Some(hole.bore.owner)));
        }
        let [unplated, plated] = found;
        out.to_unplated_hole = self.of_objects(sheet, unplated);
        out.to_plated_hole = self.of_objects(sheet, plated);
    }
}

/// Copper within this of an end of a measurement is what it ends at, millimetres.
const ROUNDING: f64 = 1e-3;
