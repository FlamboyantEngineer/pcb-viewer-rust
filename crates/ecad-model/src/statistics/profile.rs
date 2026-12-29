//! The outline of the board: sizes, contours, corners, necks and centre.

use std::f64::consts::{FRAC_PI_2, PI};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::edges::{Edges, Gap, neck_at_corners};
use super::figures::least;
use super::holes::Bore;
use super::measure::{millimetres, note};
use super::{DetailOptions, Located, Measurements, percent};
use crate::Diagnostic;
use crate::geometry::{Contour, PathSegment, Point};
use crate::layer::Layer;
use crate::outline::board_regions;

/// A rectangle that may be turned.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct TurnedRectangle {
    /// The longer side.
    pub width_mm: f64,
    /// The shorter side.
    pub height_mm: f64,
    /// Its area.
    pub area_mm2: f64,
    /// The direction of the longer side, degrees counter-clockwise from the X axis: from 0 up to and without 180, and
    /// for a square without 90.
    pub orientation_deg: f64,
}

/// The outline of the board: sizes, contours, corners, necks and centre. The outer contours of a finished board are the
/// edges around each of its pieces, and the inner ones those of the cut-outs in a piece. Drilled holes and slots are
/// neither.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct ProfileStatistics {
    /// The overall size along X. `None`, like all other figures, without an outline.
    pub width_mm: Option<f64>,
    /// The overall size along Y.
    pub height_mm: Option<f64>,
    /// The area of the upright rectangle around the board.
    pub bounding_mm2: Option<f64>,
    /// The rectangle of the smallest area around the board, however it is turned.
    pub minimum_rectangle: Option<TurnedRectangle>,
    /// The area inside the outer contours, with the cut-outs in it.
    pub gross_mm2: Option<f64>,
    /// The area of all cut-outs, without board that lies inside one.
    pub cutout_mm2: Option<f64>,
    /// [`Self::gross_mm2`] as a share of [`Self::bounding_mm2`].
    pub bounding_fill_percent: Option<f64>,
    /// How many outer contours there are: the pieces of the board.
    pub external_contours: Option<usize>,
    /// How many cut-outs lie inside the board.
    pub internal_cutouts: Option<usize>,
    /// Straight edges of all contours as drawn. Lines that go on in one direction are one edge.
    pub straight_edges: Option<usize>,
    /// Arcs of all contours as drawn. Arcs that go on around one centre are one, so a circle is one arc.
    pub arcs: Option<usize>,
    /// The length of the outer contours.
    pub external_length_mm: Option<f64>,
    /// The length of the cut-outs.
    pub internal_length_mm: Option<f64>,
    /// The length of all contours.
    pub contour_length_mm: Option<f64>,
    /// The smallest radius of an arc that bends into the board, such as the corner of a cut-out: the largest cutter
    /// that can make it. `None` without such an arc.
    pub minimum_internal_radius_mm: Option<f64>,
    /// The smallest radius of an arc that bends around the board, such as a rounded corner of it. `None` without one.
    pub minimum_external_radius_mm: Option<f64>,
    /// Corners into the board without a radius.
    pub sharp_internal_corners: Option<usize>,
    /// Corners of the board without a radius.
    pub sharp_external_corners: Option<usize>,
    /// The narrowest place of the board, millimetres, between any two edges that face each other. `None` where none do, as
    /// on a triangle.
    pub minimum_neck_mm: Option<Located>,
    /// The shortest way through the board between two cut-outs, millimetres. `None` with fewer than two in one piece.
    pub minimum_cutout_spacing_mm: Option<Located>,
    /// The shortest way through the board from a cut-out to the outer edge, millimetres. `None` without a cut-out.
    pub minimum_cutout_to_edge_mm: Option<Located>,
    /// The centre of the area of the board, cut-outs taken out. It can lie beside the board.
    pub centroid: Option<Point>,
    /// The area of the holes and slots that pass every copper layer there is at their place, at their drill size and before
    /// plating or filling. Holes that overlap count once, and cut-outs do not count.
    pub through_opening_mm2: Option<f64>,
    /// The base material seen from above: the board less its cut-outs and [`Self::through_opening_mm2`].
    pub substrate_mm2: Option<f64>,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// Shorter pieces of a contour come from rounding and count as nothing, millimetres.
const SPECK: f64 = 1e-3;
/// Edges that turn by more meet at a corner, radians: 10 degrees. Chords of a curve turn by less.
const CORNER: f64 = PI / 18.0;

