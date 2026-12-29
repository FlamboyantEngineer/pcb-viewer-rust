//! Annular rings, the copper around holes without a land, and antipads.

use std::cmp::Ordering;
use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::edges::{Edges, Gap, nearest_on};
use super::figures::least;
use super::holes::Bore;
use super::measure::{Land, millimetres, note};
use super::{DetailOptions, Distribution, Interval, Located, Measurements, intervals};
use crate::board::Board;
use crate::fabrication::{HoleFunction, LandFunction};
use crate::geometry::{PathSegment, Point};
use crate::layer::Layer;
use crate::plane::is_negative_plane;
use crate::{Diagnostic, Owner};

/// What a hole has around it on a copper layer that it passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum HoleLand {
    /// A land that the source identifies: that of its pad or via, or a recorded one that its centre is in.
    Identified,
    /// No land, and no copper touches it.
    NoLand,
    /// It is in copper, or at its edge, that is no identified land, such as a plane or artwork of an unknown purpose.
    Indeterminate,
}

/// How a hole leaves its land.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum Breakout {
    /// A part of its wall is outside the land.
    Partial,
    /// It does not meet the land at all, or it takes the whole land away.
    Complete,
}

/// One hole on one copper layer that it passes.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct HoleRing {
    /// The pad, via or hole of the board.
    pub hole: Owner,
    /// The centre of the hole.
    pub center: Point,
    /// The copper layer.
    pub layer: Layer,
    /// Whether the wall is plated.
    pub plated: bool,
    /// Whether it is a slot.
    pub slot: bool,
    /// What is around it.
    pub state: HoleLand,
    /// The identified land.
    pub land: Option<Owner>,
    /// From the centre of the hole to the centre of area of the land, in X and Y.
    pub offset_um: Option<[f64; 2]>,
    /// The length of [`HoleRing::offset_um`].
    pub radial_offset_um: Option<f64>,
    /// The narrowest ring: from the wall of the hole to the edge of the land. Below 0 it is how far the hole leaves the
    /// land.
    pub min_ring_um: Option<f64>,
    /// The widest ring: from the wall of the hole to the place of the land that is furthest from it. `None` for a complete
    /// breakout.
    pub max_ring_um: Option<f64>,
    /// Whether and how the hole leaves the land.
    pub breakout: Option<Breakout>,
    /// Without an identified land: from the wall to the nearest edge of the finished copper around the hole. 0 where the
    /// copper does not go all the way round it.
    pub margin_um: Option<f64>,
    /// Without any copper at the hole: from the wall to the nearest finished copper.
    pub antipad_um: Option<f64>,
    /// The place on the wall and the place on the copper between which the narrowest ring, the margin or the antipad
    /// clearance was measured.
    pub places: Option<[Point; 2]>,
}

/// The holes that pass one copper layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct LayerRings {
    /// The layer.
    pub layer: Layer,
    /// How many holes pass it, without those that a back drill took away there.
    pub holes: usize,
    /// Those with an identified land.
    pub identified: usize,
    /// Those with no land and no copper at them.
    pub no_land: usize,
    /// Those in copper that is no identified land.
    pub indeterminate: usize,
    /// Holes of which a part leaves the identified land.
    pub partial_breakouts: usize,
    /// Holes that miss their identified land, or leave nothing of it.
    pub complete_breakouts: usize,
    /// Plated holes whose wall and land a back drill took away on this layer. They have no row, and neither has the back
    /// drill.
    #[cfg_attr(feature = "serde", serde(default))]
    pub back_drilled: usize,
    /// The radial offsets between holes and identified lands.
    pub offset_um: Option<Distribution>,
    /// The offsets along X of the board, with their sign.
    pub offset_x_um: Option<Distribution>,
    /// The offsets along Y of the board, with their sign.
    pub offset_y_um: Option<Distribution>,
    /// The narrowest ring of each hole with an identified land. Breakouts are below 0.
    pub min_ring_um: Option<Distribution>,
    /// The widest ring of each of these holes, without complete breakouts.
    pub max_ring_um: Option<Distribution>,
    /// The narrowest rings by [`DetailOptions::width_intervals_um`]. Breakouts are in the first interval.
    pub ring_intervals_um: Vec<Interval>,
    /// The margin of each hole whose land is indeterminate.
    pub margin_um: Option<Distribution>,
    /// The margins by [`DetailOptions::width_intervals_um`].
    pub margin_intervals_um: Vec<Interval>,
    /// Holes whose margin is wider than [`DetailOptions::reach_mm`], and so not measured.
    pub margins_beyond_reach: usize,
    /// The clearance of each hole without a land.
    pub antipad_um: Option<Distribution>,
    /// The clearances by [`DetailOptions::width_intervals_um`].
    pub antipad_intervals_um: Vec<Interval>,
    /// Holes without a land that have no copper within [`DetailOptions::reach_mm`].
    pub antipads_beyond_reach: usize,
    /// The narrowest ring of all, or the deepest breakout, from the wall of the hole to the edge of the land.
    pub least_ring_um: Option<Located>,
    /// The narrowest margin of all.
    pub least_margin_um: Option<Located>,
    /// The smallest antipad clearance of all.
    pub least_antipad_um: Option<Located>,
}

