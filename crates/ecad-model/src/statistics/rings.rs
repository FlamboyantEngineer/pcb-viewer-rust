//! Annular rings, the copper around holes without a land, and antipads.

use std::cmp::Ordering;
use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, millimetres, point};
use super::drilling::BasisCounts;
use super::edges::{Edges, Gap};
use super::figures::{least, micrometres};
use super::holes::Bore;
use super::measure::{Land, notes};
use super::{
    Completeness, DetailOptions, Distribution, Interval, Located, Measurements, intervals,
};
use crate::board::Board;
use crate::fabrication::{DiameterBasis, HoleFunction, LandFunction};
use crate::geometry::Point;
use crate::layer::Layer;
use crate::plane::is_negative_plane;
use crate::plane2d::nearest_on;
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

/// The distances of a hole on a layer from one of its boundaries. The fields are those of [`HoleRing`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct RingDistances {
    /// The narrowest ring in the identified land. Below 0 it is how far this boundary leaves the land.
    pub min_ring_um: Option<f64>,
    /// The widest ring. `None` when nothing of the land is outside this boundary, or the hole misses it.
    pub max_ring_um: Option<f64>,
    /// Without an identified land: to the nearest edge of the finished copper around the hole. 0 where this boundary
    /// reaches the edge or the copper does not go all the way round.
    pub margin_um: Option<f64>,
    /// Without any copper at the hole: to the nearest finished copper. 0 where this boundary reaches it.
    pub antipad_um: Option<f64>,
    /// What the margin or the antipad clearance is worth, for this one hole: `LowerBound` when the copper is further from
    /// this boundary than [`DetailOptions::reach_mm`], and `NoPair` without copper on the layer. A ring has no reach.
    pub completeness: Completeness,
    /// The place on this boundary and the place on the copper between which it was measured.
    pub places: Option<[Point; 2]>,
}

/// The rings, margins and clearances of a layer from one boundary of its holes, among those whose size there is known.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct BoundaryRings {
    /// The holes with [distances](RingDistances) from this boundary.
    pub holes: usize,
    /// The holes whose size at this boundary is unknown. They are in no figure here.
    pub unknown: usize,
    /// The narrowest ring of each hole with an identified land. Breakouts are below 0.
    pub min_ring_um: Option<Distribution>,
    /// The widest ring of each of these holes.
    pub max_ring_um: Option<Distribution>,
    /// The margin of each hole whose land is indeterminate.
    pub margin_um: Option<Distribution>,
    /// The clearance of each hole without a land.
    pub antipad_um: Option<Distribution>,
    /// What the margins are worth. It counts holes, and as unknown those of an unknown size or copper, and those of
    /// [`LayerRings::maybe_back_drilled`] and [`LayerRings::unknown_span`].
    pub margin_completeness: Completeness,
    /// What the antipad clearances are worth. It counts holes, and as unknown those of an unknown size, and those of
    /// [`LayerRings::maybe_back_drilled`] and [`LayerRings::unknown_span`].
    pub antipad_completeness: Completeness,
    /// The narrowest ring of all, or the deepest breakout.
    pub least_ring_um: Option<Located>,
    /// The narrowest margin of all.
    pub least_margin_um: Option<Located>,
    /// The smallest antipad clearance of all.
    pub least_antipad_um: Option<Located>,
}

/// One hole on one copper layer that it passes. The distances of its own are at the nominal size, which
/// [`HoleRing::basis`] tells.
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
    /// Whether the wall is plated. A hole of unknown plating counts as the model has it, and as plated when the objects
    /// that describe it contradict each other.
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
    /// Every pad, via and hole of the board that describes the hole, with [`HoleRing::hole`] first. Empty only in
    /// statistics that were saved without it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub owners: Vec<Owner>,
    /// What the nominal diameter is.
    #[cfg_attr(feature = "serde", serde(default))]
    pub basis: DiameterBasis,
    /// The distances from the finished opening. `None` when its size is unknown, or the copper of the layer.
    #[cfg_attr(feature = "serde", serde(default))]
    pub finished: Option<RingDistances>,
    /// The distances from the hole before plating, which is the outer boundary of the barrel of a plated one. `None` when
    /// its size is unknown. It is `None` without known copper too.
    #[cfg_attr(feature = "serde", serde(default))]
    pub drilled: Option<RingDistances>,
}

