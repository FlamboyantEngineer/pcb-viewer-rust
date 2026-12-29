//! Pads by kind, shape and size, and how close they are.

use std::collections::BTreeMap;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::boxes::Boxes;
use super::edges::{Gap, gap_between};
use super::figures::{least, micrometres};
use super::holes::Bore;
use super::measure::{Land, SIDES, notes, on_sides};
use super::rings::{LandIndex, lands_of};
use super::{DetailOptions, Distribution, Interval, Located, Measurements, intervals};
use crate::board::{Board, PadCopper, PadKind, PadShape};
use crate::fabrication::{HoleFunction, LandFunction};
use crate::geometry::{BBox, Coord, Point, Size};
use crate::layer::{Layer, Side};
use crate::sets::Sets;
use crate::{Diagnostic, Owner};

/// How a pad takes its part.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum PadMounting {
    /// On the surface.
    SurfaceMount,
    /// In a plated hole.
    ThroughHole,
    /// The copper around an unplated hole.
    NonPlated,
    /// A contact of an edge connector, or another one without paste.
    Connector,
    /// The source does not say, and the pad has no hole of its own.
    Unknown,
}

/// The outline of a pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum PadOutline {
    /// A circle.
    Round,
    /// Two parallel sides with round ends.
    Oval,
    /// A rectangle with sharp corners.
    Rectangle,
    /// A rectangle with round corners.
    RoundedRectangle,
    /// A rectangle with corners cut off.
    Chamfered,
    /// An octagon.
    Octagon,
    /// A trapezoid.
    Trapezoid,
    /// A shape that the source describes point by point or piece by piece.
    Custom,
    /// Drawn artwork that the source gives no shape.
    Unknown,
}

/// The pads of one mounting type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PadMountingCount {
    /// The type.
    pub mounting: PadMounting,
    /// How many there are.
    pub count: usize,
}

/// The pads of one mounting type, shape and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct PadSizeCount {
    /// How they take their part.
    pub mounting: PadMounting,
    /// Their shape.
    pub outline: PadOutline,
    /// The shorter side of the pad before it was turned, to the micrometre.
    pub width: Coord,
    /// The longer side.
    pub length: Coord,
    /// How many there are.
    pub count: usize,
}

/// How close pads are to each other.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct PadPitch {
    /// The pads that have another one to be measured to.
    pub measured: usize,
    /// From the centre of each pad to the nearest centre of another, to 0.1 µm.
    pub pitch_um: Option<Distribution>,
    /// The pads by their pitch, in [`DetailOptions::pitch_intervals_mm`].
    pub pitch_intervals_mm: Vec<Interval>,
    /// The smallest pitch, between the two centres.
    pub least_pitch_um: Option<Located>,
    /// From the edge of each pad to the nearest edge of another, to 0.1 µm.
    pub spacing_um: Option<Distribution>,
    /// The smallest spacing, between the two edges.
    pub least_spacing_um: Option<Located>,
}

/// The pads of one side.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct PadSide {
    /// All pads with copper on this side. One with copper on both sides counts on both.
    pub pads: usize,
    /// The pads by mounting type.
    pub mountings: Vec<PadMountingCount>,
    /// The pads by mounting type, shape and size.
    pub sizes: Vec<PadSizeCount>,
    /// The pads that the source calls those of a ball grid array. `None` when it calls none so and is silent on others, or
    /// on lands that may be pads.
    pub bga: Option<usize>,
    /// The pads that the source calls thermal or heat sink pads, as [`PadSide::bga`].
    pub thermal: Option<usize>,
    /// The pads that the source calls test points, as [`PadSide::bga`].
    pub test: Option<usize>,
    /// The pads of which the source does not say what they are for, so each could be a BGA, thermal or test pad.
    pub function_unknown: usize,
    /// Lands around a plated hole that the source calls neither pad nor via. They are in none of the other figures.
    pub unidentified_lands: usize,
    /// The copper of each pad as drawn, with its hole.
    pub area_mm2: Option<Distribution>,
    /// The finished copper of all pads in the openings of the solder mask, without the holes. What overlaps counts once.
    /// `None` when the source has no solder mask there.
    pub exposed_mm2: Option<f64>,
    /// Pads whose copper touches that of another pad.
    pub touching: usize,
    /// Pitch and spacing among all pads of the side.
    pub any: PadPitch,
    /// Pitch and spacing among the pads of the same component. `None` when no pad names its component.
    pub same_component: Option<PadPitch>,
    /// The pads whose component is unknown, or that belong to none.
    pub component_unknown: usize,
}