/// One piece of a contour, millimetres.
struct Step {
    from: Xy,
    to: Xy,
    /// Centre, radius and turn in radians, counter-clockwise.
    arc: Option<(Xy, f64, f64)>,
}

fn direction(a: Xy, b: Xy) -> f64 {
    (b[1] - a[1]).atan2(b[0] - a[0])
}

fn distance(a: Xy, b: Xy) -> f64 {
    (b[0] - a[0]).hypot(b[1] - a[1])
}

/// The turn from one direction to another, from -π to π.
fn turn(from: f64, to: f64) -> f64 {
    let turn = (to - from).rem_euclid(2.0 * PI);
    if turn > PI { turn - 2.0 * PI } else { turn }
}

impl Step {
    fn length(&self) -> f64 {
        match self.arc {
            Some((_, radius, sweep)) => radius * sweep.abs(),
            None => distance(self.from, self.to),
        }
    }

    /// The directions at its start and its end.
    fn directions(&self) -> [f64; 2] {
        match self.arc {
            Some((center, _, sweep)) => {
                let start = direction(center, self.from) + FRAC_PI_2.copysign(sweep);
                [start, start + sweep]
            }
            None => [direction(self.from, self.to); 2],
        }
    }

    /// The turn where `next` begins.
    fn turn_to(&self, next: &Self) -> f64 {
        turn(self.directions()[1], next.directions()[0])
    }

    /// Whether `next` goes on along the same line or circle.
    fn goes_on(&self, next: &Self) -> bool {
        match (self.arc, next.arc) {
            (None, None) => self.turn_to(next).abs() < 1e-3,
            (Some((c, r, s)), Some((d, q, t))) => {
                distance(c, d) < 2.0 * SPECK && (r - q).abs() < 2.0 * SPECK && s * t > 0.0
            }
            _ => false,
        }
    }
}

fn steps(contour: &Contour) -> Vec<Step> {
    let mut from = millimetres(contour.start);
    let mut out = Vec::new();
    for segment in &contour.segments {
        let to = millimetres(segment.end());
        let arc = match *segment {
            PathSegment::Arc { center, sweep, .. } if sweep.is_finite() => {
                let center = millimetres(center);
                let sweep = sweep.clamp(-360.0, 360.0).to_radians();
                let radius = distance(center, from);
                (radius * sweep.abs() > SPECK).then_some((center, radius, sweep))
            }
            PathSegment::Arc { .. } | PathSegment::Line { .. } => None,
        };
        let step = Step { from, to, arc };
        if step.length() > SPECK {
            out.push(step);
        }
        from = to;
    }
    out
}

/// What the drawn contours are made of.
#[derive(Default)]
struct Drawn {
    lines: usize,
    arcs: usize,
    length: f64,
    /// Radii of arcs, and corners without one: into the board, and around it.
    radii: [Option<f64>; 2],
    sharp: [usize; 2],
    /// Runs of lines that look like the chords of a curve.
    chorded: usize,
}

impl Drawn {
    /// Adds a contour. The board is inside an outline and outside a cut-out.
    fn add(&mut self, contour: &Contour, is_outline: bool) {
        let steps = steps(contour);
        let is_left = (contour.signed_area() > 0.0) == is_outline;
        let around = |turn: f64| usize::from((turn > 0.0) == is_left);
        let joints = || steps.iter().zip(steps.iter().cycle().skip(1));
        let mut last: Vec<&Step> = joints()
            .filter(|(a, b)| !a.goes_on(b))
            .map(|j| j.0)
            .collect();
        if last.is_empty() {
            last.extend(steps.first());
        }
        let arcs = last.iter().filter(|s| s.arc.is_some()).count();
        self.arcs += arcs;
        self.lines += last.len() - arcs;
        self.length += steps.iter().map(Step::length).sum::<f64>();
        for (_, radius, sweep) in steps.iter().filter_map(|s| s.arc) {
            let least = &mut self.radii[around(sweep)];
            *least = Some(least.map_or(radius, |r| r.min(radius)));
        }
        for (a, b) in joints() {
            let turn = a.turn_to(b);
            if turn.abs() > CORNER {
                self.sharp[around(turn)] += 1;
            }
        }
        self.chorded += chorded_runs(&steps);
    }
}

