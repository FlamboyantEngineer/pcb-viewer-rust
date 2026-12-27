//! Pixel captures of [`ecad_model`] boards for reports, automated review and agents.
//!
//! Every capture of one request shares a [`Frame`]: the same board window, scale and pixel
//! grid. So pixel `(x, y)` of one image covers the same spot of the board as pixel `(x, y)`
//! of any other image, and images can be compared pixel for pixel. The bottom side is not
//! mirrored unless asked, so top and bottom images overlay too.
//!
//! - [`capture`] draws styled images (the viewer's colours, chosen layers, highlighted nets
//!   with the rest dimmed or hidden) and flat layer masks, as PNG.
//! - [`Mask`] and [`NetMap`] are the raw rasters behind the masks and the checks.
//! - [`checks`] does the pixel arithmetic and returns numbers, locations in board
//!   millimetres and a picture of the problem spots: return path margins with a distance
//!   heatmap, split and void crossings and stitching vias ([`checks::return_path`]),
//!   crosstalk overlap between layers ([`checks::crosstalk`]), copper near the board edge
//!   ([`checks::edge`]), copper under courtyards and inside keep-outs
//!   ([`checks::courtyards`], [`checks::keepouts`]) and a generic mask comparison
//!   ([`checks::compare`]).
//!
//! - [`BoardRenderer`] does all of this for one board and flattens it only once. It also takes the
//!   [`Limits`] of a request and the colours of the check pictures.
//! - [`render_sheet`] and [`render_board`] draw one whole schematic sheet or board view at a
//!   chosen size, for looking at.
//!
//! - `render_svg` (feature `svg`) reads an SVG document into pixels.
//!
//! Pictures of a board's 3D models are made by `pcb_scene3d::picture`.
//!
//! Everything works on in-memory data and runs on the web too.
//!
//! ```
//! use ecad_model::board::Board;
//! use ecad_model::geometry::{Contour, Point};
//!
//! use ecad_raster::{CaptureRequest, ImageSpec, capture};
//!
//! let board = Board {
//!     outlines: vec![Contour::rect(Point::ZERO, Point::from_mm(20.0, 10.0))],
//!     ..Board::default()
//! };
//! let request = CaptureRequest {
//!     images: vec![ImageSpec::default()],
//!     ..CaptureRequest::default()
//! };
//! let captured = capture(&board, &request)?;
//! assert!(captured.images[0].to_png()?.starts_with(b"\x89PNG"));
//! # Ok::<(), ecad_raster::Error>(())
//! ```
//!
//! Specification: [captures and checks](https://github.com/FlamboyantEngineer/pcb-viewer-rust/blob/main/specs/RASTER.md).

#![cfg_attr(
    not(test),
    warn(
        clippy::print_stderr,
        clippy::print_stdout,
        clippy::unwrap_in_result,
        clippy::unwrap_used
    )
)]

mod capture;
pub mod checks;
mod color;
mod direct;
mod dist;
mod embedded;
mod error;
mod frame;
#[cfg(feature = "serde")]
mod json;
mod lettering;
mod picture;
mod png;
mod raster;
mod renderer;
mod stack;
#[cfg(feature = "svg")]
mod svg;

pub use capture::{
    CaptureRequest, Captured, ImageSpec, Look, Others, capture, render_mask, render_styled,
};
pub use color::{HEAT_LEGEND, heat_color};
pub use error::{Error, ErrorCode};
pub use frame::{
    DEFAULT_SIDE, DEFAULT_SIDE_FIXED_SCALE, Frame, FrameSpec, Limits, MAX_PX_PER_MM, MAX_SIDE,
};
pub use picture::{
    PictureSpec, render_board, render_board_with, render_drawing, render_drawing_on, render_sheet,
};
pub use raster::{Image, ItemKind, Mask, NetMap, board_mask, layer_mask, net_map};
pub use renderer::{BoardRenderer, FlatBoard};
pub use stack::{copper_stack, reference_layers};
#[cfg(feature = "svg")]
pub use svg::{render_svg, svg_fonts};

/// Result of this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// The name of net `id`, or `""`.
pub(crate) fn net_name(board: &ecad_model::Board, id: usize) -> String {
    board
        .nets
        .get(id)
        .map(|n| n.name.clone())
        .unwrap_or_default()
}
