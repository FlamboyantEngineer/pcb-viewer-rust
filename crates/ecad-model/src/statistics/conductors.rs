//! Widths of conductors and copper, and clearances.

use std::collections::BTreeSet;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, millimetres, point};
use super::edges::{Edges, Gap, Width, has_space, runs_by};
use super::fabric::{Barrel, Fabric, Union};
use super::figures::{least, micrometres};
use super::holes::Bore;
use super::measure::{self, Feature, note};
use super::pieces::{LayerPieces, filled};
use super::strokes::Conductors;
use super::{
    Completeness, DetailOptions, Distribution, Interval, Located, Measurements, intervals,
};
use crate::board::NetId;
use crate::fabrication::HoleFunction;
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
    /// What each of these is worth.
    pub limit_completeness: LimitCompleteness,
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
    /// [`ConductorLayer::net_clearance`] they are samples. 0 for the width and the gap along a boundary, whose samples are
    /// in `completeness`.
    pub beyond_reach: usize,
    /// What the smallest value is worth, and what the values leave out. It counts what the values are of: samples of
    /// boundary, pieces, holes or conductors. For necks what is beyond reach are samples of the width.
    #[cfg_attr(feature = "serde", serde(default))]
    pub completeness: Completeness,
}

/// What the smallest values of a board are worth: the same as [`ConductorLimits`] over all layers. A layer whose copper is
/// unknown counts as one unknown thing, and so does one without what the measurement needs, such as an outline.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct LimitCompleteness {
    /// Of [`ConductorLimits::nominal_um`].
    pub nominal: Completeness,
    /// Of [`ConductorLimits::width_um`].
    pub width: Completeness,
    /// Of [`ConductorLimits::neck_um`].
    pub neck: Completeness,
    /// Of [`ConductorLimits::gap_um`].
    pub gap: Completeness,
    /// Of [`ConductorLimits::piece_gap_um`].
    pub piece_gap: Completeness,
    /// Of [`ConductorLimits::net_clearance_um`].
    pub net_clearance: Completeness,
    /// Of [`ConductorLimits::to_edge_um`].
    pub to_edge: Completeness,
    /// Of [`ConductorLimits::to_cutout_um`].
    pub to_cutout: Completeness,
    /// Of [`ConductorLimits::to_unplated_hole_um`].
    pub to_unplated_hole: Completeness,
    /// Of [`ConductorLimits::to_plated_hole_um`].
    pub to_plated_hole: Completeness,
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
    /// The shortest way from the wall of each plated hole to copper that does not belong to it. A hole with nearer copper
    /// of which this is not known is in [`Self::uncertain_to_plated_hole`] instead, and counts as unknown here.
    pub to_plated_hole: Spread,
    /// The shortest way from the wall of each plated hole to copper that may belong to it: only a hole of unknown plating
    /// or layers joins the two. It is no clearance when that hole does. Empty in statistics that were saved without it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub uncertain_to_plated_hole: Spread,
    /// Holes that are in none of these, because their plating, their layers or their own copper are not known, or whether
    /// a back drill took their wall away on this layer. A hole of unknown layers counts on each layer. One that is known to
    /// be plated or unplated is unknown only among the holes of that kind.
    pub undecided_holes: usize,
}

impl ConductorStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let conductors = measured.drawn_conductors();
        let mut notes = conductors.notes();
        let finder = Finder {
            measured,
            starts: &options.width_intervals_um,
            step: options.sample(),
            reach: options.reach(),
            stated_reach: options.stated_reach(),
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
        let layers = measured.on_layers(|layer| finder.layer(layer, conductors));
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
        let nets = measured.pieces().values();
        let nets = nets.flat_map(|l| measured.piece_nets().on(l));
        let unnamed = nets.filter(|n| n.is_empty()).count();
        let undecided: usize = layers.iter().map(|l| l.undecided_holes).sum();
        let uncertain = layers.iter().map(|l| &l.uncertain_to_plated_hole);
        let uncertain: usize = uncertain.map(|s| s.completeness.measured).sum();
        notes.extend(measure::notes([
            (
                unnamed,
                "copper-without-net",
                "A piece of copper has no known net, so its clearance to other nets is unknown.",
            ),
            (
                undecided,
                "hole-undecided",
                "A hole of unknown plating or layers, a plated one that touches no copper and has no net, or one under a \
                 back drill of unknown layers is in no clearance. It counts once for each layer.",
            ),
            (
                uncertain,
                "uncertain-clearance",
                "Only a hole of unknown plating or layers joins a plated hole to the copper beside it, so it is not known \
                 whether the way between them is a clearance.",
            ),
        ]));
        Self {
            limits: limits(&layers),
            limit_completeness: limit_completeness(measured, &layers),
            layers,
            notes,
        }
    }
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