/// Pads by kind, shape and size, and their pitch.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct PadStatistics {
    /// The pads on top and at the bottom. `None` for a side of which the source only draws
    /// the copper and identifies no land in it, whatever it says of the other side.
    pub sides: [Option<PadSide>; 2],
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// The part that a pad belongs to: its index on the board, or its designator where fabrication data names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part<'a> {
    Placed(usize),
    Named(&'a str),
}

/// A land that is a pad.
struct Found<'a> {
    land: &'a Land,
    center: Xy,
    /// The box around its copper, millimetres.
    bounds: [f64; 4],
    mounting: PadMounting,
    part: Option<Part<'a>>,
    /// The first of the pads that it is joined to by touching copper, itself among them.
    group: usize,
}

/// What a land is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LandUse {
    Pad(PadMounting),
    Via,
    /// Nothing tells whether it is a pad or a via.
    Unclear,
}

impl LandUse {
    pub fn is_pad(self) -> bool {
        matches!(self, Self::Pad(_))
    }
}

/// What each land of a layer is, in their order: by the kind of its pad, by its function, or else by its hole.
pub(super) fn land_uses(measured: &Measurements<'_>, layer: Layer) -> Vec<LandUse> {
    let lands = measured.lands(layer);
    let kind = |land: &Land| match land.owner {
        Owner::Pad(i) => measured.source.pads.get(i).map(|p| p.kind),
        _ => None,
    };
    // Most boards tell it of every land without its hole, and to look for the holes takes long.
    let told = |land: &Land| use_without_hole(kind(land), land.function);
    let mut holes = vec![None; lands.len()];
    if lands.iter().any(|l| told(l).is_none()) {
        let index = LandIndex::of(measured, layer);
        for bore in measured.bores.iter().filter(|b| measured.passes(b, layer)) {
            let own = index.of_hole(bore).into_iter();
            for i in own.flat_map(|i| index.drawn_again(i)) {
                // A plated hole tells more than an unplated one beside it.
                if let Some(place) = holes.get_mut(i)
                    && !place.is_some_and(|b: &Bore| b.drill.plated)
                {
                    *place = Some(bore);
                }
            }
        }
    }
    let of = |(land, hole): (&Land, Option<&Bore>)| {
        told(land).unwrap_or_else(|| use_by_hole(measured, land.function, hole))
    };
    lands.iter().zip(holes).map(of).collect()
}

/// What a land is without a look at its hole. `None` where that decides.
fn use_without_hole(kind: Option<PadKind>, function: Option<LandFunction>) -> Option<LandUse> {
    let mounting = match (kind, function) {
        (Some(PadKind::Smd), _) | (None, Some(LandFunction::SurfaceMount | LandFunction::Bga)) => {
            PadMounting::SurfaceMount
        }
        (Some(PadKind::ThroughHole), _)
        | (None, Some(LandFunction::ThroughHole | LandFunction::Castellated)) => {
            PadMounting::ThroughHole
        }
        (Some(PadKind::NonPlated), _) => PadMounting::NonPlated,
        (Some(PadKind::Connector), _) | (None, Some(LandFunction::Connector)) => {
            PadMounting::Connector
        }
        (None, Some(LandFunction::Via)) => return Some(LandUse::Via),
        (
            None,
            Some(
                LandFunction::Thermal
                | LandFunction::Test
                | LandFunction::Fiducial
                | LandFunction::Mechanical,
            )
            | None,
        ) => return None,
    };
    Some(LandUse::Pad(mounting))
}

