//! What the statistics of solder mask, legend and paste share: pieces of artwork filed by place, the widths and
//! distances that they report, and coverage in windows.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use std::sync::OnceLock;

use super::area::{Region, Xy, point};
use super::boxes::Boxes;
use super::edges::{Edges, Gap, Grid, Width, Widths};
use super::measure::{note, on_sides};
use super::{
    Completeness, DetailOptions, Distribution, Interval, Located, Measurements, figures, intervals,
};
use crate::Diagnostic;
use crate::geometry::Point;
use crate::layer::{Layer, Side};

/// Closer edges lie on each other: the corners of areas are rounded to about as much.
const LEAST_WIDTH_MM: f64 = 1e-5;

/// Most windows on one side of a board.
const MAX_WINDOWS: usize = 100_000;

/// How wide something is along its boundary.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct WidthSpread {
    /// The widths at places spaced evenly along the boundary, micrometres. `None` where everything is wider than
    /// [`DetailOptions::reach_mm`].
    pub spread_um: Option<Distribution>,
    /// The same widths by [`DetailOptions::width_intervals_um`]. The weights are lengths of boundary, millimetres.
    pub intervals_um: Vec<Interval>,
    /// The narrowest place, micrometres. It can lie between two of the places of the spread.
    pub narrowest_um: Option<Located>,
    /// What the narrowest place is worth, and how many samples along the boundary have a width.
    pub completeness: Completeness,
}

impl WidthSpread {
    pub(super) fn of(widths: Widths, layer: Layer, options: &DetailOptions) -> Self {
        let beyond = widths.count_beyond();
        let kept = widths
            .found
            .into_iter()
            .filter(|w| w.width >= LEAST_WIDTH_MM);
        let found: Vec<Width> = kept.collect();
        let samples = || {
            found
                .iter()
                .filter(|w| w.is_sample)
                .map(|w| micrometres(w.width))
        };
        let narrowest = found.iter().min_by(|a, b| a.width.total_cmp(&b.width));
        let step = options.sample();
        Self {
            completeness: Completeness::of(
                Some(options.stated_reach()),
                narrowest.is_some(),
                samples().count(),
                beyond,
            ),
            spread_um: Distribution::of(samples()),
            intervals_um: intervals(samples().map(|w| (w, step)), &options.width_intervals_um),
            narrowest_um: narrowest.map(|w| located(micrometres(w.width), layer, w.from, w.to)),
        }
    }
}

/// What `measure` finds on each side, and all notes in the order of the sides. `without_outline` tells what is unknown of
/// a board without an outline.
pub(super) fn of_sides<T: Send>(
    measured: &Measurements<'_>,
    without_outline: &str,
    measure: impl Fn(Side, &mut Vec<Diagnostic>) -> Option<T> + Sync,
) -> ([Option<T>; 2], Vec<Diagnostic>) {
    let found = on_sides(|side| {
        let mut notes = Vec::new();
        Some((measure(side, &mut notes), notes))
    });
    let mut notes = Vec::new();
    let sides = found.map(|found| {
        let (out, own) = found?;
        notes.extend(own);
        out
    });
    if measured.board.is_none() && sides.iter().any(Option::is_some) {
        notes.push(note("no-outline", without_outline));
    }
    (sides, notes)
}

/// Where something was measured on a layer.
pub(super) fn located(value: f64, layer: Layer, from: Xy, to: Xy) -> Located {
    Located::new(value, Some(layer), [from, to].map(point), Vec::new())
}

/// A length of millimetres in micrometres, to the nanometre: corners are rounded to a fraction of one, and a width of
/// exactly 150 um must not end up in the interval below it.
pub(super) fn micrometres(length_mm: f64) -> f64 {
    // The sum turns -0 into 0.
    (length_mm * 1e6).round() / 1e3 + 0.0
}

/// A distance in micrometres.
pub(super) fn distance(gap: &Gap, layer: Layer) -> Located {
    located(micrometres(gap.width), layer, gap.from, gap.to)
}

/// The area of an overlap, square millimetres, without the slivers where two edges only lie on each other.
pub(super) fn overlap_pieces(overlap: &Region) -> impl Iterator<Item = (Region, f64)> + '_ {
    let pieces = overlap.pieces().map(|piece| {
        let area = piece.area();
        (piece, area)
    });
    pieces.filter(|(_, area)| *area > 1e-6)
}