/// Runs of four lines or more of one length that turn by one small angle after another.
fn chorded_runs(steps: &[Step]) -> usize {
    let mut runs = 0;
    let mut joints = 0;
    let mut before = 0.0;
    for (a, b) in steps.iter().zip(steps.iter().skip(1)) {
        let turn = a.turn_to(b);
        let is_chord = a.arc.is_none()
            && b.arc.is_none()
            && (0.002..=2.0 * CORNER).contains(&turn.abs())
            && (a.length() - b.length()).abs() < 0.05 * a.length() + SPECK;
        let is_same = (turn - before).abs() < 0.1 * turn.abs() + 0.005;
        joints = match (is_chord, is_same) {
            (false, _) => 0,
            (true, true) => joints + 1,
            (true, false) => 1,
        };
        before = turn;
        runs += usize::from(joints == 3);
    }
    runs
}

/// The corners of the smallest convex shape around some places, counter-clockwise.
fn hull(mut places: Vec<Xy>) -> Vec<Xy> {
    places.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    places.dedup();
    let half = |places: &mut dyn Iterator<Item = Xy>| {
        let mut chain: Vec<Xy> = Vec::new();
        for p in places {
            while let [.., a, b] = chain[..]
                && (b[0] - a[0]) * (p[1] - a[1]) <= (b[1] - a[1]) * (p[0] - a[0])
            {
                chain.pop();
            }
            chain.push(p);
        }
        chain.pop();
        chain
    };
    let mut out = half(&mut places.iter().copied());
    out.append(&mut half(&mut places.iter().rev().copied()));
    out
}

/// An arc of a contour, which reaches further than its chords.
struct Round {
    center: Xy,
    radius: f64,
    /// The direction from the centre to where it starts, and its turn from there, radians.
    start: f64,
    sweep: f64,
}

impl Round {
    fn of(step: &Step) -> Option<Self> {
        let (center, radius, sweep) = step.arc?;
        Some(Self {
            center,
            radius,
            start: direction(center, step.from),
            sweep,
        })
    }

    /// How far it reaches in a direction, if that is where it bulges to.
    fn reach(&self, u: Xy) -> Option<f64> {
        let turn = (u[1].atan2(u[0]) - self.start) * self.sweep.signum();
        let is_on = turn.rem_euclid(2.0 * PI) <= self.sweep.abs();
        is_on.then(|| self.center[0] * u[0] + self.center[1] * u[1] + self.radius)
    }
}

/// The upright rectangle or the one along a side of the hull that has the smallest area around some places and arcs. Sizes
/// within `margin` millimetres are the same, and of those the least turned one counts.
fn minimum_rectangle(places: Vec<Xy>, arcs: &[Round], margin: f64) -> Option<TurnedRectangle> {
    let hull = hull(places);
    let n = hull.len();
    if n < 3 {
        return None;
    }
    let at = |i: usize| hull[i % n];
    let toward = |u: Xy, p: Xy| p[0] * u[0] + p[1] * u[1];
    // The corners furthest along `u`, across it to the left, back and to the right.
    let around = |u: Xy, corners: [Xy; 4]| {
        let ways = [u, [-u[1], u[0]], [-u[0], -u[1]], [u[1], -u[0]]];
        let reach = |k: usize| {
            let arcs = arcs.iter().filter_map(|a| a.reach(ways[k]));
            arcs.fold(toward(ways[k], corners[k]), f64::max)
        };
        let (along, height) = (reach(0) + reach(2), reach(1) + reach(3));
        let angle = u[1].atan2(u[0]).to_degrees();
        let is_square = (along - height).abs() <= 1e-5;
        let angle = if along >= height { angle } else { angle + 90.0 };
        let period = if is_square { 90.0 } else { 180.0 };
        let orientation = angle.rem_euclid(period);
        // A hair less than a whole period is rounding.
        let is_whole = period - orientation < 1e-9;
        TurnedRectangle {
            width_mm: along.max(height),
            height_mm: along.min(height),
            area_mm2: along * height,
            orientation_deg: if is_whole { 0.0 } else { orientation },
        }
    };
    let furthest = |u: Xy| {
        let corners = hull.iter().copied();
        corners.max_by(|&a, &b| toward(u, a).total_cmp(&toward(u, b)))
    };
    let upright = [
        furthest([1.0, 0.0])?,
        furthest([0.0, 1.0])?,
        furthest([-1.0, 0.0])?,
        furthest([0.0, -1.0])?,
    ];
    let mut found = vec![around([1.0, 0.0], upright)];
    // The corners furthest ahead, furthest across and furthest back only move on as the side turns.
    let [mut ahead, mut across, mut back] = [1, 1, 1];
    for i in 0..n {
        let (a, b) = (at(i), at(i + 1));
        let long = distance(a, b);
        let u = [(b[0] - a[0]) / long, (b[1] - a[1]) / long];
        let forward = |k: usize| (at(k)[0] - a[0]) * u[0] + (at(k)[1] - a[1]) * u[1];
        let left = |k: usize| (at(k)[1] - a[1]) * u[0] - (at(k)[0] - a[0]) * u[1];
        ahead = ahead.max(i + 1);
        while forward(ahead + 1) > forward(ahead) {
            ahead += 1;
        }
        across = across.max(ahead);
        while left(across + 1) > left(across) {
            across += 1;
        }
        back = back.max(across);
        while forward(back + 1) < forward(back) {
            back += 1;
        }
        found.push(around(u, [at(ahead), at(across), at(back), a]));
    }
    let least = found
        .iter()
        .min_by(|a, b| a.area_mm2.total_cmp(&b.area_mm2))?;
    let most = least.area_mm2 + margin * (least.width_mm + least.height_mm);
    let same = found.iter().filter(|r| r.area_mm2 <= most);
    same.min_by(|a, b| a.orientation_deg.total_cmp(&b.orientation_deg))
        .copied()
}

