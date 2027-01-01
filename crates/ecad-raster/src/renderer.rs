//! A board flattened once for many pictures and checks.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use ecad_draw::DrawLayer;
use ecad_draw::board::BoardOptions;
use ecad_model::{Board, Layer, Side};

use crate::capture::{CaptureRequest, Captured, ImageSpec, capture_in, mask_in, styled_in};
use crate::checks::{CheckColors, Outcome, Request, run};
use crate::frame::invalid_frame;
use crate::picture::{board_shapes, render_fitted};
use crate::raster::{BoardDrawing, board_mask_in, drawing, layer_mask_in, net_map_in};
use crate::{
    Frame, FrameSpec, Image, ItemKind, Limits, Mask, NetMap, PictureSpec, Result, capture,
};

/// The shapes of one board, kept between calls: flattening a board with large pours costs more
/// than painting a small window of it. It holds nothing at first and what the calls needed
/// afterwards; clones share it. Keep one for each saved state of a board. It serves the
/// [options](BoardRenderer::with_options) it was first used with.
#[derive(Debug, Clone, Default)]
pub struct FlatBoard(Arc<Sides>);

#[derive(Debug, Default)]
struct Sides {
    /// What the shapes were made with. Their side means nothing.
    options: OnceLock<BoardOptions>,
    top: OnceLock<BoardDrawing>,
    bottom: OnceLock<BoardDrawing>,
}

/// Makes any number of pictures and checks of one board, which is flattened when the first of
/// them needs it. The free functions of this crate do the same for one call.
#[derive(Debug, Clone)]
pub struct BoardRenderer<'a> {
    pub(crate) board: &'a Board,
    pub(crate) limits: Limits,
    pub(crate) colors: CheckColors,
    options: BoardOptions,
    flat: FlatBoard,
    /// In the place of `flat` when that has shapes made with other options.
    own: FlatBoard,
}

impl<'a> BoardRenderer<'a> {
    /// A renderer of `board`.
    pub fn new(board: &'a Board) -> Self {
        Self::with_shapes(board, FlatBoard::default())
    }

    /// A renderer that takes the shapes of `board` from `flat` and leaves there what it had to
    /// make. `flat` must not have been used with another board or another state of this one.
    pub fn with_shapes(board: &'a Board, flat: FlatBoard) -> Self {
        Self {
            board,
            limits: Limits::default(),
            colors: CheckColors::default(),
            options: BoardOptions::default(),
            flat,
            own: FlatBoard::default(),
        }
    }

    /// With other limits on what one request and one frame may use.
    #[must_use]
    pub fn with_limits(self, limits: Limits) -> Self {
        Self { limits, ..self }
    }

    /// With other colours for the pictures of the checks.
    #[must_use]
    pub fn with_colors(self, colors: CheckColors) -> Self {
        Self { colors, ..self }
    }

    /// With other colours of the board, and labels on its pads or missing connections, in the captures and
    /// in [`Self::view`]. The side comes from each request, and only [`Self::view`] has the margin. Masks
    /// and the measures of the checks do not depend on any of it.
    ///
    /// A [`FlatBoard`] that has shapes made with other options is neither used nor changed.
    #[must_use]
    pub fn with_options(self, options: BoardOptions) -> Self {
        let side = BoardOptions::default().side;
        Self {
            options: BoardOptions { side, ..options },
            own: FlatBoard::default(),
            ..self
        }
    }

    fn sides(&self) -> &Sides {
        let shared = &self.flat.0;
        if *shared.options.get_or_init(|| self.options.clone()) == self.options {
            shared
        } else {
            &self.own.0
        }
    }

    fn options_from(&self, side: Side) -> BoardOptions {
        BoardOptions {
            side,
            ..self.options.clone()
        }
    }

    /// The frame of a request, within the limits.
    pub(crate) fn frame(&self, spec: &FrameSpec) -> Result<Frame> {
        Frame::for_board_within(self.board, spec, &self.limits).map_err(|e| e.within("frame."))
    }