/// A place in an area, beside the middle of its longest edge.
pub(super) fn place_in(area: &Region) -> Option<Xy> {
    let long = |[a, b]: &[Xy; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
    let edge = area
        .edges()
        .max_by(|a, b| long(a).total_cmp(&long(b)))
        .filter(|e| long(e) > 0.0)?;
    let ([a, b], inward) = (edge, LEAST_WIDTH_MM / long(&edge));
    Some([
        f64::midpoint(a[0], b[0]) - (b[1] - a[1]) * inward,
        f64::midpoint(a[1], b[1]) + (b[0] - a[0]) * inward,
    ])
}

/// Areas filed by place.
pub(super) struct Pieces {
    pub all: Vec<Region>,
    /// The numbers of the areas from left to right.
    order: Vec<usize>,
    /// Their boxes, by place in `order`.
    boxes: Boxes,
    edges: OnceLock<Edges>,
}

impl Pieces {
    pub fn new(all: Vec<Region>) -> Self {
        let mut boxes: Vec<_> = all.iter().map(Region::bounds).zip(0..).collect();
        boxes.sort_by(|(a, _), (b, _)| a[0].total_cmp(&b[0]));
        let (boxes, order): (Vec<_>, _) = boxes.into_iter().unzip();
        Self {
            boxes: Boxes::new(boxes.into_iter().enumerate()),
            order,
            edges: OnceLock::new(),
            all,
        }
    }

    /// The connected pieces of a [merged](Region::merged) region.
    pub fn of(region: &Region) -> Self {
        Self::new(region.pieces().collect())
    }

    /// The areas whose boxes touch `box_`, with their numbers, from left to right.
    pub fn near(&self, box_: [f64; 4]) -> impl Iterator<Item = (usize, &Region)> {
        let near = self.boxes.near(box_, 0.0);
        let near = near.filter_map(|place| self.order.get(place));
        near.filter_map(|&i| Some((i, self.all.get(i)?)))
    }

    /// The areas whose boxes touch `box_`, together.
    pub fn gathered(&self, box_: [f64; 4]) -> Region {
        let mut out = Region::default();
        for (_, area) in self.near(box_) {
            out.add(area.clone());
        }
        out
    }

    /// The boundaries of all areas, tagged with their numbers. They are filed when they are first asked for.
    pub fn edges(&self) -> &Edges {
        self.edges
            .get_or_init(|| Edges::new(self.all.iter().enumerate()))
    }

    /// The shortest way from one of the areas to one of `others` that `accept`s the pair of numbers. It is found first
    /// within `usual` millimetres, which spares looking all over the board from every area.
    pub fn shortest(
        &self,
        others: &Edges,
        usual: f64,
        accept: impl Fn(usize, usize) -> bool,
    ) -> Option<(usize, Gap)> {
        let within = |limit: f64| {
            let mut best: Option<(usize, Gap)> = None;
            for (i, area) in self.all.iter().enumerate() {
                let limit = best.map_or(limit, |(_, gap)| gap.width);
                let found = others.from_area(area, limit, |tag| accept(i, tag));
                if let Some(gap) = found
                    && best.is_none_or(|(_, b)| gap.width < b.width)
                {
                    best = Some((i, gap));
                }
                if best.is_some_and(|(_, gap)| gap.width <= 0.0) {
                    break;
                }
            }
            best
        };
        within(usual).or_else(|| within(f64::INFINITY))
    }

    /// The narrowest space between two of the areas, micrometres. `None` for fewer than two.
    pub fn spacing(&self, layer: Layer, options: &DetailOptions) -> Option<Located> {
        if self.all.len() < 2 {
            return None;
        }
        let (_, gap) = self.shortest(self.edges(), options.reach(), |a, b| a != b)?;
        Some(distance(&gap, layer))
    }
}

/// How much of the board is covered in each of the square windows that lie side by side over it.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct WindowCoverage {
    /// The side of a window, millimetres. It is a multiple of the one asked for where that needs too many windows.
    pub window_mm: f64,
    /// The lower left corner of the first window, which is that of the box around the board.
    pub origin: Point,
    /// How many windows are in a row.
    pub columns: usize,
    /// The covered share of the board in each window, percent, in rows from the bottom left. `None` where there is no
    /// board.
    pub percent: Vec<Option<f64>>,
    /// The mean of the windows that are at least half board, or of all with board where none is. The two extremes are
    /// taken from the same windows, so that a sliver of board does not count as much as a full window.
    pub mean_percent: Option<f64>,
    /// The window with the least cover, percent. The places are its lower left and its upper right corner.
    pub lowest_percent: Option<Located>,
    /// The window with the most cover, percent.
    pub highest_percent: Option<Located>,
}

