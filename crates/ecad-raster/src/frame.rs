//! The locked pixel grid that every image of a request shares.

use ecad_draw::{Bounds, Pt};
use ecad_model::Board;

use crate::{Error, Result};

/// A window of the board, in millimetres with Y up, mapped onto a pixel grid with Y down.
///
/// Pixel `(i, j)` covers board points `to_mm([i, j])` to `to_mm([i + 1, j + 1])`; its
/// centre is [`Frame::pixel_center`]. One pixel is `1 / px_per_mm` millimetres wide and
/// high. A mirrored frame flips left and right, as when looking at the board from below.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase"))]
pub struct Frame {
    /// Lower-left corner of the window, board millimetres.
    pub min: Pt,
    /// Upper-right corner of the window, board millimetres. Exactly
    /// `min + [width, height] / px_per_mm`.
    pub max: Pt,
    /// Pixels per millimetre, the same along both axes.
    pub px_per_mm: f32,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Left and right are swapped: board X grows to the left.
    pub mirrored: bool,
}

/// How to choose a [`Frame`]; agents send this.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase", default))]
pub struct FrameSpec {
    /// Board window `[x, y, width, height]` in millimetres (x, y = lower-left corner). `None`
    /// frames the whole board plus `margin_mm`.
    pub window: Option<[f32; 4]>,
    /// Margin around the board when no window is given, millimetres.
    pub margin_mm: f32,
    /// Largest image width in pixels.
    pub max_width: u32,
    /// Largest image height in pixels.
    pub max_height: u32,
    /// Fixed scale. `None` picks the largest scale that fits `max_width` × `max_height`;
    /// with a scale the window is kept and must still fit.
    pub px_per_mm: Option<f32>,
    /// Look from below with left and right swapped, as the viewer's bottom view does. Off
    /// by default so that top and bottom images overlay pixel for pixel.
    pub mirrored: bool,
}

impl Default for FrameSpec {
    fn default() -> Self {
        Self {
            window: None,
            margin_mm: 2.0,
            max_width: 1568,
            max_height: 1568,
            px_per_mm: None,
            mirrored: false,
        }
    }
}

/// Largest width or height of a frame, pixels.
pub const MAX_SIDE: u32 = 16_384;

impl Frame {
    /// The largest scale at which `area` fits in `max_width` × `max_height` pixels. The
    /// window grows right and down by less than a pixel so that it spans whole pixels.
    ///
    /// # Errors
    ///
    /// Fails on an empty area.
    pub fn fit(area: Bounds, max_width: u32, max_height: u32) -> Result<Frame> {
        let [w, h] = area.size();
        if area.is_empty() || w <= 0.0 || h <= 0.0 {
            return Err(Error::new("empty_window", "The window has no area"));
        }
        let (mw, mh) = (max_width.clamp(1, MAX_SIDE), max_height.clamp(1, MAX_SIDE));
        let s = (mw as f32 / w).min(mh as f32 / h);
        Self::with_scale(area, s)
    }

    /// `area` at `px_per_mm`. The window grows right and down by less than a pixel so that
    /// it spans whole pixels.
    ///
    /// # Errors
    ///
    /// Fails on an empty area, a scale that is not positive, or an image over 16 384
    /// pixels.
    pub fn with_scale(area: Bounds, px_per_mm: f32) -> Result<Frame> {
        let [w, h] = area.size();
        if area.is_empty() || w <= 0.0 || h <= 0.0 {
            return Err(Error::new("empty_window", "The window has no area"));
        }
        if !(px_per_mm.is_finite() && px_per_mm > 0.0) {
            return Err(Error::new("invalid_scale", "pxPerMm must be positive"));
        }
        // A hair of slack so a window that fits exactly does not round up a pixel.
        let width = ((w * px_per_mm) - 1e-3).ceil().max(1.0);
        let height = ((h * px_per_mm) - 1e-3).ceil().max(1.0);
        if width > MAX_SIDE as f32 || height > MAX_SIDE as f32 {
            return Err(Error::new(
                "image_too_large",
                format!(
                    "{width}×{height} px is larger than {MAX_SIDE} px; lower pxPerMm or shrink the window"
                ),
            ));
        }
        Ok(Frame {
            // The slack goes right and below; the top-left corner stays where asked.
            min: [area.min[0], area.max[1] - height / px_per_mm],
            max: [area.min[0] + width / px_per_mm, area.max[1]],
            px_per_mm,
            width: width as u32,
            height: height as u32,
            mirrored: false,
        })
    }

