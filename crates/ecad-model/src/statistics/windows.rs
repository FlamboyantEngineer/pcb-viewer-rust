//! The square windows side by side over the board in which local figures are taken.

use super::area::Region;
use super::edges::Grid;
use super::measure::note;
use super::{DetailOptions, Measurements};
use crate::Diagnostic;

/// Most windows of one size. The windows are made larger for more.
const MOST_WINDOWS: usize = 250_000;

/// Whether a square window with this side holds enough board to count, square millimetres and percent of the window.
pub(super) fn has_enough_board(board: f64, side: f64, least_percent: f64) -> bool {
    // Rounding must not decide over a window that is just filled enough.
    let least = side * side * least_percent.clamp(0.0, 100.0) / 100.0 * (1.0 - 1e-6);
    board > 0.0 && board >= least
}

/// Windows of one size with the board in them.
pub(super) struct Windows {
    pub grid: Grid,
    /// The board before drilling in each window, square millimetres.
    pub board: Vec<f64>,
    /// Whether enough of each window is board.
    counts: Vec<bool>,
}

impl Windows {
    /// The windows of every usable size, each size once. There are none without an outline.
    pub fn over(
        measured: &Measurements<'_>,
        options: &DetailOptions,
        notes: &mut Vec<Diagnostic>,
    ) -> Vec<Self> {
        let Some(board) = &measured.board else {
            return Vec::new();
        };
        let given = options.windows_mm.iter();
        let odd = given.fold(0, |odd, w| odd + u32::from(!is_size(*w)));
        if odd > 0 {
            let message = "A window without a size is left out.";
            notes.push(note("window-size", message).times(odd));
        }
        let mut windows = Vec::new();
        for side in sizes(options) {
            let found = Self::new(board, side, options.window_board_percent);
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
        windows
    }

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
    pub fn shares(&self, part: &[f64], whole: &[f64]) -> impl Iterator<Item = Option<f64>> {
        let shares = part.iter().zip(whole).zip(&self.counts);
        shares.map(|((&p, &w), &counts)| (counts && w > 0.0).then(|| p / w))
    }
}

fn is_size(side: f64) -> bool {
    side.is_finite() && side > 0.0
}

/// The sizes of the windows that are usable, each once.
pub(super) fn sizes(options: &DetailOptions) -> Vec<f64> {
    let mut sizes: Vec<f64> = Vec::new();
    for &side in options.windows_mm.iter().filter(|w| is_size(**w)) {
        if !sizes.contains(&side) {
            sizes.push(side);
        }
    }
    sizes
}