impl HoleRing {
    fn set(&mut self, nominal: RingDistances) {
        self.min_ring_um = nominal.min_ring_um;
        self.max_ring_um = nominal.max_ring_um;
        self.margin_um = nominal.margin_um;
        self.antipad_um = nominal.antipad_um;
        self.places = nominal.places;
    }
}

/// The holes that pass one copper layer. Its own figures are at the nominal size.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct LayerRings {
    /// The layer.
    pub layer: Layer,
    /// How many holes pass it, without those that a back drill took away there and those of [`Self::unknown_span`].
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
    /// Plated holes under a back drill of unknown layers or plating. Whether their wall and land are still on this layer is
    /// unknown, so they have no row either.
    #[cfg_attr(feature = "serde", serde(default))]
    pub maybe_back_drilled: usize,
    /// Holes of unknown layers without a land here. Nobody knows whether they pass this layer, so they have no row.
    #[cfg_attr(feature = "serde", serde(default))]
    pub unknown_span: usize,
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
    /// What the narrowest margin is worth. It counts holes, and as unknown those of [`Self::maybe_back_drilled`] and
    /// [`Self::unknown_span`] too.
    #[cfg_attr(feature = "serde", serde(default))]
    pub margin_completeness: Completeness,
    /// The clearance of each hole without a land.
    pub antipad_um: Option<Distribution>,
    /// The clearances by [`DetailOptions::width_intervals_um`].
    pub antipad_intervals_um: Vec<Interval>,
    /// Holes without a land that have no copper within [`DetailOptions::reach_mm`].
    pub antipads_beyond_reach: usize,
    /// What the smallest antipad clearance is worth. It counts holes, and as unknown those of
    /// [`Self::maybe_back_drilled`] and [`Self::unknown_span`] too. Without copper on the layer there is no pair.
    #[cfg_attr(feature = "serde", serde(default))]
    pub antipad_completeness: Completeness,
    /// The narrowest ring of all, or the deepest breakout, from the wall of the hole to the edge of the land.
    pub least_ring_um: Option<Located>,
    /// The narrowest margin of all.
    pub least_margin_um: Option<Located>,
    /// The smallest antipad clearance of all.
    pub least_antipad_um: Option<Located>,
    /// What the nominal diameters of the holes are.
    #[cfg_attr(feature = "serde", serde(default))]
    pub bases: BasisCounts,
    /// The figures from the finished openings.
    #[cfg_attr(feature = "serde", serde(default))]
    pub finished: BoundaryRings,
    /// The figures from the holes before plating, which are the outer boundaries of the barrels.
    #[cfg_attr(feature = "serde", serde(default))]
    pub drilled: BoundaryRings,
}

/// Annular rings, margins of holes without an identified land, and antipads.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct RingStatistics {
    /// The copper layers from top to bottom.
    pub layers: Vec<LayerRings>,
    /// Every hole on every copper layer that it is known to pass and that the board has there, layer by layer.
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

/// The lands of a layer. A negative plane has none: what is drawn on it is taken away.
pub(super) fn lands_of<'a>(measured: &'a Measurements<'_>, layer: Layer) -> &'a [Land] {
    if is_negative_plane(measured.source, layer) {
        &[]
    } else {
        measured.lands(layer)
    }
}

/// Centres no further apart than this are one place, nanometres.
pub(super) const SAME_PLACE: f64 = 2_000.0;

/// Whether two lands of a layer are one land that a file draws twice.
pub(super) fn is_same_land(a: &Land, b: &Land) -> bool {
    let [size, other] = [a, b].map(|l| l.region.area());
    a.position.distance(b.position) <= SAME_PLACE && (size - other).abs() <= size * 0.01
}

