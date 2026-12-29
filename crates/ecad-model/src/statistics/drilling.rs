//! Holes, slots and vias: kinds, sizes, depths, walls and spacing.

use std::collections::BTreeSet;

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::boxes::bounds_of;
use super::edges::{Edges, between};
use super::holes::{Bore, LocalPeaks, Opening, SLOT_ROUNDING, known_sum, ordered, row_of};
use super::measure::millimetres;
use super::{DetailOptions, Distribution, LocalPeak, Located, Measurements};
use crate::Diagnostic;
use crate::fabrication::HoleFunction;
use crate::geometry::Coord;
use crate::layer::{Layer, LayerSpan};
use crate::outline;
use crate::stackup::ViaKind;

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

/// Holes of one size, plating, span and use, and what follows from their size. Sums are those of the whole row.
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
    /// From the outer face of the first copper layer to that of the last, millimetres.
    pub depth_mm: Option<f64>,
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

/// Holes, slots and vias: kinds, sizes, depths, walls and spacing. A hole counts once, and two equal ones at one place
/// are one hole.
///
/// A nominal size is the one that the source gives, whether it is that of the tool or of the finished hole. A sum holds
/// what is known: it is `None` when that is nothing, and the counts of unknown holes say how much it lacks.
///
/// A back drill widens a hole that is there already. It is in [`Self::back_drills`], [`Self::classes`] and [`Self::rows`],
/// and in no other figure.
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
    /// The holes by size, plating, span and use: plated ones first, through holes before others, then by size.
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
    /// The smallest distance between the centres of two holes that do not meet, micrometres.
    pub center_spacing_um: Option<Located>,
    /// The smallest distance between the walls of two holes that do not meet, micrometres, at their nominal size.
    pub wall_clearance_um: Option<Located>,
    /// Pairs of holes that touch or overlap in the same depth of the board.
    pub meeting_pairs: usize,
    /// The smallest distance from a wall to the outer edge of the board, micrometres, among holes on the board.
    pub profile_clearance_um: Option<Located>,
    /// Holes that touch or cross the outer edge, such as castellated ones. `None` without an outline.
    pub holes_on_profile: Option<usize>,
    /// The smallest distance from a wall to a cut-out, micrometres, among holes on the board. `None` without cut-outs.
    pub cutout_clearance_um: Option<Located>,
    /// Holes that touch or cross the edge of a cut-out. `None` without an outline.
    pub holes_on_cutouts: Option<usize>,
    /// The centre lines of all slots between the centres of their round ends, millimetres.
    pub slot_centerline_mm: f64,
    /// The finished openings with a known size, square millimetres.
    pub opening_mm2: Option<f64>,
    /// The room in the finished holes with a known size and depth, cubic millimetres.
    pub void_mm3: Option<f64>,
    /// The finished plated walls with a known size and depth, square millimetres.
    pub plated_wall_mm2: Option<f64>,
    /// The unplated walls with a known size and depth, square millimetres.
    pub unplated_wall_mm2: Option<f64>,
    /// The holes for each square centimetre of the board, without those beside it. `None` without an outline.
    pub density_per_cm2: Option<f64>,
    /// The most holes for each square centimetre of the board in a window, by the size of the window. Windows that hold
    /// less board than [`DetailOptions::window_board_percent`] do not count.
    pub local_density: Vec<LocalPeak>,
    /// Holes with their centre beside the board. They are in no density.
    pub off_board: usize,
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
    depth: Option<f64>,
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
        let finished = self.finished.map(|f| (f.width * 1e6).round() as i64);
        (
            self.plated != Some(true),
            self.plated.is_none(),
            !through,
            ends,
            self.bore.drill.diameter,
            finished,
            self.function,
            self.bore.drill.slot_length.is_some(),
        )
    }

    /// Something of the whole hole at its centre.
    fn located(&self, value: f64) -> Located {
        Located {
            value,
            layer: None,
            from: self.bore.center,
            to: self.bore.center,
            owners: vec![self.bore.owner],
        }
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
    let mut sorted: Vec<&Known> = holes.iter().collect();
    sorted.sort_by_cached_key(|h| (h.order(), h.bore.drill.slot_length));
    let is_one_row = |a: &&Known, b: &&Known| {
        let lengths = a.bore.drill.slot_length.zip(b.bore.drill.slot_length);
        a.order() == b.order() && lengths.is_none_or(|(a, b)| a.abs_diff(b) <= SLOT_ROUNDING)
    };
    let row = |holes: &[&Known]| {
        let first = holes.first()?;
        Some(HoleRow {
            plated: first.plated,
            span: first.span,
            function: first.function,
            diameter: first.bore.drill.diameter,
            slot_length: first.bore.drill.slot_length,
            count: holes.len(),
            finished_diameter_mm: first.finished.map(|f| f.width),
            finished_slot_length_mm: first.finished.and_then(|f| f.length),
            depth_mm: first.depth,
            depth_to_finished_diameter: first.ratio(),
            depth_to_nominal_diameter: first.nominal_ratio(),
            opening_mm2: holes.iter().map(|h| h.opening()).sum(),
            void_mm3: holes.iter().map(|h| h.void()).sum(),
            wall_mm2: holes.iter().map(|h| h.wall()).sum(),
        })
    };
    let rows: Vec<HoleRow> = sorted.chunk_by(is_one_row).filter_map(row).collect();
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
fn share_depth(a: LayerSpan, b: LayerSpan) -> bool {
    let (a, b) = (ordered(a), ordered(b));
    a == b || (a.from < b.to && b.from < a.to)
}

fn along(from: Xy, to: Xy, distance: f64) -> Xy {
    let d = [to[0] - from[0], to[1] - from[1]];
    let length = d[0].hypot(d[1]);
    if length > 0.0 {
        [0, 1].map(|k| from[k] + d[k] / length * distance)
    } else {
        from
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
const TOUCH: f64 = 1e-6;

/// Goes through the holes from left to right and compares each only with those near enough to matter.
fn spacing(bores: &[&Bore]) -> Spacing {
    struct Place<'a> {
        bore: &'a Bore,
        axis: [Xy; 2],
        /// Its left side, right side and centre across the board.
        x: [f64; 3],
    }
    let mut places: Vec<Place> = bores
        .iter()
        .map(|&bore| {
            let axis = bore.axis();
            let bounds = bounds_of(axis);
            let radius = bore.radius();
            let x = [
                bounds[0] - radius,
                bounds[2] + radius,
                millimetres(bore.center)[0],
            ];
            Place { bore, axis, x }
        })
        .collect();
    places.sort_by(|a, b| a.x[0].total_cmp(&b.x[0]));
    let mut out = Spacing::default();
    // Holes that do not meet have a gap below the least one only if their boxes do, and centres that are nearer than the
    // least distance by as much as they are across.
    let mut wall = f64::INFINITY;
    let mut center = f64::INFINITY;
    let sizes = bores
        .iter()
        .map(|b| b.drill.slot_length.unwrap_or(b.drill.diameter));
    let longest = sizes.max().unwrap_or(0) as f64 / 1e6;
    for (i, a) in places.iter().enumerate() {
        for b in places.iter().skip(i + 1) {
            let is_wall_near = b.x[0] - a.x[1] < wall.max(TOUCH);
            // The centre of a later hole lies at its left side or beyond.
            let is_center_near = b.x[0] - a.x[2] < center;
            if !is_wall_near && !is_center_near {
                break;
            }
            let [ca, cb] = [a, b].map(|p| millimetres(p.bore.center));
            let apart = (cb[1] - ca[1]).abs();
            if apart > longest + wall.max(TOUCH) && apart >= center {
                continue;
            }
            if !share_depth(a.bore.span, b.bore.span) {
                continue;
            }
            let [from, to] = between(a.axis, b.axis);
            let distance = (to[0] - from[0]).hypot(to[1] - from[1]);
            let gap = distance - a.bore.radius() - b.bore.radius();
            if gap <= TOUCH {
                out.meeting += 1;
                continue;
            }
            let owners = vec![a.bore.owner, b.bore.owner];
            if gap < wall {
                wall = gap;
                out.walls = Some(Located {
                    value: gap * 1e3,
                    layer: None,
                    from: point(along(from, to, a.bore.radius())),
                    to: point(along(to, from, b.bore.radius())),
                    owners: owners.clone(),
                });
            }
            let distance = (cb[0] - ca[0]).hypot(cb[1] - ca[1]);
            if distance < center {
                center = distance;
                out.centers = Some(Located {
                    value: distance * 1e3,
                    layer: None,
                    from: a.bore.center,
                    to: b.bore.center,
                    owners,
                });
            }
        }
    }
    out
}

/// The holes that touch some edges, and the least distance of the others that lie on the board.
fn to_edges(
    measured: &Measurements<'_>,
    bores: &[&Bore],
    edges: &Edges,
) -> (usize, Option<Located>) {
    let mut touching = 0;
    let mut best: Option<Located> = None;
    let mut least = f64::INFINITY;
    for bore in bores {
        let center = millimetres(bore.center);
        let radius = bore.radius();
        let found = if bore.drill.slot_length.is_some() {
            let hole = measured.hole(bore);
            let gap = edges.from_area(&hole, least, |_| true);
            gap.map(|g| (g.width, g.from, g.to))
        } else {
            let gap = edges.from_place(center, least + radius, |_| true);
            gap.map(|g| (g.width - radius, along(center, g.to, radius), g.to))
        };
        let Some((gap, from, to)) = found else {
            continue;
        };
        if gap <= TOUCH {
            touching += 1;
        } else if gap < least && measured.board.as_ref().is_some_and(|b| b.contains(center)) {
            least = gap;
            best = Some(Located {
                value: gap * 1e3,
                layer: None,
                from: point(from),
                to: point(to),
                owners: vec![bore.owner],
            });
        }
    }
    (touching, best)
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
                depth: measured.known_depth(bore.center, span),
            }
        };
        let mut holes: Vec<Known> = measured.bores.iter().map(known).collect();
        let (classes, rows) = rows(&holes);
        let all = holes.len();
        holes.retain(|h| h.function != Some(HoleFunction::BackDrill));
        let mut out = Self {
            classes,
            rows,
            back_drills: all - holes.len(),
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
            unknown_finished: holes.iter().filter(|h| h.finished.is_none()).count(),
            unknown_depth: holes.iter().filter(|h| h.depth.is_none()).count(),
            unknown_plating: holes.iter().filter(|h| h.plated.is_none()).count(),
            unknown_function: holes.iter().filter(|h| h.function.is_none()).count(),
            ..Self::default()
        };
        out.sizes(&holes);
        out.amounts(&holes);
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
        self.depth_to_finished_diameter = Distribution::of(holes.iter().filter_map(Known::ratio));
        self.depth_to_nominal_diameter =
            Distribution::of(holes.iter().filter_map(Known::nominal_ratio));
        self.smallest_hole_mm = super::figures::least(round().map(|h| h.located(h.nominal())));
        self.narrowest_slot_mm = super::figures::least(slots().map(|h| h.located(h.nominal())));
        self.deepest_ratio = holes
            .iter()
            .filter_map(|h| h.nominal_ratio().map(|r| h.located(r)))
            .reduce(|a, b| if b.value > a.value { b } else { a });
    }

    fn amounts(&mut self, holes: &[Known]) {
        let straight = holes
            .iter()
            .filter_map(|h| h.nominal_length().map(|l| l - h.nominal()));
        // An empty sum of floats is -0.
        self.slot_centerline_mm = straight.fold(0.0, |a, b| a + b);
        self.opening_mm2 = known_sum(holes.iter().map(Known::opening));
        self.void_mm3 = known_sum(holes.iter().map(Known::void));
        // A hole that may be either makes both sums incomplete.
        let walls = |plated: bool| {
            let either = holes
                .iter()
                .filter(|h| h.plated.is_none_or(|p| p == plated));
            known_sum(either.map(|h| h.wall().filter(|_| h.plated.is_some())))
        };
        self.plated_wall_mm2 = walls(true);
        self.unplated_wall_mm2 = walls(false);
    }

    /// Measures the distances and densities, and gives the number of window sizes without a value.
    fn places(
        &mut self,
        measured: &Measurements<'_>,
        holes: &[Known],
        options: &DetailOptions,
    ) -> usize {
        let bores: Vec<&Bore> = holes.iter().map(|h| h.bore).collect();
        let near = spacing(&bores);
        self.center_spacing_um = near.centers;
        self.wall_clearance_um = near.walls;
        self.meeting_pairs = near.meeting;
        if let Some([outer, inner]) = board_edges(measured) {
            let (touching, least) = to_edges(measured, &bores, &outer);
            self.holes_on_profile = Some(touching);
            self.profile_clearance_um = least;
            let (touching, least) = to_edges(measured, &bores, &inner);
            self.holes_on_cutouts = Some(touching);
            self.cutout_clearance_um = least;
        }
        let centers = bores.iter().map(|b| (millimetres(b.center), 1.0));
        let centers: Vec<(Xy, f64)> = centers.collect();
        let centers = measured.on_board(&centers);
        self.off_board = bores.len() - centers.len();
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
        self.notes = super::holes::notes(found);
    }
}
