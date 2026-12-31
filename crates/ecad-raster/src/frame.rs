//! The locked pixel grid that every image of a request shares.

use ecad_draw::{Bounds, Pt};
use ecad_model::Board;
use ecad_model::geometry::DesignFrame;

use crate::{Error, ErrorCode, Result};

/// A window of the board, in millimetres with Y up, mapped onto a pixel grid with Y down.
///
/// Pixel `(i, j)` covers board points `to_mm([i, j])` to `to_mm([i + 1, j + 1])`; its
/// centre is [`Frame::pixel_center`]. One pixel is `1 / px_per_mm` millimetres wide and
/// high. A mirrored frame flips left and right, as when looking at the board from below.
///
/// Its own corners and everything it converts are in board axes, also when the request has Y
/// down ([`FrameSpec::y_down`]). Points of a report are in the axes of the request:
/// [`Frame::to_axes`] converts between the two. As JSON a frame is written in the axes of the
/// request, with the size of a pixel in `mmPerPx`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(
        from = "crate::json::ReportedFrame",
        into = "crate::json::ReportedFrame"
    )
)]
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
    /// The request, and so the report, has Y growing downward.
    pub y_down: bool,
}

/// How to choose a [`Frame`]; agents send this.
///
/// As JSON, a side that is not given is at most [`DEFAULT_SIDE`] pixels, or
/// [`DEFAULT_SIDE_FIXED_SCALE`] with `pxPerMm`. An unknown field is an error.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(rename_all = "camelCase", from = "crate::json::SentFrameSpec")
)]
pub struct FrameSpec {
    /// Board window `[x, y, width, height]` in millimetres: x and y are its least coordinates,
    /// so the lower-left corner, or with `y_down` the upper-left one. `None` frames the whole
    /// board plus `margin_mm`.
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
    /// `window` and every point of a report have Y growing downward, as KiCad shows
    /// coordinates: the board's Y with the other sign. [`ecad_model::Design::frame`] says so of
    /// a design.
    pub y_down: bool,
}

/// `y` in the axes of a request, or back from them, by the model's own rule.
fn flip(y_down: bool, y: f32) -> f32 {
    DesignFrame { y_down }.flip(f64::from(y)) as f32
}

impl Default for FrameSpec {
    fn default() -> Self {
        Self {
            window: None,
            margin_mm: 2.0,
            max_width: DEFAULT_SIDE,
            max_height: DEFAULT_SIDE,
            px_per_mm: None,
            mirrored: false,
            y_down: false,
        }
    }
}

/// Largest width or height of a frame, pixels.
pub const MAX_SIDE: u32 = 16_384;

/// What one request may use, checked before anything is drawn. The default is for programs in
/// general, a 32-bit web page among them: 16 megapixels a picture, 64 megapixels a request and any
/// number of pictures. A service that answers strangers, or that pays for each picture, sets less;
/// a program that prints large boards more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "camelCase", default))]
pub struct Limits {
    /// Most pixels of one picture. A check holds several planes of this size at once.
    pub pixels: u64,
    /// Most pixels across the pictures and planes of one request together. The copper maps that a
    /// check keeps and the layer pairs it goes through count, with and without pictures.
    pub total_pixels: u64,
    /// Most pictures of one request. `None`: as many as `total_pixels` allows.
    pub images: Option<usize>,
}

impl Default for Limits {
    fn default() -> Self {
        let pixels = 4096 * 4096;
        Self {
            pixels,
            total_pixels: 4 * pixels,
            images: None,
        }
    }
}

impl Limits {
    /// Checks that `count` planes of `frame` are within the limits. Only pictures count against
    /// [`Limits::images`].
    pub(crate) fn check(&self, frame: &Frame, count: usize, pictures: bool) -> Result<()> {
        self.check_planes(frame, count, if pictures { count } else { 0 })
    }

    /// The retained maps and an optional report picture share the pixel budget.
    pub(crate) fn check_maps(&self, frame: &Frame, maps: usize, no_images: bool) -> Result<()> {
        let pictures = usize::from(!no_images);
        self.check_planes(frame, maps + pictures, pictures)
    }