fn located(value: f64, from: Xy, to: Xy) -> Located {
    Located {
        value,
        layer: None,
        from: point(from),
        to: point(to),
        owners: Vec::new(),
    }
}

/// How many times wider than the way across the circle between two sides can be: those 30 degrees out of parallel.
const WIDER: f64 = 1.036;

/// The narrowest place of the board. Most boards have one within `reach`, so wider ones are only looked for without it.
fn narrowest(board: &Region, options: &DetailOptions, size: f64) -> Option<Located> {
    let step = options.sample();
    let mut limit = options.reach();
    let edges = Edges::new([(0, board)]);
    let at_corner = neck_at_corners(board, size).map(|[a, b]| located(distance(a, b), a, b));
    if let Some(neck) = &at_corner {
        limit = limit.min(neck.value * WIDER);
    }
    loop {
        let found = edges.widths(step.max(size * 1e-5), limit);
        // The circle may touch a third edge a little earlier. The way across is what counts here.
        let found = found
            .found
            .iter()
            .map(|w| located(distance(w.from, w.to), w.from, w.to));
        let narrowest = least(at_corner.iter().cloned().chain(found));
        let needed = narrowest.as_ref().map(|n| n.value * WIDER);
        if limit > size || needed.is_some_and(|n| n <= limit) {
            return narrowest;
        }
        limit = needed.unwrap_or(limit * 4.0);
    }
}

/// The shortest ways between two cut-outs and from a cut-out to the outer edge, each inside one piece of the board.
fn cutout_distances(board: &Region, size: f64) -> [Option<Located>; 2] {
    let mut best: [Option<Gap>; 2] = [None; 2];
    for piece in board.pieces() {
        let holes = piece.cavities();
        let outer = piece.filled(|_| true);
        if holes.is_empty() {
            continue;
        }
        let edges = Edges::new(holes.iter().chain([&outer]).enumerate());
        let edge = holes.len();
        for (i, hole) in holes.iter().enumerate() {
            let reach = |found: Option<Gap>| found.map_or(size, |g| g.width);
            let next = edges.from_area(hole, reach(best[0]), |tag| tag != i && tag != edge);
            best[0] = next.or(best[0]);
            let next = edges.from_area(hole, reach(best[1]), |tag| tag == edge);
            best[1] = next.or(best[1]);
        }
    }
    best.map(|gap| gap.map(|g| located(g.width, g.from, g.to)))
}

/// The holes that pass every copper layer there is where they are. A part of the board with a stack of its own can have
/// fewer than the board.
fn through_holes(measured: &Measurements<'_>) -> Region {
    let layers = measured.copper_layers();
    let passes = |b: &Bore, layers: &[Layer]| layers.iter().all(|&l| b.span.contains(l));
    let mut through = measured.all_holes(|b| passes(b, &layers));
    for part in &measured.source().stack_regions {
        let own = layers.iter().copied().filter(|&l| part.contains_layer(l));
        let own: Vec<Layer> = own.collect();
        if own.is_empty() || own.len() == layers.len() {
            continue;
        }
        let holes = measured.all_holes(|b| !passes(b, &layers) && passes(b, &own));
        let inside = Region::polygon(&part.polygon, measured.options.tolerance);
        through.add(holes.within(&inside));
    }
    through
}

