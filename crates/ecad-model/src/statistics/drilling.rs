//! Holes, slots and vias: kinds, sizes, depths, walls and spacing.

use std::collections::{BTreeMap, BTreeSet};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, millimetres, point};
use super::back_drills::BackDrillStatistics;
use super::boxes::{Boxes, bounds_of};
pub use super::coincident::HoleConflicts;
use super::edges::Edges;
use super::figures::{least, micrometres};
use super::holes::{
    Bore, LocalPeaks, Opening, known_sum, ordered, row_of, rows_by, told_sum, weakest,
};
use super::measure;
use super::solids::Slab;
use super::{DetailOptions, Distribution, LocalPeak, Located, Measurements, Provenance};
use crate::fabrication::{DiameterBasis, HoleFunction};
use crate::geometry::{Coord, Point};
use crate::layer::{Layer, LayerSpan, StackMaterial};
use crate::outline;
use crate::plane2d::{between, length, less};
use crate::sets::Sets;
use crate::stackup::ViaKind;
use crate::{Diagnostic, Owner};

/// How far holes reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ReachCounts {
    /// From the top to the bottom.
    pub through: usize,
    /// From one side to an inner layer.
    pub blind: usize,
    /// Between inner layers.
    pub buried: usize,
    /// Holes of which the source does not say what layers they join.
    pub unknown: usize,
    /// Those that the source calls microvias. They are in the other counts too.
    pub microvias: usize,
}

/// Holes of one plating, span and use.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct HoleClass {
    /// Whether the wall is plated. `None` when the source does not say.
    pub plated: Option<bool>,
    /// The copper layers they join, the upper one first. `None` when the source does not say.
    pub span: Option<LayerSpan>,
    /// What they are for. `None` when the source does not say.
    pub function: Option<HoleFunction>,
    /// How many are round.
    pub round: usize,
    /// How many are slots.
    pub slots: usize,
}

/// Holes of one size, plating, span, use and depth, and what follows from their size. Sums are those of the whole row.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct HoleRow {
    /// Whether the wall is plated. `None` when the source does not say.
    pub plated: Option<bool>,
    /// The copper layers they join, the upper one first. `None` when the source does not say.
    pub span: Option<LayerSpan>,
    /// What they are for. `None` when the source does not say.
    pub function: Option<HoleFunction>,
    /// The nominal diameter, or the width of a slot, as the source gives it.
    pub diameter: Coord,
    /// The nominal length of a slot from end to end; `None` for round holes. Slots within 2 µm of the next are one row.
    pub slot_length: Option<Coord>,
    /// How many there are.
    pub count: usize,
    /// The finished diameter, or the width of the finished slot, millimetres. `None` when it is unknown.
    pub finished_diameter_mm: Option<f64>,
    /// The length of the finished slot, millimetres. `None` for a round hole and when it is unknown.
    pub finished_slot_length_mm: Option<f64>,
    /// The diameter before plating, or the width of the slot, millimetres: the outer boundary of the barrel of a plated
    /// hole. `None` when it is unknown.
    #[cfg_attr(feature = "serde", serde(default))]
    pub drilled_diameter_mm: Option<f64>,
    /// From the outer face of the first copper layer to that of the last, millimetres.
    pub depth_mm: Option<f64>,
    /// How the depth is known, and with it the ratios, the room and the walls: that of the weakest hole of the row, by the
    /// stack-up or the thickness of the board and by the span. `Unavailable` without a depth, and in a file from before
    /// this was told.
    #[cfg_attr(feature = "serde", serde(default))]
    pub depth_provenance: Provenance,
    /// The depth for each unit of the finished diameter.
    pub depth_to_finished_diameter: Option<f64>,
    /// The depth for each unit of the nominal diameter.
    pub depth_to_nominal_diameter: Option<f64>,
    /// The finished openings, square millimetres.
    pub opening_mm2: Option<f64>,
    /// The room in the finished holes, before anything fills them, cubic millimetres.
    pub void_mm3: Option<f64>,
    /// The finished walls, square millimetres.
    pub wall_mm2: Option<f64>,
}

/// What the diameters that the source gives are, by the number of holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct BasisCounts {
    /// Those of the finished hole.
    pub finished: usize,
    /// Those of the tool, before plating.
    pub drilled: usize,
    /// Those of which the source does not say what they are.
    pub unspecified: usize,
}

impl BasisCounts {
    pub(super) fn of(bases: impl IntoIterator<Item = DiameterBasis>) -> Self {
        let mut out = Self::default();
        for basis in bases {
            *match basis {
                DiameterBasis::Finished => &mut out.finished,
                DiameterBasis::Drilled => &mut out.drilled,
                DiameterBasis::Unspecified => &mut out.unspecified,
            } += 1;
        }
        out
    }
}

