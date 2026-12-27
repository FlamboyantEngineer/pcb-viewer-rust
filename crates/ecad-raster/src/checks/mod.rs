//! Pixel checks that return numbers, board locations and a picture of what they found.
//!
//! Every check takes a [`FrameSpec`](crate::FrameSpec), works on that frame's pixels and
//! returns its [`Frame`] with the report, so positions in the report map onto the image
//! (and onto any capture made with the same frame settings). Distances are millimetres,
//! measured on the pixel grid: they are good to about one pixel
//! ([`Frame::mm_per_px`]); ask for a smaller window or a larger image for finer results.
//!
//! Points of a report are in board axes, or with
//! [`FrameSpec::y_down`](crate::FrameSpec::y_down) in those of the request. [`Request`] holds any
//! of the checks, for a caller that is told by name which to run.

mod axes;
mod compare;
mod courtyard;
mod crosstalk;
mod edge;
mod request;
mod return_path;

pub use compare::{CompareReport, CompareRequest, MaskSpec, compare, compare_layers};
pub use courtyard::{
    CourtyardHit, CourtyardReport, CourtyardRequest, KeepoutHit, KeepoutReport, KeepoutRequest,
    courtyards, keepouts,
};
pub use crosstalk::{CheckedPair, CrosstalkPair, CrosstalkReport, CrosstalkRequest, crosstalk};
pub use edge::{EdgeNet, EdgeReport, EdgeRequest, edge};
pub(crate) use request::run;
pub use request::{Outcome, Report, Request};
pub use return_path::{
    Gap, GapKind, LayerPair, NearestReturn, NetSummary, ReturnPathReport, ReturnPathRequest, Route,
    SideStats, Stitch, return_path,
};

use std::collections::BTreeSet;

use ecad_draw::{Prim, Pt};
use tiny_skia::{Color, Pixmap};

use crate::raster::{paint, shape};
use crate::{Frame, Image, Mask};

/// A net by index and name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct NetRef {
    /// Index in `Board::nets`.
    pub id: usize,
    /// Net name.
    pub name: String,
}

impl NetRef {
    pub(crate) fn of(board: &ecad_model::Board, id: usize) -> NetRef {
        NetRef {
            id,
            name: crate::net_name(board, id),
        }
    }
}

/// The nets of `asked` that are not among those `looked` at, for a report.
pub(crate) fn not_checked(
    board: &ecad_model::Board,
    asked: &BTreeSet<usize>,
    looked: &BTreeSet<usize>,
) -> Vec<NetRef> {
    asked
        .difference(looked)
        .map(|&n| NetRef::of(board, n))
        .collect()
}

/// Colours used by the check pictures.
pub(crate) mod palette {
    pub const BACKGROUND: [u8; 3] = [16, 20, 24];
    pub const BOARD: [u8; 3] = [30, 38, 34];
    pub const PLANE: [u8; 3] = [78, 84, 92];
    pub const OTHER_COPPER: [u8; 3] = [46, 50, 56];
    pub const OWN_COPPER: [u8; 3] = [160, 166, 172];
    pub const UNCOVERED: [u8; 3] = [255, 0, 255];
    pub const SPLIT: [u8; 3] = [255, 255, 255];
    pub const VOID: [u8; 3] = [255, 230, 0];
    pub const STITCH: [u8; 3] = [0, 230, 255];
    pub const A: [u8; 3] = [200, 60, 60];
    pub const B: [u8; 3] = [60, 110, 220];
    pub const BOTH: [u8; 3] = [255, 255, 255];
    pub const HIT: [u8; 3] = [255, 40, 40];
    pub const OUTLINE: [u8; 3] = [240, 220, 60];
}

/// An opaque picture on a frame.
pub(crate) struct Canvas<'a> {
    pub frame: &'a Frame,
    pub pixmap: Pixmap,
}

impl<'a> Canvas<'a> {
    /// A canvas on `frame`, which must be valid ([`Frame::is_valid`]).
    pub fn new(frame: &'a Frame, background: [u8; 3]) -> Canvas<'a> {
        let mut pixmap = Pixmap::new(frame.width, frame.height).expect("frame has pixels");
        pixmap.fill(rgb(background));
        Canvas { frame, pixmap }
    }

    /// Paints the set pixels of `mask`.
    pub fn mask(&mut self, mask: &Mask, color: [u8; 3]) {
        let c = rgb(color).premultiply().to_color_u8();
        for (p, b) in self.pixmap.pixels_mut().iter_mut().zip(&mask.bits) {
            if *b {
                *p = c;
            }
        }
    }

    /// Paints pixel `i` (row-major).
    pub fn pixel(&mut self, i: usize, color: [u8; 3]) {
        self.pixmap.pixels_mut()[i] = rgb(color).premultiply().to_color_u8();
    }

    /// Draws `prim`, anti-aliased.
    pub fn prim(&mut self, prim: &Prim, color: [u8; 3]) {
        if let Some(s) = shape(prim, self.frame) {
            paint(&mut self.pixmap, &s, rgb(color), true);
        }
    }

    /// A ring of `radius_px` pixels around board point `p`.
    pub fn ring(&mut self, p: Pt, radius_px: f32, color: [u8; 3]) {
        let s = self.frame.mm_per_px();
        self.prim(
            &Prim::Circle {
                center: p,
                radius: radius_px * s,
                width: 2.0 * s,
            },
            color,
        );
    }

    /// A line `width_px` wide between board points.
    pub fn line(&mut self, a: Pt, b: Pt, width_px: f32, color: [u8; 3]) {
        self.prim(
            &Prim::Stroke {
                points: vec![a, b],
                width: width_px * self.frame.mm_per_px(),
                closed: false,
            },
            color,
        );
    }

    pub fn finish(self) -> Image {
        Image::from_pixmap(&self.pixmap)
    }
}

fn rgb(c: [u8; 3]) -> Color {
    Color::from_rgba8(c[0], c[1], c[2], 255)
}

/// Whether a net name reads as ground: `GND`, `AGND`, `GND_D`, `/Power/GND`, `VSS`,
/// `Ground`, `0V`. The net of an unconnected pin never does, whatever the pin is called.
pub(crate) fn is_ground_name(name: &str) -> bool {
    if is_unconnected_name(name) {
        return false;
    }
    let n = name.rsplit('/').next().unwrap_or(name).to_ascii_uppercase();
    n.contains("GND") || n.starts_with("VSS") || n.contains("GROUND") || n == "0V"
}

/// Whether a net name is the one KiCad gives to an unconnected pin, such as
/// `unconnected-(J1-GND-Pad3)`. No current returns through such a net.
pub(crate) fn is_unconnected_name(name: &str) -> bool {
    name.starts_with("unconnected-(")
}

/// `items` without repeats, in order.
pub(crate) fn distinct<T: Copy + PartialEq>(items: Vec<T>) -> Vec<T> {
    let mut out: Vec<T> = Vec::with_capacity(items.len());
    for i in items {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}