/// Annular rings, margins of holes without an identified land, and antipads.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct RingStatistics {
    /// The copper layers from top to bottom.
    pub layers: Vec<LayerRings>,
    /// Every hole on every copper layer that it passes and that the board has there, layer by layer.
    pub holes: Vec<HoleRing>,
    /// Every breakout with its place: how far the hole leaves the land, below 0.
    pub breakouts_um: Vec<Located>,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// The lands of one layer, filed by place.
pub(super) struct LandIndex<'a> {
    measured: &'a Measurements<'a>,
    pub lands: &'a [Land],
    pub edges: Edges,
    /// The centre of area of each.
    pub centers: Vec<Xy>,
    /// The place of each in the list.
    places: BTreeMap<Owner, usize>,
}

impl<'a> LandIndex<'a> {
    /// The lands of a layer. A negative plane has none: what is drawn on it is taken away.
    pub fn of(measured: &'a Measurements<'a>, layer: Layer) -> Self {
        let lands = if is_negative_plane(measured.source, layer) {
            &[]
        } else {
            measured.lands(layer)
        };
        let center = |l: &Land| l.region.centroid().unwrap_or(millimetres(l.position));
        Self {
            measured,
            lands,
            edges: Edges::new(lands.iter().map(|l| &l.region).enumerate()),
            centers: lands.iter().map(center).collect(),
            places: lands.iter().map(|l| l.owner).zip(0..).collect(),
        }
    }

    /// The land of a hole: that of its own pad or via, or else one that its centre is in.
    pub fn of_hole(&self, bore: &Bore) -> Option<usize> {
        let mut own = [bore.owner, bore.via()].into_iter();
        let own = own.find_map(|owner| self.places.get(&owner).copied());
        own.or_else(|| self.around(bore))
    }

    /// The land that the centre of a hole is in. Of several it is the one with the function that suits the hole, then the
    /// one whose centre is nearest. A via in the middle of a pad then has the smallest and another hole the largest.
    fn around(&self, bore: &Bore) -> Option<usize> {
        let place = millimetres(bore.center);
        let function = self.measured.hole_function(bore);
        let is_via = self.measured.is_via(bore);
        let misfit = |land: Option<LandFunction>| match land {
            Some(LandFunction::Via) => u8::from(!is_via) * 2,
            Some(_) if is_via => 2,
            None => 1,
            Some(LandFunction::SurfaceMount | LandFunction::Bga | LandFunction::Fiducial) => 2,
            Some(_) => 0,
        };
        let is_known = is_via || function.is_some_and(|f| f != HoleFunction::BackDrill);
        let rank = |&i: &usize| {
            let land = self.lands.get(i)?;
            let [x, y] = *self.centers.get(i)?;
            // Centres that differ only by rounding are one place.
            let apart = ((x - place[0]).hypot(y - place[1]) * 1e4).round();
            let fit = if is_known { misfit(land.function) } else { 0 };
            let area = land.region.area();
            Some((fit, apart, if is_via { area } else { -area }))
        };
        let order = |a: &usize, b: &usize| rank(a).partial_cmp(&rank(b)).unwrap_or(Ordering::Equal);
        self.edges.containing(place).into_iter().min_by(order)
    }
}

/// A round hole or slot as all places within `radius` of a line, millimetres.
struct Opening {
    axis: [Xy; 2],
    radius: f64,
}