/// What a land is by its hole.
fn use_by_hole(
    measured: &Measurements<'_>,
    function: Option<LandFunction>,
    hole: Option<&Bore>,
) -> LandUse {
    LandUse::Pad(match (function, hole) {
        (Some(_), None) => PadMounting::SurfaceMount,
        (Some(_), Some(hole)) if hole.drill.plated => PadMounting::ThroughHole,
        (Some(_), Some(_)) => PadMounting::NonPlated,
        (None, None) => PadMounting::Unknown,
        (None, Some(hole)) if measured.is_via(hole) => return LandUse::Via,
        (None, Some(hole)) => match measured.hole_function(hole) {
            Some(HoleFunction::Component | HoleFunction::PressFit | HoleFunction::Castellated) => {
                PadMounting::ThroughHole
            }
            _ if measured.hole_plating(hole) == Some(false) => PadMounting::NonPlated,
            _ => return LandUse::Unclear,
        },
    })
}

/// To the micrometre, because artwork rounds sizes.
fn rounded(v: Coord) -> Coord {
    v.saturating_add(500)
        .div_euclid(1_000)
        .saturating_mul(1_000)
}

fn box_size(b: &BBox) -> Size {
    if b.is_empty() {
        return Size::default();
    }
    Size::new(
        b.max.x.saturating_sub(b.min.x),
        b.max.y.saturating_sub(b.min.y),
    )
}

/// The outline and the sides, the shorter one first. Shapes that are drawn alike have one name.
fn outline(copper: &PadCopper) -> (PadOutline, [Coord; 2]) {
    let mut sides = [copper.size.width.max(0), copper.size.height.max(0)];
    sides.sort_unstable();
    let [short, long] = sides;
    let round_ends = if short == long {
        PadOutline::Round
    } else {
        PadOutline::Oval
    };
    let with_radius = |radius: Coord| {
        if radius <= 0 {
            PadOutline::Rectangle
        } else if radius.saturating_mul(2) >= short {
            round_ends
        } else {
            PadOutline::RoundedRectangle
        }
    };
    let name = match &copper.shape {
        PadShape::Circle => return (PadOutline::Round, [long, long]),
        PadShape::Rect => PadOutline::Rectangle,
        PadShape::Oval => round_ends,
        PadShape::RoundRect { corner_radius } => with_radius(*corner_radius),
        PadShape::Chamfered {
            chamfer,
            corners,
            corner_radius,
        } => {
            if *chamfer > 0 && corners.contains(&true) {
                PadOutline::Chamfered
            } else {
                with_radius(*corner_radius)
            }
        }
        PadShape::Octagon => PadOutline::Octagon,
        PadShape::Trapezoid { .. } => PadOutline::Trapezoid,
        PadShape::Custom { polygons } => {
            let mut bounds = BBox::EMPTY;
            for polygon in polygons {
                bounds.union(&polygon.outline.bbox());
            }
            let size = box_size(&bounds);
            let mut sides = [size.width, size.height];
            sides.sort_unstable();
            return (PadOutline::Custom, sides);
        }
    };
    (name, sides)
}