    /// The board seen from `side`.
    pub(crate) fn drawing(&self, side: Side) -> &BoardDrawing {
        let sides = self.sides();
        let (this, other) = match side {
            Side::Top => (&sides.top, &sides.bottom),
            Side::Bottom => (&sides.bottom, &sides.top),
        };
        this.get_or_init(|| match other.get() {
            Some(d) => BoardDrawing {
                drawing: (d.drawing.clone()).seen_from(self.board, &self.options_from(side)),
                spans: d.spans.clone(),
            },
            None => drawing(self.board, &self.options_from(side)),
        })
    }

    /// The board for work on single layers, which look the same from both sides.
    pub(crate) fn layers(&self) -> &BoardDrawing {
        let sides = self.sides();
        sides
            .top
            .get()
            .or_else(|| sides.bottom.get())
            .unwrap_or_else(|| self.drawing(Side::Top))
    }

    /// [`capture`].
    ///
    /// # Errors
    ///
    /// As [`capture`].
    pub fn capture(&self, request: &CaptureRequest) -> Result<Captured> {
        capture_in(self, request)
    }

    /// [`render_styled`](crate::render_styled).
    ///
    /// # Errors
    ///
    /// As [`render_styled`](crate::render_styled).
    pub fn styled(&self, frame: &Frame, spec: &ImageSpec) -> Result<Image> {
        capture::check_nets(self.board, "nets", &spec.nets)?;
        if !frame.fits(&self.limits) {
            return Err(invalid_frame());
        }
        styled_in(self.drawing(spec.side), frame, spec)
    }

    /// [`render_mask`](crate::render_mask).
    pub fn mask(&self, frame: &Frame, spec: &ImageSpec) -> Mask {
        if !frame.fits(&self.limits) {
            return Mask::empty();
        }
        mask_in(self.board, self.layers(), frame, spec)
    }

    /// [`layer_mask`](crate::layer_mask).
    pub fn layer_mask(
        &self,
        frame: &Frame,
        layer: Layer,
        nets: Option<&BTreeSet<usize>>,
        kinds: Option<&[ItemKind]>,
    ) -> Mask {
        if !frame.fits(&self.limits) {
            return Mask::empty();
        }
        layer_mask_in(self.layers(), frame, layer, nets, kinds)
    }

    /// [`net_map`](crate::net_map).
    pub fn net_map(&self, frame: &Frame, layer: Layer, kinds: Option<&[ItemKind]>) -> NetMap {
        if !frame.fits(&self.limits) {
            return NetMap::empty();
        }
        net_map_in(self.layers(), frame, layer, kinds)
    }

    /// [`board_mask`](crate::board_mask).
    pub fn board_mask(&self, frame: &Frame) -> Mask {
        if !frame.fits(&self.limits) {
            return Mask::empty();
        }
        board_mask_in(self.board, frame)
    }

    /// [`render_board`](crate::render_board).
    ///
    /// # Errors
    ///
    /// As [`render_board`](crate::render_board).
    pub fn view(
        &self,
        side: Side,
        layers: Option<&[Layer]>,
        spec: &PictureSpec<'_>,
    ) -> Result<Image> {
        let shown = |l: &DrawLayer| l.is_chosen(layers, true);
        if spec.mono_font.is_some() {
            // The shapes at hand have their text in the font of the process.
            let d = board_shapes(self.board, &self.options_from(side), spec);
            return render_fitted(&d, &shown, spec, &self.limits);
        }
        render_fitted(&self.drawing(side).drawing, &shown, spec, &self.limits)
    }

    /// Runs one of the [checks](crate::checks).
    ///
    /// # Errors
    ///
    /// As the function of that check.
    pub fn check(&self, request: &Request) -> Result<Outcome> {
        run(self, request)
    }
}