    fn check_planes(&self, frame: &Frame, count: usize, pictures: usize) -> Result<()> {
        if let Some(most) = self.images.filter(|most| pictures > *most) {
            return Err(Error::new(
                ErrorCode::TooManyImages,
                format!("{pictures} pictures are more than the {most} of one request"),
            ));
        }
        if (frame.len() as u64).saturating_mul(count as u64) > self.total_pixels {
            return Err(Error::new(
                ErrorCode::ImageTooLarge,
                format!(
                    "{count} times {}×{} px is more than the {} megapixels of one request",
                    frame.width,
                    frame.height,
                    megapixels(self.total_pixels)
                ),
            ));
        }
        Ok(())
    }
}

/// `pixels` in units of 2^20, for a message.
pub(crate) fn megapixels(pixels: u64) -> f64 {
    let tenths = (pixels as f64 / f64::from(1 << 20) * 10.0).round();
    tenths / 10.0
}

/// Largest fixed scale of [`FrameSpec::px_per_mm`].
pub const MAX_PX_PER_MM: f32 = 4096.0;

/// Longest side of a frame that is fitted to its window, unless the request says otherwise.
pub const DEFAULT_SIDE: u32 = 1568;

/// Longest side of a frame with a fixed scale that arrives as JSON without a size.
pub const DEFAULT_SIDE_FIXED_SCALE: u32 = 4096;

/// The error of a frame that cannot be drawn on.
pub(crate) fn invalid_frame() -> Error {
    Error::new(
        ErrorCode::InvalidFrame,
        "The frame has invalid bounds, scale or pixel dimensions",
    )
}

impl Frame {
    /// The largest scale at which `area` fits in `max_width` × `max_height` pixels. The
    /// window grows right and down by less than a pixel so that it spans whole pixels.
    ///
    /// # Errors
    ///
    /// Fails on an empty area, or an image over the default [`Limits::pixels`].
    pub fn fit(area: Bounds, max_width: u32, max_height: u32) -> Result<Frame> {
        Self::fit_within(area, max_width, max_height, &Limits::default())
    }

    /// [`Frame::fit`] within `limits`.
    pub(crate) fn fit_within(
        area: Bounds,
        max_width: u32,
        max_height: u32,
        limits: &Limits,
    ) -> Result<Frame> {
        let [w, h] = area.size();
        if area.is_empty() || w <= 0.0 || h <= 0.0 {
            return Err(Error::new(ErrorCode::EmptyWindow, "The window has no area"));
        }
        let (mw, mh) = (max_width.clamp(1, MAX_SIDE), max_height.clamp(1, MAX_SIDE));
        let s = (mw as f32 / w).min(mh as f32 / h);
        Self::scaled_within(area, s, limits)
    }

    /// `area` at `px_per_mm`. The window grows right and down by less than a pixel so that
    /// it spans whole pixels.
    ///
    /// # Errors
    ///
    /// Fails on an empty area, a scale that is not positive, or an image over 16 384
    /// pixels a side or the default [`Limits::pixels`] in all.
    pub fn with_scale(area: Bounds, px_per_mm: f32) -> Result<Frame> {
        Self::scaled_within(area, px_per_mm, &Limits::default())
    }

