# Statistics of copper density and balance

`Measurements::density` gives the local coverage of each copper layer and compares opposing layers.

Sources: `crates/ecad-model/src/statistics/density.rs` and `windows.rs`. Tests:
`crates/ecad-model/tests/statistics/density.rs`.

## PV-STAT-12 Local copper density and layer balance

- **12.1** Windows are the squares of the grid of PV-STAT-7.6 for each side in `DetailOptions::windows_mm`. The first one
  starts at the lower left corner of the box around the board, so all layers have the same windows. A window counts when
  the board before drilling fills at least `DetailOptions::window_board_percent` of it (25 %). Its coverage is the copper
  of PV-STAT-1.2 in it over the drilled board in it, both on that layer.
- **12.2** A `WindowMap` has the values of all windows in rows from the bottom, each row from the left, with the corner and
  the side of the windows. The value is `None` for a window that does not count, or without board on that layer.
- **12.3** `coverage_percent` is the spread over the windows that count. Each counts once, however much board is in it, so the
  mean differs from the coverage of the whole layer. The least and the most covered window have the centre of the window
  as their place. Of equal ones the first in the map counts.
- **12.4** A gradient is the difference of coverage between two windows that share a side, without its sign, over the
  distance of their centres. The place of the largest one is both centres.
- **12.5** `boundary_mm_per_mm2` is the length of the boundary of the copper in a window over the drilled board in it.
  The windows with the least and the most of it have their centre as their place, as in 12.3.
  Copper that ends at a hole or at the edge of the board has a boundary there. A boundary that lies on the line between
  two windows belongs to one of them.
- **12.6** `largest_copper_free` is the largest connected piece of the drilled board less the copper of the layer, with a
  place inside it and its box. It is `None` where copper covers everything. Copper up to the edge of the board or of a hole
  parts it: a hair of a few nanometres that rounding leaves between the two joins nothing.
- **12.7** Opposing layers are those that lie equally many copper layers from the top and from the bottom. The middle one of
  an odd number has none. `difference_points` is the coverage of the upper one less that of the lower one.
- **12.8** Local differences are taken in windows that count on both layers. `peak_points` is the largest one without its
  sign, and `rms_points` the root of the mean of their squares.
- **12.9** The moment is the sum over the copper layers of `area × thickness × height` over the area of the board before
  drilling, in mm². The height is that of the middle of the foil above the middle of the structural layers of the
  stack-up: copper, dielectrics, adhesives and stiffeners. It is positive with more copper towards the top. Copper on the
  walls of holes does not count. Of a layer in two rows (5.6) each has its own thickness and height. It is unknown when the
  stack-up leaves out a dielectric (5.6), when a structural layer has no thickness or one
  that the reader filled in, a copper layer is not in the stack-up or the board has none (`model.statistics.moment-thickness`), and when parts of the board have a stack-up of
  their own (`model.statistics.moment-regions`).
- **12.10** Without an outline nothing is known of the coverage (`model.statistics.no-outline`). A size that is not above 0
  is left out (`model.statistics.window-size`). More than 250,000 windows are avoided by doubling their side
  (`model.statistics.window-enlarged`), and `window_mm` has the side that was used. A size without a window that counts
  has the note `model.statistics.window-board`. The notes of PV-STAT-1.6 on copper layers are repeated.
