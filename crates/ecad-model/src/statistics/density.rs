//! Local copper coverage and the balance of opposing layers.

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};

use super::area::{Region, Xy, point};
use super::edges::Grid;
use super::measure::note;
use super::{DetailOptions, Distribution, Located, Measurements, percent};
use crate::Diagnostic;
use crate::geometry::{BBox, Point};
use crate::layer::{Layer, StackMaterial};

/// Values of square windows side by side over the board. The field that holds it names the unit.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct WindowMap {
    /// The lower left corner of the first window, which is that of the box around the board.
    pub origin: Point,
    /// The side of a window.
    pub window_mm: f64,
    /// Windows along X.
    pub columns: usize,
    /// Windows along Y.
    pub rows: usize,
    /// One value for each window, in rows from the bottom and each from the left. `None` for a window that does not
    /// count, because too little of it is board.
    pub values: Vec<Option<f64>>,
}

impl WindowMap {
    /// The value of a window.
    pub fn value(&self, column: usize, row: usize) -> Option<f64> {
        let index = row.checked_mul(self.columns)?.checked_add(column)?;
        let is_inside = column < self.columns;
        self.values
            .get(index)
            .copied()
            .flatten()
            .filter(|_| is_inside)
    }
}

/// The copper of one layer in windows of one size.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct WindowDensity {
    /// The side of a window.
    pub window_mm: f64,
    /// The share of the drilled board in each window that is copper, percent.
    pub coverage_percent_map: WindowMap,
    /// The spread over the windows, each of which counts once. `None` when no window counts.
    pub coverage_percent: Option<Distribution>,
    /// The window with the least copper, percent, at its centre.
    pub minimum_percent: Option<Located>,
    /// The window with the most copper, percent, at its centre.
    pub maximum_percent: Option<Located>,
    /// The difference between two windows side by side over the distance of their centres, percentage points per
    /// millimetre. `None` without two such windows.
    pub gradient_points_per_mm: Option<Distribution>,
    /// The largest of them, from centre to centre.
    pub maximum_gradient_points_per_mm: Option<Located>,
    /// The length of the boundary of the copper in each window over the drilled board in it, mm/mm².
    pub boundary_mm_per_mm2_map: WindowMap,
    /// The spread over the windows.
    pub boundary_mm_per_mm2: Option<Distribution>,
    /// The window with the least boundary, mm/mm², at its centre.
    pub minimum_boundary_mm_per_mm2: Option<Located>,
    /// The window with the most boundary, mm/mm², at its centre.
    pub maximum_boundary_mm_per_mm2: Option<Located>,
}

/// A connected part of a layer without copper.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
pub struct CopperFreeArea {
    /// Its area.
    pub area_mm2: f64,
    /// A place inside it.
    pub position: Point,
    /// The box around it.
    pub bounds: BBox,
}

/// The copper density of one layer.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct LayerDensity {
    /// The layer.
    pub layer: Layer,
    /// Its name in the source.
    pub name: String,
    /// The share of the drilled board that is copper.
    pub coverage_percent: Option<f64>,
    /// The largest connected part of the drilled board without copper. `None` where copper covers all of it.
    pub largest_copper_free: Option<CopperFreeArea>,
    /// Local values, for each size of window.
    pub windows: Vec<WindowDensity>,
}

/// The difference of two opposing layers in windows of one size.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct WindowBalance {
    /// The side of a window.
    pub window_mm: f64,
    /// Coverage of the upper layer less that of the lower one, percentage points.
    pub difference_points_map: WindowMap,
    /// The largest difference without its sign, percentage points, at the centre of its window.
    pub peak_points: Option<Located>,
    /// The root of the mean square of the differences.
    pub rms_points: Option<f64>,
}

/// Two layers that lie equally many copper layers from the top and from the bottom.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct OpposingLayers {
    /// The upper one.
    pub upper: Layer,
    /// The lower one.
    pub lower: Layer,
    /// Coverage of the upper layer less that of the lower one over the whole board, percentage points.
    pub difference_points: Option<f64>,
    /// Local differences, for each size of window.
    pub windows: Vec<WindowBalance>,
}