    /// The frame `spec` asks for on `board`.
    ///
    /// # Errors
    ///
    /// Fails on an empty window, a bad scale, or a fixed scale whose image is larger than
    /// `max_width` × `max_height`.
    pub fn for_board(board: &Board, spec: &FrameSpec) -> Result<Frame> {
        let area = match spec.window {
            Some([x, y, w, h]) => {
                if !(w > 0.0 && h > 0.0 && x.is_finite() && y.is_finite()) {
                    return Err(Error::new(
                        "empty_window",
                        "window is [x, y, width, height] in mm with a positive size",
                    ));
                }
                Bounds {
                    min: [x, y],
                    max: [x + w, y + h],
                }
            }
            None => board_bounds(board).expand(spec.margin_mm.max(0.0)),
        };
        let mut f = match spec.px_per_mm {
            Some(s) => {
                let f = Self::with_scale(area, s)?;
                if f.width > spec.max_width.max(1) || f.height > spec.max_height.max(1) {
                    return Err(Error::new(
                        "image_too_large",
                        format!(
                            "At {s} px/mm the window needs {}×{} px, more than maxWidth × maxHeight {}×{}",
                            f.width, f.height, spec.max_width, spec.max_height
                        ),
                    ));
                }
                f
            }
            None => Self::fit(area, spec.max_width, spec.max_height)?,
        };
        f.mirrored = spec.mirrored;
        Ok(f)
    }

    /// The board window as bounds.
    pub fn bounds(&self) -> Bounds {
        Bounds {
            min: self.min,
            max: self.max,
        }
    }

    /// Whether `area` lies in the frame, give or take half a pixel.
    pub(crate) fn shows(&self, area: &Bounds) -> bool {
        let b = self.bounds().expand(self.mm_per_px() / 2.0);
        b.contains(area.min) && b.contains(area.max)
    }

    /// Size of one pixel, millimetres.
    pub fn mm_per_px(&self) -> f32 {
        1.0 / self.px_per_mm
    }

    /// Pixel position (fractional, Y down) of board point `p`.
    pub fn to_px(&self, p: Pt) -> [f32; 2] {
        let x = if self.mirrored {
            self.max[0] - p[0]
        } else {
            p[0] - self.min[0]
        };
        [x * self.px_per_mm, (self.max[1] - p[1]) * self.px_per_mm]
    }

    /// Board point of pixel position `px` (fractional, Y down).
    pub fn to_mm(&self, px: [f32; 2]) -> Pt {
        let dx = px[0] / self.px_per_mm;
        let x = if self.mirrored {
            self.max[0] - dx
        } else {
            self.min[0] + dx
        };
        [x, self.max[1] - px[1] / self.px_per_mm]
    }

    /// Board point at the centre of pixel `(i, j)`.
    pub fn pixel_center(&self, i: u32, j: u32) -> Pt {
        self.to_mm([i as f32 + 0.5, j as f32 + 0.5])
    }

    /// The pixel holding board point `p`, if inside the image.
    pub fn pixel_of(&self, p: Pt) -> Option<(u32, u32)> {
        let [x, y] = self.to_px(p);
        (x >= 0.0 && y >= 0.0 && x < self.width as f32 && y < self.height as f32)
            .then_some((x as u32, y as u32))
    }