/// The board in the windows of one size.
pub(super) struct Windows {
    grid: Grid,
    board: Vec<f64>,
}

impl Windows {
    /// The windows of every size that `options` ask for, over the whole board. `board` is its part that has the layer.
    pub fn over(whole: &Region, board: &Region, options: &DetailOptions) -> Vec<Self> {
        let sizes = options.windows_mm.iter().copied();
        let is_usable = |s: &f64| s.is_finite() && *s > 0.0 && !board.is_empty();
        let grids = sizes
            .filter(is_usable)
            .map(|size| Grid::over(whole.bounds(), size, MAX_WINDOWS));
        grids
            .map(|grid| Self {
                board: grid.areas(board),
                grid,
            })
            .collect()
    }

    /// The part of the board that `region` covers in each window. It does not leave the board.
    pub fn coverage(&self, region: &Region, layer: Layer) -> WindowCoverage {
        let grid = self.grid;
        let whole = grid.cell * grid.cell;
        let covered = grid.areas(region);
        // Rounding leaves a hair in windows without board.
        let percent: Vec<Option<f64>> = covered
            .iter()
            .zip(&self.board)
            .map(|(c, b)| figures::percent(*c, *b).filter(|_| *b > whole * 1e-6))
            .map(|p| p.map(|p| p.min(100.0)))
            .collect();
        let with = |least: f64| {
            let shares = percent.iter().zip(&self.board).enumerate();
            let enough = shares.filter(move |(_, (_, b))| **b >= whole * least);
            enough
                .filter_map(|(i, (p, _))| Some((i, (*p)?)))
                .collect::<Vec<_>>()
        };
        let mut counted = with(0.5 - 1e-9);
        if counted.is_empty() {
            counted = with(0.0);
        }
        let place = |&(i, value): &(usize, f64)| {
            let [x, y] = grid.center(i);
            let half = grid.cell / 2.0;
            located(value, layer, [x - half, y - half], [x + half, y + half])
        };
        let lowest = counted.iter().min_by(|a, b| a.1.total_cmp(&b.1));
        let highest = counted.iter().rev().max_by(|a, b| a.1.total_cmp(&b.1));
        WindowCoverage {
            window_mm: grid.cell,
            origin: point(grid.origin),
            columns: grid.columns,
            mean_percent: Distribution::of(counted.iter().map(|c| c.1)).map(|d| d.mean),
            lowest_percent: lowest.map(place),
            highest_percent: highest.map(place),
            percent,
        }
    }
}

impl Measurements<'_> {
    /// Whether the lands of a side are known, even if there are none. A board with objects has its lands among them.
    /// Copper that is only drawn does not say which part of it is a land, whatever is known of the other side.
    pub(super) fn knows_lands(&self, side: Side) -> bool {
        let board = self.source;
        let has_objects = !(board.pads.is_empty()
            && board.vias.is_empty()
            && board.tracks.is_empty()
            && board.zones.is_empty());
        let copper = Layer::outer_copper(side);
        let mut graphics = board.graphics.iter();
        has_objects
            || !self.lands(copper).is_empty()
            || !graphics.any(|g| g.layer == copper && g.keepout.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Contour;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Region {
        let corners = [Point::from_mm(x, y), Point::from_mm(x + w, y + h)];
        Region::contour(&Contour::rect(corners[0], corners[1]), 100.0).merged()
    }

    /// PV-STAT-17.1: areas are found by their boxes, also beside one that is much wider.
    #[test]
    fn pieces_are_found_by_place() {
        let pieces = Pieces::new(vec![
            rect(0.0, 0.0, 50.0, 1.0),
            rect(10.0, 5.0, 1.0, 1.0),
            rect(30.0, 5.0, 1.0, 1.0),
        ]);
        let near = |b| {
            let mut found: Vec<usize> = pieces.near(b).map(|(i, _)| i).collect();
            found.sort_unstable();
            found
        };
        assert_eq!(near([29.0, 0.5, 32.0, 9.0]), [0, 2]);
        assert_eq!(near([9.0, 4.0, 10.5, 5.5]), [1]);
        assert_eq!(near([60.0, 0.0, 61.0, 9.0]).len(), 0);
    }

    /// PV-STAT-18.6: the place named for an area lies in it.
    #[test]
    fn a_place_in_an_area_is_inside() {
        let ring = rect(0.0, 0.0, 5.0, 5.0).less(&rect(1.0, 1.0, 3.0, 3.0));
        assert!(ring.contains(place_in(&ring).unwrap()));
        assert_eq!(place_in(&Region::default()), None);
    }
}