impl<'a> LandIndex<'a> {
    pub fn of(measured: &'a Measurements<'a>, layer: Layer) -> Self {
        let lands = lands_of(measured, layer);
        Self {
            measured,
            lands,
            edges: Edges::new(lands.iter().map(|l| &l.region).enumerate()),
            centers: lands.iter().map(Land::center).collect(),
            places: lands.iter().map(|l| l.owner).zip(0..).collect(),
        }
    }

    /// The land of a hole: the largest of its own pads and vias, or else one that its centre is in.
    pub fn of_hole(&self, bore: &Bore) -> Option<usize> {
        let own = bore.owners.iter().rev();
        let own = own.filter_map(|o| self.places.get(o));
        let size = |&&i: &&usize| self.lands.get(i).map_or(0.0, |l| l.region.area());
        // Of equal ones the place decides, whatever the order of the board, and then the first.
        let place = |i: &usize| self.lands.get(*i).map(|l| l.position);
        let own = own.max_by(|a, b| {
            let order = size(a).total_cmp(&size(b));
            order.then_with(|| place(a).cmp(&place(b)))
        });
        own.copied().or_else(|| self.around(bore))
    }

    /// A land of [`of_hole`](Self::of_hole) and what else draws the same land.
    pub fn drawn_again(&self, land: usize) -> impl Iterator<Item = usize> {
        let drawn = self.lands.get(land).zip(self.centers.get(land));
        let others = drawn.map(|(land, at)| {
            let near = self.edges.containing(*at).into_iter();
            near.filter(|i| self.lands.get(*i).is_some_and(|l| is_same_land(land, l)))
        });
        let others = others.into_iter().flatten();
        std::iter::once(land).chain(others.filter(move |i| *i != land))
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
        Self {
            axis: bore.axis(),
            radius: bore.radius(),
        }
    }