    fn scaled_within(area: Bounds, px_per_mm: f32, limits: &Limits) -> Result<Frame> {
        let [w, h] = area.size();
        if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
            return Err(Error::new(
                ErrorCode::EmptyWindow,
                "The window needs a finite, positive area",
            ));
        }
        if !(px_per_mm.is_finite() && px_per_mm > 0.0) {
            return Err(Error::new(
                ErrorCode::InvalidScale,
                "The scale must be positive",
            ));
        }
        // A hair of slack so a window that fits exactly does not round up a pixel.
        let width = ((w * px_per_mm) - 1e-3).ceil().max(1.0);
        let height = ((h * px_per_mm) - 1e-3).ceil().max(1.0);
        if width > MAX_SIDE as f32 || height > MAX_SIDE as f32 {
            return Err(Error::new(
                ErrorCode::ImageTooLarge,
                format!("{width}×{height} px is larger than {MAX_SIDE} px a side"),
            ));
        }
        if u64::from(width as u32) * u64::from(height as u32) > limits.pixels {
            return Err(Error::new(
                ErrorCode::ImageTooLarge,
                format!(
                    "{width}×{height} px is more than {} megapixels",
                    megapixels(limits.pixels)
                ),
            ));
        }
        let frame = Frame {
            // The slack goes right and below; the top-left corner stays where asked.
            min: [area.min[0], area.max[1] - height / px_per_mm],
            max: [area.min[0] + width / px_per_mm, area.max[1]],
            px_per_mm,
            width: width as u32,
            height: height as u32,
            mirrored: false,
            y_down: false,
        };
        // A finite, positive scale can still overflow when converted to millimetres.
        if !frame.is_valid() {
            return Err(invalid_frame());
        }
        Ok(frame)
    }

    /// The frame `spec` asks for on `board`, within the default [`Limits`].
    ///
    /// # Errors
    ///
    /// As [`Frame::for_board_within`].
    pub fn for_board(board: &Board, spec: &FrameSpec) -> Result<Frame> {
        Self::for_board_within(board, spec, &Limits::default())
    }

    /// The frame `spec` asks for on `board`, within `limits`.
    ///
    /// # Errors
    ///
    /// Fails with `invalid_request` on a margin that is negative or not finite or a side of no
    /// pixels, on an empty window, a bad scale, a fixed scale over [`MAX_PX_PER_MM`], an image over
    /// [`Limits::pixels`], or a fixed scale whose image is larger than `max_width` × `max_height`.
    pub fn for_board_within(board: &Board, spec: &FrameSpec, limits: &Limits) -> Result<Frame> {
        if !(spec.margin_mm.is_finite() && spec.margin_mm >= 0.0) {
            return Err(Error::invalid(
                "marginMm",
                "The margin must be a length of 0 or more",
            ));
        }
        for (field, side) in [("maxWidth", spec.max_width), ("maxHeight", spec.max_height)] {
            if side == 0 {
                return Err(Error::invalid(field, "A side must have at least 1 pixel"));
            }
        }
        let area = match spec.window {
            Some([x, y, w, h]) => {
                if !(w > 0.0 && h > 0.0 && x.is_finite() && y.is_finite()) {
                    return Err(Error::new(
                        ErrorCode::EmptyWindow,
                        "A window is x, y, width and height in mm with a positive size",
                    )
                    .at("window"));
                }
                let y = if spec.y_down { flip(true, y + h) } else { y };
                Bounds {
                    min: [x, y],
                    max: [x + w, y + h],
                }
            }
            None => board_bounds(board).expand(spec.margin_mm),
        };
        let mut f = match spec.px_per_mm {
            Some(s) if s.is_finite() && s > MAX_PX_PER_MM => {
                return Err(Error::new(
                    ErrorCode::ImageTooLarge,
                    format!("{s} px/mm is finer than {MAX_PX_PER_MM}"),
                )
                .at("pxPerMm"));
            }
            Some(s) => {
                let f = Self::scaled_within(area, s, limits).map_err(|e| e.at("pxPerMm"))?;
                if f.width > spec.max_width || f.height > spec.max_height {
                    return Err(Error::new(
                        ErrorCode::ImageTooLarge,
                        format!(
                            "At {s} px/mm the window needs {}×{} px, more than the {}×{} px allowed",
                            f.width, f.height, spec.max_width, spec.max_height
                        ),
                    )
                    .at("pxPerMm"));
                }
                f
            }
            None => Self::fit_within(area, spec.max_width, spec.max_height, limits)?,
        };
        f.mirrored = spec.mirrored;
        f.y_down = spec.y_down;
        Ok(f)
    }

    /// `p` in the axes of the request when it is in board axes, and the other way round: the
    /// same point unless the frame has [`Frame::y_down`].
    pub fn to_axes(&self, p: Pt) -> Pt {
        [p[0], flip(self.y_down, p[1])]
    }

    /// [`Frame::to_axes`] of the least and greatest corner of a box.
    pub(crate) fn box_to_axes(&self, [min, max]: [Pt; 2]) -> [Pt; 2] {
        let (a, b) = (self.to_axes(min), self.to_axes(max));
        [[a[0], a[1].min(b[1])], [b[0], a[1].max(b[1])]]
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

    /// The pixels around `b`, `slack` more on every side, from `[left, top]` to before
    /// `[right, bottom]`. They may lie past the image.
    pub(crate) fn pixel_box(&self, b: &Bounds, slack: i64) -> [[i64; 2]; 2] {
        let (p, q) = (self.to_px(b.min), self.to_px(b.max));
        let least = |i: usize| (p[i].min(q[i]).floor() as i64).saturating_sub(slack);
        let most = |i: usize| (p[i].max(q[i]).ceil() as i64).saturating_add(slack);
        [[least(0), least(1)], [most(0), most(1)]]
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
            y_down: self.y_down,
        }
    }

    /// Whether the frame can be drawn on: finite bounds and positive scale, and 1 to
    /// [`MAX_SIDE`] pixels each way. Masks and net maps on an invalid frame have no pixels. How
    /// many pixels a frame may have in all is a matter of the [`Limits`]: see [`Frame::fits`].
    pub fn is_valid(&self) -> bool {
        let side = 1..=MAX_SIDE;
        side.contains(&self.width)
            && side.contains(&self.height)
            && self.px_per_mm.is_finite()
            && self.px_per_mm > 0.0
            && self.mm_per_px().is_finite()
            && self
                .bounds()
                .size()
                .iter()
                .all(|d| d.is_finite() && *d > 0.0)
    }

    /// Whether the frame can be drawn on and has at most [`Limits::pixels`]. A frame that a
    /// caller wrote or read from JSON need not.
    pub fn fits(&self, limits: &Limits) -> bool {
        self.is_valid() && u64::from(self.width) * u64::from(self.height) <= limits.pixels
    }

    /// Number of pixels, saturating on a caller-supplied frame too large for this platform.
    pub fn len(&self) -> usize {
        (self.width as usize).saturating_mul(self.height as usize)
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
    let extent = Bounds::from(board.bbox());
    if extent.is_empty() {
        return Bounds {
            min: [0.0, 0.0],
            max: [10.0, 10.0],
        };
    }
    extent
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
    fn a_frame_needs_a_finite_window_and_pixel_size() {
        let area = Bounds {
            min: [0.0, 0.0],
            max: [1.0, 1.0],
        };
        let bad = Bounds {
            max: [f32::NAN, 1.0],
            ..area
        };
        assert_eq!(
            Frame::with_scale(bad, 2.0).unwrap_err().code,
            "empty_window"
        );
        assert_eq!(Frame::fit(bad, 2, 2).unwrap_err().code, "empty_window");
        let tiny = f32::from_bits(1);
        assert_eq!(
            Frame::with_scale(area, tiny).unwrap_err().code,
            "invalid_frame"
        );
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

    /// PV-RAST-1.3: the whole picture is bounded, not only its sides, and so is the scale.
    #[test]
    fn a_frame_has_at_most_sixteen_megapixels() {
        let b = Board::default();
        let window = |size: f32, px: u32, scale| FrameSpec {
            window: Some([0.0, 0.0, size, size]),
            max_width: px,
            max_height: px,
            px_per_mm: scale,
            ..FrameSpec::default()
        };
        let code = |spec| Frame::for_board(&b, &spec).unwrap_err().code;
        assert_eq!(code(window(10.0, 16_000, None)), "image_too_large");
        assert_eq!(code(window(60.0, 6000, Some(100.0))), "image_too_large");
        assert_eq!(code(window(0.1, 1000, Some(5000.0))), "image_too_large");
        let fitted = Frame::for_board(&b, &window(0.1, 1000, None)).unwrap();
        assert_eq!(fitted.width, 1000);
        let largest = Frame::for_board(&b, &window(10.0, 4096, None)).unwrap();
        assert_eq!(largest.len() as u64, Limits::default().pixels);
        let within = |f: Frame| f.fits(&Limits::default());
        assert!(within(largest));
        assert!(within(largest.sub(0, 0, MAX_SIDE, 1024)));
        assert!(!within(largest.sub(0, 0, MAX_SIDE, 1025)));
        // A long strip may use the whole length of a side.
        let strip = FrameSpec {
            window: Some([0.0, 0.0, 160.0, 5.0]),
            max_width: 16_000,
            ..FrameSpec::default()
        };
        assert_eq!(Frame::for_board(&b, &strip).unwrap().width, 16_000);
    }
}