/// The least distances of holes at one of their boundaries. Those that touch are counted and have no distance.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct HoleClearances {
    /// The holes whose size at this boundary is known. The distances are among these.
    pub holes: usize,
    /// The holes whose size at this boundary is unknown. They are in no figure here.
    pub unknown: usize,
    /// The smallest distance between two holes, micrometres. `None` without two that do not meet.
    pub wall_clearance_um: Option<Located>,
    /// Pairs of holes that touch or overlap in the same depth of the board.
    pub meeting_pairs: usize,
    /// The smallest distance to the outer edge of the board, micrometres, among holes on the board. `None` without one.
    pub profile_clearance_um: Option<Located>,
    /// Holes that touch or cross the outer edge. `None` without an outline.
    pub holes_on_profile: Option<usize>,
    /// The smallest distance to a cut-out, micrometres, among holes on the board. `None` without cut-outs.
    pub cutout_clearance_um: Option<Located>,
    /// Holes that touch or cross the edge of a cut-out. `None` without an outline.
    pub holes_on_cutouts: Option<usize>,
}

/// A hole that several objects of the board describe.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct SharedHole {
    /// The pads, vias and holes of the board that describe it. Other figures name it by the first.
    pub owners: Vec<Owner>,
    /// Its centre.
    pub center: Point,
    /// What they contradict each other in.
    pub conflicts: HoleConflicts,
}

fn shared(bore: &Bore) -> Option<SharedHole> {
    (!bore.others().is_empty()).then(|| SharedHole {
        owners: bore.owners.clone(),
        center: bore.center,
        conflicts: bore.conflicts,
    })
}