/// The first moment of the copper in windows of one size.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct WindowMoment {
    /// The side of a window.
    pub window_mm: f64,
    /// The moment for each unit of board area before drilling, mm². Positive with more copper towards the top.
    pub moment_mm2_map: WindowMap,
    /// The spread over the windows.
    pub moment_mm2: Option<Distribution>,
    /// The window furthest from balance, with its sign, mm², at its centre.
    pub peak_mm2: Option<Located>,
}

/// The first moment of the finished copper about the middle of the stack-up: the sum over the layers of thickness times
/// covered share times height above the middle.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[non_exhaustive]
pub struct CopperMoment {
    /// For the whole board, for each unit of its area before drilling. Positive with more copper towards the top.
    pub overall_mm2: f64,
    /// Local values, for each size of window.
    pub windows: Vec<WindowMoment>,
}

/// Local copper coverage and the balance of opposing layers.
#[derive(Debug, Clone, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
#[non_exhaustive]
pub struct DensityStatistics {
    /// The copper layers from the top.
    pub layers: Vec<LayerDensity>,
    /// The pairs of opposing layers, from the outside in. The middle one of an odd number of layers has none.
    pub opposing: Vec<OpposingLayers>,
    /// How far the copper is from balance about the middle of the stack-up. `None` when a thickness is unknown.
    pub moment: Option<CopperMoment>,
    /// What is left out or unknown, and why.
    pub notes: Vec<Diagnostic>,
}

/// Most windows of one size. The windows are made larger for more.
const MOST_WINDOWS: usize = 250_000;

/// Whether a square window with this side holds enough board to count, square millimetres and percent of the window.
pub(super) fn has_enough_board(board: f64, side: f64, least_percent: f64) -> bool {
    // Rounding must not decide over a window that is just filled enough.
    let least = side * side * least_percent.clamp(0.0, 100.0) / 100.0 * (1.0 - 1e-6);
    board > 0.0 && board >= least
}

/// Windows of one size with the board in them.
struct Windows {
    grid: Grid,
    /// The board before drilling in each window, square millimetres.
    board: Vec<f64>,
    /// Whether enough of each window is board.
    counts: Vec<bool>,
}

impl Windows {
    fn new(board: &Region, side: f64, least_percent: f64) -> Self {
        let grid = Grid::over(board.bounds(), side, MOST_WINDOWS);
        let area = grid.areas(board);
        let counts = area.iter();
        let counts = counts.map(|&a| has_enough_board(a, grid.cell, least_percent));
        Self {
            grid,
            counts: counts.collect(),
            board: area,
        }
    }

    /// The values `part / whole` of the windows that count.
    fn map(&self, part: &[f64], whole: &[f64]) -> WindowMap {
        let shares = part.iter().zip(whole).zip(&self.counts);
        self.of_values(shares.map(|((&p, &w), &counts)| (counts && w > 0.0).then(|| p / w)))
    }

    fn of_values(&self, values: impl Iterator<Item = Option<f64>>) -> WindowMap {
        WindowMap {
            origin: point(self.grid.origin),
            window_mm: self.grid.cell,
            columns: self.grid.columns,
            rows: self.grid.rows,
            values: values.collect(),
        }
    }

    fn place(&self, layer: Option<Layer>, value: f64, windows: [usize; 2]) -> Located {
        let centers = windows.map(|i| point(self.grid.center(i)));
        Located::new(value, layer, centers, Vec::new())
    }

    /// The window whose value ranks highest. The first one wins a tie.
    fn highest(
        &self,
        layer: Option<Layer>,
        map: &WindowMap,
        rank: impl Fn(f64) -> f64,
    ) -> Option<Located> {
        let known = map.values.iter().enumerate();
        let known = known.filter_map(|(i, v)| Some((i, (*v)?)));
        let best = known.reduce(|a, b| if rank(b.1) > rank(a.1) { b } else { a });
        best.map(|(i, value)| self.place(layer, value, [i, i]))
    }