impl ProfileStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let mut out = Self::default();
        let Some(board) = &measured.board else {
            out.notes.push(note(
                "no-outline",
                "The board has no closed outline, so its profile is unknown.",
            ));
            return out;
        };
        let source = measured.source();
        let [outlines, cutouts] = [&source.outlines, &source.cutouts];
        let mut drawn = [Drawn::default(), Drawn::default()];
        for contour in outlines {
            drawn[0].add(contour, true);
        }
        for contour in cutouts {
            drawn[1].add(contour, false);
        }

        let outer = board.filled(|_| true);
        let external = outer.rings().count();
        let internal = board.rings().count() - external;
        let has_notch = || {
            let regions = board_regions(outlines, cutouts);
            regions.iter().any(|r| !r.notches.is_empty())
        };
        // Contours that cross make other contours on the finished board than those drawn.
        let is_as_drawn = external == outlines.len() && internal == cutouts.len() && !has_notch();
        let (places, arcs, lengths) = if is_as_drawn {
            let corners = outlines.iter();
            let corners = corners.flat_map(|c| c.flatten(measured.options.tolerance));
            let places: Vec<Xy> = corners.map(millimetres).collect();
            let arcs = outlines.iter().flat_map(steps);
            let arcs: Vec<Round> = arcs.filter_map(|s| Round::of(&s)).collect();
            (places, arcs, [drawn[0].length, drawn[1].length])
        } else {
            out.notes.push(note(
                "crossing-contours",
                "Contours of the board cross, repeat each other or lie off it. Edges and corners are counted as drawn, all else on the \
                 finished board.",
            ));
            let places = outer.rings().flatten().copied().collect();
            let around = outer.perimeter();
            (places, Vec::new(), [around, board.perimeter() - around])
        };
        let chorded = drawn[0].chorded + drawn[1].chorded;
        if chorded > 0 {
            out.notes.push(
                note(
                    "chorded-curve",
                    "A curve is drawn as short lines. They count as straight edges, and its radius is not among the \
                     corners.",
                )
                .times(u32::try_from(chorded).unwrap_or(u32::MAX)),
            );
        }

        let bounds = if is_as_drawn {
            let boxes = outlines.iter().map(Contour::bbox);
            let whole = boxes.reduce(|mut a, b| {
                a.union(&b);
                a
            });
            whole.map_or(board.bounds(), |b| {
                let [min, max] = [b.min, b.max].map(millimetres);
                [min[0], min[1], max[0], max[1]]
            })
        } else {
            board.bounds()
        };
        let [width, height] = [bounds[2] - bounds[0], bounds[3] - bounds[1]];
        let size = width.hypot(height);
        let area = board.area();
        let gross = outer.area();
        out.width_mm = Some(width);
        out.height_mm = Some(height);
        out.bounding_mm2 = Some(width * height);
        // Coordinates are rounded to a nanometre, and curves of a finished board to their chords.
        let margin = if is_as_drawn {
            1e-4
        } else {
            1e-4 + measured.options.tolerance * 3e-6
        };
        out.minimum_rectangle = minimum_rectangle(places, &arcs, margin);
        out.gross_mm2 = Some(gross);
        out.cutout_mm2 = Some(if internal == 0 { 0.0 } else { gross - area });
        out.bounding_fill_percent = percent(gross, width * height);
        out.external_contours = Some(external);
        out.internal_cutouts = Some(internal);
        out.straight_edges = Some(drawn[0].lines + drawn[1].lines);
        out.arcs = Some(drawn[0].arcs + drawn[1].arcs);
        out.external_length_mm = Some(lengths[0]);
        out.internal_length_mm = Some(lengths[1]);
        out.contour_length_mm = Some(lengths[0] + lengths[1]);
        let radius = |k: usize| {
            let radii = drawn.iter().filter_map(|d| d.radii[k]);
            radii.reduce(f64::min)
        };
        out.minimum_internal_radius_mm = radius(0);
        out.minimum_external_radius_mm = radius(1);
        out.sharp_internal_corners = Some(drawn[0].sharp[0] + drawn[1].sharp[0]);
        out.sharp_external_corners = Some(drawn[0].sharp[1] + drawn[1].sharp[1]);
        out.minimum_neck_mm = narrowest(board, options, size);
        if out.minimum_neck_mm.is_none() {
            out.notes.push(note(
                "no-neck",
                "No two sides of the board face each other, as on a triangle, so it has no narrowest place.",
            ));
        }
        [out.minimum_cutout_spacing_mm, out.minimum_cutout_to_edge_mm] =
            cutout_distances(board, size);
        out.centroid = board.centroid().map(point);

        let opened = through_holes(measured).within(board).area();
        out.through_opening_mm2 = Some(opened);
        out.substrate_mm2 = Some((area - opened).max(0.0));
        out
    }
}