/// Holes, slots and vias: kinds, sizes, depths, walls and spacing. A hole counts once, also when several objects of the
/// board describe it ([`Self::shared_holes`]).
///
/// A nominal size is the one that the source gives, whether it is that of the tool or of the finished hole. A sum holds
/// what is known: it is `None` when that is nothing, or only 0 beside something unknown, and the counts of unknown holes
/// say how much it lacks.
///
/// A back drill widens a hole that is there already. It is in [`Self::back_drills`], [`Self::classes`] and [`Self::rows`],
/// and in no other count or distance. The rows give each hole as its own record has it. [`Self::back_drilled`] has the
/// finished geometry of both together, which the sums of room and walls take.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct DrillingStatistics {
    /// Round holes.
    pub round: usize,
    /// Slots: holes longer than they are wide.
    pub slots: usize,
    /// Holes that widen a plated one on a part of its layers: the source calls them back drills, or they are unplated and
    /// wider and at the same place.
    pub back_drills: usize,
    /// The plated holes that they widen, as they are after back drilling.
    pub back_drilled: BackDrillStatistics,
    /// Holes with a plated wall.
    pub plated: usize,
    /// Holes without one.
    pub unplated: usize,
    /// How far all holes reach.
    pub reach: ReachCounts,
    /// How far the identified vias reach.
    pub via_reach: ReachCounts,
    /// The holes by plating, span and use.
    pub classes: Vec<HoleClass>,
    /// The holes by size, plating, span, use and depth, with those of unknown depth apart: plated ones first, through
    /// holes before others, then by size.
    pub rows: Vec<HoleRow>,
    /// How many nominal diameters the round holes have.
    pub distinct_diameters: usize,
    /// How many finished diameters the round holes with a known one have.
    pub distinct_finished_diameters: usize,
    /// How many known pairs of layers the holes join.
    pub distinct_spans: usize,
    /// The nominal diameters of round holes, millimetres.
    pub nominal_diameter_mm: Option<Distribution>,
    /// The nominal widths of slots, millimetres.
    pub nominal_slot_width_mm: Option<Distribution>,
    /// The nominal lengths of slots from end to end, millimetres.
    pub nominal_slot_length_mm: Option<Distribution>,
    /// The known finished diameters of round holes, millimetres.
    pub finished_diameter_mm: Option<Distribution>,
    /// The known widths of finished slots, millimetres.
    pub finished_slot_width_mm: Option<Distribution>,
    /// The known lengths of finished slots from end to end, millimetres.
    pub finished_slot_length_mm: Option<Distribution>,
    /// The known depths, millimetres.
    pub depth_mm: Option<Distribution>,
    /// How these depths are known, and with them the ratios, the room and the walls: that of the weakest hole with a known
    /// depth. What back drills leave counts too, as in
    /// [`BackDrilledHole::depth_basis`](super::back_drills::BackDrilledHole::depth_basis). `Unavailable` without a known
    /// depth, and in a file from before this was told.
    pub depth_provenance: Provenance,
    /// The depth for each unit of the finished diameter, or of the width of a finished slot, where both are known.
    pub depth_to_finished_diameter: Option<Distribution>,
    /// The depth for each unit of the nominal diameter, where the depth is known.
    pub depth_to_nominal_diameter: Option<Distribution>,
    /// The narrowest round hole by its nominal diameter, millimetres.
    pub smallest_hole_mm: Option<Located>,
    /// The narrowest slot by its nominal width, millimetres.
    pub narrowest_slot_mm: Option<Located>,
    /// The largest depth for each unit of the nominal diameter.
    pub deepest_ratio: Option<Located>,
    /// The smallest distance between the centres of two holes that do not meet, micrometres. It depends on no diameter.
    pub center_spacing_um: Option<Located>,
    /// The smallest distance between the walls of two holes that do not meet, micrometres, at their nominal size, which
    /// [`Self::wall_clearance_basis`] tells.
    pub wall_clearance_um: Option<Located>,
    /// Pairs of holes that touch or overlap in the same depth of the board.
    pub meeting_pairs: usize,
    /// The smallest distance from a wall at nominal size to the outer edge of the board, micrometres, among holes on the
    /// board.
    pub profile_clearance_um: Option<Located>,
    /// Holes that touch or cross the outer edge, such as castellated ones. `None` without an outline.
    pub holes_on_profile: Option<usize>,
    /// The smallest distance from a wall at nominal size to a cut-out, micrometres, among holes on the board. `None`
    /// without cut-outs.
    pub cutout_clearance_um: Option<Located>,
    /// Holes that touch or cross the edge of a cut-out. `None` without an outline.
    pub holes_on_cutouts: Option<usize>,
    /// The centre lines of all slots between the centres of their round ends, millimetres.
    pub slot_centerline_mm: f64,
    /// The finished openings with a known size, square millimetres.
    pub opening_mm2: Option<f64>,
    /// The room in the finished holes with a known size and depth, cubic millimetres. What two holes have in common counts
    /// once, unless a back drill or a back drilled hole is one of them. That of a back drilled hole is
    /// [`BackDrilledHole::void_mm3`](super::back_drills::BackDrilledHole::void_mm3).
    pub void_mm3: Option<f64>,
    /// The finished plated walls with a known size and depth, square millimetres, as back drills leave them.
    pub plated_wall_mm2: Option<f64>,
    /// The unplated walls with a known size and depth, square millimetres, with those that back drills make.
    pub unplated_wall_mm2: Option<f64>,
    /// The holes for each square centimetre of the board, without those beside it. `None` without an outline.
    pub density_per_cm2: Option<f64>,
    /// The most holes for each square centimetre of the board in a window, by the size of the window. Windows that hold
    /// less board than [`DetailOptions::window_board_percent`] do not count.
    pub local_density: Vec<LocalPeak>,
    /// Holes with their centre beside the board. They are in no density.
    pub off_board: usize,
    /// The distances between finished openings and from them to the edges, among the holes whose finished size is known.
    pub finished_clearances: HoleClearances,
    /// The distances between the holes before plating, which are the outer boundaries of the barrels of plated ones, and
    /// from them to the edges, among the holes whose drilled size is known.
    pub drilled_clearances: HoleClearances,
    /// What the nominal diameters of the two holes of [`Self::wall_clearance_um`] are, in the order of its owners. Empty
    /// without such a distance.
    pub wall_clearance_basis: Vec<DiameterBasis>,
    /// What the nominal diameter of the hole of [`Self::profile_clearance_um`] is. `None` without such a distance.
    pub profile_clearance_basis: Option<DiameterBasis>,
    /// What the nominal diameter of the hole of [`Self::cutout_clearance_um`] is. `None` without such a distance.
    pub cutout_clearance_basis: Option<DiameterBasis>,
    /// What the nominal diameters of the holes are. All nominal figures here use these.
    pub bases: BasisCounts,
    /// The holes that several objects of the board describe, back drills too.
    pub shared_holes: Vec<SharedHole>,
    /// Holes whose size before plating is unknown.
    pub unknown_drilled: usize,
    /// Holes whose finished size is unknown.
    pub unknown_finished: usize,
    /// Holes whose depth is unknown.
    pub unknown_depth: usize,
    /// Holes of which the source does not say whether they are plated.
    pub unknown_plating: usize,
    /// Holes of which the source does not say what they are for.
    pub unknown_function: usize,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// A hole with what is known of it.
struct Known<'a> {
    bore: &'a Bore,
    plated: Option<bool>,
    span: Option<LayerSpan>,
    function: Option<HoleFunction>,
    finished: Option<Opening>,
    drilled: Option<Opening>,
    basis: DiameterBasis,
    depth: Option<f64>,
    depth_provenance: Provenance,
}