    /// The gradients between windows that share a side, with both windows.
    fn gradients(&self, map: &WindowMap) -> Vec<(f64, [usize; 2])> {
        let columns = self.grid.columns;
        let value = |i: usize| map.values.get(i).copied().flatten();
        let steps = (0..map.values.len()).flat_map(|i| {
            let right = (i % columns + 1 < columns).then_some(i + 1);
            [right, Some(i + columns)]
                .into_iter()
                .flatten()
                .map(move |j| [i, j])
        });
        steps
            .filter_map(|[i, j]| Some(((value(j)? - value(i)?).abs() / self.grid.cell, [i, j])))
            .collect()
    }

    /// `copper` and `face` are the areas of the copper and of the drilled board in each window.
    fn density(&self, layer: Layer, region: &Region, [copper, face]: [&[f64]; 2]) -> WindowDensity {
        let coverage = self.map(copper, face);
        let coverage = self.of_values(
            // Rounding can take a full window a hair past the board.
            coverage
                .values
                .iter()
                .map(|v| v.map(|v| (v * 100.0).min(100.0))),
        );
        let boundary = self.map(&self.grid.lengths(region), face);
        let gradients = self.gradients(&coverage);
        let steepest = gradients
            .iter()
            .copied()
            .reduce(|a, b| if b.0 > a.0 { b } else { a });
        let layer = Some(layer);
        WindowDensity {
            window_mm: self.grid.cell,
            coverage_percent: spread(&coverage),
            minimum_percent: self.highest(layer, &coverage, |v| -v),
            maximum_percent: self.highest(layer, &coverage, |v| v),
            gradient_points_per_mm: Distribution::of(gradients.iter().map(|g| g.0)),
            maximum_gradient_points_per_mm: steepest.map(|(v, ends)| self.place(layer, v, ends)),
            boundary_mm_per_mm2: spread(&boundary),
            minimum_boundary_mm_per_mm2: self.highest(layer, &boundary, |v| -v),
            maximum_boundary_mm_per_mm2: self.highest(layer, &boundary, |v| v),
            coverage_percent_map: coverage,
            boundary_mm_per_mm2_map: boundary,
        }
    }

    fn balance(&self, upper: &WindowMap, lower: &WindowMap) -> WindowBalance {
        let pairs = upper.values.iter().zip(&lower.values);
        let map = self.of_values(pairs.map(|(a, b)| Some((*a)? - (*b)?)));
        let squares = Distribution::of(map.values.iter().flatten().map(|v| v * v));
        let mut peak = self.highest(None, &map, f64::abs);
        if let Some(peak) = &mut peak {
            peak.value = peak.value.abs();
        }
        WindowBalance {
            window_mm: self.grid.cell,
            peak_points: peak,
            rms_points: squares.map(|s| s.mean.sqrt()),
            difference_points_map: map,
        }
    }

    /// The moment in each window: the area of the copper of every layer in each, with the weight of the layer.
    fn moment<'a>(&self, layers: impl IntoIterator<Item = (&'a [f64], f64)>) -> WindowMoment {
        let mut sums = vec![0.0; self.board.len()];
        for (copper, weight) in layers {
            for (sum, area) in sums.iter_mut().zip(copper) {
                *sum += area * weight;
            }
        }
        let map = self.map(&sums, &self.board);
        WindowMoment {
            window_mm: self.grid.cell,
            moment_mm2: spread(&map),
            peak_mm2: self.highest(None, &map, f64::abs),
            moment_mm2_map: map,
        }
    }
}

fn spread(map: &WindowMap) -> Option<Distribution> {
    Distribution::of(map.values.iter().copied().flatten())
}

