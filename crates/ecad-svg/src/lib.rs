//! Renders [`ecad_model`] boards and schematic sheets to standalone SVG documents.
//!
//! The SVG output is meant for previews, thumbnails and visual checks of the readers. It draws
//! the same [`ecad_draw`] display lists as the interactive viewers, so a preview shows what the
//! viewer shows: the same layers, colours, stroke font and sheet styles.
//!
//! [`render_board`] draws a board, [`render_sheet`] a schematic sheet and [`render_drawing`] any
//! display list.
//!
//! ```
//! use ecad_model::board::Board;
//! use ecad_model::geometry::{Contour, Point};
//!
//! use ecad_svg::{PcbOptions, render_board};
//!
//! let board = Board {
//!     outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
//!     ..Board::default()
//! };
//! let svg = render_board(&board, &PcbOptions::default());
//! assert!(svg.starts_with("<svg"));
//! ```
//!
//! Specification: [SVG](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/SVG.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod drawing;

pub use drawing::render_drawing;
pub use ecad_draw::sheet::SheetTheme;

use ecad_draw::board::{BoardOptions, board_drawing};
use ecad_draw::sheet::{sheet_drawing, sheet_drawing_in};
use ecad_model::Board;
use ecad_model::geometry::Coord;
use ecad_model::layer::{Layer, Side};
use ecad_model::schematic::Sheet;

/// Which way the board is viewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    /// From above, top layers in front.
    #[default]
    Top,
    /// From below, mirrored, bottom layers in front.
    Bottom,
}

/// What to draw.
#[derive(Debug, Clone)]
pub struct PcbOptions {
    /// Viewing side.
    pub view: View,
    /// Layers to draw. `None` draws the layers the viewer shows when a board opens: copper,
    /// silkscreen and the board edge.
    pub layers: Option<Vec<Layer>>,
    /// Margin around the board, in nanometres.
    pub margin: Coord,
    /// Draw drill holes.
    pub holes: bool,
}

impl Default for PcbOptions {
    fn default() -> Self {
        Self {
            view: View::Top,
            layers: None,
            margin: 2_000_000,
            holes: true,
        }
    }
}

/// Renders the board to an SVG document.
pub fn render_board(board: &Board, options: &PcbOptions) -> String {
    let d = board_drawing(
        board,
        &BoardOptions {
            side: match options.view {
                View::Top => Side::Top,
                View::Bottom => Side::Bottom,
            },
            margin: options.margin as f32 / 1e6,
            ..BoardOptions::default()
        },
    );
    let wanted: Option<Vec<String>> = options
        .layers
        .as_ref()
        .map(|ls| ls.iter().map(|l| l.key()).collect());
    render_drawing(&d, &|l| {
        if l.key == "holes" {
            return options.holes;
        }
        match &wanted {
            Some(keys) => keys.contains(&l.key),
            None => l.visible,
        }
    })
}

/// Renders one sheet to an SVG document.
pub fn render_sheet(sheet: &Sheet, theme: &SheetTheme) -> String {
    render_drawing(&sheet_drawing(sheet, theme), &|l| l.visible)
}

/// Renders sheet instance `path` of `sheet` to an SVG document: each symbol shows that
/// instance's unit and designator (KS20, [`ecad_draw::sheet::sheet_drawing_in`]).
pub fn render_sheet_in(sheet: &Sheet, path: &str, theme: &SheetTheme) -> String {
    render_drawing(&sheet_drawing_in(sheet, path, theme), &|l| l.visible)
}