impl Known<'_> {
    fn nominal(&self) -> f64 {
        self.bore.drill.diameter as f64 / 1e6
    }

    fn nominal_length(&self) -> Option<f64> {
        self.bore.drill.slot_length.map(|l| l as f64 / 1e6)
    }

    fn is_slot(&self) -> bool {
        self.bore.drill.slot_length.is_some()
    }

    fn opening(&self) -> Option<f64> {
        self.finished.map(Opening::area)
    }

    fn wall(&self) -> Option<f64> {
        Some(self.finished?.perimeter() * self.depth?)
    }

    fn void(&self) -> Option<f64> {
        Some(self.finished?.area() * self.depth?)
    }

    fn ratio(&self) -> Option<f64> {
        Some(self.depth? / self.finished?.width)
    }

    fn nominal_ratio(&self) -> Option<f64> {
        Some(self.depth? / self.nominal())
    }

    /// The order of the rows. Holes that differ in it are never in one row.
    fn order(&self) -> impl Ord + use<> {
        let through = self.span == Some(LayerSpan::THROUGH);
        let ends = self.span.map(|s| (s.from, s.to));
        // Whole nanometres, so that equal sizes are equal.
        let whole = |v: f64| (v * 1e6).round() as i64;
        let sizes = [self.finished, self.drilled].map(|o| o.map(|o| whole(o.width)));
        (
            self.plated != Some(true),
            self.plated.is_none(),
            !through,
            ends,
            self.bore.drill.diameter,
            sizes,
            self.function,
            self.bore.drill.slot_length.is_some(),
            // An unknown depth is not 0, and comes last.
            (self.depth.is_none(), self.depth.map(whole)),
        )
    }

    /// Something of the whole hole at its centre.
    fn located(&self, value: f64) -> Located {
        Located::new(value, None, [self.bore.center; 2], vec![self.bore.owner])
    }
}

/// How far some holes reach. The flag of each says whether it is a microvia.
fn reach(holes: impl IntoIterator<Item = (Option<LayerSpan>, bool)>) -> ReachCounts {
    let mut out = ReachCounts::default();
    for (span, is_micro) in holes {
        match span.map(ViaKind::of_span) {
            Some(ViaKind::Through) => out.through += 1,
            Some(ViaKind::Buried) => out.buried += 1,
            Some(ViaKind::Blind | ViaKind::Micro) => out.blind += 1,
            None => out.unknown += 1,
        }
        out.microvias += usize::from(is_micro);
    }
    out
}

fn rows(holes: &[Known]) -> (Vec<HoleClass>, Vec<HoleRow>) {
    let row = |(hole, holes): (&Known, Vec<&Known>)| HoleRow {
        plated: hole.plated,
        span: hole.span,
        function: hole.function,
        diameter: hole.bore.drill.diameter,
        slot_length: hole.bore.drill.slot_length,
        count: holes.len(),
        finished_diameter_mm: hole.finished.map(|f| f.width),
        finished_slot_length_mm: hole.finished.and_then(|f| f.length),
        drilled_diameter_mm: hole.drilled.map(|d| d.width),
        depth_mm: hole.depth,
        depth_provenance: weakest(holes.iter().map(|h| h.depth_provenance)),
        depth_to_finished_diameter: hole.ratio(),
        depth_to_nominal_diameter: hole.nominal_ratio(),
        opening_mm2: holes.iter().map(|h| h.opening()).sum(),
        void_mm3: holes.iter().map(|h| h.void()).sum(),
        wall_mm2: holes.iter().map(|h| h.wall()).sum(),
    };
    let rows = rows_by(holes, |h| h.bore, Known::order);
    let rows: Vec<HoleRow> = rows.into_iter().map(row).collect();
    let mut classes: Vec<HoleClass> = Vec::new();
    for row in &rows {
        let is_it =
            |c: &HoleClass| (c.plated, c.span, c.function) == (row.plated, row.span, row.function);
        let new = || HoleClass {
            plated: row.plated,
            span: row.span,
            function: row.function,
            round: 0,
            slots: 0,
        };
        if let Some(class) = row_of(&mut classes, is_it, new) {
            if row.slot_length.is_some() {
                class.slots += row.count;
            } else {
                class.round += row.count;
            }
        }
    }
    (classes, rows)
}

/// Whether two holes go through some of the same dielectric. Holes on top of each other meet in a copper layer only.
pub(super) fn share_depth(a: LayerSpan, b: LayerSpan) -> bool {
    let (a, b) = (ordered(a), ordered(b));
    a == b || (a.from < b.to && b.from < a.to)
}

pub(super) fn along(from: Xy, to: Xy, distance: f64) -> Xy {
    let d = [to[0] - from[0], to[1] - from[1]];
    let length = d[0].hypot(d[1]);
    if length > 0.0 {
        [0, 1].map(|k| from[k] + d[k] / length * distance)
    } else {
        from
    }
}

/// A finished opening of known depth.
struct Room<'a> {
    bore: &'a Bore,
    span: LayerSpan,
    depth: f64,
    area: Region,
}

