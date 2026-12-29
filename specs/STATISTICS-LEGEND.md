# Legend statistics

`Measurements::legend` (feature `statistics`) gives the strokes, texts, clearances and overlaps of the silkscreen on each
side. The shared measures are in [STATISTICS.md](STATISTICS.md), PV-STAT-7.

Sources: `crates/ecad-model/src/statistics/legend.rs`, `artwork.rs` and `measure.rs`. Tests:
`crates/ecad-model/tests/statistics_legend.rs`.

## PV-STAT-18 Legend dimensions and overlap

- **18.1** The ink of a side is the artwork of its silkscreen layer without overlaps, turned round for a layer of
  `StatisticsOptions::inverted`. `drawn_mm2` is its area, on the board or not. Text that is not turned into graphics first is
  not in it, with the note `text` (PV-STAT-1.6).
- **18.2** `min_stroke_um` is the thinnest pen of an open or closed line that is not filled and not clear. The line has to
  show: at the middle of one of its segments there is ink on the board, and none at 0.55 times the pen to either side. So
  a line beside the board, inside wider ink or along the edge of a filled area does not count. It is `None` without such
  a line and for an inverted layer.
- **18.3** `ink_widths` has the widths of the ink on the board (7.5), whatever it was drawn with. It is the figure for letters
  that are filled areas. Where curved strokes meet it can be up to 1 % below the pen.
- **18.4** `min_spacing_um` is the shortest way between two connected pieces of ink on the board. Gaps inside one piece do not
  count.
- **18.5** `text_count` counts the visible texts of the layer that are not blank, and `min_text_height_mm` is the smallest
  `TextStyle::height` among them, at the anchor of the text. Both also have the texts of `FabricationData::drawn_texts`,
  which became graphics. When the layer has artwork and neither of them, both are `None`, with the note `drawn-text`: so
  it is for Gerber and ODB++ files.
- **18.6** `min_profile_clearance_um` is the shortest way from ink on the board to an edge of the board or of a cut-out, 0
  where ink reaches it. `min_opening_clearance_um` is that to an opening of the solder mask, 0 at a place in the largest
  overlap on the board where ink lies on one.
- **18.7** The overlaps are those of all ink of 18.1, before anything is clipped. They are told apart and may overlap each other:
  - `on_openings`: with the openings of the solder mask
  - `on_exposed_copper`: with the finished copper in those openings
  - `on_holes`: with every drilled hole that opens the outer copper (1.4), also under mask
  - `on_cutouts`: with the cut-outs inside the outer edge of the board
  - `beyond_board`: beside the outer edge

  An area with a stack of its own that lacks the outer copper layer is a part of the board, so ink there is in neither of
  the last two, nor is its border an edge for 18.6. It is not ink on the face either (1.7).

  Each has its area, its share of `drawn_mm2` in percent and its connected pieces with a place in each, the largest first.
  Pieces of 0.000001 mm² or less are rounding and left out.
- **18.8** `clear_mm2` is the area of the ink on the board less the openings and the holes of 18.7.
- **18.9** A side without a silkscreen layer in the source is `None`, with the note `no-silkscreen`. Without a solder mask
  what concerns openings is `None`, with the note `no-mask`. Without an outline what concerns the profile and `clear_mm2`
  are `None`, with the note `no-outline`, and so is the whole side for a layer that is drawn the other way round, with the
  note `inverted-layer`. A share is `None` when there is no ink.
- **18.10** `ink_widths` has a `completeness` (PV-STAT-7.10) that counts samples. Without ink there is no pair.
