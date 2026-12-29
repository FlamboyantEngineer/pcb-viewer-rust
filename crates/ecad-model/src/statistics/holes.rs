//! The holes of a board: how many of each kind, and those to plug.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};

use super::area::{Xy, point};
use super::boxes::bounds_of;
use super::density::has_enough_board;
use super::edges::{Edges, Grid};
use super::figures::LocalPeak;
use super::measure::{millimetres, note};
use super::{DetailOptions, DrillCount, HolesToPlug, Measurements, PlugHole};
use crate::board::{Board, Drill, StackRegion, ViaProtection};
use crate::fabrication::{DiameterBasis, Evidence, HoleFunction, HoleRecord};
use crate::geometry::{Contour, Coord, PathSegment, Point};
use crate::layer::{Layer, LayerSpan, StackEntry, StackMaterial};
use crate::stackup::ViaKind;
use crate::{Diagnostic, Owner};

/// One hole of a pad, a via or the board itself.
pub(super) struct Bore {
    pub owner: Owner,
    pub drill: Drill,
    /// Its centre.
    pub center: Point,
    /// The layers that it joins, the upper one first.
    pub span: LayerSpan,
    /// The via object that is the same hole as that of its pad.
    pub twin: Option<Owner>,
    pub protection: ViaProtection,
    pub contour: Contour,
}

impl Bore {
    fn new(
        owner: Owner,
        drill: Drill,
        (position, rotation): (Point, f64),
        span: LayerSpan,
        protection: ViaProtection,
    ) -> Self {
        // A slot no longer than it is wide is a round hole.
        let slot_length = drill.slot_length.filter(|&l| l > drill.diameter);
        Self {
            owner,
            center: drill.center(position, rotation),
            contour: drill.contour(position, rotation),
            drill: Drill {
                slot_length,
                ..drill
            },
            span: ordered(span),
            twin: None,
            protection,
        }
    }

    /// The object that says how the hole is closed: the via, also where a pad has the same hole.
    pub fn via(&self) -> Owner {
        self.twin.unwrap_or(self.owner)
    }

    /// Whether it leaves an opening in the copper of `layer`. A cap closes the ends.
    pub fn opens(&self, layer: Layer) -> bool {
        let ends = [self.span.from, self.span.to];
        self.span.contains(layer) && !(self.protection.capped && ends.contains(&layer))
    }

    /// The centres of its two round ends, millimetres. A round hole has both in one place.
    pub fn axis(&self) -> [Xy; 2] {
        let mut ends = self.contour.segments.iter().filter_map(|s| match s {
            PathSegment::Arc { center, .. } => Some(millimetres(*center)),
            PathSegment::Line { .. } => None,
        });
        let first = ends.next().unwrap_or(millimetres(self.center));
        [first, ends.next_back().unwrap_or(first)]
    }

    /// Half its diameter, or half the width of a slot, at the size that the source gives. Millimetres.
    pub fn radius(&self) -> f64 {
        self.drill.diameter as f64 / 2e6
    }

    /// The area of the hole seen from above, square millimetres.
    fn area(&self) -> f64 {
        let width = self.drill.diameter as f64 / 1e6;
        let straight = self
            .drill
            .slot_length
            .map_or(0.0, |l| l as f64 / 1e6 - width);
        width * width * std::f64::consts::FRAC_PI_4 + straight * width
    }
}

