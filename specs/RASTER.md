# Captures and pixel checks

`ecad-raster` draws boards and schematic sheets to pixels on the CPU, without a window or GPU, and
measures on board images. The display list is that of [DRAWING.md](DRAWING.md).

Sources: `crates/ecad-raster/src/`. Tests: the test modules in those files.

## PV-RAST-1 Frame

- **1.1** All images of one request share one `Frame`: the same window, scale and pixel grid. They
  can be compared pixel by pixel.
- **1.2** `FrameSpec::window` is `[x, y, width, height]` in millimetres, board coordinates. `None` is the
  whole board with a margin of 2 mm.
- **1.3** The image is at most 1568 × 1568 pixels by default. `px_per_mm` sets the scale instead.
  No side may exceed 16 384 pixels.
- **1.4** The bottom side is not mirrored unless `mirrored` is set. Pixels of both sides then lie over
  each other.
- **1.5** `Frame::to_px`, `to_mm`, `pixel_center` and `pixel_of` convert. Pixel rows run from the top.

## PV-RAST-2 Images

- **2.1** `capture(board, &CaptureRequest)` returns 1 to 6 images.
- **2.2** `Look::Styled` draws in the viewer's colours, `Look::Mask` flat white where there is copper or
  artwork and black elsewhere.
- **2.3** `layers` chooses the layers, `None` for the default ones; `side` the side in front;
  `kinds` only some of tracks, pads, vias, zones and other items; `hide_holes` leaves the holes out.
- **2.4** `nets` highlights nets. `others` says what happens to the rest: `Dim` (default, 35 % of its
  colour), `Hide` or `Show`.
- **2.5** `Image` holds RGBA bytes, top row first. `to_png` writes a PNG.
- **2.6** Outline text uses the bundled Liberation fonts. This crate always includes them.
- **2.7** `layer_mask`, `net_map` and `board_mask` give masks and a net per pixel for checks of your own.
  Combining masks of different size panics.

## PV-RAST-3 Checks

Each check returns numbers, positions in millimetres and, unless `no_images` is set, a picture.
Lists stop at `limit` entries, 50 when it is 0.

| Check | What it finds |
| --- | --- |
| `return_path` | How far the reference plane reaches on both sides of a trace, where it is split, void or missing, and the nearest return via at each layer change |
| `crosstalk` | Where nets on neighbouring layers overlap |
| `edge` | Copper near the board edge, with a distance picture |
| `courtyards` | Tracks and vias under parts they do not belong to |
| `keepouts` | Copper inside a keep-out that forbids it |
| `compare` | What two masks share and how they differ |

- **3.1** Accuracy is that of the pixel grid. A check answers "where should one look", not "does the
  board pass its rules".
- **3.2** `return_path` looks for plane copper on the nearest copper layer, or on both when their distances
  are within 10 %. It searches 5 times the widest trace and at least 1 mm, unless `search_mm` says
  otherwise. A route runs between ends, branch points, and pads and vias of its net; tracks join
  where their ends are within 5 µm. In a margin of a side or of a net, a measured plane edge counts
  before a lower bound (`capped`, `left_capped`, `right_capped`). The net KiCad gives an unconnected
  pin (`unconnected-(…)`) is never ground or a power plane. A net is not its own
  reference unless `reference_nets` names it: without its own pour, ground or the other pours are.
  Plated vias and pads of the reference nets are part of the plane; every other bore cuts it. The kind
  of a gap is that on the whole board, also in a window that does not show it all. The work follows the number of tracks,
  not nets times tracks.
- **3.3** `crosstalk` compares tracks only, by default. Its search radius is at most 32 pixels.
- **3.4** `edge` needs a board outline that encloses an area. A distance is a lower bound (`capped`)
  only where the board goes on past the frame. Its picture ends at 1 mm by default.
- **3.5** `courtyards` skips parts without a courtyard and counts them. A part's own nets do not
  count. An outline of any size is checked, one larger than 8192 pixels on a coarser picture. A layer
  named twice counts once.
- **3.6** `keepouts` checks tracks, vias, pads and pours. The restriction on footprints is not checked.
- **3.7** Distance pictures run from red (close) to blue (far); `HEAT_LEGEND` has the colours.

## PV-RAST-4 Errors

`Error` has a `code` and a message: `no_images`, `too_many_images`, `unknown_net`, `no_nets`,
`invalid_frame`, `empty_window`, `invalid_scale`, `image_too_large`, `no_outline`,
`distance_too_large`, `render_failed`.

## PV-RAST-5 Features

- **5.1** `serde` (off) reads requests and writes reports as JSON in camelCase. Pixels are left out.

## PV-RAST-6 Whole drawings

- **6.1** `render_sheet(sheet, path, theme, &PictureSpec)` draws one schematic sheet and
  `render_board(board, side, layers, &PictureSpec)` one board view with a margin of 2 mm and its
  holes, the bottom mirrored. `render_drawing` does the same for any display list and a choice of
  layers. The picture is what `ecad-svg` writes for the same drawing ([SVG.md](SVG.md)), painted
  without an SVG document.
- **6.2** `PictureSpec::max_px` is the length of the longer side, 1568 pixels by default. The other
  side follows from the drawing's frame.
- **6.3** Outline text is filled ink in the bundled faces. Monospace text has no bundled face:
  `PictureSpec::mono_font` takes a static TrueType font for it (PV-FONT-2.9); without one it is set in
  the sans face.
- **6.4** `layers` of `render_board` chooses the layers; `None` draws copper, silkscreen and the board
  edge, as the viewer does when a board opens.

## Known gaps

- Pictures embedded in a schematic sheet are not drawn by `render_sheet`.
- Sheets have no pixel checks and no shared frame; `capture` is for boards.