impl Opening {
    fn of(bore: &Bore) -> Self {
        // The ends of a slot turn around the ends of its axis, and a circle around its centre.
        let mut axis = [millimetres(bore.center); 2];
        let mut arcs = 0;
        for segment in &bore.contour.segments {
            if let PathSegment::Arc { center, .. } = segment
                && let Some(end) = axis.get_mut(arcs)
            {
                *end = millimetres(*center);
                arcs += 1;
            }
        }
        Self {
            axis,
            radius: bore.drill.diameter as f64 / 2e6,
        }
    }

    /// From the wall to a place, below 0 in the hole.
    fn distance(&self, p: Xy) -> f64 {
        let [x, y] = nearest_on(self.axis, p);
        (p[0] - x).hypot(p[1] - y) - self.radius
    }

    /// The place of the wall in the direction of a gap from the axis, or against it.
    fn wall(&self, gap: &Gap, turn: f64) -> Xy {
        if gap.width <= 0.0 {
            return gap.from;
        }
        let by = turn * self.radius / gap.width;
        [0, 1].map(|k| gap.from[k] + (gap.to[k] - gap.from[k]) * by)
    }
}

/// A distance from the wall of a hole, millimetres, and its two ends.
struct Reach {
    value: f64,
    ends: [Xy; 2],
}

/// The ring of a hole in a land.
struct Ring {
    least: Reach,
    /// `None` when the hole leaves nothing of the land, or misses it.
    widest: Option<f64>,
    /// Whether nothing of the land is outside the hole.
    is_drilled_away: bool,
    is_broken: bool,
}

/// Measures the ring of `hole` in the land with this tag among `edges`. Distances up to `hair` are rounding.
fn ring(hole: &Opening, land: &Region, edges: &Edges, tag: usize, hair: f64) -> Option<Ring> {
    let far = f64::INFINITY;
    let nearest = edges.nearest_to(hole.axis, far, |t, _| t == tag)?;
    let inside = hole.axis.map(|p| land.contains(p));
    let least = if inside == [true; 2] {
        Reach {
            value: nearest.width - hole.radius,
            ends: [hole.wall(&nearest, 1.0), nearest.to],
        }
    } else {
        // The end of the axis that is furthest out has the deepest breakout.
        let ends = hole.axis.into_iter().zip(inside);
        let depths = ends.filter_map(|(p, is_in)| {
            let gap = edges.from_place(p, far, |t| t == tag)?;
            let turn = if is_in { 1.0 } else { -1.0 };
            Some(Reach {
                value: turn * gap.width - hole.radius,
                ends: [hole.wall(&gap, turn), gap.to],
            })
        });
        depths.reduce(|a, b| if b.value < a.value { b } else { a })?
    };
    let widest = land
        .edges()
        .map(|[corner, _]| hole.distance(corner))
        .fold(f64::NEG_INFINITY, f64::max);
    let is_drilled_away = widest <= hair;
    let is_missed = inside == [false; 2] && nearest.width >= hole.radius;
    Some(Ring {
        is_broken: least.value < -hair,
        least,
        widest: (!is_drilled_away && !is_missed).then_some(widest),
        is_drilled_away,
    })
}

/// Whether the source keeps the pad of a hole without its land on this layer. It does so with a land of its own for the
/// layer that is no larger than the hole. An unplated hole of the size of its land has none either.
fn is_removed(board: &Board, bore: &Bore, layer: Layer) -> bool {
    let Owner::Pad(pad) = bore.owner else {
        return !bore.drill.plated;
    };
    let has_own = |(l, _): &(Layer, _)| *l == layer;
    let pad = board.pads.get(pad);
    !bore.drill.plated || pad.is_some_and(|p| p.layer_overrides.iter().any(has_own))
}

/// Micrometres to one decimal place, as fine as lands are measured.
fn micrometres(millimetres: f64) -> f64 {
    (millimetres * 1e4).round() / 10.0
}

/// One layer while its holes are measured.
struct Survey<'a> {
    source: &'a Board,
    layer: Layer,
    lands: LandIndex<'a>,
    /// The finished copper. `None` for a plane without an edge.
    copper: Option<Edges>,
    reach: f64,
    hair: f64,
}