fn limit_completeness(measured: &Measurements<'_>, layers: &[ConductorLayer]) -> LimitCompleteness {
    let none = Completeness::of(None, false, 0, 0);
    let over = |of: fn(&ConductorLayer) -> Option<&Spread>| {
        let all = layers.iter().map(|layer| {
            let is_bare = || {
                let pieces = measured.pieces().get(&layer.layer);
                pieces.is_some_and(|p| p.copper.regions.is_empty())
            };
            match of(layer) {
                Some(spread) => spread.completeness,
                None if is_bare() => none,
                None => none.leaving_out(1),
            }
        });
        all.fold(none, Completeness::and)
    };
    LimitCompleteness {
        nominal: over(|l| l.nominal.as_ref()),
        width: over(|l| Some(&l.width)),
        neck: over(|l| Some(&l.neck)),
        gap: over(|l| Some(&l.gap)),
        piece_gap: over(|l| Some(&l.piece_gap)),
        net_clearance: over(|l| l.net_clearance.as_ref()),
        to_edge: over(|l| l.to_edge.as_ref()),
        to_cutout: over(|l| l.to_cutout.as_ref()),
        to_unplated_hole: over(|l| Some(&l.to_unplated_hole)),
        to_plated_hole: over(|l| Some(&l.to_plated_hole)),
    }
}

/// A hole and the copper that belongs to it.
struct Drilled<'a> {
    bore: &'a Bore,
    region: &'a Region,
    /// `None` when it is not known.
    plated: Option<bool>,
    nets: BTreeSet<NetId>,
    /// The networks of the copper that its wall surely ends at, by confirmed joins, and of all that it touches, with
    /// every uncertain join as one.
    networks: [BTreeSet<usize>; 2],
}

fn holes<'a>(measured: &'a Measurements<'_>) -> Vec<Drilled<'a>> {
    let fabric = measured.fabric();
    let bores = measured.bores.iter().enumerate();
    bores
        .map(|(i, bore)| {
            let mut nets: BTreeSet<NetId> = measured.hole_net(bore).into_iter().collect();
            let is_named = !nets.is_empty() || bore.conflicts.net;
            let barrel = fabric.barrel(i).and_then(|b| fabric.barrels.get(b));
            let mut touched = Vec::new();
            for piece in barrel.into_iter().flat_map(Barrel::pieces) {
                touched.push(piece);
                let own = measured.piece_nets().of(piece).filter(|_| !is_named);
                nets.extend(own.into_iter().flatten());
            }
            let joined = barrel.into_iter().flat_map(|b| &b.joined).copied();
            Drilled {
                bore,
                region: measured.hole(bore),
                // The tool of a back drill leaves no copper on its wall.
                plated: if measured.hole_function(bore) == Some(HoleFunction::BackDrill) {
                    Some(false)
                } else {
                    measured.hole_plating(bore)
                },
                nets,
                networks: [
                    fabric.confirmed.networks_of(joined),
                    fabric.possible.networks_of(touched),
                ],
            }
        })
        .collect()
}

impl Drilled<'_> {
    /// Whether a piece of copper is not this hole's own: by the nets of both, or else because nothing joins them. `None`
    /// when only an uncertain join does.
    fn is_apart(&self, fabric: &Fabric, sheet: &Sheet<'_>, piece: usize) -> Option<bool> {
        let by_net = are_apart(&self.nets, &sheet.nets[piece]);
        by_net.or_else(|| {
            let joins = |union: &Union, own: &BTreeSet<usize>| {
                let network = union.network(sheet.pieces.first + piece);
                network.is_some_and(|n| own.contains(&n))
            };
            let [confirmed, possible] = &self.networks;
            if joins(&fabric.confirmed, confirmed) {
                Some(false)
            } else {
                (!joins(&fabric.possible, possible)).then_some(true)
            }
        })
    }
}

/// One layer that is looked at.
struct Sheet<'a> {
    layer: Layer,
    pieces: &'a LayerPieces,
    /// The known nets of each piece.
    nets: &'a [BTreeSet<NetId>],
    /// What joins the pieces.
    fabric: &'a Fabric,
    /// The copper of each object with its box, millimetres.
    features: Vec<([f64; 4], &'a Feature)>,
}

