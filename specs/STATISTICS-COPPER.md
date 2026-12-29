# Statistics of copper coverage, boundaries and islands

`Measurements::copper` (feature `statistics`) gives for each copper layer how much of the board it covers, how long its
boundary is, how many pieces it has, which of them are islands, and how many conductors are drawn on it.

Sources: `crates/ecad-model/src/statistics/copper.rs`, `pieces.rs` and `strokes.rs`. Tests:
`crates/ecad-model/tests/statistics/copper.rs` and those in `edges.rs`.

The copper is the finished one of PV-STAT-1: on the board, drilled, with overlaps counted once.

## PV-STAT-11 Copper coverage, boundaries and islands

- **11.1** `copper_percent` is the copper in percent of the drilled board on that layer (PV-STAT-1.8), and `free_percent`
  the rest of 100. Both are `None` without an outline.
- **11.2** `boundary_mm` is the length of all edges of the copper. The walls of holes through copper belong to it, and so
  does the edge of the board where copper reaches it. `boundary_mm_per_mm2` divides it by the area of the board on that
  layer before drilling (PV-STAT-1.1), and is `None` without an outline.
- **11.3** `regions` counts the connected pieces of copper of the layer. Pieces that only a hole joins are separate.
- **11.4** An island is a piece without a land that no plated hole and no plated edge joins to another copper layer, by the
  joins of PV-STAT-22.1: a back drill takes the wall away on its layers. A hole joins a piece when
  its wall comes within 1 µm of it, or when a cap of that piece closes it. A land is a pad, the land of a via or a graphic
  with a land record; a test point of the source marks one too. An unplated hole joins nothing. Letters drawn in copper
  are islands by this rule. `islands` has the number, the total area, and the smallest and the largest with a place in
  each.
- **11.5** `islands` is `None` when copper is artwork and the source has no pads, tracks, vias or land records, because a
  pad looks like an island then. The pieces that nothing joins are in `undecided_regions`. That field also counts the
  pieces of 11.11.
- **11.6** The conductors are the tracks, and the graphics that are drawn with a pen and not filled, have a net and are in
  no land record. A clear or keep-out graphic is none, nor is what is drawn on a negative plane. A line is one straight
  segment; an arc, a circle, an ellipse and a Bézier curve are one curved segment each; a polyline or a closed shape has
  one segment for each of its parts. Segments count as the source divides them, and a line without a length is a dot and
  no conductor. The length is that of the centre lines as drawn, also where they overlap or leave the board.
- **11.7** Where some line has a net or the board has tracks, a line without a net does not count, because it is text or
  a drawing. `unnamed_strokes` has their number. Where there are no tracks and no line has a net, every line counts and a
  note says that it is a guess. Where all copper is areas, nothing tells a conductor: the counts and the length are `None`.
  A layer without copper has 0.
- **11.8** Straight lines that paint an area are no conductors. They are at least three lines of one layer, net and pen
  width, parallel, each beside the next by less than a pen width, with at least half the length of the shorter one beside
  the longer. `painting_strokes` has their number. Hatching with open gaps cannot be told from conductors and counts.
- **11.9** A negative plane without an outline or zones has no edge, so all that depends on its area is `None`.
- **11.10** With the feature `serde` the statistics are saved and read back as JSON.
- **11.11** A piece without a land that only uncertain joins (PV-STAT-22.13) connect to another layer, by a hole of unknown
  plating or unknown layers, may be an island. It is not in `islands`. `uncertain_islands` has the number, areas and places
  of these pieces, and is `None` when `islands` is.

`notes` has these codes:

| Code | What |
| --- | --- |
| `model.statistics.no-outline` | No outline, so no share of the board |
| `model.statistics.endless-plane` | A negative plane without an edge |
| `model.statistics.lands-unknown` | Nothing says where the lands are (11.5) |
| `model.statistics.island-unknown` | Pieces with only uncertain holes (11.11), counted |
| `model.statistics.conductors-unknown` | All copper is drawn as areas |
| `model.statistics.conductors-guessed` | No line has a net, so all lines count |
| `model.statistics.line-without-net` | Lines that do not count for want of a net, counted |
| `model.statistics.painted-area` | Lines that paint an area, counted |
| `model.statistics.plated-edge` | Plated edges without a place on the board, which join nothing (21.3), counted |