impl Survey<'_> {
    fn hole(&self, bore: &Bore) -> HoleRing {
        let mut row = HoleRing {
            hole: bore.owner,
            center: bore.center,
            layer: self.layer,
            plated: bore.drill.plated,
            slot: bore.drill.slot_length.is_some(),
            state: HoleLand::Indeterminate,
            land: None,
            offset_um: None,
            radial_offset_um: None,
            min_ring_um: None,
            max_ring_um: None,
            breakout: None,
            margin_um: None,
            antipad_um: None,
            places: None,
        };
        let hole = Opening::of(bore);
        let center = millimetres(bore.center);
        if let Some(tag) = self.lands.of_hole(bore)
            && let Some(land) = self.lands.lands.get(tag)
            && let Some(ring) = ring(&hole, &land.region, &self.lands.edges, tag, self.hair)
            && !(ring.is_drilled_away && is_removed(self.source, bore, self.layer))
        {
            let to = self.lands.centers.get(tag).copied().unwrap_or(center);
            let offset = [0, 1].map(|k| micrometres(to[k] - center[k]));
            row.state = HoleLand::Identified;
            row.land = Some(land.owner);
            row.offset_um = Some(offset);
            row.radial_offset_um = Some(offset[0].hypot(offset[1]));
            row.min_ring_um = Some(micrometres(ring.least.value));
            row.max_ring_um = ring.widest.map(micrometres);
            row.breakout = match ring.widest {
                None => Some(Breakout::Complete),
                Some(_) => ring.is_broken.then_some(Breakout::Partial),
            };
            row.places = Some(ring.least.ends.map(point));
        } else if let Some(copper) = &self.copper {
            self.bare(&hole, center, copper, &mut row);
        }
        row
    }

    /// Measures the copper around a hole that has no identified land.
    fn bare(&self, hole: &Opening, center: Xy, copper: &Edges, row: &mut HoleRing) {
        let limit = hole.radius + self.reach;
        let nearest = copper.nearest_to(hole.axis, limit, |_, _| true);
        let at_wall = nearest.filter(|n| n.width <= hole.radius + self.hair);
        // The wall itself is an edge of the drilled copper, and not one of what is around the hole.
        let is_wall = |ends: [Xy; 2]| ends.iter().all(|&p| hole.distance(p).abs() <= self.hair);
        let gap = if at_wall.is_some() {
            copper.nearest_to(hole.axis, limit, |_, ends| !is_wall(ends))
        } else {
            nearest
        };
        // A land of the size of its hole leaves slivers at the wall, with nothing behind them.
        let has_copper = |p: Xy| !copper.containing(p).is_empty();
        let touches = at_wall.is_some_and(|n| {
            let behind = 1.0 + 2.0 * self.hair / hole.radius;
            gap.is_some_and(|g| g.width <= hole.radius + self.hair)
                || has_copper(hole.wall(&n, behind))
        });
        // Copper that a cap closes has no edge at the hole.
        let is_in_copper = touches || has_copper(center);
        row.places = gap.map(|g| [hole.wall(&g, 1.0), g.to].map(point));
        let width = gap.map(|g| {
            let width = g.width - hole.radius;
            // An edge that starts at the wall.
            let is_cut = width <= self.hair;
            if is_cut { 0.0 } else { micrometres(width) }
        });
        if is_in_copper {
            row.margin_um = width;
        } else {
            row.state = HoleLand::NoLand;
            row.antipad_um = width;
        }
    }
}

/// One figure of the holes of a layer: its spread, its intervals and its least value.
fn figure(
    rows: &[HoleRing],
    options: &DetailOptions,
    value: impl Fn(&HoleRing) -> Option<f64>,
) -> (Option<Distribution>, Vec<Interval>, Option<Located>) {
    let values = || rows.iter().filter_map(&value);
    let filed = intervals(values().map(|v| (v, 1.0)), &options.width_intervals_um);
    let places = rows.iter().filter_map(|row| located(row, value(row)?));
    (Distribution::of(values()), filed, least(places))
}

fn located(row: &HoleRing, value: f64) -> Option<Located> {
    let [from, to] = row.places?;
    Some(Located {
        value,
        layer: Some(row.layer),
        from,
        to,
        owners: [Some(row.hole), row.land].into_iter().flatten().collect(),
    })
}