/// The room that finished openings have in common, as often as it is too many in the sum of their rooms, cubic millimetres.
/// A hole of another size drilled over one on a part of its layers is the usual case. What back drills widen is told apart
/// elsewhere.
fn shared_room<'a>(measured: &Measurements<'_>, holes: impl Iterator<Item = &'a Known<'a>>) -> f64 {
    let known = |h: &&'a Known<'a>| Some((h.bore, h.span?, h.depth?, h.finished?.radius()));
    let holes: Vec<(&Bore, LayerSpan, f64, f64)> = holes.filter_map(|h| known(&h)).collect();
    let boxes = holes.iter().map(|&(bore, _, _, radius)| {
        let [left, low, right, high] = bounds_of(bore.axis());
        [left - radius, low - radius, right + radius, high + radius]
    });
    let boxes: Vec<[f64; 4]> = boxes.collect();
    let filed = Boxes::new(boxes.iter().copied().enumerate());
    let mut groups = Sets::new(holes.len());
    for (i, (&(one, span, _, radius), &box_)) in holes.iter().zip(&boxes).enumerate() {
        filed.visit(box_, 0.0, |j| {
            let Some(&(other, others, _, more)) = holes.get(j).filter(|_| j > i) else {
                return;
            };
            let [a, b] = between(one.axis(), other.axis());
            let is_apart = length(less(b, a)) >= radius + more - TOUCH;
            if !is_apart && span.from <= others.to && others.from <= span.to {
                groups.join(i, j);
            }
        });
    }
    let mut meeting: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..holes.len() {
        meeting.entry(groups.find(i)).or_default().push(i);
    }
    let room = |&i: &usize| {
        let &(bore, span, depth, _) = holes.get(i)?;
        let area = measured.wall(bore).inner?;
        Some(Room {
            bore,
            span,
            depth,
            area,
        })
    };
    let meeting = meeting.values().filter(|group| group.len() > 1);
    let shared = meeting.map(|group| {
        let rooms: Vec<Room<'_>> = group.iter().filter_map(room).collect();
        shared_in(measured, &rooms)
    });
    shared.fold(0.0, |sum, v| sum + v)
}

/// The same for holes that are joined by what they have in common.
fn shared_in(measured: &Measurements<'_>, rooms: &[Room<'_>]) -> f64 {
    let Some(first) = rooms.first() else {
        return 0.0;
    };
    // How much the areas of some holes have in common.
    let common = |is_in: &dyn Fn(&Room<'_>) -> bool| {
        let (mut sum, mut all) = (0.0, Region::default());
        for room in rooms.iter().filter(|r| is_in(r)) {
            sum += room.area.area();
            all.add(room.area.clone());
        }
        sum - all.area()
    };
    let slabs = measured.slabs_at(first.bore.center);
    // A depth goes from copper to copper, without what lies on the outer layers.
    let is_copper = |s: &Slab<'_>| s.entry.material == StackMaterial::Copper;
    let ends = (slabs.iter().position(is_copper)).zip(slabs.iter().rposition(is_copper));
    let within = ends.and_then(|(first, last)| slabs.get(first..=last));
    let within = within.unwrap_or_default();
    let body = || within.iter().filter(|s| s.entry.material.structural());
    let known = body().filter_map(|s| Some((s, s.thickness?)));
    let listed = known.map(|(slab, t)| common(&|r| slab.is_passed(r.span)) * t);
    let listed = listed.fold(0.0, |sum, v| sum + v);
    // The depth of a through hole can be known where that of each layer is not.
    let beyond = |r: &Room<'_>| {
        let passed = body().filter(|s| s.is_passed(r.span));
        r.depth
            - passed
                .filter_map(|s| s.thickness)
                .fold(0.0, |sum, t| sum + t)
    };
    let is_beyond = |r: &Room<'_>| beyond(r) > TOUCH;
    let rest = rooms.iter().map(beyond).fold(0.0, f64::max);
    if rest > TOUCH {
        listed + common(&is_beyond) * rest
    } else {
        listed
    }
}

/// What the nearest pairs of holes are.
#[derive(Default)]
struct Spacing {
    centers: Option<Located>,
    walls: Option<Located>,
    meeting: usize,
}

/// One nanometre: walls no further apart than this touch.
pub(super) const TOUCH: f64 = 1e-6;

/// A hole with half its width at one of its boundaries, millimetres.
struct Sized<'a> {
    bore: &'a Bore,
    axis: [Xy; 2],
    radius: f64,
}

impl<'a> Sized<'a> {
    fn new(bore: &'a Bore, radius: f64) -> Self {
        Self {
            bore,
            axis: bore.axis(),
            radius,
        }
    }

    /// From end to end, millimetres.
    fn length(&self) -> f64 {
        let [a, b] = self.axis;
        (b[0] - a[0]).hypot(b[1] - a[1]) + self.radius * 2.0
    }
}