/// Every hole with a size, each once: two at one place with one shape are drilled once. The hole of a pad that is that of
/// a via too is one hole of both.
pub(super) fn bores(board: &Board) -> Vec<Bore> {
    let open = ViaProtection::default();
    let pads = board.pads.iter().enumerate().filter_map(|(i, p)| {
        let drill = Drill {
            plated: p.has_plated_hole(),
            ..p.drill?
        };
        let at = (p.position, p.rotation);
        Some(Bore::new(
            Owner::Pad(i),
            drill,
            at,
            LayerSpan::THROUGH,
            open,
        ))
    });
    let vias = board.vias.iter().enumerate().map(|(i, v)| {
        let drill = Drill {
            diameter: v.drill,
            plated: true,
            ..Drill::default()
        };
        let at = (v.position, 0.0);
        Bore::new(Owner::Via(i), drill, at, v.span, v.protection)
    });
    let holes = board.holes.iter().enumerate().map(|(i, h)| {
        let span = h.span.unwrap_or(LayerSpan::THROUGH);
        let at = (h.position, 0.0);
        Bore::new(Owner::Hole(i), h.drill, at, span, h.protection)
    });
    let mut out: Vec<Bore> = Vec::new();
    let mut seen = HashMap::new();
    let sized = pads.chain(vias).chain(holes);
    for bore in sized.filter(|b| b.drill.diameter > 0) {
        let d = bore.drill;
        // The box tells slots of different directions apart.
        let bounds = bore.contour.bbox();
        let shape = (d.diameter, d.slot_length, d.plated);
        match seen.entry((bore.center, bounds.min, bounds.max, shape, bore.span)) {
            Entry::Vacant(place) => {
                place.insert(out.len());
                out.push(bore);
            }
            Entry::Occupied(place) => {
                let first = out.get_mut(*place.get());
                if let Some(first) = first.filter(|f| matches!(f.via(), Owner::Pad(_)))
                    && matches!(bore.owner, Owner::Via(_))
                {
                    first.twin = Some(bore.owner);
                    first.protection = bore.protection;
                }
            }
        }
    }
    out
}

/// The unplated holes over a plated one of a smaller diameter. They take its wall and its lands away on their layers.
#[derive(Default)]
pub(super) struct BackDrills {
    /// Their diameters and layers, by their centre.
    wider: HashMap<Point, Vec<(Coord, LayerSpan)>>,
    /// Those that leave a part of the plated hole.
    partial: BTreeSet<Owner>,
}

impl BackDrills {
    pub fn of(bores: &[Bore]) -> Self {
        let mut plated: HashMap<Point, Vec<&Bore>> = HashMap::new();
        for bore in bores.iter().filter(|b| b.drill.plated) {
            plated.entry(bore.center).or_default().push(bore);
        }
        let mut out = Self::default();
        for bore in bores.iter().filter(|b| !b.drill.plated) {
            let under = plated.get(&bore.center).into_iter().flatten();
            let mut under = under
                .filter(|p| p.drill.diameter < bore.drill.diameter)
                .peekable();
            if under.peek().is_none() {
                continue;
            }
            let same = out.wider.entry(bore.center).or_default();
            same.push((bore.drill.diameter, bore.span));
            let is_partial = |p: &&Bore| {
                let is_over = bore.span.from <= p.span.to && p.span.from <= bore.span.to;
                is_over && (p.span.from < bore.span.from || p.span.to > bore.span.to)
            };
            if under.any(is_partial) {
                out.partial.insert(bore.owner);
            }
        }
        out
    }

    /// Whether one of them took the wall of a plated hole away on a layer.
    pub fn remove(&self, bore: &Bore, layer: Layer) -> bool {
        self.over(bore).any(|span| span.contains(layer))
    }

    /// The layers that each of them took from the wall of a plated hole.
    pub fn over(&self, bore: &Bore) -> impl Iterator<Item = LayerSpan> {
        let over = self.wider.get(&bore.center).into_iter().flatten();
        let (plated, diameter) = (bore.drill.plated, bore.drill.diameter);
        let over = over.filter(move |(d, _)| plated && *d > diameter);
        over.map(|(_, span)| *span)
    }
}

/// Slots of one tool whose lengths differ by no more are the same: drill files round the two ends of a turned slot.
pub(super) const SLOT_ROUNDING: u64 = 2_000;

/// The holes by plating, layers and size: plated ones first, through holes before others, then by size.
pub(super) fn drill_list(bores: &[Bore]) -> Vec<DrillCount> {
    let key = |d: &DrillCount| {
        let through = d.span == LayerSpan::THROUGH;
        let ends = (d.span.from, d.span.to);
        (!d.plated, !through, ends, d.diameter, d.slot_length)
    };
    let mut list: Vec<DrillCount> = Vec::new();
    for bore in bores {
        let one = DrillCount {
            diameter: bore.drill.diameter,
            slot_length: bore.drill.slot_length,
            plated: bore.drill.plated,
            span: bore.span,
            count: 1,
            holes: vec![bore.owner],
        };
        let at = list.partition_point(|row| key(row) < key(&one));
        let is_same = |row: &DrillCount| {
            let lengths = row.slot_length.zip(one.slot_length);
            let is_near = lengths.is_some_and(|(a, b)| a.abs_diff(b) <= SLOT_ROUNDING);
            let sizes = |d: &DrillCount| (d.plated, d.span, d.diameter);
            sizes(row) == sizes(&one) && (row.slot_length == one.slot_length || is_near)
        };
        // Rows of one tool are side by side, by length.
        let near = [Some(at), at.checked_sub(1)].into_iter().flatten();
        let row = near.into_iter().find(|&i| list.get(i).is_some_and(is_same));
        if let Some(row) = row.and_then(|i| list.get_mut(i)) {
            row.count += 1;
            row.holes.push(bore.owner);
        } else {
            list.insert(at, one);
        }
    }
    list
}