fn layer_rings(layer: Layer, rows: &[HoleRing], options: &DetailOptions) -> LayerRings {
    let count = |which: &dyn Fn(&HoleRing) -> bool| rows.iter().filter(|r| which(r)).count();
    let state = |s: HoleLand| count(&|r| r.state == s);
    let (min_ring_um, ring_intervals_um, least_ring_um) = figure(rows, options, |r| r.min_ring_um);
    let (margin_um, margin_intervals_um, least_margin_um) = figure(rows, options, |r| r.margin_um);
    let (antipad_um, antipad_intervals_um, least_antipad_um) =
        figure(rows, options, |r| r.antipad_um);
    LayerRings {
        layer,
        holes: rows.len(),
        identified: state(HoleLand::Identified),
        no_land: state(HoleLand::NoLand),
        indeterminate: state(HoleLand::Indeterminate),
        partial_breakouts: count(&|r| r.breakout == Some(Breakout::Partial)),
        complete_breakouts: count(&|r| r.breakout == Some(Breakout::Complete)),
        back_drilled: 0,
        offset_um: Distribution::of(rows.iter().filter_map(|r| r.radial_offset_um)),
        offset_x_um: Distribution::of(rows.iter().filter_map(|r| Some(r.offset_um?[0]))),
        offset_y_um: Distribution::of(rows.iter().filter_map(|r| Some(r.offset_um?[1]))),
        min_ring_um,
        max_ring_um: Distribution::of(rows.iter().filter_map(|r| r.max_ring_um)),
        ring_intervals_um,
        margin_um,
        margin_intervals_um,
        margins_beyond_reach: 0,
        antipad_um,
        antipad_intervals_um,
        antipads_beyond_reach: count(&|r| r.state == HoleLand::NoLand && r.antipad_um.is_none()),
        least_ring_um,
        least_margin_um,
        least_antipad_um,
    }
}

impl RingStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let mut out = Self::default();
        let mut unedged = 0;
        for layer in measured.copper_layers() {
            let (removed, passing): (Vec<&Bore>, Vec<&Bore>) = (measured.bores.iter())
                .filter(|b| measured.passes(b, layer) && !measured.is_back_drill(b))
                .partition(|b| measured.back_drills.remove(b, layer));
            let first = out.holes.len();
            let mut has_edge = true;
            if !passing.is_empty() {
                let copper = measured.copper_area(layer);
                has_edge = copper.is_some();
                let survey = Survey {
                    source: measured.source,
                    layer,
                    lands: LandIndex::of(measured, layer),
                    copper: copper.map(|c| Edges::new([(0, c)])),
                    reach: options.reach(),
                    // A chord may be the tolerance beside its curve on both sides of a distance.
                    hair: measured.options.tolerance.max(0.0) * 2.0 / 1e6,
                };
                out.holes.extend(passing.iter().map(|b| survey.hole(b)));
            }
            let rows = out.holes.get(first..).unwrap_or_default();
            let mut row = layer_rings(layer, rows, options);
            row.back_drilled = removed.len();
            if has_edge {
                let measured = row.margin_um.as_ref().map_or(0, |d| d.count);
                row.margins_beyond_reach = row.indeterminate - measured;
            } else {
                unedged += row.indeterminate;
            }
            out.layers.push(row);
        }
        let broken = out.holes.iter().filter(|r| r.breakout.is_some());
        out.breakouts_um = broken.filter_map(|r| located(r, r.min_ring_um?)).collect();
        out.notes = out.explain(unedged);
        out
    }

    fn explain(&self, unedged: usize) -> Vec<Diagnostic> {
        let sum = |of: fn(&LayerRings) -> usize| self.layers.iter().map(of).sum::<usize>();
        let found = [
            (
                sum(|l| l.indeterminate) - unedged,
                "no-identified-land",
                "The source identifies no land for a hole in copper. The margin to the edge of that copper is given in \
                 place of a ring.",
            ),
            (
                unedged,
                "plane-without-edge",
                "A negative plane on a board without an outline has no edge, so the copper at its holes is unknown.",
            ),
            (
                sum(|l| l.margins_beyond_reach + l.antipads_beyond_reach),
                "hole-beyond-reach",
                "The edge of the copper is further from the hole than distances are measured.",
            ),
        ];
        let found = found.into_iter().filter(|(count, _, _)| *count > 0);
        found
            .map(|(count, code, text)| {
                note(code, text).times(u32::try_from(count).unwrap_or(u32::MAX))
            })
            .collect()
    }
}