/// Whether two sets of nets have none in common. `None` where one of them is not known.
fn are_apart(a: &BTreeSet<NetId>, b: &BTreeSet<NetId>) -> Option<bool> {
    (!a.is_empty() && !b.is_empty()).then(|| a.is_disjoint(b))
}

impl Sheet<'_> {
    /// Whether two pieces are known to belong to different nets and nothing is known to join them.
    fn differ(&self, a: usize, b: usize) -> bool {
        let network = |piece| self.fabric.confirmed.network(self.pieces.first + piece);
        are_apart(&self.nets[a], &self.nets[b]) == Some(true) && network(a) != network(b)
    }

    /// Whether any two pieces are.
    fn has_apart(&self) -> bool {
        // Most often all are of one net.
        let mut named = self.nets.iter().filter(|n| !n.is_empty());
        if let Some(first) = named.next()
            && let (Some(net), 1) = (first.first(), first.len())
            && named.all(|nets| nets.contains(net))
        {
            return false;
        }
        let count = self.nets.len();
        (0..count).any(|a| (0..a).any(|b| self.differ(a, b)))
    }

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
        let ends = [gap.from, gap.to].map(point);
        Located::new(micrometres(gap.width), Some(self.layer), ends, owners)
    }
}

struct Finder<'a> {
    measured: &'a Measurements<'a>,
    starts: &'a [f64],
    step: f64,
    reach: f64,
    /// The reach that is asked for, which `reach` is a hair above.
    stated_reach: f64,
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
        // Without an edge the copper of a plane is unknown.
        let is_unknown = !self.measured.pieces().contains_key(&layer);
        let none = self.none(usize::from(is_unknown));
        let mut out = ConductorLayer {
            layer,
            name: self.measured.source.layer_name(layer).into_owned(),
            nominal: (!conductors.is_unknown).then(|| self.nominal(layer, conductors)),
            width: none.clone(),
            neck: none.clone(),
            piece_width: none.clone(),
            gap: none.clone(),
            piece_gap: none.clone(),
            net_clearance: None,
            to_edge: None,
            to_cutout: None,
            to_unplated_hole: none.clone(),
            to_plated_hole: none.clone(),
            uncertain_to_plated_hole: none,
            undecided_holes: 0,
        };
        if let Some(pieces) = self.measured.pieces().get(&layer) {
            let features = self.measured.features(layer).iter();
            let sheet = Sheet {
                layer,
                pieces,
                nets: self.measured.piece_nets().on(pieces),
                fabric: self.measured.fabric(),
                features: features.map(|f| (f.region.bounds(), f)).collect(),
            };
            self.widths(&mut out, &sheet);
            self.gaps(&mut out, &sheet);
            let to_board = |edges: &Option<Edges>| {
                let edges = edges.as_ref()?;
                let ways = pieces.copper.regions.iter();
                let ways = ways.map(|r| edges.from_area(r, self.reach, |_| true));
                let ways = ways.map(|gap| (gap, None));
                Some(self.of_objects(&sheet, ways, || !edges.is_empty()))
            };
            out.to_edge = to_board(&self.outer);
            out.to_cutout = to_board(&self.inner);
            self.to_holes(&mut out, &sheet);
        }
        out
    }

    /// Nothing measured, because there is nothing or because `unknown` things are not known.
    fn none(&self, unknown: usize) -> Spread {
        Spread {
            intervals_um: intervals([], self.starts),
            completeness: self.completeness(false, 0, 0).leaving_out(unknown),
            ..Spread::default()
        }
    }

    fn completeness(&self, has_least: bool, measured: usize, beyond: usize) -> Completeness {
        Completeness::of(Some(self.stated_reach), has_least, measured, beyond)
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
            completeness: self.completeness(least.is_some(), values.len(), beyond_reach),
            spread_um: spread,
            least_um: least,
            intervals_um: intervals(in_um, self.starts),
            beyond_reach,
        }
    }

    /// The spread of one value for each object, with the hole it is of. `has_pair` tells whether one of them has something
    /// to measure to at any distance, and is only asked when none has it within the reach.
    fn of_objects(
        &self,
        sheet: &Sheet<'_>,
        ways: impl IntoIterator<Item = (Option<Gap>, Option<Owner>)>,
        has_pair: impl FnOnce() -> bool,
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
        let mut out = self.measurement(&values, least, beyond);
        if best.is_none() && beyond > 0 && !has_pair() {
            out.completeness = self.completeness(false, 0, 0);
        }
        out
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
        let narrowest = own.iter().map(|c| {
            let width = micrometres(c.width as f64 / 1e6);
            Located::new(width, Some(layer), c.ends, vec![c.owner])
        });
        Spread {
            spread_um: Distribution::weighted(widths.iter().map(|&(v, w)| (micrometres(v), w))),
            // The pen has its width whatever the reach is.
            completeness: Completeness::of(None, !own.is_empty(), own.len(), 0),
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
        let solid = filled(&pieces.copper.regions, plated.map(|h| h.region));
        let edges = Edges::new(solid.iter().enumerate());
        let (all, necks) = edges.widths_and_necks(self.step, self.reach);
        let beyond = all.count_beyond();
        let mut is_wide = vec![false; pieces.copper.regions.len()];
        for place in &all.beyond {
            is_wide[place.tag] = true;
        }
        let (widths, necks) = (self.real(all.found), self.real(necks));
        out.width = self.sampled(sheet, &widths);
        let settle = |spread: &mut Spread, beyond: usize| {
            let (has_least, measured) = (spread.least_um.is_some(), spread.completeness.measured);
            spread.completeness = self.completeness(has_least, measured, beyond);
        };
        settle(&mut out.width, beyond);
        let necks = necks.iter().map(|w| (Some(gap_of(w)), None));
        out.neck = self.of_objects(sheet, necks, || true);
        settle(&mut out.neck, beyond);
        let mut narrowest = vec![None::<Gap>; pieces.copper.regions.len()];
        for width in &widths {
            let best = &mut narrowest[width.tags[0]];
            if best.is_none_or(|b| width.width < b.width) {
                *best = Some(gap_of(width));
            }
        }
        let is_beyond = |(best, is_wide): &(&Option<Gap>, bool)| best.is_none() && *is_wide;
        let beyond = narrowest.iter().zip(is_wide).filter(is_beyond).count();
        let narrowest = narrowest.into_iter().map(|g| (g, None));
        // A piece like a triangle has no width at all.
        out.piece_width = self.of_objects(sheet, narrowest, || false);
        settle(&mut out.piece_width, beyond);
    }

    fn gaps(&self, out: &mut ConductorLayer, sheet: &Sheet<'_>) {
        let pieces = sheet.pieces;
        let solid = filled(&pieces.copper.regions, self.holes.iter().map(|h| h.region));
        let edges = Edges::new(solid.iter().enumerate());
        let gaps = edges.gaps(self.step, self.reach);
        let beyond = gaps.count_beyond();
        let gaps = self.real(gaps.found);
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
        let has_pair = || solid.len() > 1;
        out.piece_gap = self.of_objects(sheet, between.iter().map(|g| (*g, None)), has_pair);
        // The way from piece to piece is exact, and a gap in a notch can still be smaller.
        let of_pieces = out.piece_gap.least_um.clone();
        if let Some(least) = least(out.gap.least_um.take().into_iter().chain(of_pieces)) {
            if let Some(spread) = &mut out.gap.spread_um {
                spread.min = spread.min.min(least.value);
            }
            out.gap.least_um = Some(least);
        }
        let has_gap = out.gap.least_um.is_some();
        let faces_open = !has_gap && !has_pair() && !solid.iter().any(has_space);
        let beyond = if faces_open { 0 } else { beyond };
        out.gap.completeness = self.completeness(has_gap, out.gap.completeness.measured, beyond);
        if sheet.nets.iter().any(|n| !n.is_empty()) {
            out.net_clearance = Some(self.net_clearance(sheet, (&solid, &edges), &between));
        }
    }

    fn net_clearance(
        &self,
        sheet: &Sheet<'_>,
        (solid, edges): (&[Region], &Edges),
        between: &[Option<Gap>],
    ) -> Spread {
        let mut best: Option<Gap> = None;
        for (i, (region, nearest)) in solid.iter().zip(between).enumerate() {
            let Some(nearest) = nearest.filter(|_| !sheet.nets[i].is_empty()) else {
                continue;
            };
            let limit = best.map_or(self.reach, |b| b.width);
            if nearest.width >= limit {
                continue;
            }
            let way = if sheet.differ(i, nearest.tag) {
                Some(nearest)
            } else {
                let other = |tag| sheet.differ(i, tag);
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
            if sheet.nets[piece].is_empty() {
                continue;
            }
            let is_far = |(of, p, width): (usize, Xy, f64)| {
                of == piece && width - (place[0] - p[0]).hypot(place[1] - p[1]) > self.reach
            };
            if far.is_some_and(is_far) {
                beyond += 1;
                continue;
            }
            let other = |tag| sheet.differ(piece, tag);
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
        let mut out = self.measurement(&values, least, beyond);
        if best.is_none() && beyond > 0 && !sheet.has_apart() {
            out.completeness = self.completeness(false, 0, 0);
        }
        let unnamed = sheet.nets.iter().filter(|n| n.is_empty()).count();
        out.completeness = out.completeness.leaving_out(unnamed);
        out
    }

    fn way_from_hole(
        &self,
        pieces: &LayerPieces,
        hole: &Drilled<'_>,
        counts: impl Fn(usize) -> bool,
    ) -> Option<Gap> {
        if hole.bore.drill.slot_length.is_some() {
            return pieces
                .copper
                .edges
                .from_area(hole.region, self.reach, counts);
        }
        // The shortest way from a round wall lies on a line from its centre.
        let radius = hole.bore.drill.diameter as f64 / 2e6;
        let center = millimetres(hole.bore.center);
        let gap = pieces
            .copper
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
        let fabric = self.measured.fabric();
        let [mut unplated, mut plated, mut uncertain] = [const { Vec::new() }; 3];
        let mut plated_holes = Vec::new();
        let drills = &self.measured.back_drills;
        // The holes that are in no clearance, by whether they may be unplated and plated.
        let mut left_out = [0_usize; 2];
        for hole in &self.holes {
            let span = self.measured.hole_span(hole.bore);
            // Nobody knows whether a hole of unknown layers is on this one.
            if span.is_some_and(|s| !s.contains(out.layer)) {
                continue;
            }
            let is_removed = drills.remove(hole.bore, out.layer);
            if is_removed == Some(true) {
                continue;
            }
            let is_joined = !hole.nets.is_empty() || !hole.networks[0].is_empty();
            let is_known = |plated: &bool| !plated || is_joined && is_removed.is_some();
            let Some(is_plated) = hole.plated.filter(|p| span.is_some() && is_known(p)) else {
                out.undecided_holes += 1;
                left_out[0] += usize::from(hole.plated != Some(true));
                left_out[1] += usize::from(hole.plated != Some(false));
                continue;
            };
            let is_apart = |piece: usize| hole.is_apart(fabric, sheet, piece);
            let counts = |piece: usize| !is_plated || is_apart(piece) != Some(false);
            let center: Xy = millimetres(hole.bore.center);
            // Copper over a hole that a cap closes, or that is not taken out, is no distance away.
            let over = pieces.copper.edges.around(center).filter(|&p| counts(p));
            let way = match over {
                Some(tag) => Some(Gap {
                    width: 0.0,
                    from: center,
                    to: center,
                    tag,
                }),
                None => self.way_from_hole(pieces, hole, counts),
            };
            let owner = Some(hole.bore.owner);
            if !is_plated {
                unplated.push((way, owner));
            } else if way.is_some_and(|gap| is_apart(gap.tag).is_none()) {
                uncertain.push((way, owner));
            } else {
                plated.push((way, owner));
                plated_holes.push(hole);
            }
        }
        let count = pieces.copper.regions.len();
        let doubtful = uncertain.len();
        out.to_unplated_hole = self.of_objects(sheet, unplated, || count > 0);
        out.to_plated_hole = self.of_objects(sheet, plated, || {
            let mut holes = plated_holes.iter();
            let is_own = |hole: &Drilled<'_>, piece| hole.is_apart(fabric, sheet, piece);
            holes.any(|hole| (0..count).any(|piece| is_own(hole, piece) != Some(false)))
        });
        out.uncertain_to_plated_hole = self.of_objects(sheet, uncertain, || true);
        if count > 0 {
            left_out[1] += doubtful;
            let spreads = [&mut out.to_unplated_hole, &mut out.to_plated_hole];
            for (spread, unknown) in spreads.into_iter().zip(left_out) {
                spread.completeness = spread.completeness.leaving_out(unknown);
            }
        }
    }
}

/// Copper within this of an end of a measurement is what it ends at, millimetres.
const ROUNDING: f64 = 1e-3;