/// The depth from the outer face of the first copper layer of a span to that of the last, over the layers of a stack.
/// `thickness` gives that of a layer by its place in the list, and `None` where it is unknown.
fn depth_in_stack(
    stack: &[StackEntry],
    span: LayerSpan,
    thickness: impl Fn(usize) -> Option<Coord>,
) -> Option<Coord> {
    let foil = |layer| {
        let is_foil =
            |e: &StackEntry| e.material == StackMaterial::Copper && e.layer == Some(layer);
        stack.iter().position(is_foil)
    };
    let (a, b) = (foil(span.from)?, foil(span.to)?);
    let between = stack.iter().enumerate().take(a.max(b) + 1).skip(a.min(b));
    let body = between.filter(|(_, e)| e.material.structural());
    body.map(|(i, _)| thickness(i)).sum()
}

/// The depth of a hole in an area with a stack of its own. It goes through the copper layers of its span that the area
/// has. With fewer than two of them it has no known depth.
fn depth_in_region(region: &StackRegion, span: LayerSpan) -> Option<Coord> {
    let copper = region
        .layers
        .iter()
        .filter(|e| e.material == StackMaterial::Copper);
    let passed = || {
        let layers = copper.clone().filter_map(|e| e.layer);
        layers.filter(|&l| span.contains(l))
    };
    let (from, to) = (passed().min()?, passed().max()?);
    let thickness = |i: usize| {
        let entry = region.layers.get(i)?;
        Some(entry.thickness).filter(|&t| t > 0)
    };
    let depth = || depth_in_stack(&region.layers, LayerSpan { from, to }, thickness);
    (from != to).then(depth).flatten()
}

/// The ends of a span, the upper one first.
pub(super) fn ordered(span: LayerSpan) -> LayerSpan {
    LayerSpan {
        from: span.from.min(span.to),
        to: span.from.max(span.to),
    }
}

/// The size of a finished opening, millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Opening {
    /// The diameter, or the width of a slot.
    pub width: f64,
    /// The length of a slot from end to end.
    pub length: Option<f64>,
}

impl Opening {
    fn straight(self) -> f64 {
        self.length.map_or(0.0, |l| (l - self.width).max(0.0))
    }

    /// Square millimetres.
    pub fn area(self) -> f64 {
        self.width * self.width * std::f64::consts::FRAC_PI_4 + self.straight() * self.width
    }

    /// The way around it, millimetres.
    pub fn perimeter(self) -> f64 {
        self.width * std::f64::consts::PI + 2.0 * self.straight()
    }
}