    /// The same grid from pixel `(i0, j0)`, `width` × `height` pixels: its pixel `(u, v)`
    /// is this frame's pixel `(i0 + u, j0 + v)`. It may reach past this frame.
    #[must_use]
    pub fn sub(&self, i0: i64, j0: i64, width: u32, height: u32) -> Frame {
        let s = self.px_per_mm;
        let top = self.max[1] - j0 as f32 / s;
        let (x0, x1) = if self.mirrored {
            let right = self.max[0] - i0 as f32 / s;
            (right - width as f32 / s, right)
        } else {
            let left = self.min[0] + i0 as f32 / s;
            (left, left + width as f32 / s)
        };
        Frame {
            min: [x0, top - height as f32 / s],
            max: [x1, top],
            px_per_mm: s,
            width,
            height,
            mirrored: self.mirrored,
        }
    }

    /// Whether the frame can be drawn on: 1 to 16 384 pixels each way and a positive,
    /// finite scale. Every frame made by this crate is valid; one written or deserialised by
    /// a caller may not be, and masks and net maps on it have no pixels.
    pub fn is_valid(&self) -> bool {
        let side = 1..=MAX_SIDE;
        side.contains(&self.width)
            && side.contains(&self.height)
            && self.px_per_mm.is_finite()
            && self.px_per_mm > 0.0
    }

    /// Number of pixels.
    pub fn len(&self) -> usize {
        self.width as usize * self.height as usize
    }

    /// Whether the frame has no pixels (never, for a frame made by this crate).
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Area of one pixel, square millimetres.
    pub fn pixel_area(&self) -> f32 {
        self.mm_per_px() * self.mm_per_px()
    }
}

/// The board's extent: its outline, else everything on it.
pub(crate) fn board_bounds(board: &Board) -> Bounds {
    let bb = board.bbox();
    let mut b = Bounds::EMPTY;
    if !bb.is_empty() {
        b.include(ecad_draw::pt(bb.min));
        b.include(ecad_draw::pt(bb.max));
    }
    if b.is_empty() {
        b = Bounds {
            min: [0.0, 0.0],
            max: [10.0, 10.0],
        };
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_aspect_and_round_trips() {
        let area = Bounds {
            min: [10.0, 20.0],
            max: [60.0, 45.0],
        };
        let f = Frame::fit(area, 1000, 1000).unwrap();
        assert_eq!((f.width, f.height), (1000, 500));
        assert!((f.px_per_mm - 20.0).abs() < 1e-4);
        let p = [33.3, 31.1];
        let q = f.to_mm(f.to_px(p));
        assert!((p[0] - q[0]).abs() < 1e-3 && (p[1] - q[1]).abs() < 1e-3);
        // Y down: the top edge is row 0.
        assert!(f.to_px([10.0, 45.0])[1].abs() < 1e-3);
        assert_eq!(f.pixel_of([10.01, 44.99]), Some((0, 0)));
    }

    #[test]
    fn mirrored_swaps_left_and_right() {
        let area = Bounds {
            min: [0.0, 0.0],
            max: [10.0, 10.0],
        };
        let mut f = Frame::fit(area, 100, 100).unwrap();
        f.mirrored = true;
        assert!(f.to_px([10.0, 5.0])[0].abs() < 1e-4);
        let q = f.to_mm(f.to_px([2.5, 7.0]));
        assert!((q[0] - 2.5).abs() < 1e-4);
    }

    #[test]
    fn fixed_scale_must_fit() {
        let b = Board::default();
        let spec = FrameSpec {
            window: Some([0.0, 0.0, 100.0, 10.0]),
            px_per_mm: Some(20.0),
            max_width: 1000,
            ..FrameSpec::default()
        };
        assert_eq!(
            Frame::for_board(&b, &spec).unwrap_err().code,
            "image_too_large"
        );
    }
}