/// A place inside a connected area: the middle of the widest run at the height of its centre.
fn place_inside(area: &Region) -> Option<Xy> {
    let [_, low, _, high] = area.bounds();
    let y = area.centroid().map_or(f64::midpoint(low, high), |c| c[1]);
    let crossing = |[a, b]: [Xy; 2]| {
        let is_crossed = (a[1] > y) != (b[1] > y);
        is_crossed.then(|| a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]))
    };
    let mut across: Vec<f64> = area.edges().filter_map(crossing).collect();
    across.sort_by(f64::total_cmp);
    let (runs, _) = across.as_chunks::<2>();
    let runs = runs.iter();
    let runs = runs.map(|[from, to]| (to - from, [f64::midpoint(*from, *to), y]));
    runs.reduce(|a, b| if b.0 > a.0 { b } else { a })
        .map(|(_, place)| place)
}

fn largest_copper_free(face: &Region, copper: &Region) -> Option<CopperFreeArea> {
    let free = face.clone().less(copper).merged();
    let largest = free
        .pieces()
        .map(|piece| (piece.area(), piece))
        .reduce(|a, b| if b.0 > a.0 { b } else { a });
    // A sliver of rounding is no area.
    let (area, piece) = largest.filter(|(area, _)| *area > 1e-6)?;
    let [x0, y0, x1, y1] = piece.bounds();
    Some(CopperFreeArea {
        area_mm2: area,
        position: point(place_inside(&piece)?),
        bounds: BBox {
            min: point([x0, y0]),
            max: point([x1, y1]),
        },
    })
}

/// Thickness times height above the middle of the stack-up for each copper layer, mm². What is missing for it becomes a
/// note.
fn weights(
    measured: &Measurements<'_>,
    layers: &[Layer],
    notes: &mut Vec<Diagnostic>,
) -> Option<Vec<f64>> {
    let source = measured.source();
    if !source.stack_regions.is_empty() {
        notes.push(note(
            "moment-regions",
            "Parts of the board have a stack-up of their own, so the copper has no common middle and its moment is \
             unknown.",
        ));
        return None;
    }
    let entries = source.stackup.iter().enumerate();
    let (places, body): (Vec<_>, Vec<_>) = entries.filter(|(_, e)| e.material.structural()).unzip();
    let is_known = places.iter().all(|&i| measured.thickness_of(i).is_some());
    let millimetres = |t: i64| t as f64 / 1e6;
    let whole: f64 = body.iter().map(|e| millimetres(e.thickness)).sum();
    let weight = |&layer: &Layer| {
        let is_foil = |e: &&crate::layer::StackEntry| {
            e.material == StackMaterial::Copper && e.layer == Some(layer)
        };
        let at = body.iter().position(is_foil)?;
        let above: f64 = body.iter().take(at).map(|e| millimetres(e.thickness)).sum();
        let thickness = body.get(at).map(|e| millimetres(e.thickness))?;
        Some(thickness * (whole / 2.0 - above - thickness / 2.0))
    };
    let weights = layers.iter().map(weight).collect();
    let weights: Option<Vec<f64>> = if is_known { weights } else { None };
    if weights.is_none() {
        notes.push(note(
            "moment-thickness",
            "The source does not give the thickness of every layer, so the moment of the copper about the middle of the \
             stack-up is unknown.",
        ));
    }
    weights
}

/// The sizes of the windows that are usable, each once.
fn sizes(options: &DetailOptions, notes: &mut Vec<Diagnostic>) -> Vec<f64> {
    let mut sizes: Vec<f64> = Vec::new();
    let mut odd = 0;
    for &side in &options.windows_mm {
        if !side.is_finite() || side <= 0.0 {
            odd += 1;
        } else if !sizes.contains(&side) {
            sizes.push(side);
        }
    }
    if odd > 0 {
        let message = "A window without a size is left out.";
        notes.push(note("window-size", message).times(odd));
    }
    sizes
}