/// What the source says of a hole, and what follows from it.
impl Measurements<'_> {
    /// What the hole is for. A via object is a via and the plated hole of a pad takes a lead, unless a record says more.
    pub(super) fn hole_function(&self, bore: &Bore) -> Option<HoleFunction> {
        let stated = self.hole_record(bore.owner).and_then(|r| r.function);
        stated.or(match bore.owner {
            Owner::Via(_) => Some(HoleFunction::Via),
            Owner::Pad(_) if bore.drill.plated => Some(HoleFunction::Component),
            _ => None,
        })
    }

    /// Whether the source identifies the hole as a via: by an object, by its function, or by saying how it is closed.
    pub(super) fn is_via(&self, bore: &Bore) -> bool {
        if bore.twin.is_some() {
            return true;
        }
        self.hole_function(bore).map_or_else(
            || {
                let tented = self.hole_record(bore.owner).and_then(|r| r.tented);
                tented.is_some() || !bore.protection.is_none()
            },
            |f| matches!(f, HoleFunction::Via | HoleFunction::Microvia),
        )
    }

    /// How many holes of a fabrication data set may be vias. An unplated one joins nothing and is none.
    pub(super) fn unidentified_holes(&self) -> usize {
        let holes = self.bores.iter().filter(|b| {
            matches!(b.owner, Owner::Hole(_))
                && self.hole_function(b).is_none()
                && !self.is_via(b)
                && self.hole_plating(b) != Some(false)
        });
        holes.count()
    }

    /// Whether the source calls the hole a microvia, itself or by a span for microvias. The size alone does not.
    pub(super) fn is_microvia(&self, bore: &Bore) -> bool {
        let is_listed = || {
            let spans = self.source.via_spans.iter();
            self.is_via(bore)
                && spans
                    .filter(|s| s.kind == ViaKind::Micro)
                    .any(|s| ordered(s.span) == ordered(bore.span))
        };
        self.hole_function(bore) == Some(HoleFunction::Microvia) || is_listed()
    }

    /// The layers that the hole joins, the upper one first. `None` when the reader only took the usual ones. A board of
    /// two copper layers has no others.
    pub(super) fn hole_span(&self, bore: &Bore) -> Option<LayerSpan> {
        let is_assumed = self.is_assumed(bore, |r| r.span);
        (!is_assumed || self.copper_layers().len() <= 2).then(|| ordered(bore.span))
    }

    /// Whether the wall is plated. Where the reader only took the usual value, a finished diameter below that of the tool
    /// or a use that needs plating shows it. `None` when nothing does.
    pub(super) fn hole_plating(&self, bore: &Bore) -> Option<bool> {
        let record = self.hole_record(bore.owner).filter(|_| bore.drill.plated);
        let is_plated = record.is_some_and(|r| {
            let is_narrower = r.finished.is_some_and(|f| f > 0 && f < bore.drill.diameter);
            let needs_it = matches!(
                r.function,
                Some(HoleFunction::Via | HoleFunction::Microvia | HoleFunction::Castellated)
            );
            is_narrower || needs_it
        });
        if is_plated {
            return Some(true);
        }
        (!self.is_assumed(bore, |r| r.plating)).then_some(bore.drill.plated)
    }

    /// Pads and vias say these things themselves, so only the record of a hole of the board can put them in doubt.
    fn is_assumed(&self, bore: &Bore, fact: impl Fn(&HoleRecord) -> Evidence) -> bool {
        let record = self.hole_record(bore.owner);
        matches!(bore.owner, Owner::Hole(_)) && record.is_some_and(|r| fact(r) == Evidence::Unknown)
    }

    /// Whether a hole widens a plated one at its place on a part of its layers. The source can call it so, and a wider
    /// unplated hole there is one too.
    pub(super) fn is_back_drill(&self, bore: &Bore) -> bool {
        self.hole_function(bore) == Some(HoleFunction::BackDrill)
            || self.back_drills.partial.contains(&bore.owner)
    }

    /// The finished opening: as stated, or the drilled one less the copper on its wall. The diameter of a hole without a
    /// record is that of the finished hole, as everywhere in the model. `None` when the record of a plated hole does not
    /// say which it is.
    pub(super) fn finished(&self, bore: &Bore) -> Option<Opening> {
        let drilled = bore.drill.diameter;
        let record = self.hole_record(bore.owner);
        let stated = record.and_then(|r| r.finished).filter(|&f| f > 0);
        let basis = record.map_or(DiameterBasis::Finished, |r| r.basis);
        let width = match (stated, basis, self.hole_plating(bore)) {
            (Some(width), _, _) => width,
            (None, DiameterBasis::Finished, _) | (None, _, Some(false)) => drilled,
            (None, DiameterBasis::Drilled, Some(true)) => {
                let wall = self.source.plating.hole_wall.filter(|&w| w > 0)?;
                drilled.saturating_sub(wall.saturating_mul(2))
            }
            (None, DiameterBasis::Unspecified, Some(true)) | (None, _, None) => return None,
        };
        // The wall takes as much from the length of a slot as from its width.
        let length = bore.drill.slot_length.map(|l| l - (drilled - width));
        (width > 0).then(|| Opening {
            width: width as f64 / 1e6,
            length: length.map(|l| l as f64 / 1e6),
        })
    }

    /// The areas with a stack of their own that a place is in.
    fn stacks_at(&self, place: Point) -> impl Iterator<Item = &StackRegion> {
        let regions = self.regions.iter();
        let around = regions.filter(move |(_, area)| area.contains_point(place));
        around.map(|(region, _)| *region)
    }

    /// Whether the board has a copper layer at a place. An area with a stack of its own may lack it.
    pub(super) fn has_copper_at(&self, layer: Layer, place: Point) -> bool {
        self.stacks_at(place).all(|r| r.contains_layer(layer))
    }

    /// Whether a hole goes through a copper layer that the board has there.
    pub(super) fn passes(&self, bore: &Bore, layer: Layer) -> bool {
        bore.span.contains(layer) && self.has_copper_at(layer, bore.center)
    }

    /// The depth of a hole in the stack at its place. Areas that overlap give none where they do not agree. `main` gives it
    /// where the stack-up of the board holds.
    fn depth_at(
        &self,
        place: Point,
        span: LayerSpan,
        main: impl Fn() -> Option<Coord>,
    ) -> Option<Coord> {
        let mut depths = self.stacks_at(place).map(|r| depth_in_region(r, span));
        let Some(first) = depths.next() else {
            return main();
        };
        first.filter(|_| depths.all(|d| d == first))
    }

    /// The depth of a hole at a place between the outer faces of its end layers, millimetres, from the stack-up there or
    /// the thickness of the board. Readers fill in the usual thickness where their source has none, so that value alone
    /// proves nothing.
    pub(super) fn known_depth(&self, place: Point, span: Option<LayerSpan>) -> Option<f64> {
        let span = span?;
        let main = || {
            let whole = || {
                let stated = self.stated_thickness();
                stated.filter(|_| span == LayerSpan::THROUGH)
            };
            let depth = depth_in_stack(&self.source.stackup, span, |i| self.thickness_of(i));
            depth.or_else(whole)
        };
        let depth = self.depth_at(place, span, main)?;
        Some(depth as f64 / 1e6)
    }

    /// The depth of a hole as the build has it, also where a reader put the usual thickness, and with the thickness of the
    /// board for a through hole that the stack-up gives none.
    fn usual_depth(&self, bore: &Bore) -> Option<Coord> {
        let stack = &self.source.stackup;
        let thickness = |i: usize| Some(stack.get(i)?.thickness).filter(|&t| t > 0);
        let main = || {
            let whole = || super::thickness(self.source).value;
            let is_through = bore.span == LayerSpan::THROUGH;
            depth_in_stack(stack, bore.span, thickness).or_else(|| is_through.then(whole))
        };
        self.depth_at(bore.center, bore.span, main)
    }

    /// The `places` that are on the board or at its edge, where castellated holes lie. All of them without an outline.
    pub(super) fn on_board<T: Copy>(&self, places: &[(Xy, T)]) -> Vec<(Xy, T)> {
        let Some(board) = self.board.as_ref().filter(|_| !places.is_empty()) else {
            return places.to_vec();
        };
        let edges = Edges::new([(0, board)]);
        let is_on = |at: Xy| {
            !edges.containing(at).is_empty() || edges.from_place(at, AT_EDGE, |_| true).is_some()
        };
        let on = places.iter().filter(|(at, _)| is_on(*at));
        on.copied().collect()
    }

    /// The largest sum of `places`, which are [on the board](Self::on_board), in a square window, for each window size,
    /// per square centimetre of the board in the window. Windows start at the lower left corner of the board and move by
    /// half their side. One with too little board in it does not count, and a size without any that counts has no peak.
    pub(super) fn local_peaks(&self, places: &[(Xy, f64)], options: &DetailOptions) -> LocalPeaks {
        let bounds = match &self.board {
            Some(board) => board.bounds(),
            None => bounds_of(places.iter().map(|(at, _)| *at)),
        };
        let mut out = LocalPeaks::default();
        if places.is_empty() {
            return out;
        }
        let sizes = options.windows_mm.iter();
        for &window in sizes.filter(|w| w.is_finite() && **w > 0.0) {
            let grid = Grid::over(bounds, window / 2.0, MAX_CELLS);
            let mut sums = vec![0.0; grid.columns * grid.rows];
            for (at, weight) in places {
                let cell = |k: usize| ((at[k] - grid.origin[k]) / grid.cell).max(0.0) as usize;
                let (column, row) = (cell(0).min(grid.columns - 1), cell(1).min(grid.rows - 1));
                sums[row * grid.columns + column] += weight;
            }
            let board = self.board.as_ref().map(|b| grid.areas(b));
            let sum = |cells: &[f64], row: usize, column: usize| {
                let rows = row..(row + 2).min(grid.rows);
                let across = column..(column + 2).min(grid.columns);
                rows.flat_map(|r| across.clone().map(move |c| r * grid.columns + c))
                    .map(|cell| cells[cell])
                    .sum::<f64>()
            };
            let side = grid.cell * 2.0;
            let rows = 0..(grid.rows - 1).max(1);
            let starts = rows.flat_map(|r| (0..(grid.columns - 1).max(1)).map(move |c| (r, c)));
            let shares = starts.filter_map(|(row, column)| {
                let area = match &board {
                    Some(board) => Some(sum(board, row, column))
                        .filter(|&a| has_enough_board(a, side, options.window_board_percent))?,
                    None => side * side,
                };
                Some((row, column, sum(&sums, row, column) / area))
            });
            let Some((row, column, most)) = shares.reduce(|a, b| if b.2 > a.2 { b } else { a })
            else {
                out.without_board += 1;
                continue;
            };
            let from = [(0, column), (1, row)].map(|(k, i)| grid.origin[k] + i as f64 * grid.cell);
            out.found.push(LocalPeak {
                window_mm: side,
                peak_per_cm2: most * 100.0,
                from: point(from),
                to: point(from.map(|v| v + side)),
            });
        }
        out
    }
}