/// The outline and size of a land from what the source says of it.
fn stated_outline(measured: &Measurements<'_>, land: &Land) -> (PadOutline, [Coord; 2]) {
    let board = measured.source;
    let copper = match land.owner {
        Owner::Pad(i) => board.pads.get(i).and_then(|p| p.copper_on(land.layer)),
        Owner::Via(i) => {
            let diameter = board.vias.get(i).and_then(|v| v.land_on(land.layer));
            diameter.map(|d| PadCopper {
                shape: PadShape::Circle,
                size: Size::new(d, d),
                offset: Point::ZERO,
            })
        }
        _ => None,
    };
    if let Some(copper) = copper {
        return outline(&copper);
    }
    let sorted = |size: Size| {
        let mut sides = [size.width, size.height];
        sides.sort_unstable();
        sides
    };
    let Some(flash) = &land.flash else {
        let b = land.region.bounds();
        let extent = Point::from_mm(b[2] - b[0], b[3] - b[1]);
        return (PadOutline::Unknown, sorted(Size::new(extent.x, extent.y)));
    };
    flash.shape.as_ref().map_or_else(
        || (PadOutline::Custom, sorted(flash.size)),
        |shape| {
            outline(&PadCopper {
                shape: shape.clone(),
                size: flash.size,
                offset: Point::ZERO,
            })
        },
    )
}

/// Rounding of the places of two pads that share an edge, millimetres.
const HAIR: f64 = 1e-6;

/// Whether two areas have a place in common.
fn touch(a: &Region, b: &Region) -> bool {
    let corner = |r: &Region| r.edges().next().map(|[p, _]| p);
    gap_between(a, b, HAIR).is_some()
        || corner(b).is_some_and(|p| a.contains(p))
        || corner(a).is_some_and(|p| b.contains(p))
}

/// Gives pads whose copper touches one number, also across others between them.
fn group(pads: &mut [Found<'_>]) {
    let filed = Boxes::new(pads.iter().map(|p| p.bounds).enumerate());
    let mut groups = Sets::new(pads.len());
    for (i, pad) in pads.iter().enumerate() {
        for j in filed.near(pad.bounds, HAIR).filter(|&j| j > i) {
            let is_apart = groups.find(i) != groups.find(j);
            if is_apart && touch(&pad.land.region, &pads[j].land.region) {
                groups.join(i, j);
            }
        }
    }
    for (i, pad) in pads.iter_mut().enumerate() {
        pad.group = groups.find(i);
    }
}

/// The pads of a list filed by place, to find those near another one.
struct Neighbours<'a> {
    pads: &'a [Found<'a>],
    centers: Boxes,
    edges: Boxes,
}

impl<'a> Neighbours<'a> {
    fn new(pads: &'a [Found<'a>], list: &[usize]) -> Self {
        let center = |i: usize| {
            let [x, y] = pads[i].center;
            [x, y, x, y]
        };
        Self {
            pads,
            centers: Boxes::new(list.iter().map(|&i| (i, center(i)))),
            edges: Boxes::new(list.iter().map(|&i| (i, pads[i].bounds))),
        }
    }

    /// The other pad whose centre is nearest and whose copper does not touch this one, and the distance.
    fn center(&self, pad: &Found<'_>) -> Option<(usize, f64)> {
        let [x, y] = pad.center;
        let measure = |j: usize, _: f64| {
            let other = &self.pads[j];
            let apart = (other.center[0] - x).hypot(other.center[1] - y);
            (other.group != pad.group).then_some((apart, ()))
        };
        let found = self.centers.nearest([x, y, x, y], f64::INFINITY, measure);
        found.map(|(j, apart, ())| (j, apart))
    }

    /// The pad whose edge is nearest and whose copper does not touch this one, no further than `limit` millimetres.
    fn edge(&self, pad: &Found<'_>, limit: f64) -> Option<(usize, Gap)> {
        let measure = |j: usize, reach: f64| {
            let other = self.pads.get(j).filter(|p| p.group != pad.group)?;
            let gap = gap_between(&pad.land.region, &other.land.region, reach)?;
            Some((gap.width, gap))
        };
        let found = self.edges.nearest(pad.bounds, limit, measure);
        found.map(|(j, _, gap)| (j, gap))
    }
}

