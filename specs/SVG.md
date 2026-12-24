# SVG

`ecad-svg` writes boards and sheets as SVG text. It draws the display list of
[DRAWING.md](DRAWING.md); order, colours and defaults are given there.

Sources: `crates/ecad-svg/src/`. Tests: `crates/ecad-svg/tests/svg.rs`.

## PV-SVG-1 Calls

- **1.1** `render_board(board, &PcbOptions)` draws one side of a board. The view from below is mirrored,
  as one sees a board turned over.
- **1.2** `PcbOptions` has the view (`View` is the model's `Side`), the layers (`None` for the default ones), the margin (2 mm) and
  whether holes are shown (yes).
- **1.3** `render_sheet(sheet, &theme)` draws a sheet, `render_sheet_in(sheet, path, &theme)` one sheet
  instance.
- **1.4** `render_drawing(drawing, &visible)` draws any `Drawing`.
- **1.5** The calls do not fail. An empty board gives an empty picture. A frame without a
  size gets one of at least 0.001 mm. Items with coordinates that are not finite are left out.

## PV-SVG-2 Output

- **2.1** One user unit is 1 mm. Y points down, as SVG asks, with at most 4 decimals. The `viewBox`
  is the drawing's frame.
- **2.2** Every layer is a `<g data-layer="…">` named by `Layer::key()`. Drill
  holes are in `holes`, a sheet is one group `sheet`. The layer's opacity is on the group,
  so overlapping items do not add up.
- **2.3** Clear items become masks. The masked groups of a layer with `n` runs of clear items nest
  at most `log2(n) + 2` deep, so that readers of XML accept the file. Mask ids come from their
  content, so several pictures can share a page.
- **2.4** Stroke-font text is a path with the text in `aria-label`. Outline text is `<text>` and
  asks for Liberation, Arial or Times New Roman; the reader's fonts decide how it looks.
- **2.5** Embedded pictures are written as data URIs in their own format, without decoding them.
- **2.6** Text and attributes are escaped, and characters XML does not allow are dropped.
- **2.7** The same input gives the same bytes.
- **2.8** Fills follow PV-DRAW-1.9. A line of one point and an outlined circle of radius 0 are dots as
  wide as their pen.

## PV-SVG-3 Features

- **3.1** `liberation-fonts` (off) measures outline text with the bundled fonts and writes Altium board
  text as filled paths.

## Known gaps

- Fonts are not embedded in the file.