    /// The same hole at another size.
    fn with(&self, radius: f64) -> Self {
        Self {
            axis: self.axis,
            radius,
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

impl Ring {
    fn distances(&self) -> RingDistances {
        RingDistances {
            min_ring_um: Some(micrometres(self.least.value)),
            max_ring_um: self.widest.map(micrometres),
            places: Some(self.least.ends.map(point)),
            completeness: Completeness::of(None, true, 1, 0),
            ..RingDistances::default()
        }
    }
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
    let has_own = |(l, _): &(Layer, _)| *l == layer;
    let mut pads = bore.owners.iter().filter_map(|owner| match owner {
        Owner::Pad(pad) => board.pads.get(*pad),
        _ => None,
    });
    !bore.drill.plated || pads.any(|p| p.layer_overrides.iter().any(has_own))
}

/// One layer while its holes are measured.
struct Survey<'a> {
    source: &'a Board,
    layer: Layer,
    lands: LandIndex<'a>,
    /// The finished copper. `None` for a plane without an edge.
    copper: Option<&'a Edges>,
    reach: f64,
    /// The reach that is asked for, which `reach` is a hair above.
    stated_reach: f64,
    hair: f64,
}

impl Survey<'_> {
    fn ring(&self, hole: &Opening, land: &Land, tag: usize) -> Option<Ring> {
        ring(hole, &land.region, &self.lands.edges, tag, self.hair)
    }

    fn hole(&self, measured: &Measurements<'_>, bore: &Bore) -> HoleRing {
        let hole = Opening::of(bore);
        let radii = [measured.finished(bore), measured.drilled(bore)].map(|o| Some(o?.radius()));
        let mut row = HoleRing {
            hole: bore.owner,
            owners: bore.owners.clone(),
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
            basis: measured.basis(bore),
            finished: None,
            drilled: None,
        };
        let center = millimetres(bore.center);
        if let Some(tag) = self.lands.of_hole(bore)
            && let Some(land) = self.lands.lands.get(tag)
            && let Some(ring) = self.ring(&hole, land, tag)
            && !(ring.is_drilled_away && is_removed(self.source, bore, self.layer))
        {
            let to = self.lands.centers.get(tag).copied().unwrap_or(center);
            let [x, y] = [0, 1].map(|k| to[k] - center[k]);
            row.state = HoleLand::Identified;
            row.land = Some(land.owner);
            row.offset_um = Some([x, y].map(micrometres));
            row.radial_offset_um = Some(micrometres(x.hypot(y)));
            row.breakout = match ring.widest {
                None => Some(Breakout::Complete),
                Some(_) => ring.is_broken.then_some(Breakout::Partial),
            };
            row.set(ring.distances());
            [row.finished, row.drilled] =
                radii.map(|radius| Some(self.ring(&hole.with(radius?), land, tag)?.distances()));
        } else if let Some(copper) = self.copper {
            let widest = radii.into_iter().flatten().fold(hole.radius, f64::max);
            let bare = self.bare(&hole, center, copper, widest);
            row.state = bare.state;
            row.set(self.distances(&bare, &hole, copper));
            [row.finished, row.drilled] =
                radii.map(|radius| Some(self.distances(&bare, &hole.with(radius?), copper)));
        }
        row
    }

    /// Looks for the copper around a hole that has no identified land, as far as the widest of its boundaries needs.
    fn bare(&self, hole: &Opening, center: Xy, copper: &Edges, widest: f64) -> Bare {
        let limit = widest + self.reach;
        let nearest = copper.nearest_to(hole.axis, limit, |_, _| true);
        let at_wall = nearest.filter(|n| n.width <= hole.radius + self.hair);
        // The wall itself is an edge of the drilled copper, and not one of what is around the hole.
        let is_wall = |ends: [Xy; 2]| ends.iter().all(|&p| hole.distance(p).abs() <= self.hair);
        let gap = if at_wall.is_some() {
            copper.nearest_to(hole.axis, limit, |_, ends| !is_wall(ends))
        } else {
            nearest
        };
        // An edge that starts at the wall.
        let is_cut = gap.is_some_and(|g| g.width <= hole.radius + self.hair);
        // A land of the size of its hole leaves slivers at the wall, with nothing behind them.
        let has_copper = |p: Xy| !copper.containing(p).is_empty();
        let touches = at_wall.is_some_and(|n| {
            let behind = 1.0 + 2.0 * self.hair / hole.radius;
            is_cut || has_copper(hole.wall(&n, behind))
        });
        // Copper that a cap closes has no edge at the hole.
        let is_in_copper = touches || has_copper(center);
        Bare {
            state: if is_in_copper {
                HoleLand::Indeterminate
            } else {
                HoleLand::NoLand
            },
            gap,
            is_cut,
        }
    }

    /// The margin or the clearance from the wall of the hole at one of its sizes, up to the reach from there.
    fn distances(&self, bare: &Bare, hole: &Opening, copper: &Edges) -> RingDistances {
        let gap = bare.gap.filter(|g| g.width - hole.radius <= self.reach);
        let width = gap.map(|g| {
            let width = g.width - hole.radius;
            if bare.is_cut || width <= self.hair {
                0.0
            } else {
                micrometres(width)
            }
        });
        let is_bare = bare.state == HoleLand::NoLand;
        let is_beyond = width.is_none() && !copper.is_empty();
        let counts = [usize::from(width.is_some()), usize::from(is_beyond)];
        let reach = Some(self.stated_reach);
        RingDistances {
            margin_um: width.filter(|_| !is_bare),
            antipad_um: width.filter(|_| is_bare),
            places: gap.map(|g| [hole.wall(&g, 1.0), g.to].map(point)),
            completeness: Completeness::of(reach, width.is_some(), counts[0], counts[1]),
            ..RingDistances::default()
        }
    }
}

/// The copper around a hole without an identified land.
struct Bare {
    state: HoleLand,
    /// From the axis of the hole to the nearest edge of the copper.
    gap: Option<Gap>,
    /// Whether the hole as it is drilled in the areas cuts that edge.
    is_cut: bool,
}

/// One figure of the holes of a layer: its spread, its intervals and its least value.
fn figure(
    rows: &[HoleRing],
    options: &DetailOptions,
    value: impl Fn(&HoleRing) -> Option<f64>,
) -> (Option<Distribution>, Vec<Interval>, Option<Located>) {
    let values = || rows.iter().filter_map(&value);
    let filed = intervals(values().map(|v| (v, 1.0)), &options.width_intervals_um);
    let places = rows
        .iter()
        .filter_map(|row| Some(located(row, value(row)?, row.places?)));
    (Distribution::of(values()), filed, least(places))
}

fn located(row: &HoleRing, value: f64, ends: [Point; 2]) -> Located {
    let owners = [Some(row.hole), row.land].into_iter().flatten().collect();
    Located::new(value, Some(row.layer), ends, owners)
}

/// The figures of the holes of a layer at one of their boundaries.
fn at_boundary(
    rows: &[HoleRing],
    options: &DetailOptions,
    of: impl Fn(&HoleRing) -> Option<&RingDistances>,
) -> BoundaryRings {
    let known = || rows.iter().filter_map(|row| Some((row, of(row)?)));
    // What the clearances of the holes in one state are worth.
    let worth = |state: HoleLand| {
        let none = Completeness::of(Some(options.stated_reach()), false, 0, 0);
        let rows = rows.iter().filter(|r| r.state == state);
        rows.fold(none, |sum, row| match of(row) {
            Some(distances) => sum.and(distances.completeness),
            None => sum.and(none.leaving_out(1)),
        })
    };
    let figure = |value: fn(&RingDistances) -> Option<f64>| {
        let places = known().filter_map(|(row, d)| Some(located(row, value(d)?, d.places?)));
        let spread = Distribution::of(known().filter_map(|(_, d)| value(d)));
        (spread, least(places))
    };
    let (min_ring_um, least_ring_um) = figure(|d| d.min_ring_um);
    let (margin_um, least_margin_um) = figure(|d| d.margin_um);
    let (antipad_um, least_antipad_um) = figure(|d| d.antipad_um);
    BoundaryRings {
        holes: known().count(),
        unknown: 0,
        min_ring_um,
        max_ring_um: figure(|d| d.max_ring_um).0,
        margin_um,
        antipad_um,
        margin_completeness: worth(HoleLand::Indeterminate),
        antipad_completeness: worth(HoleLand::NoLand),
        least_ring_um,
        least_margin_um,
        least_antipad_um,
    }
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
        maybe_back_drilled: 0,
        unknown_span: 0,
        offset_um: Distribution::of(rows.iter().filter_map(|r| r.radial_offset_um)),
        offset_x_um: Distribution::of(rows.iter().filter_map(|r| Some(r.offset_um?[0]))),
        offset_y_um: Distribution::of(rows.iter().filter_map(|r| Some(r.offset_um?[1]))),
        min_ring_um,
        max_ring_um: Distribution::of(rows.iter().filter_map(|r| r.max_ring_um)),
        ring_intervals_um,
        margin_um,
        margin_intervals_um,
        margins_beyond_reach: 0,
        margin_completeness: Completeness::default(),
        antipad_um,
        antipad_intervals_um,
        antipads_beyond_reach: count(&|r| r.state == HoleLand::NoLand && r.antipad_um.is_none()),
        antipad_completeness: Completeness::default(),
        least_ring_um,
        least_margin_um,
        least_antipad_um,
        bases: BasisCounts::of(rows.iter().map(|r| r.basis)),
        finished: at_boundary(rows, options, |r| r.finished.as_ref()),
        drilled: at_boundary(rows, options, |r| r.drilled.as_ref()),
    }
}