impl DensityStatistics {
    pub(super) fn of(measured: &Measurements<'_>, options: &DetailOptions) -> Self {
        let source = measured.source();
        let layers = measured.copper_layers();
        let mut notes: Vec<Diagnostic> = Vec::new();
        let mut windows = Vec::new();
        if let Some(board) = &measured.board {
            for side in sizes(options, &mut notes) {
                let found = Windows::new(board, side, options.window_board_percent);
                if found.grid.cell > side * 1.5 {
                    notes.push(note(
                        "window-enlarged",
                        "The windows are larger than asked, because the board has too many of that size.",
                    ));
                }
                if !found.counts.contains(&true) {
                    notes.push(note(
                        "window-board",
                        "The board fills too little of every window of one size, so that size has no values.",
                    ));
                }
                windows.push(found);
            }
        } else {
            notes.push(note(
                "no-outline",
                "The board has no closed outline, so the share of it that is copper is unknown.",
            ));
        }

        let in_windows = |area: &Region| -> Vec<Vec<f64>> {
            windows.iter().map(|w| w.grid.areas(area)).collect()
        };
        // Layers with the same holes share one drilled board.
        let mut faces: Vec<(&Region, Vec<Vec<f64>>)> = Vec::new();
        for face in layers.iter().filter_map(|&l| measured.drilled_board(l)) {
            if !faces.iter().any(|(known, _)| std::ptr::eq(*known, face)) {
                faces.push((face, in_windows(face)));
            }
        }
        let measure = |layer: Layer| {
            let copper = measured.copper_area(layer);
            let areas = copper.map(in_windows);
            let face = measured.drilled_board(layer);
            let face = face.and_then(|f| faces.iter().find(|(known, _)| std::ptr::eq(*known, f)));
            let both = face.zip(copper.zip(areas.as_ref()));
            let local = both.map(|((_, faces), (copper, areas))| {
                let areas = areas.iter().zip(faces);
                let windows = windows.iter().zip(areas);
                windows
                    .map(|(w, (own, face))| w.density(layer, copper, [own, face]))
                    .collect()
            });
            let density = LayerDensity {
                layer,
                name: source.layer_name(layer).into_owned(),
                coverage_percent: both
                    .and_then(|((face, _), (copper, _))| percent(copper.area(), face.area()))
                    .map(|p| p.min(100.0)),
                largest_copper_free: both
                    .and_then(|((face, _), (copper, _))| largest_copper_free(face, copper)),
                windows: local.unwrap_or_default(),
            };
            (density, areas)
        };
        notes.extend(layers.iter().flat_map(|&l| measured.artwork_notes(l)));
        let (found, areas): (_, Vec<Option<Vec<Vec<f64>>>>) =
            measured.on_layers(measure).into_iter().unzip();
        let mut out = Self {
            layers: found,
            ..Self::default()
        };

        let half = out.layers.len() / 2;
        let pairs = out.layers.iter().zip(out.layers.iter().rev()).take(half);
        out.opposing = pairs
            .map(|(upper, lower)| {
                let local = upper.windows.iter().zip(&lower.windows).zip(&windows);
                let overall = upper.coverage_percent.zip(lower.coverage_percent);
                OpposingLayers {
                    upper: upper.layer,
                    lower: lower.layer,
                    difference_points: overall.map(|(a, b)| a - b),
                    windows: local
                        .map(|((a, b), w)| {
                            w.balance(&a.coverage_percent_map, &b.coverage_percent_map)
                        })
                        .collect(),
                }
            })
            .collect();

        if let Some(board) = &measured.board
            && let Some(weights) = weights(measured, &layers, &mut notes)
        {
            let copper = layers.iter().zip(&weights);
            let copper = copper.filter_map(|(&l, w)| Some(measured.copper_area(l)?.area() * w));
            let sum: f64 = copper.sum();
            let local = windows.iter().enumerate().map(|(i, window)| {
                let areas = areas.iter().zip(&weights);
                window.moment(areas.filter_map(|(a, &w)| Some((a.as_ref()?.get(i)?.as_slice(), w))))
            });
            out.moment = Some(CopperMoment {
                overall_mm2: sum / board.area(),
                windows: local.collect(),
            });
        }
        out.notes = notes;
        out
    }
}
