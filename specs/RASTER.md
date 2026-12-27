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
  No side may exceed 16 384 pixels, no image 16 megapixels (`MAX_PIXELS`) and no fixed scale 4096 pixels
  per millimetre; all pictures and planes of one request together stay within 64 megapixels
  (`MAX_TOTAL_PIXELS`). More is the error `image_too_large`, before anything is drawn.
- **1.4** The bottom side is not mirrored unless `mirrored` is set. Pixels of both sides then lie over
  each other.
- **1.5** `Frame::to_px`, `to_mm`, `pixel_center` and `pixel_of` convert. Pixel rows run from the top.
- **1.6** As JSON, a largest side that is not given is 1568 pixels, or 4096 with a fixed scale.
- **1.7** With `y_down` the window of the request and every point of its report have Y growing
  downward, as KiCad shows coordinates. The fields of a `Frame` stay in board axes and
  `Frame::to_axes` converts, by the rule of the model (PV-CONV-1.9). As JSON a frame has its corners in the axes of the request, and
  `mmPerPx` and `yDown`.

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
- **2.8** `layers` or `kinds` that are there but empty are an error, `invalid_request`: leave a filter out
  to see everything.
- **2.9** A mask of `Layer::Drill` has the holes of the chosen nets and kinds. A free hole has no net and is
  of the kind for other items.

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
| `compare`, `compare_layers` | What two masks, or two selections of a board, share and how they differ |

- **3.1** Accuracy is that of the pixel grid. A check answers "where should one look", not "does the
  board pass its rules".
- **3.2** `return_path` looks for plane copper on the nearest copper layer, or on both when their distances
  are within 10 %. It searches 5 times the widest trace and at least 1 mm, unless `search_mm` says
  otherwise. A route runs between ends, branch points, and pads and vias of its net; tracks join
  where their ends are within 5 µm. In a margin of a side or of a net, a measured plane edge counts
  before a lower bound (`capped`, `left_capped`, `right_capped`). The net KiCad gives an unconnected
  pin (`unconnected-(…)`) is never ground or a power plane. A layer is poured with the nets of its zones
  and of its filled polygons that belong to no part. A net is not its own
  reference unless `reference_nets` names it: without its own pour, ground or the other pours are.
  Plated vias and pads of the reference nets are part of the plane; every other bore cuts it. The kind
  of a gap is that on the whole board, also in a window that does not show it all. The work follows the number of tracks,
  not nets times tracks.
- **3.3** `crosstalk` compares by default tracks and, for files that have none, lines of copper with a net.
  Filled areas and the lines around them stay out. Its search radius is at most 32 pixels.
- **3.4** `edge` needs a board outline that encloses an area. A distance is a lower bound (`capped`)
  only where the board goes on past the frame. Its picture ends at 1 mm by default.
- **3.5** `courtyards` skips parts without a courtyard and counts them. A part's own nets do not
  count. An outline of any size is checked, one larger than 8192 pixels on a coarser picture. A layer
  named twice counts once. The artwork of the board is read once for all parts.
- **3.6** `keepouts` checks tracks, vias, pads and pours. The restriction on footprints is not checked.
- **3.7** Distance pictures run from red (close) to blue (far); `HEAT_LEGEND` has the colours.
- **3.8** `compare_layers` takes a `CompareRequest`: for each side layers (every copper layer by default),
  nets and kinds. Its report has the frame.
- **3.9** Each check refuses a value it cannot use with `invalid_request` and the name of the field: a
  length that is negative, zero where that means nothing, or not finite, and an empty list. An
  unknown net is `unknown_net`, also with the field's name.
- **3.10** `checks::Request` is any of the checks. Running it gives an `Outcome`: the `Report`, its
  pictures, and a `legend` that says in one line what their colours mean.
- **3.11** Points of a report are in the axes of the request (1.7), boxes with their least corner first.

- **3.12** `not_checked` of `return_path` and `crosstalk` names the nets that were asked for and of which
  nothing was looked at: no copper of the kind that the check follows, on its layers, in its frame.
  `return_path` follows tracks alone, so on a Gerber file it names every net. `crosstalk` without a choice of
  nets names those with other copper than pads and vias on its layers, such as a plane. An empty
  result is a good one only for the other nets.

## PV-RAST-4 Errors

`Error` has a `code` and a message: `no_images`, `too_many_images`, `unknown_net`, `no_nets`,
`invalid_frame`, `empty_window`, `invalid_scale`, `image_too_large`, `no_outline`,
`distance_too_large`, `render_failed`, `invalid_request`, `invalid_svg`.

## PV-RAST-5 Features

- **5.1** `serde` (off) reads requests and writes reports as JSON in camelCase. Pixels are left out.
- **5.2** Layers are written as `Layer::key`, such as `top_copper`; the saved form of a layer is read too.
  A field that the request does not have is an error that names it. `checks::Request` and `Report`
  have the check's name in `operation`: `returnPath`, `crosstalk`, `edge`, `courtyards`, `keepouts`,
  `compare`.
- **5.3** `images` (off) draws embedded pictures (6.6), `svg` (off) adds `render_svg` (7.1).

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
  the font of the process (PV-FONT-2.10), which captures use as well, or else in the sans face.
- **6.4** `layers` of `render_board` chooses the layers; `None` draws copper, silkscreen and the board
  edge, as the viewer does when a board opens.
- **6.5** `render_board_with` takes the `BoardOptions` of the drawing, so that pads can show their number
  and net (PV-DRAW-7).
- **6.6** Pictures embedded in a sheet (PNG, JPEG, BMP) are drawn in place, rotated and at their opacity,
  with the feature `images`. Without it, or when one cannot be read, a crossed frame with its
  type stands there.

## PV-RAST-7 Other sources

- **7.1** `render_svg(svg, background, &PictureSpec)` (feature `svg`) draws an SVG document with its longer
  side `max_px` long over a background colour, or see-through without one. Text is set in the
  bundled faces and the monospaced font of 6.3, never in an installed font. Files and addresses
  the document names are not opened. `svg_fonts` gives these fonts to a caller that
  reads the document itself first.

Pictures of a board's 3D models come from `pcb-scene3d` (PV-SCN-6).

## PV-RAST-8 Many pictures of one board

- **8.1** `BoardRenderer` makes captures, masks, views and checks of one board and flattens it once, when the
  first of them needs it. `FlatBoard` holds the shapes between renderers of the same state of a
  board. The results are those of the free functions.

## Known gaps

- Sheets have no pixel checks and no shared frame; `capture` is for boards.