/// Goes through the holes from left to right and compares each only with those near enough to matter.
fn spacing(holes: &[Sized]) -> Spacing {
    struct Place<'a> {
        hole: &'a Sized<'a>,
        center: Xy,
        /// Its left and right side.
        x: [f64; 2],
    }
    let mut places: Vec<Place> = holes
        .iter()
        .map(|hole| {
            let bounds = bounds_of(hole.axis);
            Place {
                hole,
                center: millimetres(hole.bore.center),
                x: [bounds[0] - hole.radius, bounds[2] + hole.radius],
            }
        })
        .collect();
    let height = |p: &Place| p.center[1];
    places.sort_by(|a, b| {
        let sides = a.x[0].total_cmp(&b.x[0]);
        sides.then(height(a).total_cmp(&height(b)))
    });
    let mut out = Spacing::default();
    // Holes that do not meet have a gap below the least one only if their boxes do, and centres that are nearer than the
    // least distance by as much as they are across.
    let mut wall = f64::INFINITY;
    let mut center = f64::INFINITY;
    let longest = holes.iter().map(Sized::length).fold(0.0, f64::max);
    for (i, a) in places.iter().enumerate() {
        for b in places.iter().skip(i + 1) {
            let is_wall_near = b.x[0] - a.x[1] < wall.max(TOUCH);
            // The centre of a later hole lies at its left side or beyond.
            let is_center_near = b.x[0] - a.center[0] < center;
            if !is_wall_near && !is_center_near {
                break;
            }
            let apart = (height(b) - height(a)).abs();
            if apart > longest + wall.max(TOUCH) && apart >= center {
                continue;
            }
            let [one, other] = [a.hole, b.hole];
            if !share_depth(one.bore.span, other.bore.span) {
                continue;
            }
            let [from, to] = between(one.axis, other.axis);
            let distance = (to[0] - from[0]).hypot(to[1] - from[1]);
            let gap = distance - one.radius - other.radius;
            if gap <= TOUCH {
                out.meeting += 1;
                continue;
            }
            let owners = vec![one.bore.owner, other.bore.owner];
            if gap < wall {
                wall = gap;
                let ends = [along(from, to, one.radius), along(to, from, other.radius)];
                let found = Located::new(micrometres(gap), None, ends.map(point), owners.clone());
                out.walls = Some(found);
            }
            let distance = (b.center[0] - a.center[0]).hypot(b.center[1] - a.center[1]);
            if distance < center {
                center = distance;
                let ends = [one.bore.center, other.bore.center];
                out.centers = Some(Located::new(micrometres(distance), None, ends, owners));
            }
        }
    }
    out
}

/// The holes that touch some edges, and the least distance of the others that lie on the board.
fn to_edges(
    measured: &Measurements<'_>,
    holes: &[Sized],
    edges: &Edges,
) -> (usize, Option<Located>) {
    let mut touching = 0;
    let mut best: Option<Located> = None;
    let mut least = f64::INFINITY;
    for hole in holes {
        let radius = hole.radius;
        let Some(found) = edges.nearest_to(hole.axis, least + radius, |_, _| true) else {
            continue;
        };
        let gap = found.width - radius;
        let is_on_board = |b: &Region| b.contains(millimetres(hole.bore.center));
        if gap <= TOUCH {
            touching += 1;
        } else if gap < least && measured.board.as_ref().is_some_and(is_on_board) {
            least = gap;
            let ends = [along(found.from, found.to, radius), found.to].map(point);
            best = Some(Located::new(
                micrometres(gap),
                None,
                ends,
                vec![hole.bore.owner],
            ));
        }
    }
    (touching, best)
}

/// The distances of some holes from each other and from the edges, which are those of the board and of its cut-outs.
fn clearances(
    measured: &Measurements<'_>,
    holes: &[Sized],
    edges: Option<&[Edges; 2]>,
) -> (HoleClearances, Option<Located>) {
    let near = spacing(holes);
    let [outer, inner] = [0, 1].map(|k| edges.map(|e| to_edges(measured, holes, &e[k])));
    let found = HoleClearances {
        holes: holes.len(),
        unknown: 0,
        wall_clearance_um: near.walls,
        meeting_pairs: near.meeting,
        holes_on_profile: outer.as_ref().map(|(touching, _)| *touching),
        profile_clearance_um: outer.and_then(|(_, least)| least),
        holes_on_cutouts: inner.as_ref().map(|(touching, _)| *touching),
        cutout_clearance_um: inner.and_then(|(_, least)| least),
    };
    (found, near.centers)
}

/// The outer edges of the board and those of its cut-outs.
fn board_edges(measured: &Measurements<'_>) -> Option<[Edges; 2]> {
    measured.board.as_ref()?;
    let source = measured.source;
    let tolerance = measured.options.tolerance;
    let polygons = outline::board_polygons(&source.outlines, &source.cutouts);
    let outer = polygons
        .iter()
        .map(|p| Region::contour(&p.outline, tolerance));
    let inner = polygons.iter().flat_map(|p| &p.holes);
    let inner = inner.map(|c| Region::contour(c, tolerance));
    let [outer, inner]: [Vec<Region>; 2] = [outer.collect(), inner.collect()];
    Some([outer, inner].map(|regions| Edges::new(regions.iter().enumerate())))
}