/// Measures the pads among those of the same list.
fn pitch(pads: &[Found<'_>], lists: &[Vec<usize>], options: &DetailOptions) -> PadPitch {
    let mut pitches = Vec::new();
    let mut spacings = Vec::new();
    let located = |value: f64, ends: [Xy; 2], a: &Found<'_>, b: &Found<'_>| {
        let owners = vec![a.land.owner, b.land.owner];
        Located::new(value, Some(a.land.layer), ends.map(point), owners)
    };
    for list in lists {
        // Pads that all touch each other have no neighbour.
        let mut groups = list.iter().map(|&i| pads[i].group);
        let first = groups.next();
        if groups.all(|g| Some(g) == first) {
            continue;
        }
        let near = Neighbours::new(pads, list);
        for &i in list {
            let Some((j, apart)) = near.center(&pads[i]) else {
                continue;
            };
            let (a, b) = (&pads[i], &pads[j]);
            pitches.push(located(micrometres(apart), [a.center, b.center], a, b));
            // The edge of the pad with the nearest centre bounds the search.
            let to_neighbour = gap_between(&a.land.region, &b.land.region, f64::INFINITY);
            let Some(bound) = to_neighbour else {
                continue;
            };
            let (at, gap) = near.edge(a, bound.width).unwrap_or((j, bound));
            let value = micrometres(gap.width);
            spacings.push(located(value, [gap.from, gap.to], a, &pads[at]));
        }
    }
    let values = |found: &[Located]| Distribution::of(found.iter().map(|l| l.value));
    let filed = pitches.iter().map(|l| (l.value / 1e3, 1.0));
    PadPitch {
        measured: pitches.len(),
        pitch_um: values(&pitches),
        pitch_intervals_mm: intervals(filed, &options.pitch_intervals_mm),
        least_pitch_um: least(pitches.iter().cloned()),
        spacing_um: values(&spacings),
        least_spacing_um: least(spacings),
    }
}

/// The number of pads with a stated function, unless there are none and `unknown` lands could have it.
fn stated(
    board: &Board,
    pads: &[Found<'_>],
    function: LandFunction,
    unknown: usize,
) -> Option<usize> {
    let has = |p: &&Found<'_>| p.land.function == Some(function);
    let count = pads.iter().filter(has).count();
    let is_stated = unknown == 0 && !board.fabrication.unstated.contains(&function);
    (count > 0 || is_stated).then_some(count)
}

/// The pads by mounting type, and by type, shape and size.
fn counts(
    measured: &Measurements<'_>,
    pads: &[Found<'_>],
) -> (Vec<PadMountingCount>, Vec<PadSizeCount>) {
    let mut mountings = BTreeMap::new();
    let mut sizes = BTreeMap::new();
    for pad in pads {
        let (outline, [width, length]) = stated_outline(measured, pad.land);
        *mountings.entry(pad.mounting).or_insert(0) += 1;
        let key = (pad.mounting, outline, rounded(width), rounded(length));
        *sizes.entry(key).or_insert(0) += 1;
    }
    let mountings = mountings.into_iter();
    let sizes = sizes.into_iter();
    (
        mountings
            .map(|(mounting, count)| PadMountingCount { mounting, count })
            .collect(),
        sizes
            .map(|((mounting, outline, width, length), count)| PadSizeCount {
                mounting,
                outline,
                width,
                length,
                count,
            })
            .collect(),
    )
}

/// The part of each graphic that a record names one for.
fn named_parts<'a>(measured: &Measurements<'a>) -> BTreeMap<Owner, &'a str> {
    let records = measured.source.fabrication.lands.iter();
    records
        .filter_map(|r| Some((r.owner, r.pin.as_ref()?.designator.as_str())))
        .filter(|(_, designator)| !designator.is_empty())
        .collect()
}

fn pad_side(measured: &Measurements<'_>, options: &DetailOptions, side: Side) -> PadSide {
    let board = measured.source;
    let layer = Layer::outer_copper(side);
    let lands = lands_of(measured, layer);
    let parts = named_parts(measured);
    let mut unidentified_lands = 0;
    let mut pads: Vec<Found<'_>> = Vec::new();
    for (land, land_use) in lands.iter().zip(measured.land_uses(layer)) {
        let pad = match land.owner {
            Owner::Pad(i) => board.pads.get(i),
            _ => None,
        };
        match *land_use {
            LandUse::Via => {}
            LandUse::Unclear => unidentified_lands += 1,
            LandUse::Pad(mounting) => pads.push(Found {
                land,
                center: land.center(),
                bounds: land.region.bounds(),
                mounting,
                part: match pad {
                    Some(pad) => pad.component.map(Part::Placed),
                    None => parts.get(&land.owner).map(|name| Part::Named(name)),
                },
                group: 0,
            }),
        }
    }
    group(&mut pads);
    let mut in_group = vec![0_usize; pads.len()];
    for pad in &pads {
        in_group[pad.group] += 1;
    }
    let mut by_part: BTreeMap<Part<'_>, Vec<usize>> = BTreeMap::new();
    for (i, pad) in pads.iter().enumerate() {
        if let Some(part) = pad.part {
            by_part.entry(part).or_default().push(i);
        }
    }
    let lists: Vec<Vec<usize>> = by_part.into_values().collect();
    let function_unknown = pads.iter().filter(|p| p.land.function.is_none()).count();
    let may_be_more = function_unknown + unidentified_lands;
    let exposed = measured.openings(side).and_then(|open| {
        let mut metal = Region::default();
        for pad in &pads {
            metal.add(pad.land.region.clone());
        }
        measured.copper_area(layer)?;
        let shown = measured.exposed(side)?.within(&metal);
        // Copper of an area without a mask is exposed without an opening.
        let shown = if measured.unmasked(side).is_empty() {
            shown
        } else {
            shown.within(open)
        };
        Some(shown.area())
    });
    let (mountings, sizes) = counts(measured, &pads);
    PadSide {
        pads: pads.len(),
        mountings,
        sizes,
        bga: stated(board, &pads, LandFunction::Bga, may_be_more),
        thermal: stated(board, &pads, LandFunction::Thermal, may_be_more),
        test: stated(board, &pads, LandFunction::Test, may_be_more),
        function_unknown,
        unidentified_lands,
        area_mm2: Distribution::of(pads.iter().map(|p| p.land.region.area())),
        exposed_mm2: exposed,
        touching: pads.iter().filter(|p| in_group[p.group] > 1).count(),
        any: pitch(&pads, &[(0..pads.len()).collect()], options),
        same_component: (!lists.is_empty()).then(|| pitch(&pads, &lists, options)),
        component_unknown: pads.iter().filter(|p| p.part.is_none()).count(),
    }
}

impl PadStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let sides = on_sides(|side| {
            let is_known = measured.knows_lands(side);
            is_known.then(|| pad_side(measured, options, side))
        });
        let sum = |of: fn(&PadSide) -> usize| sides.iter().flatten().map(of).sum::<usize>();
        let has_no_mask = |side: &&Side| {
            measured.openings(**side).is_none()
                && (sides[**side as usize].as_ref()).is_some_and(|s| s.pads > 0)
        };
        let found = [
            (
                sides.iter().filter(|s| s.is_none()).count(),
                "no-pads-identified",
                "The source draws the copper of a side and identifies no pad in it.",
            ),
            (
                sum(|s| s.unidentified_lands),
                "pad-or-via",
                "The source calls a land around a plated hole neither pad nor via, so it is in no figure of the pads.",
            ),
            (
                sum(|s| s.function_unknown),
                "pad-function",
                "The source does not say what a pad is for, so it can be a BGA, thermal or test pad.",
            ),
            (
                sum(|s| s.component_unknown),
                "pad-component",
                "The source names no component for a pad, so it is not in the pitch among pads of one component.",
            ),
            (
                SIDES.iter().filter(has_no_mask).count(),
                "no-mask",
                "The source has no solder mask on a side, so the exposed area of its pads is unknown.",
            ),
        ];
        Self {
            notes: notes(found),
            sides,
        }
    }
}