/// The rings of one layer, the rows of its holes, and how many of these lie in copper without an edge.
fn on_layer(
    measured: &Measurements<'_>,
    options: &DetailOptions,
    layer: Layer,
) -> (LayerRings, Vec<HoleRing>, usize) {
    let (mut removed, mut doubtful, mut passing) = (0, 0, Vec::new());
    let bores = measured.bores.iter();
    for bore in bores.filter(|b| measured.passes(b, layer) && !measured.is_back_drill(b)) {
        match measured.back_drills.remove(bore, layer) {
            Some(true) => removed += 1,
            Some(false) => passing.push(bore),
            None => doubtful += 1,
        }
    }
    let mut holes = Vec::new();
    let found = passing.len();
    let mut has_edge = true;
    if !passing.is_empty() {
        let copper = measured.copper_area(layer);
        has_edge = copper.is_some();
        let survey = Survey {
            source: measured.source,
            layer,
            lands: LandIndex::of(measured, layer),
            copper: measured.split(layer).map(|s| &s.edges),
            reach: options.reach(),
            stated_reach: options.stated_reach(),
            // A chord may be the tolerance beside its curve on both sides of a distance.
            hair: measured.options.tolerance.max(0.0) * 2.0 / 1e6,
        };
        passing.retain(|b| {
            let row = survey.hole(measured, b);
            // Its own land shows that a hole of unknown layers is here.
            let is_here = row.state == HoleLand::Identified || measured.hole_span(b).is_some();
            if is_here {
                holes.push(row);
            }
            is_here
        });
    }
    let unplaced = found - passing.len();
    let mut row = layer_rings(layer, &holes, options);
    row.back_drilled = removed;
    row.maybe_back_drilled = doubtful;
    row.unknown_span = unplaced;
    // A hole can have a known size and still no copper to measure to.
    let unknown = |size: &dyn Fn(&Bore) -> bool| passing.iter().filter(|b| !size(b)).count();
    row.finished.unknown = unknown(&|b| measured.finished(b).is_some());
    row.drilled.unknown = unknown(&|b| measured.drilled(b).is_some());
    if has_edge {
        let measured = row.margin_um.as_ref().map_or(0, |d| d.count);
        row.margins_beyond_reach = row.indeterminate - measured;
    }
    let unknown = if has_edge { 0 } else { row.indeterminate };
    let copper = measured.copper_area(layer);
    let has_copper = copper.is_some_and(|c| !c.is_empty());
    // Where there is no copper such a hole lacks nothing.
    let is_bare = copper.is_some() && !has_copper;
    let left_out = if is_bare { 0 } else { doubtful + unplaced };
    let completeness = |values: &Option<Distribution>, beyond: usize| {
        let count = values.as_ref().map_or(0, |d| d.count);
        let reach = Some(options.stated_reach());
        let beyond = if has_copper { beyond } else { 0 };
        let worth = Completeness::of(reach, count > 0, count, beyond);
        worth.leaving_out(unknown + left_out)
    };
    row.margin_completeness = completeness(&row.margin_um, row.margins_beyond_reach);
    row.antipad_completeness = completeness(&row.antipad_um, row.antipads_beyond_reach);
    for boundary in [&mut row.finished, &mut row.drilled] {
        let margins = &mut boundary.margin_completeness;
        *margins = margins.leaving_out(left_out);
        let antipads = &mut boundary.antipad_completeness;
        *antipads = antipads.leaving_out(left_out);
    }
    (row, holes, unknown)
}

impl RingStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let mut out = Self::default();
        let mut unedged = 0;
        for (layer, holes, unknown) in measured.on_layers(|l| on_layer(measured, options, l)) {
            unedged += unknown;
            out.layers.push(layer);
            out.holes.extend(holes);
        }
        let broken = out.holes.iter().filter(|r| r.breakout.is_some());
        out.breakouts_um = broken
            .filter_map(|r| Some(located(r, r.min_ring_um?, r.places?)))
            .collect();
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
            (
                sum(|l| l.maybe_back_drilled),
                "back-drill-span",
                "The source does not say which layers a back drill over a hole goes through, or whether it is plated, so the \
                 hole has no ring.",
            ),
            (
                sum(|l| l.unknown_span),
                "hole-span",
                "The source does not say what layers a hole joins, and it has no land here, so it has no distances.",
            ),
            (
                sum(|l| l.finished.unknown),
                "finished-size",
                "The finished size of a hole is unknown, so it has no distances from the finished opening.",
            ),
            (
                sum(|l| l.drilled.unknown),
                "drilled-size",
                "The size of a hole before plating is unknown, so it has no distances from the outer boundary of its \
                 barrel.",
            ),
        ];
        notes(found)
    }
}
