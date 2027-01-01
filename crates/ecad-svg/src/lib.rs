//! Renders [`ecad_model`] boards and schematic sheets to standalone SVG documents.
//!
//! The SVG output is meant for previews, thumbnails and visual checks of the readers. It draws
//! the same [`ecad_draw`] display lists as the interactive viewers, so a preview shows what the
//! viewer shows: the same layers, colours, stroke font and sheet styles.
//!
//! [`render_board`] draws a board, [`render_sheet`] a schematic sheet, [`render_symbol`] a library
//! symbol and [`render_drawing`] any display list. [`SvgOptions`] write text as shapes and name what
//! each element belongs to.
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

pub use drawing::{SvgOptions, render_drawing, render_drawing_with};
pub use ecad_draw::Rgba;
pub use ecad_draw::board::{BoardColors, BoardOptions, PadLabels, RatsnestLines};
pub use ecad_draw::lettering::{Fonts, Typeface};
pub use ecad_draw::sheet::SheetTheme;

use ecad_draw::board::board_drawing_with;
use ecad_draw::sheet::{sheet_drawing_in, symbol_drawing};
use ecad_model::Board;
use ecad_model::layer::Layer;
use ecad_model::schematic::{SchSymbol, Sheet};

/// Which way the board is viewed: from above, with the top layers in front, or from below,
/// mirrored and with the bottom layers in front.
pub use ecad_model::layer::Side as View;

/// What to draw of a board, and how.
///
/// Black copper on a transparent page, for a print or a laser:
///
/// ```
/// use ecad_model::Layer;
/// use ecad_svg::{BoardColors, BoardOptions, PcbOptions, Rgba};
///
/// let (black, nothing) = (Rgba::hex(0), Rgba::hex(0).with_alpha(0));
/// let options = PcbOptions {
///     board: BoardOptions {
///         colors: BoardColors {
///             background: nothing,
///             substrate: nothing,
///             layers: [(Layer::TOP_COPPER, black)].into(),
///             ..BoardColors::kicad()
///         },
///         ..BoardOptions::default()
///     },
///     layers: Some(vec![Layer::TOP_COPPER]),
///     holes: false,
///     ..PcbOptions::default()
/// };
/// # let _ = options;
/// ```
#[derive(Debug, Clone)]
pub struct PcbOptions<'a> {
    /// Side, colours, margin, labels on pads and ratsnest.
    pub board: BoardOptions,
    /// Layers to draw. `None` draws the layers the viewer shows when a board opens: copper,
    /// silkscreen and the board edge.
    pub layers: Option<Vec<Layer>>,
    /// Draw drill holes.
    pub holes: bool,
    /// How the drawing is written.
    pub svg: SvgOptions<'a>,
}

impl Default for PcbOptions<'_> {
    fn default() -> Self {
        Self {
            board: BoardOptions::default(),
            layers: None,
            holes: true,
            svg: SvgOptions::default(),
        }
    }
}

/// Renders the board to an SVG document.
pub fn render_board(board: &Board, options: &PcbOptions<'_>) -> String {
    let shown = |l: &ecad_draw::DrawLayer| l.is_chosen(options.layers.as_deref(), options.holes);
    let drawing = board_drawing_with(board, &options.board, options.svg.fonts.mono);
    render_drawing_with(&drawing, &shown, &options.svg)
}

/// Renders one sheet to an SVG document.
pub fn render_sheet(sheet: &Sheet, theme: &SheetTheme) -> String {
    render_sheet_in(sheet, "", theme)
}

/// Renders sheet instance `path` of `sheet` to an SVG document: each symbol shows that
/// instance's unit and designator (KS20, [`ecad_draw::sheet::sheet_drawing_in`]).
pub fn render_sheet_in(sheet: &Sheet, path: &str, theme: &SheetTheme) -> String {
    render_sheet_with(sheet, path, theme, &SvgOptions::default())
}

/// [`render_sheet_in`] as `options` say. The path `""` draws the sheet as it is stored.
pub fn render_sheet_with(
    sheet: &Sheet,
    path: &str,
    theme: &SheetTheme,
    options: &SvgOptions<'_>,
) -> String {
    let drawing = sheet_drawing_in(sheet, path, theme);
    render_drawing_with(&drawing, &|l| l.visible, options)
}

/// Renders `unit` of a library symbol to an SVG document, `None` when it has no such unit
/// ([`ecad_draw::sheet::symbol_drawing`]).
pub fn render_symbol(symbol: &SchSymbol, unit: u32, theme: &SheetTheme) -> Option<String> {
    Some(render_drawing(
        &symbol_drawing(symbol, unit, theme)?,
        &|l| l.visible,
    ))
}