/// The peaks of some places in windows.
#[derive(Default)]
pub(super) struct LocalPeaks {
    pub found: Vec<LocalPeak>,
    /// How many sizes have no peak, because the board fills too little of every window.
    pub without_board: usize,
}

impl LocalPeaks {
    /// The note on the sizes without a peak, for [`notes`].
    pub fn note(without_board: usize) -> (usize, &'static str, &'static str) {
        (
            without_board,
            "window-board",
            "The board fills too little of every window of one size, so that size has no values.",
        )
    }
}

/// The centre of a castellated hole is on the edge of the board. Files round it, millimetres.
const AT_EDGE: f64 = 2e-3;

/// Most cells of the grid for local values.
const MAX_CELLS: usize = 4_000_000;

/// The notes on what was found to be missing: how many times, the code and the sentence. None for what was not found.
pub(super) fn notes(
    found: impl IntoIterator<Item = (usize, &'static str, &'static str)>,
) -> Vec<Diagnostic> {
    let found = found.into_iter().filter(|(count, _, _)| *count > 0);
    found
        .map(|(count, code, message)| {
            note(code, message).times(u32::try_from(count).unwrap_or(u32::MAX))
        })
        .collect()
}

/// The row that is for something, made when it is not there yet.
pub(super) fn row_of<T>(
    rows: &mut Vec<T>,
    is_it: impl Fn(&T) -> bool,
    new: impl FnOnce() -> T,
) -> Option<&mut T> {
    let at = rows.iter().position(is_it).unwrap_or(rows.len());
    if at == rows.len() {
        rows.push(new());
    }
    rows.get_mut(at)
}