impl DrillingStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let known = |bore| {
            let span = measured.hole_span(bore);
            let is_back_drill = measured.is_back_drill(bore);
            let depth = measured.hole_depth(bore);
            Known {
                bore,
                plated: measured.hole_plating(bore),
                span,
                function: if is_back_drill {
                    Some(HoleFunction::BackDrill)
                } else {
                    measured.hole_function(bore)
                },
                finished: measured.finished(bore),
                drilled: measured.drilled(bore),
                basis: measured.basis(bore),
                depth: depth.map(|d| d.0),
                depth_provenance: depth.map_or(Provenance::Unavailable, |d| d.1),
            }
        };
        let mut holes: Vec<Known> = measured.bores.iter().map(known).collect();
        // By place, so that the order of the board decides nothing where two are equal.
        holes.sort_by_key(|h| {
            (
                h.bore.center,
                h.bore.span.from,
                h.bore.span.to,
                h.bore.owner,
            )
        });
        let (classes, rows) = rows(&holes);
        let all = holes.len();
        holes.retain(|h| h.function != Some(HoleFunction::BackDrill));
        let mut out = Self {
            classes,
            rows,
            back_drills: all - holes.len(),
            back_drilled: BackDrillStatistics::of(measured, options),
            round: holes.iter().filter(|h| !h.is_slot()).count(),
            slots: holes.iter().filter(|h| h.is_slot()).count(),
            plated: holes.iter().filter(|h| h.plated == Some(true)).count(),
            unplated: holes.iter().filter(|h| h.plated == Some(false)).count(),
            reach: reach(holes.iter().map(|h| (h.span, measured.is_microvia(h.bore)))),
            via_reach: reach(
                holes
                    .iter()
                    .filter(|h| measured.is_via(h.bore))
                    .map(|h| (h.span, measured.is_microvia(h.bore))),
            ),
            shared_holes: measured.bores.iter().filter_map(shared).collect(),
            bases: BasisCounts::of(holes.iter().map(|h| h.basis)),
            unknown_drilled: holes.iter().filter(|h| h.drilled.is_none()).count(),
            unknown_finished: holes.iter().filter(|h| h.finished.is_none()).count(),
            unknown_depth: holes.iter().filter(|h| h.depth.is_none()).count(),
            unknown_plating: holes.iter().filter(|h| h.plated.is_none()).count(),
            unknown_function: holes.iter().filter(|h| h.function.is_none()).count(),
            ..Self::default()
        };
        out.sizes(&holes);
        out.amounts(measured, &holes);
        let without_board = out.places(measured, &holes, options);
        out.explain(measured, without_board);
        out
    }

    fn sizes(&mut self, holes: &[Known]) {
        let round = || holes.iter().filter(|h| !h.is_slot());
        let slots = || holes.iter().filter(|h| h.is_slot());
        let diameters: BTreeSet<Coord> = round().map(|h| h.bore.drill.diameter).collect();
        self.distinct_diameters = diameters.len();
        let finished = round().filter_map(|h| h.finished);
        // Whole nanometres, so that equal sizes are equal.
        let finished: BTreeSet<i64> = finished.map(|f| (f.width * 1e6).round() as i64).collect();
        self.distinct_finished_diameters = finished.len();
        let spans: BTreeSet<[Layer; 2]> = holes
            .iter()
            .filter_map(|h| h.span)
            .map(|s| [s.from, s.to])
            .collect();
        self.distinct_spans = spans.len();
        self.nominal_diameter_mm = Distribution::of(round().map(Known::nominal));
        self.nominal_slot_width_mm = Distribution::of(slots().map(Known::nominal));
        self.nominal_slot_length_mm = Distribution::of(slots().filter_map(Known::nominal_length));
        let width = |h: &Known| h.finished.map(|f| f.width);
        self.finished_diameter_mm = Distribution::of(round().filter_map(width));
        self.finished_slot_width_mm = Distribution::of(slots().filter_map(width));
        self.finished_slot_length_mm =
            Distribution::of(slots().filter_map(|h| h.finished.and_then(|f| f.length)));
        self.depth_mm = Distribution::of(holes.iter().filter_map(|h| h.depth));
        let drilled = self.back_drilled.holes.iter().map(|h| h.depth_basis);
        self.depth_provenance = weakest(holes.iter().map(|h| h.depth_provenance).chain(drilled));
        self.depth_to_finished_diameter = Distribution::of(holes.iter().filter_map(Known::ratio));
        self.depth_to_nominal_diameter =
            Distribution::of(holes.iter().filter_map(Known::nominal_ratio));
        self.smallest_hole_mm = least(round().map(|h| h.located(h.nominal())));
        self.narrowest_slot_mm = least(slots().map(|h| h.located(h.nominal())));
        self.deepest_ratio = holes
            .iter()
            .filter_map(|h| h.nominal_ratio().map(|r| h.located(r)))
            .reduce(|a, b| if b.value > a.value { b } else { a });
    }

    fn amounts(&mut self, measured: &Measurements<'_>, holes: &[Known]) {
        let after = |h: &Known| Some(&measured.back_drilled().hole(h.bore)?.figures);
        let straight = holes
            .iter()
            .filter_map(|h| h.nominal_length().map(|l| l - h.nominal()));
        // An empty sum of floats is -0.
        self.slot_centerline_mm = straight.fold(0.0, |a, b| a + b);
        self.opening_mm2 = known_sum(holes.iter().map(Known::opening));
        self.void_mm3 = told_sum(
            holes
                .iter()
                .map(|h| after(h).map_or_else(|| h.void(), |a| a.void_mm3)),
        );
        let shared = shared_room(measured, holes.iter().filter(|h| after(h).is_none()));
        self.void_mm3 = self.void_mm3.map(|room| (room - shared).max(0.0));
        // A hole that may be either makes both sums incomplete.
        let walls = |plated: bool| {
            let either = holes
                .iter()
                .filter(move |h| h.plated.is_none_or(|p| p == plated));
            either.map(|h| {
                let wall = after(h).map_or_else(|| h.wall(), |a| a.plated_wall_mm2);
                wall.filter(|_| h.plated.is_some())
            })
        };
        self.plated_wall_mm2 = told_sum(walls(true));
        let wider = holes.iter().filter_map(after).map(|a| a.enlarged_wall_mm2);
        self.unplated_wall_mm2 = told_sum(walls(false).chain(wider));
    }

    /// Measures the distances and densities, and gives the number of window sizes without a value.
    fn places(
        &mut self,
        measured: &Measurements<'_>,
        holes: &[Known],
        options: &DetailOptions,
    ) -> usize {
        let edges = board_edges(measured);
        let at = |radius: &dyn Fn(&Known) -> Option<f64>| {
            let sized = holes
                .iter()
                .filter_map(|h| Some(Sized::new(h.bore, radius(h)?)));
            let sized: Vec<Sized> = sized.collect();
            let (mut found, centers) = clearances(measured, &sized, edges.as_ref());
            found.unknown = holes.len() - sized.len();
            (found, centers)
        };
        let (nominal, centers) = at(&|h| Some(h.bore.radius()));
        self.finished_clearances = at(&|h| h.finished.map(Opening::radius)).0;
        self.drilled_clearances = at(&|h| h.drilled.map(Opening::radius)).0;
        let bases = |found: &Option<Located>| -> Vec<DiameterBasis> {
            let owners = found.iter().flat_map(|l| &l.owners);
            let hole = |owner: &Owner| holes.iter().find(|h| h.bore.owner == *owner);
            owners.filter_map(hole).map(|h| h.basis).collect()
        };
        self.wall_clearance_basis = bases(&nominal.wall_clearance_um);
        self.profile_clearance_basis = bases(&nominal.profile_clearance_um).first().copied();
        self.cutout_clearance_basis = bases(&nominal.cutout_clearance_um).first().copied();
        self.center_spacing_um = centers;
        self.wall_clearance_um = nominal.wall_clearance_um;
        self.meeting_pairs = nominal.meeting_pairs;
        self.holes_on_profile = nominal.holes_on_profile;
        self.profile_clearance_um = nominal.profile_clearance_um;
        self.holes_on_cutouts = nominal.holes_on_cutouts;
        self.cutout_clearance_um = nominal.cutout_clearance_um;
        let centers = holes.iter().map(|h| (millimetres(h.bore.center), 1.0));
        let centers: Vec<(Xy, f64)> = centers.collect();
        let centers = measured.on_board(&centers);
        self.off_board = holes.len() - centers.len();
        let board = measured.board.as_ref().map(|b| b.area() / 100.0);
        self.density_per_cm2 = board
            .filter(|&area| area > 0.0)
            .map(|area| centers.len() as f64 / area);
        let peaks = measured.local_peaks(&centers, options);
        self.local_density = peaks.found;
        peaks.without_board
    }

    fn explain(&mut self, measured: &Measurements<'_>, without_board: usize) {
        let undrilled = measured.source.vias.iter().filter(|v| v.drill <= 0).count();
        let found = [
            (
                undrilled,
                "no-drill",
                "A via without a drill diameter is not among the holes.",
            ),
            (
                self.unknown_finished,
                "finished-size",
                "The source does not say whether the diameter of a plated hole is that of the tool or of the finished \
                 hole, or how thick the copper on its wall is. Its finished size is unknown.",
            ),
            (
                self.unknown_drilled,
                "drilled-size",
                "The source does not give the diameter of a hole before plating, or how thick the copper on its wall is. \
                 The outer boundary of its barrel is unknown.",
            ),
            (
                self.unknown_depth,
                "hole-depth",
                "The stack-up at the place of a hole does not give its depth.",
            ),
            (
                self.reach.unknown,
                "hole-span",
                "The source does not say what layers a hole joins.",
            ),
            (
                self.unknown_plating,
                "hole-plating",
                "The source does not say whether a hole is plated.",
            ),
            (
                self.unknown_function,
                "hole-function",
                "The source does not say what a hole is for.",
            ),
            (
                usize::from(measured.board.is_none()),
                "no-outline",
                "Without an outline there is no distance to the edge and no mean density.",
            ),
            (
                self.off_board,
                "hole-off-board",
                "A hole lies beside the board and is in no density.",
            ),
            LocalPeaks::note(without_board),
        ];
        self.notes = measure::notes(found);
        self.notes.extend(super::coincident::notes(&measured.bores));
        self.notes.extend(self.back_drilled.notes());
    }
}