/// The sum of what is known of some values: 0 without values, `None` when none of them is known.
pub(super) fn known_sum(values: impl IntoIterator<Item = Option<f64>>) -> Option<f64> {
    let mut values = values.into_iter().peekable();
    if values.peek().is_none() {
        return Some(0.0);
    }
    values.flatten().reduce(|a, b| a + b)
}

/// The holes that the source says are filled or plugged. `None` when it says of no hole how it is closed.
pub(super) fn to_plug(measured: &Measurements<'_>) -> Option<HolesToPlug> {
    let bores = &measured.bores;
    if bores.iter().all(|b| b.protection.is_none()) {
        return None;
    }
    let is_plugged = |b: &&Bore| b.protection.filled || b.protection.plugged.contains(&true);
    let holes: Vec<PlugHole> = bores
        .iter()
        .filter(is_plugged)
        .map(|b| {
            let depth = measured.usual_depth(b);
            PlugHole {
                owner: b.via(),
                position: b.center,
                diameter: b.drill.diameter,
                slot_length: b.drill.slot_length,
                span: b.span,
                protection: b.protection,
                depth,
                volume_mm3: depth.map(|d| b.area() * d as f64 / 1e6),
            }
        })
        .collect();
    Some(HolesToPlug {
        volume_mm3: holes.iter().map(|h| h.volume_mm3).sum(),
        holes,
    })
}
